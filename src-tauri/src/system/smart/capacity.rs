//! Test de capacité réelle d'un disque externe (détection des contrefaçons qui
//! annoncent 2 To pour 32 Go réels).
//!
//! Principe : des blocs répartis sur toute la capacité annoncée sont lus
//! (l'original est gardé), remplacés par un motif qui porte sa propre adresse,
//! relus, puis l'original est remis. Sur un disque truqué, les adresses hors de
//! la mémoire réelle retombent sur des blocs déjà écrits ou sont perdues : le
//! motif relu n'est pas celui de l'adresse demandée.
//!
//! Garde-fous :
//! - les originaux sont TOUS lus et consignés dans un journal sur le disque de
//!   NiTriTe avant la première écriture ; ils sont remis même après un arrêt ou
//!   une erreur, et le journal sert à les remettre après un plantage ;
//! - le premier et le dernier mébioctet (tables de partitions) ne sont jamais touchés ;
//! - le test n'existe que pour les disques USB / cartes mémoire reconnus par
//!   l'atelier USB, jamais pour le disque système.

use serde::Serialize;

pub const BLOCK: usize = 4096;
const GUARD: u64 = 1024 * 1024;
pub const DEFAULT_POINTS: usize = 576;

/// Accès par blocs à un disque. Implémenté par le vrai disque et par les faux disques des tests.
pub trait BlockDev {
    fn size(&self) -> u64;
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String>;
    fn write(&mut self, offset: u64, buf: &[u8]) -> Result<(), String>;
}

