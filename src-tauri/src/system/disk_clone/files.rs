//! Copie fichier par fichier d'un volume vers un autre, fidèle : droits,
//! flux secondaires, liens physiques, jonctions et liens symboliques, dates,
//! attributs, compression. Sert quand la partition cible est plus petite que
//! la source (une copie bloc par bloc est alors impossible).
//!
//! Vers NTFS : API de sauvegarde de Windows (BackupRead / BackupWrite), celle
//! qu'utilisent les logiciels de sauvegarde. Vers FAT32 / exFAT : copie simple
//! (ces systèmes ne connaissent ni droits ni liens).
//!
//! La source n'est jamais modifiée : elle n'est ouverte qu'en lecture.

use super::raw::Progress;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::core::HSTRING;
use windows::Win32::Foundation::{FILETIME, HANDLE};
use windows::Win32::Storage::FileSystem::{
    BackupRead, BackupWrite, GetFileInformationByHandle, SetFileAttributesW, SetFileTime, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::System::IO::DeviceIoControl;

const ATTR_READONLY: u32 = 0x1;
const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_ARCHIVE: u32 = 0x20;
const ATTR_SPARSE: u32 = 0x200;
const ATTR_REPARSE: u32 = 0x400;
const ATTR_COMPRESSED: u32 = 0x800;
const ATTR_NOT_INDEXED: u32 = 0x2000;
const ATTR_ENCRYPTED: u32 = 0x4000;
const KEPT_ATTRS: u32 = ATTR_READONLY | ATTR_HIDDEN | ATTR_SYSTEM | ATTR_ARCHIVE | ATTR_NOT_INDEXED;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;
const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
const FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const FSCTL_SET_COMPRESSION: u32 = 0x0009_C040;
const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;

const MAX_LISTED_ERRORS: usize = 200;
const BUF: usize = 1024 * 1024;

#[derive(Debug, Default, Clone)]
pub struct FileCopyStats {
    pub files: u64,
    pub dirs: u64,
    /// Liens physiques recréés (un seul exemplaire des données sur la cible).
    pub hard_links: u64,
    /// Jonctions et liens symboliques recréés tels quels.
    pub reparse_points: u64,
    pub bytes: u64,
    pub error_count: u64,
    /// Premiers éléments en échec, avec la raison.
    pub errors: Vec<String>,
    /// Fichiers copiés sans leurs droits d'accès (la copie avec droits a échoué).
    pub without_security: u64,
    pub cancelled: bool,
}

impl FileCopyStats {
    fn error(&mut self, path: &Path, why: impl std::fmt::Display, progress: &mut dyn Progress) {
        self.error_count += 1;
        progress.add_warning();
        if self.errors.len() < MAX_LISTED_ERRORS {
            self.errors.push(format!("{} : {why}", path.display()));
        }
    }
}

pub struct Options<'a> {
    /// La cible est en NTFS : copie fidèle. Sinon copie simple.
    pub ntfs_target: bool,
    /// Noms à ne pas copier, à la racine uniquement (sans tenir compte de la casse).
    pub exclude_root: &'a [&'a str],
}

/// Fichiers propres à un Windows en marche : inutiles sur la copie, recréés au démarrage.
pub const WINDOWS_ROOT_EXCLUSIONS: &[&str] =
    &["pagefile.sys", "hiberfil.sys", "swapfile.sys", "DumpStack.log.tmp", "DumpStack.log", "System Volume Information"];

/// Active un privilège du processus (sauvegarde, restauration, sécurité).
pub fn enable_privilege(name: &str) -> bool {
    use windows::Win32::Foundation::{CloseHandle, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES,
        TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY : handles et structures locaux, valides pendant les appels ; le jeton est refermé dans tous les cas.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut luid = LUID::default();
        let ok = LookupPrivilegeValueW(None, &HSTRING::from(name), &mut luid).is_ok() && {
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).is_ok() && windows::Win32::Foundation::GetLastError().is_ok()
        };
        let _ = CloseHandle(token);
        ok
    }
}

