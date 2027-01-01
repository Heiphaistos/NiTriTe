//! Gestion des comptes Windows locaux (liste, droits, état, mot de passe, création, suppression).
//! API netapi32 appelée directement ; aucun processus externe.
#![cfg(windows)]
use super::netapi::*;
use super::util::err;
use crate::error::NiTriTeError;
use serde::Serialize;

const ADMINS_RID: u32 = 544;
const USERS_RID: u32 = 545;
const GUESTS_RID: u32 = 546;
const NERR_SUCCESS: u32 = 0;

#[derive(Debug, Clone, Serialize)]
pub struct LocalUser {
    pub name: String,
    pub full_name: String,
    pub comment: String,
    pub disabled: bool,
    pub locked: bool,
    pub password_not_required: bool,
    pub password_cant_change: bool,
    pub password_never_expires: bool,
    pub is_admin: bool,
    pub is_guest: bool,
    pub hidden_on_logon: bool,
}

fn check(code: u32, what: &str) -> Result<(), NiTriTeError> {
    match code {
        NERR_SUCCESS => Ok(()),
        5 => Err(NiTriTeError::ElevationRequired(format!("{what} : accès refusé (administrateur requis)"))),
        2224 => Err(err(format!("{what} : ce compte existe déjà"))),
        2221 => Err(err(format!("{what} : compte introuvable"))),
        2245 => Err(err(format!("{what} : mot de passe refusé par la stratégie (longueur/complexité)"))),
        c => Err(err(format!("{what} : erreur netapi32 {c}"))),
    }
}

fn group_members(rid: u32) -> Vec<String> {
    let Some(group) = builtin_name(rid) else { return vec![] };
    let g = wide(&group);
    let (mut buf, mut read, mut total, mut resume) = (std::ptr::null_mut::<u8>(), 0u32, 0u32, 0usize);
    // SAFETY: niveau 3 = tableau de LocalGroupMembersInfo3 ; tampon libéré par NetApiBufferFree.
    let mut out = vec![];
    unsafe {
        if NetLocalGroupGetMembers(std::ptr::null(), g.as_ptr(), 3, &mut buf, u32::MAX, &mut read, &mut total, &mut resume) == NERR_SUCCESS {
            let arr = std::slice::from_raw_parts(buf as *const LocalGroupMembersInfo3, read as usize);
            // « MACHINE\nom » : on ne garde que la partie nom.
            out = arr.iter().map(|m| from_wide(m.domain_and_name).rsplit('\\').next().unwrap_or("").to_lowercase()).collect();
            NetApiBufferFree(buf.cast());
        }
    }
    out
}

fn hidden_users() -> Vec<String> {
    use winreg::{enums::*, RegKey};
    RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\SpecialAccounts\UserList")
        .map(|k| k.enum_values().filter_map(Result::ok).filter(|(_, v)| v.bytes.first() == Some(&0)).map(|(n, _)| n.to_lowercase()).collect())
        .unwrap_or_default()
}

pub fn list_users() -> Result<Vec<LocalUser>, NiTriTeError> {
    let (admins, guests, hidden) = (group_members(ADMINS_RID), group_members(GUESTS_RID), hidden_users());
    let (mut buf, mut read, mut total, mut resume) = (std::ptr::null_mut::<u8>(), 0u32, 0u32, 0u32);
    // SAFETY: niveau 20 = tableau de UserInfo20 ; filtre 0x0002 = comptes normaux ; tampon libéré ci-dessous.
    unsafe {
        check(NetUserEnum(std::ptr::null(), 20, 0x0002, &mut buf, u32::MAX, &mut read, &mut total, &mut resume), "liste des comptes")?;
        let arr = std::slice::from_raw_parts(buf as *const UserInfo20, read as usize);
        let users = arr.iter().map(|u| {
            let name = from_wide(u.name);
            let lc = name.to_lowercase();
            LocalUser {
                full_name: from_wide(u.full_name),
                comment: from_wide(u.comment),
                disabled: u.flags & UF_ACCOUNTDISABLE != 0,
                locked: u.flags & UF_LOCKOUT != 0,
                password_not_required: u.flags & UF_PASSWD_NOTREQD != 0,
                password_cant_change: u.flags & UF_PASSWD_CANT_CHANGE != 0,
                password_never_expires: u.flags & UF_DONT_EXPIRE_PASSWD != 0,
                is_admin: admins.contains(&lc),
                is_guest: guests.contains(&lc),
                hidden_on_logon: hidden.contains(&lc),
                name,
            }
        }).collect();
        NetApiBufferFree(buf.cast());
        Ok(users)
    }
}

