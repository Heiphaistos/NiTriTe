//! Utilitaires communs aux outils : exécution sans fenêtre, erreurs.
use crate::error::NiTriTeError;
use std::process::Command;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub fn err(msg: impl Into<String>) -> NiTriTeError {
    NiTriTeError::System(msg.into())
}

/// Lance un exécutable sans fenêtre console ; renvoie (code, sortie stdout+stderr).
pub fn run(cmd: &str, args: &[&str]) -> Result<(i32, String), NiTriTeError> {
    let mut c = Command::new(cmd);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let o = c.output().map_err(|e| err(format!("{cmd}: {e}")))?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    Ok((o.status.code().unwrap_or(-1), text))
}

/// Exécute un script PowerShell (sans profil, sans fenêtre) et renvoie sa sortie JSON.
/// Le script doit se terminer par `| ConvertTo-Json -Compress` (ou ne rien afficher).
pub fn ps_json(script: &str) -> Result<serde_json::Value, NiTriTeError> {
    let wrapped = format!(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.Encoding]::UTF8; {script}"
    );
    let (code, out) = run("powershell", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &wrapped])?;
    if code != 0 {
        return Err(err(format!("PowerShell : {}", out.lines().next().unwrap_or("erreur"))));
    }
    let t = out.trim();
    if t.is_empty() { return Ok(serde_json::Value::Null); }
    serde_json::from_str(t).map_err(|e| err(format!("sortie PowerShell illisible : {e}")))
}

/// Identifiant d'update Windows (GUID) : refuse tout ce qui pourrait être injecté dans un script.
pub fn is_guid(s: &str) -> bool {
    s.len() == 36 && s.chars().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// Garde-fou des tests destructifs : ils ne tournent QUE dans Windows Sandbox (compte WDAGUtilityAccount).
pub fn sandbox_only() {
    let u = std::env::var("USERNAME").unwrap_or_default();
    assert!(u.eq_ignore_ascii_case("WDAGUtilityAccount"), "test destructif refusé hors Windows Sandbox (utilisateur : {u})");
}