/// Journal des originaux, pour pouvoir les remettre après un plantage.
pub trait Journal {
    fn record(&mut self, offset: u64, original: &[u8]) -> Result<(), String>;
    fn clear(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PointStatus {
    /// Écrit, relu à l'identique, original remis.
    Ok,
    /// Le bloc relu n'est pas celui écrit : mémoire absente à cette adresse.
    Mismatch,
    ReadError,
    WriteError,
    /// L'original n'a pas pu être remis (signalé à part : donnée à vérifier).
    RestoreFailed,
    /// Non testé (arrêt demandé).
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct CapacityResult {
    pub declared_bytes: u64,
    /// Capacité validée : jusqu'au premier point en échec (toute la capacité si aucun).
    pub validated_bytes: u64,
    pub points: Vec<PointStatus>,
    pub ok: usize,
    pub failed: usize,
    pub skipped: usize,
    pub restore_failures: usize,
    pub cancelled: bool,
    /// "ok", "bad" ou "unknown".
    pub verdict_level: String,
    pub verdict: String,
}

/// Adresses testées : réparties régulièrement, alignées sur 4 Kio, hors zones de garde.
pub fn sample_offsets(size: u64, points: usize) -> Vec<u64> {
    let block = BLOCK as u64;
    if size < 2 * GUARD + block * 4 || points == 0 {
        return Vec::new();
    }
    let first = GUARD;
    let last = (size - GUARD - block) / block * block;
    let n = points.min(((last - first) / block + 1) as usize).max(1);
    let mut out: Vec<u64> = (0..n)
        .map(|i| {
            let pos = if n == 1 { first } else { first + ((last - first) as u128 * i as u128 / (n as u128 - 1)) as u64 };
            pos / block * block
        })
        .collect();
    // Points « témoins de repli » : base + 2^k. Un faux disque qui ignore les
    // bits de poids fort de l'adresse (cas le plus courant) fait retomber ces
    // adresses sur la base, qui est alors écrasée — ce que des points
    // simplement espacés régulièrement ne révèlent pas, leurs replis tombant
    // sur des blocs différents.
    for k in MIN_WRAP_BITS..63 {
        let alias = first + (1u64 << k);
        if alias > last {
            break;
        }
        out.push(alias);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Plus petit repli recherché : 2^27 octets (128 Mio).
const MIN_WRAP_BITS: u32 = 27;

/// Distance à la base si `offset` est un point témoin de repli.
fn wrap_distance(offset: u64) -> Option<u64> {
    let d = offset.checked_sub(GUARD)?;
    (d.is_power_of_two() && d >= (1u64 << MIN_WRAP_BITS)).then_some(d)
}

/// Motif d'un bloc : son adresse répétée, mêlée à une graine propre au test.
/// Deux adresses différentes donnent toujours deux motifs différents.
pub fn pattern(offset: u64, seed: u64) -> [u8; BLOCK] {
    let mut b = [0u8; BLOCK];
    let mut x = seed ^ offset.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15;
    for (i, chunk) in b.chunks_exact_mut(16).enumerate() {
        chunk[..8].copy_from_slice(&offset.to_le_bytes());
        // xorshift : remplissage pseudo-aléatoire reproductible
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        chunk[8..].copy_from_slice(&(x ^ i as u64).to_le_bytes());
    }
    b
}

/// Déroule le test. `cancel` est consulté entre les blocs ; `progress` reçoit (étape, fait, total).
pub fn run(
    dev: &mut dyn BlockDev,
    journal: &mut dyn Journal,
    points: usize,
    seed: u64,
    cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(&str, usize, usize),
) -> Result<CapacityResult, String> {
    let size = dev.size();
    let offsets = sample_offsets(size, points);
    if offsets.is_empty() {
        return Err("Disque trop petit pour ce test.".into());
    }
    let n = offsets.len();
    let mut status = vec![PointStatus::Skipped; n];
    let mut originals: Vec<Option<Vec<u8>>> = vec![None; n];
    let mut written = vec![false; n];
    let mut cancelled = false;

    // 1. Lire et consigner tous les originaux AVANT toute écriture.
    for (i, off) in offsets.iter().enumerate() {
        if cancel() {
            cancelled = true;
            break;
        }
        let mut buf = vec![0u8; BLOCK];
        match dev.read(*off, &mut buf) {
            Ok(()) => {
                journal.record(*off, &buf).map_err(|e| format!("Journal de sécurité impossible, test annulé avant toute écriture : {e}"))?;
                originals[i] = Some(buf);
            }
            Err(_) => status[i] = PointStatus::ReadError,
        }
        progress("Lecture des blocs d'origine", i + 1, n);
    }

    // 2. Écrire tous les motifs.
    if !cancelled {
        for (i, off) in offsets.iter().enumerate() {
            if cancel() {
                cancelled = true;
                break;
            }
            if originals[i].is_some() {
                match dev.write(*off, &pattern(*off, seed)) {
                    Ok(()) => written[i] = true,
                    Err(_) => {
                        // Une écriture refusée a pu commencer : le bloc sera remis à l'étape 4.
                        written[i] = true;
                        status[i] = PointStatus::WriteError;
                    }
                }
            }
            progress("Écriture des motifs", i + 1, n);
        }
    }

    // 3. Relire. Faite après TOUTES les écritures : sur un disque truqué, les
    //    adresses qui se replient se sont écrasées entre elles.
    for (i, off) in offsets.iter().enumerate() {
        if written[i] && status[i] != PointStatus::WriteError {
            let mut buf = vec![0u8; BLOCK];
            status[i] = match dev.read(*off, &mut buf) {
                Ok(()) if buf[..] == pattern(*off, seed)[..] => PointStatus::Ok,
                Ok(()) => PointStatus::Mismatch,
                Err(_) => PointStatus::ReadError,
            };
        }
        progress("Relecture et vérification", i + 1, n);
    }

    // 4. Remettre les originaux, toujours — arrêt demandé ou non — et en ordre
    //    inverse : si des adresses se replient, la première lue reprend le dessus.
    let mut restore_failures = 0;
    for i in (0..n).rev() {
        if written[i] {
            let orig = originals[i].as_ref().expect("écrit donc lu");
            let mut ok = dev.write(offsets[i], orig).is_ok();
            if ok && status[i] == PointStatus::Ok {
                let mut back = vec![0u8; BLOCK];
                ok = dev.read(offsets[i], &mut back).is_ok() && back == *orig;
            }
            if !ok && status[i] == PointStatus::Ok {
                status[i] = PointStatus::RestoreFailed;
                restore_failures += 1;
            }
        }
        progress("Remise des blocs d'origine", n - i, n);
    }
    // Le journal n'est effacé que si tout a été remis : sinon il reste la seule copie des originaux.
    if restore_failures == 0 {
        journal.clear();
    }

    let ok = status.iter().filter(|s| **s == PointStatus::Ok).count();
    let skipped = status.iter().filter(|s| **s == PointStatus::Skipped).count();
    let failed = n - ok - skipped;
    let first_fail = status.iter().position(|s| !matches!(s, PointStatus::Ok | PointStatus::Skipped));
    // Repli d'adresses : la base a été écrasée par un témoin. La taille réelle
    // est la plus petite distance dont le témoin est retombé sur la base.
    let wrap_size = (status[0] == PointStatus::Mismatch)
        .then(|| offsets.iter().zip(&status).filter(|(_, s)| **s == PointStatus::Mismatch).filter_map(|(o, _)| wrap_distance(*o)).min())
        .flatten();
    let validated = match first_fail {
        _ if wrap_size.is_some() => wrap_size.unwrap_or(0),
        Some(0) => 0,
        Some(i) => offsets[i - 1] + BLOCK as u64,
        None if skipped == 0 => size,
        None => status.iter().rposition(|s| *s == PointStatus::Ok).map(|i| offsets[i] + BLOCK as u64).unwrap_or(0),
    };
    let gb = |b: u64| b as f64 / 1e9;
    let (level, verdict) = if failed > 0 {
        ("bad", format!(
            "Capacité annoncée NON CONFORME : {failed} bloc(s) sur {n} ne tiennent pas les données. Environ {:.1} Go réellement utilisables sur {:.1} Go annoncés. Disque à ne pas utiliser.",
            gb(validated), gb(size)
        ))
    } else if cancelled || skipped > 0 {
        ("unknown", format!("Test interrompu : {ok} bloc(s) validés sur {n}, aucun défaut trouvé jusque-là ({:.1} Go vérifiés).", gb(validated)))
    } else {
        ("ok", format!("Capacité réelle conforme : {n} blocs répartis sur {:.1} Go ont tous tenu les données.", gb(size)))
    };
    Ok(CapacityResult {
        declared_bytes: size,
        validated_bytes: validated,
        points: status,
        ok,
        failed,
        skipped,
        restore_failures,
        cancelled,
        verdict_level: level.to_string(),
        verdict: if restore_failures > 0 {
            format!("{verdict} ATTENTION : {restore_failures} bloc(s) d'origine n'ont pas pu être remis (journal conservé).")
        } else {
            verdict
        },
    })
}

/// Indice de confiance d'un disque : croise le test de capacité, les données
/// de santé et l'identification. Ce n'est pas une preuve d'authenticité, mais
/// la somme des signaux disponibles, chacun étant cité.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Trust {
    /// 0 à 100.
    pub score: u32,
    /// "ok", "warn", "bad" ou "unknown".
    pub level: String,
    pub label: String,
    pub reasons: Vec<String>,
}

pub struct TrustInput<'a> {
    pub model: &'a str,
    pub serial: &'a str,
    pub bus: &'a str,
    pub size_bytes: u64,
    /// La santé (SMART / NVMe) a-t-elle pu être lue ?
    pub health_read: bool,
    pub health_level: &'a str,
    pub capacity: Option<&'a CapacityResult>,
}

fn generic_identity(model: &str, serial: &str) -> bool {
    let m = model.trim().to_lowercase();
    let generic_model = m.is_empty()
        || ["generic", "general", "mass storage", "usb disk", "usb flash", "udisk", "flash disk", "storage device", "usb device", "vendorco", "disk 2.0", "disk 3.0"]
            .iter()
            .any(|g| m.contains(g));
    let s = serial.trim();
    let generic_serial = s.is_empty()
        || s.chars().all(|c| c == '0')
        || s.len() >= 8 && s.chars().collect::<std::collections::HashSet<_>>().len() <= 2
        || ["0123456789", "123456789", "abcdef"].iter().any(|p| s.to_lowercase().starts_with(p));
    generic_model || generic_serial
}

pub fn trust(i: &TrustInput) -> Trust {
    let mut reasons = Vec::new();
    if let Some(c) = i.capacity {
        if c.verdict_level == "bad" {
            return Trust {
                score: 0,
                level: "bad".into(),
                label: "Contrefaçon ou disque défectueux".into(),
                reasons: vec![format!("Test de capacité en échec : {:.1} Go réels pour {:.1} Go annoncés.", c.validated_bytes as f64 / 1e9, c.declared_bytes as f64 / 1e9)],
            };
        }
    }
    let mut score: i32 = 50;
    match i.capacity {
        Some(c) if c.verdict_level == "ok" => {
            score += 30;
            reasons.push("Capacité réelle vérifiée par écriture et relecture.".into());
        }
        Some(_) => reasons.push("Test de capacité interrompu : non concluant.".into()),
        None => reasons.push("Capacité réelle non testée.".into()),
    }
    if i.health_read {
        score += 20;
        reasons.push("Le disque fournit ses données de santé (un vrai contrôleur répond).".into());
        match i.health_level {
            "bad" => {
                score -= 40;
                reasons.push("Santé mauvaise.".into());
            }
            "warn" => {
                score -= 15;
                reasons.push("Santé dégradée.".into());
            }
            _ => {}
        }
    } else {
        reasons.push("Aucune donnée de santé lisible (fréquent sur les clés USB, anormal pour un disque dur ou un SSD externe).".into());
    }
    let generic = generic_identity(i.model, i.serial);
    if generic {
        score -= 15;
        reasons.push("Identification générique (modèle ou numéro de série sans marque).".into());
    }
    // Grande capacité annoncée + identité générique + pas de santé : profil type des faux disques.
    if generic && !i.health_read && i.bus == "USB" && i.size_bytes >= 256_000_000_000 && !matches!(i.capacity, Some(c) if c.verdict_level == "ok") {
        score -= 25;
        reasons.push("Grande capacité annoncée, identité générique et aucune donnée de santé : profil typique d'une contrefaçon. Lancez le test de capacité.".into());
    }
    let score = score.clamp(0, 100) as u32;
    let tested = matches!(i.capacity, Some(c) if c.verdict_level == "ok");
    let (level, label) = match score {
        70..=100 if tested => ("ok", "Fiable"),
        70..=100 => ("ok", "Rien d'anormal"),
        40..=69 => ("unknown", "À vérifier"),
        _ => ("warn", "Suspect"),
    };
    Trust { score, level: level.into(), label: label.into(), reasons }
}

#[cfg(target_os = "windows")]
mod sys {
    use super::{BlockDev, Journal, BLOCK};
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::DeviceIoControl;

    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
    const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
    const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;

    /// Tampon aligné sur 4 Kio, exigé par les accès sans cache.
    struct Aligned {
        raw: Vec<u8>,
        start: usize,
    }
    impl Aligned {
        fn new() -> Aligned {
            let raw = vec![0u8; BLOCK * 2];
            let start = raw.as_ptr().align_offset(BLOCK);
            Aligned { raw, start }
        }
        fn buf(&mut self) -> &mut [u8] {
            &mut self.raw[self.start..self.start + BLOCK]
        }
    }

    pub struct RawDisk {
        file: File,
        size: u64,
        scratch: Aligned,
        /// Volumes verrouillés et démontés le temps du test ; les fermer les remonte.
        _volumes: Vec<File>,
    }

    fn control(file: &File, code: u32) -> Result<(), String> {
        let mut returned = 0u32;
        // SAFETY : aucun tampon d'entrée ni de sortie ; `returned` est valide.
        unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), code, None, 0, None, 0, Some(&mut returned), None) }
            .map_err(|e| e.message().to_string())
    }

