use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UserFolder {
    pub name: String,
    pub path: String,
    pub size_mb: u64,
    pub shadow_relative: String,
    /// Nom du profil Windows auquel appartient le dossier.
    pub profile: String,
    /// Profil du compte qui exécute NiTriTe. Avec une élévation UAC faite
    /// sous un autre compte administrateur, ce n'est PAS celui du client.
    pub is_current_profile: bool,
    pub file_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupResult {
    pub success: bool,
    pub message: String,
    pub duration_secs: u64,
    pub folders_count: usize,
    /// L'utilisateur a arrêté l'opération avant la fin.
    pub cancelled: bool,
    /// Dossiers en échec ou incomplets.
    pub details: Vec<String>,
}

/// Dossiers personnels standard : (libellé, sous-chemins possibles dans le profil).
/// Les variantes OneDrive couvrent la « sauvegarde des dossiers » de OneDrive,
/// qui déplace Bureau, Documents et Images dans le dossier OneDrive.
const STANDARD_FOLDERS: &[(&str, &[&str])] = &[
    ("Bureau", &["Desktop", "OneDrive\\Desktop", "OneDrive\\Bureau"]),
    ("Documents", &["Documents", "OneDrive\\Documents"]),
    ("Images", &["Pictures", "OneDrive\\Pictures", "OneDrive\\Images"]),
    ("Vidéos", &["Videos"]),
    ("Musique", &["Music"]),
    ("Téléchargements", &["Downloads"]),
    ("Favoris", &["Favorites"]),
    ("Contacts", &["Contacts"]),
];

/// Dossiers de `C:\Users` qui ne sont pas des profils de personnes.
const NOT_A_PROFILE: &[&str] = &["default", "default user", "all users", "defaultuser0", "defaultapppool"];

/// Liste les dossiers personnels de TOUS les profils sous `users_root`.
///
/// L'ancienne version ne listait que le profil du compte qui exécute
/// NiTriTe. Or l'application tourne en administrateur : si l'élévation UAC
/// s'est faite avec un autre compte que celui du client, la sauvegarde
/// portait sur le mauvais profil, presque vide, sans que rien ne le signale.
pub(crate) fn scan_profiles(users_root: &std::path::Path, current_profile: Option<&std::path::Path>) -> Vec<UserFolder> {
    use crate::system::safe_copy::{is_inside, measure};
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(users_root) else { return out };
    let mut profiles: Vec<std::path::PathBuf> = entries
        .flatten()
        .filter(|e| {
            // Les jonctions (« All Users », « Default User ») ne sont pas des profils.
            let real_dir = std::fs::symlink_metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false);
            let name = e.file_name().to_string_lossy().to_lowercase();
            real_dir && !NOT_A_PROFILE.contains(&name.as_str())
        })
        .map(|e| e.path())
        .collect();
    profiles.sort();

    for profile in profiles {
        let profile_name = profile.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let is_current = current_profile.map(|c| is_inside(c, &profile) && is_inside(&profile, c)).unwrap_or(false);
        for (label, candidates) in STANDARD_FOLDERS {
            for sub in *candidates {
                let path = profile.join(sub.replace('\\', std::path::MAIN_SEPARATOR_STR));
                if !std::fs::symlink_metadata(&path).map(|m| m.is_dir()).unwrap_or(false) {
                    continue;
                }
                let (bytes, files) = measure(std::slice::from_ref(&path));
                let path_str = path.to_string_lossy().to_string();
                let shadow_relative = match crate::system::safe_copy::drive_letter(&path_str) {
                    Some(_) => path_str.get(3..).unwrap_or("").to_string(),
                    None => String::new(),
                };
                out.push(UserFolder {
                    name: if sub.starts_with("OneDrive") { format!("{label} (OneDrive)") } else { (*label).to_string() },
                    path: path_str,
                    size_mb: bytes.div_ceil(1_048_576),
                    shadow_relative,
                    profile: profile_name.clone(),
                    is_current_profile: is_current,
                    file_count: files,
                });
            }
        }
    }
    out
}

/// Dossiers personnels de tous les profils de la machine, avec leur taille réelle.
pub fn get_user_profile_folders() -> Vec<UserFolder> {
    let current = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from);
    let users_root = current
        .as_deref()
        .and_then(|p| p.parent().map(|x| x.to_path_buf()))
        .unwrap_or_else(|| {
            std::path::PathBuf::from(format!("{}\\Users", std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())))
        });
    scan_profiles(&users_root, current.as_deref())
}

