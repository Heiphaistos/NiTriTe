//! Suivi des opérations longues (récupération, clonage, image disque, test de
//! surface, sauvegarde) : progression réelle, pause, reprise, arrêt.
//!
//! Chaque opération s'enregistre ici et publie son état sur l'événement
//! `job-update`. L'interface affiche toutes les opérations dans une seule
//! fenêtre de suivi, quelle que soit la page d'où elles ont été lancées.
//!
//! Règles :
//! - le pourcentage n'est publié que s'il est calculé à partir d'un total
//!   connu (octets ou éléments) ; sinon il reste `None` et l'interface montre
//!   une barre indéterminée, jamais un chiffre estimé au temps écoulé ;
//! - la vitesse est une moyenne glissante, le temps restant en découle et
//!   n'est publié que si la vitesse est mesurable ;
//! - le temps passé en pause n'est compté ni dans la durée ni dans la vitesse.

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Fenêtre de la moyenne glissante de vitesse.
const SPEED_WINDOW: Duration = Duration::from_secs(8);
/// Intervalle minimal entre deux publications de progression.
const EMIT_EVERY: Duration = Duration::from_millis(250);
/// Opérations terminées conservées pour consultation.
const KEEP_FINISHED: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Running,
    Paused,
    Cancelling,
    Done,
    Error,
    Cancelled,
}

impl JobStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, JobStatus::Done | JobStatus::Error | JobStatus::Cancelled)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct JobSnapshot {
    pub id: String,
    /// Famille de l'opération : "recovery", "clone", "image", "surface", "backup".
    pub kind: String,
    pub title: String,
    pub status: JobStatus,
    /// Étape ou fichier en cours.
    pub message: String,
    /// `None` tant qu'aucun total n'est connu.
    pub percent: Option<f64>,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: u64,
    pub items_total: u64,
    /// Octets par seconde (moyenne glissante), `None` si non mesurable.
    pub speed_bps: Option<f64>,
    pub eta_secs: Option<u64>,
    /// Durée active, pauses exclues.
    pub elapsed_secs: u64,
    /// Horodatage de début (millisecondes Unix).
    pub started_at_ms: u64,
    pub can_pause: bool,
    pub can_cancel: bool,
    /// Erreurs non bloquantes rencontrées (fichiers illisibles, secteurs défectueux…).
    pub warnings: u32,
    /// Message final, renseigné à la fin de l'opération.
    pub result: String,
}

/// Erreur renvoyée par [`JobHandle::checkpoint`] quand l'arrêt a été demandé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

type Emitter = Arc<dyn Fn(&JobSnapshot) + Send + Sync>;

struct Timing {
    started: Instant,
    paused_total: Duration,
    paused_since: Option<Instant>,
    samples: VecDeque<(Duration, u64)>,
    last_emit: Option<Instant>,
}

impl Timing {
    /// Durée active à l'instant `now`.
    fn active(&self, now: Instant) -> Duration {
        let mut d = now.duration_since(self.started).saturating_sub(self.paused_total);
        if let Some(p) = self.paused_since {
            d = d.saturating_sub(now.duration_since(p));
        }
        d
    }
}

struct Text {
    message: String,
    result: String,
    status: JobStatus,
}

struct JobInner {
    id: String,
    kind: String,
    title: String,
    can_pause: bool,
    can_cancel: bool,
    started_at_ms: u64,
    cancel: AtomicBool,
    paused: AtomicBool,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    items_done: AtomicU64,
    items_total: AtomicU64,
    warnings: AtomicU32,
    /// PID d'un processus externe piloté par l'opération (0 = aucun).
    pid: AtomicU32,
    /// Pourcentage fourni tel quel par un outil externe (wbadmin), quand il
    /// n'y a pas d'octets à compter. `u64::MAX` = absent.
    percent_given: AtomicU64,
    text: Mutex<Text>,
    timing: Mutex<Timing>,
    emitter: Emitter,
}

/// Poignée d'une opération en cours, détenue par le code qui fait le travail.
#[derive(Clone)]
pub struct JobHandle(Arc<JobInner>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

struct Registry {
    jobs: HashMap<String, Arc<JobInner>>,
    order: Vec<String>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry { jobs: HashMap::new(), order: Vec::new() }))
}

