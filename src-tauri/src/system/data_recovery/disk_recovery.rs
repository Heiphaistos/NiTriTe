use crate::utils::ps::PsEsc;
use serde::Serialize;

use super::run_ps;
use super::shadow_vss::BatchRestoreResult;

#[derive(Debug, Clone, Serialize)]
pub struct DiskInfo {
    pub letter: String,
    pub label: String,
    pub total_gb: f64,
    pub free_gb: f64,
    pub disk_type: String,
    pub file_system: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskEntry {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified: String,
    pub is_dir: bool,
}

/// Liste les lecteurs connectés (fixe, amovible, réseau)
pub fn list_connected_disks() -> Vec<DiskInfo> {
    let ps = r#"
try {
    Get-WmiObject Win32_LogicalDisk -ErrorAction SilentlyContinue | ForEach-Object {
        @{
            letter      = $_.DeviceID
            label       = if ($_.VolumeName) { $_.VolumeName } else { '' }
            total_gb    = if ($_.Size) { [math]::Round($_.Size / 1GB, 1) } else { 0 }
            free_gb     = if ($_.FreeSpace) { [math]::Round($_.FreeSpace / 1GB, 1) } else { 0 }
            disk_type   = switch ($_.DriveType) {
                2 { 'Amovible' } 3 { 'Fixe' } 4 { 'Réseau' } 5 { 'CD/DVD' } default { 'Inconnu' }
            }
            file_system = if ($_.FileSystem) { $_.FileSystem } else { 'NTFS' }
        }
    } | ConvertTo-Json -Compress -Depth 2
} catch { Write-Output '[]' }
"#;
    run_ps(ps)
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(DiskInfo {
                letter:      v["letter"].as_str()?.to_string(),
                label:       v["label"].as_str().unwrap_or("").to_string(),
                total_gb:    v["total_gb"].as_f64().unwrap_or(0.0),
                free_gb:     v["free_gb"].as_f64().unwrap_or(0.0),
                disk_type:   v["disk_type"].as_str().unwrap_or("Fixe").to_string(),
                file_system: v["file_system"].as_str().unwrap_or("NTFS").to_string(),
            })
        }).collect())
        .unwrap_or_default()
}

