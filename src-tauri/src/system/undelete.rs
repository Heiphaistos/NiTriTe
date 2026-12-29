//! Fichiers supprimés d'un volume NTFS, retrouvés dans la table MFT.
//!
//! Quand un fichier est supprimé, son enregistrement dans la MFT reste en
//! place (nom, taille, dates, emplacement des données) jusqu'à ce qu'il soit
//! réutilisé. On lit donc la MFT directement sur le volume, en lecture seule.
//!
//! Rien n'est promis : pour chaque fichier, on dit si ses blocs sont encore
//! libres (récupération plausible), repris en partie ou en totalité par
//! d'autres fichiers (contenu écrasé), et après copie on vérifie que le
//! contenu n'est pas vide et qu'il a la signature de son type.

use super::disk_clone::ntfs::{self, Boot, ATTR_DATA};
use super::disk_clone::raw::{AlignedBuf, BlockSource};
use serde::Serialize;
use std::collections::HashMap;

const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_ATTRIBUTE_LIST: u32 = 0x20;
const ROOT_RECORD: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Chance {
    /// Contenu rangé dans la MFT elle-même : intact.
    Excellent,
    /// Tous les blocs du fichier sont encore libres.
    Good,
    /// Une partie des blocs a été reprise par d'autres fichiers.
    Partial,
    /// Tous les blocs ont été repris, ou leur emplacement est inconnu.
    Lost,
    /// Compressé ou chiffré par NTFS : non pris en charge.
    Unsupported,
}

#[derive(Debug, Clone, Serialize)]
pub struct Deleted {
    pub record: u64,
    pub name: String,
    /// Dossier d'origine, autant qu'on peut le reconstituer.
    pub folder: String,
    /// Le dossier d'origine a été retrouvé jusqu'à la racine.
    pub folder_complete: bool,
    pub size: u64,
    /// Dates au format Windows (centaines de nanosecondes depuis 1601) ; 0 si absente.
    pub modified: u64,
    pub created: u64,
    pub chance: Chance,
    /// Part des blocs repris par d'autres fichiers (0 à 100).
    pub overwritten_percent: f64,
    pub compressed: bool,
    pub encrypted: bool,
    #[serde(skip)]
    parent: u64,
    #[serde(skip)]
    parent_seq: u16,
}

#[derive(Debug, Clone)]
enum Content {
    Resident(Vec<u8>),
    Runs(Vec<(Option<u64>, u64)>),
}

#[derive(Debug, Clone)]
struct Parsed {
    in_use: bool,
    is_dir: bool,
    seq: u16,
    name: String,
    parent: u64,
    parent_seq: u16,
    size: u64,
    modified: u64,
    created: u64,
    content: Option<Content>,
    compressed: bool,
    encrypted: bool,
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap_or([0; 8]))
}

/// Lit un enregistrement MFT (corrections déjà appliquées). `None` si ce n'est
/// pas un enregistrement principal avec un nom.
fn parse_record(rec: &[u8]) -> Option<Parsed> {
    if rec.len() < 0x30 || &rec[0..4] != b"FILE" {
        return None;
    }
    // Enregistrement d'extension d'un autre fichier : pas un fichier en soi.
    if u64_at(rec, 0x20) & 0x0000_FFFF_FFFF_FFFF != 0 {
        return None;
    }
    let flags = u16_at(rec, 0x16);
    let mut best: Option<(u8, String, u64, u16, u64, u64, u64)> = None;
    let mut content = None;
    let (mut compressed, mut encrypted, mut data_size) = (false, false, None);
    for a in ntfs::attributes(rec) {
        if a.kind == ATTR_FILE_NAME {
            let Some(c) = a.resident() else { continue };
            if c.len() < 0x42 {
                continue;
            }
            let (len, namespace) = (c[0x40] as usize, c[0x41]);
            let Some(raw) = c.get(0x42..0x42 + len * 2) else { continue };
            let name = String::from_utf16_lossy(&raw.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).collect::<Vec<_>>());
            // Le nom court (8.3) n'est retenu qu'à défaut du nom long.
            let rank = if namespace == 2 { 0 } else { 1 };
            if best.as_ref().is_none_or(|b| rank > b.0) {
                let parent = u64_at(c, 0);
                best = Some((rank, name, parent & 0x0000_FFFF_FFFF_FFFF, (parent >> 48) as u16, u64_at(c, 0x30), u64_at(c, 0x10), u64_at(c, 0x08)));
            }
        } else if a.kind == ATTR_DATA && a.name_len == 0 && content.is_none() {
            let attr_flags = if a.bytes.len() >= 0x0E { u16_at(a.bytes, 0x0C) } else { 0 };
            compressed = attr_flags & 0x0001 != 0;
            encrypted = attr_flags & 0x4000 != 0;
            if let Some(c) = a.resident() {
                data_size = Some(c.len() as u64);
                content = Some(Content::Resident(c.to_vec()));
            } else if let Some((runs, real)) = a.runs() {
                if a.start_vcn() == 0 {
                    data_size = Some(real);
                    content = Some(Content::Runs(runs));
                }
            }
        }
    }
    let (_, name, parent, parent_seq, name_size, modified, created) = best?;
    Some(Parsed {
        in_use: flags & 1 != 0,
        is_dir: flags & 2 != 0,
        seq: u16_at(rec, 0x10),
        name,
        parent,
        parent_seq,
        // La taille de l'attribut de données fait foi ; celle du nom n'est qu'une copie parfois périmée.
        size: data_size.unwrap_or(name_size),
        modified,
        created,
        content,
        compressed,
        encrypted,
    })
}

