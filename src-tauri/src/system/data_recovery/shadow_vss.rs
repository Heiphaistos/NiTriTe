use crate::utils::ps::PsEsc;
use serde::Serialize;
use super::{run_ps, run_ps_with_args};

#[derive(Debug, Clone, Serialize)]
pub struct ShadowCopy {
    pub id: String,
    pub volume: String,
    pub creation_time: String,
    pub provider: String,
    pub device_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoveredFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub deleted_date: String,
    pub source: String, // "recycle_bin" | "shadow_copy" | "mft"
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RestoreResult {
    pub success: bool,
    pub message: String,
    pub restored_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchRestoreResult {
    pub success: bool,
    pub restored_count: usize,
    pub failed_count: usize,
    pub message: String,
    /// L'utilisateur a arrêté l'opération avant la fin.
    pub cancelled: bool,
    pub bytes_copied: u64,
    /// Octets illisibles remplacés par des zéros (mode sécurisé).
    pub bytes_unreadable: u64,
    /// Détail des fichiers en échec ou incomplets.
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComparedFile {
    pub name: String,
    pub shadow_path: String,
    pub live_path: String,
    pub status: String, // "deleted" | "modified" | "added"
    pub shadow_size: u64,
    pub live_size: u64,
    pub shadow_modified: String,
    pub live_modified: String,
}

/// Normalise un chemin shadow copy : device_path inclut déjà \\?\GLOBALROOT
pub fn shadow_path(device_path: &str, sub_path: &str) -> String {
    let base = device_path.trim_end_matches('\\');
    if sub_path.is_empty() {
        base.to_string()
    } else if sub_path.starts_with("\\\\?\\") || sub_path.starts_with("\\\\") {
        sub_path.trim_end_matches('\\').to_string()
    } else {
        format!("{}\\{}", base, sub_path.trim_matches('\\'))
    }
}

/// Liste les Shadow Copies (Points de restauration VSS)
pub fn list_shadow_copies() -> Vec<ShadowCopy> {
    let ps = r#"
try {
    $shadows = Get-WmiObject Win32_ShadowCopy -ErrorAction Stop
    $result = @()
    foreach ($s in $shadows) {
        $result += @{
            id            = $s.ID
            volume        = $s.VolumeName
            creation_time = $s.InstallDate
            provider      = $s.ProviderID
            device_path   = $s.DeviceObject
        }
    }
    $result | ConvertTo-Json -Compress -Depth 2
} catch { Write-Output '[]' }
"#;
    run_ps(ps)
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(ShadowCopy {
                id: v["id"].as_str()?.to_string(),
                volume: v["volume"].as_str().unwrap_or("").to_string(),
                creation_time: v["creation_time"].as_str().unwrap_or("").to_string(),
                provider: v["provider"].as_str().unwrap_or("").to_string(),
                device_path: v["device_path"].as_str().unwrap_or("").to_string(),
            })
        }).collect())
        .unwrap_or_default()
}

/// Lister le contenu du dossier dans une Shadow Copy
pub fn browse_shadow_copy(device_path: String, relative_path: String) -> Vec<RecoveredFile> {
    let path = shadow_path(&device_path, &relative_path);
    // Chemin passé via $args[0] (arg processus séparé) — aucune interpolation PS possible
    let ps = r#"
$p = $args[0]
try {
    $items = @()
    Get-ChildItem -LiteralPath $p -Force -ErrorAction SilentlyContinue | Select-Object -First 2000 | ForEach-Object {
        try {
            $items += @{
                name       = $_.Name
                path       = $_.FullName
                size_bytes = if ($_.PSIsContainer) { 0 } else { try { $_.Length } catch { 0 } }
                is_dir     = $_.PSIsContainer
                modified   = try { $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss') } catch { '' }
            }
        } catch {}
    }
    if ($items.Count -eq 0) { Write-Output '[]' }
    elseif ($items.Count -eq 1) { Write-Output "[$($items | ConvertTo-Json -Compress -Depth 2)]" }
    else { $items | ConvertTo-Json -Compress -Depth 2 }
} catch { Write-Output '[]' }
"#;

    run_ps_with_args(ps, &[&path])
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(RecoveredFile {
                name: v["name"].as_str()?.to_string(),
                path: v["path"].as_str().unwrap_or("").to_string(),
                size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
                deleted_date: v["modified"].as_str().unwrap_or("").to_string(),
                source: "shadow_copy".to_string(),
                is_dir: v["is_dir"].as_bool().unwrap_or(false),
            })
        }).collect())
        .unwrap_or_default()
}

