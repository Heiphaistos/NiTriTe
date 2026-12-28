//! Lecture du journal USN d'un volume NTFS : liste des suppressions récentes.
//!
//! Remplace l'analyse du texte de `fsutil usn readjournal`, qui dépendait de
//! la langue de Windows (« File name » / « Nom du fichier ») et renvoyait une
//! liste vide sur un Windows français. Ici le journal est lu directement
//! (FSCTL_READ_USN_JOURNAL) : noms, dates et dossiers d'origine sont ceux
//! enregistrés par NTFS, sans interprétation de texte.
//!
//! Le journal indique QUELS fichiers ont été supprimés et QUAND. Il ne
//! contient pas leur contenu ni leur taille.

use serde::Serialize;

/// USN_REASON_FILE_DELETE
pub const REASON_FILE_DELETE: u32 = 0x0000_0200;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DeletedEntry {
    pub name: String,
    /// Référence NTFS du dossier parent (48 bits de poids faible = numéro MFT).
    pub parent_ref: u64,
    /// Date de suppression, heure locale « AAAA-MM-JJ HH:MM:SS ».
    pub deleted_at: String,
    pub is_dir: bool,
}

/// FILETIME (100 ns depuis 1601-01-01 UTC) → secondes Unix.
fn filetime_to_unix(ft: i64) -> Option<i64> {
    const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
    if ft <= 0 {
        return None;
    }
    Some(ft / 10_000_000 - EPOCH_DIFF_SECS)
}

fn format_filetime(ft: i64) -> String {
    use chrono::TimeZone;
    filetime_to_unix(ft)
        .and_then(|s| chrono::Local.timestamp_opt(s, 0).single())
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}

/// Décode un tampon renvoyé par FSCTL_READ_USN_JOURNAL : 8 octets (USN
/// suivant) puis une suite d'enregistrements USN_RECORD_V2. Renvoie l'USN
/// suivant et les suppressions trouvées. Tout enregistrement incohérent
/// (longueur nulle, dépassement, version inconnue) arrête proprement la
/// lecture du tampon : aucune valeur n'est devinée.
pub fn parse_usn_buffer(buf: &[u8]) -> (i64, Vec<DeletedEntry>) {
    let mut out = Vec::new();
    let Some(next) = u64_at(buf, 0) else { return (0, out) };
    let mut off = 8usize;
    while off + 60 <= buf.len() {
        let Some(len) = u32_at(buf, off).map(|l| l as usize) else { break };
        if len < 60 || off + len > buf.len() {
            break;
        }
        let rec = &buf[off..off + len];
        off += len;
        // Seul USN_RECORD_V2 est produit par READ_USN_JOURNAL_DATA_V0.
        if u16_at(rec, 4) != Some(2) {
            continue;
        }
        let (Some(parent), Some(ts), Some(reason), Some(attrs), Some(name_len), Some(name_off)) = (
            u64_at(rec, 16),
            u64_at(rec, 32),
            u32_at(rec, 40),
            u32_at(rec, 52),
            u16_at(rec, 56),
            u16_at(rec, 58),
        ) else {
            continue;
        };
        if reason & REASON_FILE_DELETE == 0 {
            continue;
        }
        let (start, n) = (name_off as usize, name_len as usize);
        let Some(raw) = rec.get(start..start + n) else { continue };
        let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let name = String::from_utf16_lossy(&units);
        if name.is_empty() {
            continue;
        }
        out.push(DeletedEntry {
            name,
            parent_ref: parent,
            deleted_at: format_filetime(ts as i64),
            is_dir: attrs & FILE_ATTRIBUTE_DIRECTORY != 0,
        });
    }
    (next as i64, out)
}

/// Résultat d'une lecture du journal.
#[derive(Debug)]
pub struct UsnScan {
    /// Suppressions, de la plus récente à la plus ancienne.
    pub entries: Vec<(DeletedEntry, String)>,
    /// Message quand la lecture n'a pas pu se faire (droits, journal absent…).
    pub error: Option<String>,
}

