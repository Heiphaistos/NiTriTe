//! Exécution de robocopy sous le contrôle d'une opération suivie : progression
//! réelle (taille de chaque fichier copié), pause (suspension du processus),
//! arrêt, et lecture exacte du code de sortie.

use super::jobs::JobHandle;

/// Résultat d'une exécution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoboOutcome {
    /// Code de sortie de robocopy (-1 si le processus n'a pas pu être lancé ou suivi).
    pub code: i32,
    pub cancelled: bool,
    /// Lignes d'erreur vues dans la sortie (fichiers en échec).
    pub error_lines: u32,
    pub spawn_error: Option<String>,
}

/// Taille en octets d'un fichier listé par robocopy (options `/BYTES /NC
/// /NDL /NJH /NJS /NP`) : la ligne est « <tabulations><taille>\t<chemin> ».
/// Les lignes d'erreur commencent par une date, jamais par un nombre seul.
pub fn parse_file_line(line: &str) -> Option<u64> {
    let mut fields = line.split('\t').map(str::trim).filter(|f| !f.is_empty());
    let size = fields.next()?;
    let path = fields.next()?;
    if path.is_empty() || !size.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    size.parse().ok()
}

/// Ligne d'erreur robocopy : « AAAA/MM/JJ HH:MM:SS ERREUR 5 (0x00000005) … »
/// (le mot « ERREUR/ERROR » est traduit, le code entre parenthèses ne l'est pas).
pub fn is_error_line(line: &str) -> bool {
    let t = line.trim_start();
    t.len() > 19
        && t.as_bytes()[..4].iter().all(u8::is_ascii_digit)
        && t.as_bytes()[4] == b'/'
        && t.contains("(0x")
}

/// Le code de sortie de robocopy est un masque de bits :
/// 1 = fichiers copiés, 2 = fichiers en plus à destination, 4 = discordances,
/// 8 = certains fichiers ou dossiers n'ont pas pu être copiés, 16 = erreur fatale.
pub fn exit_is_success(code: i32) -> bool {
    (0..8).contains(&code)
}

/// Explication exacte du code de sortie.
pub fn describe_exit(code: i32) -> String {
    if code < 0 {
        return "robocopy ne s'est pas terminé normalement.".into();
    }
    if code == 0 {
        return "Rien à copier : la destination contenait déjà tous les fichiers.".into();
    }
    let mut parts = Vec::new();
    if code & 16 != 0 {
        parts.push("erreur fatale (accès refusé à la source ou à la destination, chemin invalide ou disque plein)");
    }
    if code & 8 != 0 {
        parts.push("certains fichiers ou dossiers n'ont PAS pu être copiés");
    }
    if code & 1 != 0 {
        parts.push("fichiers copiés");
    }
    if code & 4 != 0 {
        parts.push("discordances de type entre source et destination (fichier/dossier de même nom)");
    }
    if code & 2 != 0 {
        parts.push("la destination contient des fichiers absents de la source (conservés)");
    }
    if parts.is_empty() {
        return format!("Code de sortie robocopy inconnu : {code}.");
    }
    let mut s = parts.join(" ; ");
    if let Some(first) = s.get(..1) {
        s = first.to_uppercase() + &s[1..];
    }
    format!("{s} (code {code}).")
}

/// Options communes : sous-dossiers, mode sauvegarde, dates et attributs,
/// jonctions ignorées, sortie exploitable pour la progression.
/// `/XX` masque les fichiers « en plus » de la destination (jamais supprimés),
/// qui seraient sinon listés et comptés comme copiés.
pub const BASE_ARGS: &[&str] = &[
    "/E", "/B", "/DCOPY:DAT", "/COPY:DAT", "/XJ", "/XX",
    "/BYTES", "/NC", "/NDL", "/NJH", "/NJS", "/NP",
];

