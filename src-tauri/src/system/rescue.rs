//! Image d'un disque en fin de vie, à la manière de GNU ddrescue.
//!
//! Un disque mourant ne se lit pas d'une traite : insister sur une zone
//! abîmée l'achève. Ici :
//! 1. passe rapide — gros blocs ; à la première erreur on saute plus loin
//!    (de plus en plus loin tant que ça échoue) pour sauver d'abord tout ce
//!    qui se lit bien ;
//! 2. retour sur les zones sautées ;
//! 3. grattage — les blocs en échec sont relus secteur par secteur ;
//! 4. nouvelles tentatives sur les secteurs illisibles, en sens inverse.
//!
//! Une carte (fichier texte au format de ddrescue, donc relisible par lui)
//! note l'état de chaque zone : l'opération peut être arrêtée, reprise plus
//! tard, sans jamais relire ce qui est déjà sauvé. Les zones non lues restent
//! à zéro dans l'image et sont listées, jamais présentées comme lues.

use super::disk_clone::raw::{AlignedBuf, BlockSink, BlockSource, Progress};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Status {
    /// Pas encore lu.
    Untried,
    /// Bloc en échec à la lecture rapide, pas encore détaillé.
    Failed,
    /// Secteur illisible.
    Bad,
    /// Sauvé dans l'image.
    Done,
}

impl Status {
    fn symbol(self) -> char {
        match self {
            Status::Untried => '?',
            Status::Failed => '*',
            Status::Bad => '-',
            Status::Done => '+',
        }
    }
    fn from_symbol(c: char) -> Option<Status> {
        match c {
            '?' => Some(Status::Untried),
            // « / » (non gratté) de ddrescue : même traitement que « * » ici.
            '*' | '/' => Some(Status::Failed),
            '-' => Some(Status::Bad),
            '+' => Some(Status::Done),
            _ => None,
        }
    }
}

/// Carte du disque : zones contiguës couvrant [0, total), triées, sans trou.
#[derive(Debug, Clone, PartialEq)]
pub struct Map {
    regions: Vec<(u64, u64, Status)>,
    total: u64,
}

