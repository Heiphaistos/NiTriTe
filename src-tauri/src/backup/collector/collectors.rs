//! Fonctions de collecte d'informations système
use crate::error::NiTriTeError;
use super::formatters::*;
use super::{run_ps_temp, OutputTimeout};
use std::process::Command;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

pub fn collect_installed_apps() -> Result<String, NiTriTeError> {
    let output = Command::new("winget").args(["list", "--accept-source-agreements"]).creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_drivers() -> Result<String, NiTriTeError> {
    let script = r#"
$cats = @{
    'Bluetooth'    = 'Bluetooth'
    'Net'          = 'Cartes Reseau'
    'Display'      = 'Affichage / GPU'
    'DiskDrive'    = 'Disques / SSD'
    'USB'          = 'Controleurs USB'
    'AudioEndpoint'= 'Audio'
    'Media'        = 'Multimedia'
    'HDC'          = 'Controleurs disque'
    'SCSIAdapter'  = 'Controleurs SCSI / NVMe'
    'Mouse'        = 'Souris'
    'Keyboard'     = 'Clavier'
    'HIDClass'     = 'Peripheriques HID'
    'Camera'       = 'Cameras'
    'System'       = 'Systeme'
    'Processor'    = 'Processeur'
    'Battery'      = 'Batterie'
    'Monitor'      = 'Ecrans'
    'PrintQueue'   = 'Imprimantes'
    'Biometric'    = 'Biometrique'
    'UCM'          = 'USB Type-C'
}
$all = Get-WmiObject Win32_PnPSignedDriver -ErrorAction SilentlyContinue |
    Where-Object { $_.DeviceName -and $_.DeviceName.Trim() -ne '' -and $_.DriverVersion } |
    Group-Object DeviceClass | Sort-Object Name

foreach ($group in $all) {
    $cat = if ($cats[$group.Name]) { $cats[$group.Name] }
           elseif ($group.Name)    { $group.Name }
           else                    { 'Autres' }
    Write-Output ""
    Write-Output "=== $cat ($($group.Count) pilote(s)) ==="
    foreach ($drv in ($group.Group | Sort-Object DeviceName)) {
        Write-Output "  Peripherique : $($drv.DeviceName)"
        if ($drv.Manufacturer -and $drv.Manufacturer -ne $drv.DeviceName) {
            Write-Output "  Fabricant    : $($drv.Manufacturer)"
        }
        Write-Output "  Version      : $($drv.DriverVersion)"
        if ($drv.DriverDate -and $drv.DriverDate.Length -ge 8) {
            try {
                $df = [datetime]::ParseExact($drv.DriverDate.Substring(0,8),'yyyyMMdd',$null)
                Write-Output "  Date         : $($df.ToString('dd/MM/yyyy'))"
            } catch {}
        }
        Write-Output ""
    }
}
"#;
    run_ps_temp(script)
}


pub fn collect_network_config() -> Result<String, NiTriTeError> {
    let output = Command::new("ipconfig").arg("/all").creation_flags(0x08000000).output_timeout()?;
    // ipconfig écrit en codepage OEM (CP850 sur Windows FR) : from_utf8_lossy
    // transformerait « Carte réseau », « Passerelle par défaut »… en mojibake
    // dans le fichier de sauvegarde. decode_output gère déjà les deux plateformes.
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_startup() -> Result<String, NiTriTeError> {
    let script = r#"
$items = Get-CimInstance Win32_StartupCommand -ErrorAction SilentlyContinue |
    Sort-Object Location, Name

$prev_loc = ""
foreach ($item in $items) {
    if ($item.Location -ne $prev_loc) {
        Write-Output ""
        Write-Output "=== $($item.Location) ==="
        $prev_loc = $item.Location
    }
    Write-Output "  Nom         : $($item.Name)"
    Write-Output "  Commande    : $($item.Command)"
    Write-Output "  Utilisateur : $($item.User)"
    Write-Output ""
}
"#;
    run_ps_temp(script)
}

pub fn collect_env_vars() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", "[Environment]::GetEnvironmentVariables('Machine') | ConvertTo-Json"])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_firewall_rules() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-NetFirewallRule | Select-Object -First 50 DisplayName, Direction, Action, Enabled | ConvertTo-Json"])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_browser_bookmarks(browser_subpath: &str) -> Result<String, NiTriTeError> {
    let local_app = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let bookmarks_path = std::path::PathBuf::from(&local_app)
        .join(browser_subpath)
        .join("User Data").join("Default").join("Bookmarks");

    if bookmarks_path.exists() {
        Ok(std::fs::read_to_string(bookmarks_path)?)
    } else {
        Err(NiTriTeError::System("Fichier bookmarks introuvable".into()))
    }
}

