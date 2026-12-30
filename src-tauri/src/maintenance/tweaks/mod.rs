//! Réglages Windows réversibles (debloat, confidentialité, performances…).
//! Le moteur et le catalogue sont dans [`core`] ; ce fichier fournit l'accès
//! réel à Windows et les commandes exposées à l'interface.

pub mod core;

use self::core::{catalog, is_protected, preset, Engine, Op, RawValue, Risk, Sys, Tweak};
use crate::error::NiTriTeError;
use crate::system::jobs;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Une seule opération sur les réglages à la fois (l'état est un fichier).
static ENGINE_LOCK: Mutex<()> = Mutex::new(());
/// Point de restauration déjà créé pendant cette session.
static RESTORE_POINT_DONE: AtomicBool = AtomicBool::new(false);

/// Préfixe du message d'erreur quand le point de restauration n'a pas pu être
/// créé : l'interface propose alors de continuer sans, en connaissance de cause.
pub const RESTORE_POINT_ERROR: &str = "POINT_RESTAURATION";

// ── Accès Windows ─────────────────────────────────────────────────────────────

pub struct WindowsSys;

/// Prélude des scripts du catalogue : même environnement que ForgeOpti
/// (winget retrouvé même s'il n'est pas dans le PATH du compte élevé).
const PS_PRELUDE: &str = r#"$ProgressPreference='SilentlyContinue'
if (-not (Get-Command winget -EA 0)) {
  $w = Get-ChildItem "$env:ProgramFiles\WindowsApps\Microsoft.DesktopAppInstaller_*_x64__8wekyb3d8bbwe\winget.exe" -EA 0 | Sort-Object FullName -Descending | Select-Object -First 1
  if ($w) { Set-Alias winget $w.FullName -Scope Global }
}
"#;

fn run_ps(script: &str, timeout_secs: u64) -> Result<String, String> {
    use crate::utils::ps::PsEsc;
    use base64::Engine as _;
    // $env:NITRITE_DATA : là où les commandes du catalogue rangent leurs
    // marqueurs d'annulation (voir `core::relocate_markers`).
    let data = data_dir();
    let _ = std::fs::create_dir_all(&data);
    let full = format!("$env:NITRITE_DATA='{}'\n{PS_PRELUDE}{script}", data.to_string_lossy().ps_esc());
    let utf16: Vec<u8> = full.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let out = crate::maintenance::commands::execute_system_command(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-OutputFormat", "Text", "-EncodedCommand", &encoded],
        timeout_secs,
    )
    .map_err(|e| e.to_string())?;
    if out.success {
        Ok(out.stdout)
    } else {
        let detail = if out.stderr.trim().is_empty() { out.stdout.trim() } else { out.stderr.trim() };
        let detail: String = detail.chars().take(400).collect();
        Err(format!("PowerShell (code {}) : {detail}", out.exit_code))
    }
}

/// `-TaskPath '\dossier\' -TaskName 'nom'` à partir du chemin complet.
fn task_args(path: &str) -> String {
    use crate::utils::ps::PsEsc;
    let cut = path.rfind('\\').map(|i| i + 1).unwrap_or(0);
    format!("-TaskPath '{}' -TaskName '{}'", path[..cut].ps_esc(), path[cut..].ps_esc())
}

#[cfg(target_os = "windows")]
mod reg {
    use super::RawValue;
    use winreg::enums::*;
    use winreg::{RegKey, RegValue};

    fn root(hive: &str) -> Result<RegKey, String> {
        match hive {
            "HKLM" => Ok(RegKey::predef(HKEY_LOCAL_MACHINE)),
            "HKCU" => Ok(RegKey::predef(HKEY_CURRENT_USER)),
            other => Err(format!("ruche non gérée : {other}")),
        }
    }

    fn type_from_u32(t: u32) -> Result<RegType, String> {
        Ok(match t {
            0 => REG_NONE,
            1 => REG_SZ,
            2 => REG_EXPAND_SZ,
            3 => REG_BINARY,
            4 => REG_DWORD,
            5 => REG_DWORD_BIG_ENDIAN,
            6 => REG_LINK,
            7 => REG_MULTI_SZ,
            8 => REG_RESOURCE_LIST,
            9 => REG_FULL_RESOURCE_DESCRIPTOR,
            10 => REG_RESOURCE_REQUIREMENTS_LIST,
            11 => REG_QWORD,
            other => return Err(format!("type de registre inconnu : {other}")),
        })
    }

    pub fn get(hive: &str, key: &str, name: &str) -> Result<Option<RawValue>, String> {
        let k = match root(hive)?.open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{hive}\\{key} : {e}")),
        };
        match k.get_raw_value(name) {
            Ok(v) => Ok(Some(RawValue { vtype: v.vtype as u32, bytes: v.bytes.to_vec() })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{hive}\\{key}\\{name} : {e}")),
        }
    }

    pub fn set(hive: &str, key: &str, name: &str, value: &RawValue) -> Result<(), String> {
        let (k, _) = root(hive)?
            .create_subkey_with_flags(key, KEY_WRITE | KEY_WOW64_64KEY)
            .map_err(|e| format!("{hive}\\{key} : {e}"))?;
        let raw = RegValue { vtype: type_from_u32(value.vtype)?, bytes: value.bytes.clone().into() };
        k.set_raw_value(name, &raw).map_err(|e| format!("{hive}\\{key}\\{name} : {e}"))
    }

    pub fn delete(hive: &str, key: &str, name: &str) -> Result<(), String> {
        let k = match root(hive)?.open_subkey_with_flags(key, KEY_WRITE | KEY_WOW64_64KEY) {
            Ok(k) => k,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("{hive}\\{key} : {e}")),
        };
        match k.delete_value(name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{hive}\\{key}\\{name} : {e}")),
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod reg {
    use super::RawValue;
    const NA: &str = "Disponible sous Windows uniquement";
    pub fn get(_: &str, _: &str, _: &str) -> Result<Option<RawValue>, String> { Err(NA.into()) }
    pub fn set(_: &str, _: &str, _: &str, _: &RawValue) -> Result<(), String> { Err(NA.into()) }
    pub fn delete(_: &str, _: &str, _: &str) -> Result<(), String> { Err(NA.into()) }
}

impl Sys for WindowsSys {
    fn reg_get(&self, hive: &str, key: &str, name: &str) -> Result<Option<RawValue>, String> {
        reg::get(hive, key, name)
    }
    fn reg_set(&self, hive: &str, key: &str, name: &str, value: &RawValue) -> Result<(), String> {
        reg::set(hive, key, name, value)
    }
    fn reg_delete(&self, hive: &str, key: &str, name: &str) -> Result<(), String> {
        reg::delete(hive, key, name)
    }
    fn task_state(&self, path: &str) -> Result<Option<String>, String> {
        let out = run_ps(&format!("(Get-ScheduledTask {} -ErrorAction SilentlyContinue).State", task_args(path)), 60)?;
        let s = out.trim();
        Ok((!s.is_empty()).then(|| s.to_string()))
    }
    fn task_set_enabled(&self, path: &str, enabled: bool) -> Result<(), String> {
        let verb = if enabled { "Enable-ScheduledTask" } else { "Disable-ScheduledTask" };
        run_ps(&format!("$ErrorActionPreference='Stop'; {verb} {} | Out-Null", task_args(path)), 60).map(|_| ())
    }
    fn ps(&self, script: &str) -> Result<String, String> {
        // Suppression d'application, fonctionnalité Windows : peut être long.
        run_ps(script, 1800)
    }
}

/// Identifiant de ce PC (MachineGuid de Windows) : range l'état par machine.
fn machine_id() -> String {
    reg::get("HKLM", "SOFTWARE\\Microsoft\\Cryptography", "MachineGuid")
        .ok()
        .flatten()
        .map(|v| {
            let units: Vec<u16> = v.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units).trim_end_matches('\0').trim().to_string()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "inconnu".to_string())
}

/// Dossier des réglages de CE PC, à côté de NiTriTe : aucune trace n'est
/// laissée sur la machine du client. Contrepartie assumée : un réglage
/// appliqué depuis une clé USB s'annule depuis cette même clé (le point de
/// restauration Windows reste le filet si la clé n'est plus là).
fn data_dir() -> PathBuf {
    crate::utils::paths::machine_data_dir(&machine_id()).join("reglages")
}

fn state_file() -> PathBuf {
    data_dir().join("etat.json")
}

fn windows_build() -> u32 {
    reg::get("HKLM", "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion", "CurrentBuildNumber")
        .ok()
        .flatten()
        .and_then(|v| {
            let units: Vec<u16> = v.bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units).trim_end_matches('\0').trim().parse().ok()
        })
        .unwrap_or(0)
}

/// Point de restauration Windows. La limite « un par 24 h » est levée le temps
/// de la création puis remise exactement comme elle était.
fn create_restore_point(label: &str) -> Result<(), String> {
    let label: String = label.chars().filter(|c| *c != '\'').collect();
    run_ps(
        &format!(
            r#"$k='HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore'
$o=(Get-ItemProperty $k -Name SystemRestorePointCreationFrequency -ErrorAction SilentlyContinue).SystemRestorePointCreationFrequency
Set-ItemProperty $k SystemRestorePointCreationFrequency 0 -Type DWord
try {{
  Enable-ComputerRestore -Drive "$env:SystemDrive\" -ErrorAction SilentlyContinue
  Checkpoint-Computer -Description '{label}' -RestorePointType MODIFY_SETTINGS -ErrorAction Stop
}} catch {{ Write-Output $_.Exception.Message; exit 1 }} finally {{
  if ($null -eq $o) {{ Remove-ItemProperty $k SystemRestorePointCreationFrequency -ErrorAction SilentlyContinue }}
  else {{ Set-ItemProperty $k SystemRestorePointCreationFrequency $o -Type DWord }}
}}"#
        ),
        600,
    )
    .map(|_| ())
}

// ── Vues pour l'interface ─────────────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct TweakView {
    pub id: String,
    pub category: String,
    pub name: String,
    pub description: String,
    pub risk: Risk,
    pub reboot: bool,
    pub gaming: bool,
    pub one_click: bool,
    /// Jamais présélectionné par un profil (impression, Bluetooth, partages, mises à jour, protection).
    pub protected: bool,
    /// Appliqué par NiTriTe sur ce PC : annulable.
    pub applied: bool,
    /// Valeurs de registre déjà en place sans que NiTriTe les ait posées
    /// (autre outil, stratégie). `None` : rien d'observable.
    pub in_place: Option<bool>,
    pub has_command: bool,
}

#[derive(Debug, Serialize)]
pub struct TweaksOverview {
    pub build: u32,
    pub state_file: String,
    pub tweaks: Vec<TweakView>,
}

#[derive(Debug, Serialize)]
pub struct TweakPreview {
    pub id: String,
    pub name: String,
    pub risk: Risk,
    pub reboot: bool,
    /// Une ligne par changement : emplacement, valeur actuelle, valeur visée.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TweakOutcome {
    pub id: String,
    pub name: String,
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct TweaksRun {
    /// "cree", "deja_cree", "ignore" (choix explicite) ou "sans_objet" (annulation).
    pub restore_point: String,
    pub results: Vec<TweakOutcome>,
    pub reboot_needed: bool,
    pub cancelled: bool,
}

fn load_catalog() -> Result<&'static [Tweak], NiTriTeError> {
    catalog().as_ref().map(|v| v.as_slice()).map_err(|e| NiTriTeError::System(format!("Catalogue de réglages invalide : {e}")))
}

/// Réglages demandés, dans l'ordre du catalogue. Un identifiant inconnu ou
/// hors de cette version de Windows fait tout refuser : rien n'est appliqué à moitié.
fn pick<'a>(all: &'a [Tweak], ids: &[String], build: u32) -> Result<Vec<&'a Tweak>, NiTriTeError> {
    if ids.is_empty() {
        return Err(NiTriTeError::System("Aucun réglage sélectionné.".into()));
    }
    for id in ids {
        match all.iter().find(|t| &t.id == id) {
            None => return Err(NiTriTeError::System(format!("Réglage inconnu : {id}"))),
            Some(t) if !t.fits_build(build) => {
                return Err(NiTriTeError::System(format!("« {} » ne concerne pas cette version de Windows (build {build}).", t.name)))
            }
            Some(_) => {}
        }
    }
    Ok(all.iter().filter(|t| ids.contains(&t.id)).collect())
}

