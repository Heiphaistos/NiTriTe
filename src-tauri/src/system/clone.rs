use serde::Serialize;

#[cfg(target_os = "windows")]
use std::io::{BufRead, BufReader};
#[cfg(target_os = "windows")]
use std::process::Stdio;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Serialize)]
pub struct DiskInfo {
    pub index: u32,
    pub label: String,
    pub size_gb: f64,
    pub partitions: Vec<PartitionInfo>,
    pub disk_type: String,
    pub bus_type: String,
    /// Clé USB / carte mémoire (Win32_DiskDrive « Removable Media »). Un disque
    /// dur externe USB est « External hard disk media » → false. BusType vaut
    /// « USB » pour les deux : c'est ce champ qui les distingue.
    pub is_removable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartitionInfo {
    pub letter: String,
    pub label: String,
    pub size_gb: f64,
    pub free_gb: f64,
    pub file_system: String,
    pub is_system: bool,
    pub is_boot: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloneResult {
    pub success: bool,
    pub method: String,
    pub message: String,
    pub duration_secs: u64,
    /// L'utilisateur a arrêté l'opération avant la fin.
    pub cancelled: bool,
}

impl CloneResult {
    fn refused(method: &str, message: impl Into<String>) -> Self {
        CloneResult { success: false, method: method.into(), message: message.into(), duration_secs: 0, cancelled: false }
    }
}

/// « C », « c: », « C:\ » → 'C'. Toute autre forme est refusée : la lettre
/// part ensuite dans une ligne de commande.
pub(crate) fn drive_letter_strict(input: &str) -> Option<char> {
    let t = input.trim().trim_end_matches('\\').trim_end_matches(':');
    let mut it = t.chars();
    match (it.next(), it.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

// ════════════════════════════════════════════════════════
//  Détection des disques
// ════════════════════════════════════════════════════════

pub fn get_disks() -> Vec<DiskInfo> {
    let ps = r#"
try {
    $disks = Get-Disk -ErrorAction SilentlyContinue
    if (-not $disks) { Write-Output '[]'; exit }
    $result = @()
    $removable = @{}
    Get-CimInstance Win32_DiskDrive -ErrorAction SilentlyContinue | ForEach-Object {
        $removable[[int]$_.Index] = ([string]$_.MediaType -like 'Removable*')
    }
    foreach ($disk in $disks) {
        $partitions = @()
        $parts = Get-Partition -DiskNumber $disk.Number -ErrorAction SilentlyContinue
        foreach ($part in $parts) {
            $vol = $null
            try { $vol = Get-Volume -Partition $part -ErrorAction SilentlyContinue } catch {}
            $letter = if ($part.DriveLetter) { "$($part.DriveLetter):" } else { "" }
            $partitions += @{
                letter      = $letter
                label       = if ($vol) { [string]$vol.FileSystemLabel } else { "" }
                size_gb     = [math]::Round([double]$part.Size / 1GB, 2)
                free_gb     = if ($vol) { [math]::Round([double]$vol.SizeRemaining / 1GB, 2) } else { 0 }
                file_system = if ($vol) { [string]$vol.FileSystem } else { "RAW" }
                is_system   = [bool]$part.IsSystem
                is_boot     = [bool]$part.IsBoot
            }
        }
        $result += @{
            index      = [int]$disk.Number
            label      = [string]$disk.FriendlyName
            size_gb    = [math]::Round([double]$disk.Size / 1GB, 2)
            disk_type  = [string]$disk.MediaType
            bus_type   = [string]$disk.BusType
            is_removable = [bool]$removable[[int]$disk.Number]
            partitions = $partitions
        }
    }
    $result | ConvertTo-Json -Depth 4 -Compress
} catch { Write-Output '[]' }
"#;

    run_ps(ps)
        .and_then(|txt| {
            let txt = txt.trim();
            if txt.is_empty() || txt == "[]" { return Some(vec![]); }
            let json = if txt.starts_with('{') { format!("[{}]", txt) } else { txt.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&json).ok()
        })
        .map(|vals| vals.into_iter().filter_map(parse_disk).collect())
        .unwrap_or_default()
}

fn parse_disk(v: serde_json::Value) -> Option<DiskInfo> {
    let parts: Vec<PartitionInfo> = v["partitions"]
        .as_array()
        .map(|arr| arr.iter().filter_map(parse_part).collect())
        .unwrap_or_default();
    Some(DiskInfo {
        index: v["index"].as_u64()? as u32,
        label: v["label"].as_str().unwrap_or("Disque inconnu").to_string(),
        size_gb: v["size_gb"].as_f64().unwrap_or(0.0),
        disk_type: v["disk_type"].as_str().unwrap_or("HDD").to_string(),
        bus_type: v["bus_type"].as_str().unwrap_or("").to_string(),
        is_removable: v["is_removable"].as_bool().unwrap_or(false),
        partitions: parts,
    })
}

fn parse_part(v: &serde_json::Value) -> Option<PartitionInfo> {
    Some(PartitionInfo {
        letter: v["letter"].as_str().unwrap_or("").to_string(),
        label: v["label"].as_str().unwrap_or("").to_string(),
        size_gb: v["size_gb"].as_f64().unwrap_or(0.0),
        free_gb: v["free_gb"].as_f64().unwrap_or(0.0),
        file_system: v["file_system"].as_str().unwrap_or("").to_string(),
        is_system: v["is_system"].as_bool().unwrap_or(false),
        is_boot: v["is_boot"].as_bool().unwrap_or(false),
    })
}

// ════════════════════════════════════════════════════════
//  Image Système (wbadmin)
// ════════════════════════════════════════════════════════

pub fn create_system_image(target_drive: String, app: &tauri::AppHandle) -> CloneResult {
    const METHOD: &str = "Windows Backup (wbadmin)";
    let start = std::time::Instant::now();

    let Some(letter) = drive_letter_strict(&target_drive) else {
        return CloneResult::refused(METHOD, format!("Lecteur cible invalide : « {target_drive} »."));
    };
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    if is_system_drive(&format!("{letter}:"), &system_drive) {
        return CloneResult::refused(METHOD, format!(
            "Destination {letter}: refusée : c'est le lecteur de Windows. L'image doit être écrite sur un autre disque."
        ));
    }

    #[cfg(target_os = "windows")]
    {
        // ── Droits admin obligatoires pour wbadmin ──────────────
        if !is_admin() {
            return CloneResult::refused(METHOD,
                "Droits administrateur requis. Clic droit sur Nitrite → Exécuter en tant qu'administrateur, puis réessayez.");
        }

        // ── Validation du lecteur cible ─────────────────────────
        let target_letter = format!("{letter}:");
        if !std::path::Path::new(&format!("{target_letter}\\")).exists() {
            return CloneResult::refused(METHOD, format!(
                "Lecteur cible {target_letter} introuvable. Assurez-vous qu'il est connecté, monté et formaté en NTFS."
            ));
        }

        // Pas de pause : wbadmin n'est que le client du service de sauvegarde
        // Windows, le suspendre n'arrêterait pas la copie.
        let job = crate::system::jobs::start(app, "clone", &format!("Image système vers {target_letter}"), false);
        job.set_message("Lancement de Windows Backup…");

        // ── Lancement wbadmin avec capture stdout ───────────────
        let mut child = match std::process::Command::new("wbadmin")
            .args(["start", "backup", &format!("-backuptarget:{target_letter}"), "-allCritical", "-quiet"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(0x08000000)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                let msg = format!("Impossible de lancer wbadmin : {e}. Vérifiez que le service Windows Backup est actif.");
                job.fail(msg.clone());
                return CloneResult::refused(METHOD, msg);
            }
        };

        // ── Thread de lecture stdout → progression réelle ───────
        // Lecture par octets + décodage OEM : wbadmin sort en codepage OEM
        // (CP850 FR) ; lines() échouerait sur la 1re ligne accentuée.
        let reader_thread = child.stdout.take().map(|stdout| {
            let job = job.clone();
            std::thread::spawn(move || {
                let mut br = BufReader::new(stdout);
                let mut buf = Vec::new();
                let mut last_line = String::new();
                loop {
                    buf.clear();
                    match br.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            while matches!(buf.last(), Some(b'\n') | Some(b'\r')) { buf.pop(); }
                            let line = decode_console(&buf);
                            let line = line.trim();
                            if line.is_empty() { continue; }
                            // Le pourcentage est celui du volume en cours : wbadmin
                            // sauvegarde chaque volume critique l'un après l'autre.
                            if let Some(pct) = parse_wbadmin_pct(line) {
                                job.set_percent_reported(pct as f64);
                            }
                            job.set_message(line.to_string());
                            last_line = line.to_string();
                        }
                    }
                }
                last_line
            })
        });

        // Drainer stderr entièrement : le piper sans le vider bloquerait
        // wbadmin (deadlock) dès que son buffer stderr se remplit.
        let stderr_thread = child.stderr.take().map(|mut stderr| {
            std::thread::spawn(move || {
                let mut raw = Vec::new();
                let _ = std::io::Read::read_to_end(&mut stderr, &mut raw);
                decode_console(&raw)
            })
        });

        // ── Attente de fin, avec prise en compte de l'arrêt demandé ──
        let mut stop_sent = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Ok(st),
                Ok(None) => {}
                Err(e) => break Err(e),
            }
            if job.is_cancelled() && !stop_sent {
                stop_sent = true;
                job.set_message("Arrêt de la sauvegarde Windows en cours…");
                // Arrêt propre du travail de sauvegarde côté service, puis du client.
                let _ = std::process::Command::new("wbadmin")
                    .args(["stop", "job", "-quiet"])
                    .creation_flags(0x08000000)
                    .output();
                let _ = child.kill();
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        };

        let last_line = reader_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        let stderr_text = stderr_thread.and_then(|t| t.join().ok()).unwrap_or_default();
        let duration_secs = start.elapsed().as_secs();

        if job.is_cancelled() {
            let msg = format!(
                "Image système arrêtée à la demande après {} min {} s. La sauvegarde partielle sur {} est inutilisable et peut être supprimée (dossier WindowsImageBackup).",
                duration_secs / 60, duration_secs % 60, target_letter
            );
            job.cancelled(msg.clone());
            return CloneResult { success: false, method: METHOD.into(), message: msg, duration_secs, cancelled: true };
        }

        match status {
            Ok(st) if st.success() => {
                let msg = format!(
                    "Image système complète sauvegardée sur {} en {} min {} s.",
                    target_letter, duration_secs / 60, duration_secs % 60
                );
                job.done(msg.clone());
                CloneResult { success: true, method: METHOD.into(), message: msg, duration_secs, cancelled: false }
            }
            Ok(st) => {
                // Le motif exact donné par wbadmin, pas une liste de causes supposées.
                let reason = [stderr_text.trim(), last_line.trim()]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or("wbadmin n'a donné aucun détail")
                    .to_string();
                let msg = format!("wbadmin a échoué (code {}) : {}", st.code().unwrap_or(-1), reason);
                job.fail(msg.clone());
                CloneResult { success: false, method: METHOD.into(), message: msg, duration_secs, cancelled: false }
            }
            Err(e) => {
                let msg = format!("Erreur de suivi du processus wbadmin : {e}");
                job.fail(msg.clone());
                CloneResult { success: false, method: METHOD.into(), message: msg, duration_secs, cancelled: false }
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, start, letter);
        CloneResult::refused(METHOD, "Non supporté hors Windows.")
    }
}

/// Parse "copied (X%)" depuis la sortie wbadmin
/// Décode une ligne console brute (UTF-8 d'abord, repli OEM sur Windows FR).
#[cfg(target_os = "windows")]
fn decode_console(bytes: &[u8]) -> String {
    crate::maintenance::commands::decode_output(bytes)
}
#[cfg(not(target_os = "windows"))]
fn decode_console(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn parse_wbadmin_pct(line: &str) -> Option<u32> {
    // Indépendant de la locale : wbadmin traduit le texte autour ("copied" EN /
    // "copié" FR) mais le pourcentage reste "N%" ou "N %" (espace insécable FR).
    // On repère le '%' et on remonte sur les espaces puis les chiffres.
    let bytes = line.as_bytes();
    let pct = line.find('%')?;
    let mut i = pct;
    while i > 0 && bytes[i - 1] == b' ' { i -= 1; }
    let end = i;
    while i > 0 && bytes[i - 1].is_ascii_digit() { i -= 1; }
    if i == end { return None; }
    line[i..end].parse::<u32>().ok().filter(|&p| p <= 100)
}

/// Vérifie que le processus courant tourne en tant qu'administrateur (élevé)
fn is_admin() -> bool {
    #[cfg(target_os = "windows")]
    {
        // S-1-16-12288 = High Mandatory Level = token élevé (admin réel)
        std::process::Command::new("whoami")
            .args(["/groups"])
            .creation_flags(0x08000000)
            .output()
            .map(|o| crate::maintenance::commands::decode_output(&o.stdout).contains("S-1-16-12288"))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "windows"))]
    false
}

// ════════════════════════════════════════════════════════
//  Clone disque-à-disque (Robocopy)
// ════════════════════════════════════════════════════════

/// Règles de la copie de volume (testables sans disque) : lettres valides,
/// destination différente de la source et du lecteur Windows, espace suffisant.
/// `src_used`/`dst_free` en octets, `None` si non mesurable.
pub(crate) fn clone_request_verdict(
    source_drive: &str,
    target_drive: &str,
    system_drive: &str,
    src_used: Option<u64>,
    dst_free: Option<u64>,
) -> Result<(char, char), String> {
    let s = drive_letter_strict(source_drive).ok_or_else(|| format!("Lecteur source invalide : « {source_drive} »."))?;
    let d = drive_letter_strict(target_drive).ok_or_else(|| format!("Lecteur de destination invalide : « {target_drive} »."))?;
    if s == d {
        return Err("Source et destination sont identiques.".into());
    }
    // Windows n'est pas toujours sur C: — on compare à la vraie lettre système.
    if is_system_drive(&format!("{d}:"), system_drive) {
        return Err(format!("Destination {d}: interdite : c'est le lecteur de Windows en cours d'exécution."));
    }
    if let (Some(used), Some(free)) = (src_used, dst_free) {
        if free < used {
            return Err(format!(
                "Espace insuffisant sur {d}: — {:.1} Go libres pour {:.1} Go à copier depuis {s}:.",
                free as f64 / 1_073_741_824.0, used as f64 / 1_073_741_824.0
            ));
        }
    }
    Ok((s, d))
}

pub fn clone_with_robocopy(
    source_drive: String,
    target_drive: String,
    app: &tauri::AppHandle,
) -> CloneResult {
    const METHOD: &str = "Robocopy";
    use crate::system::{robocopy, safe_copy};
    let start = std::time::Instant::now();

    let src_space = drive_letter_strict(&source_drive)
        .and_then(|l| safe_copy::volume_space(std::path::Path::new(&format!("{l}:\\"))));
    let dst_space = drive_letter_strict(&target_drive)
        .and_then(|l| safe_copy::volume_space(std::path::Path::new(&format!("{l}:\\"))));
    let src_used = src_space.map(|(total, free)| total.saturating_sub(free));
    let system_drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());

