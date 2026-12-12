//! Sauvegarde / synchronisation de dossiers et sauvegarde des données utilisateur (robocopy).
//! Modes : copy (sans suppression), mirror (cible identique à la source), restore (cible vers source),
//! sync (bidirectionnelle, le plus récent gagne). `dry_run` = simulation sans rien écrire.
use super::util::{err, run};
use crate::error::NiTriTeError;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Mode { Copy, Mirror, Restore, Sync }

#[derive(Debug, Clone, Deserialize)]
pub struct SyncJob {
    pub source: String,
    pub target: String,
    pub mode: Mode,
    pub dry_run: bool,
    pub skip_hidden_system: bool,
}

#[derive(Debug, Serialize)]
pub struct SyncResult {
    pub ok: bool,
    pub code: i32,
    pub summary: Vec<String>,
}

fn is_root(p: &Path) -> bool { p.parent().is_none() }

fn protected(p: &Path) -> bool {
    let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let s = p.to_string_lossy().to_lowercase();
    s.starts_with(&win) || s.starts_with(r"c:\program files") || s.starts_with(r"c:\programdata")
}

/// Contrôles de sécurité communs (testables sans toucher au disque).
pub fn validate(j: &SyncJob) -> Result<(), NiTriTeError> {
    let (s, t) = (Path::new(&j.source), Path::new(&j.target));
    if !s.is_absolute() || !t.is_absolute() { return Err(err("chemins absolus requis")); }
    if !s.is_dir() { return Err(err("dossier source introuvable")); }
    if s == t { return Err(err("source et cible identiques")); }
    if t.starts_with(s) || s.starts_with(t) { return Err(err("un dossier ne peut pas contenir l'autre")); }
    // Le miroir supprime dans la cible : jamais sur une racine de disque ou un dossier système.
    if matches!(j.mode, Mode::Mirror | Mode::Sync) && (is_root(t) || protected(t) || is_root(s) && j.mode == Mode::Sync) {
        return Err(err("cible protégée (racine de disque ou dossier système) refusée pour ce mode"));
    }
    if protected(t) { return Err(err("écriture dans un dossier système refusée")); }
    Ok(())
}

fn robocopy(src: &str, dst: &str, extra: &[&str], j: &SyncJob) -> Result<(i32, String), NiTriTeError> {
    let mut a: Vec<&str> = vec![src, dst, "/R:1", "/W:1", "/XJ", "/NP", "/NFL", "/NDL", "/COPY:DAT", "/DCOPY:DAT"];
    a.extend_from_slice(extra);
    if j.dry_run { a.push("/L"); }
    if j.skip_hidden_system { a.extend(["/XA:HS"]); }
    run("robocopy", &a)
}

pub fn execute(j: &SyncJob) -> Result<SyncResult, NiTriTeError> {
    validate(j)?;
    let (s, t) = (j.source.as_str(), j.target.as_str());
    let passes: Vec<(&str, &str, Vec<&str>)> = match j.mode {
        Mode::Copy => vec![(s, t, vec!["/E"])],
        Mode::Mirror => vec![(s, t, vec!["/MIR"])],
        Mode::Restore => vec![(t, s, vec!["/E"])],
        Mode::Sync => vec![(s, t, vec!["/E", "/XO"]), (t, s, vec!["/E", "/XO"])],
    };
    let (mut worst, mut summary) = (0, vec![]);
    for (a, b, extra) in passes {
        let (code, out) = robocopy(a, b, &extra, j)?;
        worst = worst.max(code);
        summary.extend(out.lines().filter(|l| l.contains("Fichiers") || l.contains("Files :") || l.contains("Octets") || l.contains("Bytes") || l.contains("ERREUR") || l.contains("ERROR")).map(|l| l.trim().to_string()));
    }
    // robocopy : 0-7 = succès, >= 8 = au moins une erreur
    Ok(SyncResult { ok: worst < 8, code: worst, summary })
}

/// Dossiers utilisateur sauvegardés (relatifs au profil).
pub const USER_FOLDERS: [&str; 10] = ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos", "Favorites", "Contacts", "Links", r"AppData\Roaming"];

