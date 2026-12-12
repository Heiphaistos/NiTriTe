//! Moteur de réparation « profil seul » + retour arrière. Voir mod.rs.

use super::{expand_env, RepairOptions, RepairReport, PROFILE_LIST};
use crate::error::NiTriTeError;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::Emitter;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
#[link(name = "userenv")]
extern "system" {
    // HRESULT CreateProfile(LPCWSTR sid, LPCWSTR user, LPWSTR path, DWORD cch)
    fn CreateProfile(sid: *const u16, user: *const u16, path: *mut u16, cch: u32) -> i32;
}

fn err(msg: impl Into<String>) -> NiTriTeError {
    NiTriTeError::System(msg.into())
}

pub(crate) fn store_dir() -> PathBuf {
    PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into()))
        .join("NiTriTe")
        .join("profile-fix")
}

/// SID local valide : S-1-5-21-a-b-c-rid, chiffres et tirets seulement (anti-injection reg/robocopy).
fn valid_sid(s: &str) -> bool {
    s.starts_with("S-1-5-21-") && s.len() < 80 && s.chars().all(|c| c.is_ascii_digit() || c == '-' || c == 'S')
}

fn run(cmd: &str, args: &[&str]) -> Result<(i32, String), NiTriTeError> {
    let mut c = Command::new(cmd);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    let o = c.output().map_err(|e| err(format!("{cmd}: {e}")))?;
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    Ok((o.status.code().unwrap_or(-1), text))
}

struct Journal<'a> {
    log: Vec<String>,
    progress: &'a mut dyn FnMut(&str),
}
impl Journal<'_> {
    fn step(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        tracing::info!("[profile_fix] {m}");
        (self.progress)(&m);
        self.log.push(format!("[{}] {m}", chrono::Local::now().format("%H:%M:%S")));
    }
}

/// Dossiers non recopiés (chemins relatifs au profil).
fn excluded_dirs(opts: &RepairOptions) -> Vec<&'static str> {
    let mut v = vec![r"AppData\Local\Temp", r"AppData\Local\Microsoft\Windows\INetCache"];
    if !opts.keep_packages { v.push(r"AppData\Local\Packages"); }
    if !opts.keep_windows { v.push(r"AppData\Local\Microsoft\Windows"); }
    v
}

/// Version Tauri : relaie la progression à l'interface.
pub fn repair_profile(opts: &RepairOptions, window: &tauri::Window) -> Result<RepairReport, NiTriTeError> {
    repair_profile_with(opts, &mut |m| { let _ = window.emit("profile-fix-progress", m); })
}

