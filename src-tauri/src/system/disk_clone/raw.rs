//! Copie bloc par bloc d'une partition : plages occupées (d'après la carte
//! d'allocation NTFS) ou partition entière. Aucun accès direct au matériel :
//! la source et la cible sont des traits, ce qui permet de tester la logique.

pub trait BlockSource {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String>;
}

pub trait BlockSink {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<(), String>;
}

/// Suivi et contrôle de la copie (opération suivie de NiTriTe, ou faux pour les tests).
pub trait Progress {
    fn add_bytes(&mut self, n: u64);
    fn add_warning(&mut self);
    /// `Err` si l'arrêt est demandé ; bloque pendant une pause.
    fn checkpoint(&mut self) -> Result<(), ()>;
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct CopyStats {
    pub bytes_copied: u64,
    /// Octets illisibles sur la source, remplacés par des zéros sur la cible.
    pub bytes_unreadable: u64,
    pub cancelled: bool,
}

/// Plages d'octets occupées d'après la carte d'allocation (un bit par bloc,
/// bit de poids faible en premier). Les plages voisines sont fusionnées.
pub fn used_ranges(bitmap: &[u8], total_clusters: u64, cluster_size: u64) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    let mut run_start: Option<u64> = None;
    let limit = total_clusters.min(bitmap.len() as u64 * 8);
    let mut c = 0u64;
    while c < limit {
        let byte = bitmap[(c / 8) as usize];
        // Octets entièrement pleins ou vides : huit blocs d'un coup.
        if c % 8 == 0 && c + 8 <= limit && (byte == 0 || byte == 0xFF) {
            if byte == 0xFF {
                run_start.get_or_insert(c);
            } else if let Some(s) = run_start.take() {
                out.push((s * cluster_size, (c - s) * cluster_size));
            }
            c += 8;
            continue;
        }
        if byte >> (c % 8) & 1 == 1 {
            run_start.get_or_insert(c);
        } else if let Some(s) = run_start.take() {
            out.push((s * cluster_size, (c - s) * cluster_size));
        }
        c += 1;
    }
    if let Some(s) = run_start {
        out.push((s * cluster_size, (limit - s) * cluster_size));
    }
    out
}

/// Ajoute la fin de partition (secteur d'amorçage de secours NTFS, placé après
/// le dernier bloc) et fusionne les plages qui se touchent ou se chevauchent.
pub fn with_tail(mut ranges: Vec<(u64, u64)>, partition_size: u64, tail: u64) -> Vec<(u64, u64)> {
    let start = partition_size.saturating_sub(tail);
    ranges.push((start, partition_size - start));
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (s, l) in ranges {
        if l == 0 {
            continue;
        }
        match out.last_mut() {
            Some((ps, pl)) if s <= *ps + *pl => *pl = (*pl).max(s + l - *ps),
            _ => out.push((s, l)),
        }
    }
    out
}

pub const CHUNK: usize = 1024 * 1024;
const SALVAGE_BLOCK: usize = 4096;

/// Tampon aligné sur 4 Kio : exigé par les lectures et écritures directes sur un disque.
pub struct AlignedBuf {
    raw: Vec<u8>,
    start: usize,
    len: usize,
}

impl AlignedBuf {
    pub fn new(len: usize) -> AlignedBuf {
        let raw = vec![0u8; len + 4096];
        let start = raw.as_ptr().align_offset(4096);
        AlignedBuf { raw, start, len }
    }
    pub fn as_mut(&mut self) -> &mut [u8] {
        &mut self.raw[self.start..self.start + self.len]
    }
}

/// Le champ « secteurs cachés » du secteur d'amorçage (NTFS et FAT32) doit
/// donner le début de la partition sur le disque : sans cela, un PC en mode
/// BIOS ne démarre pas sur la copie si la partition a changé de place.
/// Ne touche à rien si le secteur n'est ni NTFS ni FAT32. Renvoie vrai si corrigé.
pub fn patch_hidden_sectors(sector: &mut [u8], partition_lba: u64) -> bool {
    if sector.len() < 512 || sector[510] != 0x55 || sector[511] != 0xAA {
        return false;
    }
    let ntfs = &sector[3..11] == b"NTFS    ";
    let fat32 = &sector[0x52..0x5A] == b"FAT32   ";
    if !(ntfs || fat32) || partition_lba > u32::MAX as u64 {
        return false;
    }
    let new = (partition_lba as u32).to_le_bytes();
    if sector[0x1C..0x20] == new {
        return false;
    }
    sector[0x1C..0x20].copy_from_slice(&new);
    true
}