pub fn collect_windows_license() -> Result<String, NiTriTeError> {
    use crate::system::product_key::{windows_registry_key, RegistryKey};

    // Méthode 1 : clé OEM gravée dans le firmware (portables et PC de marque).
    let oem_out = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "$k=(Get-WmiObject SoftwareLicensingService -EA SilentlyContinue).OA3xOriginalProductKey; if($k -and $k.Trim().Length -gt 0){$k.Trim()} else {''}"])
        .creation_flags(0x08000000).output_timeout()?;
    let oem_key = crate::maintenance::commands::decode_output(&oem_out.stdout).trim().to_string();

    // Méthode 2 : clé du registre (DigitalProductId), décodée avec l'algorithme
    // Windows 8+ et classée : propre à la machine, ou générique.
    let reg_key = windows_registry_key();

    // Méthode 3 : slmgr /dli — statut lisible.
    let slmgr_out = Command::new("cscript")
        .args(["//nologo", &format!("{}\\System32\\slmgr.vbs", std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())), "/dli"])
        .creation_flags(0x08000000).output_timeout();
    let slmgr = if let Ok(o) = slmgr_out {
        crate::maintenance::commands::decode_output(&o.stdout).trim().to_string()
    } else { String::new() };

    // Méthode 4 : informations WMI (édition, clé partielle installée, canal, statut).
    let wmi_out = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "$OutputEncoding=[System.Text.Encoding]::UTF8;[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;Get-WmiObject SoftwareLicensingProduct -EA SilentlyContinue | Where-Object {$_.PartialProductKey -and $_.Name -like '*Windows*'} | Select-Object -First 1 | ForEach-Object { \"Edition              : \" + $_.Name; \"Cle installee (fin)  : XXXXX-XXXXX-XXXXX-XXXXX-\" + $_.PartialProductKey; \"Canal                : \" + $_.ProductKeyChannel; \"Statut               : \" + $(switch($_.LicenseStatus){0{'Non licence'} 1{'ACTIVE'} 2{'Periode de grace'} 3{'Periode de grace (materiel modifie)'} 4{'Notification'} 5{'Periode de grace etendue'} default{\"code $($_.LicenseStatus)\"}}) }"])
        .creation_flags(0x08000000).output_timeout()?;
    let wmi = crate::maintenance::commands::decode_output(&wmi_out.stdout).trim().to_string();

    let mut r = String::new();
    r.push_str("╔══════════════════════════════════════╗\n");
    r.push_str("║     LICENCE WINDOWS — INFORMATIONS   ║\n");
    r.push_str("╚══════════════════════════════════════╝\n\n");

    if !oem_key.is_empty() {
        r.push_str(&format!("Cle OEM (firmware)   : {}\n", oem_key));
        r.push_str("                       Cle du constructeur : Windows la relit seul a la reinstallation de la meme edition.\n");
    }
    match &reg_key {
        RegistryKey::Unique(k) => {
            r.push_str(&format!("Cle du registre      : {}\n", k));
            r.push_str("                       Cle propre a cette machine : A CONSERVER pour la reinstallation.\n");
        }
        RegistryKey::Generic { key, edition } => {
            r.push_str(&format!("Cle du registre      : {} (cle generique {})\n", key, edition));
            r.push_str("                       Ce n'est PAS la licence : la machine est activee par licence numerique\n");
            r.push_str("                       (liee au materiel ou au compte Microsoft) ou en volume. Rien a ressaisir :\n");
            r.push_str("                       reinstaller la meme edition et se connecter a Internet.\n");
        }
        RegistryKey::Absent => {
            if oem_key.is_empty() {
                r.push_str("Cle produit          : aucune cle lisible sur cette machine (ni firmware, ni registre).\n");
            }
        }
    }
    if !wmi.is_empty() {
        r.push('\n');
        r.push_str(&wmi);
        r.push('\n');
    }
    if !slmgr.is_empty() {
        r.push_str("\n─── Détail complet (slmgr) ───\n");
        r.push_str(&slmgr);
    }
    Ok(r)
}

pub fn collect_bitlocker_keys() -> Result<String, NiTriTeError> {
    let report = crate::system::bitlocker::collect();
    // Lecture impossible : c'est un ÉCHEC de la sauvegarde de cet élément, pas
    // un « rien à sauvegarder » — le technicien doit le voir avant de réinstaller.
    if !report.read_ok {
        return Err(NiTriTeError::System(report.error));
    }
    let mut r = String::new();
    r.push_str("╔══════════════════════════════════════╗\n");
    r.push_str("║   BITLOCKER — CLES DE RECUPERATION   ║\n");
    r.push_str("╚══════════════════════════════════════╝\n\n");
    r.push_str(&crate::system::bitlocker::render_text(&report));
    r.push_str("\nL'identifiant de cle est celui que Windows affiche sur l'ecran de recuperation BitLocker.\n");
    r.push_str("Conservez ce fichier hors du disque chiffre (cle USB, impression, compte Microsoft).\n");
    Ok(r)
}