/// Liste le contenu d'un chemin disque
pub fn browse_disk_path(path: String) -> Vec<DiskEntry> {
    let ps = format!(r#"
$p = '{}'
try {{
    $items = @()
    Get-ChildItem -LiteralPath $p -Force -ErrorAction SilentlyContinue | Select-Object -First 2000 | ForEach-Object {{
        try {{
            $items += @{{
                name       = $_.Name
                path       = $_.FullName
                size_bytes = if ($_.PSIsContainer) {{ 0 }} else {{ try {{ $_.Length }} catch {{ 0 }} }}
                # $( ) obligatoire : `clé = try {{}} catch {{}}` suivi d'une autre clé est
                # une erreur d'analyse PowerShell 5.1 (« littéral de hachage
                # incomplet ») — tout le script échouait et la liste restait vide.
                modified   = $(try {{ $_.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss') }} catch {{ '' }})
                is_dir     = $_.PSIsContainer
            }}
        }} catch {{}}
    }}
    if ($items.Count -eq 0) {{ Write-Output '[]' }}
    elseif ($items.Count -eq 1) {{ Write-Output "[$($items | ConvertTo-Json -Compress -Depth 2)]" }}
    else {{ $items | ConvertTo-Json -Compress -Depth 2 }}
}} catch {{ Write-Output '[]' }}
"#, path.ps_esc());

    run_ps(&ps)
        .and_then(|t| {
            let t = t.trim();
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().filter_map(|v| {
            Some(DiskEntry {
                name:       v["name"].as_str()?.to_string(),
                path:       v["path"].as_str().unwrap_or("").to_string(),
                size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
                modified:   v["modified"].as_str().unwrap_or("").to_string(),
                is_dir:     v["is_dir"].as_bool().unwrap_or(false),
            })
        }).collect())
        .unwrap_or_default()
}

/// Ouvre un dossier dans l'Explorateur Windows
pub fn open_in_explorer(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    { let _ = path; Err("Non supporté hors Windows".into()) }
}

/// Vérifications avant toute récupération (testables sans disque). Renvoie le
/// message de refus, ou `Ok(())`.
///
/// - destination absolue obligatoire ;
/// - la destination ne doit être ni un élément sélectionné ni à l'intérieur
///   de l'un d'eux (copie récursive sans fin), et aucun élément sélectionné ne
///   doit contenir la destination ;
/// - en mode sécurisé (disque défaillant), la destination doit être sur un
///   autre lecteur : écrire sur un disque en panne détruit ce qui reste à lire.
pub(crate) fn check_recovery_request(files: &[String], target_folder: &str, safe_mode: bool) -> Result<(), String> {
    use crate::system::safe_copy::{drive_letter, is_inside};
    use std::path::Path;

    let target = target_folder.trim();
    if target.is_empty() {
        return Err("Aucun dossier de destination choisi.".into());
    }
    let target_drive = drive_letter(target);
    if target_drive.is_none() && !target.starts_with(r"\\") {
        return Err(format!("Destination invalide : « {target} » n'est pas un chemin complet (ex. E:\\Récupération)."));
    }
    for f in files {
        if is_inside(Path::new(target), Path::new(f)) {
            return Err(format!(
                "Destination refusée : « {target} » se trouve dans l'élément à récupérer « {f} ». Choisissez un dossier situé ailleurs."
            ));
        }
        if safe_mode {
            if let (Some(a), Some(b)) = (drive_letter(f), target_drive) {
                if a == b {
                    return Err(format!(
                        "Destination refusée : en mode sécurisé, les fichiers récupérés ne doivent pas être écrits sur le lecteur {a}: d'où ils sont lus (un disque défaillant peut perdre d'autres données à chaque écriture). Choisissez un autre disque."
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Récupère des fichiers/dossiers depuis un disque vers une destination.
///
/// Copie native avec progression à l'octet, pause, reprise et arrêt (voir
/// `safe_copy`). `safe_mode` : les blocs illisibles sont remplacés par des
/// zéros et comptés au lieu de faire échouer le fichier entier — y compris à
/// l'intérieur des dossiers, ce que robocopy ne savait pas faire.
pub fn recover_files_safe(
    files: Vec<String>,
    target_folder: String,
    safe_mode: bool,
    app: &tauri::AppHandle,
) -> BatchRestoreResult {
    copy_selection_job(app, "Récupération", files, target_folder, safe_mode, safe_mode)
}

/// Copie une sélection vers `target_folder` sous le contrôle d'une opération
/// suivie. `same_drive_forbidden` applique la règle « pas d'écriture sur le
/// lecteur lu » ; `salvage` active la lecture tolérante aux blocs défectueux.
pub(crate) fn copy_selection_job(
    app: &tauri::AppHandle,
    verb: &str,
    files: Vec<String>,
    target_folder: String,
    same_drive_forbidden: bool,
    salvage: bool,
) -> BatchRestoreResult {
    use crate::system::safe_copy::{self, CopyMode, TreeStats};
    use std::path::{Path, PathBuf};

    let refuse = |message: String, failed: usize| BatchRestoreResult {
        success: false, restored_count: 0, failed_count: failed, message,
        cancelled: false, bytes_copied: 0, bytes_unreadable: 0, details: vec![],
    };

    let total = files.len();
    if total == 0 {
        return refuse("Aucun fichier sélectionné".into(), 0);
    }
    if let Err(msg) = check_recovery_request(&files, &target_folder, same_drive_forbidden) {
        return refuse(msg, total);
    }
    let target = PathBuf::from(target_folder.trim());

    let job = crate::system::jobs::start(app, "recovery", &format!("{verb} vers {}", target.display()), true);
    job.set_message("Calcul de la taille à copier…");
    safe_copy::enable_backup_privilege();

    let sources: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let (total_bytes, total_files) = safe_copy::measure(&sources);
    job.set_total_bytes(total_bytes);
    job.set_total_items(total_files);

    if let Err(e) = std::fs::create_dir_all(&target) {
        let msg = format!("Impossible de créer la destination : {e}");
        job.fail(msg.clone());
        return refuse(msg, total);
    }
    // Espace libre vérifié AVANT de commencer : une destination pleine en
    // cours de route laisse une récupération à moitié faite.
    if let Some(free) = safe_copy::free_space(&target) {
        if free < total_bytes {
            let msg = format!(
                "Espace insuffisant sur la destination : {:.2} Go libres pour {:.2} Go à copier.",
                free as f64 / 1_073_741_824.0, total_bytes as f64 / 1_073_741_824.0
            );
            job.fail(msg.clone());
            return refuse(msg, total);
        }
    }

    let mode = if salvage { CopyMode::Salvage } else { CopyMode::Normal };
    let mut stats = TreeStats::default();
    let mut cancelled = false;
    for src in &sources {
        if safe_copy::copy_into(Path::new(src), &target, mode, &job, &mut stats).is_err() {
            cancelled = true;
            break;
        }
    }

    let recovered = (stats.files_ok + stats.files_skipped_identical + stats.files_partial) as usize;
    let failed = stats.files_failed as usize;
    let message = summarize(&stats, &target.display().to_string(), cancelled);
    let success = !cancelled && recovered > 0;
    job.finish_with(success, message.clone());

    BatchRestoreResult {
        success,
        restored_count: recovered,
        failed_count: failed,
        message,
        cancelled,
        bytes_copied: stats.bytes_read,
        bytes_unreadable: stats.bytes_unreadable,
        details: stats.errors,
    }
}

/// Phrase de bilan : uniquement des nombres mesurés pendant la copie.
fn summarize(stats: &crate::system::safe_copy::TreeStats, target: &str, cancelled: bool) -> String {
    let mut parts = Vec::new();
    if cancelled {
        parts.push("Opération arrêtée avant la fin".to_string());
    }
    parts.push(format!("{} fichier(s) copié(s) dans « {} »", stats.files_ok + stats.files_partial, target));
    if stats.files_skipped_identical > 0 {
        parts.push(format!("{} déjà présent(s) et identique(s), non recopié(s)", stats.files_skipped_identical));
    }
    if stats.files_partial > 0 {
        parts.push(format!(
            "{} fichier(s) incomplet(s) : {} Ko illisibles remplacés par des zéros",
            stats.files_partial, stats.bytes_unreadable.div_ceil(1024)
        ));
    }
    if stats.files_failed > 0 {
        parts.push(format!("{} échec(s)", stats.files_failed));
    }
    parts.join(" — ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Régression : le script PowerShell ne s'analysait pas (try/catch en
    /// valeur de table de hachage suivi d'une autre clé), la liste était
    /// toujours vide quel que soit le dossier.
    #[test]
    fn browse_disk_path_lists_real_entries() {
        let d = std::env::temp_dir().join(format!("nitrite_browse_{}", std::process::id()));
        std::fs::create_dir_all(d.join("sous-dossier")).unwrap();
        std::fs::write(d.join("fichier.txt"), b"abc").unwrap();
        let entries = browse_disk_path(d.to_string_lossy().to_string());
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert!(entries.iter().any(|e| e.is_dir));
        assert!(entries.iter().any(|e| !e.is_dir && e.size_bytes == 3 && !e.modified.is_empty()));
    }

    #[test]
    fn recovery_request_guards() {
        let files = vec![r"E:\Users\Client\Documents".to_string(), r"E:\photo.jpg".to_string()];
        assert!(check_recovery_request(&files, r"F:\Recup", true).is_ok());
        assert!(check_recovery_request(&files, "", true).is_err(), "destination vide");
        assert!(check_recovery_request(&files, "Recup", true).is_err(), "chemin relatif");
        assert!(check_recovery_request(&files, r"E:\Recup", true).is_err(), "même lecteur en mode sécurisé");
        assert!(check_recovery_request(&files, r"e:\Recup", true).is_err(), "casse ignorée");
        assert!(check_recovery_request(&files, r"E:\Recup", false).is_ok(), "autorisé hors mode sécurisé");
        assert!(check_recovery_request(&files, r"E:\Users\Client\Documents\Recup", false).is_err(), "destination dans la source");
        assert!(check_recovery_request(&files, r"\\nas\recup", true).is_ok(), "partage réseau accepté");
    }
}