fn next_id() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("job-{}", N.fetch_add(1, Ordering::Relaxed))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Démarre une opération suivie qui publie sur l'événement Tauri `job-update`.
pub fn start(app: &tauri::AppHandle, kind: &str, title: &str, can_pause: bool) -> JobHandle {
    use tauri::Emitter as _;
    let app = app.clone();
    start_with(kind, title, can_pause, Arc::new(move |s: &JobSnapshot| {
        let _ = app.emit("job-update", s);
    }))
}

/// Opération suivie mais qu'on ne peut ni mettre en pause ni arrêter : une
/// réparation de système de fichiers interrompue laisserait le volume dans un
/// état pire qu'avant. L'interface n'affiche alors aucun bouton d'arrêt.
pub fn start_uninterruptible(app: &tauri::AppHandle, kind: &str, title: &str) -> JobHandle {
    use tauri::Emitter as _;
    let app = app.clone();
    start_with_opts(kind, title, false, false, Arc::new(move |s: &JobSnapshot| {
        let _ = app.emit("job-update", s);
    }))
}

/// Variante à émetteur libre (tests, appels sans fenêtre).
pub fn start_with(kind: &str, title: &str, can_pause: bool, emitter: Emitter) -> JobHandle {
    start_with_opts(kind, title, can_pause, true, emitter)
}

pub fn start_with_opts(kind: &str, title: &str, can_pause: bool, can_cancel: bool, emitter: Emitter) -> JobHandle {
    let inner = Arc::new(JobInner {
        id: next_id(),
        kind: kind.to_string(),
        title: title.to_string(),
        can_pause,
        can_cancel,
        started_at_ms: now_ms(),
        cancel: AtomicBool::new(false),
        paused: AtomicBool::new(false),
        bytes_done: AtomicU64::new(0),
        bytes_total: AtomicU64::new(0),
        items_done: AtomicU64::new(0),
        items_total: AtomicU64::new(0),
        warnings: AtomicU32::new(0),
        pid: AtomicU32::new(0),
        percent_given: AtomicU64::new(u64::MAX),
        text: Mutex::new(Text { message: String::new(), result: String::new(), status: JobStatus::Running }),
        timing: Mutex::new(Timing {
            started: Instant::now(),
            paused_total: Duration::ZERO,
            paused_since: None,
            samples: VecDeque::new(),
            last_emit: None,
        }),
        emitter,
    });
    {
        let mut r = lock(registry());
        r.order.push(inner.id.clone());
        r.jobs.insert(inner.id.clone(), inner.clone());
        // Ne garder que les dernières opérations terminées.
        let finished: Vec<String> = r.order.iter()
            .filter(|id| r.jobs.get(*id).map(|j| lock(&j.text).status.is_finished()).unwrap_or(true))
            .cloned()
            .collect();
        if finished.len() > KEEP_FINISHED {
            for id in &finished[..finished.len() - KEEP_FINISHED] {
                r.jobs.remove(id);
                r.order.retain(|x| x != id);
            }
        }
    }
    let h = JobHandle(inner);
    h.emit(true);
    h
}

impl JobInner {
    fn snapshot(&self) -> JobSnapshot {
        let now = Instant::now();
        let (status, message, result) = {
            let t = lock(&self.text);
            (t.status, t.message.clone(), t.result.clone())
        };
        let bytes_done = self.bytes_done.load(Ordering::Relaxed);
        let bytes_total = self.bytes_total.load(Ordering::Relaxed);
        let items_done = self.items_done.load(Ordering::Relaxed);
        let items_total = self.items_total.load(Ordering::Relaxed);

        let (elapsed, speed) = {
            let t = lock(&self.timing);
            let active = t.active(now);
            let speed = match (t.samples.front(), t.samples.back()) {
                (Some(&(t0, b0)), Some(&(t1, b1))) if t1 > t0 && b1 > b0 => {
                    Some((b1 - b0) as f64 / (t1 - t0).as_secs_f64())
                }
                _ => None,
            };
            (active, speed)
        };

        let percent = if status == JobStatus::Done {
            Some(100.0)
        } else if bytes_total > 0 {
            Some((bytes_done as f64 / bytes_total as f64 * 100.0).clamp(0.0, 100.0))
        } else if items_total > 0 {
            Some((items_done as f64 / items_total as f64 * 100.0).clamp(0.0, 100.0))
        } else {
            match self.percent_given.load(Ordering::Relaxed) {
                u64::MAX => None,
                bits => Some(f64::from_bits(bits).clamp(0.0, 100.0)),
            }
        };

        let running = status == JobStatus::Running;
        let speed_bps = if running { speed.filter(|s| *s > 0.0) } else { None };
        let eta_secs = match speed_bps {
            Some(s) if bytes_total > bytes_done => Some(((bytes_total - bytes_done) as f64 / s).ceil() as u64),
            _ => None,
        };

        JobSnapshot {
            id: self.id.clone(),
            kind: self.kind.clone(),
            title: self.title.clone(),
            status,
            message,
            percent,
            bytes_done,
            bytes_total,
            items_done,
            items_total,
            speed_bps,
            eta_secs,
            elapsed_secs: elapsed.as_secs(),
            started_at_ms: self.started_at_ms,
            can_pause: self.can_pause && !status.is_finished(),
            can_cancel: self.can_cancel && !status.is_finished(),
            warnings: self.warnings.load(Ordering::Relaxed),
            result,
        }
    }