fn overview() -> Result<TweaksOverview, NiTriTeError> {
    let all = load_catalog()?;
    let build = windows_build();
    let _guard = ENGINE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let engine = Engine::open(WindowsSys, &state_file());
    let tweaks = all
        .iter()
        .filter(|t| t.fits_build(build))
        .map(|t| {
            let applied = engine.is_applied(&t.id);
            TweakView {
                id: t.id.clone(),
                category: t.category.clone(),
                name: t.name.clone(),
                description: t.description.clone(),
                risk: t.risk,
                reboot: t.reboot,
                gaming: t.gaming,
                one_click: t.one_click,
                protected: is_protected(t),
                applied,
                in_place: if applied { None } else { engine.reg_in_place(t) },
                has_command: t.ops.iter().any(|o| matches!(o, Op::Cmd { .. })),
            }
        })
        .collect();
    Ok(TweaksOverview { build, state_file: state_file().display().to_string(), tweaks })
}

fn preview(ids: &[String]) -> Result<Vec<TweakPreview>, NiTriTeError> {
    let all = load_catalog()?;
    let picked = pick(all, ids, windows_build())?;
    let sys = WindowsSys;
    Ok(picked
        .into_iter()
        .map(|t| TweakPreview {
            id: t.id.clone(),
            name: t.name.clone(),
            risk: t.risk,
            reboot: t.reboot,
            lines: t
                .ops
                .iter()
                .map(|op| match op {
                    Op::Reg { hive, key, name, kind, value } => {
                        let target = RawValue::from_catalog(kind, value).map(|v| v.display()).unwrap_or_else(|e| e);
                        let current = match sys.reg_get(hive, key, name) {
                            Ok(Some(v)) => v.display(),
                            Ok(None) => "absente".to_string(),
                            Err(e) => format!("illisible ({e})"),
                        };
                        format!("{hive}\\{key}\\{name} : {current} → {target}")
                    }
                    Op::Task { path } => format!("Tâche planifiée {path} → désactivée"),
                    Op::Cmd { .. } => "Commande PowerShell (annulation prévue au catalogue)".to_string(),
                })
                .collect(),
        })
        .collect())
}

