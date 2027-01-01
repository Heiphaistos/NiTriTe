//! Redémarrage / arrêt / veille programmés (shutdown.exe : rien d'installé, aucune tâche planifiée).
use super::util::{err, run};
use crate::error::NiTriTeError;

pub fn schedule(action: &str, seconds: u32, force: bool) -> Result<(), NiTriTeError> {
    let flag = match action { "restart" => "/r", "shutdown" => "/s", "logoff" => "/l", "hibernate" => "/h", _ => return Err(err("action inconnue")) };
    if !(1..=315_360_000).contains(&seconds) && action != "hibernate" { return Err(err("délai invalide")); }
    let t = seconds.to_string();
    let mut a: Vec<&str> = vec![flag];
    if flag == "/r" || flag == "/s" { a.extend(["/t", &t, "/c", "Planifié par NiTriTe"]); if force { a.push("/f"); } }
    let (code, out) = run("shutdown", &a)?;
    if code != 0 { return Err(err(format!("shutdown : {}", out.trim()))); }
    Ok(())
}

/// Annule un arrêt/redémarrage planifié (code 1116 = rien à annuler, pas une erreur).
pub fn cancel() -> Result<bool, NiTriTeError> { Ok(run("shutdown", &["/a"])?.0 == 0) }

#[tauri::command] pub async fn power_schedule(action: String, seconds: u32, force: bool) -> Result<(), NiTriTeError> { tokio::task::spawn_blocking(move || schedule(&action, seconds, force)).await.map_err(|e| err(e.to_string()))? }
#[tauri::command] pub async fn power_cancel() -> Result<bool, NiTriTeError> { tokio::task::spawn_blocking(cancel).await.map_err(|e| err(e.to_string()))? }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_without_running() {
        assert!(schedule("format", 10, false).is_err());
        assert!(schedule("restart", 0, false).is_err());
    }
}