    fn emit(&self, force: bool) {
        {
            let mut t = lock(&self.timing);
            let now = Instant::now();
            if !force {
                if let Some(last) = t.last_emit {
                    if now.duration_since(last) < EMIT_EVERY {
                        return;
                    }
                }
            }
            t.last_emit = Some(now);
            // Échantillon de vitesse (hors pause).
            if t.paused_since.is_none() {
                let active = t.active(now);
                let bytes = self.bytes_done.load(Ordering::Relaxed);
                t.samples.push_back((active, bytes));
                while let Some(&(t0, _)) = t.samples.front() {
                    if active.saturating_sub(t0) > SPEED_WINDOW && t.samples.len() > 2 {
                        t.samples.pop_front();
                    } else {
                        break;
                    }
                }
            }
        }
        (self.emitter)(&self.snapshot());
    }

    fn set_paused(&self, paused: bool) -> bool {
        if !self.can_pause || lock(&self.text).status.is_finished() {
            return false;
        }
        if self.paused.swap(paused, Ordering::SeqCst) == paused {
            return true;
        }
        {
            let mut t = lock(&self.timing);
            let now = Instant::now();
            if paused {
                t.paused_since = Some(now);
            } else if let Some(p) = t.paused_since.take() {
                t.paused_total += now.duration_since(p);
                // La vitesse repart de zéro après une pause.
                t.samples.clear();
            }
        }
        {
            let mut t = lock(&self.text);
            if !t.status.is_finished() && t.status != JobStatus::Cancelling {
                t.status = if paused { JobStatus::Paused } else { JobStatus::Running };
            }
        }
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            process_ctl::set_suspended(pid, paused);
        }
        self.emit(true);
        true
    }

    fn request_cancel(&self) -> bool {
        if !self.can_cancel || lock(&self.text).status.is_finished() {
            return false;
        }
        self.cancel.store(true, Ordering::SeqCst);
        {
            let mut t = lock(&self.text);
            if !t.status.is_finished() {
                t.status = JobStatus::Cancelling;
            }
        }
        // Un processus suspendu ne se termine pas : on le relance puis on l'arrête.
        let pid = self.pid.load(Ordering::SeqCst);
        if pid != 0 {
            if self.paused.load(Ordering::SeqCst) {
                process_ctl::set_suspended(pid, false);
            }
            process_ctl::kill_tree(pid);
        }
        self.paused.store(false, Ordering::SeqCst);
        {
            let mut t = lock(&self.timing);
            if let Some(p) = t.paused_since.take() {
                t.paused_total += Instant::now().duration_since(p);
            }
        }
        self.emit(true);
        true
    }
}

impl JobHandle {
    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn snapshot(&self) -> JobSnapshot {
        self.0.snapshot()
    }

    fn emit(&self, force: bool) {
        self.0.emit(force);
    }

    pub fn set_message(&self, msg: impl Into<String>) {
        lock(&self.0.text).message = msg.into();
        self.emit(false);
    }

    pub fn set_total_bytes(&self, total: u64) {
        self.0.bytes_total.store(total, Ordering::Relaxed);
        self.emit(true);
    }

    pub fn set_total_items(&self, total: u64) {
        self.0.items_total.store(total, Ordering::Relaxed);
        self.emit(true);
    }

    pub fn add_bytes(&self, n: u64) {
        self.0.bytes_done.fetch_add(n, Ordering::Relaxed);
        self.emit(false);
    }

    pub fn set_bytes_done(&self, n: u64) {
        self.0.bytes_done.store(n, Ordering::Relaxed);
        self.emit(false);
    }

    pub fn bytes_done(&self) -> u64 {
        self.0.bytes_done.load(Ordering::Relaxed)
    }

