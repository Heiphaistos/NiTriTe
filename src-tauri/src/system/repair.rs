use serde::Serialize;
use std::process::Command;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use crate::maintenance::commands::decode_output;

#[derive(Debug, Clone, Serialize, Default)]
pub struct SystemHealthStatus {
    pub dism_health: String,
    pub sfc_last_run: String,
    pub sfc_result: String,
    pub pending_reboot: bool,
    pub disk_errors: Vec<String>,
    pub windows_version: String,
    pub cbs_log_size_kb: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RepairResult {
    pub command: String,
    pub success: bool,
    pub output: String,
    pub duration_secs: u64,
}

// Anti-freeze : DISM/SFC log est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn check_system_health() -> SystemHealthStatus {
    tokio::task::spawn_blocking(check_system_health_blocking)
        .await
        .unwrap_or_default()
}

fn check_system_health_blocking() -> SystemHealthStatus {
    let ps = r#"
$out = @{}
try {
    $dismExe = if (Test-Path 'C:\Windows\System32\Dism.exe') { 'C:\Windows\System32\Dism.exe' } else { 'dism.exe' }
    $dism = & $dismExe /Online /Cleanup-Image /CheckHealth 2>&1 | Out-String
    if ($dism -match 'repairable' -or $dism -match 'réparable') { $out.DismHealth = 'Repairable' }
    elseif ($dism -match 'No component store corruption' -or $dism -match 'aucune corruption') { $out.DismHealth = 'Healthy' }
    else { $out.DismHealth = ($dism.Trim())[0..99] -join '' }
} catch { $out.DismHealth = 'Unavailable' }

try {
    $cbsLog = 'C:\Windows\Logs\CBS\CBS.log'
    if (Test-Path $cbsLog) {
        $lines = Get-Content $cbsLog -Tail 300 -ErrorAction SilentlyContinue
        $sfcLine = $lines | Where-Object { $_ -match 'Windows Resource Protection' } | Select-Object -Last 1
        if ($sfcLine -match 'found corrupt files and successfully repaired') { $out.SfcResult = 'Repaired' }
        elseif ($sfcLine -match 'found corrupt files but was unable') { $out.SfcResult = 'Corrupt (not repaired)' }
        elseif ($sfcLine -match 'did not find any integrity violations') { $out.SfcResult = 'No violations' }
        else { $out.SfcResult = 'Not recently run' }
        $tsLine = $lines | Select-String '\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}' | Select-Object -Last 1
        $out.SfcLastRun = if ($tsLine) { $tsLine.Matches[0].Value } else { 'Unknown' }
        $out.CbsLogKb = [long]((Get-Item $cbsLog).Length / 1024)
    } else {
        $out.SfcResult = 'No CBS log'; $out.SfcLastRun = 'N/A'; $out.CbsLogKb = 0
    }
} catch { $out.SfcResult = 'Read error'; $out.SfcLastRun = 'N/A'; $out.CbsLogKb = 0 }

try {
    $rb = $false
    if (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending') { $rb = $true }
    if (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -Name PendingFileRenameOperations -ErrorAction SilentlyContinue) { $rb = $true }
    if (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired') { $rb = $true }
    $out.PendingReboot = $rb
} catch { $out.PendingReboot = $false }

try {
    $wv = Get-WmiObject Win32_OperatingSystem -ErrorAction SilentlyContinue
    $out.WinVer = "$($wv.Caption) Build $($wv.BuildNumber)"
} catch { $out.WinVer = '' }

try {
    $de = @(Get-WinEvent -FilterHashtable @{LogName='System';Id=@(7,11,15,157);StartTime=(Get-Date).AddDays(-7)} -MaxEvents 10 -ErrorAction SilentlyContinue |
        ForEach-Object { "$($_.TimeCreated.ToString('yyyy-MM-dd HH:mm')) — $($_.Message.Substring(0,[math]::Min(80,$_.Message.Length)))" })
    $out.DiskErrors = $de
} catch { $out.DiskErrors = @() }

$out | ConvertTo-Json -Depth 3 -Compress
"#;

    #[cfg(target_os = "windows")]
    {
        let output = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", ps])
            .creation_flags(0x08000000)
            .output();

        if let Ok(o) = output {
            // decode_output : les messages d'événements Windows (DiskErrors)
            // sont du texte système localisé FR — confirmé en direct sur cette
            // machine (« Le service ... est entré dans l'état »).
            let text = decode_output(&o.stdout);
            let v: serde_json::Value = match serde_json::from_str(text.trim()) {
                Ok(v) => v,
                Err(_) => return SystemHealthStatus::default(),
            };
            let disk_errors = v["DiskErrors"].as_array().map(|arr| {
                arr.iter().filter_map(|e| e.as_str().map(|s| s.to_string())).collect()
            }).unwrap_or_default();
            return SystemHealthStatus {
                dism_health: v["DismHealth"].as_str().unwrap_or("Unknown").to_string(),
                sfc_last_run: v["SfcLastRun"].as_str().unwrap_or("Unknown").to_string(),
                sfc_result: v["SfcResult"].as_str().unwrap_or("Unknown").to_string(),
                pending_reboot: v["PendingReboot"].as_bool().unwrap_or(false),
                disk_errors,
                windows_version: v["WinVer"].as_str().unwrap_or("").to_string(),
                cbs_log_size_kb: v["CbsLogKb"].as_u64().unwrap_or(0),
            };
        }
    }
    SystemHealthStatus::default()
}

fn repair_cmd_and_label(repair_type: &str) -> Option<(&'static str, String)> {
    match repair_type {
        // Réseau
        "flush_dns"       => Some(("ipconfig /flushdns",             "ipconfig /flushdns".to_string())),
        "winsock"         => Some(("netsh winsock reset",            "netsh winsock reset".to_string())),
        "ip_reset"        => Some(("netsh int ip reset",             "netsh int ip reset".to_string())),
        "register_dns"    => Some(("ipconfig /registerdns",          "ipconfig /registerdns".to_string())),
        "net_reset_all"   => Some(("Reset réseau complet", concat!(
            "ipconfig /release & ipconfig /flushdns & ",
            "netsh winsock reset & netsh int ip reset & ",
            "netsh int ipv6 reset & ipconfig /renew & ipconfig /registerdns"
        ).to_string())),
        "arp_flush"       => Some(("arp -d *",                       "arp -d *".to_string())),
        "reset_tcp"       => Some(("netsh int tcp reset",            "netsh int tcp reset & netsh int udp reset".to_string())),

        // Système Windows
        "sfc"             => Some(("SFC /scannow",                   "%SystemRoot%\\System32\\sfc.exe /scannow".to_string())),
        "dism_scan"       => Some(("DISM /ScanHealth",               "%SystemRoot%\\System32\\Dism.exe /Online /Cleanup-Image /ScanHealth".to_string())),
        "dism_restore"    => Some(("DISM /RestoreHealth",            "%SystemRoot%\\System32\\Dism.exe /Online /Cleanup-Image /RestoreHealth".to_string())),
        "dism_startcomp"  => Some(("DISM /StartComponentCleanup",   "%SystemRoot%\\System32\\Dism.exe /Online /Cleanup-Image /StartComponentCleanup /ResetBase".to_string())),
        "repair_wmi"      => Some(("Réparer WMI",                   "winmgmt /resetrepository".to_string())),
        "gpupdate"        => Some(("gpupdate /force",                "gpupdate /force".to_string())),
        "bcdedit_check"   => Some(("BCDEdit (lecture)",             "bcdedit /enum all".to_string())),

        // Mise à jour & Sécurité
        // Ancienne version : `ren ... & ren ... & net start ...` en cmd.exe.
        // `&` n'interrompt jamais la chaîne sur un échec, et le code de sortie
        // final ne reflète que le DERNIER `net start` — un `ren` qui échoue
        // (dossier verrouillé car les services pas encore complètement
        // arrêtés, ou "SoftwareDistribution.old" déjà présent d'une tentative
        // précédente) était donc invisible : le repair rapportait toujours
        // succès même quand rien n'avait été renommé (donc rien réparé).
        // Vérifié en direct : Rename-Item sur un dossier avec un fichier
        // verrouillé échoue bien et est interceptable via try/catch. Les
        // services sont toujours redémarrés (jamais laissés arrêtés), mais
        // le code de sortie final reflète maintenant si les renommages ont
        // réellement réussi.
        "windows_update_reset" => Some(("Reset Windows Update", concat!(
            "powershell -Command \"",
            "net stop wuauserv; net stop cryptSvc; net stop bits; net stop msiserver; ",
            "$sd='C:\\Windows\\SoftwareDistribution'; $cr='C:\\Windows\\System32\\catroot2'; ",
            "$ok1=$true; $ok2=$true; ",
            "if (Test-Path $sd) { try { Rename-Item $sd 'SoftwareDistribution.old' -Force -ErrorAction Stop } catch { $ok1=$false } }; ",
            "if (Test-Path $cr) { try { Rename-Item $cr 'catroot2.old' -Force -ErrorAction Stop } catch { $ok2=$false } }; ",
            "net start wuauserv; net start cryptSvc; net start bits; net start msiserver; ",
            "if ($ok1 -and $ok2) { exit 0 } else { exit 1 }\""
        ).to_string())),
        "defender_update" => Some(("Màj Defender",                  "powershell -Command Update-MpSignature".to_string())),
        "defender_scan"   => Some(("Scan rapide Defender",          "powershell -Command Start-MpScan -ScanType QuickScan".to_string())),
        "firewall_reset"  => Some(("Reset Pare-feu Windows",        "netsh advfirewall reset".to_string())),

        // Cache & Nettoyage
        // Même famille que print_spooler/windows_update_reset/search_reindex :
        // `taskkill & del & del & start` en cmd.exe masquait tout échec de
        // suppression (fichier encore verrouillé juste après le kill
        // d'Explorer) derrière le `start explorer.exe` final qui réussit
        // presque toujours. Vérifié en direct avec le même repro que
        // print_spooler (fichier verrouillé + del /F /Q + commande suivante
        // réussie) : code de sortie 0 alors qu'un fichier restait. Corrigé
        // en vérifiant qu'aucun fichier iconcache*/thumbcache* ne subsiste
        // après la tentative de suppression.
        "icon_cache"      => Some(("Rebuild cache icônes", concat!(
            "powershell -Command \"",
            "taskkill /F /IM explorer.exe; ",
            "$d=$env:LOCALAPPDATA+'\\Microsoft\\Windows\\Explorer'; ",
            "Get-ChildItem $d -Filter 'iconcache*.db' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue; ",
            "Get-ChildItem $d -Filter 'thumbcache*.db' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue; ",
            "$remaining=@(Get-ChildItem $d -Filter 'iconcache*.db' -ErrorAction SilentlyContinue).Count + @(Get-ChildItem $d -Filter 'thumbcache*.db' -ErrorAction SilentlyContinue).Count; ",
            "Start-Process explorer.exe; ",
            "if ($remaining -eq 0) { exit 0 } else { exit 1 }\""
        ).to_string())),
        "thumbnail_cache" => Some(("Vider cache miniatures", concat!(
            "powershell -Command \"",
            "Get-ChildItem -Path $env:LOCALAPPDATA\\Microsoft\\Windows\\Explorer\\thumbcache*.db | ",
            "Remove-Item -Force -ErrorAction SilentlyContinue\""
        ).to_string())),
        "temp_cleanup"    => Some(("Nettoyer fichiers temporaires", concat!(
            "del /F /S /Q \"%TEMP%\\*\" & del /F /S /Q \"C:\\Windows\\Temp\\*\" & ",
            "del /F /S /Q \"C:\\Windows\\Prefetch\\*.pf\""
        ).to_string())),
        "memory_dumps"    => Some(("Supprimer dumps mémoire", concat!(
            "del /F /Q \"C:\\Windows\\Minidump\\*.dmp\" & ",
            "del /F /Q \"C:\\Windows\\MEMORY.DMP\""
        ).to_string())),
        "clear_prefetch"  => Some(("Vider Prefetch",                "del /F /Q C:\\Windows\\Prefetch\\*.pf".to_string())),

        // Services
        // Ancienne version : `net stop & del /F /Q & net start` en cmd.exe.
        // `&` ignore les codes de sortie entre commandes — un `del` qui
        // échoue (fichier verrouillé car le spouleur pas complètement
        // arrêté) était invisible, `net start` réussissant ensuite masquait
        // totalement l'échec. Vérifié en direct (repro fidèle : del /F /Q
        // sur un fichier verrouillé & echo réussi ensuite) : code de sortie
        // global 0 alors que le fichier existe toujours. Corrigé en
        // vérifiant qu'il ne reste plus aucun fichier dans le dossier après
        // la tentative de suppression.
        "print_spooler"   => Some(("Reset Spouleur impression", concat!(
            "powershell -Command \"",
            "net stop spooler; ",
            "$d='C:\\Windows\\System32\\spool\\PRINTERS'; ",
            "Get-ChildItem $d -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue; ",
            "$remaining=@(Get-ChildItem $d -File -ErrorAction SilentlyContinue).Count; ",
            "net start spooler; ",
            "if ($remaining -eq 0) { exit 0 } else { exit 1 }\""
        ).to_string())),
        // Le code de sortie de "cmd /C powershell -Command ..." reflète
        // uniquement le DERNIER statement exécuté (`net start WSearch`) — un
        // échec de Remove-Item sur Windows.edb (verrouillé si WSearch n'a
        // pas fini de s'arrêter, ou permissions) était donc totalement
        // invisible : le "repair" rapportait un succès même quand le fichier
        // n'était jamais supprimé et qu'aucune réindexation n'était
        // déclenchée. Vérifié en direct (repro exact du même enchaînement
        // net stop/Remove-Item -EA SilentlyContinue/net start) : code de
        // sortie 0 même quand la suppression échoue. Corrigé en vérifiant
        // explicitement l'absence du fichier après tentative de suppression.
        "search_reindex"  => Some(("Réindexer Windows Search",     "powershell -Command \"$f='C:\\ProgramData\\Microsoft\\Search\\Data\\Applications\\Windows\\Windows.edb'; net stop WSearch; Remove-Item $f -Force -EA SilentlyContinue; $stillThere = Test-Path $f; net start WSearch; if ($stillThere) { exit 1 } else { exit 0 }\"".to_string())),
        "time_sync"       => Some(("Synchroniser l'heure", concat!(
            "net stop w32tm & net start w32tm & ",
            "w32tm /resync /force & w32tm /resync"
        ).to_string())),
        "wsreset"         => Some(("Réparer Windows Store",         "wsreset.exe".to_string())),

        // Disques
        "chkdsk_c"        => Some(("CHKDSK C: /scan",              "chkdsk C: /scan".to_string())),
        "defrag_c"        => Some(("Optimiser/Défragmenter C:",     "defrag C: /U /V".to_string())),

        // Event Logs
        "clear_event_logs" => Some(("Vider journaux d'événements",  "powershell -Command \"wevtutil el | ForEach-Object { wevtutil cl $_ }\"".to_string())),

        // Restauration
        "restore_point"   => Some(("Créer point de restauration",  "powershell -Command \"Checkpoint-Computer -Description 'NiTriTe Backup' -RestorePointType MODIFY_SETTINGS\"".to_string())),

        // DNS personnalisé
        "set_dns_google"  => Some(("DNS → Google (8.8.8.8)", concat!(
            "powershell -Command \"",
            "$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1; ",
            "Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ServerAddresses 8.8.8.8,8.8.4.4\""
        ).to_string())),
        "set_dns_cf"      => Some(("DNS → Cloudflare (1.1.1.1)", concat!(
            "powershell -Command \"",
            "$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1; ",
            "Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ServerAddresses 1.1.1.1,1.0.0.1\""
        ).to_string())),
        "reset_dns_auto"  => Some(("DNS → Auto (DHCP)", concat!(
            "powershell -Command \"",
            "$adapter = Get-NetAdapter | Where-Object {$_.Status -eq 'Up'} | Select-Object -First 1; ",
            "Set-DnsClientServerAddress -InterfaceIndex $adapter.InterfaceIndex -ResetServerAddresses\""
        ).to_string())),

        // Intégrité système supplémentaires
        "dism_cleanup"    => Some(("DISM Cleanup-Image",           "%SystemRoot%\\System32\\Dism.exe /Online /Cleanup-Image /StartComponentCleanup".to_string())),
        "sfc_verify_only" => Some(("SFC /VERIFYONLY",              "%SystemRoot%\\System32\\sfc.exe /VERIFYONLY".to_string())),

        // Démarrage & Boot
        "bootrec_fixmbr"    => Some(("Réparer MBR",               "bootrec /fixmbr".to_string())),
        "bootrec_fixboot"   => Some(("Réparer secteur Boot",       "bootrec /fixboot".to_string())),
        "bootrec_rebuildbcd"=> Some(("Reconstruire BCD",           "bootrec /rebuildbcd".to_string())),
        "startup_repair"    => Some(("Réparer démarrage auto", concat!(
            "powershell -Command \"",
            "Get-CimInstance -ClassName Win32_StartupCommand | ",
            "Where-Object { -not (Test-Path $_.Command.Trim('\"')) } | ",
            "ForEach-Object { Write-Host $_.Name, $_.Command }\""
        ).to_string())),
        "disable_fast_startup" => Some(("Désactiver démarrage rapide", concat!(
            "powershell -Command \"",
            "Set-ItemProperty -Path 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power' ",
            "-Name HiberbootEnabled -Value 0 -Type DWord\""
        ).to_string())),
        "enable_fast_startup"  => Some(("Activer démarrage rapide", concat!(
            "powershell -Command \"",
            "Set-ItemProperty -Path 'HKLM:\\SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power' ",
            "-Name HiberbootEnabled -Value 1 -Type DWord\""
        ).to_string())),

        // MAJ & Sécurité supplémentaires
        "defender_full_scan" => Some(("Scan complet Defender",    "powershell -Command Start-MpScan -ScanType FullScan".to_string())),
        "enable_firewall"    => Some(("Activer Pare-feu", "netsh advfirewall set allprofiles state on".to_string())),
        "wu_usoclient"       => Some(("Forcer scan WU",            r"C:\Windows\System32\UsoClient.exe StartScan".to_string())),

        // Cache & Nettoyage supplémentaires
        "dns_cache_flush"  => Some(("Vider cache DNS (PS)",        "powershell -Command Clear-DnsClientCache".to_string())),
        // Même famille que print_spooler/icon_cache : `net stop & del & del &
        // net start` en cmd.exe masquait tout échec de suppression (dossier
        // FontCache verrouillé juste après l'arrêt du service) derrière le
        // `net start FontCache` final. Vérifié en direct avec le même repro
        // (fichier verrouillé + del /F /Q + commande suivante réussie) :
        // exit 0 alors qu'un fichier restait. FontCache3.0.0.0 (arrêté mais
        // jamais redémarré dans l'ancienne version) n'existe plus sur
        // Windows 10/11 (vérifié en direct, Get-Service échoue — service
        // legacy Windows 7/8) : laissé tel quel, sans effet sur ce parc.
        "font_cache"       => Some(("Reconstruire cache polices", concat!(
            "powershell -Command \"",
            "net stop FontCache; net stop FontCache3.0.0.0; ",
            "$d1=$env:WinDir+'\\ServiceProfiles\\LocalService\\AppData\\Local\\FontCache'; ",
            "$d2=$env:WinDir+'\\ServiceProfiles\\LocalService\\AppData\\Local\\FontCache-System'; ",
            "Get-ChildItem $d1 -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue; ",
            "Get-ChildItem $d2 -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue; ",
            "$remaining=@(Get-ChildItem $d1 -File -ErrorAction SilentlyContinue).Count + @(Get-ChildItem $d2 -File -ErrorAction SilentlyContinue).Count; ",
            "net start FontCache; ",
            "if ($remaining -eq 0) { exit 0 } else { exit 1 }\""
        ).to_string())),
        "store_cache"      => Some(("Réparer Windows Store", concat!(
            "wsreset.exe & ",
            "powershell -Command \"Remove-Item -Recurse -Force ",
            "$env:LocalAppData\\Packages\\Microsoft.WindowsStore_8wekyb3d8bbwe\\LocalCache\\* -ErrorAction SilentlyContinue\""
        ).to_string())),
        // Dernier de la même famille que print_spooler/icon_cache/
        // font_cache/windows_update_reset/search_reindex (cycles 102-106) :
        // le Remove-Item du milieu utilisait -EA SilentlyContinue et le
        // Start-Service final réussissant ensuite masquait totalement un
        // échec de suppression (dossier verrouillé juste après l'arrêt du
        // service). Vérifié en direct avec le même repro multi-statement
        // que search_reindex/windows_update_reset : exit 0 alors qu'un
        // élément restait. Corrigé en vérifiant qu'il ne reste plus rien
        // dans le dossier après la tentative de suppression.
        "delivery_opt"     => Some(("Vider Delivery Optimization", concat!(
            "powershell -Command \"",
            "Stop-Service -Name DoSvc -Force -ErrorAction SilentlyContinue; ",
            "$d='C:\\Windows\\SoftwareDistribution\\DeliveryOptimization'; ",
            "Get-ChildItem $d -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue; ",
            "$remaining=@(Get-ChildItem $d -ErrorAction SilentlyContinue).Count; ",
            "Start-Service -Name DoSvc -ErrorAction SilentlyContinue; ",
            "if ($remaining -eq 0) { exit 0 } else { exit 1 }\""
        ).to_string())),

        // Services & Processus
        "restart_explorer" => Some(("Redémarrer Explorer", "taskkill /F /IM explorer.exe & start explorer.exe".to_string())),
        "restart_audio"    => Some(("Redémarrer service Audio", concat!(
            "net stop AudioSrv & net stop AudioEndpointBuilder & ",
            "net start AudioEndpointBuilder & net start AudioSrv"
        ).to_string())),
        "reset_permissions"=> Some(("Reset permissions TEMP",     "icacls %TEMP% /reset /T /C /Q".to_string())),
        "clear_recent"     => Some(("Vider fichiers récents", concat!(
            "del /F /Q \"%APPDATA%\\Microsoft\\Windows\\Recent\\*\" & ",
            "del /F /Q \"%APPDATA%\\Microsoft\\Windows\\Recent\\AutomaticDestinations\\*\" & ",
            "del /F /Q \"%APPDATA%\\Microsoft\\Windows\\Recent\\CustomDestinations\\*\""
        ).to_string())),

        // Disques & Stockage
        "chkdsk_spotfix"   => Some(("CHKDSK /spotfix",             "chkdsk C: /spotfix".to_string())),
        "trim_ssd"         => Some(("Trim SSD",                    "powershell -Command Optimize-Volume -DriveLetter C -ReTrim -Verbose".to_string())),
        "diskcleanup"      => Some(("Nettoyage disque C:",          "cleanmgr /sagerun:1".to_string())),
        "storage_sense"    => Some(("Storage Sense (manuel)",       "powershell -Command \"Invoke-StorageSense\"".to_string())),

        // Activation & Registre
        "reactivate_windows" => Some(("Réactiver Windows",         "slmgr /ato".to_string())),
        "reset_slmgr"        => Some(("Reset WPA registre",        "slmgr /rearm".to_string())),
        // Le compactage natif du registre n'est pas disponible via API publique Windows.
        // On lance une analyse DISM ComponentStore qui nettoie les composants obsolètes,
        // ce qui réduit indirectement la taille du registre SYSTEM.
        "reg_compact"        => Some(("Analyse composants système (compactage registre natif non disponible)", "%SystemRoot%\\System32\\Dism.exe /Online /Cleanup-Image /AnalyzeComponentStore".to_string())),
        "reg_check_hkcu"     => Some(("Vérifier HKCU Run",        "reg query HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run".to_string())),

        // Points de restauration
        "list_restore_pts"  => Some(("Lister points restauration", "powershell -Command Get-ComputerRestorePoint | Format-Table -AutoSize".to_string())),
        "enable_restore"    => Some(("Activer protection système", "powershell -Command Enable-ComputerRestore -Drive 'C:\\'".to_string())),

        // Sécurité — correctifs inline scan
        "disable_smb1" => Some(("Désactiver SMBv1",
            "powershell -Command \"Set-SmbServerConfiguration -EnableSMB1Protocol $false -Force -Confirm:$false\"".to_string())),
        "disable_guest" => Some(("Désactiver compte Invité", "net user guest /active:no".to_string())),
        // Supprime les abonnements WMI permanents (persistance de logiciels
        // malveillants) SAUF ceux que Windows installe lui-même : les retirer
        // tous cassait la journalisation des événements du Gestionnaire de
        // services. Les noms supprimés sont listés dans la sortie. Aucun
        // guillemet à l'intérieur du script : il passe par `cmd /C`, qui
        // traiterait un `|` hors guillemets comme son propre tube.
        "wmi_cleanup"  => Some(("Nettoyer abonnements WMI (hors Windows)", concat!(
            "powershell -Command \"",
            "$keep='SCM Event Log Filter','SCM Event Log Consumer','BVTFilter','BVTConsumer'; $n=0; ",
            "Get-WmiObject -Namespace root\\subscription -Class __FilterToConsumerBinding -EA SilentlyContinue | ",
            "Where-Object { $b=$_; -not ($keep | Where-Object { $b.Filter -like ('*'+$_+'*') -or $b.Consumer -like ('*'+$_+'*') }) } | ",
            "ForEach-Object { Write-Output ('Liaison supprimee : '+$_.Filter+' -> '+$_.Consumer); $_ | Remove-WmiObject -EA SilentlyContinue; $n++ }; ",
            "foreach ($c in '__EventFilter','__EventConsumer') { ",
            "Get-WmiObject -Namespace root\\subscription -Class $c -EA SilentlyContinue | Where-Object { $keep -notcontains $_.Name } | ",
            "ForEach-Object { Write-Output ($c+' supprime : '+$_.Name); $_ | Remove-WmiObject -EA SilentlyContinue; $n++ } }; ",
            "Write-Output ([string]$n+' abonnement(s) supprime(s), abonnements Windows conserves')\""
        ).to_string())),

        _ => None,
    }
}

/// Détermine le timeout approprié selon le type de commande (en secondes)
fn timeout_for_repair(repair_type: &str) -> u64 {
    match repair_type {
        "dism_restore"          => 1800, // DISM RestoreHealth : jusqu'à 30min
        "dism_scan"             => 600,  // DISM ScanHealth : ~10min
        "dism_startcomp"
        | "dism_cleanup"        => 900,  // DISM Cleanup : ~15min
        "sfc" | "sfc_verify_only" => 600, // SFC /scannow : ~10min
        "chkdsk_c"
        | "chkdsk_spotfix"      => 300,  // CHKDSK scan : ~5min
        "defrag_c"              => 1800, // Défragmentation : jusqu'à 30min
        _                       => 120,  // Toutes les autres commandes : 2min max
    }
}

// Anti-freeze : SFC/DISM sont des commandes longues et bloquantes — jamais
// inline sur le thread de commande.
#[tauri::command]
pub async fn run_repair_command(app: tauri::AppHandle, repair_type: String) -> RepairResult {
    tokio::task::spawn_blocking(move || {
        if is_long_repair(&repair_type) {
            run_repair_tracked(&app, repair_type)
        } else {
            run_repair_command_blocking(repair_type)
        }
    })
    .await
    .unwrap_or_default()
}

/// Réparations longues (SFC, DISM, CHKDSK) : suivies dans la fenêtre des
/// opérations, avec le pourcentage que l'outil affiche lui-même et un arrêt.
fn is_long_repair(repair_type: &str) -> bool {
    timeout_for_repair(repair_type) >= 300
}

/// Dernier pourcentage affiché dans un morceau de sortie : « 45% » (SFC),
/// « 20.0% » (DISM), « Total : 5% » (CHKDSK). `None` si aucun, ou hors 0-100.
/// Les octets nuls sont ignorés : SFC écrit en UTF-16.
pub fn last_percent(chunk: &[u8]) -> Option<f64> {
    let text: Vec<u8> = chunk.iter().copied().filter(|b| *b != 0).collect();
    // CHKDSK écrit le pourcentage en toutes lettres (« 10 percent completed », « 10 pour cent effectués »).
    let text = String::from_utf8_lossy(&text).replace(" percent", "%").replace(" pour cent", "%").into_bytes();
    let mut best = None;
    for (i, b) in text.iter().enumerate() {
        if *b != b'%' {
            continue;
        }
        // Remonte sur les chiffres (et un séparateur décimal) juste avant le signe.
        let mut start = i;
        while start > 0 && text[start - 1] == b' ' && i - start < 1 {
            start -= 1;
        }
        let end = start;
        while start > 0 && (text[start - 1].is_ascii_digit() || text[start - 1] == b'.' || text[start - 1] == b',') {
            start -= 1;
        }
        if start == end {
            continue;
        }
        let num = String::from_utf8_lossy(&text[start..end]).replace(',', ".");
        if let Ok(v) = num.parse::<f64>() {
            if (0.0..=100.0).contains(&v) {
                best = Some(v);
            }
        }
    }
    best
}

/// Résultat d'un processus suivi.
pub(crate) struct TrackedOutcome {
    /// Code de sortie, `None` si le processus n'a pas pu être lancé ou attendu.
    pub code: Option<i32>,
    /// Fin de la sortie (4000 derniers caractères) : le verdict des outils Windows y figure.
    pub tail: String,
    pub cancelled: bool,
    pub timed_out: bool,
    pub spawn_error: Option<String>,
    pub duration_secs: u64,
}

/// Lance `cmd /C <ligne>` en suivant sa sortie : le pourcentage affiché par
/// l'outil alimente l'opération, l'arrêt (s'il est permis) tue l'arbre de
/// processus, et le délai maximal est appliqué.
pub(crate) fn run_tracked(job: &crate::system::jobs::JobHandle, cmd_line: &str, timeout_secs: u64) -> TrackedOutcome {
    let start = std::time::Instant::now();
    #[cfg(target_os = "windows")]
    {
        use std::io::Read;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // Les deux sorties dans le même tube : un seul lecteur, pas de blocage.
        let spawned = Command::new("cmd")
            .args(["/C", &format!("{cmd_line} 2>&1")])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x08000000)
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                return TrackedOutcome { code: None, tail: String::new(), cancelled: false, timed_out: false, spawn_error: Some(e.to_string()), duration_secs: 0 }
            }
        };
        let pid = child.id();
        job.attach_process(pid);

        let finished = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));
        {
            let (finished, timed_out) = (finished.clone(), timed_out.clone());
            std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
                while std::time::Instant::now() < deadline {
                    if finished.load(Ordering::SeqCst) { return; }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                if !finished.load(Ordering::SeqCst) {
                    timed_out.store(true, Ordering::SeqCst);
                    crate::system::jobs::process_ctl::kill_tree(pid);
                }
            });
        }

        let mut all = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let mut buf = [0u8; 4096];
            loop {
                match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(p) = last_percent(&buf[..n]) {
                            job.set_percent_reported(p);
                        }
                        // Sortie bornée en mémoire : les barres de progression répétées peuvent être longues.
                        if all.len() < 2_000_000 { all.extend_from_slice(&buf[..n]); }
                    }
                }
            }
        }
        let status = child.wait();
        finished.store(true, Ordering::SeqCst);
        job.detach_process();

        let text = decode_output(&all);
        let chars: Vec<char> = text.chars().collect();
        let tail: String = chars[chars.len().saturating_sub(4000)..].iter().collect();
        TrackedOutcome {
            code: status.ok().and_then(|s| s.code()),
            tail,
            cancelled: job.is_cancelled(),
            timed_out: timed_out.load(Ordering::SeqCst),
            spawn_error: None,
            duration_secs: start.elapsed().as_secs(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (job, cmd_line, timeout_secs, start);
        TrackedOutcome { code: None, tail: String::new(), cancelled: false, timed_out: false, spawn_error: Some("Disponible sous Windows uniquement".into()), duration_secs: 0 }
    }
}

