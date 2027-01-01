//! Déclarations FFI minimales de netapi32 / advapi32 (comptes locaux). Pas de dépendance ajoutée.
#![cfg(windows)]
use core::ffi::c_void;

pub const UF_ACCOUNTDISABLE: u32 = 0x0002;
pub const UF_PASSWD_NOTREQD: u32 = 0x0020;
pub const UF_PASSWD_CANT_CHANGE: u32 = 0x0040;
pub const UF_NORMAL_ACCOUNT: u32 = 0x0200;
pub const UF_DONT_EXPIRE_PASSWD: u32 = 0x1_0000;
pub const UF_LOCKOUT: u32 = 0x0010;
pub const UF_SCRIPT: u32 = 0x0001;

#[repr(C)]
pub struct UserInfo20 {
    pub name: *mut u16,
    pub full_name: *mut u16,
    pub comment: *mut u16,
    pub flags: u32,
    pub user_id: u32,
}

#[repr(C)]
pub struct UserInfo1 {
    pub name: *mut u16,
    pub password: *mut u16,
    pub password_age: u32,
    pub priv_: u32,
    pub home_dir: *mut u16,
    pub comment: *mut u16,
    pub flags: u32,
    pub script_path: *mut u16,
}

#[repr(C)]
pub struct LocalGroupMembersInfo3 {
    pub domain_and_name: *mut u16,
}

#[link(name = "netapi32")]
extern "system" {
    pub fn NetUserEnum(server: *const u16, level: u32, filter: u32, buf: *mut *mut u8, max: u32, read: *mut u32, total: *mut u32, resume: *mut u32) -> u32;
    pub fn NetUserAdd(server: *const u16, level: u32, buf: *const u8, parm_err: *mut u32) -> u32;
    pub fn NetUserDel(server: *const u16, name: *const u16) -> u32;
    pub fn NetUserGetInfo(server: *const u16, name: *const u16, level: u32, buf: *mut *mut u8) -> u32;
    pub fn NetUserSetInfo(server: *const u16, name: *const u16, level: u32, buf: *const u8, parm_err: *mut u32) -> u32;
    pub fn NetLocalGroupAddMembers(server: *const u16, group: *const u16, level: u32, buf: *const u8, count: u32) -> u32;
    pub fn NetLocalGroupDelMembers(server: *const u16, group: *const u16, level: u32, buf: *const u8, count: u32) -> u32;
    pub fn NetLocalGroupGetMembers(server: *const u16, group: *const u16, level: u32, buf: *mut *mut u8, max: u32, read: *mut u32, total: *mut u32, resume: *mut usize) -> u32;
    pub fn NetApiBufferFree(buf: *mut c_void) -> u32;
}

#[link(name = "advapi32")]
extern "system" {
    pub fn LookupAccountSidW(system: *const u16, sid: *const u8, name: *mut u16, cch_name: *mut u32, domain: *mut u16, cch_domain: *mut u32, use_: *mut u32) -> i32;
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Lit un PWSTR terminé par 0 (nul → chaîne vide).
///
/// # Safety
/// `p` doit être nul ou pointer une chaîne UTF-16 terminée par 0 valide.
pub unsafe fn from_wide(p: *const u16) -> String {
    if p.is_null() { return String::new(); }
    let mut n = 0;
    while *p.add(n) != 0 { n += 1; }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

/// Nom localisé d'un groupe/compte connu à partir de ses RID (S-1-5-32-<rid>).
pub fn builtin_name(rid: u32) -> Option<String> {
    let mut sid = vec![1u8, 2, 0, 0, 0, 0, 0, 5];
    sid.extend_from_slice(&32u32.to_le_bytes());
    sid.extend_from_slice(&rid.to_le_bytes());
    let (mut n, mut d, mut u) = (256u32, 256u32, 0u32);
    let (mut name, mut dom) = (vec![0u16; 256], vec![0u16; 256]);
    // SAFETY: SID bien formé (2 sous-autorités), tampons de 256 u16 avec tailles correspondantes.
    let ok = unsafe { LookupAccountSidW(std::ptr::null(), sid.as_ptr(), name.as_mut_ptr(), &mut n, dom.as_mut_ptr(), &mut d, &mut u) };
    (ok != 0).then(|| String::from_utf16_lossy(&name[..n as usize]))
}