    pub fn add_items(&self, n: u64) {
        self.0.items_done.fetch_add(n, Ordering::Relaxed);
        self.emit(false);
    }

    /// Pourcentage lu dans la sortie d'un outil externe. N'est utilisé que si
    /// aucun total d'octets ou d'éléments n'est défini.
    pub fn set_percent_reported(&self, percent: f64) {
        self.0.percent_given.store(percent.to_bits(), Ordering::Relaxed);
        self.emit(false);
    }

    pub fn add_warning(&self) {
        self.0.warnings.fetch_add(1, Ordering::Relaxed);
    }

    /// Associe un processus externe : pause = suspension, arrêt = fin du processus.
    pub fn attach_process(&self, pid: u32) {
        self.0.pid.store(pid, Ordering::SeqCst);
    }

    pub fn detach_process(&self) {
        self.0.pid.store(0, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::SeqCst)
    }

    pub fn is_paused(&self) -> bool {
        self.0.paused.load(Ordering::SeqCst)
    }

    /// À appeler régulièrement dans la boucle de travail : attend tant que
    /// l'opération est en pause, renvoie `Err(Cancelled)` si l'arrêt est demandé.
    pub fn checkpoint(&self) -> Result<(), Cancelled> {
        loop {
            if self.is_cancelled() {
                return Err(Cancelled);
            }
            if !self.is_paused() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }

    fn finish(&self, status: JobStatus, result: impl Into<String>) {
        {
            let mut t = lock(&self.0.text);
            if t.status.is_finished() {
                return;
            }
            t.status = status;
            t.result = result.into();
        }
        self.0.pid.store(0, Ordering::SeqCst);
        self.0.paused.store(false, Ordering::SeqCst);
        {
            // Fige la durée à l'instant de fin.
            let mut t = lock(&self.0.timing);
            let now = Instant::now();
            if let Some(p) = t.paused_since.take() {
                t.paused_total += now.duration_since(p);
            }
            t.paused_since = Some(now);
        }
        self.emit(true);
    }

    pub fn done(&self, result: impl Into<String>) {
        self.finish(JobStatus::Done, result);
    }

    pub fn fail(&self, result: impl Into<String>) {
        self.finish(JobStatus::Error, result);
    }

    pub fn cancelled(&self, result: impl Into<String>) {
        self.finish(JobStatus::Cancelled, result);
    }

    /// Termine selon le résultat : annulé si l'arrêt a été demandé, sinon succès/échec.
    pub fn finish_with(&self, success: bool, result: impl Into<String>) {
        if self.is_cancelled() {
            self.cancelled(result);
        } else if success {
            self.done(result);
        } else {
            self.fail(result);
        }
    }
}

// ── API de pilotage (appelée par les commandes Tauri) ─────────────────────────

fn find(id: &str) -> Option<Arc<JobInner>> {
    lock(registry()).jobs.get(id).cloned()
}

pub fn list() -> Vec<JobSnapshot> {
    let jobs: Vec<Arc<JobInner>> = {
        let r = lock(registry());
        r.order.iter().filter_map(|id| r.jobs.get(id).cloned()).collect()
    };
    jobs.iter().map(|j| j.snapshot()).collect()
}

pub fn pause(id: &str) -> bool {
    find(id).map(|j| j.set_paused(true)).unwrap_or(false)
}

pub fn resume(id: &str) -> bool {
    find(id).map(|j| j.set_paused(false)).unwrap_or(false)
}

pub fn cancel(id: &str) -> bool {
    find(id).map(|j| j.request_cancel()).unwrap_or(false)
}

/// Retire une opération terminée de la liste. Refusé tant qu'elle tourne.
pub fn dismiss(id: &str) -> bool {
    let mut r = lock(registry());
    let finished = r.jobs.get(id).map(|j| lock(&j.text).status.is_finished()).unwrap_or(false);
    if finished {
        r.jobs.remove(id);
        r.order.retain(|x| x != id);
    }
    finished
}

/// Vrai si au moins une opération est encore en cours (fermeture de l'application).
/// Demande l'arrêt de toutes les opérations en cours qui peuvent l'être et tue
/// leurs processus. Appelé à la fermeture : rien ne doit continuer à tourner
/// sans fenêtre. Les opérations non interruptibles (réparation de système de
/// fichiers) ne sont pas touchées.
pub fn cancel_all() -> usize {
    let active: Vec<Arc<JobInner>> = {
        let r = lock(registry());
        r.jobs.values().filter(|j| !lock(&j.text).status.is_finished()).cloned().collect()
    };
    active.iter().filter(|j| j.request_cancel()).count()
}

/// Processus des opérations en cours qu'il ne faut PAS interrompre.
fn uninterruptible_pids() -> Vec<u32> {
    let r = lock(registry());
    r.jobs
        .values()
        .filter(|j| !j.can_cancel && !lock(&j.text).status.is_finished())
        .map(|j| j.pid.load(Ordering::SeqCst))
        .filter(|p| *p != 0)
        .collect()
}

/// Outils en ligne de commande que NiTriTe lance sans fenêtre. Ce sont les
/// seuls processus enfants arrêtés à la fermeture : un programme que le
/// technicien a ouvert depuis NiTriTe (outil portable, installeur visible)
/// n'en fait pas partie et continue de tourner.
const HIDDEN_HELPERS: &[&str] = &[
    "powershell.exe", "pwsh.exe", "cmd.exe", "conhost.exe", "robocopy.exe", "wbadmin.exe", "reg.exe",
    "netsh.exe", "wmic.exe", "manage-bde.exe", "sfc.exe", "dism.exe", "chkdsk.exe", "powercfg.exe",
    "diskpart.exe", "bcdedit.exe", "vssadmin.exe", "schtasks.exe", "sc.exe", "net.exe", "net1.exe",
];

pub fn is_hidden_helper(process_name: &str) -> bool {
    HIDDEN_HELPERS.contains(&process_name.to_lowercase().as_str())
}

/// Tue (avec leur descendance) les outils sans fenêtre encore attachés à
/// NiTriTe, sauf ceux d'une opération non interruptible. Renvoie le nombre de
/// processus arrêtés.
pub fn kill_hidden_children() -> usize {
    let keep = uninterruptible_pids();
    let me = sysinfo::Pid::from_u32(std::process::id());
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    let mut killed = 0;
    for (pid, proc_) in sys.processes() {
        if proc_.parent() == Some(me) && !keep.contains(&pid.as_u32()) && is_hidden_helper(&proc_.name().to_string_lossy()) {
            process_ctl::kill_tree(pid.as_u32());
            killed += 1;
        }
    }
    killed
}

pub fn any_active() -> bool {
    let r = lock(registry());
    r.jobs.values().any(|j| !lock(&j.text).status.is_finished())
}

// ── Suspension / arrêt d'un processus externe ─────────────────────────────────

pub mod process_ctl {
    /// Suspend ou relance tous les threads d'un processus.
    #[cfg(target_os = "windows")]
    pub fn set_suspended(pid: u32, suspended: bool) -> bool {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SUSPEND_RESUME};