fn user_flags(name: &str) -> Result<u32, NiTriTeError> {
    let n = wide(name);
    let mut buf = std::ptr::null_mut::<u8>();
    // SAFETY: niveau 1 = UserInfo1 ; libéré par NetApiBufferFree.
    unsafe {
        check(NetUserGetInfo(std::ptr::null(), n.as_ptr(), 1, &mut buf), "lecture du compte")?;
        let f = (*(buf as *const UserInfo1)).flags;
        NetApiBufferFree(buf.cast());
        Ok(f)
    }
}

fn set_level(name: &str, level: u32, data: *const u8) -> Result<(), NiTriTeError> {
    let n = wide(name);
    let mut e = 0u32;
    // SAFETY: `data` pointe une structure valide du niveau demandé (1008 u32 ; 1011/1003 PWSTR).
    check(unsafe { NetUserSetInfo(std::ptr::null(), n.as_ptr(), level, data, &mut e) }, "modification du compte")
}

/// Fixe les drapeaux modifiables. `locked` ne peut qu'être effacé (Windows ne permet pas de verrouiller à la main).
pub fn set_flags(name: &str, disabled: bool, not_required: bool, cant_change: bool, never_expires: bool, clear_lock: bool) -> Result<(), NiTriTeError> {
    let mut f = user_flags(name)?;
    let apply = |f: &mut u32, bit: u32, on: bool| if on { *f |= bit } else { *f &= !bit };
    apply(&mut f, UF_ACCOUNTDISABLE, disabled);
    apply(&mut f, UF_PASSWD_NOTREQD, not_required);
    apply(&mut f, UF_PASSWD_CANT_CHANGE, cant_change);
    apply(&mut f, UF_DONT_EXPIRE_PASSWD, never_expires);
    if clear_lock { f &= !UF_LOCKOUT; }
    set_level(name, 1008, (&f as *const u32).cast())
}

pub fn set_full_name(name: &str, full: &str) -> Result<(), NiTriTeError> {
    let w = wide(full);
    let p = w.as_ptr();
    set_level(name, 1011, (&p as *const *const u16).cast())
}

/// Mot de passe vide = suppression (réservé à la récupération administrateur).
pub fn set_password(name: &str, pw: &str) -> Result<(), NiTriTeError> {
    let w = wide(pw);
    let p = w.as_ptr();
    set_level(name, 1003, (&p as *const *const u16).cast())
}

fn member_op(add: bool, rid: u32, user: &str) -> Result<(), NiTriTeError> {
    let group = builtin_name(rid).ok_or_else(|| err("groupe système introuvable"))?;
    let (g, u) = (wide(&group), wide(user));
    let m = LocalGroupMembersInfo3 { domain_and_name: u.as_ptr() as *mut u16 };
    // SAFETY: niveau 3 = tableau d'un LocalGroupMembersInfo3 ; `u` vit pendant l'appel.
    let code = unsafe {
        if add { NetLocalGroupAddMembers(std::ptr::null(), g.as_ptr(), 3, (&m as *const LocalGroupMembersInfo3).cast(), 1) }
        else { NetLocalGroupDelMembers(std::ptr::null(), g.as_ptr(), 3, (&m as *const LocalGroupMembersInfo3).cast(), 1) }
    };
    // Ajout d'un membre déjà présent (1378), retrait d'un non-membre (1377) : rien à faire.
    if code == if add { 1378 } else { 1377 } { return Ok(()); }
    check(code, "changement de groupe")
}

/// `kind` : "admin" | "standard" | "guest". Refuse de retirer le dernier administrateur actif.
pub fn set_privilege(name: &str, kind: &str) -> Result<(), NiTriTeError> {
    let (admin, user, guest) = match kind {
        "admin" => (true, true, false),
        "standard" => (false, true, false),
        "guest" => (false, false, true),
        _ => return Err(err("type de compte inconnu")),
    };
    if !admin {
        let others = list_users()?.into_iter().filter(|u| u.is_admin && !u.disabled && !u.name.eq_ignore_ascii_case(name)).count();
        if others == 0 { return Err(err("refusé : ce serait le dernier administrateur actif")); }
    }
    member_op(admin, ADMINS_RID, name)?;
    member_op(user, USERS_RID, name)?;
    member_op(guest, GUESTS_RID, name)
}

const FORBIDDEN: &[char] = &['/', '\\', '[', ']', ':', '|', '<', '>', '+', '=', ';', '?', '*', ','];

pub fn valid_username(n: &str) -> bool {
    !n.is_empty() && n.encode_utf16().count() <= 20 && !n.ends_with('.') && !n.contains(FORBIDDEN) && !n.chars().any(char::is_control)
}