    let (s, d) = match clone_request_verdict(&source_drive, &target_drive, &system_drive, src_used, dst_space.map(|x| x.1)) {
        Ok(v) => v,
        Err(msg) => return CloneResult::refused(METHOD, msg),
    };
    let src = format!("{s}:\\");
    let dst = format!("{d}:\\");
    if !std::path::Path::new(&src).exists() {
        return CloneResult::refused(METHOD, format!("Lecteur source {src} introuvable."));
    }
    if !std::path::Path::new(&dst).exists() {
        return CloneResult::refused(METHOD, format!("Lecteur destination {dst} introuvable."));
    }

    let job = crate::system::jobs::start(app, "clone", &format!("Copie de {src} vers {dst}"), true);
    // Total = espace occupé de la source. La copie exclut le fichier d'échange
    // et d'hibernation : le pourcentage peut donc finir un peu sous 100 %
    // avant de passer à « terminé », il n'est jamais gonflé.
    if let Some(used) = src_used {
        job.set_total_bytes(used);
    }
    job.set_message("Copie des fichiers…");

    // /R:2 /W:3 : 2 tentatives, 3 s d'attente sur fichier verrouillé.
    // /MT:8 : 8 copies en parallèle.
    // /XD /XF : dossiers et fichiers propres au volume source, jamais à cloner.
    let out = robocopy::run(&job, &src, &dst, &[
        "/R:2", "/W:3", "/MT:8",
        "/XD", "System Volume Information", "$Recycle.Bin",
        "/XF", "pagefile.sys", "hiberfil.sys", "swapfile.sys",
    ]);
    let duration_secs = start.elapsed().as_secs();