        #[link(name = "ntdll")]
        extern "system" {
            fn NtSuspendProcess(process: HANDLE) -> i32;
            fn NtResumeProcess(process: HANDLE) -> i32;
        }

        // SAFETY : handle ouvert avec le seul droit PROCESS_SUSPEND_RESUME,
        // vérifié avant usage et refermé dans tous les cas.
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_SUSPEND_RESUME, false, pid) else { return false };
            let status = if suspended { NtSuspendProcess(h) } else { NtResumeProcess(h) };
            let _ = CloseHandle(h);
            status >= 0
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub fn set_suspended(_pid: u32, _suspended: bool) -> bool {
        false
    }

    /// Termine un processus et ses enfants.
    pub fn kill_tree(pid: u32) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(0x08000000)
                .output();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = pid;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silent() -> Emitter {
        Arc::new(|_| {})
    }

    #[test]
    fn percent_absent_sans_total_puis_calcule() {
        let j = start_with("test", "t", true, silent());
        assert_eq!(j.snapshot().percent, None, "aucun total connu : pas de pourcentage inventé");
        j.set_total_bytes(1000);
        j.add_bytes(250);
        assert_eq!(j.snapshot().percent, Some(25.0));
        j.add_bytes(5000);
        assert_eq!(j.snapshot().percent, Some(100.0), "borné à 100");
    }

    #[test]
    fn percent_par_elements_si_pas_d_octets() {
        let j = start_with("test", "t", true, silent());
        j.set_total_items(4);
        j.add_items(1);
        assert_eq!(j.snapshot().percent, Some(25.0));
    }

    #[test]
    fn pause_bloque_le_checkpoint_et_reprise_le_libere() {
        let j = start_with("test", "t", true, silent());
        assert!(pause(j.id()));
        assert_eq!(j.snapshot().status, JobStatus::Paused);
        let j2 = j.clone();
        let t = std::thread::spawn(move || j2.checkpoint());
        std::thread::sleep(Duration::from_millis(300));
        assert!(!t.is_finished(), "le travail doit attendre pendant la pause");
        assert!(resume(j.id()));
        assert_eq!(t.join().unwrap(), Ok(()));
        assert_eq!(j.snapshot().status, JobStatus::Running);
    }