/// Chercher des fichiers dans une Shadow Copy (récursif, filtre par nom)
pub fn search_shadow_copy(device_path: String, query: String, base_path: String) -> Vec<RecoveredFile> {
    let shadow_root = shadow_path(&device_path, &base_path);
    // Chemin et requête passés via $args[0]/$args[1] — aucune interpolation PS possible
    let ps = r#"
$root = $args[0]
$q = $args[1]
try {
    $items = @()
    Get-ChildItem -LiteralPath $root -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like "*$q*" } |
        Select-Object -First 500 |
        ForEach-Object {
            try {
                $items += @{
                    name       = $_.Name
                    path       = $_.FullName
                    size_bytes = if ($_.PSIsContainer) { 0 } else { try { $_.Length } catch { 0 } }
                    is_dir     = $_.PSIsContainer
                    modified   = try { $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss') } catch { '' }
                }
            } catch {}
        }
    if ($items.Count -eq 0) { Write-Output '[]' }
    elseif ($items.Count -eq 1) { Write-Output "[$($items | ConvertTo-Json -Compress -Depth 2)]" }
    else { $items | ConvertTo-Json -Compress -Depth 2 }
} catch { Write-Output '[]' }
"#;

    run_ps_with_args(ps, &[&shadow_root, &query])
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(RecoveredFile {
                name: v["name"].as_str()?.to_string(),
                path: v["path"].as_str().unwrap_or("").to_string(),
                size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
                deleted_date: v["modified"].as_str().unwrap_or("").to_string(),
                source: "shadow_copy".to_string(),
                is_dir: v["is_dir"].as_bool().unwrap_or(false),
            })
        }).collect())
        .unwrap_or_default()
}

/// Restaure une sélection depuis un cliché vers un dossier. Copie native
/// suivie (progression, pause, arrêt). Aucun fichier existant n'est écrasé :
/// un fichier différent déjà présent est conservé et la version restaurée
/// prend le nom « nom (2).ext ».
pub fn restore_files_batch(files: Vec<String>, target_folder: String, app: &tauri::AppHandle) -> BatchRestoreResult {
    super::disk_recovery::copy_selection_job(app, "Restauration", files, target_folder, false, false)
}

/// Restaure un fichier ou dossier depuis un cliché vers un dossier cible.
/// Même garantie que [`restore_files_batch`] : la version actuelle n'est
/// jamais écrasée.
pub fn restore_from_shadow(source_path: String, target_folder: String, app: &tauri::AppHandle) -> RestoreResult {
    let name = std::path::Path::new(&source_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let r = super::disk_recovery::copy_selection_job(app, "Restauration", vec![source_path], target_folder.clone(), false, false);
    RestoreResult {
        success: r.success && r.failed_count == 0,
        message: if r.details.is_empty() { r.message } else { format!("{} — {}", r.message, r.details.join(" ; ")) },
        restored_path: if r.success {
            format!("{}\\{}", target_folder.trim_end_matches('\\'), name)
        } else {
            String::new()
        },
    }
}

/// Scanner la Corbeille
pub fn scan_recycle_bin() -> Vec<RecoveredFile> {
    let ps = r#"
try {
    $shell = New-Object -ComObject Shell.Application
    $recycle = $shell.Namespace(0xA)
    $items = @()
    foreach ($item in $recycle.Items()) {
        $items += @{
            name       = $item.Name
            path       = $item.Path
            size_bytes = $item.Size
            deleted    = $item.ExtendedProperty("System.Recycle.DateDeleted")
        }
    }
    $items | ConvertTo-Json -Compress -Depth 2
} catch { Write-Output '[]' }
"#;
    run_ps(ps)
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(RecoveredFile {
                name: v["name"].as_str()?.to_string(),
                path: v["path"].as_str().unwrap_or("").to_string(),
                size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
                deleted_date: v["deleted"].as_str().unwrap_or("").to_string(),
                source: "recycle_bin".to_string(),
                is_dir: false,
            })
        }).collect())
        .unwrap_or_default()
}