fn handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}

fn filetime(v: u64) -> FILETIME {
    FILETIME { dwLowDateTime: v as u32, dwHighDateTime: (v >> 32) as u32 }
}

struct Times {
    created: u64,
    accessed: u64,
    written: u64,
}

fn times_of(md: &std::fs::Metadata) -> Times {
    Times { created: md.creation_time(), accessed: md.last_access_time(), written: md.last_write_time() }
}

fn set_times(f: &File, t: &Times) {
    let (c, a, w) = (filetime(t.created), filetime(t.accessed), filetime(t.written));
    // SAFETY : handle ouvert, pointeurs vers des valeurs locales.
    let _ = unsafe { SetFileTime(handle(f), Some(&c), Some(&a), Some(&w)) };
}

fn set_attrs(path: &Path, attrs: u32) {
    let kept = attrs & KEPT_ATTRS;
    if kept != 0 && kept != ATTR_ARCHIVE {
        // SAFETY : chaîne valide pendant l'appel.
        let _ = unsafe { SetFileAttributesW(&HSTRING::from(path.as_os_str()), FILE_FLAGS_AND_ATTRIBUTES(kept)) };
    }
}

fn fsctl(f: &File, code: u32, input: Option<&[u8]>) {
    let mut returned = 0u32;
    // SAFETY : tampon d'entrée valide pendant l'appel, pas de tampon de sortie.
    let _ = unsafe {
        DeviceIoControl(handle(f), code, input.map(|b| b.as_ptr() as *const _), input.map(|b| b.len() as u32).unwrap_or(0), None, 0, Some(&mut returned), None)
    };
}

/// Erreurs qui condamnent toute la copie : cible pleine ou disparue.
fn fatal_code(code: i32) -> Option<&'static str> {
    match code {
        112 | 39 => Some("La partition cible est pleine : la copie ne tient pas. Rien n'a été modifié sur la source."),
        21 | 1167 | 55 | 433 | 1117 => Some("Le disque cible ne répond plus (débranché ou en panne)."),
        _ => None,
    }
}

fn io_code(e: &std::io::Error) -> i32 {
    e.raw_os_error().unwrap_or(0)
}

fn win_code(e: &windows::core::Error) -> i32 {
    (e.code().0 as u32 & 0xFFFF) as i32
}

enum Outcome {
    Ok(u64),
    Cancelled,
    /// Échec de ce seul élément.
    Failed(String),
    Fatal(String),
}

fn open_source(path: &Path) -> std::io::Result<File> {
    let flags = FLAG_BACKUP_SEMANTICS | FLAG_OPEN_REPARSE_POINT | FLAG_SEQUENTIAL_SCAN;
    OpenOptions::new()
        .access_mode(GENERIC_READ | READ_CONTROL | ACCESS_SYSTEM_SECURITY)
        .share_mode(7)
        .custom_flags(flags)
        .open(path)
        .or_else(|_| OpenOptions::new().access_mode(GENERIC_READ | READ_CONTROL).share_mode(7).custom_flags(flags).open(path))
        .or_else(|_| OpenOptions::new().access_mode(GENERIC_READ).share_mode(7).custom_flags(flags).open(path))
}

fn open_target(path: &Path, is_dir: bool, with_sacl: bool) -> std::io::Result<File> {
    let mut access = GENERIC_WRITE | WRITE_OWNER | WRITE_DAC;
    if with_sacl {
        access |= ACCESS_SYSTEM_SECURITY;
    }
    let mut o = OpenOptions::new();
    o.access_mode(access).share_mode(0).custom_flags(FLAG_BACKUP_SEMANTICS | FLAG_OPEN_REPARSE_POINT);
    if !is_dir {
        o.write(true).create(true).truncate(true);
    }
    o.open(path)
}