    #[test]
    fn arret_pendant_la_pause_libere_le_travail() {
        let j = start_with("test", "t", true, silent());
        pause(j.id());
        let j2 = j.clone();
        let t = std::thread::spawn(move || j2.checkpoint());
        std::thread::sleep(Duration::from_millis(150));
        assert!(cancel(j.id()));
        assert_eq!(t.join().unwrap(), Err(Cancelled));
        assert_eq!(j.snapshot().status, JobStatus::Cancelling);
        j.finish_with(true, "interrompu");
        assert_eq!(j.snapshot().status, JobStatus::Cancelled, "un arrêt demandé n'est jamais affiché comme un succès");
    }

    #[test]
    fn pause_refusee_si_non_supportee() {
        let j = start_with("test", "t", false, silent());
        assert!(!pause(j.id()));
        assert_eq!(j.snapshot().status, JobStatus::Running);
        assert!(!j.snapshot().can_pause);
    }

    #[test]
    fn le_temps_de_pause_n_est_pas_compte() {
        let j = start_with("test", "t", true, silent());
        pause(j.id());
        std::thread::sleep(Duration::from_millis(1200));
        resume(j.id());
        assert_eq!(j.snapshot().elapsed_secs, 0);
    }

    #[test]
    fn vitesse_et_temps_restant_mesures() {
        let j = start_with("test", "t", true, silent());
        j.set_total_bytes(10_000_000);
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(300));
            j.add_bytes(1_000_000);
        }
        let s = j.snapshot();
        let speed = s.speed_bps.expect("vitesse mesurée");
        assert!(speed > 1_000_000.0 && speed < 6_000_000.0, "vitesse plausible : {speed}");
        let eta = s.eta_secs.expect("temps restant");
        assert!((1..=6).contains(&eta), "eta plausible : {eta}");
    }

    #[test]
    fn seuls_les_outils_sans_fenetre_sont_arretes_a_la_fermeture() {
        assert!(is_hidden_helper("powershell.exe") && is_hidden_helper("PowerShell.EXE") && is_hidden_helper("robocopy.exe"));
        // Ce que le technicien a lancé lui-même n'est jamais tué.
        for kept in ["CrystalDiskInfo64.exe", "setup.exe", "explorer.exe", "msedgewebview2.exe", "llama-server.exe", "notepad.exe"] {
            assert!(!is_hidden_helper(kept), "{kept}");
        }
    }

    #[test]
    fn la_fermeture_n_arrete_pas_une_operation_non_interruptible() {
        let libre = start_with("test", "copie", true, silent());
        let fixe = start_with_opts("test", "chkdsk /f", false, false, silent());
        fixe.attach_process(4_000_000_123);
        assert!(cancel_all() >= 1);
        assert!(libre.is_cancelled());
        assert!(!fixe.is_cancelled());
        assert!(uninterruptible_pids().contains(&4_000_000_123));
        libre.cancelled("stop");
        fixe.done("ok");
        assert!(!uninterruptible_pids().contains(&4_000_000_123));
    }

    #[test]
    fn operation_non_interruptible_refuse_l_arret() {
        let j = start_with_opts("test", "chkdsk /f", false, false, silent());
        let s = j.snapshot();
        assert!(!s.can_cancel && !s.can_pause);
        assert!(!cancel(j.id()), "l'arrêt est refusé");
        assert!(!j.is_cancelled());
        assert!(j.checkpoint().is_ok());
        j.done("ok");
    }

    #[test]
    fn fin_fige_l_etat_et_dismiss_ne_retire_que_le_termine() {
        let j = start_with("test", "t", true, silent());
        assert!(!dismiss(j.id()), "une opération en cours ne se retire pas");
        j.done("ok");
        let s = j.snapshot();
        assert_eq!(s.status, JobStatus::Done);
        assert_eq!(s.percent, Some(100.0));
        assert!(!s.can_pause && !s.can_cancel);
        j.fail("trop tard");
        assert_eq!(j.snapshot().status, JobStatus::Done, "un état final ne change plus");
        assert!(!cancel(j.id()));
        assert!(dismiss(j.id()));
        assert!(list().iter().all(|x| x.id != j.id()));
    }
}