    if let Some(e) = out.spawn_error {
        let msg = format!("Impossible de lancer Robocopy : {e}");
        job.fail(msg.clone());
        return CloneResult { success: false, method: METHOD.into(), message: msg, duration_secs, cancelled: false };
    }
    if out.cancelled {
        let msg = format!(
            "Copie arrêtée à la demande. Les fichiers déjà copiés restent sur {dst} ; relancer la copie reprendra là où elle s'est arrêtée."
        );
        job.cancelled(msg.clone());
        return CloneResult { success: false, method: METHOD.into(), message: msg, duration_secs, cancelled: true };
    }

    let ok = robocopy::exit_is_success(out.code);
    let mut message = format!("{src} → {dst} — {}", robocopy::describe_exit(out.code));
    if out.error_lines > 0 {
        message.push_str(&format!(" {} erreur(s) de copie signalée(s) par robocopy.", out.error_lines));
    }
    job.finish_with(ok, message.clone());
    CloneResult { success: ok, method: "Robocopy /E /B".into(), message, duration_secs, cancelled: false }
}

/// Vérifie que `dst` ne pointe pas vers le lecteur système (celui contenant
/// Windows) — écraser ce lecteur via robocopy corromprait l'installation en
/// cours d'exécution.
fn is_system_drive(dst: &str, system_drive: &str) -> bool {
    let dst_letter = dst.trim_end_matches(['\\', '/']).to_uppercase();
    let sys_letter = system_drive.trim_end_matches(['\\', '/']).to_uppercase();
    !sys_letter.is_empty() && dst_letter.starts_with(&sys_letter)
}