impl Map {
    pub fn new(total: u64) -> Map {
        Map { regions: if total > 0 { vec![(0, total, Status::Untried)] } else { vec![] }, total }
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn bytes(&self, status: Status) -> u64 {
        self.regions.iter().filter(|r| r.2 == status).map(|r| r.1).sum()
    }

    pub fn regions(&self, status: Status) -> Vec<(u64, u64)> {
        self.regions.iter().filter(|r| r.2 == status).map(|r| (r.0, r.1)).collect()
    }

    /// Marque [pos, pos+size) avec `status`, en découpant et fusionnant les zones.
    pub fn set(&mut self, pos: u64, size: u64, status: Status) {
        let end = (pos + size).min(self.total);
        if pos >= end {
            return;
        }
        let mut out: Vec<(u64, u64, Status)> = Vec::with_capacity(self.regions.len() + 2);
        let mut push = |s: u64, e: u64, st: Status| {
            if e <= s {
                return;
            }
            match out.last_mut() {
                Some(last) if last.2 == st && last.0 + last.1 == s => last.1 += e - s,
                _ => out.push((s, e - s, st)),
            }
        };
        let mut placed = false;
        for &(s, l, st) in &self.regions {
            let e = s + l;
            if e <= pos || s >= end {
                if s >= end && !placed {
                    push(pos, end, status);
                    placed = true;
                }
                push(s, e, st);
                continue;
            }
            push(s, pos.max(s), st);
            if !placed {
                push(pos, end, status);
                placed = true;
            }
            push(end.min(e), e, st);
        }
        if !placed {
            push(pos, end, status);
        }
        self.regions = out;
    }

    /// Texte au format des cartes de GNU ddrescue.
    pub fn to_text(&self) -> String {
        let mut s = String::from("# Mapfile. Created by NiTriTe (format GNU ddrescue)\n# current_pos  current_status  current_pass\n0x00000000     ?               1\n#      pos        size  status\n");
        for (pos, size, st) in &self.regions {
            s.push_str(&format!("0x{pos:08X}  0x{size:08X}  {}\n", st.symbol()));
        }
        s
    }

    /// Relit une carte. `None` si elle est abîmée ou ne décrit pas un disque
    /// de `total` octets : dans le doute on repart de zéro, on ne devine pas.
    pub fn parse(text: &str, total: u64) -> Option<Map> {
        let hex = |t: &str| u64::from_str_radix(t.trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
        lines.next()?; // ligne d'état courant
        let mut regions = Vec::new();
        let mut expected = 0u64;
        for line in lines {
            let mut it = line.split_whitespace();
            let (pos, size, st) = (hex(it.next()?)?, hex(it.next()?)?, Status::from_symbol(it.next()?.chars().next()?)?);
            if pos != expected || size == 0 {
                return None;
            }
            expected = pos.checked_add(size)?;
            regions.push((pos, size, st));
        }
        (expected == total && total > 0).then_some(Map { regions, total })
    }
}

pub struct Options {
    /// Taille des lectures rapides.
    pub block: u64,
    /// Taille du grattage (secteur physique).
    pub sector: u64,
    /// Nouvelles tentatives sur les secteurs illisibles.
    pub retries: u32,
    /// Saut maximal après des erreurs en série.
    pub max_skip: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options { block: 1024 * 1024, sector: 4096, retries: 1, max_skip: 64 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub cancelled: bool,
    /// Lectures tentées (toutes passes) : sert à vérifier qu'on n'insiste pas.
    pub reads: u64,
    pub read_errors: u64,
}

struct Run<'a> {
    src: &'a mut dyn BlockSource,
    dst: &'a mut dyn BlockSink,
    progress: &'a mut dyn Progress,
    save: &'a mut dyn FnMut(&Map, &str),
    buf: AlignedBuf,
    out: Outcome,
    since_save: u64,
}

impl Run<'_> {
    /// Lit [pos, pos+len) et l'écrit dans l'image. `Ok(false)` si illisible.
    fn rescue(&mut self, map: &mut Map, pos: u64, len: u64, on_fail: Status) -> Result<bool, String> {
        self.out.reads += 1;
        let chunk = &mut self.buf.as_mut()[..len as usize];
        if self.src.read_at(pos, chunk).is_ok() {
            self.dst.write_at(pos, chunk).map_err(|e| format!("Écriture de l'image impossible à l'octet {pos} : {e}"))?;
            map.set(pos, len, Status::Done);
            self.progress.add_bytes(len);
            self.since_save += len;
            Ok(true)
        } else {
            self.out.read_errors += 1;
            map.set(pos, len, on_fail);
            Ok(false)
        }
    }

    /// `Err(())` si l'arrêt est demandé (la carte est enregistrée avant).
    fn pause_point(&mut self, map: &Map, phase: &str) -> Result<(), ()> {
        if self.since_save >= 256 * 1024 * 1024 {
            (self.save)(map, phase);
            self.since_save = 0;
        }
        if self.progress.checkpoint().is_err() {
            (self.save)(map, phase);
            self.out.cancelled = true;
            return Err(());
        }
        Ok(())
    }
}

/// Sauve le disque `src` dans `dst` en suivant `map` (neuve ou reprise).
/// `save` est appelé régulièrement et à chaque arrêt avec la carte à jour.
/// `Err` seulement si l'IMAGE ne peut plus être écrite.
pub fn run(
    src: &mut dyn BlockSource,
    dst: &mut dyn BlockSink,
    map: &mut Map,
    opts: &Options,
    progress: &mut dyn Progress,
    save: &mut dyn FnMut(&Map, &str),
) -> Result<Outcome, String> {
    let mut r = Run { src, dst, progress, save, buf: AlignedBuf::new(opts.block as usize), out: Outcome::default(), since_save: 0 };
    macro_rules! stop_if_cancelled {
        ($phase:expr) => {
            if r.pause_point(map, $phase).is_err() {
                return Ok(r.out);
            }
        };
    }

    // 1. Passe rapide : on quitte vite les zones abîmées.
    let phase = "Passe rapide : lecture de tout ce qui se lit bien";
    for (start, len) in map.regions(Status::Untried) {
        let end = start + len;
        let (mut pos, mut skip) = (start, 0u64);
        while pos < end {
            stop_if_cancelled!(phase);
            let n = opts.block.min(end - pos);
            if r.rescue(map, pos, n, Status::Failed)? {
                skip = 0;
                pos += n;
            } else {
                skip = if skip == 0 { opts.block } else { (skip * 2).min(opts.max_skip) };
                pos += n + skip;
            }
        }
    }

    // 2. Retour sur les zones sautées, sans saut cette fois.
    let phase = "Retour sur les zones sautées";
    for (start, len) in map.regions(Status::Untried) {
        let end = start + len;
        let mut pos = start;
        while pos < end {
            stop_if_cancelled!(phase);
            let n = opts.block.min(end - pos);
            r.rescue(map, pos, n, Status::Failed)?;
            pos += n;
        }
    }

    // 3. Grattage : secteur par secteur dans les blocs en échec.
    let phase = "Grattage des zones abîmées, secteur par secteur";
    for (start, len) in map.regions(Status::Failed) {
        let end = start + len;
        let mut pos = start;
        while pos < end {
            stop_if_cancelled!(phase);
            let n = opts.sector.min(end - pos);
            r.rescue(map, pos, n, Status::Bad)?;
            pos += n;
        }
    }

    // 4. Nouvelles tentatives, en sens inverse (un secteur faible se lit parfois au deuxième essai).
    for attempt in 0..opts.retries {
        let phase = format!("Nouvelle tentative {} sur {} sur les secteurs illisibles", attempt + 1, opts.retries);
        let bad = map.regions(Status::Bad);
        if bad.is_empty() {
            break;
        }
        for (start, len) in bad.into_iter().rev() {
            let mut end = start + len;
            while end > start {
                stop_if_cancelled!(&phase);
                let n = opts.sector.min(end - start);
                r.rescue(map, end - n, n, Status::Bad)?;
                end -= n;
            }
        }
    }
    (r.save)(map, "Terminé");
    Ok(r.out)
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub total_bytes: u64,
    pub rescued_bytes: u64,
    /// Illisible après toutes les tentatives.
    pub bad_bytes: u64,
    /// Pas encore lu (opération arrêtée avant la fin).
    pub pending_bytes: u64,
    pub rescued_percent: f64,
    pub bad_areas: usize,
    /// Premières zones illisibles (position, taille), pour le compte rendu.
    pub bad_regions: Vec<(u64, u64)>,
    pub complete: bool,
}

pub fn summary(map: &Map) -> Summary {
    let bad = map.regions(Status::Bad);
    let pending = map.bytes(Status::Untried) + map.bytes(Status::Failed);
    let rescued = map.bytes(Status::Done);
    Summary {
        total_bytes: map.total(),
        rescued_bytes: rescued,
        bad_bytes: map.bytes(Status::Bad),
        pending_bytes: pending,
        // Jamais « 100 % » tant qu'il manque un seul octet.
        rescued_percent: if map.total() == 0 { 0.0 } else if rescued == map.total() { 100.0 } else { ((rescued as f64 / map.total() as f64) * 100.0).min(99.99) },
        bad_areas: bad.len(),
        bad_regions: bad.into_iter().take(200).collect(),
        complete: pending == 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    struct Disk {
        data: Vec<u8>,
        bad: Vec<(u64, u64)>,
        /// Secteurs qui se lisent au 2ᵉ essai.
        weak: Vec<u64>,
        reads_in_bad: u64,
        log: Vec<(u64, u64)>,
    }
    impl Disk {
        fn new(size: u64) -> Disk {
            Disk { data: (0..size).map(|i| (i % 251) as u8 + 1).collect(), bad: vec![], weak: vec![], reads_in_bad: 0, log: vec![] }
        }
    }
    impl BlockSource for Disk {
        fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            let end = offset + buf.len() as u64;
            self.log.push((offset, buf.len() as u64));
            if let Some(i) = self.weak.iter().position(|w| offset <= *w && *w < end) {
                if buf.len() as u64 <= 4096 {
                    self.weak.remove(i);
                }
                return Err("faible".into());
            }
            if self.bad.iter().any(|(s, l)| offset < s + l && *s < end) {
                self.reads_in_bad += 1;
                return Err("illisible".into());
            }
            buf.copy_from_slice(&self.data[offset as usize..end as usize]);
            Ok(())
        }
    }
    struct Image {
        data: Vec<u8>,
        fail: bool,
    }
    impl BlockSink for Image {
        fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
            if self.fail {
                return Err("disque plein".into());
            }
            self.data[offset as usize..offset as usize + buf.len()].copy_from_slice(buf);
            Ok(())
        }
    }
    #[derive(Default)]
    struct P {
        bytes: u64,
        stop_after: Option<u32>,
        calls: u32,
    }
    impl Progress for P {
        fn add_bytes(&mut self, n: u64) {
            self.bytes += n;
        }
        fn add_warning(&mut self) {}
        fn checkpoint(&mut self) -> Result<(), ()> {
            self.calls += 1;
            if self.stop_after.is_some_and(|n| self.calls > n) { Err(()) } else { Ok(()) }
        }
    }

