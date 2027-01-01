//! Santé des disques (S.M.A.R.T. / compteurs de fiabilité), optimisation (TRIM/défrag) et analyse en
//! LECTURE SEULE. Aucune réparation en écriture (chkdsk /f /r) : règle « jamais toucher aux disques ».
use super::util::{err, ps_json};
use crate::error::NiTriTeError;
use serde_json::Value;

pub fn drive_letter_ok(s: &str) -> bool { s.len() == 1 && s.chars().all(|c| c.is_ascii_alphabetic()) }

pub fn list() -> Result<Value, NiTriTeError> {
    ps_json("ConvertTo-Json -InputObject @(Get-PhysicalDisk | % { $r=$_ | Get-StorageReliabilityCounter -ErrorAction SilentlyContinue; [pscustomobject]@{ id=$_.DeviceId; model=$_.FriendlyName; serial=$_.SerialNumber; media=[string]$_.MediaType; bus=[string]$_.BusType; size=[int64]$_.Size; health=[string]$_.HealthStatus; operational=[string]$_.OperationalStatus; temperature=$r.Temperature; wear=$r.Wear; power_on_hours=$r.PowerOnHours; read_errors=$r.ReadErrorsTotal; write_errors=$r.WriteErrorsTotal } }) -Compress")
}

/// Analyse en lecture seule du volume (aucune écriture, aucun correctif).
pub fn scan_readonly(letter: &str) -> Result<Value, NiTriTeError> {
    if !drive_letter_ok(letter) { return Err(err("lettre de lecteur invalide")); }
    ps_json(&format!("ConvertTo-Json -InputObject ([pscustomobject]@{{ result=[string](Repair-Volume -DriveLetter {letter} -Scan) }}) -Compress"))
}

/// TRIM pour un SSD, défragmentation pour un disque dur (Windows choisit selon le type de média).
pub fn optimize(letter: &str) -> Result<(), NiTriTeError> {
    if !drive_letter_ok(letter) { return Err(err("lettre de lecteur invalide")); }
    ps_json(&format!("Optimize-Volume -DriveLetter {letter} -ErrorAction Stop | Out-Null")).map(|_| ())
}

macro_rules! blocking { ($e:expr) => { tokio::task::spawn_blocking(move || $e).await.map_err(|e| err(e.to_string()))? }; }
#[tauri::command] pub async fn disk_health_list() -> Result<Value, NiTriTeError> { blocking!(list()) }
#[tauri::command] pub async fn disk_scan_readonly(letter: String) -> Result<Value, NiTriTeError> { blocking!(scan_readonly(&letter)) }
#[tauri::command] pub async fn disk_optimize(letter: String) -> Result<(), NiTriTeError> { blocking!(optimize(&letter)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letter_validation() {
        assert!(drive_letter_ok("C"));
        assert!(!drive_letter_ok("C:"));
        assert!(!drive_letter_ok("C; calc"));
        assert!(scan_readonly("1").is_err());
    }

    #[test]
    fn lists_disks_read_only() {
        let v = list().unwrap();
        assert!(v.as_array().map_or(false, |a| !a.is_empty()));
    }
}
