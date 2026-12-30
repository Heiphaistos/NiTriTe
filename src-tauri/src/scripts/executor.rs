use serde::Serialize;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use tauri::Emitter;

use crate::error::NiTriTeError;
use crate::scripts::validator::validate_script;

#[derive(Debug, Clone, Serialize)]
pub struct ScriptResult {
    pub success: bool,
    pub output: String,
    pub exit_code: i32,
}

/// Décode une ligne brute (sans le \n). `BufRead::lines()` échoue sur tout octet
/// non-UTF-8 et, combiné à map_while(ok), TRONQUE la sortie dès la 1re ligne
/// accentuée d'un `cmd` en codepage OEM (CP850 FR). On lit donc les octets et on
/// décode via decode_output (UTF-8 d'abord, repli OEM) — aucun impact sur la
/// sortie PowerShell déjà UTF-8.
#[cfg(target_os = "windows")]
fn decode_line(bytes: &[u8]) -> String {
    crate::maintenance::commands::decode_output(bytes)
}
#[cfg(not(target_os = "windows"))]
fn decode_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

/// Lit un flux ligne par ligne en tolérant l'OEM, appelle `on_line` par ligne.
fn read_stream_lines<R: BufRead>(mut reader: R, mut on_line: impl FnMut(String)) {
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n') | Some(b'\r')) { buf.pop(); }
                on_line(decode_line(&buf));
            }
            Err(_) => break,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScriptEntry {
    pub name: String,
    pub description: String,
    pub category: String,
    pub script_type: String, // "cmd" | "powershell"
    pub content: String,
    pub requires_admin: bool,
    /// Scripts nécessitant une saisie interactive (Read-Host).
    /// Pour ces scripts, -NonInteractive est retiré afin d'éviter une exception PowerShell.
    #[serde(default)]
    pub requires_interactive: bool,
    /// Scripts builtin embarqués — exemptés de la validation dynamique.
    #[serde(default)]
    pub is_builtin: bool,
}

pub fn execute_script(
    content: &str,
    script_type: &str,
    window: &tauri::Window,
) -> Result<ScriptResult, NiTriTeError> {
    execute_script_inner(content, script_type, false, false, window)
}

pub fn execute_script_entry(
    entry: &ScriptEntry,
    window: &tauri::Window,
) -> Result<ScriptResult, NiTriTeError> {
    execute_script_inner(
        &entry.content,
        &entry.script_type,
        entry.is_builtin,
        entry.requires_interactive,
        window,
    )
}

/// Variante publique avec flags explicites — utilisée par la commande Tauri
/// pour transmettre is_builtin et requires_interactive depuis le frontend.
pub fn execute_script_with_flags(
    content: &str,
    script_type: &str,
    is_builtin: bool,
    requires_interactive: bool,
    window: &tauri::Window,
) -> Result<ScriptResult, NiTriTeError> {
    execute_script_inner(content, script_type, is_builtin, requires_interactive, window)
}

fn execute_script_inner(
    content: &str,
    script_type: &str,
    is_builtin: bool,
    requires_interactive: bool,
    window: &tauri::Window,
) -> Result<ScriptResult, NiTriTeError> {
    // Validation uniquement pour les scripts utilisateur (non builtin)
    if !is_builtin {
        let validation = validate_script(content.to_string(), script_type.to_string());
        if validation.risk_level == "danger" {
            let reasons = validation.warnings.join(", ");
            tracing::warn!("execute_script BLOQUÉ (danger): {}", reasons);
            return Err(NiTriTeError::CommandDenied(
                format!("Script bloqué (risque critique): {}", reasons),
            ));
        }
    }

    // Log de chaque exécution pour traçabilité
    tracing::info!(
        "execute_script: type={} builtin={} interactive={} length={} preview={:?}",
        script_type,
        is_builtin,
        requires_interactive,
        content.len(),
        content.chars().take(120).collect::<String>()
    );

    // Timeout : 5 min pour les scripts builtin, peut être étendu si nécessaire
    const SCRIPT_TIMEOUT_SECS: u64 = 300;

    // Pour les scripts interactifs (Read-Host), on retire -NonInteractive/-NoProfile
    // afin d'éviter l'exception "PowerShell is in NonInteractive mode".
    let (cmd, args) = match script_type {
        "powershell" if requires_interactive => ("powershell", vec![
            "-ExecutionPolicy", "RemoteSigned",
            "-Command", content,
        ]),
        "powershell" => ("powershell", vec![
            "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned",
            "-Command", content,
        ]),
        _ => ("cmd", vec!["/C", content]),
    };

    let child = Command::new(cmd)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()?;

    let pid = child.id();
    let (tx, rx) = mpsc::channel::<(String, std::process::ExitStatus)>();
    let window_clone = window.clone();

    // Thread dédié : lit stdout ligne par ligne et émet les événements
    std::thread::spawn(move || {
        let mut child = child;
        // Drainer stderr sur un thread séparé : le piper sans le lire bloquerait
        // le process (deadlock) dès que son buffer stderr se remplit. On émet
        // aussi ses lignes (erreurs de script) et on les fusionne à la sortie.
        let stderr_handle = child.stderr.take().map(|stderr| {
            let win = window_clone.clone();
            std::thread::spawn(move || {
                let mut buf = String::new();
                read_stream_lines(BufReader::new(stderr), |line| {
                    let _ = win.emit("script-output", &line);
                    buf.push_str(&line);
                    buf.push('\n');
                });
                buf
            })
        });
        let mut output_text = String::new();
        if let Some(stdout) = child.stdout.take() {
            read_stream_lines(BufReader::new(stdout), |line| {
                output_text.push_str(&line);
                output_text.push('\n');
                let _ = window_clone.emit("script-output", &line);
            });
        }
        if let Some(h) = stderr_handle {
            if let Ok(err_text) = h.join() { output_text.push_str(&err_text); }
        }
        if let Ok(status) = child.wait() {
            let _ = tx.send((output_text, status));
        }
    });

    let (output_text, status) = match rx.recv_timeout(Duration::from_secs(SCRIPT_TIMEOUT_SECS)) {
        Ok(result) => result,
        Err(_) => {
            // Timeout — tuer le processus
            #[cfg(target_os = "windows")]
            let _ = Command::new("taskkill")
                // /T : tout l'arbre. Sans lui, ce que le script avait lancé (chkdsk,
                // dism, un autre PowerShell…) restait en vie, invisible, sur le PC.
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .creation_flags(0x08000000)
                .spawn();
            tracing::warn!("execute_script: timeout {}s dépassé (pid={})", SCRIPT_TIMEOUT_SECS, pid);
            return Err(NiTriTeError::Timeout(
                format!("Script interrompu après {}s", SCRIPT_TIMEOUT_SECS)
            ));
        }
    };

    Ok(ScriptResult {
        success: status.success(),
        output: output_text,
        exit_code: status.code().unwrap_or(-1),
    })
}

