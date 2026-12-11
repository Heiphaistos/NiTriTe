//! Recherche et suppression de fichiers en double (taille, nom, contenu).
use super::util::err;
use crate::error::NiTriTeError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use walkdir::WalkDir;

const PARTIAL: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    /// Aucun contrôle de contenu (taille seule, ou taille + nom).
    None,
    /// 2 premiers et 2 derniers Mo.
    Partial,
    /// Fichier entier.
    Full,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DupOptions {
    pub folders: Vec<String>,
    pub recursive: bool,
    /// Extensions sans point, minuscules ; vide = tous les fichiers.
    pub extensions: Vec<String>,
    pub same_name: bool,
    pub content: Content,
    pub include_empty: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DupFile {
    pub path: String,
    pub modified: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DupGroup {
    pub size: u64,
    pub files: Vec<DupFile>,
}

fn hash_file(p: &Path, size: u64, mode: Content) -> std::io::Result<[u8; 32]> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut feed = |f: &mut File, mut left: u64, h: &mut Sha256| -> std::io::Result<()> {
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            let n = f.read(&mut buf[..want])?;
            if n == 0 { break; }
            h.update(&buf[..n]);
            left -= n as u64;
        }
        Ok(())
    };
    if mode == Content::Partial && size > 2 * PARTIAL {
        feed(&mut f, PARTIAL, &mut h)?;
        f.seek(SeekFrom::End(-(PARTIAL as i64)))?;
        feed(&mut f, PARTIAL, &mut h)?;
    } else {
        feed(&mut f, size, &mut h)?;
    }
    Ok(h.finalize().into())
}

pub fn find(o: &DupOptions) -> Result<Vec<DupGroup>, NiTriTeError> {
    if o.folders.is_empty() { return Err(err("aucun dossier choisi")); }
    // 1) regroupement par (taille[, nom])
    let mut by_key: HashMap<(u64, String), Vec<(String, u64)>> = HashMap::new();
    for root in &o.folders {
        let mut w = WalkDir::new(root).follow_links(false);
        if !o.recursive { w = w.max_depth(1); }
        for e in w.into_iter().filter_map(Result::ok).filter(|e| e.file_type().is_file()) {
            let Ok(md) = e.metadata() else { continue };
            let size = md.len();
            if size == 0 && !o.include_empty { continue; }
            if !o.extensions.is_empty() {
                let ext = e.path().extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if !o.extensions.contains(&ext) { continue; }
            }
            let name = if o.same_name { e.file_name().to_string_lossy().to_lowercase() } else { String::new() };
            let modified = md.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            by_key.entry((size, name)).or_default().push((e.path().to_string_lossy().into_owned(), modified));
        }
    }
    // 2) affinage par contenu
    let mut groups = Vec::new();
    for ((size, _), files) in by_key.into_iter().filter(|(_, f)| f.len() > 1) {
        if o.content == Content::None || size == 0 {
            groups.push(DupGroup { size, files: files.into_iter().map(|(path, modified)| DupFile { path, modified }).collect() });
            continue;
        }
        let mut by_hash: HashMap<[u8; 32], Vec<DupFile>> = HashMap::new();
        for (path, modified) in files {
            if let Ok(h) = hash_file(Path::new(&path), size, o.content) {
                by_hash.entry(h).or_default().push(DupFile { path, modified });
            }
        }
        groups.extend(by_hash.into_values().filter(|v| v.len() > 1).map(|files| DupGroup { size, files }));
    }
    groups.sort_by(|a, b| (b.size * b.files.len() as u64).cmp(&(a.size * a.files.len() as u64)));
    Ok(groups)
}

#[derive(Debug, Serialize)]
pub struct DeleteResult {
    pub deleted: Vec<String>,
    pub failed: Vec<String>,
}

#[cfg(windows)]
#[repr(C)]
struct ShFileOp {
    hwnd: isize,
    func: u32,
    from: *const u16,
    to: *const u16,
    flags: u16,
    aborted: i32,
    mappings: *mut core::ffi::c_void,
    title: *const u16,
}
#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn SHFileOperationW(op: *mut ShFileOp) -> i32;
}

/// Refuse tout ce qui n'est pas un fichier ordinaire hors du dossier Windows.
fn deletable(p: &Path) -> bool {
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    p.is_file() && !p.to_string_lossy().to_lowercase().starts_with(&win)
}

pub fn delete(paths: &[String], recycle: bool) -> DeleteResult {
    let mut r = DeleteResult { deleted: vec![], failed: vec![] };
    for p in paths {
        let path = Path::new(p);
        let ok = deletable(path) && if recycle { to_recycle_bin(path) } else { std::fs::remove_file(path).is_ok() };
        if ok { r.deleted.push(p.clone()) } else { r.failed.push(p.clone()) }
    }
    r
}

#[cfg(windows)]
fn to_recycle_bin(p: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let mut from: Vec<u16> = p.as_os_str().encode_wide().collect();
    from.extend([0, 0]); // double terminateur exigé par SHFileOperation
    // FO_DELETE | FOF_ALLOWUNDO(0x40) | FOF_NOCONFIRMATION(0x10) | FOF_NOERRORUI(0x400) | FOF_SILENT(0x4)
    let mut op = ShFileOp { hwnd: 0, func: 3, from: from.as_ptr(), to: std::ptr::null(), flags: 0x40 | 0x10 | 0x400 | 0x4, aborted: 0, mappings: std::ptr::null_mut(), title: std::ptr::null() };
    // SAFETY: `from` reste vivant pendant l'appel et est doublement terminé par 0 ; les autres pointeurs sont nuls.
    unsafe { SHFileOperationW(&mut op) == 0 && op.aborted == 0 }
}
#[cfg(not(windows))]
fn to_recycle_bin(_: &Path) -> bool { false }

#[tauri::command]
pub async fn find_duplicate_files(opts: DupOptions) -> Result<Vec<DupGroup>, NiTriTeError> {
    tokio::task::spawn_blocking(move || find(&opts)).await.map_err(|e| err(e.to_string()))?
}

#[tauri::command]
pub async fn delete_duplicate_files(paths: Vec<String>, recycle: bool) -> Result<DeleteResult, NiTriTeError> {
    tokio::task::spawn_blocking(move || delete(&paths, recycle)).await.map_err(|e| err(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn opts(dir: &Path, content: Content, same_name: bool) -> DupOptions {
        DupOptions { folders: vec![dir.to_string_lossy().into()], recursive: true, extensions: vec![], same_name, content, include_empty: false }
    }

    #[test]
    fn detects_by_content_not_just_size() {
        let t = std::env::temp_dir().join(format!("ntr-dup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("a.txt"), b"same content").unwrap();
        fs::write(t.join("b.txt"), b"same content").unwrap();
        fs::write(t.join("c.txt"), b"other bytes!").unwrap(); // même taille, contenu différent
        let by_size = find(&opts(&t, Content::None, false)).unwrap();
        assert_eq!(by_size[0].files.len(), 3);
        let by_content = find(&opts(&t, Content::Full, false)).unwrap();
        assert_eq!(by_content.len(), 1);
        assert_eq!(by_content[0].files.len(), 2);
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn delete_refuses_directories_and_missing() {
        let r = delete(&[std::env::temp_dir().to_string_lossy().into(), "Z:\\nope\\x".into()], false);
        assert!(r.deleted.is_empty() && r.failed.len() == 2);
    }
}