/// Sauvegarde (restore=false) ou restaure (restore=true) les dossiers d'un profil vers/depuis `backup_dir\<nom>`.
pub fn user_data(profile_dir: &str, backup_dir: &str, restore: bool, dry_run: bool) -> Result<SyncResult, NiTriTeError> {
    let prof = Path::new(profile_dir);
    if !prof.is_dir() { return Err(err("profil introuvable")); }
    let name = prof.file_name().and_then(|n| n.to_str()).ok_or_else(|| err("nom de profil illisible"))?;
    let base = Path::new(backup_dir).join(name);
    let (mut worst, mut summary) = (0, vec![]);
    for f in USER_FOLDERS {
        let (a, b) = (prof.join(f), base.join(f));
        let (src, dst) = if restore { (b, a) } else { (a, b) };
        if !src.is_dir() { continue; }
        let job = SyncJob { source: src.to_string_lossy().into(), target: dst.to_string_lossy().into(), mode: Mode::Copy, dry_run, skip_hidden_system: false };
        validate(&job)?;
        let (code, _) = robocopy(&job.source, &job.target, &["/E", "/XF", "NTUSER.DAT*", "UsrClass.dat*", "desktop.ini", "thumbs.db"], &job)?;
        worst = worst.max(code);
        summary.push(format!("{f} : code {code}"));
    }
    Ok(SyncResult { ok: worst < 8, code: worst, summary })
}

macro_rules! blocking { ($e:expr) => { tokio::task::spawn_blocking(move || $e).await.map_err(|e| err(e.to_string()))? }; }
#[tauri::command] pub async fn sync_run(job: SyncJob) -> Result<SyncResult, NiTriTeError> { blocking!(execute(&job)) }
#[tauri::command] pub async fn user_data_backup(profile_dir: String, backup_dir: String, restore: bool, dry_run: bool) -> Result<SyncResult, NiTriTeError> { blocking!(user_data(&profile_dir, &backup_dir, restore, dry_run)) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn job(s: &str, t: &str, mode: Mode) -> SyncJob { SyncJob { source: s.into(), target: t.into(), mode, dry_run: false, skip_hidden_system: false } }

    #[test]
    fn validation_blocks_dangerous_targets() {
        let tmp = std::env::temp_dir();
        let s = tmp.to_string_lossy().to_string();
        assert!(validate(&job(&s, &s, Mode::Copy)).is_err());
        assert!(validate(&job(&s, r"C:\", Mode::Mirror)).is_err());
        assert!(validate(&job(&s, r"C:\Windows\System32", Mode::Copy)).is_err());
        assert!(validate(&job("relatif", &s, Mode::Copy)).is_err());
        assert!(validate(&job(&s, &format!(r"{s}\sous"), Mode::Copy)).is_err());
    }

    #[test]
    fn copy_mirror_and_sync_behave() {
        let t = std::env::temp_dir().join(format!("ntr-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (a, b) = (t.join("a"), t.join("b"));
        fs::create_dir_all(&a).unwrap(); fs::create_dir_all(&b).unwrap();
        fs::write(a.join("x.txt"), "X").unwrap();
        fs::write(b.join("extra.txt"), "E").unwrap();
        let (sa, sb) = (a.to_string_lossy().to_string(), b.to_string_lossy().to_string());
        // simulation : rien n'est écrit
        let mut d = job(&sa, &sb, Mode::Copy); d.dry_run = true;
        assert!(execute(&d).unwrap().ok && !b.join("x.txt").exists());
        // copie : ajoute sans supprimer
        assert!(execute(&job(&sa, &sb, Mode::Copy)).unwrap().ok);
        assert!(b.join("x.txt").exists() && b.join("extra.txt").exists());
        // miroir : supprime l'extra
        assert!(execute(&job(&sa, &sb, Mode::Mirror)).unwrap().ok);
        assert!(!b.join("extra.txt").exists());
        // synchro : fichier créé côté cible remonte côté source
        fs::write(b.join("neuf.txt"), "N").unwrap();
        assert!(execute(&job(&sa, &sb, Mode::Sync)).unwrap().ok);
        assert!(a.join("neuf.txt").exists());
        let _ = fs::remove_dir_all(&t);
    }
}
