//! Copie de fichiers pour la récupération de données : progression à l'octet,
//! pause / reprise / arrêt, et lecture tolérante aux secteurs défectueux.
//!
//! Garde-fous :
//! - un fichier déjà présent à destination n'est jamais écrasé : s'il est
//!   identique (taille et date) il est ignoré, sinon la copie prend un nom
//!   distinct « nom (2).ext » ;
//! - l'écriture se fait dans un fichier temporaire renommé seulement quand la
//!   copie est complète : un arrêt ou une panne ne laisse jamais un fichier
//!   tronqué portant le nom définitif ;
//! - la source n'est ouverte qu'en lecture ; rien n'y est écrit ni supprimé.

use super::jobs::{Cancelled, JobHandle};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Bloc de lecture normal.
const CHUNK: usize = 1024 * 1024;
/// Bloc de repli autour d'une zone illisible (taille d'un secteur physique 4K).
const SALVAGE_BLOCK: usize = 4096;
/// Suffixe du fichier en cours d'écriture.
const PARTIAL_SUFFIX: &str = ".nitrite-partiel";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    /// Une erreur de lecture fait échouer le fichier.
    Normal,
    /// Disque défaillant : les blocs illisibles sont remplacés par des zéros
    /// et comptés, le reste du fichier est récupéré.
    Salvage,
}

#[derive(Debug)]
pub enum CopyError {
    Cancelled,
    Io(String),
}

impl From<Cancelled> for CopyError {
    fn from(_: Cancelled) -> Self {
        CopyError::Cancelled
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FileOutcome {
    /// Octets réellement lus sur la source.
    pub bytes_read: u64,
    /// Octets illisibles remplacés par des zéros (mode récupération).
    pub bytes_unreadable: u64,
    /// Fichier déjà présent et identique à destination : rien n'a été copié.
    pub already_present: bool,
    /// Chemin final (peut différer de la demande si un autre fichier portait ce nom).
    pub final_path: PathBuf,
}

#[derive(Debug, Default)]
pub struct TreeStats {
    pub files_ok: u64,
    pub files_skipped_identical: u64,
    pub files_partial: u64,
    pub files_failed: u64,
    pub bytes_read: u64,
    pub bytes_unreadable: u64,
    /// Détail des échecs (plafonné, le total est dans `files_failed`).
    pub errors: Vec<String>,
}

impl TreeStats {
    fn push_error(&mut self, msg: String) {
        if self.errors.len() < 200 {
            self.errors.push(msg);
        }
    }
}

/// Taille totale et nombre de fichiers d'une sélection (fichiers et dossiers).
/// Les liens et jonctions ne sont pas suivis. Les dossiers illisibles sont
/// ignorés : le total peut donc être inférieur au réel, jamais inventé.
pub fn measure(paths: &[PathBuf]) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    for p in paths {
        match fs::symlink_metadata(p) {
            Ok(m) if m.is_file() => {
                bytes += m.len();
                files += 1;
            }
            Ok(m) if m.is_dir() => {
                for e in walkdir::WalkDir::new(p).follow_links(false).into_iter().flatten() {
                    if e.file_type().is_file() {
                        if let Ok(m) = e.metadata() {
                            bytes += m.len();
                            files += 1;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (bytes, files)
}

/// Lettre de lecteur d'un chemin Windows (`C:\…`, `\\?\C:\…`), en majuscule.
pub fn drive_letter(path: &str) -> Option<char> {
    let p = path.strip_prefix(r"\\?\").unwrap_or(path);
    let b = p.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        Some((b[0] as char).to_ascii_uppercase())
    } else {
        None
    }
}

/// Vrai si `inner` est `outer` ou se trouve dedans. Comparaison composant par
/// composant (`C:\Doc` ne contient pas `C:\Documents`), insensible à la
/// casse comme le système de fichiers Windows, antislash et barre oblique confondus.
pub fn is_inside(inner: &Path, outer: &Path) -> bool {
    let norm = |p: &Path| -> Vec<String> {
        let s = p.to_string_lossy().to_lowercase();
        s.strip_prefix(r"\\?\")
            .unwrap_or(&s)
            .split(['\\', '/'])
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (i, o) = (norm(inner), norm(outer));
    !o.is_empty() && i.len() >= o.len() && i[..o.len()] == o[..]
}

/// Espace libre du volume qui contient `path`.
#[cfg(target_os = "windows")]
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    // Remonter au premier dossier existant : la destination peut ne pas encore exister.
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            return None;
        }
    }
    let wide: Vec<u16> = probe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free: u64 = 0;
    // SAFETY : `wide` est terminé par un zéro et vit pendant l'appel ; `free` est un u64 valide.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None).ok()? };
    Some(free)
}

#[cfg(not(target_os = "windows"))]
pub fn free_space(_path: &Path) -> Option<u64> {
    None
}

/// Espace total et libre d'un volume (`C:\`).
#[cfg(target_os = "windows")]
pub fn volume_space(root: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = root.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY : chaîne terminée par un zéro, pointeurs de sortie valides.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), None, Some(&mut total), Some(&mut free)).ok()? };
    Some((total, free))
}

#[cfg(not(target_os = "windows"))]
pub fn volume_space(_root: &Path) -> Option<(u64, u64)> {
    None
}

/// Active les privilèges de sauvegarde du processus (administrateur requis) :
/// ils permettent de lire les fichiers d'un autre profil utilisateur, comme
/// le fait `robocopy /B`. Sans effet si le processus n'est pas élevé.
#[cfg(target_os = "windows")]
pub fn enable_backup_privilege() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY : handles et structures locaux, valides pendant les appels ; le
    // jeton est refermé dans tous les cas.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut luid = LUID::default();
        let ok = LookupPrivilegeValueW(None, w!("SeBackupPrivilege"), &mut luid).is_ok() && {
            let tp = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).is_ok()
                && windows::Win32::Foundation::GetLastError().is_ok()
        };
        let _ = CloseHandle(token);
        ok
    }
}