pub fn collect_office_license() -> Result<String, NiTriTeError> {
    // Méthode 1 : clé complète dans le registre — Office 2010 et antérieurs
    // uniquement. Office 2013+ ne conserve que les 5 derniers caractères :
    // décoder son DigitalProductID donnerait une clé fausse.
    let full_keys = crate::system::product_key::office_registry_keys();

    // Méthode 2 : licences Office installées (5 derniers caractères, statut).
    let partial_out = Command::new("powershell")
        .args(["-NoProfile", "-Command", concat!(
            "$OutputEncoding=[System.Text.Encoding]::UTF8;[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;",
            "Get-WmiObject -Query \"SELECT Name,PartialProductKey,LicenseStatus,ProductKeyChannel FROM SoftwareLicensingProduct WHERE PartialProductKey IS NOT NULL\" -EA SilentlyContinue",
            " | Where-Object { $_.Name -like '*Office*' -or $_.Name -like '*Microsoft 365*' }",
            " | ForEach-Object {",
            "   \"Produit  : \" + $_.Name;",
            "   \"Cle (fin): XXXXX-XXXXX-XXXXX-XXXXX-\" + $_.PartialProductKey;",
            "   \"Canal    : \" + $_.ProductKeyChannel;",
            "   \"Statut   : \" + $(switch($_.LicenseStatus){0{'Non licence'} 1{'ACTIVE'} 2{'Periode de grace'} 3{'Periode de grace (materiel modifie)'} 4{'Notification'} 5{'Periode de grace etendue'} default{\"code $($_.LicenseStatus)\"}});",
            "   ''",
            " }"
        )])
        .creation_flags(0x08000000).output_timeout()?;
    let partial = crate::maintenance::commands::decode_output(&partial_out.stdout).trim().to_string();

    // Méthode 3 : Click-to-Run / Microsoft 365
    let c2r_out = Command::new("powershell")
        .args(["-NoProfile", "-Command", concat!(
            "$c2r=Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Office\\ClickToRun\\Configuration' -EA SilentlyContinue;",
            "if($c2r){",
              "\"Produit C2R    : \" + $c2r.ProductReleaseIds;",
              "\"Canal          : \" + $c2r.CDNBaseUrl;",
              "\"Version        : \" + $c2r.VersionToReport;",
              "\"Plateforme     : \" + $c2r.Platform;",
              "\"Langue         : \" + $c2r.ClientCulture",
            "}else{'(Office Click-to-Run non detecte)'}"
        )])
        .creation_flags(0x08000000).output_timeout()?;
    let c2r = crate::maintenance::commands::decode_output(&c2r_out.stdout).trim().to_string();

    // Méthode 4 : OSPP.VBS statut d'activation
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let mut ospp_status = String::new();
    'outer: for base in [&pf, &pf86] {
        for ver in ["Office16", "Office15", "Office14"] {
            let vbs = format!("{base}\\Microsoft Office\\{ver}\\OSPP.VBS");
            if std::path::Path::new(&vbs).exists() {
                if let Ok(o) = Command::new("cscript")
                    .args(["//nologo", &vbs, "/dstatus"])
                    .creation_flags(0x08000000).output_timeout()
                {
                    let s = crate::maintenance::commands::decode_output(&o.stdout).trim().to_string();
                    if !s.is_empty() { ospp_status = s; break 'outer; }
                }
            }
        }
    }

    let mut r = String::new();
    r.push_str("╔══════════════════════════════════════╗\n");
    r.push_str("║     LICENCE OFFICE — INFORMATIONS    ║\n");
    r.push_str("╚══════════════════════════════════════╝\n\n");
    r.push_str("─── Clé produit complète (Office 2010 et antérieurs) ───\n");
    if full_keys.is_empty() {
        r.push_str("Aucune clé complète dans le registre.\n");
        r.push_str("Office 2013, 2016, 2019, 2021 et Microsoft 365 ne conservent que les 5 derniers caractères :\n");
        r.push_str("la clé complète se retrouve sur la carte d'achat ou dans le compte Microsoft (account.microsoft.com/services).\n");
    } else {
        for k in &full_keys {
            r.push_str(&format!("Produit  : {} (version {})\nCle      : {}\n\n", k.product, k.version, k.key));
        }
    }
    r.push_str("\n─── Licences Office installées ───\n");
    r.push_str(if partial.is_empty() { "(Aucune licence Office enregistrée dans Windows)" } else { &partial });
    r.push_str("\n\n─── Office Click-to-Run / Microsoft 365 ───\n");
    r.push_str(&c2r);
    if !ospp_status.is_empty() {
        r.push_str("\n\n─── Statut d'activation (OSPP) ───\n");
        r.push_str(&ospp_status);
    }
    Ok(r)
}