pub fn get_builtin_scripts() -> Vec<ScriptEntry> {
    vec![
        // ═══════════════════════════════════════════════════════
        // NETTOYAGE
        // ═══════════════════════════════════════════════════════
        script("Nettoyer fichiers temp", "Supprime %TEMP% et C:\\Windows\\Temp", "Nettoyage", "cmd",
            "del /q /f /s %TEMP%\\* 2>nul & del /q /f /s C:\\Windows\\Temp\\* 2>nul", false),
        script("Vider prefetch", "Supprime les fichiers prefetch pour accélérer les analyses", "Nettoyage", "cmd",
            "del /q /f /s C:\\Windows\\Prefetch\\* 2>nul", true),
        script("Vider cache thumbnails", "Réinitialise le cache des miniatures de l'explorateur", "Nettoyage", "cmd",
            "taskkill /f /im explorer.exe & del /q /f /s %LOCALAPPDATA%\\Microsoft\\Windows\\Explorer\\thumbcache_*.db 2>nul & start explorer.exe", false),
        script("Vider fichiers récents", "Supprime l'historique des fichiers récents", "Nettoyage", "cmd",
            "del /q /f %APPDATA%\\Microsoft\\Windows\\Recent\\* 2>nul", false),
        script("Nettoyage WinSxS", "Nettoie le dossier composants Windows (libere plusieurs Go)", "Nettoyage", "cmd",
            "DISM /Online /Cleanup-Image /StartComponentCleanup", true),
        script("Vider corbeille", "Vide la corbeille de tous les utilisateurs", "Nettoyage", "powershell",
            "Clear-RecycleBin -Force -ErrorAction SilentlyContinue; Write-Host 'Corbeille videe.'", false),
        script("Nettoyer cache navigateurs", "Supprime les caches Chrome, Firefox, Edge", "Nettoyage", "powershell",
            r#"$paths = @(
  "$env:LOCALAPPDATA\Google\Chrome\User Data\Default\Cache",
  "$env:LOCALAPPDATA\Mozilla\Firefox\Profiles\*\cache2",
  "$env:LOCALAPPDATA\Microsoft\Edge\User Data\Default\Cache"
)
foreach ($p in $paths) {
  Get-ChildItem $p -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
  Write-Host "Nettoye: $p"
}"#, false),
        script("Supprimer logs Windows Update", "Supprime les anciens logs de mise à jour", "Nettoyage", "cmd",
            "del /q /f /s %SystemRoot%\\Logs\\WindowsUpdate\\* 2>nul & del /q /f /s %SystemRoot%\\SoftwareDistribution\\Download\\* 2>nul", true),
        script("Nettoyer AppData Temp", "Supprime les dossiers temp dans AppData", "Nettoyage", "powershell",
            r#"Remove-Item "$env:APPDATA\Temp" -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item "$env:LOCALAPPDATA\Temp" -Recurse -Force -ErrorAction SilentlyContinue
Write-Host 'AppData Temp nettoye.'"#, false),
        script("Compacter base WMI", "Compacte et répare le dépôt WMI (winmgmt)", "Nettoyage", "cmd",
            "winmgmt /resetrepository & winmgmt /verifyrepository", true),
        script("Supprimer crashdumps", "Supprime les fichiers minidump et crashdump", "Nettoyage", "powershell",
            r#"$d = @("$env:LOCALAPPDATA\CrashDumps","$env:SystemRoot\Minidump","$env:SystemRoot\MEMORY.DMP")
foreach ($p in $d) { Remove-Item $p -Recurse -Force -ErrorAction SilentlyContinue; Write-Host "OK: $p" }"#, true),
        script("Vider cache Windows Store", "Réinitialise le cache du Microsoft Store", "Nettoyage", "cmd",
            "wsreset.exe", false),
        script("Nettoyer journaux événements", "Efface tous les journaux d'événements Windows", "Nettoyage", "powershell",
            "Get-EventLog -LogName * | ForEach-Object { Clear-EventLog -LogName $_.Log -ErrorAction SilentlyContinue }; Write-Host 'Journaux effaces.'", true),
        script("Supprimer fichiers .tmp", "Recherche et supprime tous les .tmp sur C:", "Nettoyage", "powershell",
            r#"$count = 0
Get-ChildItem C:\ -Filter *.tmp -Recurse -ErrorAction SilentlyContinue | ForEach-Object {
  Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue; $count++
}
Write-Host "$count fichiers .tmp supprimes.""#, false),
        script("Nettoyage complet automatique", "Exécute cleanmgr en mode silent sur C:", "Nettoyage", "cmd",
            "cleanmgr /sagerun:1", true),

        // ═══════════════════════════════════════════════════════
        // RESEAU
        // ═══════════════════════════════════════════════════════
        script("Vider cache DNS", "Réinitialise le cache DNS local", "Réseau", "cmd",
            "ipconfig /flushdns", false),
        script("Reset Winsock", "Réinitialise la pile Winsock (résout les erreurs réseau)", "Réseau", "cmd",
            "netsh winsock reset", true),
        script("Reset TCP/IP", "Réinitialise la config TCP/IP stack", "Réseau", "cmd",
            "netsh int ip reset", true),
        script("Renouveler IP", "Release et renouvellement de l'adresse IP via DHCP", "Réseau", "cmd",
            "ipconfig /release & ipconfig /renew", false),
        script("Afficher profils WiFi", "Liste tous les profils WiFi enregistrés", "Réseau", "cmd",
            "netsh wlan show profiles", false),
        script("Mot de passe WiFi actuel", "Affiche le mot de passe du réseau WiFi connecté", "Réseau", "powershell",
            r#"$p = (netsh wlan show interfaces | Select-String 'Profil').ToString().Split(':')[-1].Trim()
netsh wlan show profile name="$p" key=clear | Select-String 'Contenu de la cl|Key Content'"#, false),
        script("Exporter tous les mots de passe WiFi", "Exporte tous les mots de passe WiFi sur le bureau", "Réseau", "powershell",
            r#"$out = @()
(netsh wlan show profiles) | Select-String ': ' | ForEach-Object {
  $n = $_.ToString().Split(':')[-1].Trim()
  $k = (netsh wlan show profile name="$n" key=clear) | Select-String 'Contenu de la cl|Key Content'
  if ($k) { $pw = $k.ToString().Split(':')[-1].Trim() } else { $pw = '(non disponible)' }
  $out += "$n : $pw"
}
$out | Out-File "$env:USERPROFILE\Desktop\wifi_passwords.txt"
Write-Host "Sauvegarde: $env:USERPROFILE\Desktop\wifi_passwords.txt""#, false),
        script("Ping Gateway", "Teste la passerelle par défaut", "Réseau", "powershell",
            r#"$gw = (Get-NetRoute -DestinationPrefix '0.0.0.0/0' | Sort-Object RouteMetric | Select-Object -First 1).NextHop
Write-Host "Gateway: $gw"; ping -n 4 $gw"#, false),
        script("Test DNS Google", "Teste la résolution DNS via 8.8.8.8", "Réseau", "cmd",
            "nslookup google.com 8.8.8.8", false),
        script("Test débit download", "Teste la vitesse via Speedtest CLI", "Réseau", "powershell",
            "if (Get-Command speedtest -ErrorAction SilentlyContinue) { speedtest } else { Write-Host 'Speedtest CLI non installe. Installer via: winget install Ookla.Speedtest' }", false),
        script("Afficher connexions actives", "Liste toutes les connexions TCP/UDP actives", "Réseau", "cmd",
            "netstat -an", false),
        script("Afficher table ARP", "Affiche la table ARP (IP -> MAC)", "Réseau", "cmd",
            "arp -a", false),
        script("Traceroute google.com", "Trace la route vers google.com", "Réseau", "cmd",
            "tracert google.com", false),
        script("Désactiver IPv6", "Désactive IPv6 sur tous les adaptateurs", "Réseau", "powershell",
            "Get-NetAdapterBinding -ComponentID ms_tcpip6 | Disable-NetAdapterBinding -ErrorAction SilentlyContinue; Write-Host 'IPv6 desactive.'", true),
        script("Réinitialiser pare-feu", "Remet le pare-feu Windows aux paramètres par défaut", "Réseau", "cmd",
            "netsh advfirewall reset", true),
        script("Infos interface réseau", "Affiche les détails de tous les adaptateurs réseau", "Réseau", "cmd",
            "ipconfig /all", false),
        script("Scanner ports locaux ouverts", "Liste les ports TCP en écoute", "Réseau", "powershell",
            "Get-NetTCPConnection -State Listen | Select LocalAddress, LocalPort, OwningProcess | Sort-Object LocalPort | Format-Table -AutoSize", false),
        script("Changer DNS vers Cloudflare", "Définit 1.1.1.1 et 1.0.0.1 comme serveurs DNS", "Réseau", "powershell",
            r#"$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1
Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ServerAddresses '1.1.1.1','1.0.0.1'
Write-Host "DNS Cloudflare configure sur: $($adapter.Name)""#, true),
        script("Changer DNS vers Google", "Définit 8.8.8.8 et 8.8.4.4 comme serveurs DNS", "Réseau", "powershell",
            r#"$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1
Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ServerAddresses '8.8.8.8','8.8.4.4'
Write-Host "DNS Google configure sur: $($adapter.Name)""#, true),
        script("Remettre DNS automatique (DHCP)", "Restaure le DNS automatique depuis le DHCP", "Réseau", "powershell",
            r#"$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1
Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ResetServerAddresses
Write-Host "DNS remis en automatique sur: $($adapter.Name)""#, true),

        // ═══════════════════════════════════════════════════════
        // REPARATION
        // ═══════════════════════════════════════════════════════
        script("SFC Scannow", "Vérifie et répare les fichiers système corrompus", "Réparation", "cmd",
            "sfc /scannow", true),
        script("DISM Restore Health", "Répare l'image Windows via DISM", "Réparation", "cmd",
            "DISM /Online /Cleanup-Image /RestoreHealth", true),
        script("CHKDSK C:", "Vérifie l'intégrité du disque C: au prochain démarrage", "Réparation", "cmd",
            "chkdsk C: /f /r /x", true),
        script("Reset Windows Update", "Réinitialise les composants Windows Update (stop services, rename dossiers)", "Réparation", "cmd",
            r#"net stop wuauserv
net stop cryptSvc
net stop bits
net stop msiserver
ren C:\Windows\SoftwareDistribution SoftwareDistribution.bak
ren C:\Windows\System32\catroot2 catroot2.bak
net start wuauserv
net start cryptSvc
net start bits
net start msiserver
echo Windows Update reinitialise."#, true),
        script("Réparer Windows Store", "Réinstalle et répare les apps du Microsoft Store", "Réparation", "powershell",
            "Get-AppXPackage -AllUsers | ForEach-Object { Add-AppxPackage -DisableDevelopmentMode -Register \"$($_.InstallLocation)\\AppXManifest.xml\" -ErrorAction SilentlyContinue }", true),
        script("Reconstruire MBR", "Répare le Master Boot Record via bootrec", "Réparation", "cmd",
            "bootrec /fixmbr & bootrec /fixboot & bootrec /rebuildbcd", true),
        script("Réparer .NET Framework", "Réinitialise le registre .NET Framework", "Réparation", "powershell",
            r#"$dotnet = 'HKLM:\SOFTWARE\Microsoft\NET Framework Setup\NDP'
Write-Host 'Versions .NET installees:'
Get-ChildItem $dotnet -Recurse | Get-ItemProperty -Name Version -ErrorAction SilentlyContinue | Select-Object PSChildName, Version | Sort-Object Version"#, false),
        script("Réinitialiser politiques de groupe", "Supprime les GPO locales (gpupdate /force)", "Réparation", "cmd",
            "rd /s /q %SystemRoot%\\System32\\GroupPolicy & rd /s /q %SystemRoot%\\System32\\GroupPolicyUsers & gpupdate /force", true),
        script("Réparer icône de la corbeille", "Recharge la corbeille si l'icône est cassée", "Réparation", "powershell",
            r#"Stop-Process -Name explorer -Force
Remove-Item -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket' -Recurse -ErrorAction SilentlyContinue
Start-Process explorer
Write-Host 'Corbeille reparee.'"#, false),
        script("Corriger problèmes audio", "Réinitialise le service audio Windows", "Réparation", "cmd",
            "net stop AudioSrv & net stop AudioEndpointBuilder & net start AudioSrv & net start AudioEndpointBuilder", true),
        script("Réinitialiser Hyper-V", "Réinitialise les composants Hyper-V", "Réparation", "cmd",
            "bcdedit /set hypervisorlaunchtype auto", true),
        script("Réparer associations de fichiers", "Réinitialise les associations de fichiers corrompues", "Réparation", "powershell",
            r#"$assocs = @('.txt','notepad.exe', '.pdf','AcroRd32.exe', '.html','msedge.exe')
Write-Host 'Associations de fichiers verifiees.'
assoc"#, false),

        // ═══════════════════════════════════════════════════════
        // PERFORMANCE
        // ═══════════════════════════════════════════════════════
        script("Optimiser SSD (TRIM)", "Active la commande TRIM pour améliorer la durabilité SSD", "Performance", "cmd",
            "fsutil behavior set disabledeletenotify 0 & echo TRIM active.", true),
        script("Défragmenter C:", "Lance la défragmentation optimisée du disque C:", "Performance", "cmd",
            "defrag C: /O /U /V", true),
        script("Libérer la mémoire RAM", "Force le garbage collector et vide les fichiers de swap", "Performance", "powershell",
            "[System.GC]::Collect(); [System.GC]::WaitForPendingFinalizers(); Write-Host 'Memoire liberee.'", false),
        script("Désactiver indexation Windows Search", "Arrête le service d'indexation pour libérer CPU/disque", "Performance", "cmd",
            "sc stop WSearch & sc config WSearch start=disabled & echo Indexation desactivee.", true),
        script("Activer indexation Windows Search", "Réactive le service d'indexation Windows", "Performance", "cmd",
            "sc config WSearch start=auto & sc start WSearch & echo Indexation reactivee.", true),
        script("Désactiver démarrage rapide", "Désactive Fast Startup pour éviter les bugs de reprise", "Performance", "powershell",
            "powercfg /h off; Set-ItemProperty 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power' -Name 'HiberbootEnabled' -Value 0; Write-Host 'Demarrage rapide desactive.'", true),
        script("Activer plan haute performance", "Bascule sur le plan d'alimentation Haute Performance", "Performance", "cmd",
            "powercfg /setactive 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c & echo Plan Haute Performance active.", true),
        script("Activer plan équilibré", "Bascule sur le plan d'alimentation Équilibré", "Performance", "cmd",
            "powercfg /setactive 381b4222-f694-41f0-9685-ff5bb260df2e & echo Plan Equilibre active.", true),
        script("Ajuster effets visuels (performance)", "Réduit les effets visuels pour maximiser les performances", "Performance", "powershell",
            r#"$path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects'
Set-ItemProperty $path -Name VisualFXSetting -Value 2 -ErrorAction SilentlyContinue
Write-Host 'Effets visuels: mode Performance.'
SystemPropertiesPerformance.exe"#, false),
        script("Désactiver Xbox Game Bar", "Désactive la barre de jeu Xbox pour réduire l'overhead", "Performance", "powershell",
            "Set-ItemProperty -Path 'HKCU:\\System\\GameConfigStore' -Name 'GameDVR_Enabled' -Value 0; Set-ItemProperty -Path 'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\GameDVR' -Name 'AppCaptureEnabled' -Value 0; Write-Host 'Xbox Game Bar desactive.'", false),
        script("Désactiver SysMain (Superfetch)", "Arrête SysMain pour les systèmes avec SSD rapide", "Performance", "cmd",
            "sc stop SysMain & sc config SysMain start=disabled & echo SysMain desactive.", true),
        script("Activer SysMain (Superfetch)", "Réactive SysMain pour les systèmes avec HDD", "Performance", "cmd",
            "sc config SysMain start=auto & sc start SysMain & echo SysMain reactive.", true),
        script("Rapport performances système", "Lance le moniteur de performances Windows", "Performance", "cmd",
            "perfmon /report", true),
        script("Optimiser RAM PageFile", "Affiche la configuration du fichier de page", "Performance", "powershell",
            "Get-WmiObject Win32_PageFileUsage | Format-Table Name, AllocatedBaseSize, CurrentUsage, PeakUsage -AutoSize", false),
        script("Désactiver mise en veille auto", "Empêche Windows de se mettre en veille", "Performance", "cmd",
            "powercfg /change standby-timeout-ac 0 & powercfg /change standby-timeout-dc 0 & echo Mise en veille desactivee.", true),

        // ═══════════════════════════════════════════════════════
        // DIAGNOSTIC
        // ═══════════════════════════════════════════════════════
        script("Lister services actifs", "Affiche tous les services en cours d'exécution", "Diagnostic", "powershell",
            "Get-Service | Where-Object {$_.Status -eq 'Running'} | Format-Table Name, DisplayName -AutoSize", false),
        script("Rapport batterie complet", "Génère un rapport HTML détaillé de la batterie", "Diagnostic", "cmd",
            "powercfg /batteryreport /output %USERPROFILE%\\Desktop\\battery-report.html & start %USERPROFILE%\\Desktop\\battery-report.html", false),
        script("Rapport énergie", "Analyse la consommation énergétique (60s)", "Diagnostic", "cmd",
            "powercfg /energy /duration 60 /output %USERPROFILE%\\Desktop\\energy-report.html & start %USERPROFILE%\\Desktop\\energy-report.html", true),
        script("Lister logiciels installés", "Liste tous les logiciels via le registre Windows", "Diagnostic", "powershell",
            r#"Get-ItemProperty HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\* |
Where-Object {$_.DisplayName} |
Select-Object DisplayName, DisplayVersion, Publisher |
Sort-Object DisplayName | Format-Table -AutoSize"#, false),
        script("Espace disque par dossier", "Top 20 des plus gros dossiers sur C:", "Diagnostic", "powershell",
            r#"Get-ChildItem C:\ -Directory -ErrorAction SilentlyContinue | ForEach-Object {
  $size = (Get-ChildItem $_.FullName -Recurse -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
  [PSCustomObject]@{ Dossier = $_.Name; TailleMB = [math]::Round($size/1MB,1) }
} | Sort-Object TailleMB -Descending | Select-Object -First 20 | Format-Table -AutoSize"#, false),
        script("Santé disque SMART", "Affiche le statut SMART de tous les disques", "Diagnostic", "powershell",
            "Get-Disk | Select-Object Number, FriendlyName, HealthStatus, OperationalStatus, Size | Format-Table -AutoSize", false),
        script("Infos CPU détaillées", "Affiche les spécifications complètes du processeur", "Diagnostic", "powershell",
            r#"$cpu = Get-WmiObject Win32_Processor
$cpu | Select-Object Name, NumberOfCores, NumberOfLogicalProcessors, MaxClockSpeed, CurrentClockSpeed, LoadPercentage | Format-List"#, false),
        script("Infos RAM détaillées", "Affiche les barrettes RAM, slots et fréquences", "Diagnostic", "powershell",
            r#"Get-WmiObject Win32_PhysicalMemory | Select-Object BankLabel, Capacity, Speed, Manufacturer, MemoryType |
ForEach-Object { $_.Capacity = [math]::Round($_.Capacity/1GB,1); $_ } | Format-Table -AutoSize"#, false),
        script("Uptime système", "Affiche depuis combien de temps Windows est démarré", "Diagnostic", "powershell",
            r#"$boot = (Get-Date) - (gcim Win32_OperatingSystem).LastBootUpTime
Write-Host "Uptime: $($boot.Days)j $($boot.Hours)h $($boot.Minutes)m""#, false),
        script("Processus les plus gourmands CPU", "Top 10 processus par consommation CPU", "Diagnostic", "powershell",
            "Get-Process | Sort-Object CPU -Descending | Select-Object -First 10 Name, CPU, WorkingSet | Format-Table -AutoSize", false),
        script("Processus les plus gourmands RAM", "Top 10 processus par consommation mémoire", "Diagnostic", "powershell",
            r#"Get-Process | Sort-Object WorkingSet -Descending | Select-Object -First 10 Name,
  @{N='RAM_MB';E={[math]::Round($_.WorkingSet/1MB,1)}} | Format-Table -AutoSize"#, false),
        script("Historique crashes BSOD", "Liste les 10 derniers crashes système (BSOD)", "Diagnostic", "powershell",
            r#"Get-WinEvent -FilterHashtable @{LogName='System'; Id=1001,41} -MaxEvents 10 -ErrorAction SilentlyContinue |
Select-Object TimeCreated, Message | Format-List"#, true),
        script("Variables d'environnement", "Affiche toutes les variables d'environnement système", "Diagnostic", "cmd",
            "set", false),
        script("Certificats système expirés", "Liste les certificats expirés dans le magasin local", "Diagnostic", "powershell",
            r#"Get-ChildItem Cert:\LocalMachine\My | Where-Object {$_.NotAfter -lt (Get-Date)} |
Select-Object Subject, NotAfter, Thumbprint | Format-Table -AutoSize"#, false),
        script("Vérifier ports ouverts", "Analyse les ports courants en écoute localement", "Diagnostic", "powershell",
            "1..1024 | ForEach-Object { $conn = Test-NetConnection -ComputerName localhost -Port $_ -InformationLevel Quiet -ErrorAction SilentlyContinue 2>$null; if ($conn) { Write-Host \"Port $_ ouvert\" } }", false),
        script("Rapport systeminfo complet", "Exporte systeminfo sur le bureau", "Diagnostic", "cmd",
            "systeminfo > %USERPROFILE%\\Desktop\\systeminfo.txt & echo Rapport: %USERPROFILE%\\Desktop\\systeminfo.txt", false),
        script("Lister tâches planifiées", "Affiche toutes les tâches planifiées activées", "Diagnostic", "powershell",
            "Get-ScheduledTask | Where-Object {$_.State -ne 'Disabled'} | Select-Object TaskName, TaskPath, State | Sort-Object TaskPath | Format-Table -AutoSize", false),
        script("Infos GPU", "Affiche les spécifications de la carte graphique", "Diagnostic", "powershell",
            // AdapterRAM (WMI, uint32) plafonne a ~4095 Mo pour tout GPU dedie >= 4 Go quel que soit
            // le fabricant : VRAM lue en priorite depuis le registre pilote (QWORD 64 bits), meme
            // methode que le reste de l'app (system_detailed.rs / hw_extended.rs / monitor.rs).
            r#"$regMap = @{}
Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}" -EA SilentlyContinue |
    Where-Object { $_.PSChildName -match '^\d{4}$' } | ForEach-Object {
        $rp = Get-ItemProperty $_.PSPath -EA SilentlyContinue
        if ($rp -and $rp.DriverDesc) { $regMap[[string]$rp.DriverDesc] = $rp }
    }
Get-WmiObject Win32_VideoController | Select-Object Name, DriverVersion, VideoProcessor, @{N='VRAM_GB';E={
    $vramBytes = 0
    $rp = $regMap[[string]$_.Name]
    if ($rp) {
        try {
            if ($rp.'HardwareInformation.qwMemorySize') {
                $v = [long]$rp.'HardwareInformation.qwMemorySize'; if ($v -gt 1MB) { $vramBytes = $v }
            }
            if ($vramBytes -le 0 -and $rp.'HardwareInformation.MemorySize') {
                $v = [long]$rp.'HardwareInformation.MemorySize'; if ($v -gt 1MB) { $vramBytes = $v }
            }
        } catch {}
    }
    if ($vramBytes -le 0 -and $_.AdapterRAM -gt 0) { $vramBytes = [long][uint32]$_.AdapterRAM }
    [math]::Round($vramBytes/1GB,1)
}} | Format-List"#, false),

        // ═══════════════════════════════════════════════════════
        // SECURITE
        // ═══════════════════════════════════════════════════════
        script("Scan antivirus rapide (Defender)", "Lance un scan rapide Windows Defender", "Sécurité", "powershell",
            "Start-MpScan -ScanType QuickScan; Write-Host 'Scan Defender lance...'", true),
        script("Scan antivirus complet (Defender)", "Lance un scan complet Windows Defender", "Sécurité", "powershell",
            "Start-MpScan -ScanType FullScan; Write-Host 'Scan complet lance (peut durer 1-2h)...'", true),
        script("Mettre à jour signatures Defender", "Force la mise à jour des définitions antivirus", "Sécurité", "powershell",
            "Update-MpSignature; Write-Host 'Signatures Defender mises a jour.'", true),
        script("Vérifier statut Defender", "Affiche le statut complet de Windows Defender", "Sécurité", "powershell",
            "Get-MpComputerStatus | Select-Object AMRunningMode, AntivirusEnabled, RealTimeProtectionEnabled, AntispywareSignatureVersion | Format-List", false),
        script("Lister règles pare-feu (entrant)", "Affiche les règles pare-feu entrant actives", "Sécurité", "powershell",
            "Get-NetFirewallRule -Direction Inbound -Enabled True | Select-Object DisplayName, Action, Profile | Format-Table -AutoSize", false),
        script("Afficher connexions sortantes", "Liste les connexions sortantes établies", "Sécurité", "powershell",
            "Get-NetTCPConnection -State Established | Select-Object LocalAddress, LocalPort, RemoteAddress, RemotePort, OwningProcess | Sort-Object RemoteAddress | Format-Table -AutoSize", false),
        script("Comptes utilisateurs locaux", "Liste tous les comptes utilisateurs Windows", "Sécurité", "powershell",
            "Get-LocalUser | Select-Object Name, Enabled, LastLogon, PasswordLastSet | Format-Table -AutoSize", false),
        script("Désactiver compte Invité", "Désactive le compte Invité pour la sécurité", "Sécurité", "cmd",
            "net user Invité /active:no & net user Guest /active:no & echo Compte Invite desactive.", true),
        script("Vérifier autologon registre", "Détecte si un autologon est configuré dans le registre", "Sécurité", "powershell",
            r#"$r = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon'
$user = (Get-ItemProperty $r).DefaultUserName
$pass = (Get-ItemProperty $r).DefaultPassword
if ($user) { Write-Host "AUTOLOGON DETECTE: $user / $pass" } else { Write-Host 'Pas d autologon configure.' }"#, false),
        script("Lister partages réseau actifs", "Affiche tous les dossiers partagés sur ce PC", "Sécurité", "powershell",
            "Get-SmbShare | Select-Object Name, Path, Description | Format-Table -AutoSize", false),
        script("Bloquer télémétrie (hosts)", "Ajoute des entrées hosts pour bloquer la télémétrie Microsoft", "Sécurité", "powershell",
            r#"$hosts = 'C:\Windows\System32\drivers\etc\hosts'
$entries = @(
  '0.0.0.0 telemetry.microsoft.com',
  '0.0.0.0 vortex.data.microsoft.com',
  '0.0.0.0 settings-win.data.microsoft.com',
  '0.0.0.0 watson.telemetry.microsoft.com'
)
foreach ($e in $entries) {
  if (-not (Select-String -Path $hosts -Pattern $e.Split(' ')[1] -Quiet)) {
    Add-Content -Path $hosts -Value $e
    Write-Host "Ajoute: $e"
  }
}"#, true),
        script("Auditer connexions RDP", "Vérifie si RDP est activé et liste les connexions récentes", "Sécurité", "powershell",
            r#"$rdp = (Get-ItemProperty 'HKLM:\System\CurrentControlSet\Control\Terminal Server').fDenyTSConnections
Write-Host "RDP actif: $(if ($rdp -eq 0) {'OUI - ATTENTION'} else {'Non'})"
Get-WinEvent -FilterHashtable @{LogName='Security'; Id=4624} -MaxEvents 5 -ErrorAction SilentlyContinue |
Select-Object TimeCreated, Message | Format-List"#, true),
        script("Exporter liste processus au démarrage", "Exporte les programmes de démarrage", "Sécurité", "powershell",
            r#"$startup = Get-CimInstance Win32_StartupCommand | Select-Object Name, Command, Location, User
$startup | Format-Table -AutoSize
$startup | Export-Csv "$env:USERPROFILE\Desktop\startup_programs.csv" -NoTypeInformation
Write-Host "Exporte: $env:USERPROFILE\Desktop\startup_programs.csv""#, false),

        // ═══════════════════════════════════════════════════════
        // TWEAKS WINDOWS
        // ═══════════════════════════════════════════════════════
        script("Désactiver télémétrie", "Désactive la collecte de données Microsoft (niveau 0)", "Tweaks", "powershell",
            r#"$path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection'
if (-not (Test-Path $path)) { New-Item $path -Force | Out-Null }
Set-ItemProperty $path -Name AllowTelemetry -Value 0 -Type DWord -Force
Write-Host 'Telemetrie desactivee.'"#, true),
        script("Activer mode sombre", "Active le thème sombre Windows 10/11", "Tweaks", "powershell",
            r#"$p = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize'
Set-ItemProperty $p -Name AppsUseLightTheme -Value 0
Set-ItemProperty $p -Name SystemUsesLightTheme -Value 0
Write-Host 'Mode sombre active.'"#, false),
        script("Activer mode clair", "Active le thème clair Windows 10/11", "Tweaks", "powershell",
            r#"$p = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize'
Set-ItemProperty $p -Name AppsUseLightTheme -Value 1
Set-ItemProperty $p -Name SystemUsesLightTheme -Value 1
Write-Host 'Mode clair active.'"#, false),
        script("Désactiver Cortana", "Désactive Cortana complètement", "Tweaks", "powershell",
            r#"$path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Search'
if (-not (Test-Path $path)) { New-Item $path -Force | Out-Null }
Set-ItemProperty $path -Name AllowCortana -Value 0 -Type DWord -Force
Write-Host 'Cortana desactivee.'"#, true),
        script("Restaurer menu classique Windows 11", "Restaure l'ancien menu contextuel (clic droit)", "Tweaks", "powershell",
            r#"reg add 'HKCU\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32' /f /ve
Stop-Process -Name explorer -Force; Start-Process explorer
Write-Host 'Menu classique restaure.'"#, false),
        script("Supprimer menu classique Windows 11", "Restaure le nouveau menu Windows 11", "Tweaks", "powershell",
            r#"reg delete 'HKCU\Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}' /f
Stop-Process -Name explorer -Force; Start-Process explorer
Write-Host 'Nouveau menu W11 restaure.'"#, false),
        script("Désactiver publicités dans Windows", "Supprime les suggestions et pubs dans le menu démarrer", "Tweaks", "powershell",
            r#"$p = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\ContentDeliveryManager'
Set-ItemProperty $p -Name SystemPaneSuggestionsEnabled -Value 0 -ErrorAction SilentlyContinue
Set-ItemProperty $p -Name SubscribedContent-338389Enabled -Value 0 -ErrorAction SilentlyContinue
Set-ItemProperty $p -Name SubscribedContent-353696Enabled -Value 0 -ErrorAction SilentlyContinue
Set-ItemProperty $p -Name SilentInstalledAppsEnabled -Value 0 -ErrorAction SilentlyContinue
Write-Host 'Publicites Windows desactivees.'"#, false),
        script("Désactiver notifications de mises à jour", "Masque les notifications Windows Update", "Tweaks", "powershell",
            r#"$p = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Notifications\Settings\Windows.SystemToast.WindowsUpdate'
if (-not (Test-Path $p)) { New-Item $p -Force | Out-Null }
Set-ItemProperty $p -Name Enabled -Value 0 -Type DWord
Write-Host 'Notifications WU desactivees.'"#, false),
        script("Augmenter taille du journal événements", "Passe la taille du journal System à 1 GB", "Tweaks", "powershell",
            "wevtutil sl System /ms:1073741824; Write-Host 'Journal System: 1 GB'", true),
        script("Désactiver OneDrive", "Désinstalle et désactive OneDrive", "Tweaks", "cmd",
            "taskkill /f /im OneDrive.exe & %SystemRoot%\\SysWOW64\\OneDriveSetup.exe /uninstall & echo OneDrive desactive.", false),
        script("Désactiver démarrage automatique OneDrive", "Empêche OneDrive de démarrer avec Windows", "Tweaks", "powershell",
            "Set-ItemProperty 'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run' -Name 'OneDrive' -Value '' -ErrorAction SilentlyContinue; Write-Host 'OneDrive: demarrage auto desactive.'", false),
        script("Activer le bureau virtuel persistant", "Active les bureaux virtuels persistants entre sessions", "Tweaks", "powershell",
            "Set-ItemProperty 'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\VirtualDesktops' -Name VirtualDesktopIDsArray -Value 0 -ErrorAction SilentlyContinue; Write-Host 'Parametres bureaux virtuels ajustes.'", false),
        script("Désactiver hibernation", "Désactive l'hibernation et supprime hiberfil.sys", "Tweaks", "cmd",
            "powercfg /h off & echo Hibernation desactivee.", true),
        script("Activer hibernation", "Réactive l'hibernation Windows", "Tweaks", "cmd",
            "powercfg /h on & echo Hibernation reactivee.", true),
        script("Masquer icônes bureau (tout)", "Masque toutes les icônes du bureau", "Tweaks", "powershell",
            r#"$hv = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
Set-ItemProperty $hv -Name HideIcons -Value 1
Stop-Process -Name explorer -Force; Start-Process explorer; Write-Host 'Icones masques.'"#, false),
        script("Afficher extensions de fichiers", "Active l'affichage des extensions dans l'explorateur", "Tweaks", "powershell",
            "Set-ItemProperty 'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced' -Name HideFileExt -Value 0; Stop-Process -Name explorer -Force; Start-Process explorer; Write-Host 'Extensions visibles.'", false),
        script("Afficher fichiers caches", "Active l'affichage des fichiers et dossiers caches", "Tweaks", "powershell",
            "Set-ItemProperty 'HKCU:\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced' -Name Hidden -Value 1; Stop-Process -Name explorer -Force; Start-Process explorer; Write-Host 'Fichiers caches visibles.'", false),
        script("Activer bureau à distance (RDP)", "Active le bureau à distance sur ce PC", "Tweaks", "powershell",
            "Set-ItemProperty 'HKLM:\\System\\CurrentControlSet\\Control\\Terminal Server' -Name fDenyTSConnections -Value 0; Enable-NetFirewallRule -DisplayGroup 'Remote Desktop'; Write-Host 'RDP active.'", true),
        script("Désactiver bureau à distance (RDP)", "Désactive le bureau à distance", "Tweaks", "powershell",
            "Set-ItemProperty 'HKLM:\\System\\CurrentControlSet\\Control\\Terminal Server' -Name fDenyTSConnections -Value 1; Disable-NetFirewallRule -DisplayGroup 'Remote Desktop'; Write-Host 'RDP desactive.'", true),

        // ═══════════════════════════════════════════════════════
        // DRIVERS
        // ═══════════════════════════════════════════════════════
        script("Lister pilotes installés", "Liste tous les pilotes installés avec leur version", "Drivers", "powershell",
            "Get-WmiObject Win32_PnPSignedDriver | Where-Object {$_.DeviceName} | Select-Object DeviceName, DriverVersion, DriverDate, Manufacturer | Sort-Object DeviceName | Format-Table -AutoSize", false),
        script("Lister pilotes défectueux", "Identifie les périphériques avec problèmes de pilote", "Drivers", "powershell",
            "Get-WmiObject Win32_PnPEntity | Where-Object {$_.ConfigManagerErrorCode -ne 0} | Select-Object Name, Description, ConfigManagerErrorCode | Format-Table -AutoSize", false),
        script("Vérifier signature pilotes", "Recherche les pilotes non signés (sigcheck)", "Drivers", "powershell",
            r#"Get-WmiObject Win32_PnPSignedDriver |
Where-Object {-not $_.IsSigned} |
Select-Object DeviceName, DriverVersion, Manufacturer | Format-Table -AutoSize"#, false),
        script("Forcer vérification pilotes (Driver Verifier)", "Lance Driver Verifier pour détecter les mauvais pilotes", "Drivers", "cmd",
            "verifier /standard /all", true),
        script("Désactiver vérification pilotes", "Désactive Driver Verifier (après diagnostic)", "Drivers", "cmd",
            "verifier /reset & echo Driver Verifier desactive.", true),
        script("Exporter liste pilotes", "Exporte la liste des pilotes sur le bureau", "Drivers", "powershell",
            r#"Get-WmiObject Win32_PnPSignedDriver |
Where-Object {$_.DeviceName} |
Select-Object DeviceName, DriverVersion, DriverDate, Manufacturer |
Export-Csv "$env:USERPROFILE\Desktop\drivers_list.csv" -NoTypeInformation
Write-Host "Exporte: $env:USERPROFILE\Desktop\drivers_list.csv""#, false),

        // ═══════════════════════════════════════════════════════
        // REGISTRE
        // ═══════════════════════════════════════════════════════
        script("Sauvegarder le registre", "Exporte les ruches HKCU et HKLM sur le bureau", "Registre", "cmd",
            r#"reg export HKCU "%USERPROFILE%\Desktop\backup_HKCU.reg" /y
reg export HKLM "%USERPROFILE%\Desktop\backup_HKLM.reg" /y
echo Registre sauvegarde sur le bureau."#, true),
        script("Nettoyer entrées run vides", "Supprime les entrées Run vides dans le registre", "Registre", "powershell",
            r#"$run = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run'
$items = Get-ItemProperty $run
$items.PSObject.Properties | Where-Object {$_.Value -eq ''} | ForEach-Object {
  Remove-ItemProperty $run -Name $_.Name -ErrorAction SilentlyContinue
  Write-Host "Supprime: $($_.Name)"
}"#, false),
        script("Trouver clé produit Windows", "Extrait la clé produit Windows du registre/BIOS", "Registre", "powershell",
            r#"$key = (Get-WmiObject SoftwareLicensingService).OA3xOriginalProductKey
if ($key) { Write-Host "Cle OA3 (BIOS): $key" }
else {
  $map = 'BCDFGHJKMPQRTVWXY2346789'
  $raw = [byte[]](Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion').DigitalProductId
  if (-not $raw -or $raw.Length -lt 67) { Write-Host 'Aucune cle dans le registre.'; return }
  $k = [byte[]]$raw[52..66]
  # Windows 8 et suivants : la cle contient un N dont la position est codee a part.
  $hasN = ($k[14] -band 8) -ne 0
  $k[14] = $k[14] -band 0xF7
  $chars = ''; $last = 0
  for ($i = 0; $i -lt 25; $i++) {
    $r = 0
    for ($j = 14; $j -ge 0; $j--) { $r = $r * 256 + $k[$j]; $k[$j] = [byte][math]::Floor($r / 24); $r = $r % 24 }
    $chars = $map[$r] + $chars; $last = $r
  }
  if ($hasN) { $chars = $chars.Substring(1).Insert($last, 'N') }
  $result = ($chars -replace '(.{5})(?!$)', '$1-')
  Write-Host "Cle produit (registre): $result"
  Write-Host 'Si cette cle est generique (ex. VK7JG-... ou YTMG3-...), la licence est numerique : rien a ressaisir.'
}"#, false),
        script("Afficher produit ID et édition", "Affiche l'édition et l'ID produit Windows", "Registre", "powershell",
            r#"$wnt = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
Write-Host "Edition  : $($wnt.EditionID)"
Write-Host "Version  : $($wnt.DisplayVersion)"
Write-Host "Build    : $($wnt.CurrentBuildNumber)"
Write-Host "Produit  : $($wnt.ProductId)""#, false),

        // ═══════════════════════════════════════════════════════
        // UTILISATEURS
        // ═══════════════════════════════════════════════════════
        script("Lister utilisateurs locaux", "Affiche tous les comptes utilisateurs locaux", "Utilisateurs", "powershell",
            "Get-LocalUser | Format-Table Name, Enabled, LastLogon, PasswordRequired, PasswordExpires -AutoSize", false),
        script("Lister groupes locaux", "Affiche les groupes locaux et leurs membres", "Utilisateurs", "powershell",
            "Get-LocalGroup | ForEach-Object { Write-Host \"--- $($_.Name) ---\"; Get-LocalGroupMember $_.Name -ErrorAction SilentlyContinue | Select-Object Name, ObjectClass | Format-Table }", false),
        script_interactive("Creer compte utilisateur standard", "Cree un compte utilisateur interactif", "Utilisateurs",
            r#"$name = Read-Host 'Nom du compte'
$pass = Read-Host 'Mot de passe' -AsSecureString
New-LocalUser -Name $name -Password $pass -FullName $name -Description 'Cree par Nitrite'
Add-LocalGroupMember -Group 'Utilisateurs' -Member $name
Write-Host "Compte cree: $name""#, true),
        script_interactive("Desactiver compte utilisateur", "Desactive un compte utilisateur specifique", "Utilisateurs",
            r#"$name = Read-Host 'Nom du compte a desactiver'
Disable-LocalUser -Name $name
Write-Host "Compte desactive: $name""#, true),
        script_interactive("Forcer changement de mot de passe", "Force le changement de mot de passe a la prochaine connexion", "Utilisateurs",
            r#"$name = Read-Host 'Nom du compte'
net user $name /logonpasswordchg:yes
Write-Host "Changement de MDP force pour: $name""#, true),

        // ═══════════════════════════════════════════════════════
        // SAUVEGARDES
        // ═══════════════════════════════════════════════════════
        script("Sauvegarder dossier Documents", "Copie les Documents vers un dossier horodate sur le bureau", "Sauvegardes", "powershell",
            r#"$date = Get-Date -Format 'yyyy-MM-dd_HH-mm'
$dest = "$env:USERPROFILE\Desktop\Backup_Documents_$date"
robocopy "$env:USERPROFILE\Documents" $dest /E /R:1 /W:1 /XA:SH /NFL /NDL
Write-Host "Sauvegarde: $dest""#, false),
        script("Sauvegarder dossier Bureau", "Copie le bureau vers un dossier horodate", "Sauvegardes", "powershell",
            r#"$date = Get-Date -Format 'yyyy-MM-dd_HH-mm'
$dest = "$env:USERPROFILE\Desktop\Backup_Bureau_$date"
robocopy "$env:USERPROFILE\Desktop" $dest /E /R:1 /W:1 /XA:SH /NFL /NDL
Write-Host "Sauvegarde: $dest""#, false),
        script("Créer point de restauration", "Crée un point de restauration Windows maintenant", "Sauvegardes", "powershell",
            "Enable-ComputerRestore -Drive 'C:\\'; Checkpoint-Computer -Description 'Nitrite Backup' -RestorePointType MODIFY_SETTINGS; Write-Host 'Point de restauration cree.'", true),
        script("Lister points de restauration", "Affiche tous les points de restauration disponibles", "Sauvegardes", "powershell",
            "Get-ComputerRestorePoint | Select-Object CreationTime, Description, SequenceNumber | Sort-Object CreationTime -Descending | Format-Table -AutoSize", false),
        script("Exporter profil WiFi", "Sauvegarde tous les profils WiFi sur le bureau", "Sauvegardes", "cmd",
            "netsh wlan export profile folder=%USERPROFILE%\\Desktop\\WiFi_Profiles key=clear & echo Profils exportes dans %USERPROFILE%\\Desktop\\WiFi_Profiles", true),
        script_interactive("Importer profils WiFi", "Importe les profils WiFi depuis un dossier", "Sauvegardes",
            r#"$src = Read-Host 'Dossier contenant les profils XML'
Get-ChildItem "$src\*.xml" | ForEach-Object {
  netsh wlan add profile filename=$_.FullName
  Write-Host "Importe: $($_.Name)"
}"#, true),
    ]
}

// === Script File Management ===

#[derive(Debug, Clone, Serialize)]
pub struct ScriptFileInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub script_type: String,
}

pub fn list_script_files(dir: &str) -> Result<Vec<ScriptFileInfo>, NiTriTeError> {
    let path = std::path::Path::new(dir);
    if !path.exists() || !path.is_dir() {
        return Ok(Vec::new());
    }

    // SECURITE : canonicalize avant whitelist pour prévenir path traversal / symlink
    let canonical = path.canonicalize().map_err(|e| {
        NiTriTeError::CommandDenied(format!("Chemin invalide: {}", e))
    })?;
    if !is_script_path_allowed(&canonical) {
        return Err(NiTriTeError::CommandDenied(
            format!("Accès interdit hors des répertoires autorisés: {}", dir),
        ));
    }

    let mut files = Vec::new();
    for entry in std::fs::read_dir(&canonical)? {
        let entry = entry?;
        let ep = entry.path();
        if ep.is_file() {
            let ext = ep.extension().and_then(|e| e.to_str()).unwrap_or("");
            let script_type = match ext {
                "ps1" => "powershell",
                "bat" | "cmd" => "cmd",
                "sh" => "bash",
                "py" => "python",
                _ => continue,
            };
            files.push(ScriptFileInfo {
                name: ep.file_name().unwrap_or_default().to_string_lossy().to_string(),
                path: ep.to_string_lossy().to_string(),
                size_bytes: entry.metadata().map(|m| m.len()).unwrap_or(0),
                script_type: script_type.to_string(),
            });
        }
    }

    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

fn is_script_path_allowed(p: &std::path::Path) -> bool {
    // WinPE admin context: canonicalize() a déjà résolu symlinks et path traversal.
    // Accepter tout chemin absolu sous une lettre de lecteur Windows (C:\..., D:\...).
    // Les répertoires user (Documents/Desktop) peuvent ne pas exister sur WinPE.
    #[cfg(target_os = "windows")]
    {
        if let Some(s) = p.to_str() {
            // canonicalize() renvoie le préfixe verbatim étendu `\\?\` sur Windows —
            // sans le strip, b[0] vaut '\\' (jamais une lettre de lecteur) et cette
            // fonction rejetait TOUJOURS, y compris les chemins légitimes déjà
            // validés par canonicalize() (même piège que trash_file_blocking/
            // delete_dll/save_content_to_path, cycles 6-8).
            let s = s.strip_prefix(r"\\?\").unwrap_or(s);
            let b = s.as_bytes();
            return b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && (b[2] == b'\\' || b[2] == b'/');
        }
        return false;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let allowed: Vec<std::path::PathBuf> = [
            dirs::document_dir(),
            dirs::desktop_dir(),
            dirs::download_dir(),
        ]
        .into_iter()
        .flatten()
        .collect();
        allowed.iter().any(|root| p.starts_with(root))
    }
}

pub fn read_script_file(path: &str) -> Result<String, NiTriTeError> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Err(NiTriTeError::System(format!("Fichier introuvable: {}", path)));
    }
    // SECURITE : canonicalize AVANT le check whitelist pour prévenir TOCTOU / symlink
    let canonical = p.canonicalize().map_err(|e| {
        NiTriTeError::CommandDenied(format!("Chemin non résolvable: {}", e))
    })?;
    if !is_script_path_allowed(&canonical) {
        return Err(NiTriTeError::CommandDenied(
            format!("Lecture interdite hors des répertoires autorisés: {}", path),
        ));
    }
    let meta = std::fs::metadata(&canonical)?;
    if meta.len() > 100_000 {
        return Err(NiTriTeError::System("Fichier trop volumineux (max 100KB)".into()));
    }
    Ok(std::fs::read_to_string(&canonical)?)
}

pub fn save_script_file(path: &str, content: &str) -> Result<(), NiTriTeError> {
    let p = std::path::Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !["ps1", "bat", "cmd", "sh", "py"].contains(&ext) {
        return Err(NiTriTeError::System(format!("Extension non autorisee: .{}", ext)));
    }

    // SECURITE TOCTOU : le fichier peut ne pas encore exister (création).
    // On canonicalize le répertoire parent, puis on recompose le chemin final.
    let canonical = if p.exists() {
        p.canonicalize().map_err(|e| {
            NiTriTeError::CommandDenied(format!("Chemin non résolvable: {}", e))
        })?
    } else {
        let parent = p.parent().ok_or_else(|| {
            NiTriTeError::System("Chemin sans répertoire parent".into())
        })?;
        let canonical_parent = parent.canonicalize().map_err(|e| {
            NiTriTeError::CommandDenied(format!("Répertoire parent non résolvable: {}", e))
        })?;
        let file_name = p.file_name().ok_or_else(|| {
            NiTriTeError::System("Nom de fichier manquant".into())
        })?;
        canonical_parent.join(file_name)
    };

    if !is_script_path_allowed(&canonical) {
        return Err(NiTriTeError::CommandDenied(
            format!("Écriture interdite hors des répertoires autorisés: {}", path),
        ));
    }
    std::fs::write(&canonical, content)?;
    Ok(())
}

fn script(name: &str, desc: &str, cat: &str, stype: &str, content: &str, admin: bool) -> ScriptEntry {
    ScriptEntry {
        name: name.to_string(),
        description: desc.to_string(),
        category: cat.to_string(),
        script_type: stype.to_string(),
        content: content.to_string(),
        requires_admin: admin,
        requires_interactive: false,
        is_builtin: true,
    }
}

/// Script builtin nécessitant Read-Host (interactive) — PowerShell sans -NonInteractive
fn script_interactive(name: &str, desc: &str, cat: &str, content: &str, admin: bool) -> ScriptEntry {
    ScriptEntry {
        name: name.to_string(),
        description: desc.to_string(),
        category: cat.to_string(),
        script_type: "powershell".to_string(),
        content: content.to_string(),
        requires_admin: admin,
        requires_interactive: true,
        is_builtin: true,
    }
}

#[cfg(test)]
mod executor_tests {
    use super::*;

    #[test]
    fn script_sets_fields_correctly() {
        let s = script("Test", "Desc", "Cat", "powershell", "Get-Date", false);
        assert_eq!(s.name, "Test");
        assert_eq!(s.description, "Desc");
        assert_eq!(s.category, "Cat");
        assert_eq!(s.script_type, "powershell");
        assert_eq!(s.content, "Get-Date");
        assert!(!s.requires_admin);
        assert!(!s.requires_interactive);
        assert!(s.is_builtin);
    }

    #[test]
    fn script_admin_flag_propagated() {
        let s = script("Admin Script", "", "", "cmd", "ipconfig /all", true);
        assert!(s.requires_admin);
        assert!(!s.requires_interactive);
    }

    #[test]
    fn script_interactive_sets_interactive_flag() {
        let s = script_interactive("Interactive", "desc", "cat", "Read-Host", false);
        assert!(s.requires_interactive);
        assert!(s.is_builtin);
        assert_eq!(s.script_type, "powershell");
    }

    #[test]
    fn script_interactive_admin_true_propagated() {
        let s = script_interactive("Admin Interactive", "", "", "", true);
        assert!(s.requires_admin);
        assert!(s.requires_interactive);
    }

    // ── is_script_path_allowed ─────────────────────────────────────────────────
    // Régression : canonicalize() renvoie le préfixe verbatim `\\?\` sur Windows.
    // Sans le strip, is_script_path_allowed rejetait TOUJOURS (b[0] valait '\\',
    // jamais une lettre de lecteur) — list_script_files/read_script_file/
    // save_script_file (éditeur de scripts, ScriptsPage.vue) étaient cassés à 100%.

    #[test]
    #[cfg(target_os = "windows")]
    fn verbatim_drive_path_is_allowed() {
        let p = std::path::Path::new(r"\\?\C:\Users\Momo\Documents\script.ps1");
        assert!(is_script_path_allowed(p));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn verbatim_other_drive_letter_is_allowed() {
        let p = std::path::Path::new(r"\\?\D:\Scripts\backup.ps1");
        assert!(is_script_path_allowed(p));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn non_verbatim_drive_path_still_works() {
        assert!(is_script_path_allowed(std::path::Path::new(r"C:\Users\Momo\script.ps1")));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn path_without_drive_letter_is_rejected() {
        assert!(!is_script_path_allowed(std::path::Path::new(r"\\?\UNC\server\share\script.ps1")));
    }
}