/// Recopie tous les flux d'un élément (données, droits, flux secondaires,
/// point de jonction) de la source vers la cible.
fn pump(src: &File, dst: &File, security: bool, buf: &mut [u8], count_bytes: bool, progress: &mut dyn Progress) -> Outcome {
    let (mut rctx, mut wctx) = (std::ptr::null_mut(), std::ptr::null_mut());
    let mut total = 0u64;
    let outcome = loop {
        if progress.checkpoint().is_err() {
            break Outcome::Cancelled;
        }
        let mut n = 0u32;
        // SAFETY : handles ouverts, tampon valide, contextes conservés entre les appels.
        if let Err(e) = unsafe { BackupRead(handle(src), buf, &mut n, false, security, &mut rctx) } {
            break Outcome::Failed(format!("lecture impossible ({})", e.message()));
        }
        if n == 0 {
            break Outcome::Ok(total);
        }
        let mut off = 0usize;
        let mut failed = None;
        while off < n as usize {
            let mut w = 0u32;
            // SAFETY : idem.
            match unsafe { BackupWrite(handle(dst), &buf[off..n as usize], &mut w, false, security, &mut wctx) } {
                Ok(()) if w > 0 => off += w as usize,
                Ok(()) => {
                    failed = Some(Outcome::Failed("écriture interrompue".into()));
                    break;
                }
                Err(e) => {
                    failed = Some(match fatal_code(win_code(&e)) {
                        Some(msg) => Outcome::Fatal(msg.into()),
                        None => Outcome::Failed(format!("écriture impossible ({})", e.message())),
                    });
                    break;
                }
            }
        }
        if let Some(f) = failed {
            break f;
        }
        total += n as u64;
        if count_bytes {
            progress.add_bytes(n as u64);
        }
    };
    let mut z = 0u32;
    // SAFETY : libère les contextes ; les tampons ne sont pas utilisés quand `abort` est vrai.
    unsafe {
        if !rctx.is_null() {
            let _ = BackupRead(handle(src), &mut [], &mut z, true, security, &mut rctx);
        }
        if !wctx.is_null() {
            let _ = BackupWrite(handle(dst), &[], &mut z, true, security, &mut wctx);
        }
    }
    outcome
}

struct Ctx<'a> {
    opts: &'a Options<'a>,
    stats: FileCopyStats,
    /// (numéro de série du volume, identifiant du fichier) → premier exemplaire sur la cible.
    links: HashMap<(u32, u64), PathBuf>,
    buf: Vec<u8>,
}