fn run_repair_tracked(app: &tauri::AppHandle, repair_type: String) -> RepairResult {
    let Some((label, cmd)) = repair_cmd_and_label(&repair_type) else {
        return run_repair_command_blocking(repair_type);
    };
    let timeout_secs = timeout_for_repair(&repair_type);
    let job = crate::system::jobs::start(app, "repair", label, false);
    job.set_message("En cours… l'outil Windows n'affiche pas toujours sa progression tout de suite.");
    let o = run_tracked(&job, &cmd, timeout_secs);
    let duration = o.duration_secs;
    if let Some(e) = o.spawn_error {
        job.fail(format!("Lancement impossible : {e}"));
        return RepairResult { command: label.to_string(), success: false, output: format!("Lancement impossible : {e}"), duration_secs: 0 };
    }
    if o.cancelled {
        job.cancelled("Arrêté à la demande");
        return RepairResult { command: label.to_string(), success: false, output: format!("Arrêté à la demande après {duration}s.\n{}", o.tail), duration_secs: duration };
    }
    if o.timed_out {
        job.fail(format!("Interrompu après {timeout_secs}s (délai maximal)"));
        return RepairResult { command: label.to_string(), success: false, output: format!("Timeout: commande interrompue après {timeout_secs}s\n{}", o.tail), duration_secs: duration };
    }
    let success = o.code == Some(0);
    job.finish_with(success, if success { "Terminé" } else { "Terminé avec une erreur : voir le résultat" });
    RepairResult { command: label.to_string(), success, output: o.tail, duration_secs: duration }
}