/// Octets de [start, start+len) qui tombent dans des plages occupées (triées).
fn used_overlap(used: &[(u64, u64)], start: u64, len: u64) -> u64 {
    let end = start + len;
    let first = used.partition_point(|(s, l)| s + l <= start);
    used[first..].iter().take_while(|(s, _)| *s < end).map(|(s, l)| (s + l).min(end) - (*s).max(start)).sum()
}

fn assess(p: &Parsed, boot: &Boot, used: &[(u64, u64)]) -> (Chance, f64) {
    if p.compressed || p.encrypted {
        return (Chance::Unsupported, 0.0);
    }
    match &p.content {
        Some(Content::Resident(_)) => (Chance::Excellent, 0.0),
        Some(Content::Runs(runs)) => {
            let (mut total, mut taken) = (0u64, 0u64);
            for (lcn, len) in runs {
                if let Some(lcn) = lcn {
                    if lcn.saturating_add(*len) > boot.total_clusters() {
                        return (Chance::Lost, 100.0);
                    }
                    total += len * boot.cluster;
                    taken += used_overlap(used, lcn * boot.cluster, len * boot.cluster);
                }
            }
            if total < p.size.min(1) {
                return (Chance::Lost, 100.0);
            }
            if total == 0 {
                return (Chance::Good, 0.0); // fichier entièrement creux
            }
            let pct = taken as f64 * 100.0 / total as f64;
            (if taken == 0 { Chance::Good } else if taken >= total { Chance::Lost } else { Chance::Partial }, pct)
        }
        None => (Chance::Lost, 100.0),
    }
}

pub struct Scan {
    pub boot: Boot,
    pub mft_runs: Vec<(u64, u64)>,
    pub files: Vec<Deleted>,
    pub records_read: u64,
    pub records_total: u64,
    /// Plus de fichiers supprimés que la limite : liste coupée.
    pub truncated: bool,
    pub cancelled: bool,
    pub notes: Vec<String>,
}

/// Fragments de la MFT (en octets) et nombre d'enregistrements.
fn mft_extents(src: &mut dyn BlockSource, boot: &Boot, notes: &mut Vec<String>) -> Result<(Vec<(u64, u64)>, u64), String> {
    let rec = ntfs::read_system_record(src, boot, 0)?;
    let attrs = ntfs::attributes(&rec);
    let data = attrs.iter().find(|a| a.kind == ATTR_DATA && a.name_len == 0).ok_or("Table MFT illisible.")?;
    let (runs, real) = data.runs().ok_or("Table MFT illisible.")?;
    let mut out = Vec::new();
    let mut covered = 0u64;
    for (lcn, len) in runs {
        let lcn = lcn.ok_or("Table MFT invalide.")?;
        if lcn.saturating_add(len) > boot.total_clusters() {
            return Err("Table MFT invalide (hors du volume).".into());
        }
        out.push((lcn * boot.cluster, len * boot.cluster));
        covered += len * boot.cluster;
    }
    if attrs.iter().any(|a| a.kind == ATTR_ATTRIBUTE_LIST) && covered < real {
        notes.push(format!(
            "La table MFT de ce volume est très fragmentée : {} % seulement a pu être parcourue. Des fichiers supprimés peuvent manquer à la liste.",
            covered * 100 / real.max(1)
        ));
    }
    Ok((out, covered.min(real) / boot.record_size))
}

/// Parcourt toute la MFT. `keep(nom, chance)` choisit les fichiers à lister ;
/// `tick(lus, total)` renvoie faux pour arrêter.
pub fn scan(
    src: &mut dyn BlockSource,
    limit: usize,
    keep: &dyn Fn(&str, Chance) -> bool,
    tick: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Scan, String> {
    let boot = ntfs::read_boot(src)?;
    let mut notes = Vec::new();
    let (mft_runs, total) = mft_extents(src, &boot, &mut notes)?;
    let used = match ntfs::used_byte_ranges(src) {
        Ok((u, _)) => u,
        Err(e) => return Err(format!("{e} Sans la carte d'allocation, impossible de dire quels fichiers sont encore récupérables.")),
    };
    let rs = boot.record_size as usize;
    let per_read = (1024 * 1024 / rs).max(1);
    let mut buf = AlignedBuf::new(per_read * rs);
    let mut dirs: HashMap<u64, (String, u64, u16, u16, bool)> = HashMap::new();
    let mut files: Vec<Deleted> = Vec::new();
    let (mut index, mut truncated, mut cancelled, mut unreadable) = (0u64, false, false, 0u64);
    'outer: for (start, len) in &mft_runs {
        let mut pos = *start;
        let end = start + len;
        while pos < end && index < total {
            if !tick(index, total) {
                cancelled = true;
                break 'outer;
            }
            let n = ((end - pos) as usize).min(per_read * rs);
            let chunk = &mut buf.as_mut()[..n];
            if src.read_at(pos, chunk).is_err() {
                unreadable += (n / rs) as u64;
                index += (n / rs) as u64;
                pos += n as u64;
                continue;
            }
            for rec in chunk.chunks_exact_mut(rs) {
                let number = index;
                index += 1;
                if index > total {
                    break;
                }
                if &rec[0..4] != b"FILE" || ntfs::apply_fixups(rec, boot.bytes_per_sector).is_err() {
                    continue;
                }
                let Some(p) = parse_record(rec) else { continue };
                if p.is_dir {
                    dirs.insert(number, (p.name.clone(), p.parent, p.parent_seq, p.seq, p.in_use));
                    continue;
                }
                if p.in_use || p.size == 0 || p.name.is_empty() {
                    continue;
                }
                let (chance, overwritten_percent) = assess(&p, &boot, &used);
                if !keep(&p.name, chance) {
                    continue;
                }
                if files.len() >= limit {
                    truncated = true;
                    continue;
                }
                files.push(Deleted {
                    record: number, name: p.name, folder: String::new(), folder_complete: false, size: p.size, modified: p.modified,
                    created: p.created, chance, overwritten_percent, compressed: p.compressed, encrypted: p.encrypted,
                    parent: p.parent, parent_seq: p.parent_seq,
                });
            }
            pos += n as u64;
        }
    }
    // Dossier d'origine : on remonte de parent en parent jusqu'à la racine.
    for f in &mut files {
        let mut parts: Vec<&str> = Vec::new();
        let (mut cur, mut want_seq, mut complete) = (f.parent, f.parent_seq, false);
        for _ in 0..64 {
            if cur == ROOT_RECORD {
                complete = true;
                break;
            }
            let Some((name, parent, pseq, seq, in_use)) = dirs.get(&cur) else { break };
            // Un dossier supprimé a son numéro de série augmenté d'un cran ; au-delà, l'emplacement a été réutilisé.
            let same = *seq == want_seq || (!*in_use && seq.wrapping_sub(1) == want_seq);
            if !same {
                break;
            }
            parts.push(name);
            cur = *parent;
            want_seq = *pseq;
        }
        parts.reverse();
        f.folder = if complete { parts.join("\\") } else if parts.is_empty() { "[dossier d'origine inconnu]".into() } else { format!("[…]\\{}", parts.join("\\")) };
        f.folder_complete = complete;
    }
    if unreadable > 0 {
        notes.push(format!("{unreadable} enregistrement(s) de la MFT illisibles (disque abîmé) : des fichiers peuvent manquer."));
    }
    Ok(Scan { boot, mft_runs, files, records_read: index.min(total), records_total: total, truncated, cancelled, notes })
}