/// Lance robocopy et suit sa sortie jusqu'à la fin. L'opération doit avoir
/// reçu son total d'octets avant l'appel pour que le pourcentage soit publié.
#[cfg(target_os = "windows")]
pub fn run(job: &JobHandle, src: &str, dst: &str, extra_args: &[&str]) -> RoboOutcome {
    use std::io::{BufRead, BufReader};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let mut cmd = Command::new("robocopy");
    cmd.arg(src).arg(dst).args(BASE_ARGS).args(extra_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return RoboOutcome { code: -1, cancelled: false, error_lines: 0, spawn_error: Some(e.to_string()) }
        }
    };
    job.attach_process(child.id());

    let mut error_lines = 0u32;
    if let Some(out) = child.stdout.take() {
        let mut reader = BufReader::new(out);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match reader.read_until(b'\n', &mut raw) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    // Sortie en page de codes OEM : seuls chiffres, tabulations
                    // et « (0x » nous intéressent, tous ASCII.
                    let line = String::from_utf8_lossy(&raw);
                    if let Some(size) = parse_file_line(&line) {
                        job.add_bytes(size);
                        job.add_items(1);
                    } else if is_error_line(&line) {
                        error_lines += 1;
                        job.add_warning();
                    }
                }
            }
        }
    }
    let status = child.wait();
    job.detach_process();

    RoboOutcome {
        code: status.ok().and_then(|s| s.code()).unwrap_or(-1),
        cancelled: job.is_cancelled(),
        error_lines,
        spawn_error: None,
    }
}

#[cfg(not(target_os = "windows"))]
pub fn run(_job: &JobHandle, _src: &str, _dst: &str, _extra_args: &[&str]) -> RoboOutcome {
    RoboOutcome { code: -1, cancelled: false, error_lines: 0, spawn_error: Some("Non supporté hors Windows.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_lines_give_exact_sizes() {
        assert_eq!(parse_file_line("\t\t\t   1048576\tC:\\Users\\Client\\Documents\\rapport.docx\r\n"), Some(1_048_576));
        assert_eq!(parse_file_line("\t\t\t\t0\tD:\\vide.txt"), Some(0));
        assert_eq!(parse_file_line("\t   52428800000\tE:\\Vidéos\\film été.mkv"), Some(52_428_800_000));
    }

    #[test]
    fn other_lines_are_not_counted() {
        assert_eq!(parse_file_line(""), None);
        assert_eq!(parse_file_line("\r\n"), None);
        assert_eq!(parse_file_line("   ROBOCOPY     ::     Robust File Copy for Windows"), None);
        assert_eq!(parse_file_line("2024/01/15 12:00:00 ERREUR 5 (0x00000005) Copie du fichier C:\\x\\y.txt"), None);
        assert_eq!(parse_file_line("Accès refusé."), None);
        assert_eq!(parse_file_line("\t\t12 345\tC:\\a.txt"), None, "un nombre avec espace n'est pas une taille en octets");
        assert_eq!(parse_file_line("\t\t12345"), None, "taille sans chemin");
        assert_eq!(parse_file_line("\t1.5 m\tC:\\a.txt"), None, "tailles abrégées refusées (/BYTES attendu)");
    }

    #[test]
    fn error_lines_detected_in_any_language() {
        assert!(is_error_line("2024/01/15 12:00:00 ERREUR 5 (0x00000005) Copie du fichier C:\\x\\y.txt"));
        assert!(is_error_line("2024/01/15 12:00:00 ERROR 32 (0x00000020) Copying File C:\\x\\y.txt"));
        assert!(!is_error_line("\t\t\t   1048576\tC:\\a (0x1).txt"));
        assert!(!is_error_line("Accès refusé."));
    }

    #[test]
    fn exit_codes_are_bitmasks() {
        assert!(exit_is_success(0) && exit_is_success(1) && exit_is_success(3) && exit_is_success(7));
        assert!(!exit_is_success(8) && !exit_is_success(9) && !exit_is_success(16) && !exit_is_success(-1));
        assert!(describe_exit(0).contains("Rien à copier"));
        assert!(describe_exit(1).starts_with("Fichiers copiés"));
        let nine = describe_exit(9);
        assert!(nine.contains("PAS pu être copiés") && nine.contains("fichiers copiés"), "{nine}");
        assert!(describe_exit(16).contains("fatale"));
        assert!(describe_exit(24).contains("fatale") && describe_exit(24).contains("PAS pu"));
    }
}
