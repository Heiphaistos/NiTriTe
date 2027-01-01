//! Gestion de Windows Update : recherche, installation, masquage, désinstallation, historique,
//! blocage par stratégie / service. Passe par l'API COM Windows Update Agent (documentée).
use super::util::{err, is_guid, ps_json};
use crate::error::NiTriTeError;
use serde_json::Value;

const SESSION: &str = "$s=New-Object -ComObject Microsoft.Update.Session;";

fn guids(ids: &[String]) -> Result<String, NiTriTeError> {
    if ids.is_empty() || ids.iter().any(|i| !is_guid(i)) { return Err(err("identifiants de mise à jour invalides")); }
    Ok(ids.iter().map(|i| format!("'{i}'")).collect::<Vec<_>>().join(","))
}

/// kind : "available" | "hidden" | "installed"
pub fn search(kind: &str) -> Result<Value, NiTriTeError> {
    let crit = match kind {
        "available" => "IsInstalled=0 and IsHidden=0",
        "hidden" => "IsHidden=1",
        "installed" => "IsInstalled=1",
        _ => return Err(err("type de recherche inconnu")),
    };
    ps_json(&format!(
        "{SESSION} $r=$s.CreateUpdateSearcher().Search('{crit}'); ConvertTo-Json -InputObject @($r.Updates | % {{ [pscustomobject]@{{ id=$_.Identity.UpdateID; title=$_.Title; kb=($_.KBArticleIDs -join ','); size=[int64]$_.MaxDownloadSize; reboot=[bool]$_.RebootRequired; optional=(-not $_.IsMandatory); uninstallable=[bool]$_.IsUninstallable; hidden=[bool]$_.IsHidden }} }}) -Compress"
    ))
}

pub fn set_hidden(ids: &[String], hidden: bool) -> Result<Value, NiTriTeError> {
    let g = guids(ids)?;
    let flag = if hidden { "$true" } else { "$false" };
    ps_json(&format!(
        "{SESSION} $ids=@({g}); $r=$s.CreateUpdateSearcher().Search('IsInstalled=0 or IsHidden=1'); $n=0; foreach($u in $r.Updates){{ if($ids -contains $u.Identity.UpdateID){{ $u.IsHidden={flag}; $n++ }} }}; @{{changed=$n}} | ConvertTo-Json -Compress"
    ))
}

pub fn install(ids: &[String]) -> Result<Value, NiTriTeError> {
    let g = guids(ids)?;
    ps_json(&format!(
        "{SESSION} $ids=@({g}); $r=$s.CreateUpdateSearcher().Search('IsInstalled=0 and IsHidden=0'); $c=New-Object -ComObject Microsoft.Update.UpdateColl; foreach($u in $r.Updates){{ if($ids -contains $u.Identity.UpdateID){{ if(-not $u.EulaAccepted){{ $u.AcceptEula() }}; [void]$c.Add($u) }} }}; if($c.Count -eq 0){{ @{{installed=0;reboot=$false}} | ConvertTo-Json -Compress; exit 0 }}; $d=$s.CreateUpdateDownloader(); $d.Updates=$c; [void]$d.Download(); $i=$s.CreateUpdateInstaller(); $i.Updates=$c; $res=$i.Install(); @{{installed=$c.Count;result=[int]$res.ResultCode;reboot=[bool]$res.RebootRequired}} | ConvertTo-Json -Compress"
    ))
}

pub fn uninstall(ids: &[String]) -> Result<Value, NiTriTeError> {
    let g = guids(ids)?;
    ps_json(&format!(
        "{SESSION} $ids=@({g}); $r=$s.CreateUpdateSearcher().Search('IsInstalled=1'); $c=New-Object -ComObject Microsoft.Update.UpdateColl; foreach($u in $r.Updates){{ if(($ids -contains $u.Identity.UpdateID) -and $u.IsUninstallable){{ [void]$c.Add($u) }} }}; if($c.Count -eq 0){{ @{{removed=0;reboot=$false}} | ConvertTo-Json -Compress; exit 0 }}; $i=$s.CreateUpdateInstaller(); $i.Updates=$c; $res=$i.Uninstall(); @{{removed=$c.Count;result=[int]$res.ResultCode;reboot=[bool]$res.RebootRequired}} | ConvertTo-Json -Compress"
    ))
}