/// Relit des échantillons répartis sur toute la copie et les compare à la
/// source. Renvoie (échantillons comparés, échantillons différents).
/// `skip_first` : octets de tête exclus (secteur d'amorçage, corrigé exprès).
pub fn verify_sample(
    src: &mut dyn BlockSource,
    dst: &mut dyn BlockSource,
    ranges: &[(u64, u64)],
    samples: usize,
    skip_first: u64,
    progress: &mut dyn Progress,
) -> (usize, usize) {
    const SAMPLE: usize = 64 * 1024;
    let usable: Vec<(u64, u64)> = ranges
        .iter()
        .filter_map(|(s, l)| {
            let start = (*s).max(skip_first);
            let end = s + l;
            (end > start && end - start >= 4096).then_some((start, end - start))
        })
        .collect();
    if usable.is_empty() || samples == 0 {
        return (0, 0);
    }
    let step = (usable.len() as f64 / samples as f64).max(1.0);
    let (mut a, mut b) = (AlignedBuf::new(SAMPLE), AlignedBuf::new(SAMPLE));
    let (mut done, mut bad) = (0usize, 0usize);
    let mut i = 0f64;
    while (i as usize) < usable.len() && done < samples {
        if progress.checkpoint().is_err() {
            break;
        }
        let (start, len) = usable[i as usize];
        // Milieu de la plage, ramené à un multiple de 4 Kio.
        let n = (len as usize).min(SAMPLE) / 4096 * 4096;
        let off = start + ((len - n as u64) / 2) / 4096 * 4096;
        let (sa, sb) = (&mut a.as_mut()[..n], &mut b.as_mut()[..n]);
        // Une zone illisible sur la source a été remplacée par des zéros : pas comparable.
        if src.read_at(off, sa).is_ok() {
            done += 1;
            if dst.read_at(off, sb).is_err() || sa != sb {
                bad += 1;
            }
        }
        i += step;
    }
    (done, bad)
}

