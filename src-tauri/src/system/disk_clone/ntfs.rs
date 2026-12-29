//! Lecture directe des structures NTFS sur un volume brut : secteur
//! d'amorçage, enregistrements de la table MFT, carte d'allocation ($Bitmap).
//!
//! Sert à savoir quels blocs sont occupés sans rien demander à Windows : ça
//! marche sur un volume verrouillé, sur un instantané et sur un volume que
//! Windows ne monte plus. Lecture seule, tout est vérifié avant d'être cru.

use super::raw::{used_ranges, AlignedBuf, BlockSource};

#[derive(Debug, Clone, PartialEq)]
pub struct Boot {
    pub bytes_per_sector: u64,
    /// Taille d'un bloc (cluster) en octets.
    pub cluster: u64,
    pub total_sectors: u64,
    /// Premier bloc de la MFT.
    pub mft_lcn: u64,
    /// Taille d'un enregistrement de la MFT en octets.
    pub record_size: u64,
}

impl Boot {
    pub fn total_clusters(&self) -> u64 {
        self.total_sectors * self.bytes_per_sector / self.cluster
    }
    pub fn fs_size(&self) -> u64 {
        self.total_sectors * self.bytes_per_sector
    }
}

fn u16_at(b: &[u8], o: usize) -> u64 {
    u16::from_le_bytes([b[o], b[o + 1]]) as u64
}
fn u32_at(b: &[u8], o: usize) -> u64 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as u64
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap_or([0; 8]))
}

pub fn parse_boot(s: &[u8]) -> Result<Boot, String> {
    if s.len() < 512 || &s[3..11] != b"NTFS    " {
        return Err("Ce volume n'est pas en NTFS.".into());
    }
    let bps = u16_at(s, 0x0B);
    let spc_raw = s[0x0D];
    // Au-delà de 128 secteurs par bloc, la valeur est un exposant négatif.
    let spc = if spc_raw > 0x80 { 1u64.checked_shl(256 - spc_raw as u32).unwrap_or(0) } else { spc_raw as u64 };
    let rec_raw = s[0x40] as i8;
    let cluster = bps * spc;
    let record_size = if rec_raw > 0 { rec_raw as u64 * cluster } else { 1u64.checked_shl((-(rec_raw as i32)) as u32).unwrap_or(0) };
    let b = Boot { bytes_per_sector: bps, cluster, total_sectors: u64_at(s, 0x28), mft_lcn: u64_at(s, 0x30), record_size };
    let sane = matches!(bps, 512 | 1024 | 2048 | 4096)
        && spc.is_power_of_two()
        && cluster <= 2 * 1024 * 1024
        && (1024..=65536).contains(&record_size)
        && record_size % bps == 0
        && b.total_sectors > 0
        && b.mft_lcn > 0
        && b.mft_lcn < b.total_clusters();
    if sane { Ok(b) } else { Err("Secteur d'amorçage NTFS incohérent.".into()) }
}

/// Remet en place les deux derniers octets de chaque secteur d'un
/// enregistrement (NTFS les remplace par un témoin pour détecter une écriture
/// incomplète). Erreur si le témoin ne correspond pas : enregistrement abîmé.
pub fn apply_fixups(rec: &mut [u8], bytes_per_sector: u64) -> Result<(), String> {
    let bps = bytes_per_sector as usize;
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return Err("Enregistrement MFT invalide.".into());
    }
    let (off, count) = (u16_at(rec, 4) as usize, u16_at(rec, 6) as usize);
    if count < 1 || off + count * 2 > rec.len() || (count - 1) * bps > rec.len() {
        return Err("Enregistrement MFT invalide (table de correction).".into());
    }
    let usn = [rec[off], rec[off + 1]];
    for i in 1..count {
        let end = i * bps;
        if rec[end - 2..end] != usn {
            return Err("Enregistrement MFT abîmé (écriture incomplète).".into());
        }
        rec[end - 2] = rec[off + i * 2];
        rec[end - 1] = rec[off + i * 2 + 1];
    }
    Ok(())
}