/// Relit l'enregistrement `record` (au moment de récupérer : la MFT a pu changer depuis l'analyse).
fn reread(src: &mut dyn BlockSource, boot: &Boot, mft_runs: &[(u64, u64)], record: u64) -> Result<Parsed, String> {
    let mut offset = record * boot.record_size;
    for (start, len) in mft_runs {
        if offset < *len {
            let mut buf = AlignedBuf::new(boot.record_size as usize);
            src.read_at(start + offset, buf.as_mut()).map_err(|e| format!("lecture de la MFT impossible ({e})"))?;
            let mut rec = buf.as_mut().to_vec();
            ntfs::apply_fixups(&mut rec, boot.bytes_per_sector)?;
            return parse_record(&rec).ok_or_else(|| "l'enregistrement a été réutilisé depuis l'analyse".to_string());
        }
        offset -= len;
    }
    Err("enregistrement hors de la MFT".into())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Recovered {
    pub bytes: u64,
    /// Tout le contenu relu est à zéro : données effacées (TRIM d'un SSD), rien à récupérer.
    pub all_zero: bool,
}

/// Copie le contenu du fichier supprimé `expected` dans `out`. Refuse si
/// l'enregistrement ne décrit plus le même fichier.
pub fn recover(
    src: &mut dyn BlockSource,
    boot: &Boot,
    mft_runs: &[(u64, u64)],
    expected: &Deleted,
    out: &mut dyn std::io::Write,
    tick: &mut dyn FnMut(u64) -> bool,
) -> Result<Recovered, String> {
    let p = reread(src, boot, mft_runs, expected.record)?;
    if p.in_use || p.name != expected.name || p.size != expected.size {
        return Err("l'emplacement de ce fichier dans la MFT a été réutilisé depuis l'analyse".into());
    }
    if p.compressed || p.encrypted {
        return Err("fichier compressé ou chiffré par NTFS : récupération non prise en charge".into());
    }
    let werr = |e: std::io::Error| format!("écriture impossible ({e})");
    let mut all_zero = true;
    match p.content {
        Some(Content::Resident(data)) => {
            all_zero = data.iter().all(|b| *b == 0);
            out.write_all(&data).map_err(werr)?;
            Ok(Recovered { bytes: data.len() as u64, all_zero })
        }
        Some(Content::Runs(runs)) => {
            let piece = (1024 * 1024 / boot.cluster).max(1) * boot.cluster;
            let mut buf = AlignedBuf::new(piece as usize);
            let mut left = p.size;
            for (lcn, len) in runs {
                let mut remaining = len * boot.cluster;
                let mut pos = lcn.map(|l| l * boot.cluster);
                while remaining > 0 && left > 0 {
                    if !tick(p.size - left) {
                        return Err("arrêté".into());
                    }
                    let n = piece.min(remaining);
                    let chunk = &mut buf.as_mut()[..n as usize];
                    match pos {
                        Some(at) => {
                            if at + n > boot.fs_size() {
                                return Err("emplacement des données hors du volume".into());
                            }
                            src.read_at(at, chunk).map_err(|e| format!("lecture impossible ({e})"))?;
                        }
                        None => chunk.fill(0),
                    }
                    let take = n.min(left) as usize;
                    if pos.is_some() && all_zero && chunk[..take].iter().any(|b| *b != 0) {
                        all_zero = false;
                    }
                    out.write_all(&chunk[..take]).map_err(werr)?;
                    left -= take as u64;
                    remaining -= n;
                    pos = pos.map(|at| at + n);
                }
            }
            if left > 0 {
                return Err("emplacement des données incomplet dans la MFT".into());
            }
            Ok(Recovered { bytes: p.size, all_zero })
        }
        None => Err("emplacement des données inconnu".into()),
    }
}

/// Le début du fichier correspond-il à son type ? `None` si le type n'a pas de signature connue ici.
pub fn signature_matches(name: &str, head: &[u8]) -> Option<bool> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let sigs: &[&[u8]] = match ext.as_str() {
        "jpg" | "jpeg" => &[&[0xFF, 0xD8, 0xFF]],
        "png" => &[&[0x89, b'P', b'N', b'G']],
        "gif" => &[b"GIF8"],
        "pdf" => &[b"%PDF"],
        "zip" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "jar" | "apk" => &[b"PK\x03\x04", b"PK\x05\x06"],
        "doc" | "xls" | "ppt" | "msi" => &[&[0xD0, 0xCF, 0x11, 0xE0]],
        "rar" => &[b"Rar!"],
        "7z" => &[&[0x37, 0x7A, 0xBC, 0xAF]],
        "exe" | "dll" => &[b"MZ"],
        "bmp" => &[b"BM"],
        "mp3" => &[b"ID3", &[0xFF, 0xFB], &[0xFF, 0xF3], &[0xFF, 0xF2]],
        "mp4" | "mov" | "m4a" | "m4v" | "3gp" => return Some(head.len() >= 8 && &head[4..8] == b"ftyp"),
        "mkv" | "webm" => &[&[0x1A, 0x45, 0xDF, 0xA3]],
        "wav" | "avi" | "webp" => &[b"RIFF"],
        "sqlite" | "db" => &[b"SQLite format 3"],
        "pst" | "ost" => &[b"!BDN"],
        _ => return None,
    };
    Some(sigs.iter().any(|s| head.starts_with(s)))
}

