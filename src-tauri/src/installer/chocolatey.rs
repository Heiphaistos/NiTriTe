use serde::Serialize;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use tauri::Emitter;

use crate::error::NiTriTeError;
use crate::installer::winget::InstallResult;

#[derive(Debug, Clone, Serialize)]
pub struct ChocoPackage {
    pub name: String,
    pub current_version: String,
    pub available_version: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChocoUpgradeResult {
    pub success: bool,
    pub upgraded_count: u32,
    pub message: String,
}

/// Chemin fixe et connu de choco.exe (toujours le meme, poste par
/// l'installeur officiel). Necessaire car un bootstrap effectue PENDANT la
/// session Nitrite en cours ne met a jour le PATH que dans le registre — le
/// PATH du process Nitrite deja demarre reste celui capture au lancement,
/// donc `Command::new(choco_exe())` resterait "introuvable" tant que Nitrite
/// n'est pas relance, meme juste apres un bootstrap reussi.
pub fn choco_exe() -> String {
    const KNOWN: &str = r"C:\ProgramData\chocolatey\bin\choco.exe";
    if std::path::Path::new(KNOWN).exists() { KNOWN.to_string() } else { "choco".to_string() }
}

pub fn check_chocolatey() -> bool {
    crate::maintenance::commands::execute_system_command(&choco_exe(), &["--version"], 20).is_ok_and(|r| r.success)
}

pub fn list_chocolatey_upgrades() -> Result<Vec<ChocoPackage>, NiTriTeError> {
    // Timeout : `choco outdated` interroge chaque source, peut bloquer sur un
    // proxy/source morte. La sortie est decodee par decode_output.
    let text = crate::maintenance::commands::execute_system_command(&choco_exe(), &["outdated", "-r", "--no-color"], 180)?.stdout;
    let mut packages = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Format choco -r : "packagename|currentversion|availableversion|ispinned"
        let parts: Vec<&str> = line.splitn(4, '|').collect();
        if parts.len() >= 3 {
            let pinned = parts.get(3).map(|v| *v == "true").unwrap_or(false);
            packages.push(ChocoPackage {
                name: parts[0].to_string(),
                current_version: parts[1].to_string(),
                available_version: parts[2].to_string(),
                pinned,
            });
        }
    }

    Ok(packages)
}

