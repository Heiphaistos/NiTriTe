//! Utilitaires communs aux outils : exécution sans fenêtre, erreurs.
use crate::error::NiTriTeError;
use crate::maintenance::commands::decode_output;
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
    // reg, robocopy, pnputil écrivent en codepage OEM : from_utf8_lossy casserait les accents.
    let text = format!("{}{}", decode_output(&o.stdout), decode_output(&o.stderr));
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

/// Garde-fou des tests destructifs : seulement sur une machine jetable, Windows Sandbox (compte
/// WDAGUtilityAccount) ou machine hébergée par GitHub, détruite après le travail.
pub fn sandbox_only() {
    let v = |k: &str| std::env::var(k).unwrap_or_default();
    let jetable = v("USERNAME").eq_ignore_ascii_case("WDAGUtilityAccount")
        || (v("GITHUB_ACTIONS") == "true" && v("RUNNER_ENVIRONMENT") == "github-hosted");
    assert!(jetable, "test destructif refusé hors machine jetable (utilisateur : {})", v("USERNAME"));
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn console_output_keeps_accents() {
        // cmd écrit en OEM dans un tube : « é » y vaut 0x82 (CP850), pas de l'UTF-8.
        let (code, out) = run("cmd", &["/D", "/C", "echo Hélène à Noël"]).unwrap();
        assert_eq!((code, out.trim()), (0, "Hélène à Noël"));
    }

    #[test]
    fn powershell_json_keeps_accents() {
        assert_eq!(ps_json("'Élodie Noël' | ConvertTo-Json -Compress").unwrap(), "Élodie Noël");
    }
}
