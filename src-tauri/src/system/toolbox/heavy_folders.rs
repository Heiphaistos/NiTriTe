//! Plus gros dossiers / fichiers d'un lecteur ou d'un dossier (lecture seule : ne supprime rien).
use super::util::err;
use crate::error::NiTriTeError;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const TOP: usize = 50;
/// Profondeur max des dossiers agrégés (au-delà, la taille remonte au parent de profondeur MAX_DEPTH).
const MAX_DEPTH: usize = 6;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SizeEntry {
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HeavyReport {
    pub root: String,
    pub folders: Vec<SizeEntry>,
    pub files: Vec<SizeEntry>,
    pub files_scanned: u64,
}

const SYSTEM_PREFIXES: [&str; 5] = ["windows", "program files", "program files (x86)", "programdata", "$recycle.bin"];

fn is_system_path(root: &Path, p: &Path) -> bool {
    p.strip_prefix(root)
        .ok()
        .and_then(|r| r.components().next())
        .map(|c| SYSTEM_PREFIXES.contains(&c.as_os_str().to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
}

/// Garde les `n` plus grands éléments, triés décroissant.
fn top_n(mut v: Vec<SizeEntry>, n: usize) -> Vec<SizeEntry> {
    v.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    v.truncate(n);
    v
}

pub fn scan(root: &str, hide_system: bool) -> Result<HeavyReport, NiTriTeError> {
    let root_p = PathBuf::from(root);
    if !root_p.is_dir() {
        return Err(err("dossier introuvable"));
    }
    let mut dirs: HashMap<PathBuf, u64> = HashMap::new();
    let mut big_files: Vec<SizeEntry> = Vec::new();
    let mut scanned = 0u64;
    // follow_links(false) : ne suit ni jonctions ni liens symboliques (évite boucles et doubles comptages).
    for e in WalkDir::new(&root_p).follow_links(false).into_iter().filter_map(Result::ok) {
        if !e.file_type().is_file() { continue; }
        let Ok(md) = e.metadata() else { continue };
        let size = md.len();
        scanned += 1;
        if hide_system && is_system_path(&root_p, e.path()) { continue; }
        if big_files.len() < TOP * 4 || size > big_files.last().map_or(0, |f| f.bytes) {
            big_files.push(SizeEntry { path: e.path().to_string_lossy().into_owned(), bytes: size });
            if big_files.len() > TOP * 8 { big_files = top_n(big_files, TOP * 2); }
        }
        let mut cur = e.path().parent();
        while let Some(d) = cur {
            if !d.starts_with(&root_p) { break; }
            let depth = d.strip_prefix(&root_p).map(|r| r.components().count()).unwrap_or(0);
            if depth >= 1 && depth <= MAX_DEPTH { *dirs.entry(d.to_path_buf()).or_default() += size; }
            cur = d.parent();
        }
    }
    let folders = dirs.into_iter().map(|(p, b)| SizeEntry { path: p.to_string_lossy().into_owned(), bytes: b }).collect();
    Ok(HeavyReport {
        root: root.to_string(),
        folders: top_n(folders, TOP),
        files: top_n(big_files, TOP),
        files_scanned: scanned,
    })
}

#[tauri::command]
pub async fn scan_heavy_folders(root: String, hide_system: bool) -> Result<HeavyReport, NiTriTeError> {
    tokio::task::spawn_blocking(move || scan(&root, hide_system))
        .await
        .map_err(|e| err(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_largest_folder_and_file() {
        let t = std::env::temp_dir().join(format!("ntr-heavy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(t.join("a/deep")).unwrap();
        fs::create_dir_all(t.join("b")).unwrap();
        fs::write(t.join("a/deep/big.bin"), vec![0u8; 5000]).unwrap();
        fs::write(t.join("b/small.bin"), vec![0u8; 10]).unwrap();
        let r = scan(t.to_str().unwrap(), false).unwrap();
        assert_eq!(r.files[0].bytes, 5000);
        assert_eq!(r.folders[0].bytes, 5000); // a et a\deep sont à égalité
        assert!(r.folders.iter().any(|f| f.path.ends_with('a')));
        assert_eq!(r.folders.iter().find(|f| f.path.ends_with('b')).unwrap().bytes, 10);
        assert_eq!(r.files_scanned, 2);
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn system_paths_detected() {
        let root = Path::new(r"C:\");
        assert!(is_system_path(root, Path::new(r"C:\Windows\x.dll")));
        assert!(!is_system_path(root, Path::new(r"C:\Users\x.dll")));
    }
}