fn run_repair_command_blocking(repair_type: String) -> RepairResult {
    let Some((label, cmd)) = repair_cmd_and_label(&repair_type) else {
        tracing::warn!("run_repair_command: type inconnu '{}'", repair_type);
        return RepairResult {
            command: repair_type.clone(),
            success: false,
            output: format!("Type de réparation inconnu : '{}'. Aucune commande associée.", repair_type),
            duration_secs: 0,
        };
    };

    // Normaliser : injecter -NoProfile -NonInteractive sur toutes les invocations PS inline
    // (les commandes de la whitelist font `powershell -Command "..."` sans ces flags)
    let cmd_normalized = cmd.replace(
        "powershell -Command",
        "powershell -NoProfile -NonInteractive -Command",
    );

    let timeout_secs = timeout_for_repair(&repair_type);
    let start = std::time::Instant::now();
    #[cfg(target_os = "windows")]
    {
        use std::sync::mpsc;
        use std::time::Duration;

        let child = Command::new("cmd")
            .args(["/C", &cmd_normalized])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .creation_flags(0x08000000)
            .spawn();

        let child = match child {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("run_repair_command: spawn error ({}): {}", repair_type, e);
                return RepairResult { command: label.to_string(), ..Default::default() };
            }
        };

        let pid = child.id();
        let (tx, rx) = mpsc::channel::<std::io::Result<std::process::Output>>();
        std::thread::spawn(move || { let _ = tx.send(child.wait_with_output()); });

        let output = match rx.recv_timeout(Duration::from_secs(timeout_secs)) {
            Ok(result) => result,
            Err(_) => {
                // Timeout : tuer le processus
                let _ = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .creation_flags(0x08000000).spawn();
                tracing::warn!("run_repair_command: timeout {}s (type={}, pid={})", timeout_secs, repair_type, pid);
                return RepairResult {
                    command: label.to_string(),
                    success: false,
                    output: format!("Timeout: commande interrompue après {}s", timeout_secs),
                    duration_secs: start.elapsed().as_secs(),
                };
            }
        };

        let duration = start.elapsed().as_secs();
        if let Ok(o) = output {
            // decode_output : sortie SFC/DISM/bcdedit/CHKDSK — confirmé en
            // direct sur cette machine (« Gestionnaire de démarrage du
            // microprogramme » corrompu par from_utf8_lossy via bcdedit).
            let stdout = decode_output(&o.stdout);
            let stderr = decode_output(&o.stderr);
            let combined = if stderr.is_empty() { stdout } else { format!("{}\n{}", stdout, stderr) };
            return RepairResult {
                command: label.to_string(),
                success: o.status.success(),
                output: combined.chars().take(4000).collect(),
                duration_secs: duration,
            };
        }
    }
    RepairResult { command: label.to_string(), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_is_read_from_each_tool_output() {
        assert_eq!(last_percent(b"Verification 45% complete."), Some(45.0));
        assert_eq!(last_percent("La vérification 12 % est terminée.".as_bytes()), Some(12.0));
        assert_eq!(last_percent(b"[===========               20.0%                          ]"), Some(20.0));
        assert_eq!(last_percent(b"[==== 5,5% ====]\r[==== 62,3% ====]"), Some(62.3));
        assert_eq!(last_percent(b"Progress: 12 of 300 done; Stage: 40%; Total:  5%; ETA: 0:01:10"), Some(5.0));
        // SFC écrit en UTF-16 : un octet nul entre chaque caractère.
        let utf16: Vec<u8> = "Verification 87% complete.".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(last_percent(&utf16), Some(87.0));
        assert_eq!(last_percent(b"10 percent completed."), Some(10.0));
        assert_eq!(last_percent("37 pour cent effectués.".as_bytes()), Some(37.0));
        assert_eq!(last_percent(b"aucun pourcentage ici"), None);
        assert_eq!(last_percent(b"%SystemRoot% introuvable"), None);
        assert_eq!(last_percent(b"taux 250% impossible"), None);
    }

    #[test]
    fn only_long_repairs_are_tracked() {
        assert!(is_long_repair("sfc") && is_long_repair("dism_restore") && is_long_repair("chkdsk_c"));
        assert!(!is_long_repair("bcdedit_check"));
    }

    #[test]
    fn repair_cmd_unknown_returns_none() {
        assert!(repair_cmd_and_label("inject_me; rm -rf /").is_none());
        assert!(repair_cmd_and_label("").is_none());
        assert!(repair_cmd_and_label("unknown_repair").is_none());
    }

    #[test]
    fn repair_cmd_known_types_return_some() {
        assert!(repair_cmd_and_label("sfc").is_some());
        assert!(repair_cmd_and_label("flush_dns").is_some());
        assert!(repair_cmd_and_label("winsock").is_some());
        assert!(repair_cmd_and_label("dism_restore").is_some());
        assert!(repair_cmd_and_label("firewall_reset").is_some());
    }

    #[test]
    fn timeout_dism_restore_is_1800() {
        assert_eq!(timeout_for_repair("dism_restore"), 1800);
    }

    #[test]
    fn timeout_default_is_120() {
        assert_eq!(timeout_for_repair("flush_dns"), 120);
        assert_eq!(timeout_for_repair("winsock"), 120);
        assert_eq!(timeout_for_repair("unknown"), 120);
    }

    #[test]
    fn timeout_sfc_is_600() {
        assert_eq!(timeout_for_repair("sfc"), 600);
    }

    #[test]
    fn run_repair_unknown_returns_failure() {
        let result = run_repair_command_blocking("injected_command".to_string());
        assert!(!result.success);
        assert!(result.output.contains("inconnu"));
    }

    // Live, non-CI (ignorée par défaut) : confirme sur une vraie machine
    // Windows que run_repair_command_blocking("bcdedit_check") (lecture seule,
    // rapide) ne produit plus de mojibake sur la sortie française de bcdedit
    // (« Gestionnaire de démarrage du microprogramme » — corruption confirmée
    // avant fix via repro Rust direct).
    #[test]
    #[ignore]
    fn run_repair_bcdedit_check_no_mojibake() {
        let result = run_repair_command_blocking("bcdedit_check".to_string());
        assert!(!result.output.contains('\u{FFFD}'), "mojibake détecté : {:?}", &result.output[..result.output.len().min(300)]);
    }

    // Live, non-CI (ignorée par défaut) : confirme que check_system_health()
    // ne produit plus de mojibake sur les messages d'événements Windows réels
    // (DiskErrors) — corruption confirmée avant fix via repro Rust direct.
    #[test]
    #[ignore]
    fn check_system_health_no_mojibake() {
        let status = check_system_health_blocking();
        let bad = status.disk_errors.iter().find(|e| e.contains('\u{FFFD}'));
        assert!(bad.is_none(), "mojibake détecté dans disk_errors : {:?}", bad);
    }
}
