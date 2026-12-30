use serde::Serialize;
use tauri::Emitter;

// ─── Événements streaming ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct CleanerProgress {
    pub scanned: u8,
    pub total: u8,
    pub item: Option<CleanTarget>,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CleanTarget {
    pub name: String,
    pub path: String,
    pub size_mb: f64,
    pub file_count: u32,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CleanResult {
    pub target: String,
    pub freed_mb: f64,
    pub files_deleted: u32,
    pub success: bool,
    pub message: String,
}

/// Exécute un script PowerShell et parse sa sortie JSON. Timeout obligatoire :
/// `.output()` brut (version d'origine) n'avait aucune limite, un `net stop`
/// ou un parcours récursif figé bloquait la page indéfiniment.
/// `ps_with_timeout` décode déjà la sortie (UTF-8 puis OEM) pour les libellés
/// accentués ('Système', 'Cache système').
fn ps_run_timeout(ps: &str, timeout_secs: u64) -> Option<serde_json::Value> {
    let t = crate::utils::ps::ps_with_timeout(ps, timeout_secs).ok()?;
    serde_json::from_str(t.trim()).ok()
}

fn ps_run(ps: &str) -> Option<serde_json::Value> {
    ps_run_timeout(ps, 120)
}

/// Énumération sûre des fichiers d'un dossier, commune à l'analyse, au
/// nettoyage et à la quarantaine (ils comptent donc exactement la même chose).
///
/// `Get-ChildItem -Recurse` de Windows PowerShell 5.1 SUIT les jonctions et
/// liens symboliques : une jonction posée dans %TEMP% vers Documents (certains
/// installeurs et outils de développement en créent) faisait supprimer les
/// documents de l'utilisateur par « nettoyer les fichiers temporaires ». Ici,
/// on ne descend jamais dans un point d'analyse (ReparsePoint).
///
/// `$minAgeHours` : ne retient que les fichiers non modifiés depuis ce délai.
const SAFE_FILES_PS: &str = r#"
function Get-SafeFiles([string]$root, [bool]$recurse = $true, [int]$minAgeHours = 0) {
    $out = New-Object 'System.Collections.Generic.List[System.IO.FileInfo]'
    if (-not $root -or -not (Test-Path -LiteralPath $root -PathType Container)) { return ,$out }
    $limit = (Get-Date).AddHours(-$minAgeHours)
    $queue = New-Object 'System.Collections.Generic.Queue[string]'
    $queue.Enqueue((Resolve-Path -LiteralPath $root).ProviderPath)
    while ($queue.Count -gt 0) {
        $dir = $queue.Dequeue()
        try {
            $di = New-Object System.IO.DirectoryInfo $dir
            foreach ($f in $di.GetFiles()) {
                if ($minAgeHours -le 0 -or $f.LastWriteTime -lt $limit) { $out.Add($f) }
            }
            if ($recurse) {
                foreach ($sub in $di.GetDirectories()) {
                    if (-not ($sub.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) { $queue.Enqueue($sub.FullName) }
                }
            }
        } catch {}
    }
    return ,$out
}
function Get-BrowserCaches([string]$userData) {
    $all = New-Object 'System.Collections.Generic.List[System.IO.FileInfo]'
    if ($userData -and (Test-Path -LiteralPath $userData -PathType Container)) {
        Get-ChildItem -LiteralPath $userData -Directory -EA SilentlyContinue |
            Where-Object { $_.Name -eq 'Default' -or $_.Name -like 'Profile *' } |
            ForEach-Object { $all.AddRange((Get-SafeFiles (Join-Path $_.FullName 'Cache'))) }
    }
    return ,$all
}
"#;

/// Fichiers temporaires de moins de 24 h : conservés. Un installeur ou une
/// mise à jour en attente de redémarrage y garde ce dont il a besoin.
const TEMP_MIN_AGE_HOURS: u32 = 24;

/// Cibles de nettoyage : (nom, catégorie). Liste unique pour l'analyse et le nettoyage.
const TARGETS: &[(&str, &str)] = &[
    ("%TEMP%", "Temp"),
    ("Windows\\Temp", "Temp"),
    ("Prefetch", "Système"),
    ("Dumps mémoire", "Système"),
    ("Logs CBS", "Logs"),
    ("Windows Error Reports", "Logs"),
    ("Corbeille", "Corbeille"),
    ("Chrome Cache", "Navigateurs"),
    ("Edge Cache", "Navigateurs"),
    ("Firefox Cache", "Navigateurs"),
    ("Windows Update Cache", "Windows Update"),
    ("Thumbnails DB", "Cache système"),
];

/// Script qui range dans `$files` les fichiers d'une cible et dans `$path` son
/// dossier. `None` : cible inconnue ou sans fichiers (Corbeille). Une seule
/// définition par cible : l'analyse annonce exactement ce que le nettoyage supprime.
fn target_files_ps(name: &str) -> Option<String> {
    let age = TEMP_MIN_AGE_HOURS;
    let body = match name {
        "%TEMP%" => format!("$path=$env:TEMP;$files=Get-SafeFiles $path $true {age}"),
        "Windows\\Temp" => format!("$path=\"$env:SystemRoot\\Temp\";$files=Get-SafeFiles $path $true {age}"),
        "Prefetch" => "$path=\"$env:SystemRoot\\Prefetch\";$files=@(Get-SafeFiles $path $false|Where-Object{$_.Extension -ieq '.pf'})".to_string(),
        "Dumps mémoire" => "$path=\"$env:SystemRoot\\Minidump\";$files=@(Get-SafeFiles $path $false|Where-Object{$_.Extension -ieq '.dmp'})+@(Get-Item -LiteralPath \"$env:SystemRoot\\MEMORY.DMP\" -EA SilentlyContinue)".to_string(),
        // CBS.log est le journal en cours d'écriture : on ne retire que les archives.
        "Logs CBS" => "$path=\"$env:SystemRoot\\Logs\\CBS\";$files=@(Get-SafeFiles $path $false|Where-Object{$_.Name -ine 'CBS.log'})".to_string(),
        "Windows Error Reports" => "$path=\"$env:LOCALAPPDATA\\Microsoft\\Windows\\WER\\ReportArchive\";$files=Get-SafeFiles $path".to_string(),
        "Chrome Cache" => "$path=\"$env:LOCALAPPDATA\\Google\\Chrome\\User Data\";$files=Get-BrowserCaches $path".to_string(),
        "Edge Cache" => "$path=\"$env:LOCALAPPDATA\\Microsoft\\Edge\\User Data\";$files=Get-BrowserCaches $path".to_string(),
        "Firefox Cache" => "$path=\"$env:LOCALAPPDATA\\Mozilla\\Firefox\\Profiles\";$files=New-Object 'System.Collections.Generic.List[System.IO.FileInfo]';if(Test-Path -LiteralPath $path){Get-ChildItem -LiteralPath $path -Directory -EA SilentlyContinue|ForEach-Object{$files.AddRange((Get-SafeFiles (Join-Path $_.FullName 'cache2')))}}".to_string(),
        "Windows Update Cache" => "$path=\"$env:SystemRoot\\SoftwareDistribution\\Download\";$files=Get-SafeFiles $path".to_string(),
        "Thumbnails DB" => "$path=\"$env:LOCALAPPDATA\\Microsoft\\Windows\\Explorer\";$files=@(Get-SafeFiles $path $false|Where-Object{$_.Name -like 'thumbcache_*.db' -or $_.Name -like 'iconcache_*.db'})".to_string(),
        _ => return None,
    };
    Some(body)
}

/// Fragment PowerShell commun : supprime chaque fichier de `$files`, compte
/// réellement ce qui a été supprimé ($b/$c) et les échecs ($errs).
/// `-LiteralPath` : un nom de fichier à crochets (« page[1].htm », courant
/// dans les caches) n'est pas un motif de recherche.
const DELETE_FILES_PS: &str = "$b=0;$c=0;$errs=0;foreach($f in @($files)){if(-not $f){continue};$len=$f.Length;try{Remove-Item -LiteralPath $f.FullName -Force -EA Stop;$b+=$len;$c++}catch{$errs++}};";
const RESULT_PS: &str = "@{freed=[math]::Round($b/1MB,2);count=$c;errs=$errs;ok=($errs -eq 0);note=[string]$note}|ConvertTo-Json -Compress";

/// Mesure une cible : taille et nombre de fichiers réellement concernés.
fn measure_target(name: &str, category: &str) -> CleanTarget {
    let ps = if name == "Corbeille" {
        // Taille réelle de chaque élément (propriété System.Size), jamais une estimation.
        "$path='';$cnt=0;$bytes=0;try{$items=@((New-Object -ComObject Shell.Application).Namespace(0xA).Items());$cnt=$items.Count;$bytes=($items|ForEach-Object{[double]$_.ExtendedProperty('System.Size')}|Measure-Object -Sum).Sum}catch{};@{path=$path;mb=if($bytes){[math]::Round($bytes/1MB,2)}else{0};count=$cnt}|ConvertTo-Json -Compress".to_string()
    } else {
        let Some(files) = target_files_ps(name) else {
            return CleanTarget { name: name.to_string(), category: category.to_string(), ..Default::default() };
        };
        format!("{SAFE_FILES_PS}\n{files};$cnt=@($files|Where-Object{{$_}}).Count;$bytes=(@($files|Where-Object{{$_}})|Measure-Object -Property Length -Sum).Sum;@{{path=[string]$path;mb=if($bytes){{[math]::Round($bytes/1MB,2)}}else{{0}};count=$cnt}}|ConvertTo-Json -Compress")
    };
    let v = ps_run_timeout(&ps, 180);
    CleanTarget {
        name: name.to_string(),
        path: v.as_ref().and_then(|v| v["path"].as_str()).unwrap_or("").to_string(),
        size_mb: v.as_ref().and_then(|v| v["mb"].as_f64()).unwrap_or(0.0),
        file_count: v.as_ref().and_then(|v| v["count"].as_u64()).unwrap_or(0) as u32,
        category: category.to_string(),
    }
}

/// Scan CCleaner-like: returns potential cleanup targets with sizes
#[tauri::command]
pub async fn get_clean_targets() -> Vec<CleanTarget> {
    tokio::task::spawn_blocking(get_clean_targets_blocking)
        .await
        .unwrap_or_default()
}

fn get_clean_targets_blocking() -> Vec<CleanTarget> {
    TARGETS.iter().map(|(name, cat)| measure_target(name, cat)).collect()
}

/// Version streaming : émet un événement `cleaner:progress` par cible.
/// Permet à l'UI de rester réactive pendant le scan.
#[tauri::command]
pub async fn scan_clean_targets_stream(app: tauri::AppHandle) {
    let app_clone = app.clone();
    tokio::task::spawn_blocking(move || {
        let total = TARGETS.len() as u8;
        for (idx, (name, cat)) in TARGETS.iter().enumerate() {
            let item = measure_target(name, cat);
            let _ = app_clone.emit("cleaner:progress", CleanerProgress {
                scanned: idx as u8 + 1,
                total,
                item: Some(item),
                done: idx as u8 + 1 == total,
            });
        }
    }).await.ok();
}

/// Clean a specific target by name
#[tauri::command]
pub async fn clean_target(target_name: String) -> CleanResult {
    tokio::task::spawn_blocking(move || clean_target_blocking(target_name))
        .await
        .unwrap_or_default()
}

/// Script de nettoyage d'une cible, `None` si elle est inconnue.
fn clean_script(target_name: &str) -> Option<String> {
    if target_name == "Corbeille" {
        return Some(format!("$note='';$errs=0;$items=@((New-Object -ComObject Shell.Application).Namespace(0xA).Items());$c=$items.Count;$bytes=($items|ForEach-Object{{[double]$_.ExtendedProperty('System.Size')}}|Measure-Object -Sum).Sum;$b=if($bytes){{$bytes}}else{{0}};if($c -gt 0){{try{{Clear-RecycleBin -Force -EA Stop}}catch{{$errs=1;$b=0;$c=0;$note=$_.Exception.Message}}}};{RESULT_PS}"));
    }
    let files = target_files_ps(target_name)?;
    Some(match target_name {
        "%TEMP%" | "Windows\\Temp" => format!(
            "{SAFE_FILES_PS}\n$note='Fichiers de moins de {TEMP_MIN_AGE_HOURS} h conservés (installations en cours).';{files};{DELETE_FILES_PS}{RESULT_PS}"
        ),
        // Les services sont relancés quoi qu'il arrive, et leur état réel est
        // vérifié : un service resté arrêté laisserait Windows Update en panne.
        "Windows Update Cache" => format!(
            "{SAFE_FILES_PS}\n$note='';$b=0;$c=0;$errs=0;Stop-Service wuauserv -Force -EA SilentlyContinue;Stop-Service bits -Force -EA SilentlyContinue;Start-Sleep -Seconds 2;try{{{files};{DELETE_FILES_PS}}}finally{{Start-Service bits -EA SilentlyContinue;Start-Service wuauserv -EA SilentlyContinue}};$down=@('wuauserv','bits'|Where-Object{{(Get-Service $_ -EA SilentlyContinue).StartType -ne 'Disabled' -and (Get-Service $_ -EA SilentlyContinue).Status -ne 'Running'}});if($down.Count -gt 0){{$note='ATTENTION : service(s) non relancé(s) : '+($down -join ', ')+'. Redémarrez le PC.';$errs++}};{RESULT_PS}"
        ),
        // L'Explorateur verrouille ces fichiers : il est arrêté puis TOUJOURS relancé.
        "Thumbnails DB" => format!(
            "{SAFE_FILES_PS}\n$note='';$b=0;$c=0;$errs=0;try{{Stop-Process -Name explorer -Force -EA SilentlyContinue;Start-Sleep -Milliseconds 500;{files};{DELETE_FILES_PS}}}finally{{if(-not(Get-Process explorer -EA SilentlyContinue)){{Start-Process explorer}}}};{RESULT_PS}"
        ),
        _ => format!("{SAFE_FILES_PS}\n$note='';{files};{DELETE_FILES_PS}{RESULT_PS}"),
    })
}

fn clean_target_blocking(target_name: String) -> CleanResult {
    match clean_script(&target_name) {
        Some(ps) => clean_result_from_ps(target_name, &ps),
        None => CleanResult { target: target_name, success: false, message: "Cible inconnue".to_string(), ..Default::default() },
    }
}

/// Lance le script de nettoyage (timeout 10 min : le cache Windows Update peut
/// peser plusieurs Go) et convertit son JSON en CleanResult.
fn clean_result_from_ps(target_name: String, ps: &str) -> CleanResult {
    match ps_run_timeout(ps, 600) {
        Some(v) => {
            let errs = v["errs"].as_u64().unwrap_or(0);
            let note = v["note"].as_str().unwrap_or("").trim().to_string();
            let mut parts = Vec::new();
            if errs > 0 && !note.starts_with("ATTENTION") {
                parts.push(format!("{errs} fichier(s) en cours d'utilisation, non supprimé(s)"));
            }
            if !note.is_empty() {
                parts.push(note);
            }
            CleanResult {
                target: target_name,
                freed_mb: v["freed"].as_f64().unwrap_or(0.0),
                files_deleted: v["count"].as_u64().unwrap_or(0) as u32,
                success: v["ok"].as_bool().unwrap_or(false),
                message: parts.join(" · "),
            }
        }
        None => CleanResult { target: target_name, success: false, message: "Erreur ou délai dépassé".to_string(), ..Default::default() },
    }
}

/// Quarantine: move files to %LOCALAPPDATA%\NiTriTe\quarantine\ instead of deleting
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn quarantine_target(target_name: String) -> CleanResult {
    tokio::task::spawn_blocking(move || quarantine_target_blocking(target_name))
        .await
        .unwrap_or_default()
}

fn quarantine_target_blocking(target_name: String) -> CleanResult {
    const SUPPORTED: [&str; 5] = ["%TEMP%", "Windows\\Temp", "Prefetch", "Chrome Cache", "Edge Cache"];
    let files_ps = match target_files_ps(&target_name) {
        Some(f) if SUPPORTED.contains(&target_name.as_str()) => f,
        _ => return CleanResult { target: target_name, success: false, message: "Quarantaine non supportée pour cette cible".to_string(), ..Default::default() },
    };
    let safe_name = target_name.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
    // Même bug/fix que clean_target_blocking (voir son commentaire) : $b/$c
    // étaient incrémentés AVANT même de tenter Move-Item, et son échec était
    // avalé (-EA SilentlyContinue + catch vide) sans jamais faire échouer le
    // rapport — ok=$true était codé en dur. Un fichier verrouillé/refusé
    // n'était donc jamais réellement mis en quarantaine tout en étant compté
    // comme si c'était le cas.
    let ps = format!(r#"
{safe_files}
{files}
$src = $path
# Un sous-dossier par session + chemin relatif conservé : l'ancien
# `Join-Path $qDir $_.Name` aplatissait l'arborescence et `-Force` écrasait
# silencieusement les homonymes (deux « data_1 » de sous-dossiers différents,
# ou une quarantaine précédente) : fichiers perdus alors que la quarantaine
# est justement censée être récupérable.
$qDir = "$env:LOCALAPPDATA\NiTriTe\quarantine\{name}\" + (Get-Date -Format 'yyyyMMdd-HHmmss')
New-Item -ItemType Directory -Force -Path $qDir | Out-Null
$b=0; $c=0; $errs=0
if (Test-Path -LiteralPath $src) {{
    $root = (Resolve-Path -LiteralPath $src).ProviderPath.TrimEnd('\')
    @($files | Where-Object {{ $_ }}) | ForEach-Object {{
        $rel = $_.FullName.Substring($root.Length).TrimStart('\')
        $dst = Join-Path $qDir $rel
        try {{
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dst) -EA Stop | Out-Null
            $len = $_.Length
            Move-Item -LiteralPath $_.FullName -Destination $dst -EA Stop; $b += $len; $c++
        }} catch {{ $errs++ }}
    }}
}}
@{{freed=[math]::Round($b/1MB,2);count=$c;ok=($errs -eq 0)}} | ConvertTo-Json -Compress
"#, safe_files = SAFE_FILES_PS, files = files_ps, name = safe_name);
    if let Some(v) = ps_run(&ps) {
        let ok = v["ok"].as_bool().unwrap_or(false);
        return CleanResult {
            target: target_name,
            freed_mb: v["freed"].as_f64().unwrap_or(0.0),
            files_deleted: v["count"].as_u64().unwrap_or(0) as u32,
            success: ok,
            message: if ok { "Mis en quarantaine".to_string() } else { "Mis en quarantaine (certains fichiers verrouillés ignorés)".to_string() },
        };
    }
    CleanResult { target: target_name, success: false, message: "Erreur quarantaine".to_string(), ..Default::default() }
}

/// List quarantine entries
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn list_quarantine() -> Vec<serde_json::Value> {
    tokio::task::spawn_blocking(list_quarantine_blocking)
        .await
        .unwrap_or_default()
}

fn list_quarantine_blocking() -> Vec<serde_json::Value> {
    let ps = r#"
$qBase = "$env:LOCALAPPDATA\NiTriTe\quarantine"
if (!(Test-Path $qBase)) { @() | ConvertTo-Json -Compress; return }
@(Get-ChildItem $qBase -Directory -EA SilentlyContinue | ForEach-Object {
    $files = @(Get-ChildItem $_.FullName -Recurse -File -EA SilentlyContinue)
    $size = ($files | Measure-Object -Property Length -Sum).Sum
    @{ name=$_.Name; path=$_.FullName; file_count=$files.Count; size_mb=[math]::Round($size/1MB,2) }
}) | ConvertTo-Json -Compress"#;
    if let Some(v) = ps_run(ps) {
        if let Some(arr) = v.as_array() { return arr.clone(); }
        return vec![v];
    }
    vec![]
}

/// Clear quarantine (permanently delete quarantine folder contents)
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn clear_quarantine(entry_name: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || clear_quarantine_blocking(entry_name))
        .await
        .unwrap_or_default()
}

/// Sanitize un nom d'entrée de quarantaine. Whitelist stricte (alphanum,
/// espace, tiret, underscore, point) puis rejet explicite des noms composés
/// UNIQUEMENT de points ("." ou "..") — un tel nom est un segment de
/// navigation de chemin, pas un nom d'entrée réel. Confirmé en direct :
/// avec entry_name="..", `"...\quarantine\.."` se résout au parent de
/// "quarantine" et `Remove-Item -Recurse -Force` efface tout
/// `%LOCALAPPDATA%\NiTriTe` (config compris), pas seulement la quarantaine.
/// Les vrais noms d'entrée (quarantine_target_blocking) ne sont jamais
/// composés uniquement de points.
fn sanitize_quarantine_entry_name(name: &str) -> Option<String> {
    let safe: String = name.chars().map(|c| {
        if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' || c == '.' { c } else { '_' }
    }).collect();
    if safe.is_empty() || safe.chars().all(|c| c == '.') {
        None
    } else {
        Some(safe)
    }
}

const CLEAR_QUARANTINE_PS: &str = "$ok=$true;if(Test-Path -LiteralPath $p){try{Remove-Item -LiteralPath $p -Recurse -Force -EA Stop}catch{$ok=$false}};$ok|ConvertTo-Json -Compress";

fn clear_quarantine_blocking(entry_name: Option<String>) -> bool {
    // Contrairement à toutes les autres fonctions PS de ce fichier, ce script
    // se terminait par un `$true` NU (pas `| ConvertTo-Json`) : PowerShell
    // écrit alors la représentation texte "True" (majuscule) sur stdout, qui
    // n'est PAS du JSON valide (RFC 8259 exige "true" minuscule). ps_run()
    // échoue donc silencieusement à parser cette sortie et renvoie None →
    // clear_quarantine() rapportait TOUJOURS un échec au frontend, même
    // quand la suppression avait réellement réussi. Vérifié en direct :
    // `$true | ConvertTo-Json -Compress` produit bien "true" (minuscule).
    let ps = if let Some(name) = entry_name {
        let safe = match sanitize_quarantine_entry_name(&name) {
            Some(s) => s,
            None => return false,
        };
        format!("$p=\"$env:LOCALAPPDATA\\NiTriTe\\quarantine\\{safe}\";{CLEAR_QUARANTINE_PS}")
    } else {
        format!("$p=\"$env:LOCALAPPDATA\\NiTriTe\\quarantine\";{CLEAR_QUARANTINE_PS}")
    };
    // Avant : `-EA SilentlyContinue` puis `$true` codé en dur → succès
    // rapporté même quand un fichier verrouillé restait en place.
    ps_run(&ps).and_then(|v| v.as_bool()).unwrap_or(false)
}

#[tauri::command]
pub async fn get_large_files(folder: String, min_size_mb: f64) -> Vec<serde_json::Value> {
    tokio::task::spawn_blocking(move || get_large_files_sync(folder, min_size_mb))
        .await
        .unwrap_or_default()
}

fn get_large_files_sync(folder: String, min_size_mb: f64) -> Vec<serde_json::Value> {
    // Whitelist stricte pour le chemin : alphanum, séparateurs de chemin Windows, tiret, underscore, point, espace
    // Rejette tout ce qui pourrait injecter du PS ($, `, ;, |, &, (, ), {, }, etc.)
    let f: String = folder.chars().map(|c| {
        if c.is_alphanumeric() || matches!(c, '\\' | '/' | ':' | ' ' | '-' | '_' | '.' | '(' | ')') {
            // Parenthèses autorisées dans les noms de dossiers Windows (ex: Program Files (x86))
            // mais on bloque $ et ` qui sont les vecteurs PS réels
            c
        } else {
            '_'
        }
    }).collect::<String>();
    let f = f.trim().to_string();
    // Validation supplémentaire : le chemin doit commencer par une lettre de lecteur (ex: C:\)
    let valid_path = {
        let mut chars = f.chars();
        let first = chars.next();
        let colon = chars.next();
        first.map(|c| c.is_ascii_alphabetic()).unwrap_or(false)
            && colon == Some(':')
    };
    if !valid_path || f.is_empty() {
        return vec![];
    }
    let min_bytes = (min_size_mb * 1048576.0) as u64;
    let ps = format!(r#"
@(Get-ChildItem '{folder}' -Recurse -File -EA SilentlyContinue |
    Where-Object {{ $_.Length -ge {min} }} |
    Sort-Object Length -Descending |
    Select-Object -First 100 |
    ForEach-Object {{ @{{ name=$_.Name; path=$_.FullName; mb=[math]::Round($_.Length/1MB,1); ext=$_.Extension; mod=[string]$_.LastWriteTime.ToString('yyyy-MM-dd') }} }}) | ConvertTo-Json -Compress
"#, folder=f, min=min_bytes);
    // Timeout 5 min : parcours récursif de C:\Users potentiellement très long.
    // ps_with_timeout décode la sortie (noms de fichiers accentués).
    if let Ok(t) = crate::utils::ps::ps_with_timeout(&ps, 300) {
        let t = t.trim();
        let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
        if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) { return arr; }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_target_has_a_script_and_none_follows_junctions() {
        for (name, _) in TARGETS {
            let ps = clean_script(name).unwrap_or_else(|| panic!("pas de script pour {name}"));
            assert!(!ps.contains("-Recurse"), "{name} : parcours récursif de PowerShell (suit les jonctions)");
            if *name != "Corbeille" {
                assert!(ps.contains("Get-SafeFiles") && ps.contains("-LiteralPath"), "{name}");
                assert!(!ps.contains("C:\\Windows"), "{name} : chemin Windows en dur");
            }
        }
        assert!(clean_script("Autre").is_none());
        // Écrit les scripts pour le contrôle de syntaxe hors Windows.
        if let Ok(dir) = std::env::var("NITRITE_DUMP_PS") {
            for (i, (name, _)) in TARGETS.iter().enumerate() {
                let _ = std::fs::write(format!("{dir}/clean_{i}.ps1"), clean_script(name).unwrap());
            }
        }
    }

    #[test]
    fn clean_target_unknown_returns_failure() {
        let r = clean_target_blocking("../../etc/passwd".to_string());
        assert!(!r.success);
        assert!(r.message.contains("inconnue"));
    }

    #[test]
    fn clean_target_empty_returns_failure() {
        let r = clean_target_blocking(String::new());
        assert!(!r.success);
    }

    #[test]
    fn quarantine_target_unknown_returns_failure() {
        let r = quarantine_target_blocking("inject; rm -rf /".to_string());
        assert!(!r.success);
        assert!(r.message.contains("non support"));
    }

    #[test]
    fn quarantine_safe_name_strips_path_chars() {
        // safe_name used for dir creation — verify it replaces dangerous chars
        let raw = "Chrome Cache";
        let safe = raw.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
        assert_eq!(safe, "Chrome Cache");

        let dangerous = "../../etc/passwd";
        let safe2 = dangerous.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
        assert!(!safe2.contains('/'));
        assert!(!safe2.contains('\\'));
    }

    // ── sanitize_quarantine_entry_name ────────────────────────────────────────

    #[test]
    fn quarantine_entry_dotdot_rejected() {
        // Confirmé en direct : "..\quarantine\.." remonte au parent et
        // Remove-Item -Recurse -Force efface tout %LOCALAPPDATA%\NiTriTe.
        assert_eq!(sanitize_quarantine_entry_name(".."), None);
        assert_eq!(sanitize_quarantine_entry_name("."), None);
        assert_eq!(sanitize_quarantine_entry_name("...."), None);
    }

    #[test]
    fn quarantine_entry_empty_rejected() {
        assert_eq!(sanitize_quarantine_entry_name(""), None);
    }

    #[test]
    fn quarantine_entry_real_names_allowed() {
        assert_eq!(sanitize_quarantine_entry_name("Windows_Temp"), Some("Windows_Temp".to_string()));
        assert_eq!(sanitize_quarantine_entry_name("Chrome Cache"), Some("Chrome Cache".to_string()));
    }

    #[test]
    fn quarantine_entry_path_separators_stripped_not_dots() {
        // "..\.." devient ".._.." (backslash strippé) — pas rejeté par le
        // check all-dots car il contient aussi des underscores, mais ne
        // traverse plus (aucun séparateur de chemin restant).
        let r = sanitize_quarantine_entry_name(r"..\..").unwrap();
        assert!(!r.contains('\\'));
        assert!(!r.contains('/'));
    }

    // Live, non-CI (ignorée par défaut) : confirme sur une vraie machine
    // Windows que clear_quarantine_blocking() renvoie bien true après le
    // fix. Cible une entrée qui n'existe pas (Test-Path=false côté PS) —
    // Remove-Item ne s'exécute donc jamais, aucun fichier réel n'est
    // touché ; seule la sortie JSON du "$true | ConvertTo-Json" final est
    // exercée, ce qui était précisément le bug (parse échouait sur "True"
    // brut, renvoyait toujours false même en cas de succès réel).
    #[test]
    #[ignore]
    fn clear_quarantine_nonexistent_entry_reports_true_not_false() {
        let ok = clear_quarantine_blocking(Some("nitrite_test_nonexistent_entry_xyz".to_string()));
        assert!(ok, "clear_quarantine_blocking devrait renvoyer true (pas de parse JSON cassé sur \"True\" brut)");
    }
}
