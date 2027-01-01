//! Réparation des associations de fichiers (.exe .com .bat .cmd .msi .reg .vbs) et réactivation
//! des outils Windows bloqués par stratégie ou par détournement (regedit, gestionnaire des tâches,
//! invite de commandes, msconfig, restauration système). Valeurs issues de la doc Windows.
use super::util::err;
use crate::error::NiTriTeError;
use serde::Serialize;

pub struct Assoc {
    pub ext: &'static str,
    pub progid: &'static str,
    pub label: &'static str,
    pub content_type: Option<&'static str>,
    pub open_cmd: &'static str,
}

pub const ASSOCS: [Assoc; 7] = [
    Assoc { ext: ".exe", progid: "exefile", label: "Application", content_type: Some("application/x-msdownload"), open_cmd: r#""%1" %*"# },
    Assoc { ext: ".com", progid: "comfile", label: "Application MS-DOS", content_type: Some("application/x-msdownload"), open_cmd: r#""%1" %*"# },
    Assoc { ext: ".bat", progid: "batfile", label: "Fichier de commandes Windows", content_type: None, open_cmd: r#""%1" %*"# },
    Assoc { ext: ".cmd", progid: "cmdfile", label: "Script de commandes Windows", content_type: None, open_cmd: r#""%1" %*"# },
    Assoc { ext: ".msi", progid: "Msi.Package", label: "Package Windows Installer", content_type: None, open_cmd: r#""%SystemRoot%\System32\msiexec.exe" /i "%1" %*"# },
    Assoc { ext: ".reg", progid: "regfile", label: "Entrées de Registre", content_type: Some("text/plain"), open_cmd: r#"regedit.exe "%1""# },
    Assoc { ext: ".vbs", progid: "VBSFile", label: "Fichier de script VBScript", content_type: None, open_cmd: r#""%SystemRoot%\System32\WScript.exe" "%1" %*"# },
];

#[derive(Debug, Serialize, Default)]
pub struct FixReport {
    pub fixed: u32,
    pub details: Vec<String>,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::borrow::Cow;
    use winreg::{enums::*, RegKey, RegValue};

    fn expand(s: &str) -> RegValue<'static> {
        let mut bytes: Vec<u8> = s.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect();
        bytes.shrink_to_fit();
        RegValue { bytes: Cow::Owned(bytes), vtype: REG_EXPAND_SZ }
    }

    fn set_str(k: &RegKey, name: &str, v: &str, rep: &mut FixReport) -> Result<(), NiTriTeError> {
        let cur: Option<String> = k.get_value(name).ok();
        if cur.as_deref() != Some(v) {
            k.set_value(name, &v).map_err(|e| err(format!("écriture registre : {e}")))?;
            rep.fixed += 1;
        }
        Ok(())
    }

    fn set_cmd(k: &RegKey, cmd: &str, rep: &mut FixReport) -> Result<(), NiTriTeError> {
        let cur: Option<String> = k.get_value("").ok();
        if cur.as_deref() != Some(cmd) {
            k.set_raw_value("", &expand(cmd)).map_err(|e| err(format!("écriture registre : {e}")))?;
            rep.fixed += 1;
        }
        Ok(())
    }

    pub fn fix_assoc(a: &Assoc, rep: &mut FixReport) -> Result<(), NiTriTeError> {
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let denied = |_| NiTriTeError::ElevationRequired("lancer Nitrite en administrateur".into());
        // Détournements utilisateur : surcharge HKCU\Software\Classes et choix UserChoice.
        for p in [format!(r"Software\Classes\{}", a.ext), format!(r"Software\Classes\{}", a.progid)] {
            if hkcu.open_subkey(&p).is_ok() && hkcu.delete_subkey_all(&p).is_ok() {
                rep.fixed += 1;
                rep.details.push(format!("surcharge utilisateur supprimée : HKCU\\{p}"));
            }
        }
        let fe = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{}\UserChoice", a.ext);
        if hkcu.delete_subkey_all(&fe).is_ok() {
            rep.fixed += 1;
            rep.details.push(format!("UserChoice réinitialisé pour {}", a.ext));
        }
        let (ext_k, _) = hklm.create_subkey_with_flags(format!(r"SOFTWARE\Classes\{}", a.ext), KEY_ALL_ACCESS).map_err(denied)?;
        set_str(&ext_k, "", a.progid, rep)?;
        if let Some(ct) = a.content_type { set_str(&ext_k, "Content Type", ct, rep)?; }
        let (pid, _) = hklm.create_subkey_with_flags(format!(r"SOFTWARE\Classes\{}", a.progid), KEY_ALL_ACCESS).map_err(denied)?;
        set_str(&pid, "", a.label, rep)?;
        let (open, _) = pid.create_subkey(r"shell\open\command").map_err(|e| err(e.to_string()))?;
        set_cmd(&open, a.open_cmd, rep)?;
        Ok(())
    }

    /// Réactive les outils bloqués ; renvoie la liste des corrections.
    pub fn unlock_tools(rep: &mut FixReport) {
        let pol_values: [(&str, &str); 6] = [
            (r"Software\Microsoft\Windows\CurrentVersion\Policies\System", "DisableRegistryTools"),
            (r"Software\Microsoft\Windows\CurrentVersion\Policies\System", "DisableTaskMgr"),
            (r"Software\Policies\Microsoft\Windows\System", "DisableCMD"),
            (r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer", "NoRun"),
            (r"SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore", "DisableSR"),
            (r"SOFTWARE\Policies\Microsoft\Windows NT\SystemRestore", "DisableConfig"),
        ];
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let r = RegKey::predef(root);
            let tag = if root == HKEY_LOCAL_MACHINE { "HKLM" } else { "HKCU" };
            for (path, val) in pol_values {
                if let Ok(k) = r.open_subkey_with_flags(path, KEY_ALL_ACCESS) {
                    if k.get_raw_value(val).is_ok() && k.delete_value(val).is_ok() {
                        rep.fixed += 1;
                        rep.details.push(format!("{tag}\\{path} : {val} supprimé"));
                    }
                }
            }
        }
        // Détournement par « débogueur » (Image File Execution Options) des outils d'administration.
        let ifeo = RegKey::predef(HKEY_LOCAL_MACHINE);
        for exe in ["taskmgr.exe", "regedit.exe", "cmd.exe", "msconfig.exe", "mmc.exe", "explorer.exe"] {
            let p = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\{exe}");
            if let Ok(k) = ifeo.open_subkey_with_flags(&p, KEY_ALL_ACCESS) {
                if k.get_raw_value("Debugger").is_ok() && k.delete_value("Debugger").is_ok() {
                    rep.fixed += 1;
                    rep.details.push(format!("débogueur détourné retiré pour {exe}"));
                }
            }
        }
    }
}

#[cfg(windows)]
pub fn fix(ext: &str) -> Result<FixReport, NiTriTeError> {
    let mut rep = FixReport::default();
    let list: Vec<&Assoc> = if ext.eq_ignore_ascii_case("all") {
        ASSOCS.iter().collect()
    } else {
        vec![ASSOCS.iter().find(|a| a.ext.eq_ignore_ascii_case(ext)).ok_or_else(|| err("extension non gérée"))?]
    };
    for a in list { imp::fix_assoc(a, &mut rep)?; }
    Ok(rep)
}
#[cfg(not(windows))]
pub fn fix(_: &str) -> Result<FixReport, NiTriTeError> { Err(err("Windows uniquement")) }

#[cfg(windows)]
pub fn unlock() -> FixReport { let mut r = FixReport::default(); imp::unlock_tools(&mut r); r }
#[cfg(not(windows))]
pub fn unlock() -> FixReport { FixReport::default() }

#[tauri::command]
pub async fn fix_file_association(ext: String) -> Result<FixReport, NiTriTeError> {
    tokio::task::spawn_blocking(move || fix(&ext)).await.map_err(|e| err(e.to_string()))?
}

#[tauri::command]
pub async fn unlock_windows_tools() -> Result<FixReport, NiTriTeError> {
    tokio::task::spawn_blocking(unlock).await.map_err(|e| err(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_complete_and_quoted() {
        for e in [".exe", ".com", ".bat", ".cmd", ".msi", ".reg", ".vbs"] {
            let a = ASSOCS.iter().find(|a| a.ext == e).expect(e);
            assert!(a.open_cmd.contains(r#""%1""#), "{e} doit citer %1 (chemins avec espaces)");
        }
        assert!(fix("txt").is_err());
    }
}