/// Sous-dossier de destination d'un dossier sauvegardé.
///
/// Un dossier de profil garde son chemin depuis le dossier des utilisateurs
/// (`Client\Documents`, `Client\OneDrive\Documents`) : « Documents » de deux
/// profils, ou la variante OneDrive, ne se mélangent plus dans un seul dossier
/// « Documents ». Tout autre dossier garde son nom. `taken` évite deux
/// destinations identiques dans la même sauvegarde.
pub(crate) fn backup_dest_name(folder_path: &str, users_root: &str, taken: &mut Vec<String>) -> String {
    let split = |p: &str| -> Vec<String> {
        p.split(['\\', '/']).filter(|c| !c.is_empty()).map(str::to_string).collect()
    };
    let (f, r) = (split(folder_path), split(users_root));
    let under_users = !r.is_empty()
        && f.len() > r.len() + 1
        && f.iter().zip(&r).all(|(a, b)| a.eq_ignore_ascii_case(b));
    let base = if under_users {
        f[r.len()..].join("\\")
    } else {
        f.last().cloned().unwrap_or_else(|| "dossier".to_string())
    };
    let mut name = base.clone();
    let mut n = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
        name = format!("{base} ({n})");
        n += 1;
    }
    taken.push(name.clone());
    name
}

/// Sauvegarde les dossiers sélectionnés vers un dossier cible via Robocopy,
/// sous le contrôle d'une opération suivie (progression réelle, pause, arrêt).
pub fn backup_user_folders(
    folders: Vec<String>,
    target: String,
    app: &tauri::AppHandle,
) -> BackupResult {
    use crate::system::{robocopy, safe_copy};
    use std::path::{Path, PathBuf};

    let start = std::time::Instant::now();
    let total = folders.len();
    let refuse = |message: String| BackupResult {
        success: false, message, duration_secs: 0, folders_count: 0, cancelled: false, details: vec![],
    };

    if total == 0 {
        return refuse("Aucun dossier sélectionné.".into());
    }
    let target = target.trim().to_string();
    if safe_copy::drive_letter(&target).is_none() && !target.starts_with(r"\\") {
        return refuse(format!("Destination invalide : « {target} » n'est pas un chemin complet."));
    }
    // La destination ne doit pas se trouver dans un dossier sauvegardé :
    // la sauvegarde se recopierait elle-même sans fin.
    for f in &folders {
        if safe_copy::is_inside(Path::new(&target), Path::new(f)) {
            return refuse(format!(
                "Destination refusée : « {target} » se trouve dans le dossier à sauvegarder « {f} »."
            ));
        }
    }

    if let Err(e) = std::fs::create_dir_all(&target) {
        return refuse(format!(
            "Impossible de créer le dossier de destination : {e}. Vérifiez le chemin et les permissions."
        ));
    }
    let test_file = Path::new(&target).join(".nitrite_write_test");
    if let Err(e) = std::fs::write(&test_file, b"ok") {
        return refuse(format!(
            "Destination non accessible en écriture ({e}). Vérifiez les droits sur le dossier cible."
        ));
    }
    let _ = std::fs::remove_file(&test_file);

    let job = crate::system::jobs::start(app, "backup", &format!("Sauvegarde du profil vers {target}"), true);
    job.set_message("Calcul de la taille à sauvegarder…");
    let existing: Vec<PathBuf> = folders.iter().map(PathBuf::from).filter(|p| p.exists()).collect();
    let (total_bytes, _files) = safe_copy::measure(&existing);
    job.set_total_bytes(total_bytes);

    if let Some(free) = safe_copy::free_space(Path::new(&target)) {
        if free < total_bytes {
            let msg = format!(
                "Espace insuffisant sur la destination : {:.2} Go libres pour {:.2} Go à sauvegarder.",
                free as f64 / 1_073_741_824.0, total_bytes as f64 / 1_073_741_824.0
            );
            job.fail(msg.clone());
            return refuse(msg);
        }
    }

    let users_root = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .and_then(|p| p.parent().map(|x| x.to_string_lossy().to_string()))
        .unwrap_or_default();
    let mut taken: Vec<String> = Vec::new();
    let mut succeeded = 0usize;
    let mut details: Vec<String> = Vec::new();
    let mut failures = 0usize;
    let mut cancelled = false;

    for (i, folder_path) in folders.iter().enumerate() {
        let folder_name = backup_dest_name(folder_path, &users_root, &mut taken);
        job.set_message(format!("({}/{}) {}", i + 1, total, folder_name));

        if !Path::new(folder_path).exists() {
            failures += 1;
            details.push(format!("{folder_name} : dossier source introuvable"));
            continue;
        }
        let dst = format!("{}\\{}", target.trim_end_matches('\\'), folder_name);

        // /R:1 /W:2 : un fichier verrouillé ne bloque pas la sauvegarde.
        // /XJ (dans BASE_ARGS) : les jonctions héritées « Documents\My Music »…
        // ne sont pas suivies, sinon Musique/Images/Vidéos seraient recopiées
        // en double dans la sauvegarde de Documents.
        let out = robocopy::run(&job, folder_path, &dst, &["/R:1", "/W:2", "/MT:4"]);
        if out.cancelled {
            cancelled = true;
            break;
        }
        if let Some(e) = out.spawn_error {
            failures += 1;
            details.push(format!("{folder_name} : {e}"));
        } else if robocopy::exit_is_success(out.code) {
            succeeded += 1;
        } else if out.code & 16 == 0 {
            // Bit 8 seul : dossier copié, certains fichiers manquent.
            succeeded += 1;
            details.push(format!(
                "{folder_name} : copié, mais {} fichier(s) n'ont pas pu l'être (verrouillés ou illisibles)",
                out.error_lines.max(1)
            ));
        } else {
            failures += 1;
            details.push(format!("{folder_name} : {}", robocopy::describe_exit(out.code)));
        }
    }

    let duration_secs = start.elapsed().as_secs();
    let message = if cancelled {
        format!("Sauvegarde arrêtée à la demande : {succeeded}/{total} dossier(s) terminé(s). Les fichiers déjà copiés restent dans « {target} ».")
    } else if details.is_empty() {
        format!("{succeeded} dossier(s) sauvegardé(s) dans « {target} ».")
    } else {
        format!("{succeeded}/{total} dossier(s) sauvegardé(s). Détails : {}", details.join(" | "))
    };
    let success = !cancelled && succeeded > 0 && failures == 0;
    job.finish_with(success, message.clone());

    BackupResult { success, message, duration_secs, folders_count: succeeded, cancelled, details }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_is_listed_with_real_sizes() {
        let root = std::env::temp_dir().join(format!("nitrite_users_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |p: &str| std::fs::create_dir_all(root.join(p)).unwrap();
        mk("Client/Documents/sous");
        mk("Client/Desktop");
        mk("Client/OneDrive/Documents");
        mk("Admin/Documents");
        mk("Default/Documents");
        mk("Public/Documents");
        let mut taken = Vec::new();
        let root_w = r"C:\Users";
        assert_eq!(backup_dest_name(r"C:\Users\Client\Documents", root_w, &mut taken), r"Client\Documents");
        assert_eq!(backup_dest_name(r"C:\Users\Admin\Documents", root_w, &mut taken), r"Admin\Documents", "deux profils : deux destinations");
        assert_eq!(backup_dest_name(r"c:\users\Client\OneDrive\Documents", root_w, &mut taken), r"Client\OneDrive\Documents");
        assert_eq!(backup_dest_name(r"D:\Compta", root_w, &mut taken), "Compta");
        assert_eq!(backup_dest_name(r"E:\Archives\Compta", root_w, &mut taken), "Compta (2)", "même nom : jamais fusionnés");
        assert_eq!(backup_dest_name(r"C:\Users\Client", root_w, &mut taken), "Client");
        std::fs::write(root.join("Client/Documents/a.bin"), vec![0u8; 1_500_000]).unwrap();
        std::fs::write(root.join("Client/Documents/sous/b.bin"), vec![0u8; 600_000]).unwrap();
        std::fs::write(root.join("Client/OneDrive/Documents/c.txt"), b"x").unwrap();

        let v = scan_profiles(&root, Some(&root.join("Admin")));
        let _ = std::fs::remove_dir_all(&root);

        let find = |profile: &str, name: &str| v.iter().find(|f| f.profile == profile && f.name == name);
        let docs = find("Client", "Documents").expect("Documents du client listés même si NiTriTe tourne sous Admin");
        assert_eq!(docs.file_count, 2);
        assert_eq!(docs.size_mb, 3, "2,1 Mo arrondis au Mo supérieur : jamais 0 pour un dossier non vide");
        assert!(!docs.is_current_profile);
        assert!(find("Client", "Bureau").is_some());
        assert_eq!(find("Client", "Documents (OneDrive)").map(|f| f.file_count), Some(1));
        assert!(find("Admin", "Documents").unwrap().is_current_profile);
        assert!(find("Public", "Documents").is_some());
        assert!(v.iter().all(|f| f.profile != "Default"), "le profil modèle n'est pas un profil de personne");
    }
}
