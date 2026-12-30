//! Activation / désactivation des programmes au démarrage par le mécanisme de
//! Windows lui-même : la clé `Explorer\StartupApproved` (celle qu'écrit le
//! Gestionnaire des tâches).
//!
//! Avant : « désactiver » retirait la valeur de `Run` et la rangeait dans une
//! clé NiTriTe jamais relue — après un rafraîchissement, l'entrée avait disparu
//! de la liste et ne pouvait plus être réactivée ; et la carte de la page
//! Optimisations supprimait carrément l'entrée. Ici rien n'est supprimé :
//! l'entrée reste dans `Run`, visible et réactivable, y compris depuis le
//! Gestionnaire des tâches du client.

use crate::utils::ps::PsEsc;

const APPROVED: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";
/// Ancienne remise de NiTriTe (entrées retirées de `Run` par les versions précédentes).
pub const LEGACY_STASH: &str = "SOFTWARE\\NiTriTe\\DisabledRun";

#[derive(Debug, PartialEq)]
pub struct StartupTarget {
    /// Clé StartupApproved (chemin PowerShell, ex. `HKCU:\…\StartupApproved\Run`).
    pub approved_key: String,
    /// Nom de la valeur : nom de l'entrée Run, ou nom du fichier du dossier Démarrage.
    pub value_name: String,
    /// Clé `Run` d'origine et remise historique, pour restaurer une entrée
    /// retirée par une ancienne version. `None` pour un dossier Démarrage.
    pub run_key: Option<String>,
    pub stash_key: Option<String>,
}

/// Cible StartupApproved d'une entrée telle que listée par
/// `collect_startup_programs` (« HKCU\Run », « HKLM\Run (x86) », « Dossier
/// démarrage commun »…).
pub fn startup_target(name: &str, location: &str, command: &str) -> Result<StartupTarget, String> {
    if name.trim().is_empty() {
        return Err("Nom d'entrée vide.".into());
    }
    if location.contains("RunOnce") {
        return Err("Une entrée RunOnce ne s'exécute qu'une fois puis disparaît : elle ne se désactive pas. Supprimez-la si elle ne doit pas s'exécuter.".into());
    }
    if location.starts_with("Dossier") {
        let hive = if location.contains("commun") { "HKLM:" } else { "HKCU:" };
        // StartupApproved\StartupFolder est indexé par le nom du fichier, extension comprise.
        let file = command.rsplit(['\\', '/']).next().unwrap_or("").trim();
        if file.is_empty() {
            return Err("Fichier du dossier Démarrage introuvable.".into());
        }
        return Ok(StartupTarget {
            approved_key: format!("{hive}\\{APPROVED}\\StartupFolder"),
            value_name: file.to_string(),
            run_key: None,
            stash_key: None,
        });
    }
    let x86 = location.contains("x86");
    let hive = if location.contains("HKCU") && !x86 { "HKCU:" } else if location.contains("HKLM") || x86 { "HKLM:" } else {
        return Err(format!("Emplacement de démarrage non pris en charge : {location}"));
    };
    let (sub, run) = if x86 {
        ("Run32", format!("{hive}\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run"))
    } else {
        ("Run", format!("{hive}\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run"))
    };
    Ok(StartupTarget {
        approved_key: format!("{hive}\\{APPROVED}\\{sub}"),
        value_name: name.to_string(),
        run_key: Some(run),
        stash_key: Some(format!("{hive}\\{LEGACY_STASH}")),
    })
}

