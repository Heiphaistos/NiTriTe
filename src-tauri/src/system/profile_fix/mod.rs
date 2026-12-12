//! profile_fix — réparation de profils Windows cassés (mode « profil seul »).
//!
//! Écrit à partir de la documentation Windows (ProfileList, CreateProfile, robocopy)
//! uniquement. Le compte (SID, mot de passe, lien Microsoft) n'est jamais touché :
//! l'ancien profil est mis de côté, Windows en recrée un neuf, les données sont recopiées.
//! Tout est réversible via `rollback_profile_fix` tant que l'ancien dossier existe.

pub(crate) mod repair;

use serde::{Deserialize, Serialize};
use crate::error::NiTriTeError;

pub(crate) const PROFILE_LIST: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList";

#[derive(Debug, Clone, Serialize, Default)]
pub struct ProfileEntry {
    pub sid: String,
    pub name: String,
    pub path: String,
    pub dir_exists: bool,
    /// Ruche chargée dans HKEY_USERS : session ouverte, réparation impossible.
    pub loaded: bool,
    pub is_current: bool,
    /// Valeur `State` de ProfileList (0 = sain ; bits 0x4/0x8/0x100… = anomalie).
    pub state: u32,
    pub has_bak_key: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RepairOptions {
    pub sid: String,
    /// Conserver %LocalAppData%\Packages (données des applis du Store).
    pub keep_packages: bool,
    /// Conserver %LocalAppData%\Microsoft\Windows (réglages système utilisateur).
    pub keep_windows: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepairReport {
    pub id: String,
    pub sid: String,
    pub old_dir_backup: String,
    pub new_dir: String,
    pub reg_backup: String,
    pub copied_ok: bool,
    pub robocopy_code: i32,
    pub log: Vec<String>,
}

#[cfg(windows)]
pub fn list_profiles_blocking() -> Result<Vec<ProfileEntry>, NiTriTeError> {
    use winreg::{enums::*, RegKey};
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let root = hklm
        .open_subkey(PROFILE_LIST)
        .map_err(|e| NiTriTeError::Registry(e.to_string()))?;
    let hku = RegKey::predef(HKEY_USERS);
    let current = std::env::var("USERPROFILE").unwrap_or_default().to_lowercase();
    let names: Vec<String> = root.enum_keys().filter_map(Result::ok).collect();
    let mut out = Vec::new();
    for k in names.iter().filter(|k| k.starts_with("S-1-5-21-") && !k.ends_with(".bak")) {
        let Ok(sub) = root.open_subkey(k) else { continue };
        let path: String = sub.get_value("ProfileImagePath").unwrap_or_default();
        let expanded = expand_env(&path);
        out.push(ProfileEntry {
            sid: k.clone(),
            name: expanded.rsplit(['\\', '/']).next().unwrap_or("").to_string(),
            dir_exists: std::path::Path::new(&expanded).is_dir(),
            loaded: hku.open_subkey(k).is_ok(),
            is_current: expanded.to_lowercase() == current,
            state: sub.get_value("State").unwrap_or(0),
            has_bak_key: names.iter().any(|n| n == &format!("{k}.bak")),
            path: expanded,
        });
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn list_profiles_blocking() -> Result<Vec<ProfileEntry>, NiTriTeError> {
    Err(NiTriTeError::System("Windows uniquement".into()))
}

/// Remplace les `%VAR%` d'un chemin (ProfileImagePath est REG_EXPAND_SZ).
pub(crate) fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) => match std::env::var(&after[..j]) {
                Ok(v) => { out.push_str(&v); rest = &after[j + 1..]; }
                Err(_) => { out.push('%'); rest = after; }
            },
            None => { out.push('%'); rest = after; }
        }
    }
    out.push_str(rest);
    out
}

#[tauri::command]
pub async fn list_windows_profiles() -> Result<Vec<ProfileEntry>, NiTriTeError> {
    tokio::task::spawn_blocking(list_profiles_blocking)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
pub async fn repair_windows_profile(opts: RepairOptions, window: tauri::Window) -> Result<RepairReport, NiTriTeError> {
    tokio::task::spawn_blocking(move || repair::repair_profile(&opts, &window))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
pub async fn list_profile_fix_reports() -> Result<Vec<RepairReport>, NiTriTeError> {
    tokio::task::spawn_blocking(repair::list_reports)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))
}

#[tauri::command]
pub async fn rollback_windows_profile(id: String) -> Result<String, NiTriTeError> {
    tokio::task::spawn_blocking(move || repair::rollback(&id))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::expand_env;

    #[test]
    fn expand_known_and_unknown() {
        std::env::set_var("NTR_TEST_X", r"C:\Users");
        assert_eq!(expand_env(r"%NTR_TEST_X%\bob"), r"C:\Users\bob");
        assert_eq!(expand_env(r"%NTR_NOPE_Y%\bob"), r"%NTR_NOPE_Y%\bob");
        assert_eq!(expand_env("100%"), "100%");
    }
}