fn copy_entry_ntfs(ctx: &mut Ctx, src: &Path, dst: &Path, md: &std::fs::Metadata, progress: &mut dyn Progress) -> Result<bool, String> {
    let attrs = md.file_attributes();
    let is_dir = attrs & ATTR_DIRECTORY != 0;
    if attrs & ATTR_ENCRYPTED != 0 && !is_dir {
        ctx.stats.error(src, "fichier chiffré (EFS) : non copié, à exporter depuis le compte de son propriétaire", progress);
        return Ok(false);
    }
    let sfile = match open_source(src) {
        Ok(f) => f,
        Err(e) => {
            ctx.stats.error(src, format!("ouverture impossible ({e})"), progress);
            return Ok(false);
        }
    };
    // Lien physique déjà copié sous un autre nom : on relie, sans recopier les données.
    let mut link_key = None;
    if !is_dir {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY : handle ouvert, structure locale.
        if unsafe { GetFileInformationByHandle(handle(&sfile), &mut info) }.is_ok() && info.nNumberOfLinks > 1 {
            let key = (info.dwVolumeSerialNumber, (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64);
            if let Some(first) = ctx.links.get(&key) {
                match std::fs::hard_link(first, dst) {
                    Ok(()) => {
                        ctx.stats.hard_links += 1;
                        return Ok(false);
                    }
                    Err(e) if fatal_code(io_code(&e)).is_some() => return Err(fatal_code(io_code(&e)).unwrap_or_default().into()),
                    // Sinon : copie ordinaire ci-dessous.
                    Err(_) => {}
                }
            } else {
                link_key = Some(key);
            }
        }
    }
    if is_dir {
        if let Err(e) = std::fs::create_dir(dst) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                if let Some(msg) = fatal_code(io_code(&e)) {
                    return Err(msg.into());
                }
                ctx.stats.error(src, format!("création du dossier impossible ({e})"), progress);
                return Ok(false);
            }
        }
    }
    let mut last = String::new();
    for security in [true, false] {
        let dfile = match open_target(dst, is_dir, security).or_else(|_| open_target(dst, is_dir, false)) {
            Ok(f) => f,
            Err(e) => {
                if let Some(msg) = fatal_code(io_code(&e)) {
                    return Err(msg.into());
                }
                ctx.stats.error(src, format!("création impossible ({e})"), progress);
                return Ok(false);
            }
        };
        if attrs & ATTR_COMPRESSED != 0 {
            fsctl(&dfile, FSCTL_SET_COMPRESSION, Some(&1u16.to_le_bytes()));
        }
        if attrs & ATTR_SPARSE != 0 && !is_dir {
            fsctl(&dfile, FSCTL_SET_SPARSE, None);
        }
        // Un second essai relit la source depuis le début : il faut la rouvrir.
        let reopened;
        let s = if security {
            &sfile
        } else {
            reopened = match open_source(src) {
                Ok(f) => f,
                Err(e) => {
                    ctx.stats.error(src, format!("ouverture impossible ({e})"), progress);
                    return Ok(false);
                }
            };
            &reopened
        };
        match pump(s, &dfile, security, &mut ctx.buf, !is_dir && security, progress) {
            Outcome::Ok(n) => {
                set_times(&dfile, &times_of(md));
                drop(dfile);
                if !is_dir {
                    set_attrs(dst, attrs);
                    ctx.stats.files += 1;
                    ctx.stats.bytes += n;
                    if let Some(k) = link_key {
                        ctx.links.insert(k, dst.to_path_buf());
                    }
                }
                if attrs & ATTR_REPARSE != 0 {
                    ctx.stats.reparse_points += 1;
                }
                if !security {
                    ctx.stats.without_security += 1;
                }
                return Ok(is_dir && attrs & ATTR_REPARSE == 0);
            }
            Outcome::Cancelled => {
                drop(dfile);
                if !is_dir {
                    let _ = std::fs::remove_file(dst);
                }
                ctx.stats.cancelled = true;
                return Ok(false);
            }
            Outcome::Fatal(msg) => return Err(msg),
            Outcome::Failed(why) => last = why,
        }
    }
    if !is_dir {
        let _ = std::fs::remove_file(dst);
    }
    ctx.stats.error(src, last, progress);
    Ok(false)
}