    fn go(disk: &mut Disk, img: &mut Image, map: &mut Map, p: &mut P, retries: u32) -> Outcome {
        run(disk, img, map, &Options { retries, ..Default::default() }, p, &mut |_, _| {}).unwrap()
    }

    #[test]
    fn healthy_disk_is_copied_in_one_fast_pass() {
        let size = 8 * MIB + 4096;
        let (mut d, mut img, mut map, mut p) = (Disk::new(size), Image { data: vec![0; size as usize], fail: false }, Map::new(size), P::default());
        let o = go(&mut d, &mut img, &mut map, &mut p, 1);
        assert_eq!(img.data, d.data);
        assert_eq!((o.reads, o.read_errors, p.bytes), (9, 0, size));
        let s = summary(&map);
        assert!(s.complete && s.rescued_percent == 100.0 && s.bad_bytes == 0);
    }

    #[test]
    fn bad_zone_is_left_quickly_then_narrowed_to_the_exact_sectors() {
        let size = 64 * MIB;
        let mut d = Disk::new(size);
        // 3 secteurs morts dans une zone, 1 ailleurs.
        d.bad = vec![(10 * MIB + 8192, 3 * 4096), (40 * MIB, 100)];
        let (mut img, mut map, mut p) = (Image { data: vec![0; size as usize], fail: false }, Map::new(size), P::default());
        let o = go(&mut d, &mut img, &mut map, &mut p, 0);
        assert!(!o.cancelled);
        assert_eq!(map.regions(Status::Bad), vec![(10 * MIB + 8192, 3 * 4096), (40 * MIB, 4096)]);
        // Tout le reste est sauvé à l'identique ; les secteurs morts restent à zéro.
        for (i, (a, b)) in img.data.iter().zip(&d.data).enumerate() {
            let i = i as u64;
            let dead = (10 * MIB + 8192..10 * MIB + 8192 + 3 * 4096).contains(&i) || (40 * MIB..40 * MIB + 4096).contains(&i);
            if dead { assert_eq!(*a, 0) } else { assert_eq!(a, b, "octet {i}") }
        }
        let s = summary(&map);
        assert_eq!((s.bad_bytes, s.bad_areas, s.complete), (4 * 4096, 2, true));
        assert!(s.rescued_percent < 100.0 && s.rescued_percent > 99.9);
        // La zone saine a été lue AVANT qu'on revienne gratter : le premier échec
        // est suivi d'une lecture plus loin, pas d'un acharnement sur place.
        let first_fail = d.log.iter().position(|(o, _)| *o == 10 * MIB).unwrap();
        assert!(d.log[first_fail + 1].0 >= 12 * MIB, "après l'échec on saute : {:?}", d.log[first_fail + 1]);
    }