fn run_batch(app: &tauri::AppHandle, ids: Vec<String>, apply: bool, allow_advanced: bool, without_restore_point: bool) -> Result<TweaksRun, NiTriTeError> {
    let all = load_catalog()?;
    let picked = pick(all, &ids, windows_build())?;
    if apply && !allow_advanced {
        if let Some(t) = picked.iter().find(|t| t.risk == Risk::Avance) {
            return Err(NiTriTeError::System(format!(
                "« {} » est un réglage avancé : il doit être confirmé explicitement.", t.name
            )));
        }
    }
    let _guard = ENGINE_LOCK.lock().unwrap_or_else(|p| p.into_inner());

    let mut restore_point = "sans_objet".to_string();
    if apply {
        if RESTORE_POINT_DONE.load(Ordering::SeqCst) {
            restore_point = "deja_cree".into();
        } else if without_restore_point {
            restore_point = "ignore".into();
        } else {
            create_restore_point("NiTriTe - avant réglages")
                .map_err(|e| NiTriTeError::System(format!("{RESTORE_POINT_ERROR} : {e}")))?;
            RESTORE_POINT_DONE.store(true, Ordering::SeqCst);
            restore_point = "cree".into();
        }
    }

    let title = if apply { "Application des réglages Windows" } else { "Annulation des réglages Windows" };
    let job = jobs::start(app, "tweaks", title, false);
    job.set_total_items(picked.len() as u64);
    let mut engine = Engine::open(WindowsSys, &state_file());
    let mut results = Vec::with_capacity(picked.len());
    let mut cancelled = false;
    let mut reboot_needed = false;
    for t in &picked {
        // Arrêt demandé : on finit le réglage en cours, jamais au milieu d'un réglage.
        if job.checkpoint().is_err() {
            cancelled = true;
            break;
        }
        job.set_message(t.name.clone());
        let outcome = if apply { engine.apply(t) } else { engine.revert(t) };
        match outcome {
            Ok(()) => {
                reboot_needed |= t.reboot;
                results.push(TweakOutcome {
                    id: t.id.clone(),
                    name: t.name.clone(),
                    success: true,
                    message: if apply { "Appliqué et relu".into() } else { "Remis à l'état d'origine".into() },
                });
            }
            Err(e) => {
                job.add_warning();
                results.push(TweakOutcome { id: t.id.clone(), name: t.name.clone(), success: false, message: e });
            }
        }
        job.add_items(1);
    }
    let ok = results.iter().filter(|r| r.success).count();
    let failed = results.len() - ok;
    let verb = if apply { "appliqué(s)" } else { "annulé(s)" };
    let summary = format!("{ok} réglage(s) {verb}{}", if failed > 0 { format!(", {failed} en échec") } else { String::new() });
    if cancelled {
        job.cancelled(format!("Arrêté : {summary}, {} non traité(s)", picked.len() - results.len()));
    } else {
        job.finish_with(failed == 0, summary);
    }
    Ok(TweaksRun { restore_point, results, reboot_needed, cancelled })
}