#[cfg(not(target_os = "windows"))]
pub fn enable_backup_privilege() -> bool {
    false
}

fn open_source(src: &Path) -> std::io::Result<File> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Partage complet (le fichier peut être ouvert ailleurs), intention de
        // sauvegarde (lecture malgré les ACL si le privilège est actif),
        // lecture séquentielle.
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2 | 0x4)
            .custom_flags(0x0200_0000 | 0x0800_0000)
            .open(src)
    }
    #[cfg(not(target_os = "windows"))]
    {
        File::open(src)
    }
}

/// Nom libre à côté de `wanted` : « nom (2).ext », « nom (3).ext »…
fn unique_sibling(wanted: &Path) -> PathBuf {
    let stem = wanted.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = wanted.extension().map(|e| e.to_string_lossy().to_string());
    let dir = wanted.parent().map(Path::to_path_buf).unwrap_or_default();
    for n in 2..10_000u32 {
        let name = match &ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let cand = dir.join(name);
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem} ({})", std::process::id()))
}

fn same_size_and_mtime(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    if a.len() != b.len() {
        return false;
    }
    match (a.modified(), b.modified()) {
        (Ok(x), Ok(y)) => {
            let d = if x > y { x.duration_since(y) } else { y.duration_since(x) };
            // FAT/exFAT arrondissent les dates à 2 secondes.
            d.map(|d| d.as_secs() <= 2).unwrap_or(false)
        }
        _ => false,
    }
}