    impl RawDisk {
        /// Ouvre le disque et prend ses volumes en exclusivité. Échoue, sans
        /// rien avoir écrit, si un fichier est ouvert sur l'un d'eux.
        pub fn open(number: u32, size: u64, access_paths: &[String]) -> Result<RawDisk, String> {
            let mut volumes = Vec::new();
            for path in access_paths {
                let trimmed = path.trim_end_matches('\\');
                let device = if trimmed.len() == 2 && trimmed.ends_with(':') { format!(r"\\.\{trimmed}") } else { trimmed.to_string() };
                let vol = std::fs::OpenOptions::new().read(true).write(true).share_mode(3).open(&device)
                    .map_err(|e| format!("Volume {path} inaccessible : {e}"))?;
                control(&vol, FSCTL_LOCK_VOLUME)
                    .map_err(|e| format!("Le volume {path} est en cours d'utilisation (fermez les fichiers et fenêtres ouverts dessus) : {e}"))?;
                control(&vol, FSCTL_DISMOUNT_VOLUME).map_err(|e| format!("Démontage temporaire de {path} impossible : {e}"))?;
                volumes.push(vol);
            }
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(3)
                .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_WRITE_THROUGH)
                .open(format!(r"\\.\PhysicalDrive{number}"))
                .map_err(|e| format!("Ouverture du disque {number} impossible : {e}"))?;
            Ok(RawDisk { file, size, scratch: Aligned::new(), _volumes: volumes })
        }
    }

    impl BlockDev for RawDisk {
        fn size(&self) -> u64 {
            self.size
        }
        fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            let s = self.scratch.buf();
            self.file.read_exact(s).map_err(|e| e.to_string())?;
            buf.copy_from_slice(s);
            Ok(())
        }
        fn write(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
            self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
            let s = self.scratch.buf();
            s.copy_from_slice(buf);
            self.file.write_all(s).map_err(|e| e.to_string())?;
            Ok(())
        }
    }

    /// Journal sur le disque de NiTriTe : suite d'enregistrements (adresse sur 8 octets + bloc).
    pub struct FileJournal {
        pub path: std::path::PathBuf,
        file: Option<File>,
    }
    impl FileJournal {
        pub fn create(path: std::path::PathBuf) -> Result<FileJournal, String> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let file = File::create(&path).map_err(|e| e.to_string())?;
            Ok(FileJournal { path, file: Some(file) })
        }
    }
    impl Journal for FileJournal {
        fn record(&mut self, offset: u64, original: &[u8]) -> Result<(), String> {
            let f = self.file.as_mut().ok_or("journal fermé")?;
            f.write_all(&offset.to_le_bytes()).and_then(|_| f.write_all(original)).and_then(|_| f.sync_data()).map_err(|e| e.to_string())
        }
        fn clear(&mut self) {
            self.file = None;
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Enregistrements d'un journal : (adresse, bloc d'origine). Un enregistrement tronqué est ignoré.
pub fn parse_journal(bytes: &[u8]) -> Vec<(u64, &[u8])> {
    bytes
        .chunks_exact(8 + BLOCK)
        .map(|rec| {
            let mut o = [0u8; 8];
            o.copy_from_slice(&rec[..8]);
            (u64::from_le_bytes(o), &rec[8..])
        })
        .collect()
}

#[cfg(target_os = "windows")]
fn journal_path(disk: &crate::system::usb_workshop::disks::UsbDisk) -> std::path::PathBuf {
    let key = crate::utils::paths::safe_component(&format!("{}-{}", disk.serial, disk.size));
    crate::utils::paths::config_dir().join("test-capacite").join(format!("{key}.journal"))
}

/// Remet les blocs d'un journal resté après un plantage. Renvoie le nombre de blocs remis.
#[cfg(target_os = "windows")]
fn replay_journal(dev: &mut dyn BlockDev, path: &std::path::Path) -> Result<usize, String> {
    let Ok(bytes) = std::fs::read(path) else { return Ok(0) };
    let records = parse_journal(&bytes);
    for (offset, original) in records.iter().rev() {
        dev.write(*offset, original).map_err(|e| format!("Remise d'un bloc du test précédent impossible : {e}"))?;
    }
    let _ = std::fs::remove_file(path);
    Ok(records.len())
}

/// Disque sur lequel le test de capacité est permis.
#[derive(Debug, Clone, Serialize)]
pub struct CapacityCandidate {
    pub identity: String,
    pub number: u32,
    pub name: String,
    pub size: u64,
    /// Texte à retaper pour confirmer (lettre du lecteur ou numéro du disque).
    pub confirmation: String,
}

/// Disques testables : USB et cartes mémoire, jamais le disque système (liste de l'atelier USB).
#[tauri::command]
pub async fn disk_capacity_candidates() -> Vec<CapacityCandidate> {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "windows")]
        {
            crate::system::usb_workshop::disks::usb_disks()
                .into_iter()
                .map(|d| CapacityCandidate { identity: d.id.clone(), number: d.number, name: d.name.clone(), size: d.size, confirmation: d.confirmation() })
                .collect()
        }
        #[cfg(not(target_os = "windows"))]
        { Vec::new() }
    })
    .await
    .unwrap_or_default()
}