/// Suite de fragments d'un fichier : (premier bloc ou `None` si trou, nombre de blocs).
pub fn decode_runs(mut b: &[u8]) -> Result<Vec<(Option<u64>, u64)>, String> {
    let mut out = Vec::new();
    let mut lcn = 0i64;
    while let Some(&head) = b.first() {
        if head == 0 {
            return Ok(out);
        }
        let (ls, os) = ((head & 0x0F) as usize, (head >> 4) as usize);
        if ls == 0 || ls > 8 || os > 8 || b.len() < 1 + ls + os {
            return Err("Liste de fragments NTFS invalide.".into());
        }
        let mut len = 0u64;
        for (i, v) in b[1..1 + ls].iter().enumerate() {
            len |= (*v as u64) << (8 * i);
        }
        if os == 0 {
            out.push((None, len));
        } else {
            let mut delta = 0i64;
            for (i, v) in b[1 + ls..1 + ls + os].iter().enumerate() {
                delta |= (*v as i64) << (8 * i);
            }
            // Extension du signe : le décalage est relatif et peut être négatif.
            let shift = 64 - 8 * os as u32;
            delta = (delta << shift) >> shift;
            lcn = lcn.checked_add(delta).filter(|v| *v >= 0).ok_or("Liste de fragments NTFS invalide.")?;
            out.push((Some(lcn as u64), len));
        }
        b = &b[1 + ls + os..];
    }
    Err("Liste de fragments NTFS non terminée.".into())
}

/// Attribut d'un enregistrement MFT (vue sur ses octets).
pub struct Attr<'a> {
    pub kind: u32,
    pub name_len: usize,
    pub non_resident: bool,
    pub bytes: &'a [u8],
}

impl Attr<'_> {
    /// Contenu d'un attribut résident.
    pub fn resident(&self) -> Option<&[u8]> {
        if self.non_resident || self.bytes.len() < 0x18 {
            return None;
        }
        let (len, off) = (u32_at(self.bytes, 0x10) as usize, u16_at(self.bytes, 0x14) as usize);
        self.bytes.get(off..off.checked_add(len)?)
    }
    /// Fragments et taille réelle d'un attribut non résident.
    pub fn runs(&self) -> Option<(Vec<(Option<u64>, u64)>, u64)> {
        if !self.non_resident || self.bytes.len() < 0x40 {
            return None;
        }
        let off = u16_at(self.bytes, 0x20) as usize;
        Some((decode_runs(self.bytes.get(off..)?).ok()?, u64_at(self.bytes, 0x30)))
    }
    /// Premier bloc virtuel couvert (0 sauf si l'attribut est découpé).
    pub fn start_vcn(&self) -> u64 {
        if self.non_resident && self.bytes.len() >= 0x18 { u64_at(self.bytes, 0x10) } else { 0 }
    }
}

/// Attributs d'un enregistrement dont les corrections ont été appliquées.
pub fn attributes(rec: &[u8]) -> Vec<Attr<'_>> {
    let mut out = Vec::new();
    if rec.len() < 0x18 {
        return out;
    }
    let mut pos = u16_at(rec, 0x14) as usize;
    while pos + 16 <= rec.len() {
        let kind = u32_at(rec, pos) as u32;
        if kind == 0xFFFF_FFFF {
            break;
        }
        let len = u32_at(rec, pos + 4) as usize;
        if len < 16 || pos + len > rec.len() {
            break;
        }
        out.push(Attr { kind, name_len: rec[pos + 9] as usize, non_resident: rec[pos + 8] != 0, bytes: &rec[pos..pos + len] });
        pos += len;
    }
    out
}

pub const ATTR_DATA: u32 = 0x80;
const BITMAP_RECORD: u64 = 6;

pub fn read_boot(src: &mut dyn BlockSource) -> Result<Boot, String> {
    let mut buf = AlignedBuf::new(4096);
    src.read_at(0, buf.as_mut()).map_err(|e| format!("Lecture du secteur d'amorçage impossible : {e}"))?;
    parse_boot(buf.as_mut())
}

/// Lit l'enregistrement `index` de la MFT (dans son premier fragment : valable
/// pour les fichiers système, dont $Bitmap).
pub fn read_system_record(src: &mut dyn BlockSource, boot: &Boot, index: u64) -> Result<Vec<u8>, String> {
    let mut buf = AlignedBuf::new(boot.record_size as usize);
    src.read_at(boot.mft_lcn * boot.cluster + index * boot.record_size, buf.as_mut()).map_err(|e| format!("Lecture de la MFT impossible : {e}"))?;
    let mut rec = buf.as_mut().to_vec();
    apply_fixups(&mut rec, boot.bytes_per_sector)?;
    Ok(rec)
}