    #[test]
    fn a_large_dead_area_costs_few_reads_before_the_healthy_rest_is_saved() {
        let size = 512 * MIB;
        let mut d = Disk::new(size);
        d.bad = vec![(100 * MIB, 300 * MIB)];
        let (mut img, mut map) = (Image { data: vec![0; size as usize], fail: false }, Map::new(size));
        // Arrêt après la passe rapide : 100 lectures saines, la traversée, puis la fin saine.
        let mut p = P { stop_after: Some(230), ..Default::default() };
        let o = run(&mut d, &mut img, &mut map, &Options { retries: 0, ..Default::default() }, &mut p, &mut |_, _| {}).unwrap();
        assert!(o.cancelled);
        // Lectures tombées dans la zone morte avant la première lecture réussie au-delà.
        let first_after = d.log.iter().position(|(off, _)| *off >= 400 * MIB).expect("la fin saine du disque est atteinte");
        let crossing = d.log[..first_after].iter().filter(|(off, _)| (100 * MIB..400 * MIB).contains(off)).count();
        assert!(crossing <= 12, "300 Mio morts traversés en {crossing} lectures, pas 300");
        // L'essentiel de la partie saine (212 Mio) est déjà dans l'image alors que la zone
        // morte n'a pas été grattée ; le reste (dépassé par le dernier saut) vient à la passe 2.
        assert!(map.bytes(Status::Done) >= 180 * MIB, "{}", map.bytes(Status::Done) / MIB);
        assert_eq!(&img.data[..100 * MIB as usize], &d.data[..100 * MIB as usize]);
    }

