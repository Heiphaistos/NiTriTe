//! Clonage disque à disque : toutes les partitions (EFI, réservée, Windows,
//! récupération, données ; NTFS, FAT32, exFAT) vers un disque plus grand ou
//! plus petit, interne ou en boîtier externe.
#[cfg(all(test, target_os = "windows"))]
mod e2e_tests;
#[cfg(target_os = "windows")]
pub mod exec;
#[cfg(target_os = "windows")]
pub mod files;
pub mod layout;
pub mod ntfs;
pub mod plan;
pub mod raw;

use crate::error::NiTriTeError;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct DiskView {
    #[serde(flatten)]
    pub disk: layout::DiskEntry,
    /// Pourquoi ce disque ne peut pas servir de source (sinon absent).
    pub source_refusal: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanView {
    pub plan: Option<plan::ClonePlan>,
    /// Pourquoi le clonage est impossible (cible refusée ou trop petite…).
    pub error: Option<String>,
    /// Texte à taper pour autoriser l'effacement de la cible.
    pub confirmation: String,
}

#[cfg(target_os = "windows")]
fn pick(disks: &[layout::DiskEntry], id: &str, role: &str) -> Result<layout::DiskEntry, NiTriTeError> {
    disks.iter().find(|d| d.id == id).cloned().ok_or_else(|| {
        NiTriTeError::CommandDenied(format!("Le disque {role} n'est plus reconnu (débranché ou remplacé). Actualisez la liste."))
    })
}

#[cfg(target_os = "windows")]
fn checked_plan(source: &layout::DiskEntry, target: &layout::DiskEntry) -> Result<plan::ClonePlan, String> {
    if let Some(why) = source.source_refusal() {
        return Err(format!("Source refusée : {why}"));
    }
    if let Some(why) = target.target_refusal(source) {
        return Err(format!("Cible refusée : {why}"));
    }
    plan::plan(&source.as_source(), target.size, target.sector_size)
}

#[tauri::command]
pub async fn disk_clone_inventory() -> Result<Vec<DiskView>, NiTriTeError> {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "windows")]
        {
            let disks = exec::inventory().map_err(NiTriTeError::System)?;
            Ok(disks.into_iter().map(|d| DiskView { source_refusal: d.source_refusal(), disk: d }).collect())
        }
        #[cfg(not(target_os = "windows"))]
        {
            Err(NiTriTeError::System("Disponible sous Windows uniquement.".into()))
        }
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
pub async fn disk_clone_plan(source_id: String, target_id: String) -> Result<PlanView, NiTriTeError> {
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            let disks = exec::inventory().map_err(NiTriTeError::System)?;
            let (source, target) = (pick(&disks, &source_id, "source")?, pick(&disks, &target_id, "cible")?);
            let confirmation = target.confirmation();
            Ok(match checked_plan(&source, &target) {
                Ok(p) => PlanView { plan: Some(p), error: None, confirmation },
                Err(e) => PlanView { plan: None, error: Some(e), confirmation },
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (source_id, target_id);
            Err(NiTriTeError::System("Disponible sous Windows uniquement.".into()))
        }
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[cfg(target_os = "windows")]
#[tauri::command]
pub async fn disk_clone_start(app: tauri::AppHandle, source_id: String, target_id: String, confirmation: String) -> Result<exec::CloneReport, NiTriTeError> {
    tokio::task::spawn_blocking(move || {
        // Tout est relu au dernier moment : rien ne repose sur ce que l'écran affichait.
        let disks = exec::inventory().map_err(NiTriTeError::System)?;
        let (source, target) = (pick(&disks, &source_id, "source")?, pick(&disks, &target_id, "cible")?);
        let plan = checked_plan(&source, &target).map_err(NiTriTeError::CommandDenied)?;
        if confirmation.trim() != target.confirmation() {
            return Err(NiTriTeError::CommandDenied(format!("Confirmation incorrecte : tapez « {} » pour autoriser l'effacement de ce disque.", target.confirmation())));
        }
        let title = format!("Clonage — disque {} ({}) vers disque {} ({})", source.number, source.name, target.number, target.name);
        let job = crate::system::jobs::start(&app, "disk-clone", &title, true);
        let report = exec::run_clone(&job, &source, &target, &plan);
        if report.cancelled {
            job.cancelled(report.message.clone());
        } else {
            job.finish_with(report.success, report.message.clone());
        }
        Ok(report)
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub async fn disk_clone_start(_app: tauri::AppHandle, _source_id: String, _target_id: String, _confirmation: String) -> Result<(), NiTriTeError> {
    Err(NiTriTeError::System("Disponible sous Windows uniquement.".into()))
}
