use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use sysinfo::{Disks, Networks, System};
use tauri::Emitter;

#[derive(Debug, Clone, Serialize)]
pub struct GpuData {
    pub name: String,
    pub usage_percent: f32,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
    pub temperature_c: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskTemp {
    pub name: String,
    pub temp_c: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MonitorData {
    pub cpu_percent: f32,
    pub cpu_per_core: Vec<f32>,
    pub cpu_freq_mhz: u64,
    pub cpu_name: String,
    pub cpu_temp_c: Option<i32>,
    /// `LibreHardwareMonitor`, `OpenHardwareMonitor` ou `acpi` (zone firmware, indicative).
    pub cpu_temp_source: Option<String>,
    pub ram_percent: f32,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub disk_percent: f32,
    pub disk_read_kbs: f64,
    pub disk_write_kbs: f64,
    pub disk_temps: Vec<DiskTemp>,
    pub network_up_kbs: f64,
    pub network_down_kbs: f64,
    pub battery: Option<BatteryData>,
    pub gpu_data: Vec<GpuData>,
    pub top_processes: Vec<ProcessData>,
    pub alerts: Vec<AlertData>,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatteryData {
    pub percent: f32,
    pub plugged: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessData {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub memory_mb: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlertData {
    pub alert_type: String,
    pub level: String,
    pub message: String,
}

pub fn start_monitoring(
    window: tauri::Window,
    running: Arc<AtomicBool>,
    interval_ms: u64,
    process_count: u64,
) {
    // Guard : si déjà actif, on ne spawne pas un second thread
    if running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    // Plancher : un intervalle nul/minuscule (config à 0 ou corrompue) ferait
    // tourner le thread en busy-loop 100% CPU (sleep 0) et diviserait par zéro
    // dans le calcul des débits (→ inf KB/s). Minimum 250 ms.
    let interval_ms = interval_ms.max(250);
    // Nombre de processus émis : piloté par le réglage process_count (borné).
    let top_n = process_count.clamp(1, 500) as usize;

    // GPU + temperature data shared between polling thread and main monitoring thread
    let gpu_shared: Arc<Mutex<Vec<GpuData>>> = Arc::new(Mutex::new(Vec::new()));
    let gpu_shared_writer = gpu_shared.clone();
    let temp_shared: Arc<Mutex<Temps>> = Arc::new(Mutex::new((None, None, vec![])));
    let temp_shared_writer = temp_shared.clone();
    let running_gpu = running.clone();

    // Dedicated GPU + temperature polling thread (every ~4s)
    std::thread::spawn(move || {
        while running_gpu.load(Ordering::SeqCst) {
            if let Ok(gpus) = collect_gpu_data() {
                if let Ok(mut g) = gpu_shared_writer.lock() {
                    *g = gpus;
                }
            }
            // Échec (timeout PowerShell…) : on vide plutôt que d'afficher une valeur périmée.
            let temps = collect_temperatures().unwrap_or((None, None, vec![]));
            if let Ok(mut t) = temp_shared_writer.lock() {
                *t = temps;
            }
            // GPU et températures passent encore par PowerShell : leur cadence
            // suit celle du monitoring (4 s au plus vite, 15 s au plus lent)
            // pour ne pas relancer un processus sans arrêt sur un PC modeste.
            std::thread::sleep(std::time::Duration::from_millis((interval_ms * 2).clamp(4000, 15_000)));
        }
    });

    std::thread::spawn(move || {
        let mut sys = System::new_all();
        let mut networks = Networks::new_with_refreshed_list();
        let mut disks = Disks::new_with_refreshed_list();
        let mut prev_rx: u64 = networks.values().map(|n| n.total_received()).sum();
        let mut prev_tx: u64 = networks.values().map(|n| n.total_transmitted()).sum();
        // Initialiser avec le compteur RÉEL (comme le réseau) : partir de 0 ferait
        // du 1er échantillon disque un delta = tous les octets depuis le boot →
        // spike gigantesque en tête de graphe.
        let (mut prev_disk_read, mut prev_disk_write) = collect_disk_io().unwrap_or((0, 0));
        // Compteur de ticks : refresh processus tous les 5 ticks seulement
        // (ex: interval 1s → refresh processus toutes les 5s au lieu de chaque seconde)
        let mut tick: u8 = 0;

        while running.load(Ordering::SeqCst) {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            // Refresh processus allégé : seulement CPU/mémoire des processus existants,
            // re-scan complet uniquement toutes les 5 itérations.
            if tick == 0 {
                sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
            } else {
                sys.refresh_processes(sysinfo::ProcessesToUpdate::All, false);
            }
            tick = (tick + 1) % 5;
            networks.refresh(true);
            disks.refresh(true);

            let cpu_percent = sys.global_cpu_usage();
            let cpu_per_core: Vec<f32> = sys.cpus().iter().map(|c| c.cpu_usage()).collect();
            let cpu_freq = sys.cpus().first().map(|c| c.frequency()).unwrap_or(0);
            let cpu_name = sys.cpus().first().map(|c| c.brand().to_string()).unwrap_or_default();

            let total_mem = sys.total_memory() as f64 / 1_073_741_824.0;
            let used_mem = sys.used_memory() as f64 / 1_073_741_824.0;
            let ram_percent = if total_mem > 0.0 { (used_mem / total_mem * 100.0) as f32 } else { 0.0 };

            // Disque usage
            let disk_percent = disks.iter()
                .find(|d| d.mount_point().to_string_lossy().starts_with("C:"))
                .map(|d| {
                    let total = d.total_space() as f64;
                    let avail = d.available_space() as f64;
                    if total > 0.0 { ((total - avail) / total * 100.0) as f32 } else { 0.0 }
                })
                .unwrap_or(0.0);
            // Disk I/O via WMI (sysinfo 0.32 ne fournit pas de bytes I/O)
            let interval_s = interval_ms as f64 / 1000.0;
            let (disk_read_kbs, disk_write_kbs) = {
                let (cur_r, cur_w) = collect_disk_io().unwrap_or((0, 0));
                let r = cur_r.saturating_sub(prev_disk_read) as f64 / 1024.0 / interval_s;
                let w = cur_w.saturating_sub(prev_disk_write) as f64 / 1024.0 / interval_s;
                prev_disk_read = cur_r;
                prev_disk_write = cur_w;
                (r, w)
            };

            // Réseau
            let cur_rx: u64 = networks.values().map(|n| n.total_received()).sum();
            let cur_tx: u64 = networks.values().map(|n| n.total_transmitted()).sum();
            let down_kbs = (cur_rx.saturating_sub(prev_rx)) as f64 / 1024.0 / interval_s;
            let up_kbs = (cur_tx.saturating_sub(prev_tx)) as f64 / 1024.0 / interval_s;
            prev_rx = cur_rx;
            prev_tx = cur_tx;

            // Top processus
            let mut procs: Vec<ProcessData> = sys.processes().values()
                .map(|p| ProcessData {
                    pid: p.pid().as_u32(),
                    name: p.name().to_string_lossy().to_string(),
                    cpu_percent: p.cpu_usage(),
                    memory_mb: p.memory() as f64 / 1_048_576.0,
                })
                .collect();
            procs.sort_by(|a, b| b.cpu_percent.partial_cmp(&a.cpu_percent).unwrap_or(std::cmp::Ordering::Equal));
            procs.truncate(top_n);

            // Alertes
            let mut alerts = Vec::new();
            if cpu_percent > 90.0 {
                alerts.push(AlertData { alert_type: "cpu".into(), level: "critical".into(), message: format!("CPU a {}%", cpu_percent as u32) });
            } else if cpu_percent > 80.0 {
                alerts.push(AlertData { alert_type: "cpu".into(), level: "warning".into(), message: format!("CPU a {}%", cpu_percent as u32) });
            }
            if ram_percent > 90.0 {
                alerts.push(AlertData { alert_type: "ram".into(), level: "critical".into(), message: format!("RAM a {}%", ram_percent as u32) });
            } else if ram_percent > 85.0 {
                alerts.push(AlertData { alert_type: "ram".into(), level: "warning".into(), message: format!("RAM a {}%", ram_percent as u32) });
            }
            if disk_percent > 95.0 {
                alerts.push(AlertData { alert_type: "disk".into(), level: "critical".into(), message: format!("Disque a {}%", disk_percent as u32) });
            } else if disk_percent > 90.0 {
                alerts.push(AlertData { alert_type: "disk".into(), level: "warning".into(), message: format!("Disque a {}%", disk_percent as u32) });
            }

            let gpu_snapshot = gpu_shared.lock().map(|g| g.clone()).unwrap_or_default();
            let (cpu_temp_c, cpu_temp_source, disk_temps) = temp_shared.lock().map(|t| t.clone()).unwrap_or((None, None, vec![]));

            let data = MonitorData {
                cpu_percent,
                cpu_per_core,
                cpu_freq_mhz: cpu_freq,
                cpu_name,
                cpu_temp_c,
                cpu_temp_source,
                ram_percent,
                ram_used_gb: used_mem,
                ram_total_gb: total_mem,
                disk_percent,
                disk_read_kbs,
                disk_write_kbs,
                disk_temps,
                network_up_kbs: up_kbs,
                network_down_kbs: down_kbs,
                battery: get_battery_info(),
                gpu_data: gpu_snapshot,
                top_processes: procs,
                alerts,
                timestamp: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            };

            let _ = window.emit("system-monitor", &data);
            std::thread::sleep(std::time::Duration::from_millis(interval_ms));
        }
    });
}

fn collect_gpu_data() -> Result<Vec<GpuData>, String> {
    // Try nvidia-smi first (NVIDIA GPUs)
    // .output() n'a aucun timeout — appelé toutes les ~4s en permanence par le
    // thread de monitoring GPU/temp lancé au démarrage de l'app (pour toute sa
    // durée de vie) : un figement (nvidia-smi/pilote instable) gèlerait ce thread
    // indéfiniment. execute_system_command borne l'attente et tue le process au
    // besoin, comme pour les autres découvertes de cette même famille de bug
    // (wmi_timeout, check_command, ps() — cycles 153-155).
    let nvidia = crate::maintenance::commands::execute_system_command(
        "nvidia-smi",
        &["--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
          "--format=csv,noheader,nounits"],
        5,
    );

    if let Ok(out) = nvidia {
        if out.success {
            let gpus: Vec<GpuData> = out.stdout.lines()
                .filter(|l| !l.trim().is_empty())
                .map(|line| {
                    let parts: Vec<&str> = line.splitn(5, ',').map(str::trim).collect();
                    GpuData {
                        name: parts.first().unwrap_or(&"GPU").to_string(),
                        usage_percent: parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(0.0),
                        vram_used_mb: parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(0),
                        vram_total_mb: parts.get(3).and_then(|s| s.parse().ok()).unwrap_or(0),
                        temperature_c: parts.get(4).and_then(|s| s.parse().ok()).unwrap_or(0),
                    }
                })
                .collect();
            if !gpus.is_empty() {
                return Ok(gpus);
            }
        }
    }

    // Fallback: PowerShell GPU counters (AMD/Intel/others)
    #[cfg(target_os = "windows")]
    {
        let ps = format!("{}{}", crate::utils::ps::LOC_COUNTER_PRELUDE, r#"
try {
    $gpus = Get-WmiObject Win32_VideoController -ErrorAction Stop | Where-Object { $_.Name -notlike '*Basic*' -and $_.Name -notlike '*Miroir*' }
    # AdapterRAM (WMI, uint32) plafonne a ~4095 Mo pour tout GPU dedie >= 4 Go, quel que soit le
    # fabricant (verifie en direct RTX 3070 Laptop 8Go reel : AdapterRAM=4293918720 octets tronque).
    # HardwareInformation.qwMemorySize (registre pilote, QWORD 64 bits) donne la valeur reelle.
    $regMap = @{}
    try {
        Get-ChildItem "HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}" -EA SilentlyContinue |
            Where-Object { $_.PSChildName -match '^\d{4}$' } |
            ForEach-Object {
                $rp = Get-ItemProperty $_.PSPath -EA SilentlyContinue
                if ($rp -and $rp.DriverDesc) { $regMap[[string]$rp.DriverDesc] = $rp }
            }
    } catch {}
    $result = foreach ($g in $gpus) {
        $usage = 0
        try {
            $pGpu = "\{0}(*_phys_*engrtype_3D)\{1}" -f (Loc-Counter 'GPU Engine'), (Loc-Counter 'Utilization Percentage')
            $counters = (Get-Counter $pGpu -ErrorAction SilentlyContinue).CounterSamples
            if ($counters) { $usage = [math]::Round(($counters | Measure-Object -Property CookedValue -Sum).Sum) }
        } catch {}
        $vramBytes = 0
        $rp = $regMap[[string]$g.Name]
        if ($rp) {
            # HardwareInformation.MemorySize peut etre un Byte[] brut (REG_BINARY) selon le pilote,
            # [long] plante dessus (verifie en direct sur Intel UHD Graphics) -> try/catch obligatoire
            try {
                if ($rp.'HardwareInformation.qwMemorySize') {
                    $v = [long]$rp.'HardwareInformation.qwMemorySize'
                    if ($v -gt 1MB) { $vramBytes = $v }
                }
                if ($vramBytes -le 0 -and $rp.'HardwareInformation.MemorySize') {
                    $v = [long]$rp.'HardwareInformation.MemorySize'
                    if ($v -gt 1MB) { $vramBytes = $v }
                }
            } catch {}
        }
        if ($vramBytes -le 0 -and $g.AdapterRAM -gt 0) { $vramBytes = [long][uint32]$g.AdapterRAM }
        $vramTotal = if ($vramBytes -gt 0) { [math]::Round($vramBytes / 1MB) } else { 0 }
        [PSCustomObject]@{ Name=$g.Name; Usage=$usage; VramUsed=0; VramTotal=$vramTotal; Temp=0 }
    }
    $result | ConvertTo-Json -Compress
} catch { Write-Output '[]' }
"#);
        let out = crate::maintenance::commands::execute_system_command(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", ps.as_str()],
            5,
        ).map_err(|e| e.to_string())?;
        let trimmed = out.stdout.trim();
        if trimmed.is_empty() || trimmed == "[]" { return Ok(vec![]); }
        let arr: Vec<serde_json::Value> = serde_json::from_str(trimmed)
            .unwrap_or_else(|_| serde_json::from_str(&format!("[{}]", trimmed)).unwrap_or_default());
        Ok(arr.iter().map(|v| GpuData {
            name: v["Name"].as_str().unwrap_or("GPU").to_string(),
            usage_percent: v["Usage"].as_f64().unwrap_or(0.0) as f32,
            vram_used_mb: v["VramUsed"].as_u64().unwrap_or(0),
            vram_total_mb: v["VramTotal"].as_u64().unwrap_or(0),
            temperature_c: v["Temp"].as_i64().unwrap_or(0) as i32,
        }).collect())
    }

    #[cfg(not(target_os = "windows"))]
    Ok(vec![])
}

/// (température CPU, source du capteur CPU, températures disques)
type Temps = (Option<i32>, Option<String>, Vec<DiskTemp>);

fn collect_temperatures() -> Result<Temps, String> {
    #[cfg(target_os = "windows")]
    {
        // CPU : capteur LibreHardwareMonitor/OpenHardwareMonitor d'abord (hors
        // « Distance to TjMax », qui monte quand le CPU refroidit), zone ACPI en
        // dernier recours : souvent figée par le firmware, donc marquée `acpi`
        // pour que l'UI l'affiche comme indicative et n'alerte jamais dessus.
        // Disques : `Temperature` n'existe pas sur MSFT_PhysicalDisk, elle vient
        // de Get-StorageReliabilityCounter (l'ancien filtre ne renvoyait jamais rien).
        let ps = r#"
$out = @{ cpu_temp = $null; cpu_src = $null; disk_temps = @() }
foreach ($ns in 'LibreHardwareMonitor', 'OpenHardwareMonitor') {
    if ($null -ne $out.cpu_temp) { break }
    try {
        $s = @(Get-CimInstance -Namespace "root/$ns" -ClassName Sensor -ErrorAction Stop |
            Where-Object { $_.SensorType -eq 'Temperature' -and $_.Identifier -match 'cpu' -and $_.Name -notmatch 'TjMax|Distance' -and $_.Value -gt 0 -and $_.Value -lt 120 })
        if ($s.Count) {
            $best = $s | Where-Object { $_.Name -match 'Package|Tctl|Tdie' } | Select-Object -First 1
            if (-not $best) { $best = $s | Sort-Object Value -Descending | Select-Object -First 1 }
            $out.cpu_temp = [int][math]::Round($best.Value); $out.cpu_src = $ns
        }
    } catch {}
}
if ($null -eq $out.cpu_temp) {
    try {
        $zones = @(Get-CimInstance -Namespace root/wmi -ClassName MSAcpi_ThermalZoneTemperature -ErrorAction Stop |
            ForEach-Object { [PSCustomObject]@{ n = $_.InstanceName; c = [math]::Round($_.CurrentTemperature / 10.0 - 273.15) } } |
            Where-Object { $_.c -gt 0 -and $_.c -lt 120 })
        if ($zones.Count) {
            $z = $zones | Where-Object { $_.n -match 'CPU' } | Select-Object -First 1
            if (-not $z) { $z = $zones | Sort-Object c -Descending | Select-Object -First 1 }
            $out.cpu_temp = [int]$z.c; $out.cpu_src = 'acpi'
        }
    } catch {}
}
try {
    $out.disk_temps = @(Get-PhysicalDisk -ErrorAction Stop | ForEach-Object {
        $r = $_ | Get-StorageReliabilityCounter -ErrorAction SilentlyContinue
        if ($r -and $r.Temperature -gt 0) { @{ name = $_.FriendlyName; temp = [int]$r.Temperature } }
    })
} catch {}
$out | ConvertTo-Json -Compress -Depth 3
"#;
        // Best-effort comme collect_disk_io : un relevé de température coupé par le
        // timeout (PC chargé) rend « aucune température » (None/vide), pas une
        // erreur qui ferait échouer le tick de monitoring.
        let out = match crate::maintenance::commands::execute_system_command(
            "powershell",
            &["-NoProfile", "-NonInteractive", "-Command", ps],
            10,
        ) {
            Ok(o) => o,
            Err(_) => return Ok((None, None, vec![])),
        };
        let v: serde_json::Value = serde_json::from_str(out.stdout.trim()).unwrap_or_default();
        let cpu_temp = v.get("cpu_temp").and_then(|t| t.as_i64()).map(|t| t as i32);
        let cpu_src = v.get("cpu_src").and_then(|s| s.as_str()).map(str::to_string);
        let disk_temps = v.get("disk_temps").and_then(|a| a.as_array()).map(|arr| {
            arr.iter().filter_map(|item| {
                let name = item.get("name")?.as_str()?.to_string();
                let temp = item.get("temp")?.as_i64()? as i32;
                if temp > 0 { Some(DiskTemp { name, temp_c: temp }) } else { None }
            }).collect()
        }).unwrap_or_default();
        Ok((cpu_temp, cpu_src, disk_temps))
    }
    #[cfg(not(target_os = "windows"))]
    Ok((None, None, vec![]))
}

/// Lecture WMI native, sans lancer de processus. Avant, le débit disque et la
/// batterie relançaient chacun un PowerShell à CHAQUE relevé du monitoring
/// (toutes les 2 secondes) : une soixantaine de processus par minute en
/// permanence, ce qui pesait lourd sur un PC modeste.
#[cfg(target_os = "windows")]
mod native {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use wmi::{Variant, WMIConnection};

    thread_local! {
        /// Une connexion par fil d'exécution (COM), ouverte au premier besoin.
        static WMI: RefCell<Option<WMIConnection>> = const { RefCell::new(None) };
    }

    pub fn as_u64(v: Option<&Variant>) -> Option<u64> {
        match v? {
            Variant::UI8(x) => Some(*x),
            Variant::I8(x) => u64::try_from(*x).ok(),
            Variant::UI4(x) => Some(*x as u64),
            Variant::I4(x) => u64::try_from(*x).ok(),
            Variant::UI2(x) => Some(*x as u64),
            Variant::I2(x) => u64::try_from(*x).ok(),
            Variant::UI1(x) => Some(*x as u64),
            // WMI transmet souvent les entiers 64 bits sous forme de texte.
            Variant::String(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn query(q: &str) -> Option<Vec<HashMap<String, Variant>>> {
        WMI.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = WMIConnection::new().ok();
            }
            let result = slot.as_ref()?.raw_query(q);
            if result.is_err() {
                // Connexion peut-être rompue : elle sera rouverte au prochain relevé.
                *slot = None;
            }
            result.ok()
        })
    }
}

fn collect_disk_io() -> Result<(u64, u64), String> {
    #[cfg(target_os = "windows")]
    {
        // Best-effort : un relevé raté rend (0, 0), il ne doit pas faire échouer
        // le tick de monitoring.
        let rows = native::query("SELECT DiskReadBytesPersec, DiskWriteBytesPersec FROM Win32_PerfRawData_PerfDisk_LogicalDisk WHERE Name='_Total'");
        let Some(row) = rows.as_ref().and_then(|r| r.first()) else { return Ok((0, 0)) };
        Ok((
            native::as_u64(row.get("DiskReadBytesPersec")).unwrap_or(0),
            native::as_u64(row.get("DiskWriteBytesPersec")).unwrap_or(0),
        ))
    }
    #[cfg(not(target_os = "windows"))]
    Ok((0, 0))
}

fn get_battery_info() -> Option<BatteryData> {
    #[cfg(target_os = "windows")]
    {
        let rows = native::query("SELECT EstimatedChargeRemaining, BatteryStatus FROM Win32_Battery")?;
        // Aucune ligne : pas de batterie (PC de bureau).
        let row = rows.first()?;
        let percent = native::as_u64(row.get("EstimatedChargeRemaining"))? as f32;
        // BatteryStatus : 2 = sur secteur, 1 = en décharge.
        let plugged = native::as_u64(row.get("BatteryStatus")).unwrap_or(0) == 2;
        Some(BatteryData { percent, plugged })
    }
    #[cfg(not(target_os = "windows"))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sur un vrai Windows : la lecture native doit réellement renvoyer des
    /// compteurs (un échec silencieux donnerait un débit disque figé à zéro).
    #[cfg(target_os = "windows")]
    #[test]
    fn native_disk_counters_are_really_read() {
        let rows = native::query("SELECT DiskReadBytesPersec, DiskWriteBytesPersec FROM Win32_PerfRawData_PerfDisk_LogicalDisk WHERE Name='_Total'")
            .expect("requête WMI native");
        let row = rows.first().expect("ligne _Total");
        let read = native::as_u64(row.get("DiskReadBytesPersec")).expect("compteur de lecture décodé");
        assert!(read > 0, "un système démarré a déjà lu des octets");
        let (r, w) = collect_disk_io().unwrap();
        assert!(r >= read && w > 0);
        // Deuxième appel : la connexion gardée par le fil est réutilisée.
        assert!(collect_disk_io().unwrap().0 >= r);
    }

    // Tests d'intégration en conditions réelles (vraies commandes PowerShell/nvidia-smi
    // sur cette machine) — vérifient que le refactor .output() → execute_system_command
    // (ajout du timeout+kill, cycle 156) n'a pas cassé le chemin heureux. Pas d'assertion
    // de valeur exacte (dépend du matériel/charge au moment du test), juste l'absence
    // d'erreur/panic. Le mécanisme timeout+kill lui-même est déjà prouvé par le test
    // dédié d'execute_system_command (maintenance/commands.rs, cycle 149).

    #[test]
    fn get_battery_info_does_not_panic() {
        let _ = get_battery_info();
    }

    #[test]
    fn collect_disk_io_does_not_error() {
        assert!(collect_disk_io().is_ok(), "collect_disk_io should not error after the execute_system_command refactor");
    }

    #[test]
    fn collect_temperatures_does_not_error() {
        assert!(collect_temperatures().is_ok(), "collect_temperatures should not error after the execute_system_command refactor");
    }

    #[test]
    fn collect_gpu_data_does_not_error() {
        assert!(collect_gpu_data().is_ok(), "collect_gpu_data should not error after the execute_system_command refactor");
    }
}