pub fn upgrade_chocolatey_all(excluded: Vec<String>) -> Result<ChocoUpgradeResult, NiTriTeError> {
    let mut args: Vec<String> = vec!["upgrade".into(), "all".into(), "-y".into(), "--no-color".into()];
    // Exclusions : choco supporte `--except="pkg1,pkg2"`. Sans ça, les paquets
    // exclus par l'utilisateur étaient quand même mis à jour. Les noms non-choco
    // (ids winget de la liste d'exclusion partagée) sont simplement ignorés.
    let cleaned: Vec<String> = excluded.into_iter().map(|s| s.replace(['"', ','], "")).filter(|s| !s.trim().is_empty()).collect();
    if !cleaned.is_empty() {
        args.push(format!("--except=\"{}\"", cleaned.join(",")));
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = crate::maintenance::commands::execute_system_command(&choco_exe(), &arg_refs, 60 * 60)?;
    let stdout = output.stdout.clone();
    // 3010/1641 = redemarrage requis : mises a jour bien appliquees.
    let success = output.success || output.exit_code == 3010 || output.exit_code == 1641;

    // Nombre de paquets mis à jour : choco termine par une ligne récapitulative
    // "Chocolatey upgraded 2/3 packages." — on en extrait N (fiable), plutôt que
    // de compter les lignes "upgraded"/"successful" qui sur-comptaient (la ligne
    // récap + une ligne par paquet, et "0/3" comptait comme 1).
    let upgraded = stdout
        .lines()
        .find_map(|l| {
            let ll = l.to_lowercase();
            if !ll.contains('/') {
                return None;
            }
            ll.split_once("upgraded ")
                .and_then(|(_, rest)| rest.split('/').next())
                .and_then(|n| n.trim().parse::<u32>().ok())
        })
        .unwrap_or_else(|| {
            // Repli si le format récap change : compter les lignes "successful".
            stdout.lines().filter(|l| l.to_lowercase().contains("successful")).count() as u32
        });

    let message = if success {
        format!("{} paquet(s) mis à jour", upgraded)
    } else {
        let detail = output.stderr.lines().chain(output.stdout.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("inconnue").to_string();
        format!("Erreur (code {}) : {}", output.exit_code, detail)
    };

    Ok(ChocoUpgradeResult {
        success,
        upgraded_count: upgraded,
        message,
    })
}

/// Installe Chocolatey lui-meme via le script officiel (idempotent : ne fait
/// rien si deja present). Necessite les droits admin (deja garantis par le
/// contexte d'installation d'apps).
pub fn bootstrap_chocolatey() -> Result<(), NiTriTeError> {
    if check_chocolatey() {
        return Ok(());
    }
    // Plus de `iex` d'un script téléchargé : il est enregistré, sa signature Authenticode (Chocolatey Software, Inc)
    // est vérifiée, puis seulement exécuté depuis un dossier réservé aux administrateurs.
    let ps = "$ErrorActionPreference='Stop'; \
        Set-ExecutionPolicy Bypass -Scope Process -Force; \
        [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol -bor 3072; \
        $d = Join-Path $env:ProgramData ('NiTriTe-choco-' + [guid]::NewGuid().ToString('N')); \
        New-Item -ItemType Directory -Path $d | Out-Null; \
        $acl = New-Object System.Security.AccessControl.DirectorySecurity; $acl.SetAccessRuleProtection($true, $false); \
        foreach ($sid in 'S-1-5-18','S-1-5-32-544') { $acl.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule((New-Object System.Security.Principal.SecurityIdentifier($sid)), 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow'))) }; \
        Set-Acl -LiteralPath $d -AclObject $acl; \
        $f = Join-Path $d 'install.ps1'; \
        try { \
          Invoke-WebRequest -UseBasicParsing 'https://community.chocolatey.org/install.ps1' -OutFile $f; \
          $sig = Get-AuthenticodeSignature -LiteralPath $f; \
          if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'Chocolatey Software, Inc') { throw 'Signature du script Chocolatey invalide : installation refusée' }; \
          & $f \
        } finally { Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue }";
    let output = crate::maintenance::commands::execute_system_command("powershell", &["-NoProfile", "-NonInteractive", "-Command", ps], 600)?;
    if !output.success || !check_chocolatey() {
        // stderr decode par decode_output (messages PowerShell FR accentues).
        let stderr = output.stderr;
        return Err(NiTriTeError::System(format!("Installation de Chocolatey echouee: {}", stderr.lines().next().unwrap_or("inconnue"))));
    }
    Ok(())
}

/// Recherche un id Chocolatey par nom quand programs.json n'en fournit pas.
/// `choco search` interroge le depot communautaire (des milliers de paquets,
/// bien plus large que winget pour les outils niche/portables).
fn normalize_pkg_name(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// Cherche un id exact d'abord (rapide, precis quand le nom correspond deja a
/// l'id chocolatey), puis une recherche floue avec correspondance normalisee
/// (espaces/casse ignores) : les ids chocolatey n'ont jamais d'espace
/// ("googlechrome" pour "Google Chrome"), donc `--exact` seul rate presque
/// tout. Ne retourne un match flou QUE si le nom normalise correspond
/// exactement a un id — jamais le "premier resultat" au hasard, qui
/// installerait le mauvais logiciel (`choco search chrome` retourne aussi
/// "1password-chrome", "adblockpluschrome"...).
pub fn search_choco_id(name: &str) -> Option<String> {
    let run_search = |query: &str, exact: bool| -> Option<Vec<(String, String)>> {
        let mut args = vec!["search", query, "--limit-output", "--no-progress"];
        if exact { args.push("--exact"); }
        let output = crate::maintenance::commands::execute_system_command(&choco_exe(), &args, 90).ok()?;
        if !output.success { return None; }
        let text = output.stdout;
        Some(text.lines().filter_map(|l| {
            let mut parts = l.splitn(2, '|');
            let id = parts.next()?.trim().to_string();
            let ver = parts.next().unwrap_or("").trim().to_string();
            if id.is_empty() { None } else { Some((id, ver)) }
        }).collect())
    };

    let normalized_query = normalize_pkg_name(name);

    if let Some(results) = run_search(name, true) {
        if let Some((id, _)) = results.into_iter().next() {
            return Some(id);
        }
    }
    // Convention Chocolatey : l'id du paquet est le nom sans espaces/casse
    // ("googlechrome" pour "Google Chrome") — chercher directement avec le nom
    // normalise est bien plus fiable que le plein-texte flou ci-dessous.
    if !normalized_query.is_empty() {
        if let Some(results) = run_search(&normalized_query, true) {
            if let Some((id, _)) = results.into_iter().next() {
                return Some(id);
            }
        }
    }

    let results = run_search(name, false)?;
    results.into_iter().find(|(id, _)| normalize_pkg_name(id) == normalized_query).map(|(id, _)| id)
}

/// Installe un paquet via Chocolatey, en streamant la sortie comme winget.
pub fn install_via_chocolatey(package_id: &str, window: &tauri::Window) -> Result<InstallResult, NiTriTeError> {
    let mut child = Command::new(choco_exe())
        .args(["install", package_id, "-y", "--no-progress", "--no-color"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let ll = line.to_lowercase();
            let level = if ll.contains("error") || ll.contains("erreur") || ll.contains("failed") {
                "error"
            } else if ll.contains("successfully installed") || ll.contains("already installed") {
                "success"
            } else {
                "info"
            };
            let _ = window.emit("install-log", serde_json::json!({
                "app_id": package_id,
                "line": line,
                "level": level,
            }));
        }
    }

    let status = crate::installer::winget::wait_with_watchdog(child, std::time::Duration::from_secs(30 * 60))?;
    // 3010/1641 : installe, redemarrage requis.
    let ok = status.success() || matches!(status.code(), Some(3010 | 1641));
    Ok(InstallResult {
        success: ok,
        app_id: package_id.to_string(),
        message: if ok { "Installation reussie (Chocolatey)".into() } else { format!("Code: {}", status.code().unwrap_or(-1)) },
    })
}
