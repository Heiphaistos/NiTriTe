//! Gestion des périphériques (remplace le gestionnaire de périphériques) : liste, activer, désactiver,
//! redémarrer, désinstaller, détecter, sauvegarder les pilotes. S'appuie sur pnputil (outil Windows).
use super::util::{err, ps_json, run};
use crate::error::NiTriTeError;
use serde::Serialize;
use serde_json::Value;
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

#[derive(Serialize)]
pub struct ActionResult {
    pub ok: Vec<String>,
    pub failed: Vec<String>,
}

/// Instance ID PnP : `BUS\VID_xxxx&PID_xxxx\serie` — caractères sûrs seulement (pas d'espace de commande).
pub fn is_instance_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.contains('\\')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "\\&_-.{}#@ ".contains(c))
}

pub fn list(include_absent: bool) -> Result<Value, NiTriTeError> {
    let present = if include_absent { "" } else { "-PresentOnly" };
    ps_json(&format!(
        "ConvertTo-Json -InputObject @(Get-PnpDevice {present} | % {{ [pscustomobject]@{{ id=$_.InstanceId; name=$_.FriendlyName; class=$_.Class; manufacturer=$_.Manufacturer; status=[string]$_.Status; problem=[int]$_.ConfigManagerErrorCode; present=[bool]$_.Present }} }}) -Compress"
    ))
}

/// action : "enable" | "disable" | "restart" | "remove"
pub fn act(action: &str, ids: &[String]) -> Result<ActionResult, NiTriTeError> {
    let flag = match action {
        "enable" => "/enable-device",
        "disable" => "/disable-device",
        "restart" => "/restart-device",
        "remove" => "/remove-device",
        _ => return Err(err("action inconnue")),
    };
    if ids.iter().any(|i| !is_instance_id(i)) { return Err(err("identifiant de périphérique invalide")); }
    let mut r = ActionResult { ok: vec![], failed: vec![] };
    for id in ids {
        // pnputil rend 0 même quand l'appareil n'existe pas.
        let known = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(format!(r"SYSTEM\CurrentControlSet\Enum\{id}")).is_ok();
        match run("pnputil", &[flag, id]) {
            _ if !known => r.failed.push(id.clone()),
            Ok((0, _)) | Ok((3010, _)) => r.ok.push(id.clone()),
            _ => r.failed.push(id.clone()),
        }
    }
    Ok(r)
}

pub fn rescan() -> Result<(), NiTriTeError> {
    let (c, o) = run("pnputil", &["/scan-devices"])?;
    if c == 0 { Ok(()) } else { Err(err(format!("pnputil /scan-devices : {o}"))) }
}

/// Exporte tous les pilotes tiers du Driver Store dans `dir` (créé si besoin).
pub fn export_drivers(dir: &str) -> Result<String, NiTriTeError> {
    let p = std::path::Path::new(dir);
    if !p.is_absolute() { return Err(err("chemin absolu requis")); }
    std::fs::create_dir_all(p)?;
    let (c, o) = run("pnputil", &["/export-driver", "*", dir])?;
    if c == 0 { Ok(o.lines().last().unwrap_or("").to_string()) } else { Err(err(format!("export : {o}"))) }
}

macro_rules! blocking { ($e:expr) => { tokio::task::spawn_blocking(move || $e).await.map_err(|e| err(e.to_string()))? }; }
#[tauri::command] pub async fn dev_list(include_absent: bool) -> Result<Value, NiTriTeError> { blocking!(list(include_absent)) }
#[tauri::command] pub async fn dev_action(action: String, ids: Vec<String>) -> Result<ActionResult, NiTriTeError> { blocking!(act(&action, &ids)) }
#[tauri::command] pub async fn dev_rescan() -> Result<(), NiTriTeError> { blocking!(rescan()) }
#[tauri::command] pub async fn dev_export_drivers(dir: String) -> Result<String, NiTriTeError> { blocking!(export_drivers(&dir)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_id_validation() {
        assert!(is_instance_id(r"USB\VID_046D&PID_C534\5&2A1B3C&0&2"));
        assert!(is_instance_id(r"ACPI\PNP0303\4&1D2B3C4&0"));
        assert!(!is_instance_id(r"USB\x;calc"));
        assert!(!is_instance_id("pas-de-bus"));
        assert!(!is_instance_id(""));
    }

    #[test]
    fn lists_present_devices_read_only() {
        let v = list(false).unwrap();
        assert!(v.as_array().map_or(false, |a| !a.is_empty()));
    }
}