pub fn collect_installed_fonts() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "(Get-ItemProperty 'HKLM:\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts' | Get-Member -MemberType NoteProperty | Select-Object Name).Name | Sort-Object | ConvertTo-Json"])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_scheduled_tasks() -> Result<String, NiTriTeError> {
    let script = r#"
$tasks = Get-ScheduledTask -ErrorAction SilentlyContinue |
    Where-Object { $_.State -ne 'Disabled' -and $_.TaskPath -notmatch '\\Microsoft\\' } |
    Sort-Object TaskPath, TaskName

$prev_path = ""
foreach ($t in $tasks) {
    $path = if ($t.TaskPath -and $t.TaskPath -ne '\') { $t.TaskPath.TrimEnd('\') } else { "Racine" }
    if ($path -ne $prev_path) {
        Write-Output ""
        Write-Output "=== Dossier : $path ==="
        $prev_path = $path
    }
    $etat = switch ($t.State) {
        'Ready'   { 'Pret' }
        'Running' { 'En cours' }
        'Queued'  { 'En attente' }
        default   { $t.State }
    }
    Write-Output "  Tache       : $($t.TaskName)"
    Write-Output "  Etat        : $etat"
    if ($t.Description -and $t.Description.Trim() -ne '') {
        $desc = $t.Description.Trim() -replace '\r?\n', ' '
        if ($desc.Length -gt 120) { $desc = $desc.Substring(0,120) + '...' }
        Write-Output "  Description : $desc"
    }
    # Déclencheur simplifié
    $trig = $t.Triggers | Select-Object -First 1
    if ($trig) {
        $type = $trig.CimClass.CimClassName -replace 'MSFT_Task','' -replace 'Trigger',''
        Write-Output "  Declencheur : $type"
    }
    Write-Output ""
}
if (-not $tasks) { Write-Output "Aucune tache planifiee active (hors Microsoft) trouvee." }
"#;
    run_ps_temp(script)
}

pub fn collect_windows_features() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "Get-WindowsOptionalFeature -Online -ErrorAction SilentlyContinue | Where-Object {$_.State -eq 'Enabled'} | Select-Object FeatureName | ConvertTo-Json"])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_folder_sizes() -> Result<String, NiTriTeError> {
    // Sortie directement formatée en Mo/Go — pas de JSON brut
    let script = concat!(
        "Get-ChildItem C:\\ -Directory -EA SilentlyContinue",
        " | ForEach-Object {",
        "   $bytes = (Get-ChildItem $_.FullName -Recurse -EA SilentlyContinue | Measure-Object Length -Sum).Sum;",
        "   $bytes = if($bytes){[long]$bytes}else{0};",
        "   $taille = if($bytes -ge 1073741824){ \"{0:N2} Go\" -f ($bytes/1GB) }",
        "             elseif($bytes -ge 1048576){ \"{0:N0} Mo\" -f ($bytes/1MB) }",
        "             elseif($bytes -ge 1024){ \"{0:N0} Ko\" -f ($bytes/1KB) }",
        "             else{ \"$bytes o\" };",
        "   [PSCustomObject]@{Dossier=$_.Name; Taille=$taille; TailleBytes=$bytes}",
        " }",
        " | Sort-Object TailleBytes -Descending",
        " | Select-Object -First 30",
        " | ForEach-Object { \"{0,-40} {1}\" -f $_.Dossier, $_.Taille }"
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_desktop_files() -> Result<String, NiTriTeError> {
    let desktop = std::env::var("USERPROFILE").unwrap_or_default();
    let desktop_path = std::path::PathBuf::from(&desktop).join("Desktop");
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&desktop_path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            files.push(format!("{} ({})", name, format_size(size)));
        }
    }
    Ok(files.join("\n"))
}