// ════════════════════════════════════════════════════════
//  Utilitaires internes
// ════════════════════════════════════════════════════════

/// Lecture des disques avec délai maximal : un Get-Disk/Get-Volume figé sur
/// un disque USB mourant ne bloque plus la page indéfiniment. decode_output
/// (via execute_system_command) : labels de volume FR accentués.
fn run_ps(script: &str) -> Option<String> {
    crate::maintenance::commands::execute_system_command(
        "powershell", &["-NoProfile", "-NonInteractive", "-Command", script], 90,
    ).ok().map(|o| o.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── parse_wbadmin_pct ─────────────────────────────────────────────────────

    #[test]
    fn parse_wbadmin_pct_extracts_percentage() {
        // wbadmin output format: "xxx copied (25%)"
        let line = "Creating a backup of volume C:, copied (25%)";
        assert_eq!(parse_wbadmin_pct(line), Some(25));
    }

    #[test]
    fn parse_wbadmin_pct_100_percent() {
        let line = "Backup operations completed, copied (100%)";
        assert_eq!(parse_wbadmin_pct(line), Some(100));
    }

    #[test]
    fn parse_wbadmin_pct_no_match_returns_none() {
        assert_eq!(parse_wbadmin_pct("No percentage here"), None);
        assert_eq!(parse_wbadmin_pct(""), None);
        // '%' sans chiffre devant
        assert_eq!(parse_wbadmin_pct("100 percent (%)"), None);
    }

    #[test]
    fn parse_wbadmin_pct_french_output() {
        // Sortie FR : "copié (25 %)" avec espace avant le %
        assert_eq!(parse_wbadmin_pct("Création d'une sauvegarde du volume (C:), copié (25 %)."), Some(25));
        assert_eq!(parse_wbadmin_pct("copié (100 %)"), Some(100));
    }

    // ── is_system_drive ───────────────────────────────────────────────────────
    // Régression : l'ancien check comparait dst à "C:" en dur, laissant passer
    // un robocopy destructeur vers le lecteur système sur une machine où
    // Windows n'est pas installé sur C: (installs personnalisés, multi-boot).

    #[test]
    fn system_drive_blocked_when_matches_env() {
        assert!(is_system_drive("C:\\", "C:"));
    }

    #[test]
    fn non_system_drive_allowed() {
        assert!(!is_system_drive("D:\\", "C:"));
    }

    #[test]
    fn custom_system_drive_letter_blocked() {
        // Windows installé sur D: (pas C:) — la vraie faille corrigée ici.
        assert!(is_system_drive("D:\\", "D:"));
        assert!(!is_system_drive("C:\\", "D:"));
    }

    #[test]
    fn case_insensitive_match() {
        assert!(is_system_drive("c:\\", "C:"));
    }

    // ── Garde-fous de la copie de volume ──────────────────────────────────────

    #[test]
    fn drive_letters_are_strict() {
        assert_eq!(drive_letter_strict("c"), Some('C'));
        assert_eq!(drive_letter_strict("D:"), Some('D'));
        assert_eq!(drive_letter_strict("E:\\"), Some('E'));
        assert_eq!(drive_letter_strict("D: -include:C:"), None);
        assert_eq!(drive_letter_strict("C:\\Users"), None);
        assert_eq!(drive_letter_strict(""), None);
    }

    #[test]
    fn clone_request_rules() {
        const GB: u64 = 1_073_741_824;
        assert_eq!(clone_request_verdict("C", "E", "C:", Some(100 * GB), Some(200 * GB)), Ok(('C', 'E')));
        assert!(clone_request_verdict("C", "c:", "C:", None, None).is_err(), "source = destination");
        assert!(clone_request_verdict("E", "C", "C:", None, None).is_err(), "lecteur Windows protégé");
        assert!(clone_request_verdict("E", "D", "D:", None, None).is_err(), "Windows installé ailleurs que C:");
        assert!(clone_request_verdict("C", "E", "C:", Some(300 * GB), Some(200 * GB)).is_err(), "espace insuffisant");
        assert!(clone_request_verdict("C", "E", "C:", None, Some(1)).is_ok(), "espace non mesurable : pas de refus inventé");
        assert!(clone_request_verdict("C:\\Windows", "E", "C:", None, None).is_err());
    }
}
