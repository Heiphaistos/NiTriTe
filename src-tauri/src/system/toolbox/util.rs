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