/// Copie les plages données, de la source vers la cible, aux mêmes positions.
/// Une zone illisible est relue par blocs de 4 Kio ; ce qui reste illisible est
/// remplacé par des zéros et compté. Une erreur d'ÉCRITURE arrête tout : la
/// cible n'est pas fiable.
pub fn copy_ranges(
    src: &mut dyn BlockSource,
    dst: &mut dyn BlockSink,
    ranges: &[(u64, u64)],
    limit: u64,
    progress: &mut dyn Progress,
) -> Result<CopyStats, String> {
    let mut stats = CopyStats::default();
    let mut aligned = AlignedBuf::new(CHUNK);
    let buf = aligned.as_mut();
    for (start, len) in ranges {
        let end = start.checked_add(*len).ok_or("plage invalide")?;
        // Garde-fou : jamais un octet hors de la partition cible.
        if end > limit {
            return Err(format!("Plage hors de la partition cible ({end} > {limit}) : copie arrêtée avant d'écrire."));
        }
        let mut pos = *start;
        while pos < end {
            if progress.checkpoint().is_err() {
                stats.cancelled = true;
                return Ok(stats);
            }
            let n = ((end - pos) as usize).min(CHUNK);
            let chunk = &mut buf[..n];
            if src.read_at(pos, chunk).is_err() {
                // Zone abîmée : on sauve tout ce qui peut l'être, bloc par bloc.
                let mut off = 0usize;
                while off < n {
                    let m = (n - off).min(SALVAGE_BLOCK);
                    if src.read_at(pos + off as u64, &mut chunk[off..off + m]).is_err() {
                        chunk[off..off + m].fill(0);
                        stats.bytes_unreadable += m as u64;
                        progress.add_warning();
                    }
                    off += m;
                }
            }
            dst.write_at(pos, chunk).map_err(|e| format!("Écriture sur la cible impossible à l'octet {pos} : {e}"))?;
            stats.bytes_copied += n as u64;
            progress.add_bytes(n as u64);
            pos += n as u64;
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem {
        data: Vec<u8>,
        bad: Vec<(u64, u64)>,
        writes: Vec<(u64, usize)>,
        fail_write_at: Option<u64>,
    }
    impl Mem {
        fn new(size: usize, fill: impl Fn(usize) -> u8) -> Mem {
            Mem { data: (0..size).map(fill).collect(), bad: vec![], writes: vec![], fail_write_at: None }
        }
    }
    impl BlockSource for Mem {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            let end = offset + buf.len() as u64;
            if self.bad.iter().any(|(s, l)| offset < s + l && *s < end) {
                return Err("erreur de lecture".into());
            }
            buf.copy_from_slice(&self.data[offset as usize..end as usize]);
            Ok(())
        }
    }
    impl BlockSink for Mem {
        fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
            if self.fail_write_at.is_some_and(|f| offset <= f && f < offset + buf.len() as u64) {
                return Err("disque retiré".into());
            }
            self.data[offset as usize..offset as usize + buf.len()].copy_from_slice(buf);
            self.writes.push((offset, buf.len()));
            Ok(())
        }
    }
    #[derive(Default)]
    struct P { bytes: u64, warnings: u32, stop_after: Option<u32>, calls: u32 }
    impl Progress for P {
        fn add_bytes(&mut self, n: u64) { self.bytes += n; }
        fn add_warning(&mut self) { self.warnings += 1; }
        fn checkpoint(&mut self) -> Result<(), ()> {
            self.calls += 1;
            if self.stop_after.is_some_and(|n| self.calls > n) { Err(()) } else { Ok(()) }
        }
    }

    #[test]
    fn bitmap_becomes_merged_byte_ranges() {
        // Blocs 0-9 occupés, 10-15 libres, 16-23 occupés, 26 occupé.
        let bitmap = [0xFF, 0x03, 0xFF, 0x04];
        assert_eq!(used_ranges(&bitmap, 32, 4096), vec![(0, 10 * 4096), (16 * 4096, 8 * 4096), (26 * 4096, 4096)]);
        // Le nombre de blocs borne la lecture de la carte.
        assert_eq!(used_ranges(&[0xFF, 0xFF], 12, 4096), vec![(0, 12 * 4096)]);
        assert!(used_ranges(&[0, 0], 16, 4096).is_empty());
        assert_eq!(used_ranges(&[0b1010_0000], 8, 512), vec![(5 * 512, 512), (7 * 512, 512)]);
    }

    #[test]
    fn tail_is_added_and_overlaps_are_merged() {
        let r = with_tail(vec![(0, 100), (100, 50), (500, 10)], 1000, 64);
        assert_eq!(r, vec![(0, 150), (500, 10), (936, 64)]);
        // La dernière plage occupée touche déjà la fin.
        assert_eq!(with_tail(vec![(900, 100)], 1000, 64), vec![(900, 100)]);
    }

    #[test]
    fn only_used_ranges_are_copied_at_the_same_offsets() {
        let size = 3 * CHUNK;
        let mut src = Mem::new(size, |i| (i % 251) as u8);
        let mut dst = Mem::new(size, |_| 0xEE);
        let ranges = vec![(0, 4096), (CHUNK as u64 + 8192, CHUNK as u64 + 100)];
        let mut p = P::default();
        let s = copy_ranges(&mut src, &mut dst, &ranges, size as u64, &mut p).unwrap();
        assert_eq!(s.bytes_copied, 4096 + CHUNK as u64 + 100);
        assert_eq!(p.bytes, s.bytes_copied);
        assert_eq!(&dst.data[..4096], &src.data[..4096]);
        assert_eq!(&dst.data[CHUNK + 8192..2 * CHUNK + 8292], &src.data[CHUNK + 8192..2 * CHUNK + 8292]);
        assert!(dst.data[4096..CHUNK + 8192].iter().all(|b| *b == 0xEE), "les zones libres ne sont pas écrites");
    }

    #[test]
    fn bad_sectors_are_zero_filled_and_counted_the_rest_is_saved() {
        let size = CHUNK;
        let mut src = Mem::new(size, |i| (i % 250) as u8 + 1);
        src.bad.push((8192, 100));
        let mut dst = Mem::new(size, |_| 0xEE);
        let mut p = P::default();
        let s = copy_ranges(&mut src, &mut dst, &[(0, size as u64)], size as u64, &mut p).unwrap();
        assert_eq!(s.bytes_unreadable, 4096);
        assert_eq!(p.warnings, 1);
        assert!(dst.data[8192..12288].iter().all(|b| *b == 0));
        assert_eq!(&dst.data[..8192], &src.data[..8192]);
        assert_eq!(&dst.data[12288..], &src.data[12288..]);
    }

    #[test]
    fn nothing_is_ever_written_outside_the_target_partition() {
        let mut src = Mem::new(CHUNK, |_| 1);
        let mut dst = Mem::new(CHUNK, |_| 0);
        let e = copy_ranges(&mut src, &mut dst, &[(0, 4096), (CHUNK as u64 - 100, 200)], CHUNK as u64, &mut P::default()).unwrap_err();
        assert!(e.contains("hors de la partition cible"));
    }

    #[test]
    fn hidden_sectors_are_fixed_only_on_ntfs_and_fat32_boot_sectors() {
        let mut ntfs = vec![0u8; 512];
        ntfs[3..11].copy_from_slice(b"NTFS    ");
        ntfs[510] = 0x55;
        ntfs[511] = 0xAA;
        ntfs[0x1C..0x20].copy_from_slice(&2048u32.to_le_bytes());
        assert!(patch_hidden_sectors(&mut ntfs, 206_848));
        assert_eq!(u32::from_le_bytes(ntfs[0x1C..0x20].try_into().unwrap()), 206_848);
        assert!(!patch_hidden_sectors(&mut ntfs, 206_848), "déjà correct");
        let mut other = vec![0xABu8; 512];
        let before = other.clone();
        assert!(!patch_hidden_sectors(&mut other, 4096));
        assert_eq!(other, before, "un secteur inconnu n'est jamais modifié");
        let mut exfat = vec![0u8; 512];
        exfat[3..11].copy_from_slice(b"EXFAT   ");
        exfat[510] = 0x55;
        exfat[511] = 0xAA;
        assert!(!patch_hidden_sectors(&mut exfat, 4096));
    }

    #[test]
    fn sample_verification_sees_a_difference() {
        let size = 4 * CHUNK;
        let mut src = Mem::new(size, |i| (i % 249) as u8);
        let mut same = Mem::new(size, |i| (i % 249) as u8);
        let ranges: Vec<(u64, u64)> = (0..32).map(|i| (i * 131_072, 65_536)).collect();
        assert_eq!(verify_sample(&mut src, &mut same, &ranges, 16, 4096, &mut P::default()), (16, 0));
        let mut diff = Mem::new(size, |i| (i % 249) as u8);
        for r in &ranges {
            diff.data[(r.0 + 40_000) as usize] ^= 0xFF;
        }
        let (n, bad) = verify_sample(&mut src, &mut diff, &ranges, 16, 4096, &mut P::default());
        assert_eq!((n, bad), (16, 16));
        assert_eq!(verify_sample(&mut src, &mut same, &[], 16, 0, &mut P::default()), (0, 0));
    }

    #[test]
    fn write_failure_stops_and_cancel_is_clean() {
        let mut src = Mem::new(2 * CHUNK, |_| 7);
        let mut dst = Mem::new(2 * CHUNK, |_| 0);
        dst.fail_write_at = Some(CHUNK as u64 + 5);
        let e = copy_ranges(&mut src, &mut dst, &[(0, 2 * CHUNK as u64)], 2 * CHUNK as u64, &mut P::default()).unwrap_err();
        assert!(e.contains("Écriture sur la cible impossible"));
        let mut dst = Mem::new(2 * CHUNK, |_| 0);
        let mut p = P { stop_after: Some(1), ..Default::default() };
        let s = copy_ranges(&mut src, &mut dst, &[(0, 2 * CHUNK as u64)], 2 * CHUNK as u64, &mut p).unwrap();
        assert!(s.cancelled);
        assert_eq!(s.bytes_copied, CHUNK as u64);
    }
}