/// Plages d'octets occupées du volume, lues dans sa carte d'allocation, et
/// taille du système de fichiers.
pub fn used_byte_ranges(src: &mut dyn BlockSource) -> Result<(Vec<(u64, u64)>, u64), String> {
    let boot = read_boot(src)?;
    let rec = read_system_record(src, &boot, BITMAP_RECORD)?;
    let attrs = attributes(&rec);
    let data = attrs
        .iter()
        .find(|a| a.kind == ATTR_DATA && a.name_len == 0)
        .ok_or("Carte d'allocation introuvable dans la MFT.")?;
    let (runs, real_size) = data.runs().ok_or("Carte d'allocation illisible.")?;
    let total_clusters = boot.total_clusters();
    let covered: u64 = runs.iter().map(|r| r.1).sum::<u64>().saturating_mul(boot.cluster);
    if data.start_vcn() != 0 || real_size < total_clusters.div_ceil(8) || covered < real_size {
        return Err("Carte d'allocation incomplète.".into());
    }
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    let piece = (1024 * 1024 / boot.cluster).max(1) * boot.cluster;
    let mut buf = AlignedBuf::new(piece as usize);
    let mut bit = 0u64; // premier bloc décrit par le prochain octet de carte
    for (lcn, len) in runs {
        let lcn = lcn.ok_or("Carte d'allocation invalide (trou).")?;
        if lcn.saturating_add(len) > total_clusters {
            return Err("Carte d'allocation invalide (hors du volume).".into());
        }
        let (mut pos, end) = (lcn * boot.cluster, (lcn + len) * boot.cluster);
        while pos < end && bit < total_clusters {
            let n = piece.min(end - pos);
            let chunk = &mut buf.as_mut()[..n as usize];
            src.read_at(pos, chunk).map_err(|e| format!("Lecture de la carte d'allocation impossible : {e}"))?;
            let bits = (n * 8).min(total_clusters - bit);
            for (s, l) in used_ranges(chunk, bits, boot.cluster) {
                let s = s + bit * boot.cluster;
                match ranges.last_mut() {
                    Some((ps, pl)) if *ps + *pl == s => *pl += l,
                    _ => ranges.push((s, l)),
                }
            }
            bit += n * 8;
            pos += n;
        }
    }
    // Les fichiers système occupent toujours les premiers blocs : une carte vide est une carte fausse.
    if ranges.first().map(|r| r.0) != Some(0) {
        return Err("Carte d'allocation invraisemblable.".into());
    }
    Ok((ranges, boot.fs_size()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) struct Mem(pub Vec<u8>);
    impl BlockSource for Mem {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            let end = offset as usize + buf.len();
            if end > self.0.len() {
                return Err("hors volume".into());
            }
            buf.copy_from_slice(&self.0[offset as usize..end]);
            Ok(())
        }
    }

    pub(crate) fn boot_sector(total_sectors: u64, spc: u8, mft_lcn: u64) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        s[3..11].copy_from_slice(b"NTFS    ");
        s[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
        s[0x0D] = spc;
        s[0x28..0x30].copy_from_slice(&total_sectors.to_le_bytes());
        s[0x30..0x38].copy_from_slice(&mft_lcn.to_le_bytes());
        s[0x40] = 0xF6; // 2^10 = 1024 octets par enregistrement
        s[510] = 0x55;
        s[511] = 0xAA;
        s
    }

    /// Enregistrement MFT de 1024 octets avec ses témoins de fin de secteur en place.
    pub(crate) fn record(attrs: &[Vec<u8>], flags: u16) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        r[6..8].copy_from_slice(&3u16.to_le_bytes());
        r[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes());
        r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        let mut pos = 0x38;
        for a in attrs {
            r[pos..pos + a.len()].copy_from_slice(a);
            pos += a.len();
        }
        r[pos..pos + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        // Témoin 0xBEEF en fin de chaque secteur, vrais octets rangés dans la table.
        r[0x30..0x32].copy_from_slice(&[0xEF, 0xBE]);
        for i in 1..3 {
            let end = i * 512;
            let (a, b) = (r[end - 2], r[end - 1]);
            r[0x30 + i * 2] = a;
            r[0x31 + i * 2] = b;
            r[end - 2] = 0xEF;
            r[end - 1] = 0xBE;
        }
        r
    }

    pub(crate) fn non_resident(kind: u32, runs: &[u8], real_size: u64) -> Vec<u8> {
        let len = (0x40 + runs.len() + 1).div_ceil(8) * 8;
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&kind.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 1;
        a[0x20..0x22].copy_from_slice(&0x40u16.to_le_bytes());
        a[0x28..0x30].copy_from_slice(&real_size.to_le_bytes());
        a[0x30..0x38].copy_from_slice(&real_size.to_le_bytes());
        a[0x40..0x40 + runs.len()].copy_from_slice(runs);
        a
    }

    pub(crate) fn resident(kind: u32, content: &[u8]) -> Vec<u8> {
        let len = (0x18 + content.len()).div_ceil(8) * 8;
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&kind.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[0x10..0x14].copy_from_slice(&(content.len() as u32).to_le_bytes());
        a[0x14..0x16].copy_from_slice(&0x18u16.to_le_bytes());
        a[0x18..0x18 + content.len()].copy_from_slice(content);
        a
    }

    /// Volume de 4 Mio, blocs de 4 Ko (1024 blocs), MFT au bloc 16,
    /// carte d'allocation en deux fragments (blocs 40 puis 30).
    fn volume(bitmap: &[u8; 128]) -> Mem {
        let mut v = vec![0u8; 4 * 1024 * 1024];
        v[..512].copy_from_slice(&boot_sector(8192, 8, 16));
        // Carte de 128 octets : 64 dans le bloc 40, 64 dans le bloc 30 (fragment à décalage négatif).
        // Pour l'essai, chaque fragment ne porte que 64 octets utiles : taille réelle 128, fragments d'un bloc.
        let mut full = vec![0u8; 8192];
        full[..128].copy_from_slice(bitmap);
        v[40 * 4096..41 * 4096].copy_from_slice(&full[..4096]);
        v[30 * 4096..31 * 4096].copy_from_slice(&full[4096..]);
        // Fragments : 1 bloc au 40 (0x11 0x01 0x28), puis 1 bloc à -10 (0x11 0x01 0xF6).
        let data = non_resident(ATTR_DATA, &[0x11, 0x01, 0x28, 0x11, 0x01, 0xF6, 0x00], 128);
        let rec = record(&[data], 1);
        let at = 16 * 4096 + 6 * 1024;
        v[at..at + 1024].copy_from_slice(&rec);
        Mem(v)
    }

    #[test]
    fn boot_sector_is_parsed_and_checked() {
        let b = parse_boot(&boot_sector(8192, 8, 16)).unwrap();
        assert_eq!((b.cluster, b.record_size, b.total_clusters(), b.fs_size()), (4096, 1024, 1024, 4 * 1024 * 1024));
        // Blocs de 2 Mio : valeur codée en exposant.
        let big = boot_sector(1 << 24, 0xF4, 3);
        assert_eq!(parse_boot(&big).unwrap().cluster, 2 * 1024 * 1024);
        assert!(parse_boot(&vec![0u8; 512]).is_err());
        assert!(parse_boot(&boot_sector(8192, 8, 5000)).is_err(), "MFT hors du volume");
        assert!(parse_boot(&boot_sector(8192, 3, 16)).is_err(), "taille de bloc invalide");
    }

    #[test]
    fn runs_with_negative_offsets_and_holes() {
        let r = decode_runs(&[0x21, 0x10, 0x00, 0x01, 0x01, 0x05, 0x11, 0x02, 0xF0, 0x00]).unwrap();
        assert_eq!(r, vec![(Some(256), 16), (None, 5), (Some(240), 2)]);
        assert!(decode_runs(&[0x21, 0x10]).is_err(), "tronquée");
        assert!(decode_runs(&[0x11, 0x01, 0x80, 0x00]).is_err(), "bloc négatif");
        assert!(decode_runs(&[0x11, 0x01, 0x05]).is_err(), "non terminée");
    }

    #[test]
    fn fixups_restore_sector_ends_and_detect_torn_records() {
        let mut rec = record(&[resident(0x10, b"abc")], 1);
        rec[510] = 0xEF; // déjà le témoin
        apply_fixups(&mut rec, 512).unwrap();
        assert_eq!(&rec[510..512], &[0, 0], "les vrais octets sont revenus");
        let mut torn = record(&[resident(0x10, b"abc")], 1);
        torn[1022] = 0x00;
        assert!(apply_fixups(&mut torn, 512).is_err());
    }

    #[test]
    fn used_ranges_come_from_the_on_disk_bitmap() {
        let mut bm = [0u8; 128];
        bm[0] = 0xFF; // blocs 0-7
        bm[1] = 0x0F; // blocs 8-11
        bm[5] = 0x01; // bloc 40 (la carte elle-même)
        bm[127] = 0x80; // dernier bloc (1023)
        let (ranges, fs_size) = used_byte_ranges(&mut volume(&bm)).unwrap();
        assert_eq!(ranges, vec![(0, 12 * 4096), (40 * 4096, 4096), (1023 * 4096, 4096)]);
        assert_eq!(fs_size, 4 * 1024 * 1024);
    }

    #[test]
    fn implausible_or_damaged_bitmaps_are_refused() {
        // Carte vide : refusée plutôt que « rien à copier ».
        assert!(used_byte_ranges(&mut volume(&[0u8; 128])).is_err());
        // Enregistrement $Bitmap abîmé.
        let mut bm = [0u8; 128];
        bm[0] = 1;
        let mut v = volume(&bm);
        v.0[16 * 4096 + 6 * 1024 + 510] ^= 0xFF;
        assert!(used_byte_ranges(&mut v).unwrap_err().contains("abîmé"));
        // Pas du NTFS.
        assert!(used_byte_ranges(&mut Mem(vec![0u8; 8192])).is_err());
    }
}