/// Lit `buf.len()` octets à `pos`. `Ok(n)` avec `n < buf.len()` = fin de fichier.
fn read_at(src: &mut File, pos: u64, buf: &mut [u8]) -> std::io::Result<usize> {
    src.seek(SeekFrom::Start(pos))?;
    let mut filled = 0;
    while filled < buf.len() {
        match src.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Copie un fichier. `dst` est le chemin voulu ; voir [`FileOutcome::final_path`].
pub fn copy_file(src: &Path, dst: &Path, mode: CopyMode, job: &JobHandle) -> Result<FileOutcome, CopyError> {
    job.checkpoint()?;
    let io = |ctx: &str, e: std::io::Error| CopyError::Io(format!("{ctx} : {e}"));

    let src_meta = fs::metadata(src).map_err(|e| io("lecture des informations de la source", e))?;
    let len = src_meta.len();

    let mut final_path = dst.to_path_buf();
    if let Ok(existing) = fs::metadata(dst) {
        if existing.is_file() && same_size_and_mtime(&src_meta, &existing) {
            job.add_bytes(len);
            return Ok(FileOutcome { already_present: true, final_path, ..Default::default() });
        }
        final_path = unique_sibling(dst);
    }
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).map_err(|e| io("création du dossier de destination", e))?;
    }

    let mut input = open_source(src).map_err(|e| io("ouverture de la source", e))?;

    let mut partial = final_path.clone().into_os_string();
    partial.push(PARTIAL_SUFFIX);
    let partial = PathBuf::from(partial);
    let mut output = File::create(&partial).map_err(|e| io("création du fichier de destination", e))?;

    let mut outcome = FileOutcome { final_path: final_path.clone(), ..Default::default() };
    let result = copy_stream(&mut input, &mut output, len, mode, job, &mut outcome);

    let result = result.and_then(|_| {
        output.sync_all().map_err(|e| io("écriture sur le disque de destination", e))?;
        if let Ok(mtime) = src_meta.modified() {
            let _ = output.set_modified(mtime);
        }
        Ok(())
    });
    drop(output);

    match result {
        Ok(()) => {
            fs::rename(&partial, &final_path).map_err(|e| {
                let _ = fs::remove_file(&partial);
                io("finalisation du fichier de destination", e)
            })?;
            Ok(outcome)
        }
        Err(e) => {
            // Jamais de fichier incomplet laissé derrière.
            let _ = fs::remove_file(&partial);
            Err(e)
        }
    }
}

fn copy_stream(
    input: &mut File,
    output: &mut File,
    len: u64,
    mode: CopyMode,
    job: &JobHandle,
    outcome: &mut FileOutcome,
) -> Result<(), CopyError> {
    let mut buf = vec![0u8; CHUNK];
    let zeros = [0u8; SALVAGE_BLOCK];
    let mut pos = 0u64;
    let w = |e: std::io::Error| CopyError::Io(format!("écriture à destination : {e}"));

    while pos < len {
        job.checkpoint()?;
        let want = CHUNK.min((len - pos) as usize);
        match read_at(input, pos, &mut buf[..want]) {
            Ok(0) => break, // fichier raccourci pendant la copie
            Ok(n) => {
                output.write_all(&buf[..n]).map_err(w)?;
                outcome.bytes_read += n as u64;
                pos += n as u64;
                job.add_bytes(n as u64);
            }
            Err(e) if mode == CopyMode::Normal => {
                return Err(CopyError::Io(format!("lecture de la source à l'octet {pos} : {e}")));
            }
            Err(_) => {
                // Zone illisible : on la reprend par blocs de 4 Ko pour ne
                // perdre que les blocs réellement défectueux.
                let end = pos + want as u64;
                while pos < end {
                    job.checkpoint()?;
                    let blk = SALVAGE_BLOCK.min((end - pos) as usize);
                    match read_at(input, pos, &mut buf[..blk]) {
                        Ok(n) if n == blk => {
                            output.write_all(&buf[..blk]).map_err(w)?;
                            outcome.bytes_read += blk as u64;
                        }
                        Ok(n) => {
                            // Lecture courte hors fin de fichier : le reste du bloc est perdu.
                            output.write_all(&buf[..n]).map_err(w)?;
                            output.write_all(&zeros[..blk - n]).map_err(w)?;
                            outcome.bytes_read += n as u64;
                            outcome.bytes_unreadable += (blk - n) as u64;
                        }
                        Err(_) => {
                            output.write_all(&zeros[..blk]).map_err(w)?;
                            outcome.bytes_unreadable += blk as u64;
                        }
                    }
                    pos += blk as u64;
                    job.add_bytes(blk as u64);
                }
            }
        }
    }
    Ok(())
}