/// Nom de fichier ou de dossier sûr pour la destination.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let trimmed = cleaned.trim().trim_end_matches('.').to_string();
    let upper = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (upper.len() == 4 && (upper.starts_with("COM") || upper.starts_with("LPT")) && upper.as_bytes()[3].is_ascii_digit());
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "sans-nom".into()
    } else if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.chars().take(200).collect()
    }
}

// ── Commandes ───────────────────────────────────────────────────────────────

const LIST_LIMIT: usize = 50_000;

#[derive(Debug, Clone, Serialize)]
pub struct ScanView {
    pub drive: String,
    pub files: Vec<Deleted>,
    pub records_read: u64,
    pub records_total: u64,
    pub truncated: bool,
    pub cancelled: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecoverItem {
    pub name: String,
    pub output: String,
    /// "ok", "suspect" (copié mais contenu douteux), "vide" (données effacées), "echec".
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RecoverReport {
    pub recovered: u32,
    pub suspect: u32,
    pub wiped: u32,
    pub failed: u32,
    pub bytes: u64,
    pub folder: String,
    pub items: Vec<RecoverItem>,
    pub cancelled: bool,
}

/// La destination doit être ailleurs que sur le volume analysé : y écrire
/// écraserait justement les fichiers qu'on cherche à récupérer.
pub fn destination_refusal(source_letter: char, destination: &str) -> Option<String> {
    let d = destination.trim();
    let b = d.as_bytes();
    if d.starts_with(r"\\") && !d.starts_with(r"\\?\") && !d.starts_with(r"\\.\") {
        return None; // partage réseau
    }
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Some("Indiquez un dossier de destination complet (ex. E:\\Recuperation).".into());
    }
    if (b[0] as char).eq_ignore_ascii_case(&source_letter) {
        return Some(format!(
            "Destination refusée : elle est sur le lecteur {}: lui-même. Y écrire écraserait les fichiers supprimés que vous voulez récupérer. Choisissez un autre disque.",
            source_letter.to_ascii_uppercase()
        ));
    }
    None
}

/// Résultat après copie : (statut, explication).
pub fn verdict(file: &Deleted, r: &Recovered, head: &[u8]) -> (&'static str, String) {
    if r.all_zero {
        return ("vide", "Le contenu relu est entièrement vide : les données ont été effacées (TRIM d'un SSD le plus souvent). Rien à récupérer.".into());
    }
    match signature_matches(&file.name, head) {
        Some(false) => ("suspect", "Le début du fichier ne correspond pas à son type : contenu probablement écrasé par d'autres données.".into()),
        _ if file.chance == Chance::Partial => (
            "suspect",
            format!("{:.0} % de ses blocs ont été repris par d'autres fichiers : contenu en partie écrasé.", file.overwritten_percent),
        ),
        Some(true) => ("ok", "Copié ; le début du fichier correspond bien à son type.".into()),
        None => ("ok", "Copié ; ses blocs n'avaient pas été réutilisés (contenu non vérifiable pour ce type de fichier).".into()),
    }
}

#[cfg(target_os = "windows")]
pub mod sys {
    use super::*;
    use crate::error::NiTriTeError;
    use crate::system::disk_clone::exec::VolReader;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct Cached {
        drive: char,
        boot: Boot,
        mft_runs: Vec<(u64, u64)>,
        files: HashMap<u64, Deleted>,
    }
    static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

    fn letter(drive: &str) -> Result<char, NiTriTeError> {
        crate::system::clone::drive_letter_strict(drive).ok_or_else(|| NiTriTeError::CommandDenied("Lecteur invalide.".into()))
    }