/// Script qui pose l'état voulu puis le RELIT : sort « OK » seulement si la
/// valeur relue correspond.
pub fn toggle_script(t: &StartupTarget, enable: bool) -> String {
    let key = t.approved_key.ps_esc();
    let name = t.value_name.ps_esc();
    // Octet 0 : pair = activé, impair = désactivé. Désactivé : 03 + date (FILETIME).
    let value = if enable {
        "[byte[]]$v = 2,0,0,0,0,0,0,0,0,0,0,0".to_string()
    } else {
        "[byte[]]$v = @(3,0,0,0) + [System.BitConverter]::GetBytes((Get-Date).ToFileTimeUtc())".to_string()
    };
    let restore = match (enable, &t.run_key, &t.stash_key) {
        (true, Some(run), Some(stash)) => format!(
            "$run='{run}'; $stash='{stash}'; \
             $inRun = $null -ne (Get-ItemProperty -LiteralPath $run -Name $n -ErrorAction SilentlyContinue); \
             if (-not $inRun -and (Test-Path -LiteralPath $stash)) {{ \
               $sv = (Get-ItemProperty -LiteralPath $stash -Name $n -ErrorAction SilentlyContinue).$n; \
               if ($null -ne $sv) {{ Set-ItemProperty -LiteralPath $run -Name $n -Value $sv -ErrorAction Stop; Remove-ItemProperty -LiteralPath $stash -Name $n -ErrorAction SilentlyContinue }} \
             }}; ",
            run = run.ps_esc(),
            stash = stash.ps_esc()
        ),
        _ => String::new(),
    };
    let want = if enable { 0 } else { 1 };
    format!(
        "try {{ $k='{key}'; $n='{name}'; {restore}\
         if (-not (Test-Path -LiteralPath $k)) {{ New-Item -Path $k -Force -ErrorAction Stop | Out-Null }}; \
         {value}; \
         Set-ItemProperty -LiteralPath $k -Name $n -Value $v -Type Binary -ErrorAction Stop; \
         $r = (Get-ItemProperty -LiteralPath $k -Name $n -ErrorAction Stop).$n; \
         if (($r[0] -band 1) -ne {want}) {{ throw 'état relu différent de l''état demandé' }}; \
         Write-Output 'OK' }} catch {{ Write-Output $_.Exception.Message; exit 1 }}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_entries_map_to_their_startup_approved_key() {
        let t = startup_target("Discord", "HKCU\\Run", "x").unwrap();
        assert_eq!(t.approved_key, "HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
        assert_eq!(t.value_name, "Discord");
        assert_eq!(t.run_key.as_deref(), Some("HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run"));
        let t = startup_target("Steam", "HKLM\\Run", "x").unwrap();
        assert!(t.approved_key.starts_with("HKLM:") && t.approved_key.ends_with("\\Run"));
        let t = startup_target("Adobe", "HKLM\\Run (x86)", "x").unwrap();
        assert!(t.approved_key.ends_with("\\StartupApproved\\Run32"));
        assert!(t.run_key.unwrap().contains("WOW6432Node"));
    }

    #[test]
    fn startup_folder_entries_use_the_file_name() {
        let t = startup_target("Outil", "Dossier démarrage utilisateur", "C:\\Users\\J\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Outil.lnk").unwrap();
        assert_eq!(t.approved_key, "HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\StartupFolder");
        assert_eq!(t.value_name, "Outil.lnk");
        assert!(t.run_key.is_none());
        let t = startup_target("Outil", "Dossier démarrage commun", "C:\\ProgramData\\x\\Outil.lnk").unwrap();
        assert!(t.approved_key.starts_with("HKLM:"));
    }

    #[test]
    fn run_once_and_unknown_locations_are_refused() {
        assert!(startup_target("x", "HKCU\\RunOnce", "c").is_err());
        assert!(startup_target("x", "Ailleurs", "c").is_err());
        assert!(startup_target("  ", "HKCU\\Run", "c").is_err());
    }

    #[test]
    fn script_never_removes_the_run_entry_and_escapes_names() {
        let t = startup_target("L'outil", "HKCU\\Run", "x").unwrap();
        let off = toggle_script(&t, false);
        assert!(off.contains("$n='L''outil'"));
        assert!(!off.contains("Remove-ItemProperty"), "désactiver ne supprime rien");
        assert!(off.contains("ToFileTimeUtc"));
        let on = toggle_script(&t, true);
        assert!(on.contains("2,0,0,0"));
        assert!(on.contains("DisabledRun"), "réactiver restaure une entrée de l'ancienne remise");
    }
}