/// Lit les `max` suppressions les plus récentes du volume `letter` (« C »).
/// Le second élément de chaque couple est le dossier d'origine, vide s'il
/// n'existe plus.
#[cfg(target_os = "windows")]
pub fn read_deleted(letter: char, max: usize) -> UsnScan {
    use std::collections::{HashMap, VecDeque};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Ioctl::{
        FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V0,
    };
    use windows::Win32::System::IO::DeviceIoControl;

    let fail = |msg: String| UsnScan { entries: vec![], error: Some(msg) };

    let vol = match std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2 | 0x4)
        .open(format!(r"\\.\{}:", letter))
    {
        Ok(f) => f,
        Err(e) => {
            return fail(format!(
                "Ouverture du volume {letter}: impossible ({e}). Lancez NiTriTe en administrateur."
            ))
        }
    };
    let h = HANDLE(vol.as_raw_handle());

    let mut journal = USN_JOURNAL_DATA_V0::default();
    let mut ret = 0u32;
    // SAFETY : `journal` est une structure de sortie valide de la taille annoncée.
    let ok = unsafe {
        DeviceIoControl(
            h,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some(&mut journal as *mut _ as *mut _),
            std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut ret),
            None,
        )
    };
    if let Err(e) = ok {
        return fail(format!(
            "Le journal USN du volume {letter}: n'est pas disponible ({e}). Il n'existe que sur NTFS/ReFS et peut être désactivé."
        ));
    }

    let mut read = READ_USN_JOURNAL_DATA_V0 {
        StartUsn: journal.FirstUsn,
        ReasonMask: REASON_FILE_DELETE,
        ReturnOnlyOnClose: 0,
        Timeout: 0,
        BytesToWaitFor: 0,
        UsnJournalID: journal.UsnJournalID,
    };
    let mut buf = vec![0u8; 1024 * 1024];
    let mut recent: VecDeque<DeletedEntry> = VecDeque::with_capacity(max + 1);

    loop {
        let mut got = 0u32;
        // SAFETY : tampons d'entrée et de sortie valides, tailles exactes.
        let ok = unsafe {
            DeviceIoControl(
                h,
                FSCTL_READ_USN_JOURNAL,
                Some(&read as *const _ as *const _),
                std::mem::size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut got),
                None,
            )
        };
        if ok.is_err() || got <= 8 {
            break;
        }
        let (next, entries) = parse_usn_buffer(&buf[..got as usize]);
        for e in entries {
            // Une suppression produit deux enregistrements (suppression, puis
            // suppression + fermeture) : on n'en garde qu'un.
            if recent.back().is_some_and(|p| p.name == e.name && p.parent_ref == e.parent_ref) {
                continue;
            }
            recent.push_back(e);
            if recent.len() > max {
                recent.pop_front();
            }
        }
        if next <= read.StartUsn || next >= journal.NextUsn {
            break;
        }
        read.StartUsn = next;
    }

    // Dossier d'origine : résolu par la référence NTFS du parent.
    let mut cache: HashMap<u64, String> = HashMap::new();
    let entries = recent
        .into_iter()
        .rev()
        .map(|e| {
            let dir = cache
                .entry(e.parent_ref)
                .or_insert_with(|| path_of_file_ref(h, e.parent_ref).unwrap_or_default())
                .clone();
            (e, dir)
        })
        .collect();
    UsnScan { entries, error: None }
}

/// Chemin d'un fichier ou dossier à partir de sa référence NTFS.
#[cfg(target_os = "windows")]
fn path_of_file_ref(volume: windows::Win32::Foundation::HANDLE, file_ref: u64) -> Option<String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, OpenFileById, FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0, FILE_NAME_NORMALIZED, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FileIdType,
    };

    let desc = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FileIdType,
        Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: file_ref as i64 },
    };
    // SAFETY : descripteur initialisé, handle de volume valide pendant l'appel ;
    // le handle obtenu est refermé avant de sortir.
    unsafe {
        let h = OpenFileById(
            volume,
            &desc,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_BACKUP_SEMANTICS.0),
        )
        .ok()?;
        let mut buf = vec![0u16; 1024];
        let n = GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) as usize;
        let _ = CloseHandle(h);
        if n == 0 || n >= buf.len() {
            return None;
        }
        let p = String::from_utf16_lossy(&buf[..n]);
        Some(p.strip_prefix(r"\\?\").unwrap_or(&p).to_string())
    }
}