pub fn create_user(name: &str, password: &str, admin: bool) -> Result<(), NiTriTeError> {
    if !valid_username(name) { return Err(err("nom invalide (20 car. max, sans / \\ [ ] : | < > + = ; ? * , ni point final)")); }
    let (n, p) = (wide(name), wide(password));
    let info = UserInfo1 { name: n.as_ptr() as *mut u16, password: p.as_ptr() as *mut u16, password_age: 0, priv_: 1, home_dir: std::ptr::null_mut(), comment: std::ptr::null_mut(), flags: UF_NORMAL_ACCOUNT | UF_SCRIPT, script_path: std::ptr::null_mut() };
    let mut e = 0u32;
    // SAFETY: niveau 1 = UserInfo1 ; les tampons `n`/`p` vivent pendant l'appel.
    check(unsafe { NetUserAdd(std::ptr::null(), 1, (&info as *const UserInfo1).cast(), &mut e) }, "création du compte")?;
    member_op(true, USERS_RID, name)?;
    if admin { member_op(true, ADMINS_RID, name)?; }
    Ok(())
}

/// Supprime le compte. Ne supprime JAMAIS les fichiers : utiliser l'onglet « Réparer Profil »/sauvegarde avant.
pub fn delete_user(name: &str) -> Result<(), NiTriTeError> {
    let me = std::env::var("USERNAME").unwrap_or_default();
    if name.eq_ignore_ascii_case(&me) { return Err(err("impossible de supprimer le compte de la session courante")); }
    set_privilege_guard(name)?;
    let n = wide(name);
    // SAFETY: `n` terminé par 0, vit pendant l'appel.
    check(unsafe { NetUserDel(std::ptr::null(), n.as_ptr()) }, "suppression du compte")
}

fn set_privilege_guard(name: &str) -> Result<(), NiTriTeError> {
    let us = list_users()?;
    let target_admin = us.iter().any(|u| u.name.eq_ignore_ascii_case(name) && u.is_admin);
    let others = us.iter().filter(|u| u.is_admin && !u.disabled && !u.name.eq_ignore_ascii_case(name)).count();
    if target_admin && others == 0 { Err(err("refusé : dernier administrateur actif")) } else { Ok(()) }
}

pub fn hide_on_logon(name: &str, hide: bool) -> Result<(), NiTriTeError> {
    use winreg::{enums::*, RegKey};
    let (k, _) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .create_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon\SpecialAccounts\UserList")
        .map_err(|_| NiTriTeError::ElevationRequired("administrateur requis".into()))?;
    if hide { k.set_value(name, &0u32).map_err(|e| err(e.to_string())) }
    else { let _ = k.delete_value(name); Ok(()) }
}

macro_rules! blocking { ($e:expr) => { tokio::task::spawn_blocking(move || $e).await.map_err(|e| err(e.to_string()))? }; }

#[tauri::command] pub async fn um_list_users() -> Result<Vec<LocalUser>, NiTriTeError> { blocking!(list_users()) }
#[tauri::command] pub async fn um_set_flags(name: String, disabled: bool, not_required: bool, cant_change: bool, never_expires: bool, clear_lock: bool) -> Result<(), NiTriTeError> { blocking!(set_flags(&name, disabled, not_required, cant_change, never_expires, clear_lock)) }
#[tauri::command] pub async fn um_set_full_name(name: String, full: String) -> Result<(), NiTriTeError> { blocking!(set_full_name(&name, &full)) }
#[tauri::command] pub async fn um_set_password(name: String, password: String) -> Result<(), NiTriTeError> { blocking!(set_password(&name, &password)) }
#[tauri::command] pub async fn um_set_privilege(name: String, kind: String) -> Result<(), NiTriTeError> { blocking!(set_privilege(&name, &kind)) }
#[tauri::command] pub async fn um_create_user(name: String, password: String, admin: bool) -> Result<(), NiTriTeError> { blocking!(create_user(&name, &password, admin)) }
#[tauri::command] pub async fn um_delete_user(name: String) -> Result<(), NiTriTeError> { blocking!(delete_user(&name)) }
#[tauri::command] pub async fn um_hide_on_logon(name: String, hide: bool) -> Result<(), NiTriTeError> { blocking!(hide_on_logon(&name, hide)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_rules() {
        assert!(valid_username("jean.dupont"));
        assert!(valid_username(&"é".repeat(20)));
        assert!(!valid_username("jean."));
        assert!(!valid_username("a/b"));
        assert!(!valid_username(""));
        assert!(!valid_username(&"x".repeat(21)));
    }

    #[test]
    fn lists_real_accounts_read_only() {
        let us = list_users().expect("NetUserEnum");
        assert!(us.iter().any(|u| u.is_admin), "au moins un administrateur");
        let me = std::env::var("USERNAME").unwrap();
        assert!(us.iter().any(|u| u.name.eq_ignore_ascii_case(&me)));
    }
}