    #[tauri::command]
    pub async fn undelete_scan(app: tauri::AppHandle, drive: String, name_filter: String, hide_lost: bool) -> Result<ScanView, NiTriTeError> {
        tokio::task::spawn_blocking(move || {
            let l = letter(&drive)?;
            let mut src = VolReader::open(&format!(r"\\.\{l}:")).map_err(NiTriTeError::System)?;
            let job = crate::system::jobs::start(&app, "undelete-scan", &format!("Recherche des fichiers supprimés sur {l}:"), true);
            job.set_message("Lecture de la table des fichiers (MFT)…");
            let needle = name_filter.trim().to_lowercase();
            let (mut last, mut total_set) = (0u64, false);
            let result = scan(
                &mut src,
                LIST_LIMIT,
                &|name, chance| (!hide_lost || !matches!(chance, Chance::Lost | Chance::Unsupported)) && (needle.is_empty() || name.to_lowercase().contains(&needle)),
                &mut |done, total| {
                    if !total_set {
                        job.set_total_items(total);
                        total_set = true;
                    }
                    job.add_items(done - last);
                    last = done;
                    job.checkpoint().is_ok()
                },
            );
            match result {
                Ok(s) => {
                    let msg = format!("{} fichier(s) supprimé(s) trouvé(s){}", s.files.len(), if s.truncated { " (liste limitée : affinez avec le filtre)" } else { "" });
                    if s.cancelled { job.cancelled(msg) } else { job.done(msg) }
                    let view = ScanView {
                        drive: format!("{l}:"), files: s.files.clone(), records_read: s.records_read, records_total: s.records_total,
                        truncated: s.truncated, cancelled: s.cancelled, notes: s.notes.clone(),
                    };
                    if let Ok(mut c) = CACHE.lock() {
                        *c = Some(Cached { drive: l, boot: s.boot, mft_runs: s.mft_runs, files: s.files.into_iter().map(|f| (f.record, f)).collect() });
                    }
                    Ok(view)
                }
                Err(e) => {
                    job.fail(e.clone());
                    Err(NiTriTeError::System(e))
                }
            }
        })
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
    }

    fn unique_path(dir: &Path, name: &str) -> PathBuf {
        let first = dir.join(name);
        if !first.exists() {
            return first;
        }
        let (stem, ext) = match name.rfind('.') {
            Some(i) if i > 0 => (&name[..i], &name[i..]),
            _ => (name, ""),
        };
        (2..10_000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
    }

    fn free_bytes(path: &Path) -> Option<u64> {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let mut free = 0u64;
        // SAFETY : chaîne et entier valides pendant l'appel.
        unsafe { GetDiskFreeSpaceExW(&HSTRING::from(path.as_os_str()), Some(&mut free), None, None) }.ok().map(|_| free)
    }

    #[tauri::command]
    pub async fn undelete_recover(app: tauri::AppHandle, drive: String, records: Vec<u64>, destination: String) -> Result<RecoverReport, NiTriTeError> {
        tokio::task::spawn_blocking(move || {
            let l = letter(&drive)?;
            if let Some(why) = destination_refusal(l, &destination) {
                return Err(NiTriTeError::CommandDenied(why));
            }
            let (boot, mft_runs, wanted) = {
                let guard = CACHE.lock().map_err(|_| NiTriTeError::System("État interne indisponible.".into()))?;
                let c = guard.as_ref().filter(|c| c.drive == l).ok_or_else(|| NiTriTeError::CommandDenied("Relancez d'abord la recherche sur ce lecteur.".into()))?;
                let wanted: Vec<Deleted> = records.iter().filter_map(|r| c.files.get(r).cloned()).collect();
                (c.boot.clone(), c.mft_runs.clone(), wanted)
            };
            if wanted.is_empty() {
                return Err(NiTriTeError::CommandDenied("Aucun fichier sélectionné.".into()));
            }
            let folder = Path::new(destination.trim()).join(format!("Fichiers récupérés {l}"));
            std::fs::create_dir_all(&folder).map_err(|e| NiTriTeError::System(format!("Création du dossier de destination impossible : {e}")))?;
            let total: u64 = wanted.iter().map(|f| f.size).sum();
            if let Some(free) = free_bytes(&folder) {
                if free < total {
                    return Err(NiTriTeError::CommandDenied(format!(
                        "Place insuffisante sur la destination : {:.1} Go libres pour {:.1} Go à récupérer.",
                        free as f64 / 1e9, total as f64 / 1e9
                    )));
                }
            }
            let mut src = VolReader::open(&format!(r"\\.\{l}:")).map_err(NiTriTeError::System)?;
            let job = crate::system::jobs::start(&app, "undelete", &format!("Récupération de {} fichier(s) supprimé(s) de {l}:", wanted.len()), true);
            job.set_total_bytes(total.max(1));
            let mut report = RecoverReport { folder: folder.to_string_lossy().to_string(), ..Default::default() };
            for f in &wanted {
                if job.checkpoint().is_err() {
                    report.cancelled = true;
                    break;
                }
                job.set_message(f.name.clone());
                let dir = f.folder.split('\\').filter(|p| !p.is_empty()).fold(folder.clone(), |d, part| d.join(safe_name(part)));
                let mut item = RecoverItem { name: f.name.clone(), output: String::new(), status: "echec".into(), detail: String::new() };
                let out_path = match std::fs::create_dir_all(&dir) {
                    Ok(()) => unique_path(&dir, &safe_name(&f.name)),
                    Err(e) => {
                        item.detail = format!("dossier de destination impossible à créer ({e})");
                        report.failed += 1;
                        job.add_warning();
                        report.items.push(item);
                        continue;
                    }
                };
                let outcome = std::fs::File::create(&out_path).map_err(|e| format!("création impossible ({e})")).and_then(|mut file| {
                    let mut done = 0u64;
                    let r = recover(&mut src, &boot, &mft_runs, f, &mut file, &mut |pos| {
                        job.add_bytes(pos.saturating_sub(done));
                        done = pos;
                        job.checkpoint().is_ok()
                    })?;
                    job.add_bytes(f.size.saturating_sub(done));
                    let _ = file.sync_all();
                    if f.modified > 116_444_736_000_000_000 {
                        let t = std::time::UNIX_EPOCH + std::time::Duration::from_nanos((f.modified - 116_444_736_000_000_000).saturating_mul(100));
                        let _ = file.set_modified(t);
                    }
                    Ok(r)
                });
                match outcome {
                    Ok(r) => {
                        let mut head = vec![0u8; 32];
                        let n = std::fs::File::open(&out_path).and_then(|mut h| std::io::Read::read(&mut h, &mut head)).unwrap_or(0);
                        let (status, detail) = verdict(f, &r, &head[..n]);
                        item.status = status.into();
                        item.detail = detail;
                        match status {
                            "vide" => {
                                let _ = std::fs::remove_file(&out_path);
                                report.wiped += 1;
                                job.add_warning();
                            }
                            "suspect" => {
                                item.output = out_path.to_string_lossy().to_string();
                                report.suspect += 1;
                                report.bytes += r.bytes;
                                job.add_warning();
                            }
                            _ => {
                                item.output = out_path.to_string_lossy().to_string();
                                report.recovered += 1;
                                report.bytes += r.bytes;
                            }
                        }
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&out_path);
                        if e == "arrêté" {
                            report.cancelled = true;
                            break;
                        }
                        item.detail = e;
                        report.failed += 1;
                        job.add_warning();
                    }
                }
                report.items.push(item);
            }
            let msg = format!(
                "{} récupéré(s), {} douteux, {} vide(s), {} en échec",
                report.recovered, report.suspect, report.wiped, report.failed
            );
            if report.cancelled {
                job.cancelled(msg);
            } else {
                job.finish_with(report.failed == 0 && report.wiped == 0 && report.suspect == 0, msg);
            }
            Ok(report)
        })
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
    }
}

#[cfg(not(target_os = "windows"))]
pub mod sys {
    use super::*;