    #[test]
    fn stopping_keeps_the_map_and_resuming_never_rereads_saved_areas() {
        let size = 32 * MIB;
        let mut d = Disk::new(size);
        d.bad = vec![(5 * MIB, 4096)];
        let mut img = Image { data: vec![0; size as usize], fail: false };
        let mut map = Map::new(size);
        let mut saved = String::new();
        let o = run(&mut d, &mut img, &mut map, &Options::default(), &mut P { stop_after: Some(12), ..Default::default() }, &mut |m, _| saved = m.to_text()).unwrap();
        assert!(o.cancelled);
        let s = summary(&map);
        assert!(!s.complete && s.pending_bytes > 0 && s.rescued_bytes > 0);
        // Reprise depuis la carte enregistrée.
        let mut resumed = Map::parse(&saved, size).expect("carte relisible");
        assert_eq!(resumed, map);
        let done_before = resumed.regions(Status::Done);
        d.log.clear();
        let o = go(&mut d, &mut img, &mut resumed, &mut P::default(), 1);
        assert!(!o.cancelled);
        for (off, len) in &d.log {
            assert!(!done_before.iter().any(|(s, l)| off < &(s + l) && *s < off + len), "zone déjà sauvée relue : {off}");
        }
        assert!(summary(&resumed).complete);
        assert_eq!(resumed.regions(Status::Bad), vec![(5 * MIB, 4096)]);
        assert_eq!(&img.data[..5 * MIB as usize], &d.data[..5 * MIB as usize]);
        assert_eq!(&img.data[5 * MIB as usize + 4096..], &d.data[5 * MIB as usize + 4096..]);
    }

    #[test]
    fn weak_sector_is_saved_by_a_retry() {
        let size = 4 * MIB;
        let mut d = Disk::new(size);
        d.weak = vec![MIB + 5000];
        let (mut img, mut map, mut p) = (Image { data: vec![0; size as usize], fail: false }, Map::new(size), P::default());
        go(&mut d, &mut img, &mut map, &mut p, 2);
        assert_eq!(img.data, d.data);
        assert!(summary(&map).bad_bytes == 0);
    }

    #[test]
    fn image_write_failure_is_fatal_and_reported() {
        let size = 2 * MIB;
        let (mut d, mut img, mut map) = (Disk::new(size), Image { data: vec![0; size as usize], fail: true }, Map::new(size));
        let e = run(&mut d, &mut img, &mut map, &Options::default(), &mut P::default(), &mut |_, _| {}).unwrap_err();
        assert!(e.contains("Écriture de l'image impossible"));
        assert_eq!(map.bytes(Status::Done), 0, "rien n'est marqué sauvé si l'écriture a échoué");
    }

    #[test]
    fn map_set_splits_and_merges() {
        let mut m = Map::new(100);
        m.set(10, 20, Status::Done);
        m.set(30, 10, Status::Done);
        m.set(50, 5, Status::Bad);
        assert_eq!(m.regions, vec![(0, 10, Status::Untried), (10, 30, Status::Done), (40, 10, Status::Untried), (50, 5, Status::Bad), (55, 45, Status::Untried)]);
        m.set(0, 100, Status::Done);
        assert_eq!(m.regions, vec![(0, 100, Status::Done)]);
        m.set(95, 50, Status::Bad);
        assert_eq!(m.regions, vec![(0, 95, Status::Done), (95, 5, Status::Bad)]);
        assert_eq!(m.bytes(Status::Done) + m.bytes(Status::Bad), 100);
    }

    #[test]
    fn map_text_roundtrip_and_damaged_maps_are_rejected() {
        let mut m = Map::new(0x30_0000);
        m.set(0, 0x10_0000, Status::Done);
        m.set(0x10_0000, 0x1000, Status::Bad);
        let text = m.to_text();
        assert!(text.contains("0x00000000  0x00100000  +") && text.contains("0x00100000  0x00001000  -"));
        assert_eq!(Map::parse(&text, 0x30_0000), Some(m.clone()));
        assert_eq!(Map::parse(&text, 0x40_0000), None, "carte d'un autre disque");
        assert_eq!(Map::parse(&text.replace("0x00100000  0x00001000  -\n", ""), 0x30_0000), None, "trou dans la carte");
        assert_eq!(Map::parse("n'importe quoi", 10), None);
        // Carte écrite par ddrescue lui-même (états « / » compris).
        let dd = "# Mapfile. Created by GNU ddrescue version 1.27\n0x00000000     +               3\n0x00000000  0x00100000  +\n0x00100000  0x00100000  /\n0x00200000  0x00100000  ?\n";
        let parsed = Map::parse(dd, 0x30_0000).unwrap();
        assert_eq!(parsed.regions(Status::Failed), vec![(0x10_0000, 0x10_0000)]);
    }
}
