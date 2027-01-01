//! Tests destructifs : exécutés UNIQUEMENT dans Windows Sandbox (voir util::sandbox_only).
//! Lancement : `nitrite_lib-*.exe --ignored sandbox --test-threads=1` depuis le .wsb de scripts/sandbox.
#![cfg(all(test, windows))]
use super::util::{ps_json, run, sandbox_only};
use super::{devices, duplicates, ext_fixer, user_manager as um};
use crate::system::profile_fix::{repair, RepairOptions};
use std::fs;
use std::path::Path;
use winreg::{enums::*, RegKey};

fn sid_of(user: &str) -> String {
    ps_json(&format!("(Get-LocalUser '{user}').SID.Value | ConvertTo-Json -Compress")).unwrap().as_str().unwrap().to_string()
}

#[test]
#[ignore]
fn sandbox_user_lifecycle() {
    sandbox_only();
    um::create_user("ntrtesté1", "Tmp-Pass-12345", false).unwrap();
    let u = um::list_users().unwrap().into_iter().find(|u| u.name == "ntrtesté1").expect("créé");
    assert!(!u.is_admin && !u.disabled);
    um::set_flags("ntrtesté1", true, false, true, true, false).unwrap();
    let u = um::list_users().unwrap().into_iter().find(|u| u.name == "ntrtesté1").unwrap();
    assert!(u.disabled && u.password_cant_change && u.password_never_expires);
    um::set_full_name("ntrtesté1", "Élodie Noël").unwrap();
    um::set_privilege("ntrtesté1", "admin").unwrap();
    assert!(um::list_users().unwrap().iter().any(|u| u.name == "ntrtesté1" && u.is_admin));
    um::set_privilege("ntrtesté1", "standard").unwrap();
    assert!(um::list_users().unwrap().iter().any(|u| u.name == "ntrtesté1" && !u.is_admin));
    um::set_password("ntrtesté1", "Autre-Pass-67890").unwrap();
    um::hide_on_logon("ntrtesté1", true).unwrap();
    assert!(um::list_users().unwrap().iter().any(|u| u.name == "ntrtesté1" && u.hidden_on_logon));
    um::hide_on_logon("ntrtesté1", false).unwrap();
    assert!(um::create_user("ntrtesté1", "x", false).is_err(), "doublon refusé");
    um::delete_user("ntrtesté1").unwrap();
    assert!(!um::list_users().unwrap().iter().any(|u| u.name == "ntrtesté1"));
}

#[test]
#[ignore]
fn sandbox_profile_repair_and_rollback() {
    sandbox_only();
    um::create_user("Hélène Ntr", "Tmp-Pass-12345", false).unwrap();
    let sid = sid_of("Hélène Ntr");
    let dir = repair::create_profile(&sid, "Hélène Ntr").expect("CreateProfile");
    let keep = dir.join("Documents").join("Été à Noël.txt");
    fs::create_dir_all(keep.parent().unwrap()).unwrap();
    fs::write(&keep, b"important").unwrap();
    let pk = dir.join(r"AppData\Local\Packages\x\a.txt");
    fs::create_dir_all(pk.parent().unwrap()).unwrap();
    fs::write(&pk, b"store").unwrap();

    let mut log = vec![];
    let rep = repair::repair_profile_with(&RepairOptions { sid: sid.clone(), keep_packages: false, keep_windows: false }, &mut |m| log.push(m.to_string())).expect("réparation");
    assert!(rep.copied_ok, "robocopy {}: {:?}", rep.robocopy_code, rep.log);
    assert_eq!(fs::read(dir.join(r"Documents\Été à Noël.txt")).unwrap(), b"important", "données recopiées");
    assert!(!dir.join(r"AppData\Local\Packages\x\a.txt").exists(), "Packages exclu par défaut");
    assert!(Path::new(&rep.old_dir_backup).join("Documents").is_dir(), "ancien dossier conservé");
    assert!(dir.join("NTUSER.DAT").is_file(), "ruche neuve");
    assert!(RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(format!(r"{}\{sid}", crate::system::profile_fix::PROFILE_LIST)).is_ok(), "ProfileList recréé");
    assert!(log.len() >= 6);

    let msg = repair::rollback(&rep.id).expect("rollback");
    assert!(msg.contains("restauré"));
    assert_eq!(fs::read(dir.join(r"Documents\Été à Noël.txt")).unwrap(), b"important");
    assert!(dir.join(r"AppData\Local\Packages\x\a.txt").exists(), "ancien profil complet restauré");

    // Garde-fous
    assert!(repair::repair_profile_with(&RepairOptions { sid: "S-1-5-21-1 & calc".into(), keep_packages: false, keep_windows: false }, &mut |_| {}).is_err());
    um::delete_user("Hélène Ntr").unwrap();
}