#[cfg(not(target_os = "windows"))]
pub fn read_deleted(_letter: char, _max: usize) -> UsnScan {
    UsnScan { entries: vec![], error: Some("Disponible sur Windows uniquement.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Construit un USN_RECORD_V2 aligné sur 8 octets.
    fn record(name: &str, parent: u64, filetime: i64, reason: u32, attrs: u32) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let name_bytes = units.len() * 2;
        let len = (60 + name_bytes + 7) & !7;
        let mut r = vec![0u8; len];
        r[0..4].copy_from_slice(&(len as u32).to_le_bytes());
        r[4..6].copy_from_slice(&2u16.to_le_bytes());
        r[16..24].copy_from_slice(&parent.to_le_bytes());
        r[32..40].copy_from_slice(&filetime.to_le_bytes());
        r[40..44].copy_from_slice(&reason.to_le_bytes());
        r[52..56].copy_from_slice(&attrs.to_le_bytes());
        r[56..58].copy_from_slice(&(name_bytes as u16).to_le_bytes());
        r[58..60].copy_from_slice(&60u16.to_le_bytes());
        for (i, u) in units.iter().enumerate() {
            r[60 + i * 2..62 + i * 2].copy_from_slice(&u.to_le_bytes());
        }
        r
    }

    // 2024-01-15 12:00:00 UTC
    const FT: i64 = (1_705_320_000 + 11_644_473_600) * 10_000_000;

    #[test]
    fn decode_les_suppressions_et_ignore_le_reste() {
        let mut buf = 4242i64.to_le_bytes().to_vec();
        buf.extend(record("Facture été 2024.pdf", 0x0005_0000_0000_1234, FT, REASON_FILE_DELETE | 0x8000_0000, 0x20));
        buf.extend(record("modifié.txt", 7, FT, 0x0000_0002, 0x20));
        buf.extend(record("Photos", 9, FT, REASON_FILE_DELETE, 0x10));
        let (next, e) = parse_usn_buffer(&buf);
        assert_eq!(next, 4242);
        assert_eq!(e.len(), 2, "seuls les enregistrements de suppression sont gardés");
        assert_eq!(e[0].name, "Facture été 2024.pdf");
        assert_eq!(e[0].parent_ref, 0x0005_0000_0000_1234);
        assert!(!e[0].is_dir);
        assert_eq!(e[1].name, "Photos");
        assert!(e[1].is_dir);
        assert_eq!(filetime_to_unix(FT), Some(1_705_320_000));
        assert_eq!(e[0].deleted_at.len(), 19, "date complète : {}", e[0].deleted_at);
    }

    #[test]
    fn tampon_corrompu_ne_produit_rien_d_invente() {
        assert_eq!(parse_usn_buffer(&[]).1.len(), 0);
        assert_eq!(parse_usn_buffer(&[0u8; 8]).1.len(), 0);
        // Longueur annoncée plus grande que le tampon.
        let mut buf = 1i64.to_le_bytes().to_vec();
        let mut r = record("a.txt", 1, FT, REASON_FILE_DELETE, 0);
        r[0..4].copy_from_slice(&9999u32.to_le_bytes());
        buf.extend(r);
        assert!(parse_usn_buffer(&buf).1.is_empty());
        // Longueur nulle : pas de boucle infinie.
        let mut buf = 1i64.to_le_bytes().to_vec();
        buf.extend(vec![0u8; 128]);
        assert!(parse_usn_buffer(&buf).1.is_empty());
        // Nom qui déborde de l'enregistrement.
        let mut buf = 1i64.to_le_bytes().to_vec();
        let mut r = record("a.txt", 1, FT, REASON_FILE_DELETE, 0);
        r[56..58].copy_from_slice(&500u16.to_le_bytes());
        buf.extend(r);
        assert!(parse_usn_buffer(&buf).1.is_empty());
    }

    #[test]
    fn date_invalide_laissee_vide() {
        assert_eq!(format_filetime(0), "");
        assert_eq!(format_filetime(-5), "");
    }
}