// ── Commandes ─────────────────────────────────────────────────────────────────

#[tauri::command]
pub async fn tweaks_list() -> Result<TweaksOverview, NiTriTeError> {
    tokio::task::spawn_blocking(overview).await.map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
pub async fn tweaks_preview(ids: Vec<String>) -> Result<Vec<TweakPreview>, NiTriTeError> {
    tokio::task::spawn_blocking(move || preview(&ids)).await.map_err(|e| NiTriTeError::System(e.to_string()))?
}

/// Identifiants d'un profil (« oneclick », « gaming », « bureautique »,
/// « hybride », « confidentialite »). Simple présélection : rien n'est appliqué.
#[tauri::command]
pub async fn tweaks_preset(name: String) -> Result<Vec<String>, NiTriTeError> {
    let all = load_catalog()?;
    let build = tokio::task::spawn_blocking(windows_build).await.unwrap_or(0);
    Ok(preset(&name, all).into_iter().filter(|t| t.fits_build(build)).map(|t| t.id.clone()).collect())
}

#[tauri::command]
pub async fn tweaks_apply(app: tauri::AppHandle, ids: Vec<String>, allow_advanced: bool, without_restore_point: bool) -> Result<TweaksRun, NiTriTeError> {
    tokio::task::spawn_blocking(move || run_batch(&app, ids, true, allow_advanced, without_restore_point))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
pub async fn tweaks_revert(app: tauri::AppHandle, ids: Vec<String>) -> Result<TweaksRun, NiTriTeError> {
    tokio::task::spawn_blocking(move || run_batch(&app, ids, false, true, true))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_args_split_folder_and_name() {
        assert_eq!(
            task_args("\\Microsoft\\Windows\\Application Experience\\ProgramDataUpdater"),
            "-TaskPath '\\Microsoft\\Windows\\Application Experience\\' -TaskName 'ProgramDataUpdater'"
        );
        assert_eq!(task_args("\\Racine"), "-TaskPath '\\' -TaskName 'Racine'");
        assert_eq!(task_args("\\a\\l'b"), "-TaskPath '\\a\\' -TaskName 'l''b'");
    }

    #[test]
    fn unknown_or_empty_selection_is_refused_whole() {
        let all = load_catalog().unwrap();
        assert!(pick(all, &[], 22631).is_err());
        assert!(pick(all, &["tele.niveau-diagnostic".into(), "inexistant".into()], 22631).is_err());
        assert_eq!(pick(all, &["tele.niveau-diagnostic".into()], 22631).unwrap().len(), 1);
    }
}