#[test]
#[ignore]
fn sandbox_ext_fixer_repairs_broken_and_hijacked() {
    sandbox_only();
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    // casse .bat : commande ouverte détournée
    let (k, _) = hklm.create_subkey(r"SOFTWARE\Classes\batfile\shell\open\command").unwrap();
    k.set_value("", &"calc.exe").unwrap();
    // détournement utilisateur
    let (u, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Software\Classes\.bat").unwrap();
    u.set_value("", &"evilfile").unwrap();
    let r = ext_fixer::fix(".bat").unwrap();
    assert!(r.fixed >= 2, "{:?}", r);
    let cmd: String = hklm.open_subkey(r"SOFTWARE\Classes\batfile\shell\open\command").unwrap().get_value("").unwrap();
    assert_eq!(cmd, r#""%1" %*"#);
    assert!(RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Software\Classes\.bat").is_err(), "surcharge HKCU supprimée");
    // idempotent
    assert_eq!(ext_fixer::fix(".bat").unwrap().fixed, 0);

    // outils bloqués
    let (p, _) = hklm.create_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System").unwrap();
    p.set_value("DisableRegistryTools", &1u32).unwrap();
    p.set_value("DisableTaskMgr", &1u32).unwrap();
    let (i, _) = hklm.create_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe").unwrap();
    i.set_value("Debugger", &"calc.exe").unwrap();
    let r = ext_fixer::unlock();
    assert!(r.fixed >= 3, "{:?}", r);
    assert!(p.get_raw_value("DisableRegistryTools").is_err() && i.get_raw_value("Debugger").is_err());
}

#[test]
#[ignore]
fn sandbox_duplicates_recycle() {
    sandbox_only();
    let t = std::env::temp_dir().join("ntr-dups");
    let _ = fs::remove_dir_all(&t);
    fs::create_dir_all(&t).unwrap();
    for n in ["a.bin", "b.bin"] { fs::write(t.join(n), vec![7u8; 4096]).unwrap(); }
    let o = duplicates::DupOptions { folders: vec![t.to_string_lossy().into()], recursive: true, extensions: vec![], same_name: false, content: duplicates::Content::Full, include_empty: false };
    let g = duplicates::find(&o).unwrap();
    assert_eq!(g[0].files.len(), 2);
    let victim = g[0].files[1].path.clone();
    let r = duplicates::delete(&[victim.clone()], true);
    assert_eq!(r.deleted, vec![victim.clone()], "{:?}", r.failed);
    assert!(!Path::new(&victim).exists());
}

#[test]
#[ignore]
fn sandbox_devices_graceful() {
    sandbox_only();
    assert!(!devices::list(false).unwrap().as_array().unwrap().is_empty());
    let r = devices::act("enable", &[r"ROOT\NTRNOPE\0000".to_string()]).unwrap();
    assert!(r.ok.is_empty() && r.failed.len() == 1);
    assert!(devices::act("enable", &["x;calc".to_string()]).is_err());
    let (c, _) = run("pnputil", &["/enum-devices", "/connected"]).unwrap();
    assert_eq!(c, 0);
}
