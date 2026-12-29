use std::path::PathBuf;

/// Retourne le dossier racine de l'application (a cote de l'exe)
pub fn app_root_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Dossier de configuration portable
pub fn config_dir() -> PathBuf {
    let root = app_root_dir();
    let portable = root.join("config");
    if portable.exists() || std::fs::create_dir_all(&portable).is_ok() {
        portable
    } else {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("nitrite")
    }
}

/// Dossier de logs
pub fn logs_dir() -> PathBuf {
    let dir = app_root_dir().join(".logs");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Dossier de backups (dans le dossier racine de l'app — zéro trace sur le PC client)
pub fn backups_dir() -> PathBuf {
    let dir = app_root_dir().join("backups");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Dossier temp interne (dans le dossier racine de l'app)
pub fn temp_dir() -> PathBuf {
    let dir = app_root_dir().join("temp");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Dossier exports (dans le dossier racine de l'app)
pub fn exports_dir() -> PathBuf {
    let dir = app_root_dir().join("exports");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Nom de dossier sûr à partir d'un identifiant quelconque (GUID machine,
/// numéro de série de volume) : lettres, chiffres et tirets uniquement.
pub fn safe_component(raw: &str) -> String {
    let s: String = raw.trim().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    if s.is_empty() { "inconnu".to_string() } else { s.to_lowercase() }
}

/// Dossier des données propres à UN PC dépanné (valeurs d'origine des réglages,
/// sauvegardes de sa base de comptes…), rangé à côté de NiTriTe et non sur le
/// PC du client : rien ne reste sur sa machine, et ce qui a été fait reste
/// annulable depuis la même clé à la prochaine visite.
pub fn machine_data_dir(machine_id: &str) -> PathBuf {
    let dir = config_dir().join("machines").join(safe_component(machine_id));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Le dossier de NiTriTe survit-il à un redémarrage ? Faux quand NiTriTe tourne
/// depuis le disque virtuel d'un WinPE (lecteur du système en mémoire).
pub fn app_root_is_persistent() -> bool {
    let root = app_root_dir().to_string_lossy().to_uppercase();
    let system = std::env::var("SystemDrive").unwrap_or_default().to_uppercase();
    !(system == "X:" && root.starts_with("X:"))
}

/// Dossier de telechargements
pub fn downloads_dir() -> PathBuf {
    let dir = app_root_dir().join("downloads");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Dossier des logiciels portables
pub fn portables_dir() -> PathBuf {
    let dir = app_root_dir().join("logiciel");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_root_dir_is_absolute() {
        let p = app_root_dir();
        assert!(p.is_absolute(), "app_root_dir() should be absolute");
    }

    #[test]
    fn logs_dir_ends_with_logs() {
        let p = logs_dir();
        assert!(p.ends_with(".logs"), "logs_dir should end with .logs");
    }

    #[test]
    fn downloads_dir_ends_with_downloads() {
        let p = downloads_dir();
        assert!(p.ends_with("downloads"));
    }

    #[test]
    fn portables_dir_ends_with_logiciel() {
        let p = portables_dir();
        assert!(p.ends_with("logiciel"));
    }
}