pub fn history() -> Result<Value, NiTriTeError> {
    ps_json(&format!(
        "{SESSION} $h=$s.CreateUpdateSearcher(); $n=$h.GetTotalHistoryCount(); ConvertTo-Json -InputObject @($h.QueryHistory(0,[math]::Min($n,200)) | % {{ [pscustomobject]@{{ title=$_.Title; date=$_.Date.ToString('s'); result=[int]$_.ResultCode }} }}) -Compress"
    ))
}

#[derive(serde::Serialize)]
pub struct WuState {
    pub policy_disabled: bool,
    pub service_start: String,
}

/// Lit l'état du blocage (stratégie NoAutoUpdate et type de démarrage du service wuauserv).
pub fn state() -> Result<WuState, NiTriTeError> {
    use winreg::{enums::*, RegKey};
    let policy = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU")
        .and_then(|k| k.get_value::<u32, _>("NoAutoUpdate"))
        .map(|v| v == 1)
        .unwrap_or(false);
    let start = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\CurrentControlSet\Services\wuauserv")
        .and_then(|k| k.get_value::<u32, _>("Start"))
        .map(|v| match v { 2 => "automatique", 3 => "manuel", 4 => "désactivé", _ => "autre" })
        .unwrap_or("inconnu");
    Ok(WuState { policy_disabled: policy, service_start: start.into() })
}

/// Active/retire la stratégie « pas de mise à jour automatique ».
pub fn set_policy_disabled(on: bool) -> Result<(), NiTriTeError> {
    use winreg::{enums::*, RegKey};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let denied = |_| NiTriTeError::ElevationRequired("administrateur requis".into());
    if on {
        let (k, _) = hklm.create_subkey(r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU").map_err(denied)?;
        k.set_value("NoAutoUpdate", &1u32).map_err(|e| err(e.to_string()))
    } else if let Ok(k) = hklm.open_subkey_with_flags(r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU", KEY_ALL_ACCESS) {
        let _ = k.delete_value("NoAutoUpdate");
        Ok(())
    } else { Ok(()) }
}

/// "disabled" | "manual" | "automatic". Arrête aussi le service quand on le désactive.
pub fn set_service(mode: &str) -> Result<(), NiTriTeError> {
    let (start, stop) = match mode { "disabled" => ("disabled", true), "manual" => ("demand", false), "automatic" => ("delayed-auto", false), _ => return Err(err("mode inconnu")) };
    let (c, o) = super::util::run("sc", &["config", "wuauserv", &format!("start={start}")])?;
    if c != 0 { return Err(err(format!("sc config : {o}"))); }
    if stop { let _ = super::util::run("net", &["stop", "wuauserv"]); }
    Ok(())
}

macro_rules! blocking { ($e:expr) => { tokio::task::spawn_blocking(move || $e).await.map_err(|e| err(e.to_string()))? }; }
#[tauri::command] pub async fn wau_search(kind: String) -> Result<Value, NiTriTeError> { blocking!(search(&kind)) }
#[tauri::command] pub async fn wau_set_hidden(ids: Vec<String>, hidden: bool) -> Result<Value, NiTriTeError> { blocking!(set_hidden(&ids, hidden)) }
#[tauri::command] pub async fn wau_install(ids: Vec<String>) -> Result<Value, NiTriTeError> { blocking!(install(&ids)) }
#[tauri::command] pub async fn wau_uninstall(ids: Vec<String>) -> Result<Value, NiTriTeError> { blocking!(uninstall(&ids)) }
#[tauri::command] pub async fn wau_history() -> Result<Value, NiTriTeError> { blocking!(history()) }
#[tauri::command] pub async fn wau_state() -> Result<WuState, NiTriTeError> { blocking!(state()) }
#[tauri::command] pub async fn wau_set_policy(disabled: bool) -> Result<(), NiTriTeError> { blocking!(set_policy_disabled(disabled)) }
#[tauri::command] pub async fn wau_set_service(mode: String) -> Result<(), NiTriTeError> { blocking!(set_service(&mode)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_guid_ids() {
        assert!(guids(&["x'; calc; '".into()]).is_err());
        assert!(guids(&[]).is_err());
        assert!(guids(&["0f6d9f2e-1b7c-4c1a-9d8e-2a3b4c5d6e7f".into()]).is_ok());
    }

    #[test]
    fn reads_state_without_changing_anything() {
        let s = state().unwrap();
        assert!(["automatique", "manuel", "désactivé", "autre", "inconnu"].contains(&s.service_start.as_str()));
    }
}