/// Copie `src` (fichier ou dossier) dans le dossier `dst_dir`, sous son nom.
/// Un dossier est recopié avec toute son arborescence ; les liens et
/// jonctions ne sont pas suivis.
pub fn copy_into(
    src: &Path,
    dst_dir: &Path,
    mode: CopyMode,
    job: &JobHandle,
    stats: &mut TreeStats,
) -> Result<(), Cancelled> {
    let Some(name) = src.file_name() else {
        stats.files_failed += 1;
        stats.push_error(format!("{} : chemin sans nom de fichier", src.display()));
        return Ok(());
    };
    let target = dst_dir.join(name);

    let meta = match fs::symlink_metadata(src) {
        Ok(m) => m,
        Err(e) => {
            stats.files_failed += 1;
            stats.push_error(format!("{} : {e}", src.display()));
            return Ok(());
        }
    };

    if meta.is_file() {
        return copy_one(src, &target, mode, job, stats);
    }
    if !meta.is_dir() {
        return Ok(()); // lien ou jonction : ignoré
    }

    for entry in walkdir::WalkDir::new(src).follow_links(false) {
        job.checkpoint()?;
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                stats.files_failed += 1;
                stats.push_error(format!("dossier illisible : {e}"));
                job.add_warning();
                continue;
            }
        };
        let Ok(rel) = entry.path().strip_prefix(src) else { continue };
        let out = target.join(rel);
        let ft = entry.file_type();
        if ft.is_dir() {
            if let Err(e) = fs::create_dir_all(&out) {
                stats.files_failed += 1;
                stats.push_error(format!("{} : {e}", out.display()));
            }
        } else if ft.is_file() {
            copy_one(entry.path(), &out, mode, job, stats)?;
        }
    }
    Ok(())
}