fn copy_entry_plain(ctx: &mut Ctx, src: &Path, dst: &Path, md: &std::fs::Metadata, progress: &mut dyn Progress) -> Result<bool, String> {
    let attrs = md.file_attributes();
    if attrs & ATTR_REPARSE != 0 {
        ctx.stats.error(src, "lien ou jonction : ce système de fichiers ne peut pas en contenir, non copié", progress);
        return Ok(false);
    }
    if attrs & ATTR_DIRECTORY != 0 {
        return match std::fs::create_dir(dst) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(true),
            Err(e) => match fatal_code(io_code(&e)) {
                Some(msg) => Err(msg.into()),
                None => {
                    ctx.stats.error(src, format!("création du dossier impossible ({e})"), progress);
                    Ok(false)
                }
            },
        };
    }
    let mut sfile = match OpenOptions::new().read(true).share_mode(7).custom_flags(FLAG_BACKUP_SEMANTICS | FLAG_SEQUENTIAL_SCAN).open(src) {
        Ok(f) => f,
        Err(e) => {
            ctx.stats.error(src, format!("ouverture impossible ({e})"), progress);
            return Ok(false);
        }
    };
    let mut dfile = match File::create(dst) {
        Ok(f) => f,
        Err(e) => {
            return match fatal_code(io_code(&e)) {
                Some(msg) => Err(msg.into()),
                None => {
                    ctx.stats.error(src, format!("création impossible ({e})"), progress);
                    Ok(false)
                }
            }
        }
    };
    let mut total = 0u64;
    loop {
        if progress.checkpoint().is_err() {
            drop(dfile);
            let _ = std::fs::remove_file(dst);
            ctx.stats.cancelled = true;
            return Ok(false);
        }
        let n = match sfile.read(&mut ctx.buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(dfile);
                let _ = std::fs::remove_file(dst);
                ctx.stats.error(src, format!("lecture impossible ({e})"), progress);
                return Ok(false);
            }
        };
        if let Err(e) = dfile.write_all(&ctx.buf[..n]) {
            drop(dfile);
            let _ = std::fs::remove_file(dst);
            return match fatal_code(io_code(&e)) {
                Some(msg) => Err(msg.into()),
                None => {
                    ctx.stats.error(src, format!("écriture impossible ({e})"), progress);
                    Ok(false)
                }
            };
        }
        total += n as u64;
        progress.add_bytes(n as u64);
    }
    set_times(&dfile, &times_of(md));
    drop(dfile);
    set_attrs(dst, attrs);
    ctx.stats.files += 1;
    ctx.stats.bytes += total;
    Ok(false)
}

enum Frame {
    Enter(PathBuf, PathBuf, bool),
    /// Tous les enfants sont copiés : la date du dossier peut être remise.
    Leave(PathBuf, Times, u32),
}