#[cfg(windows)]
pub fn repair_profile_with(opts: &RepairOptions, progress: &mut dyn FnMut(&str)) -> Result<RepairReport, NiTriTeError> {
    use winreg::{enums::*, RegKey};
    if !valid_sid(&opts.sid) {
        return Err(err("SID invalide"));
    }
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let root = hklm
        .open_subkey_with_flags(PROFILE_LIST, KEY_READ | KEY_WRITE)
        .map_err(|_| NiTriTeError::ElevationRequired("écriture ProfileList refusée : lancer Nitrite en administrateur".into()))?;
    let sub = root.open_subkey(&opts.sid).map_err(|_| err("profil introuvable dans ProfileList"))?;
    let path: String = sub.get_value("ProfileImagePath").map_err(|e| err(e.to_string()))?;
    let old_dir = PathBuf::from(expand_env(&path));
    let name = old_dir.file_name().and_then(|n| n.to_str()).ok_or_else(|| err("nom de profil illisible"))?.to_string();

    // Garde-fous : jamais une session ouverte, jamais le profil courant.
    if RegKey::predef(HKEY_USERS).open_subkey(&opts.sid).is_ok() {
        return Err(err("session ouverte pour ce compte : le déconnecter (ou redémarrer) avant"));
    }
    let cur = std::env::var("USERPROFILE").unwrap_or_default();
    if old_dir.to_string_lossy().eq_ignore_ascii_case(&cur) {
        return Err(err("c'est le profil de la session courante : lancer la réparation depuis un autre compte administrateur"));
    }
    if !old_dir.is_dir() {
        return Err(err(format!("dossier de profil absent : {}", old_dir.display())));
    }

    let id = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let store = store_dir().join(&id);
    std::fs::create_dir_all(&store)?;
    let reg_backup = store.join("ProfileList-key.reg");
    let bak_dir = old_dir.with_file_name(format!("{name}.nitrite-bak-{id}"));
    let mut j = Journal { log: vec![], progress };

    j.step("1/6 Sauvegarde de la clé ProfileList (.reg)");
    let key = format!(r"HKLM\{PROFILE_LIST}\{}", opts.sid);
    let (c, o) = run("reg", &["export", &key, &reg_backup.to_string_lossy(), "/y"])?;
    if c != 0 { return Err(err(format!("reg export a échoué : {o}"))); }

    j.step(format!("2/6 Mise de côté de {} -> {}", old_dir.display(), bak_dir.display()));
    std::fs::rename(&old_dir, &bak_dir)
        .map_err(|e| err(format!("renommage impossible (fichiers ouverts ? antivirus ?) : {e}")))?;

    // À partir d'ici, tout échec doit restaurer l'état initial.
    let undo = |reason: String, j: &mut Journal| -> NiTriTeError {
        j.step(format!("ÉCHEC ({reason}) : retour arrière automatique"));
        let _ = std::fs::remove_dir_all(&old_dir);
        let _ = std::fs::rename(&bak_dir, &old_dir);
        let _ = run("reg", &["import", &reg_backup.to_string_lossy()]);
        err(reason)
    };

    j.step("3/6 Suppression de l'entrée ProfileList (le SID et le compte restent intacts)");
    if let Err(e) = root.delete_subkey_all(&opts.sid) {
        return Err(undo(format!("suppression clé : {e}"), &mut j));
    }
    let _ = root.delete_subkey_all(format!("{}.bak", opts.sid));

    j.step("4/6 Création d'un profil neuf par l'API Windows (CreateProfile)");
    let new_dir = match create_profile(&opts.sid, &name) {
        Ok(p) => p,
        Err(e) => return Err(undo(format!("CreateProfile : {e}"), &mut j)),
    };
    if !new_dir.eq(&old_dir) {
        j.step(format!("ATTENTION : Windows a créé {} (et non {})", new_dir.display(), old_dir.display()));
    }

    j.step("5/6 Recopie des données (hors NTUSER.DAT et UsrClass.dat, remplacés par ceux du profil neuf)");
    let mut args: Vec<String> = vec![
        bak_dir.to_string_lossy().into_owned(), new_dir.to_string_lossy().into_owned(),
        "/E".into(), "/COPY:DAT".into(), "/DCOPY:DAT".into(), "/R:1".into(), "/W:1".into(),
        "/XJ".into(), "/NFL".into(), "/NDL".into(), "/NP".into(),
        "/XF".into(), "NTUSER.DAT*".into(), "UsrClass.dat*".into(), "ntuser.ini".into(),
        "*.regtrans-ms".into(), "*.blf".into(),
        "/XD".into(),
    ];
    args.extend(excluded_dirs(opts).iter().map(|d| bak_dir.join(d).to_string_lossy().into_owned()));
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let (code, out) = run("robocopy", &argv)?;
    // robocopy : 0-7 = succès (bits : copie, extras, mismatch), >= 8 = erreurs.
    let copied_ok = (0..8).contains(&code);
    j.step(format!("robocopy code {code} {}", if copied_ok { "(OK)" } else { "(ERREURS, voir journal)" }));
    if !copied_ok {
        j.log.push(out.lines().rev().take(15).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    }

    j.step(format!("6/6 Terminé. Ancien profil conservé dans {} (rollback possible)", bak_dir.display()));
    let report = RepairReport {
        id: id.clone(),
        sid: opts.sid.clone(),
        old_dir_backup: bak_dir.to_string_lossy().into_owned(),
        new_dir: new_dir.to_string_lossy().into_owned(),
        reg_backup: reg_backup.to_string_lossy().into_owned(),
        copied_ok,
        robocopy_code: code,
        log: j.log,
    };
    std::fs::write(store.join("report.json"), serde_json::to_vec_pretty(&report)?)?;
    Ok(report)
}

#[cfg(not(windows))]
pub fn repair_profile_with(_: &RepairOptions, _: &mut dyn FnMut(&str)) -> Result<RepairReport, NiTriTeError> {
    Err(err("Windows uniquement"))
}

#[cfg(windows)]
pub(crate) fn create_profile(sid: &str, user: &str) -> Result<PathBuf, String> {
    let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (sid_w, user_w) = (w(sid), w(user));
    let mut buf = vec![0u16; 520];
    // SAFETY: pointeurs vers tampons UTF-16 terminés par 0, valides pendant l'appel ; cch = taille du tampon.
    let hr = unsafe { CreateProfile(sid_w.as_ptr(), user_w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if hr < 0 {
        return Err(format!("HRESULT 0x{:08X}", hr as u32));
    }
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

pub fn list_reports() -> Vec<RepairReport> {
    let Ok(rd) = std::fs::read_dir(store_dir()) else { return vec![] };
    let mut v: Vec<RepairReport> = rd
        .filter_map(Result::ok)
        .filter_map(|e| std::fs::read(e.path().join("report.json")).ok())
        .filter_map(|b| serde_json::from_slice(&b).ok())
        .collect();
    v.sort_by(|a, b| b.id.cmp(&a.id));
    v
}

/// Remet l'ancien profil : met de côté le profil neuf, restaure dossier et clé ProfileList.
#[cfg(windows)]
pub fn rollback(id: &str) -> Result<String, NiTriTeError> {
    use winreg::{enums::*, RegKey};
    if !id.chars().all(|c| c.is_ascii_digit() || c == '-') {
        return Err(err("identifiant invalide"));
    }
    let r = list_reports().into_iter().find(|r| r.id == id).ok_or_else(|| err("rapport introuvable"))?;
    if !valid_sid(&r.sid) { return Err(err("rapport corrompu (SID)")); }
    let (bak, new_dir) = (Path::new(&r.old_dir_backup), Path::new(&r.new_dir));
    if !bak.is_dir() { return Err(err("ancien dossier absent : rollback impossible")); }
    if RegKey::predef(HKEY_USERS).open_subkey(&r.sid).is_ok() {
        return Err(err("session ouverte pour ce compte : la fermer d'abord"));
    }
    let orig = new_dir.to_path_buf();
    let new_keep = orig.with_file_name(format!(
        "{}.nitrite-replaced-{id}",
        orig.file_name().and_then(|n| n.to_str()).unwrap_or("profil")
    ));
    let root = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(PROFILE_LIST, KEY_READ | KEY_WRITE)
        .map_err(|_| NiTriTeError::ElevationRequired("lancer Nitrite en administrateur".into()))?;
    let _ = root.delete_subkey_all(&r.sid);
    // Le profil neuf n'est pas supprimé : renommé, pour ne rien perdre de ce qui y aurait été créé.
    std::fs::rename(&orig, &new_keep).map_err(|e| err(format!("renommage profil neuf : {e}")))?;
    std::fs::rename(bak, &orig).map_err(|e| err(format!("restauration dossier : {e}")))?;
    let (c, o) = run("reg", &["import", &r.reg_backup])?;
    if c != 0 { return Err(err(format!("reg import : {o}"))); }
    Ok(format!("Ancien profil restauré. Profil neuf gardé dans {}", new_keep.display()))
}

#[cfg(not(windows))]
pub fn rollback(_: &str) -> Result<String, NiTriTeError> {
    Err(err("Windows uniquement"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_validation() {
        assert!(valid_sid("S-1-5-21-111-222-333-1001"));
        assert!(!valid_sid("S-1-5-18"));
        assert!(!valid_sid(r"S-1-5-21-1 & calc"));
    }

    #[test]
    fn exclusions_follow_options() {
        let o = |p, w| RepairOptions { sid: String::new(), keep_packages: p, keep_windows: w };
        assert!(excluded_dirs(&o(false, false)).iter().any(|d| d.ends_with("Packages")));
        assert!(!excluded_dirs(&o(true, true)).iter().any(|d| d.ends_with("Packages")));
        assert!(excluded_dirs(&o(true, false)).iter().any(|d| d.ends_with(r"Microsoft\Windows")));
    }
}