pub fn collect_system_components() -> Result<String, NiTriTeError> {
    let script = r#"
# === SYSTEME ===
$cs = Get-WmiObject Win32_ComputerSystem -EA SilentlyContinue
$os = Get-WmiObject Win32_OperatingSystem -EA SilentlyContinue
Write-Output "=== INFORMATIONS SYSTEME ==="
if ($cs) {
    Write-Output "  Fabricant PC    : $($cs.Manufacturer)"
    Write-Output "  Modele PC       : $($cs.Model)"
    Write-Output "  Nom machine     : $($cs.Name)"
}
if ($os) {
    Write-Output "  Systeme         : $($os.Caption) $($os.OSArchitecture)"
    Write-Output "  Build           : $($os.BuildNumber)"
}
Write-Output ""

# === CPU ===
$cpu = Get-WmiObject Win32_Processor -EA SilentlyContinue | Select-Object -First 1
Write-Output "=== PROCESSEUR (CPU) ==="
if ($cpu) {
    Write-Output "  Modele          : $($cpu.Name.Trim())"
    Write-Output "  Coeurs          : $($cpu.NumberOfCores)"
    Write-Output "  Threads         : $($cpu.NumberOfLogicalProcessors)"
    $ghz = [math]::Round($cpu.MaxClockSpeed / 1000.0, 2)
    Write-Output "  Frequence       : $($cpu.MaxClockSpeed) MHz ($ghz GHz)"
    if ($cpu.L2CacheSize -gt 0) {
        $l2 = [math]::Round($cpu.L2CacheSize / 1024.0, 1)
        Write-Output "  Cache L2        : $l2 Mo"
    }
    if ($cpu.L3CacheSize -gt 0) {
        $l3 = [math]::Round($cpu.L3CacheSize / 1024.0, 1)
        Write-Output "  Cache L3        : $l3 Mo"
    }
    Write-Output "  Socket          : $($cpu.SocketDesignation)"
    $arch = switch ($cpu.Architecture) { 0 { 'x86' } 9 { 'x64 (AMD64)' } 12 { 'ARM64' } default { $cpu.Architecture } }
    Write-Output "  Architecture    : $arch"
}
Write-Output ""

# === GPU ===
Write-Output "=== CARTE(S) GRAPHIQUE(S) ==="
$gpus = Get-WmiObject Win32_VideoController -EA SilentlyContinue
foreach ($gpu in $gpus) {
    Write-Output "  Modele          : $($gpu.Name)"
    # VRAM via registre 64-bit (QWORD) — WMI AdapterRAM est limité à 32 bits (max ~4 Go)
    $vramBytes = $null
    try {
        $adPaths = Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}" -EA SilentlyContinue |
                   Where-Object { $_.PSChildName -match '^\d{4}$' }
        foreach ($ap in $adPaths) {
            $qw = (Get-ItemProperty $ap.PSPath -EA SilentlyContinue).'HardwareInformation.qwMemorySize'
            if ($qw -and [long]$qw -gt 0) { $vramBytes = [long]$qw; break }
        }
    } catch {}
    if ($vramBytes -and $vramBytes -gt 0) {
        $vram = "$([math]::Round($vramBytes / 1GB, 1)) Go"
        Write-Output "  VRAM            : $vram"
    } elseif ($gpu.AdapterRAM -and $gpu.AdapterRAM -gt 0) {
        $mb = [math]::Round($gpu.AdapterRAM / 1MB)
        $vram = if ($mb -ge 1024) { "$([math]::Round($mb/1024.0,1)) Go" } else { "$mb Mo" }
        Write-Output "  VRAM (approx)   : $vram"
    }
    Write-Output "  Version pilote  : $($gpu.DriverVersion)"
    if ($gpu.CurrentHorizontalResolution) {
        Write-Output "  Resolution      : $($gpu.CurrentHorizontalResolution) x $($gpu.CurrentVerticalResolution)"
    }
    Write-Output ""
}

# === RAM ===
Write-Output "=== MEMOIRE RAM ==="
$ramList = Get-WmiObject Win32_PhysicalMemory -EA SilentlyContinue
$ramTotal = ($ramList | Measure-Object Capacity -Sum).Sum
if ($ramTotal) {
    Write-Output "  Total           : $([math]::Round($ramTotal/1GB,1)) Go"
}
foreach ($stick in $ramList) {
    $slot = if ($stick.DeviceLocator) { $stick.DeviceLocator } else { 'Slot inconnu' }
    $cap  = [math]::Round($stick.Capacity / 1GB, 1)
    $type = switch ($stick.SMBIOSMemoryType) {
        26 { 'DDR4' } 34 { 'DDR5' } 24 { 'DDR3' } 21 { 'DDR2' } 20 { 'DDR' } default { 'RAM' }
    }
    $speed = if ($stick.ConfiguredClockSpeed -gt 0) { $stick.ConfiguredClockSpeed }
             elseif ($stick.Speed -gt 0) { $stick.Speed } else { 0 }
    $speedStr = if ($speed -gt 0) { " @ $speed MHz" } else { '' }
    Write-Output "  $slot          : $cap Go $type$speedStr"
}
Write-Output ""

# === STOCKAGE ===
Write-Output "=== STOCKAGE (SSD / HDD) ==="
# Essai Get-PhysicalDisk (Storage module), repli sur Win32_DiskDrive
$disks = $null
try { $disks = Get-PhysicalDisk -ErrorAction Stop } catch {}
if ($disks) {
    foreach ($d in ($disks | Sort-Object DeviceId)) {
        $type = switch ($d.MediaType) {
            'SSD' { 'SSD' } 'HDD' { 'Disque dur (HDD)' } 'SCM' { 'Storage Class Memory' } default { $d.MediaType }
        }
        $size = if ($d.Size -ge 1GB) { "$([math]::Round($d.Size/1GB,1)) Go" } else { "$([math]::Round($d.Size/1MB,0)) Mo" }
        Write-Output "  $($d.FriendlyName)"
        Write-Output "    Type            : $type"
        Write-Output "    Capacite        : $size"
        Write-Output "    Sante           : $($d.HealthStatus)"
        Write-Output ""
    }
} else {
    foreach ($d in (Get-WmiObject Win32_DiskDrive -EA SilentlyContinue | Sort-Object Index)) {
        $size = if ($d.Size -ge 1GB) { "$([math]::Round($d.Size/1GB,1)) Go" } else { "$([math]::Round($d.Size/1MB,0)) Mo" }
        Write-Output "  $($d.Model)"
        Write-Output "    Interface       : $($d.InterfaceType)"
        Write-Output "    Capacite        : $size"
        Write-Output ""
    }
}

# === CARTE MERE ===
Write-Output "=== CARTE MERE ==="
$mb = Get-WmiObject Win32_BaseBoard -EA SilentlyContinue
if ($mb) {
    Write-Output "  Fabricant       : $($mb.Manufacturer)"
    Write-Output "  Modele          : $($mb.Product)"
    $sn = if ($mb.SerialNumber -and $mb.SerialNumber -notmatch 'Default|None|To Be|N/A|^\s*$') { $mb.SerialNumber } else { 'Non disponible' }
    Write-Output "  Numero de serie : $sn"
}
Write-Output ""