/// Copie tout le contenu de `src_root` dans `dst_root` (qui doit exister).
/// `Err` seulement si la copie entière est condamnée (cible pleine ou disparue).
pub fn copy_tree(src_root: &Path, dst_root: &Path, opts: &Options, progress: &mut dyn Progress) -> Result<FileCopyStats, String> {
    enable_privilege("SeBackupPrivilege");
    enable_privilege("SeRestorePrivilege");
    enable_privilege("SeSecurityPrivilege");
    enable_privilege("SeTakeOwnershipPrivilege");
    let mut ctx = Ctx { opts, stats: FileCopyStats::default(), links: HashMap::new(), buf: vec![0u8; BUF] };
    let mut stack = vec![Frame::Enter(src_root.to_path_buf(), dst_root.to_path_buf(), true)];
    while let Some(frame) = stack.pop() {
        let (sdir, ddir, is_root) = match frame {
            Frame::Leave(dst, times, attrs) => {
                if let Ok(f) = OpenOptions::new().access_mode(0x100).share_mode(7).custom_flags(FLAG_BACKUP_SEMANTICS | FLAG_OPEN_REPARSE_POINT).open(&dst) {
                    set_times(&f, &times);
                }
                set_attrs(&dst, attrs);
                continue;
            }
            Frame::Enter(s, d, r) => (s, d, r),
        };
        let entries = match std::fs::read_dir(&sdir) {
            Ok(e) => e,
            Err(e) => {
                if is_root {
                    return Err(format!("Lecture de la partition source impossible : {e}"));
                }
                ctx.stats.error(&sdir, format!("dossier illisible ({e})"), progress);
                continue;
            }
        };
        for entry in entries {
            if ctx.stats.cancelled {
                return Ok(ctx.stats);
            }
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    ctx.stats.error(&sdir, format!("entrée illisible ({e})"), progress);
                    continue;
                }
            };
            let name = entry.file_name();
            if is_root && ctx.opts.exclude_root.iter().any(|x| name.to_string_lossy().eq_ignore_ascii_case(x)) {
                continue;
            }
            let (src, dst) = (entry.path(), ddir.join(&name));
            let md = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    ctx.stats.error(&src, format!("propriétés illisibles ({e})"), progress);
                    continue;
                }
            };
            let descend = if ctx.opts.ntfs_target {
                copy_entry_ntfs(&mut ctx, &src, &dst, &md, progress)?
            } else {
                copy_entry_plain(&mut ctx, &src, &dst, &md, progress)?
            };
            if descend {
                ctx.stats.dirs += 1;
                stack.push(Frame::Leave(dst.clone(), times_of(&md), md.file_attributes()));
                stack.push(Frame::Enter(src, dst, false));
            }
        }
    }
    Ok(ctx.stats)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Default)]
    struct P {
        bytes: u64,
        warnings: u32,
    }
    impl Progress for P {
        fn add_bytes(&mut self, n: u64) {
            self.bytes += n;
        }
        fn add_warning(&mut self) {
            self.warnings += 1;
        }
        fn checkpoint(&mut self) -> Result<(), ()> {
            Ok(())
        }
    }

    /// Chemin sans le préfixe `\\?\`, pour les commandes qui ne le comprennent pas.
    fn plain(p: &Path) -> String {
        p.to_string_lossy().trim_start_matches(r"\\?\").to_string()
    }

    pub(crate) fn file_id(p: &Path) -> (u64, u32) {
        let f = OpenOptions::new().access_mode(0).share_mode(7).custom_flags(FLAG_BACKUP_SEMANTICS).open(p).unwrap();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle(&f), &mut info) }.unwrap();
        ((info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64, info.nNumberOfLinks)
    }

    fn scratch(name: &str) -> PathBuf {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("nitrite-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    /// Exécuté sur un vrai Windows (CI) : la copie fidèle garde liens, jonctions,
    /// flux secondaires, attributs, dates et chemins longs.
    #[test]
    fn faithful_copy_keeps_links_junctions_streams_attributes_and_dates() {
        let base = scratch("files");
        let (src, dst) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(src.join("dossier").join("sous")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("a.txt"), b"contenu A").unwrap();
        std::fs::write(src.join("dossier").join("gros.bin"), vec![7u8; 3 * 1024 * 1024 + 123]).unwrap();
        std::fs::write(src.join("dossier").join("sous").join("b.txt"), b"contenu B").unwrap();
        std::fs::hard_link(src.join("a.txt"), src.join("dossier").join("a-lien.txt")).unwrap();
        std::fs::write(src.join("a.txt:note"), b"flux secondaire").unwrap();
        std::fs::write(src.join("pagefile.sys"), b"a exclure").unwrap();
        // Chemin de plus de 260 caractères.
        let mut long = src.join("long");
        for _ in 0..8 {
            long = long.join("x".repeat(40));
        }
        std::fs::create_dir_all(&long).unwrap();
        std::fs::write(long.join("profond.txt"), b"tout au fond").unwrap();
        // Jonction vers un dossier HORS de l'arbre : elle doit être recréée, pas suivie.
        let outside = base.join("dehors");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("ne-pas-copier.txt"), b"x").unwrap();
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(plain(&src.join("jonction"))).arg(plain(&outside)).output().unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
        // Attributs et date.
        let ro = src.join("dossier").join("sous").join("b.txt");
        unsafe { SetFileAttributesW(&HSTRING::from(ro.as_os_str()), FILE_FLAGS_AND_ATTRIBUTES(ATTR_READONLY | ATTR_HIDDEN)) }.unwrap();
        let old = Times { created: 130_000_000_000_000_000, accessed: 130_000_000_000_000_000, written: 130_500_000_000_000_000 };
        let f = OpenOptions::new().access_mode(0x100).share_mode(7).open(src.join("a.txt")).unwrap();
        set_times(&f, &old);
        drop(f);

        let mut p = P::default();
        let stats = copy_tree(&src, &dst, &Options { ntfs_target: true, exclude_root: WINDOWS_ROOT_EXCLUSIONS }, &mut p).unwrap();
        assert_eq!(stats.error_count, 0, "{:?}", stats.errors);
        assert!(!stats.cancelled);

        assert_eq!(std::fs::read(dst.join("a.txt")).unwrap(), b"contenu A");
        assert_eq!(std::fs::read(dst.join("dossier").join("gros.bin")).unwrap(), vec![7u8; 3 * 1024 * 1024 + 123]);
        assert_eq!(std::fs::read(dst.join("a.txt:note")).unwrap(), b"flux secondaire");
        let mut dlong = dst.join("long");
        for _ in 0..8 {
            dlong = dlong.join("x".repeat(40));
        }
        assert_eq!(std::fs::read(dlong.join("profond.txt")).unwrap(), b"tout au fond");
        assert!(!dst.join("pagefile.sys").exists(), "les fichiers exclus ne sont pas copiés");
        // Lien physique : un seul fichier sous deux noms.
        let (id1, n1) = file_id(&dst.join("a.txt"));
        let (id2, n2) = file_id(&dst.join("dossier").join("a-lien.txt"));
        assert_eq!((id1, n1, n2), (id2, 2, 2));
        assert_eq!(stats.hard_links, 1);
        // Jonction recréée, et le dossier extérieur n'a pas été recopié à sa place.
        let jmd = std::fs::symlink_metadata(dst.join("jonction")).unwrap();
        assert!(jmd.file_attributes() & ATTR_REPARSE != 0, "la jonction est devenue un vrai dossier");
        let link = std::fs::read_link(dst.join("jonction")).unwrap().to_string_lossy().to_lowercase();
        assert_eq!(link.trim_start_matches(r"\\?\").trim_start_matches(r"\??\"), plain(&outside).to_lowercase());
        assert_eq!(stats.reparse_points, 1);
        // Attributs et dates.
        let bmd = std::fs::metadata(dst.join("dossier").join("sous").join("b.txt")).unwrap();
        assert_eq!(bmd.file_attributes() & (ATTR_READONLY | ATTR_HIDDEN), ATTR_READONLY | ATTR_HIDDEN);
        let amd = std::fs::metadata(dst.join("a.txt")).unwrap();
        assert_eq!((amd.creation_time(), amd.last_write_time()), (old.created, old.written));
        let smd = std::fs::metadata(src.join("dossier")).unwrap();
        let dmd = std::fs::metadata(dst.join("dossier")).unwrap();
        assert_eq!(dmd.last_write_time(), smd.last_write_time(), "la date du dossier survit à la copie de son contenu");
        // La source n'a pas bougé.
        assert_eq!(std::fs::read(src.join("a.txt")).unwrap(), b"contenu A");
        assert!(outside.join("ne-pas-copier.txt").exists());

        // Nettoyage (lecture seule à retirer d'abord).
        for root in [&src, &dst] {
            let b = root.join("dossier").join("sous").join("b.txt");
            let _ = unsafe { SetFileAttributesW(&HSTRING::from(b.as_os_str()), FILE_FLAGS_AND_ATTRIBUTES(0x80)) };
        }
        let _ = std::fs::remove_dir(dst.join("jonction"));
        let _ = std::fs::remove_dir(src.join("jonction"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn plain_copy_for_fat_targets_copies_data_and_reports_links() {
        let base = scratch("plain");
        let (src, dst) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(src.join("EFI").join("Boot")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("EFI").join("Boot").join("bootx64.efi"), vec![1u8; 200_000]).unwrap();
        let outside = base.join("dehors");
        std::fs::create_dir_all(&outside).unwrap();
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(plain(&src.join("jonction"))).arg(plain(&outside)).output().unwrap();
        assert!(ok.status.success());
        let mut p = P::default();
        let stats = copy_tree(&src, &dst, &Options { ntfs_target: false, exclude_root: &[] }, &mut p).unwrap();
        assert_eq!(std::fs::read(dst.join("EFI").join("Boot").join("bootx64.efi")).unwrap(), vec![1u8; 200_000]);
        assert_eq!((stats.files, stats.bytes, p.bytes), (1, 200_000, 200_000));
        assert_eq!(stats.error_count, 1, "la jonction non copiable est signalée, pas ignorée en silence");
        assert!(!dst.join("jonction").exists());
        let _ = std::fs::remove_dir(src.join("jonction"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