    #[tauri::command]
    pub async fn undelete_scan(_drive: String, _name_filter: String, _hide_lost: bool) -> Result<ScanView, crate::error::NiTriTeError> {
        Err(crate::error::NiTriTeError::System("Disponible sous Windows uniquement.".into()))
    }

    #[tauri::command]
    pub async fn undelete_recover(_drive: String, _records: Vec<u64>, _destination: String) -> Result<RecoverReport, crate::error::NiTriTeError> {
        Err(crate::error::NiTriTeError::System("Disponible sous Windows uniquement.".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::disk_clone::ntfs::tests::{boot_sector, non_resident, record, resident, Mem};

    const CL: usize = 4096;

    fn file_name(parent: u64, parent_seq: u16, name: &str, size: u64, namespace: u8) -> Vec<u8> {
        let utf: Vec<u16> = name.encode_utf16().collect();
        let mut c = vec![0u8; 0x42 + utf.len() * 2];
        c[0..8].copy_from_slice(&(parent | (parent_seq as u64) << 48).to_le_bytes());
        c[0x08..0x10].copy_from_slice(&131_000_000_000_000_000u64.to_le_bytes());
        c[0x10..0x18].copy_from_slice(&132_000_000_000_000_000u64.to_le_bytes());
        c[0x30..0x38].copy_from_slice(&size.to_le_bytes());
        c[0x40] = utf.len() as u8;
        c[0x41] = namespace;
        for (i, u) in utf.iter().enumerate() {
            c[0x42 + i * 2..0x44 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        resident(ATTR_FILE_NAME, &c)
    }

    fn with_seq(mut rec: Vec<u8>, seq: u16) -> Vec<u8> {
        rec[0x10..0x12].copy_from_slice(&seq.to_le_bytes());
        rec
    }

    /// Volume de 8 Mio (2048 blocs de 4 Ko), MFT au bloc 16 sur 16 blocs (64 enregistrements).
    struct Vol {
        mem: Vec<u8>,
        bitmap: Vec<u8>,
    }
    impl Vol {
        fn new() -> Vol {
            let mut mem = vec![0u8; 8 * 1024 * 1024];
            mem[..512].copy_from_slice(&boot_sector(16384, 8, 16));
            let mut v = Vol { mem, bitmap: vec![0u8; 256] };
            v.mark(0, 40);
            // $MFT : 16 blocs à partir du bloc 16 → 64 enregistrements de 1 Ko.
            v.put(0, record(&[non_resident(ATTR_DATA, &[0x11, 0x10, 0x10, 0x00], 16 * CL as u64)], 1));
            v.put(5, with_seq(record(&[file_name(5, 5, ".", 0, 3)], 3), 5));
            // $Bitmap : 1 bloc au bloc 100.
            v.put(6, record(&[non_resident(ATTR_DATA, &[0x11, 0x01, 0x64, 0x00], 256)], 1));
            v.mark(100, 1);
            v
        }
        fn put(&mut self, n: usize, rec: Vec<u8>) {
            let at = 16 * CL + n * 1024;
            self.mem[at..at + 1024].copy_from_slice(&rec);
        }
        fn mark(&mut self, cluster: usize, count: usize) {
            for c in cluster..cluster + count {
                self.bitmap[c / 8] |= 1 << (c % 8);
            }
        }
        fn fill(&mut self, cluster: usize, count: usize, byte: u8) {
            self.mem[cluster * CL..(cluster + count) * CL].fill(byte);
        }
        fn build(mut self) -> Mem {
            self.mem[100 * CL..100 * CL + 256].copy_from_slice(&self.bitmap);
            Mem(self.mem)
        }
    }

    fn sample() -> Vol {
        let mut v = Vol::new();
        // Dossiers : Users (20, en service), Client (21, en service), Vieux (22, supprimé).
        v.put(20, with_seq(record(&[file_name(5, 5, "Users", 0, 1)], 3), 1));
        v.put(21, with_seq(record(&[file_name(20, 1, "Client", 0, 1)], 3), 4));
        v.put(22, with_seq(record(&[file_name(21, 4, "Vieux", 0, 1)], 2), 3)); // supprimé : série 2 → 3
        // 30 : photo supprimée, 3 blocs au bloc 200, libres.
        v.fill(200, 3, 0xAB);
        v.mem[200 * CL..200 * CL + 3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        v.put(30, record(&[file_name(21, 4, "PHOTO~1.JPG", 10_000, 2), file_name(21, 4, "photo vacances.jpg", 10_000, 1), non_resident(ATTR_DATA, &[0x21, 0x03, 0xC8, 0x00, 0x00], 10_000)], 0));
        // 31 : petit fichier supprimé, contenu dans la MFT, dans le dossier supprimé.
        v.put(31, record(&[file_name(22, 2, "note.txt", 11, 1), resident(ATTR_DATA, b"mot de pass")], 0));
        // 32 : supprimé, 4 blocs au bloc 300 dont 2 repris depuis.
        v.fill(300, 4, 0x11);
        v.mark(302, 2);
        v.put(32, record(&[file_name(5, 5, "rapport.pdf", 16_000, 1), non_resident(ATTR_DATA, &[0x21, 0x04, 0x2C, 0x01, 0x00], 16_000)], 0));
        // 33 : supprimé, entièrement repris.
        v.mark(400, 2);
        v.put(33, record(&[file_name(5, 5, "perdu.docx", 8000, 1), non_resident(ATTR_DATA, &[0x21, 0x02, 0x90, 0x01, 0x00], 8000)], 0));
        // 34 : fichier en service : jamais listé.
        v.mark(500, 1);
        v.put(34, record(&[file_name(5, 5, "vivant.txt", 100, 1), non_resident(ATTR_DATA, &[0x21, 0x01, 0xF4, 0x01, 0x00], 100)], 1));
        // 35 : supprimé, dossier parent réutilisé par autre chose (série différente).
        v.put(35, record(&[file_name(21, 9, "orphelin.txt", 3, 1), resident(ATTR_DATA, b"abc")], 0));
        // 36 : supprimé, blocs libres mais vidés (TRIM).
        v.put(36, record(&[file_name(5, 5, "efface.png", 5000, 1), non_resident(ATTR_DATA, &[0x21, 0x02, 0x58, 0x02, 0x00], 5000)], 0));
        // 37 : supprimé et compressé.
        let mut comp = non_resident(ATTR_DATA, &[0x21, 0x02, 0xBC, 0x02, 0x00], 5000);
        comp[0x0C] = 1;
        v.put(37, record(&[file_name(5, 5, "compresse.log", 5000, 1), comp], 0));
        v
    }

    fn run_scan(mem: &mut Mem) -> Scan {
        scan(mem, 1000, &|_, _| true, &mut |_, _| true).unwrap()
    }

    #[test]
    fn deleted_files_are_listed_with_an_honest_assessment() {
        let mut mem = sample().build();
        let s = run_scan(&mut mem);
        assert_eq!((s.records_total, s.records_read, s.truncated, s.cancelled), (64, 64, false, false));
        let by = |n: &str| s.files.iter().find(|f| f.name == n).unwrap_or_else(|| panic!("{n} absent"));
        assert_eq!(s.files.len(), 7, "{:?}", s.files.iter().map(|f| &f.name).collect::<Vec<_>>());
        assert!(!s.files.iter().any(|f| f.name == "vivant.txt"));
        let photo = by("photo vacances.jpg");
        assert_eq!((photo.chance, photo.size, photo.folder.as_str(), photo.folder_complete), (Chance::Good, 10_000, "Users\\Client", true));
        assert_eq!((photo.created, photo.modified), (131_000_000_000_000_000, 132_000_000_000_000_000));
        let note = by("note.txt");
        assert_eq!((note.chance, note.folder.as_str(), note.folder_complete), (Chance::Excellent, "Users\\Client\\Vieux", true));
        let rapport = by("rapport.pdf");
        assert_eq!((rapport.chance, rapport.overwritten_percent, rapport.folder.as_str()), (Chance::Partial, 50.0, ""));
        assert_eq!(by("perdu.docx").chance, Chance::Lost);
        let orphan = by("orphelin.txt");
        assert_eq!((orphan.folder.as_str(), orphan.folder_complete), ("[dossier d'origine inconnu]", false));
        assert_eq!(by("compresse.log").chance, Chance::Unsupported);
    }

    #[test]
    fn recovery_copies_exact_content_and_flags_wiped_data() {
        let mut mem = sample().build();
        let s = run_scan(&mut mem);
        let by = |n: &str| s.files.iter().find(|f| f.name == n).unwrap().clone();
        let mut out = Vec::new();
        let r = recover(&mut mem, &s.boot, &s.mft_runs, &by("photo vacances.jpg"), &mut out, &mut |_| true).unwrap();
        assert_eq!((r.bytes, r.all_zero, out.len()), (10_000, false, 10_000));
        assert_eq!(&out[..3], &[0xFF, 0xD8, 0xFF]);
        assert!(out[3..].iter().all(|b| *b == 0xAB));
        assert_eq!(signature_matches("photo vacances.jpg", &out), Some(true));
        let mut out = Vec::new();
        recover(&mut mem, &s.boot, &s.mft_runs, &by("note.txt"), &mut out, &mut |_| true).unwrap();
        assert_eq!(out, b"mot de pass");
        // Blocs vidés par le SSD : signalé, pas présenté comme récupéré.
        let mut out = Vec::new();
        let r = recover(&mut mem, &s.boot, &s.mft_runs, &by("efface.png"), &mut out, &mut |_| true).unwrap();
        assert!(r.all_zero);
        assert_eq!(signature_matches("efface.png", &out), Some(false));
        let mut out = Vec::new();
        assert!(recover(&mut mem, &s.boot, &s.mft_runs, &by("compresse.log"), &mut out, &mut |_| true).unwrap_err().contains("non prise en charge"));
        assert!(out.is_empty());
    }

    #[test]
    fn a_record_reused_since_the_scan_is_refused() {
        let mut vol = sample();
        let mut mem = Mem(vol.mem.clone());
        mem.0[100 * CL..100 * CL + 256].copy_from_slice(&vol.bitmap);
        let s = run_scan(&mut mem);
        let photo = s.files.iter().find(|f| f.name == "photo vacances.jpg").unwrap().clone();
        // Entre-temps, Windows a réutilisé l'enregistrement 30 pour un autre fichier.
        vol.put(30, record(&[file_name(5, 5, "nouveau.tmp", 10_000, 1), non_resident(ATTR_DATA, &[0x21, 0x03, 0xC8, 0x00, 0x00], 10_000)], 1));
        let mut changed = vol.build();
        let mut out = Vec::new();
        let e = recover(&mut changed, &s.boot, &s.mft_runs, &photo, &mut out, &mut |_| true).unwrap_err();
        assert!(e.contains("réutilisé"), "{e}");
        assert!(out.is_empty(), "rien n'est écrit pour un fichier qui n'est plus le bon");
    }

    #[test]
    fn scan_can_be_stopped_and_limited() {
        let mut mem = sample().build();
        let s = scan(&mut mem, 2, &|_, _| true, &mut |_, _| true).unwrap();
        assert!(s.truncated && s.files.len() == 2);
        let s = scan(&mut mem, 100, &|_, _| true, &mut |_, _| false).unwrap();
        assert!(s.cancelled && s.files.is_empty());
        // Filtre : seulement les fichiers encore récupérables dont le nom contient « .jpg ».
        let s = scan(&mut mem, 100, &|n, c| n.ends_with(".jpg") && c != Chance::Lost, &mut |_, _| true).unwrap();
        assert_eq!(s.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["photo vacances.jpg"]);
    }

    #[test]
    fn destination_on_the_scanned_volume_is_refused() {
        assert!(destination_refusal('C', r"C:\Recup").unwrap().contains("écraserait"));
        assert!(destination_refusal('c', r"C:\Recup").is_some());
        assert!(destination_refusal('C', r"E:\Recup").is_none());
        assert!(destination_refusal('C', r"\\nas\partage\recup").is_none());
        assert!(destination_refusal('C', "Recup").is_some(), "chemin relatif : on ne sait pas où il tombe");
        assert!(destination_refusal('C', r"\\?\C:\Recup").is_some());
    }

    #[test]
    fn verdict_never_calls_wiped_or_overwritten_content_recovered() {
        let mut f = Deleted {
            record: 1, name: "a.pdf".into(), folder: String::new(), folder_complete: true, size: 10, modified: 0, created: 0,
            chance: Chance::Good, overwritten_percent: 0.0, compressed: false, encrypted: false, parent: 5, parent_seq: 5,
        };
        assert_eq!(verdict(&f, &Recovered { bytes: 10, all_zero: true }, &[0; 10]).0, "vide");
        assert_eq!(verdict(&f, &Recovered { bytes: 10, all_zero: false }, b"%PDF-1.4").0, "ok");
        assert_eq!(verdict(&f, &Recovered { bytes: 10, all_zero: false }, b"\x12\x34garbage").0, "suspect");
        f.chance = Chance::Partial;
        f.overwritten_percent = 40.0;
        let (s, d) = verdict(&f, &Recovered { bytes: 10, all_zero: false }, b"%PDF-1.4");
        assert_eq!(s, "suspect");
        assert!(d.contains("40 %"));
        f.name = "notes.txt".into();
        f.chance = Chance::Good;
        assert!(verdict(&f, &Recovered { bytes: 10, all_zero: false }, b"bonjour").1.contains("non vérifiable"));
    }

    #[test]
    fn overlap_and_names() {
        let used = [(0u64, 100u64), (200, 50), (400, 10)];
        assert_eq!(used_overlap(&used, 50, 200), 50 + 50);
        assert_eq!(used_overlap(&used, 100, 100), 0);
        assert_eq!(used_overlap(&used, 405, 100), 5);
        assert_eq!(safe_name("rapport: final?.pdf"), "rapport_ final_.pdf");
        assert_eq!(safe_name("CON.txt"), "_CON.txt");
        assert_eq!(safe_name(".."), "sans-nom");
        assert_eq!(safe_name("fin. "), "fin");
        assert_eq!(signature_matches("a.PDF", b"%PDF-1.7"), Some(true));
        assert_eq!(signature_matches("a.mp4", b"\x00\x00\x00\x20ftypisom"), Some(true));
        assert_eq!(signature_matches("a.txt", b"bonjour"), None);
        assert_eq!(signature_matches("a.docx", &[0u8; 16]), Some(false));
    }
}