/// Indice de confiance recalculé après un test de capacité.
#[tauri::command]
pub fn disk_trust_after_test(model: String, serial: String, bus: String, size_bytes: u64, health_read: bool, health_level: String, capacity: CapacityResultIn) -> Trust {
    let c = CapacityResult {
        declared_bytes: capacity.declared_bytes,
        validated_bytes: capacity.validated_bytes,
        points: Vec::new(),
        ok: 0,
        failed: 0,
        skipped: 0,
        restore_failures: 0,
        cancelled: false,
        verdict_level: capacity.verdict_level,
        verdict: String::new(),
    };
    trust(&TrustInput { model: &model, serial: &serial, bus: &bus, size_bytes, health_read, health_level: &health_level, capacity: Some(&c) })
}

#[derive(Debug, serde::Deserialize)]
pub struct CapacityResultIn {
    pub declared_bytes: u64,
    pub validated_bytes: u64,
    pub verdict_level: String,
}

/// Lance le test sur un disque de l'atelier USB (identifiant renvoyé par sa liste).
/// `confirmation` : la lettre ou le numéro du disque, retapé par l'utilisateur.
#[tauri::command]
pub async fn disk_capacity_test(app: tauri::AppHandle, identity: String, confirmation: String) -> Result<CapacityResult, crate::error::NiTriTeError> {
    use crate::error::NiTriTeError;
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            use crate::system::usb_workshop::disks;
            // Seuls les disques USB / cartes mémoire hors disque système figurent dans cette liste.
            let disk = disks::pick_usb(&identity).map_err(NiTriTeError::CommandDenied)?;
            if !confirmation.trim().eq_ignore_ascii_case(disk.confirmation().trim()) {
                return Err(NiTriTeError::CommandDenied(format!("Confirmation incorrecte : tapez « {} » pour ce disque.", disk.confirmation())));
            }
            disks::unchanged(&disk).map_err(NiTriTeError::CommandDenied)?;
            let job = crate::system::jobs::start(&app, "capacity-test", &format!("Test de capacité réelle — {}", disk.name), false);
            let mut dev = match sys::RawDisk::open(disk.number, disk.size, &disk.access_paths) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(e.clone());
                    return Err(NiTriTeError::System(e));
                }
            };
            let jpath = journal_path(&disk);
            // Un test précédent interrompu par un plantage : ses blocs sont remis d'abord.
            match replay_journal(&mut dev, &jpath) {
                Ok(0) => {}
                Ok(n) => job.set_message(format!("{n} bloc(s) d'un test interrompu remis en place")),
                Err(e) => {
                    job.fail(e.clone());
                    return Err(NiTriTeError::System(e));
                }
            }
            let mut journal = sys::FileJournal::create(jpath).map_err(|e| {
                job.fail(format!("Journal de sécurité impossible : {e}"));
                NiTriTeError::System(format!("Journal de sécurité impossible, rien n'a été écrit : {e}"))
            })?;
            let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x5EED);
            job.set_total_items((DEFAULT_POINTS * 4) as u64);
            let mut last = (String::new(), 0usize);
            let result = run(&mut dev, &mut journal, DEFAULT_POINTS, seed, &|| job.is_cancelled(), &mut |step, done, total| {
                if last.0 != step {
                    last = (step.to_string(), 0);
                    job.set_message(step.to_string());
                }
                if done > last.1 {
                    job.add_items((done - last.1) as u64);
                    last.1 = done;
                }
                let _ = total;
            });
            match result {
                Ok(r) => {
                    if r.cancelled {
                        job.cancelled(r.verdict.clone());
                    } else {
                        job.finish_with(r.verdict_level == "ok", r.verdict.clone());
                    }
                    Ok(r)
                }
                Err(e) => {
                    job.fail(e.clone());
                    Err(NiTriTeError::System(e))
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (app, identity, confirmation);
            Err(NiTriTeError::System("Disponible sous Windows uniquement.".into()))
        }
    })
    .await
    .map_err(|e| crate::error::NiTriTeError::System(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    /// Faux disque : `real` octets réels pour `declared` annoncés.
    struct FakeDisk {
        declared: u64,
        real: u64,
        /// true : les adresses au-delà se replient ; false : écritures perdues, lectures à zéro.
        wraps: bool,
        blocks: HashMap<u64, Vec<u8>>,
        fail_read_at: Option<u64>,
        writes: usize,
    }
    impl FakeDisk {
        fn new(declared: u64, real: u64, wraps: bool) -> FakeDisk {
            FakeDisk { declared, real, wraps, blocks: HashMap::new(), fail_read_at: None, writes: 0 }
        }
        fn content(&self, off: u64) -> Vec<u8> {
            // Contenu initial reconnaissable : l'adresse réelle répétée.
            self.blocks.get(&off).cloned().unwrap_or_else(|| off.to_le_bytes().iter().cycle().take(BLOCK).copied().collect())
        }
    }
    impl BlockDev for FakeDisk {
        fn size(&self) -> u64 { self.declared }
        fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
            if self.fail_read_at == Some(offset) { return Err("secteur illisible".into()); }
            if offset >= self.real && !self.wraps {
                buf.fill(0);
            } else {
                buf.copy_from_slice(&self.content(offset % self.real));
            }
            Ok(())
        }
        fn write(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
            self.writes += 1;
            if offset >= self.real && !self.wraps { return Ok(()); }
            self.blocks.insert(offset % self.real, buf.to_vec());
            Ok(())
        }
    }
    #[derive(Default)]
    struct MemJournal { records: Vec<(u64, Vec<u8>)>, cleared: bool, fail: bool }
    impl Journal for MemJournal {
        fn record(&mut self, offset: u64, original: &[u8]) -> Result<(), String> {
            if self.fail { return Err("disque plein".into()); }
            self.records.push((offset, original.to_vec()));
            Ok(())
        }
        fn clear(&mut self) { self.cleared = true; }
    }
    const GB: u64 = 1 << 30;
    fn go(dev: &mut FakeDisk, j: &mut MemJournal, stop_after: Option<usize>) -> Result<CapacityResult, String> {
        let calls = Cell::new(0usize);
        run(dev, j, 64, 42, &|| { calls.set(calls.get() + 1); stop_after.is_some_and(|n| calls.get() > n) }, &mut |_, _, _| {})
    }
    fn untouched(dev: &FakeDisk) -> bool {
        // Tout bloc réécrit doit avoir retrouvé son contenu initial.
        dev.blocks.iter().all(|(off, data)| *data == off.to_le_bytes().iter().cycle().take(BLOCK).copied().collect::<Vec<u8>>())
    }

    #[test]
    fn genuine_disk_passes_and_is_left_exactly_as_found() {
        let mut d = FakeDisk::new(64 * GB, 64 * GB, true);
        let mut j = MemJournal::default();
        let r = go(&mut d, &mut j, None).unwrap();
        assert_eq!((r.failed, r.skipped), (0, 0));
        assert_eq!(r.ok, r.points.len());
        assert_eq!(r.verdict_level, "ok");
        assert_eq!(r.validated_bytes, 64 * GB);
        assert!(untouched(&d), "chaque bloc a retrouvé son contenu d'origine");
        assert!(j.cleared);
        assert_eq!(j.records.len(), r.points.len(), "tous les originaux consignés");
    }

    #[test]
    fn fake_disk_that_wraps_is_caught_and_real_data_survives() {
        // 2 To annoncés, 32 Go réels, adresses repliées.
        let mut d = FakeDisk::new(2000 * GB, 32 * GB, true);
        let mut j = MemJournal::default();
        let r = go(&mut d, &mut j, None).unwrap();
        assert_eq!(r.verdict_level, "bad");
        assert_eq!(r.points[0], PointStatus::Mismatch, "la base a été écrasée par un témoin de repli");
        assert_eq!(r.validated_bytes, 32 * GB, "taille réelle retrouvée");
        assert!(r.verdict.contains("NON CONFORME"));
        assert!(untouched(&d), "les données réellement présentes sont intactes");
    }

    #[test]
    fn evenly_spaced_points_alone_would_miss_a_clean_wrap() {
        // Raison d'être des témoins : sans eux, ce faux disque passerait le test.
        let offsets: Vec<u64> = sample_offsets(2000 * GB, 64).into_iter().filter(|o| wrap_distance(*o).is_none()).collect();
        let real = 32 * GB;
        let mut seen = std::collections::HashSet::new();
        assert!(offsets.iter().all(|o| seen.insert(o % real)), "aucune collision entre points réguliers");
    }

    #[test]
    fn fake_disk_that_drops_writes_is_caught() {
        let mut d = FakeDisk::new(1000 * GB, 16 * GB, false);
        let mut j = MemJournal::default();
        let r = go(&mut d, &mut j, None).unwrap();
        assert_eq!(r.verdict_level, "bad");
        assert!(r.points.iter().filter(|p| **p == PointStatus::Mismatch).count() > 50);
        assert!(untouched(&d));
    }

    #[test]
    fn nothing_is_written_if_the_safety_journal_fails() {
        let mut d = FakeDisk::new(64 * GB, 64 * GB, true);
        let mut j = MemJournal { fail: true, ..Default::default() };
        let e = go(&mut d, &mut j, None).unwrap_err();
        assert!(e.contains("avant toute écriture"), "{e}");
        assert_eq!(d.writes, 0);
    }

    #[test]
    fn stopping_midway_still_restores_every_written_block() {
        let mut d = FakeDisk::new(64 * GB, 64 * GB, true);
        let mut j = MemJournal::default();
        // Arrêt pendant la phase d'écriture (toutes les lectures + 20 écritures).
        let n = sample_offsets(64 * GB, 64).len();
        let r = go(&mut d, &mut j, Some(n + 20)).unwrap();
        assert!(r.cancelled);
        assert_eq!(r.verdict_level, "unknown");
        assert!(r.skipped > 0 && r.ok > 0);
        assert!(untouched(&d));
        assert!(j.cleared);
    }

    #[test]
    fn unreadable_block_is_never_written() {
        let mut d = FakeDisk::new(64 * GB, 64 * GB, true);
        let offsets = sample_offsets(64 * GB, 64);
        let bad = offsets[10];
        d.fail_read_at = Some(bad);
        let mut j = MemJournal::default();
        let r = go(&mut d, &mut j, None).unwrap();
        assert_eq!(r.points[10], PointStatus::ReadError);
        assert!(!d.blocks.contains_key(&bad), "bloc illisible : aucune écriture dessus");
        assert_eq!(r.verdict_level, "bad");
    }

    #[test]
    fn offsets_avoid_partition_tables_and_are_aligned() {
        let o = sample_offsets(64 * GB, DEFAULT_POINTS);
        assert!(o.len() >= DEFAULT_POINTS && o.len() <= DEFAULT_POINTS + 10, "{}", o.len());
        assert!(o.contains(&(GUARD + (1 << 30))) && o.contains(&(GUARD + (1u64 << 35))), "témoins de repli présents");
        assert_eq!(wrap_distance(GUARD + (1u64 << 35)), Some(1 << 35));
        assert_eq!(wrap_distance(GUARD + 12345 * 4096), None);
        assert!(o.iter().all(|x| x % BLOCK as u64 == 0));
        assert!(*o.first().unwrap() >= GUARD);
        assert!(*o.last().unwrap() + BLOCK as u64 <= 64 * GB - GUARD);
        assert!(o.windows(2).all(|w| w[0] < w[1]));
        assert!(sample_offsets(GUARD, 10).is_empty());
        assert_ne!(pattern(4096, 1)[..], pattern(8192, 1)[..]);
        assert_eq!(pattern(4096, 1)[..], pattern(4096, 1)[..]);
    }

    #[test]
    fn journal_roundtrip_ignores_a_truncated_record() {
        let mut bytes = Vec::new();
        for off in [4096u64, 8192] {
            bytes.extend_from_slice(&off.to_le_bytes());
            bytes.extend_from_slice(&[off as u8; BLOCK]);
        }
        bytes.extend_from_slice(&[1, 2, 3]);
        let recs = parse_journal(&bytes);
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[1].0, 8192);
        assert_eq!(recs[1].1.len(), BLOCK);
    }

    #[test]
    fn trust_index_cites_its_reasons() {
        let base = TrustInput { model: "Samsung T7", serial: "S6XNNS0T123456", bus: "USB", size_bytes: 1_000_000_000_000, health_read: true, health_level: "ok", capacity: None };
        let t = trust(&base);
        assert!(t.score >= 70 && t.level == "ok", "{t:?}");
        assert_eq!(t.label, "Rien d'anormal");
        let fake = TrustInput { model: "General UDisk", serial: "0000000000", health_read: false, size_bytes: 2_000_000_000_000, ..TrustInput { ..base } };
        let t = trust(&fake);
        assert_eq!(t.level, "warn");
        assert!(t.reasons.iter().any(|r| r.contains("profil typique")));
        let mut d = FakeDisk::new(2000 * GB, 32 * GB, true);
        let failed = go(&mut d, &mut MemJournal::default(), None).unwrap();
        let t = trust(&TrustInput { capacity: Some(&failed), ..TrustInput { ..base } });
        assert_eq!((t.score, t.level.as_str()), (0, "bad"));
        let mut g = FakeDisk::new(64 * GB, 64 * GB, true);
        let passed = go(&mut g, &mut MemJournal::default(), None).unwrap();
        let t = trust(&TrustInput { capacity: Some(&passed), ..TrustInput { ..base } });
        assert_eq!(t.label, "Fiable");
        assert_eq!(t.score, 100);
    }
}