# === BIOS ===
Write-Output "=== BIOS / UEFI ==="
$bios = Get-WmiObject Win32_BIOS -EA SilentlyContinue
if ($bios) {
    Write-Output "  Fabricant       : $($bios.Manufacturer)"
    Write-Output "  Version         : $($bios.SMBIOSBIOSVersion)"
    if ($bios.ReleaseDate -and $bios.ReleaseDate.Length -ge 8) {
        try {
            $bd = [datetime]::ParseExact($bios.ReleaseDate.Substring(0,8), 'yyyyMMdd', $null)
            Write-Output "  Date            : $($bd.ToString('dd/MM/yyyy'))"
        } catch {}
    }
}
"#;
    run_ps_temp(script)
}

/// Profils Wi-Fi enregistrés, avec leur mot de passe.
///
/// Passe par `netsh wlan export profile key=clear`, qui écrit un fichier XML
/// par profil : nom du réseau, sécurité et mot de passe y sont des champs
/// fixes, identiques dans toutes les langues de Windows. L'ancienne méthode
/// lisait le texte traduit de `netsh wlan show profile` (« Contenu de la
/// clé »…) et manquait des mots de passe selon la langue ou l'encodage.
/// Les fichiers XML, qui contiennent les mots de passe en clair, sont écrits
/// dans un dossier temporaire privé puis supprimés.
pub fn collect_wifi_passwords() -> Result<String, NiTriTeError> {
    let dir = std::env::temp_dir().join(format!("nitrite_wifi_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir)
        .map_err(|e| NiTriTeError::System(format!("Dossier temporaire Wi-Fi : {e}")))?;
    let dir_str = dir.to_string_lossy().to_string();

    let export = Command::new("netsh")
        .args(["wlan", "export", "profile", "key=clear", &format!("folder={dir_str}")])
        .creation_flags(0x08000000)
        .output_timeout();

    let mut profiles: Vec<WifiProfile> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("xml")).unwrap_or(false) {
                if let Ok(bytes) = std::fs::read(&path) {
                    if let Some(p) = parse_wifi_profile_xml(&String::from_utf8_lossy(&bytes)) {
                        profiles.push(p);
                    }
                }
            }
        }
    }
    // Les mots de passe en clair ne restent jamais sur le disque.
    let _ = std::fs::remove_dir_all(&dir);

    let export = export.map_err(|e| NiTriTeError::System(format!("netsh wlan : {e}")))?;
    if profiles.is_empty() {
        let msg = crate::maintenance::commands::decode_output(&export.stdout).trim().to_string();
        if export.status.success() || msg.is_empty() {
            return Ok("Aucun profil Wi-Fi enregistré sur cette machine.".into());
        }
        // Service WLAN arrêté, pas de carte Wi-Fi : on rapporte le message de Windows.
        return Ok(format!("Aucun profil Wi-Fi exporté. Réponse de Windows : {msg}"));
    }

    profiles.sort_by_key(|p| p.name.to_lowercase());
    // Un même réseau est exporté une fois par carte Wi-Fi.
    profiles.dedup();
    let mut out = String::new();
    for p in &profiles {
        out.push_str(&format!("Reseau       : {}\n", p.name));
        out.push_str(&format!("Securite     : {}\n", if p.authentication.is_empty() { "inconnue" } else { &p.authentication }));
        match (&p.key, p.key_protected) {
            (Some(k), false) => out.push_str(&format!("Mot de passe : {}\n", k)),
            (Some(_), true) => out.push_str("Mot de passe : présent mais chiffré par Windows (relancer NiTriTe en administrateur)\n"),
            (None, _) => out.push_str(if p.authentication.eq_ignore_ascii_case("open") {
                "Mot de passe : aucun (réseau ouvert)\n"
            } else {
                "Mot de passe : non stocké dans le profil (réseau d'entreprise 802.1X ou portail)\n"
            }),
        }
        out.push('\n');
    }
    out.push_str(&format!("{} profil(s) Wi-Fi exporté(s).\n", profiles.len()));
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WifiProfile {
    pub name: String,
    pub authentication: String,
    /// Mot de passe tel que stocké. `None` si le profil n'en contient pas.
    pub key: Option<String>,
    /// Le mot de passe est resté chiffré (export sans droits suffisants).
    pub key_protected: bool,
}