/// Restaurer un élément de la Corbeille
///
/// N'utilise PAS `$item.InvokeVerb('Restore')` : confirmé en exécution réelle
/// (2026-08-05) que ce verbe COM ne fait RIEN quand il est invoqué depuis un
/// powershell.exe non-interactif (exactement le contexte de `run_ps` ici) — le
/// fichier reste dans la Corbeille, `InvokeVerb` ne renvoie aucune valeur
/// permettant de le détecter, et l'ancien code écrivait 'OK' sans jamais
/// vérifier — la fonctionnalité de restauration ne fonctionnait donc jamais.
/// Restauration réelle via `Move-Item` vers le vrai chemin d'origine, obtenu
/// via `System.Recycle.DeletedFrom` (même mécanisme `ExtendedProperty` déjà
/// utilisé par `scan_recycle_bin` pour la date de suppression) — vérifié en
/// direct : le fichier réapparaît bien à son emplacement d'origine.
pub fn restore_recycle_bin_item(original_path: String) -> RestoreResult {
    let ps = format!(r#"
try {{
    $shell = New-Object -ComObject Shell.Application
    $recycle = $shell.Namespace(0xA)
    $target = $null
    foreach ($item in $recycle.Items()) {{
        if ($item.Path -eq '{}') {{ $target = $item; break }}
    }}
    if (-not $target) {{ Write-Output 'ERR:Élément introuvable dans la Corbeille'; exit }}
    $deletedFrom = $target.ExtendedProperty("System.Recycle.DeletedFrom")
    if (-not $deletedFrom) {{ Write-Output 'ERR:Emplacement d''origine introuvable'; exit }}
    $trueOriginal = Join-Path $deletedFrom $target.Name
    if (-not (Test-Path $deletedFrom)) {{ New-Item -ItemType Directory -Path $deletedFrom -Force | Out-Null }}
    Move-Item -LiteralPath $target.Path -Destination $trueOriginal -Force -ErrorAction Stop
    Write-Output "OK:$trueOriginal"
}} catch {{ Write-Output "ERR:$($_.Exception.Message)" }}
"#, original_path.ps_esc());

    match run_ps(&ps) {
        Some(t) if t.trim().starts_with("OK:") => {
            let restored_path = t.trim()[3..].to_string();
            RestoreResult {
                success: true,
                message: "Fichier restauré à son emplacement d'origine".into(),
                restored_path,
            }
        }
        Some(t) => RestoreResult {
            success: false,
            message: t.trim().trim_start_matches("ERR:").to_string(),
            restored_path: String::new(),
        },
        None => RestoreResult {
            success: false,
            message: "Erreur PowerShell".into(),
            restored_path: String::new(),
        },
    }
}

/// Suppressions récentes d'un volume NTFS, lues dans le journal USN.
///
/// Renvoie une erreur explicite (droits, journal absent) au lieu d'une liste
/// vide : « rien trouvé » et « lecture impossible » ne doivent pas se confondre.
pub fn scan_deleted_files(drive: String) -> Result<Vec<RecoveredFile>, String> {
    let letter = single_drive_letter(&drive)
        .ok_or_else(|| format!("Lecteur invalide : « {drive} » (une lettre attendue, ex. C)."))?;
    let scan = super::usn::read_deleted(letter, 500);
    if let Some(e) = scan.error {
        return Err(e);
    }
    Ok(scan.entries.into_iter().map(|(e, dir)| usn_to_recovered(letter, e, dir)).collect())
}

/// Suppressions récentes de tous les volumes NTFS. Un volume illisible
/// n'empêche pas les autres ; l'erreur n'est renvoyée que si aucun n'a pu être lu.
pub fn scan_all_deleted_files() -> Result<Vec<RecoveredFile>, String> {
    let mut all = Vec::new();
    let mut errors = Vec::new();
    let mut read_any = false;
    for d in get_ntfs_drives() {
        let Some(letter) = single_drive_letter(&d) else { continue };
        let scan = super::usn::read_deleted(letter, 300);
        match scan.error {
            Some(e) => errors.push(e),
            None => {
                read_any = true;
                all.extend(scan.entries.into_iter().map(|(e, dir)| usn_to_recovered(letter, e, dir)));
            }
        }
    }
    if !read_any && !errors.is_empty() {
        return Err(errors.join(" "));
    }
    // Plus récent d'abord, tous volumes confondus (dates « AAAA-MM-JJ HH:MM:SS » triables).
    all.sort_by(|a, b| b.deleted_date.cmp(&a.deleted_date));
    Ok(all)
}

/// « C », « c: », « C:\ » → 'C'. Tout le reste est refusé.
fn single_drive_letter(drive: &str) -> Option<char> {
    let t = drive.trim().trim_end_matches('\\').trim_end_matches(':');
    let mut it = t.chars();
    match (it.next(), it.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

fn usn_to_recovered(letter: char, e: super::usn::DeletedEntry, dir: String) -> RecoveredFile {
    // `path` = emplacement d'origine réel quand le dossier existe encore ;
    // sinon seul le lecteur est connu et on ne fabrique pas de chemin.
    let path = if dir.is_empty() {
        format!("{letter}:")
    } else {
        format!("{}\\{}", dir.trim_end_matches('\\'), e.name)
    };
    RecoveredFile {
        name: e.name,
        path,
        size_bytes: 0,
        deleted_date: e.deleted_at,
        source: "mft_journal".to_string(),
        is_dir: e.is_dir,
    }
}

pub fn compare_shadow_with_current(device_path: String, sub_path: String, live_path: String) -> Vec<ComparedFile> {
    let shadow_full = shadow_path(&device_path, &sub_path);
    let ps = format!(r#"
$shadowPath = '{sp}'
$livePath   = '{lp}'
try {{
    $shadowItems = @{{}}
    if (Test-Path -LiteralPath $shadowPath) {{
        Get-ChildItem -LiteralPath $shadowPath -Force -ErrorAction SilentlyContinue | ForEach-Object {{
            $shadowItems[$_.Name] = @{{
                size     = if ($_.PSIsContainer) {{ 0 }} else {{ try {{ $_.Length }} catch {{ 0 }} }}
                modified = $(try {{ $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss') }} catch {{ '' }})
                is_dir   = $_.PSIsContainer
                full     = $_.FullName
            }}
        }}
    }}
    $liveItems = @{{}}
    if (Test-Path -LiteralPath $livePath) {{
        Get-ChildItem -LiteralPath $livePath -Force -ErrorAction SilentlyContinue | ForEach-Object {{
            $liveItems[$_.Name] = @{{
                size     = if ($_.PSIsContainer) {{ 0 }} else {{ try {{ $_.Length }} catch {{ 0 }} }}
                modified = $(try {{ $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss') }} catch {{ '' }})
                is_dir   = $_.PSIsContainer
                full     = $_.FullName
            }}
        }}
    }}
    $result = @()
    foreach ($name in $shadowItems.Keys) {{
        $s = $shadowItems[$name]
        if (-not $liveItems.ContainsKey($name)) {{
            $result += @{{ name=$name; shadow_path=$s.full; live_path=''; status='deleted';
                          shadow_size=$s.size; live_size=0; shadow_modified=$s.modified; live_modified='' }}
        }} else {{
            $l = $liveItems[$name]
            if (-not $s.is_dir -and ($s.size -ne $l.size -or $s.modified -ne $l.modified)) {{
                $result += @{{ name=$name; shadow_path=$s.full; live_path=$l.full; status='modified';
                              shadow_size=$s.size; live_size=$l.size; shadow_modified=$s.modified; live_modified=$l.modified }}
            }}
        }}
    }}
    foreach ($name in $liveItems.Keys) {{
        if (-not $shadowItems.ContainsKey($name)) {{
            $l = $liveItems[$name]
            $result += @{{ name=$name; shadow_path=''; live_path=$l.full; status='added';
                          shadow_size=0; live_size=$l.size; shadow_modified=''; live_modified=$l.modified }}
        }}
    }}
    if ($result.Count -eq 0) {{ Write-Output '[]' }}
    elseif ($result.Count -eq 1) {{ Write-Output "[$($result | ConvertTo-Json -Compress -Depth 2)]" }}
    else {{ $result | Select-Object -First 300 | ConvertTo-Json -Compress -Depth 2 }}
}} catch {{ Write-Output '[]' }}
"#,
        sp = shadow_full.ps_esc(),
        lp = live_path.ps_esc()
    );

    run_ps(&ps)
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(ComparedFile {
                name:            v["name"].as_str()?.to_string(),
                shadow_path:     v["shadow_path"].as_str().unwrap_or("").to_string(),
                live_path:       v["live_path"].as_str().unwrap_or("").to_string(),
                status:          v["status"].as_str().unwrap_or("").to_string(),
                shadow_size:     v["shadow_size"].as_u64().unwrap_or(0),
                live_size:       v["live_size"].as_u64().unwrap_or(0),
                shadow_modified: v["shadow_modified"].as_str().unwrap_or("").to_string(),
                live_modified:   v["live_modified"].as_str().unwrap_or("").to_string(),
            })
        }).collect())
        .unwrap_or_default()
}

/// Crée une nouvelle Shadow Copy VSS
pub fn create_shadow_copy(volume: String) -> Result<String, String> {
    let v = volume.trim_end_matches('\\').trim_end_matches(':');
    let drive = v.to_uppercase();
    if drive.len() != 1 || !drive.chars().next().map(|c| c.is_ascii_alphabetic()).unwrap_or(false) {
        return Err(format!("Volume invalide : lettre de lecteur requise (ex: C), reçu: '{}'", v));
    }
    let vol_path = format!("{}:\\", drive);
    let ps = format!(
        r#"$r = (Get-WmiObject -List Win32_ShadowCopy).Create('{}', 'ClientAccessible'); if ($r.ReturnValue -eq 0) {{ 'OK:' + $r.ShadowID }} else {{ 'ERR:Code ' + $r.ReturnValue }}"#,
        vol_path
    );
    match run_ps(&ps) {
        Some(t) if t.trim().starts_with("OK:") => Ok(t.trim()[3..].to_string()),
        Some(t) => Err(t.trim().trim_start_matches("ERR:").to_string()),
        None => Err("Erreur PowerShell".into()),
    }
}

/// Supprime une Shadow Copy par son ID VSS
pub fn delete_shadow_copy(shadow_id: String) -> Result<String, String> {
    let ps = format!(
        r#"$s = Get-WmiObject Win32_ShadowCopy | Where-Object {{ $_.ID -eq '{}' }}; if ($s) {{ $s.Delete(); 'OK' }} else {{ 'ERR:Shadow copy introuvable' }}"#,
        shadow_id.ps_esc()
    );
    match run_ps(&ps) {
        Some(t) if t.trim() == "OK" => Ok("Shadow copy supprimée".into()),
        Some(t) => Err(t.trim().trim_start_matches("ERR:").to_string()),
        None => Err("Erreur PowerShell".into()),
    }
}

/// Retourne les lettres des volumes NTFS connectés
pub fn get_ntfs_drives() -> Vec<String> {
    let ps = r#"Get-WmiObject Win32_LogicalDisk -ErrorAction SilentlyContinue | Where-Object { $_.FileSystem -eq 'NTFS' } | Select-Object -ExpandProperty DeviceID"#;
    run_ps(ps)
        .map(|t| t.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_letter_parsing_is_strict() {
        assert_eq!(single_drive_letter("c"), Some('C'));
        assert_eq!(single_drive_letter("D:"), Some('D'));
        assert_eq!(single_drive_letter("E:\\"), Some('E'));
        assert_eq!(single_drive_letter(""), None);
        assert_eq!(single_drive_letter("CD"), None);
        assert_eq!(single_drive_letter("C:\\Windows"), None);
        assert_eq!(single_drive_letter("1"), None);
        assert_eq!(single_drive_letter("C'; rm"), None);
    }
}