fn copy_one(src: &Path, dst: &Path, mode: CopyMode, job: &JobHandle, stats: &mut TreeStats) -> Result<(), Cancelled> {
    job.set_message(src.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    let before = job.bytes_done();
    match copy_file(src, dst, mode, job) {
        Ok(o) => {
            stats.bytes_read += o.bytes_read;
            stats.bytes_unreadable += o.bytes_unreadable;
            if o.already_present {
                stats.files_skipped_identical += 1;
            } else if o.bytes_unreadable > 0 {
                stats.files_partial += 1;
                job.add_warning();
                stats.push_error(format!(
                    "{} : {} Ko illisibles remplacés par des zéros",
                    src.display(),
                    o.bytes_unreadable.div_ceil(1024)
                ));
            } else {
                stats.files_ok += 1;
            }
            job.add_items(1);
            Ok(())
        }
        Err(CopyError::Cancelled) => Err(Cancelled),
        Err(CopyError::Io(e)) => {
            stats.files_failed += 1;
            stats.push_error(format!("{} : {e}", src.display()));
            job.add_warning();
            // La progression avance quand même de la taille du fichier manqué,
            // sinon le pourcentage n'atteindrait jamais la fin.
            if let Ok(m) = fs::metadata(src) {
                let counted = job.bytes_done().saturating_sub(before);
                job.add_bytes(m.len().saturating_sub(counted));
            }
            job.add_items(1);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::jobs;
    use std::sync::Arc;

    fn job() -> JobHandle {
        jobs::start_with("test", "copie", true, Arc::new(|_| {}))
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nitrite_copy_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn data(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn copie_exacte_avec_date_et_progression() {
        let d = tmp("exact");
        let src = d.join("src.bin");
        let content = data(CHUNK * 2 + 12345);
        fs::write(&src, &content).unwrap();
        let j = job();
        j.set_total_bytes(content.len() as u64);
        let o = copy_file(&src, &d.join("out").join("src.bin"), CopyMode::Normal, &j).unwrap();
        assert_eq!(fs::read(&o.final_path).unwrap(), content);
        assert_eq!(o.bytes_read, content.len() as u64);
        assert_eq!(o.bytes_unreadable, 0);
        assert_eq!(j.snapshot().percent, Some(100.0));
        let (a, b) = (fs::metadata(&src).unwrap(), fs::metadata(&o.final_path).unwrap());
        assert!(same_size_and_mtime(&a, &b), "la date de modification est conservée");
        assert!(!d.join("out").join(format!("src.bin{PARTIAL_SUFFIX}")).exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn fichier_identique_ignore_et_fichier_different_jamais_ecrase() {
        let d = tmp("noclobber");
        let src = d.join("a.txt");
        fs::write(&src, b"contenu source").unwrap();
        let out = d.join("out");
        let j = job();

        let first = copy_file(&src, &out.join("a.txt"), CopyMode::Normal, &j).unwrap();
        assert!(!first.already_present);
        let again = copy_file(&src, &out.join("a.txt"), CopyMode::Normal, &j).unwrap();
        assert!(again.already_present, "même taille et même date : rien à refaire");

        // Un autre fichier occupe déjà le nom : il doit rester intact.
        let other = d.join("out2");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("a.txt"), b"fichier du client, different").unwrap();
        let o = copy_file(&src, &other.join("a.txt"), CopyMode::Normal, &j).unwrap();
        assert_eq!(o.final_path, other.join("a (2).txt"));
        assert_eq!(fs::read(other.join("a.txt")).unwrap(), b"fichier du client, different");
        assert_eq!(fs::read(other.join("a (2).txt")).unwrap(), b"contenu source");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn arret_ne_laisse_aucun_fichier_incomplet() {
        let d = tmp("cancel");
        let src = d.join("gros.bin");
        fs::write(&src, data(CHUNK * 3)).unwrap();
        let j = job();
        jobs::cancel(j.id());
        let r = copy_file(&src, &d.join("out").join("gros.bin"), CopyMode::Normal, &j);
        assert!(matches!(r, Err(CopyError::Cancelled)));
        let left: Vec<_> = fs::read_dir(d.join("out")).map(|r| r.flatten().collect()).unwrap_or_default();
        assert!(left.is_empty(), "aucun fichier partiel : {left:?}");
        assert!(src.exists(), "la source n'est jamais touchée");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn arborescence_complete_et_statistiques() {
        let d = tmp("tree");
        let src = d.join("Documents");
        fs::create_dir_all(src.join("sous").join("vide")).unwrap();
        fs::write(src.join("un.txt"), b"1").unwrap();
        fs::write(src.join("sous").join("deux.txt"), b"22").unwrap();
        let (bytes, files) = measure(&[src.clone()]);
        assert_eq!((bytes, files), (3, 2));

        let j = job();
        j.set_total_bytes(bytes);
        j.set_total_items(files);
        let mut st = TreeStats::default();
        copy_into(&src, &d.join("cible"), CopyMode::Salvage, &j, &mut st).unwrap();
        assert_eq!((st.files_ok, st.files_failed, st.bytes_read), (2, 0, 3));
        assert_eq!(fs::read(d.join("cible/Documents/sous/deux.txt")).unwrap(), b"22");
        assert!(d.join("cible/Documents/sous/vide").is_dir(), "dossiers vides conservés");
        assert_eq!(j.snapshot().percent, Some(100.0));

        // Relance (reprise après arrêt) : rien n'est recopié ni dupliqué.
        let mut st2 = TreeStats::default();
        copy_into(&src, &d.join("cible"), CopyMode::Salvage, &j, &mut st2).unwrap();
        assert_eq!((st2.files_ok, st2.files_skipped_identical), (0, 2));
        assert!(!d.join("cible/Documents/un (2).txt").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn source_absente_comptee_en_echec_sans_arreter() {
        let d = tmp("missing");
        let j = job();
        let mut st = TreeStats::default();
        copy_into(&d.join("nexistepas.txt"), &d.join("cible"), CopyMode::Normal, &j, &mut st).unwrap();
        assert_eq!(st.files_failed, 1);
        assert_eq!(st.errors.len(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn lettres_et_inclusion() {
        assert_eq!(drive_letter(r"c:\Users"), Some('C'));
        assert_eq!(drive_letter(r"\\?\D:\x"), Some('D'));
        assert_eq!(drive_letter(r"\\serveur\partage"), None);
        assert_eq!(drive_letter(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3"), None);
        assert!(is_inside(Path::new("/a/b/c"), Path::new("/a/b")));
        assert!(is_inside(Path::new("/a/B"), Path::new("/A/b")));
        assert!(!is_inside(Path::new("/a/bc"), Path::new("/a/b")), "préfixe de nom ≠ sous-dossier");
        assert!(!is_inside(Path::new("/a"), Path::new("/a/b")));
        assert!(is_inside(Path::new(r"E:\Users\Client\Documents\Recup"), Path::new(r"e:\users\client\documents")));
        assert!(is_inside(Path::new(r"\\?\E:\Users\Client"), Path::new(r"E:\Users")));
        assert!(!is_inside(Path::new(r"E:\Documents2"), Path::new(r"E:\Documents")));
        assert!(!is_inside(Path::new(r"F:\Users"), Path::new(r"E:\Users")));
    }
}