/// Contenu de la première balise `<tag>…</tag>`, entités XML décodées.
fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let a = xml.find(&open)? + open.len();
    let b = xml[a..].find(&close)? + a;
    Some(
        xml[a..b]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// Lit un profil exporté par `netsh wlan export profile`.
pub(crate) fn parse_wifi_profile_xml(xml: &str) -> Option<WifiProfile> {
    let name = xml_tag(xml, "name")?;
    if name.is_empty() {
        return None;
    }
    Some(WifiProfile {
        name,
        authentication: xml_tag(xml, "authentication").unwrap_or_default(),
        key: xml_tag(xml, "keyMaterial"),
        key_protected: xml_tag(xml, "protected").map(|p| p.trim().eq_ignore_ascii_case("true")).unwrap_or(false),
    })
}

pub fn collect_registry_export() -> Result<String, NiTriTeError> {
    // Export partiel du registre HKCU (Software uniquement, taille limitee)
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -ErrorAction SilentlyContinue | ConvertTo-Json; Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\User Shell Folders' -ErrorAction SilentlyContinue | ConvertTo-Json"])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_suspicious_processes() -> Result<String, NiTriTeError> {
    // Sortie formatée directement (plus besoin de json_to_readable pour ce collecteur)
    let script = concat!(
        "Get-Process -EA SilentlyContinue",
        " | Where-Object { $_.Path -and $_.Path -notmatch 'Windows|Microsoft|System32|SysWOW64|Program Files' }",
        " | ForEach-Object {",
        "   $mem = $_.WorkingSet64;",
        "   $memStr = if($mem -ge 1073741824){ \"{0:N2} Go\" -f ($mem/1GB) }",
        "             elseif($mem -ge 1048576){ \"{0:N0} Mo\" -f ($mem/1MB) }",
        "             else{ \"{0:N0} Ko\" -f ($mem/1KB) };",
        "   [PSCustomObject]@{Processus=$_.ProcessName; PID=$_.Id; Memoire=$memStr; Chemin=$_.Path}",
        " }",
        " | Sort-Object {$_.Memoire} -Descending",
        " | Select-Object -First 30",
        " | ForEach-Object { \"$($_.Processus) (PID $($_.PID)) — $($_.Memoire)`n  Chemin : $($_.Chemin)\n\" }"
    );
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .creation_flags(0x08000000).output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}


pub fn collect_winget_export() -> Result<String, NiTriTeError> {
    let tmp = std::env::temp_dir().join("nitrite_winget_export.json");
    let _ = Command::new("winget")
        .args(["export", "-o", tmp.to_str().unwrap_or(""), "--accept-source-agreements"])
        .creation_flags(0x08000000)
        .output_timeout();
    if tmp.exists() {
        let content = std::fs::read_to_string(&tmp)?;
        let _ = std::fs::remove_file(&tmp);
        Ok(content)
    } else {
        Err(NiTriTeError::System("winget export échoué".into()))
    }
}

pub fn collect_network_shares() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "Get-SmbShare | Select-Object Name, Path, Description | Format-Table -AutoSize | Out-String"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_hosts_file() -> Result<String, NiTriTeError> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let hosts = std::path::PathBuf::from(root).join(r"System32\drivers\etc\hosts");
    if hosts.exists() {
        Ok(std::fs::read_to_string(hosts)?)
    } else {
        Err(NiTriTeError::System("Fichier hosts introuvable".into()))
    }
}

pub fn collect_ssh_keys() -> Result<String, NiTriTeError> {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let ssh_dir = std::path::PathBuf::from(&home).join(".ssh");
    let mut lines = vec![format!("Dossier : {}", ssh_dir.display())];
    if ssh_dir.exists() {
        for entry in std::fs::read_dir(&ssh_dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            lines.push(format!("  {} ({})", name, format_size(size)));
        }
    } else {
        lines.push("Dossier .ssh introuvable".into());
    }
    Ok(lines.join("\n"))
}

pub fn collect_pip_packages() -> Result<String, NiTriTeError> {
    let output = Command::new("pip")
        .args(["freeze"])
        .creation_flags(0x08000000)
        .output_timeout()
        .or_else(|_| Command::new("pip3").args(["freeze"]).creation_flags(0x08000000).output_timeout())?;
    let s = crate::maintenance::commands::decode_output(&output.stdout);
    if s.trim().is_empty() {
        Err(NiTriTeError::System("pip non disponible ou aucun package installé".into()))
    } else {
        Ok(s)
    }
}

pub fn collect_vscode_extensions() -> Result<String, NiTriTeError> {
    let output = Command::new("code")
        .args(["--list-extensions"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    let s = crate::maintenance::commands::decode_output(&output.stdout);
    if s.trim().is_empty() {
        Err(NiTriTeError::System("VSCode non disponible ou aucune extension".into()))
    } else {
        Ok(s)
    }
}

pub fn collect_wsl_config() -> Result<String, NiTriTeError> {
    let output = Command::new("wsl")
        .args(["--list", "--verbose"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    let mut content = crate::maintenance::commands::decode_output(&output.stdout);
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let wslconfig = std::path::PathBuf::from(&home).join(".wslconfig");
    if wslconfig.exists() {
        if let Ok(cfg) = std::fs::read_to_string(&wslconfig) {
            content.push_str("\n\n--- .wslconfig ---\n");
            content.push_str(&cfg);
        }
    }
    Ok(content)
}

pub fn collect_powershell_profile() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "if (Test-Path $PROFILE) { \"=== \" + $PROFILE + \" ===\"; Get-Content $PROFILE } else { 'Profil inexistant : ' + $PROFILE }"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_power_plans() -> Result<String, NiTriTeError> {
    let output = Command::new("powercfg")
        .args(["/list"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_printer_config() -> Result<String, NiTriTeError> {
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command",
            "Get-Printer | Select-Object Name, PortName, DriverName, PrinterStatus | Format-Table -AutoSize | Out-String"])
        .creation_flags(0x08000000)
        .output_timeout()?;
    Ok(crate::maintenance::commands::decode_output(&output.stdout))
}

pub fn collect_battery() -> Result<String, NiTriTeError> {
    let batteries = crate::system::battery::collect().map_err(NiTriTeError::System)?;
    if batteries.is_empty() {
        return Ok("Aucune batterie détectée sur ce système.".into());
    }
    let na = || "non communiqué".to_string();
    let mut out = String::new();
    for (i, b) in batteries.iter().enumerate() {
        out.push_str(&format!("=== Batterie {} : {} ===\n", i + 1, b.name));
        out.push_str(&format!("Diagnostic            : {}\n", b.verdict));
        out.push_str(&format!("Conseil               : {}\n", b.advice));
        out.push_str(&format!("Statut                : {}\n", b.status));
        out.push_str(&format!("Charge actuelle       : {} %\n", b.estimated_charge_remaining));
        out.push_str(&format!("Autonomie             : {}\n", b.estimated_run_time));
        out.push_str(&format!("Santé                 : {}\n", b.battery_health_percent.map(|h| format!("{h:.1} %")).unwrap_or_else(na)));
        out.push_str(&format!("Usure                 : {}\n", match (b.wear_percent, b.wear_mwh) {
            (Some(p), Some(m)) => format!("{p:.1} % ({m} mWh perdus)"),
            _ => na(),
        }));
        out.push_str(&format!("Capacité de conception: {}\n", if b.design_capacity > 0 { format!("{} mWh", b.design_capacity) } else { na() }));
        out.push_str(&format!("Capacité pleine charge: {}\n", if b.full_charge_capacity > 0 { format!("{} mWh", b.full_charge_capacity) } else { na() }));
        out.push_str(&format!("Capacité restante     : {}\n", b.remaining_capacity_mwh.map(|v| format!("{v} mWh")).unwrap_or_else(na)));
        out.push_str(&format!("Cycles de charge      : {}\n", b.cycle_count.map(|c| c.to_string()).unwrap_or_else(na)));
        out.push_str(&format!("Tension               : {}\n", b.voltage_mv.map(|v| format!("{:.2} V", v as f64 / 1000.0)).unwrap_or_else(na)));
        if let Some(r) = b.charge_rate_mw { out.push_str(&format!("Puissance de charge   : {:.1} W\n", r as f64 / 1000.0)); }
        if let Some(r) = b.discharge_rate_mw { out.push_str(&format!("Puissance consommée   : {:.1} W\n", r as f64 / 1000.0)); }
        out.push_str(&format!("Chimie                : {}\n", b.chemistry));
        out.push_str(&format!("Fabricant             : {}\n", if b.manufacturer.is_empty() { na() } else { b.manufacturer.clone() }));
        out.push_str(&format!("Numéro de série       : {}\n", if b.serial_number.is_empty() { na() } else { b.serial_number.clone() }));
        out.push_str(&format!("Date de fabrication   : {}\n", if b.manufacture_date.is_empty() { na() } else { b.manufacture_date.clone() }));
        out.push_str(&format!("Source des capacités  : {}\n\n", b.capacity_source));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
	<name>Livebox-A1B2 &amp; Invités</name>
	<SSIDConfig><SSID><hex>4C697665</hex><name>Livebox-A1B2 &amp; Invités</name></SSID></SSIDConfig>
	<MSM><security>
		<authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>
		<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>m0t&lt;de&gt;p@sse &quot;été&quot;</keyMaterial></sharedKey>
	</security></MSM>
</WLANProfile>"#;

    #[test]
    fn wifi_profile_gives_exact_name_and_password() {
        let p = parse_wifi_profile_xml(PROFILE).unwrap();
        assert_eq!(p.name, "Livebox-A1B2 & Invités");
        assert_eq!(p.authentication, "WPA2PSK");
        assert_eq!(p.key.as_deref(), Some("m0t<de>p@sse \"été\""), "caractères spéciaux restitués tels quels");
        assert!(!p.key_protected);
    }

    #[test]
    fn wifi_open_and_protected_profiles() {
        let open = "<WLANProfile><name>Gare</name><authentication>open</authentication></WLANProfile>";
        let p = parse_wifi_profile_xml(open).unwrap();
        assert_eq!(p.key, None, "pas de mot de passe inventé pour un réseau ouvert");
        let prot = PROFILE.replace("<protected>false</protected>", "<protected>true</protected>");
        assert!(parse_wifi_profile_xml(&prot).unwrap().key_protected);
        assert!(parse_wifi_profile_xml("<x/>").is_none());
    }
}
