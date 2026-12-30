//! Diagnostic batterie des portables.
//!
//! Sources :
//! - `powercfg /batteryreport /xml` pour les données fixes (capacité de
//!   conception, capacité à pleine charge, cycles, fabricant, numéro de série,
//!   chimie, date de fabrication) — c'est la source du rapport batterie de
//!   Windows ;
//! - `root\WMI` (BatteryStatus, BatteryStaticData, BatteryFullChargedCapacity,
//!   BatteryCycleCount) pour l'instantané : tension, puissance de charge ou de
//!   décharge, capacité restante ;
//! - `Win32_Battery` pour le pourcentage et l'état vus par Windows.
//!
//! `Win32_Battery` ne renseigne presque jamais les capacités : l'ancien calcul
//! qui s'y fiait affichait « 100 % de santé » sur toute batterie (scan PC) ou
//! « 0 % » en rouge (onglet Batterie avec deux batteries). Ici une valeur
//! absente reste absente.

use serde::Serialize;

/// Valeurs brutes d'une batterie, telles que lues. `None` = non fourni.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawBattery {
    pub name: String,
    pub manufacturer: String,
    pub serial_number: String,
    pub manufacture_date: String,
    /// Code de chimie (« LION », « LiP »…) ou libellé.
    pub chemistry: String,
    pub design_capacity_mwh: Option<u32>,
    pub full_charge_capacity_mwh: Option<u32>,
    pub cycle_count: Option<u32>,
    pub remaining_capacity_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub charge_rate_mw: Option<u32>,
    pub discharge_rate_mw: Option<u32>,
    pub power_online: Option<bool>,
    pub charging: Option<bool>,
    pub discharging: Option<bool>,
    pub critical: Option<bool>,
    /// Pourcentage de charge affiché par Windows.
    pub charge_percent: Option<u32>,
    /// Code Win32_Battery.BatteryStatus.
    pub status_code: Option<u32>,
    /// Autonomie estimée par Windows, en minutes.
    pub windows_runtime_min: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BatteryDetailed {
    pub name: String,
    pub status: String,
    pub estimated_charge_remaining: u32,
    pub estimated_run_time: String,
    /// mWh, 0 si inconnue.
    pub design_capacity: u32,
    /// mWh, 0 si inconnue.
    pub full_charge_capacity: u32,
    /// Capacité à pleine charge / capacité de conception. `None` si l'une des deux manque.
    pub battery_health_percent: Option<f32>,
    pub chemistry: String,
    pub cycle_count: Option<u32>,

    pub manufacturer: String,
    pub serial_number: String,
    pub manufacture_date: String,
    /// Capacité perdue depuis la fabrication, en % et en mWh.
    pub wear_percent: Option<f32>,
    pub wear_mwh: Option<u32>,
    pub remaining_capacity_mwh: Option<u32>,
    pub voltage_mv: Option<u32>,
    pub charge_rate_mw: Option<u32>,
    pub discharge_rate_mw: Option<u32>,
    pub power_online: Option<bool>,
    pub charging: Option<bool>,
    /// Estimation à la puissance de décharge mesurée à l'instant du relevé.
    pub time_to_empty_min: Option<u32>,
    /// Estimation à la puissance de charge mesurée à l'instant du relevé.
    pub time_to_full_min: Option<u32>,
    /// Autonomie d'une charge complète à la consommation actuelle.
    pub full_runtime_min: Option<u32>,
    /// « ok », « warn », « bad » ou « unknown ».
    pub verdict_level: String,
    pub verdict: String,
    pub advice: String,
    /// Origine des capacités : « powercfg », « root\WMI » ou « indisponible ».
    pub capacity_source: String,
}

/// Libellé lisible d'un code de chimie.
pub fn chemistry_label(code: &str) -> String {
    let c = code.trim();
    match c.to_ascii_uppercase().as_str() {
        "" => "Inconnue".into(),
        "LION" | "LI-I" | "LIIO" => "Lithium-ion".into(),
        "LIP" | "LIPO" | "LI-P" => "Lithium-polymère".into(),
        "NIMH" => "Nickel-hydrure métallique (NiMH)".into(),
        "NICD" => "Nickel-cadmium (NiCd)".into(),
        "PBAC" => "Plomb-acide".into(),
        "NIZN" => "Nickel-zinc".into(),
        "RAM" => "Alcaline rechargeable".into(),
        _ => c.to_string(),
    }
}

/// Libellé de `Win32_Battery.BatteryStatus`.
pub fn status_label(code: Option<u32>) -> &'static str {
    match code {
        Some(1) => "Sur batterie (décharge)",
        Some(2) => "Sur secteur",
        Some(3) => "Chargée à 100 %",
        Some(4) => "Niveau faible",
        Some(5) => "Niveau critique",
        Some(6) => "En charge",
        Some(7) => "En charge (niveau haut)",
        Some(8) => "En charge (niveau faible)",
        Some(9) => "En charge (niveau critique)",
        Some(11) => "Partiellement chargée",
        _ => "Inconnu",
    }
}

fn minutes(capacity_mwh: u32, rate_mw: u32) -> Option<u32> {
    (rate_mw > 0).then(|| (capacity_mwh as f64 / rate_mw as f64 * 60.0).round() as u32)
}

fn format_minutes(m: u32) -> String {
    if m >= 60 {
        format!("{} h {:02} min", m / 60, m % 60)
    } else {
        format!("{m} min")
    }
}

/// Calcule l'état d'une batterie à partir des valeurs lues. Aucune valeur
/// manquante n'est remplacée par une supposition.
pub fn evaluate(raw: &RawBattery, capacity_source: &str) -> BatteryDetailed {
    let design = raw.design_capacity_mwh.filter(|v| *v > 0);
    let full = raw.full_charge_capacity_mwh.filter(|v| *v > 0);

    let health = match (design, full) {
        (Some(d), Some(f)) => Some(((f as f64 / d as f64) * 1000.0).round() as f32 / 10.0),
        _ => None,
    };
    // Une batterie neuve dépasse parfois sa capacité nominale : l'usure est alors nulle.
    let wear_percent = health.map(|h| ((100.0 - h).max(0.0) * 10.0).round() / 10.0);
    let wear_mwh = match (design, full) {
        (Some(d), Some(f)) => Some(d.saturating_sub(f)),
        _ => None,
    };

    let discharge = raw.discharge_rate_mw.filter(|r| *r > 0);
    let charge = raw.charge_rate_mw.filter(|r| *r > 0);
    let time_to_empty_min = match (raw.remaining_capacity_mwh, discharge) {
        (Some(rem), Some(rate)) => minutes(rem, rate),
        _ => None,
    };
    let time_to_full_min = match (raw.remaining_capacity_mwh, full, charge) {
        (Some(rem), Some(f), Some(rate)) if f > rem => minutes(f - rem, rate),
        _ => None,
    };
    let full_runtime_min = match (full, discharge) {
        (Some(f), Some(rate)) => minutes(f, rate),
        _ => None,
    };

    let charge_percent = raw.charge_percent.or(match (raw.remaining_capacity_mwh, full) {
        (Some(rem), Some(f)) => Some(((rem as f64 / f as f64) * 100.0).round().min(100.0) as u32),
        _ => None,
    });

    let on_ac = raw.power_online == Some(true) || matches!(raw.status_code, Some(2 | 3 | 6..=9));
    let estimated_run_time = if let Some(m) = time_to_empty_min {
        format!("{} (à la consommation actuelle)", format_minutes(m))
    } else if let Some(m) = raw.windows_runtime_min {
        format!("{} (estimation Windows)", format_minutes(m))
    } else if let Some(m) = time_to_full_min {
        format!("Charge complète dans {}", format_minutes(m))
    } else if on_ac {
        "Sur secteur".to_string()
    } else {
        "Non disponible".to_string()
    };

    let status = if raw.critical == Some(true) {
        "Niveau critique".to_string()
    } else if raw.charging == Some(true) {
        "En charge".to_string()
    } else if raw.discharging == Some(true) {
        "Sur batterie (décharge)".to_string()
    } else if raw.status_code.is_some() {
        status_label(raw.status_code).to_string()
    } else if raw.power_online == Some(true) {
        "Sur secteur".to_string()
    } else {
        "Inconnu".to_string()
    };

    let (verdict_level, verdict, advice) = match health {
        None => (
            "unknown",
            "Santé non mesurable".to_string(),
            "La batterie ne communique pas ses capacités à Windows. Ouvrez le rapport complet, ou contrôlez-la dans le BIOS/UEFI ou avec l'outil du constructeur.".to_string(),
        ),
        Some(h) if h >= 80.0 => (
            "ok",
            format!("Bon état : {h:.0} % de la capacité d'origine"),
            "Aucune action nécessaire.".to_string(),
        ),
        Some(h) if h >= 60.0 => (
            "warn",
            format!("Batterie usée : {h:.0} % de la capacité d'origine"),
            "Autonomie réduite. Remplacement à prévoir si l'autonomie ne suffit plus.".to_string(),
        ),
        Some(h) => (
            "bad",
            format!("Batterie en fin de vie : {h:.0} % de la capacité d'origine"),
            "Remplacement recommandé. Vérifier aussi qu'elle n'est pas gonflée.".to_string(),
        ),
    };

    BatteryDetailed {
        name: if raw.name.trim().is_empty() { "Batterie".into() } else { raw.name.trim().to_string() },
        status,
        estimated_charge_remaining: charge_percent.unwrap_or(0).min(100),
        estimated_run_time,
        design_capacity: design.unwrap_or(0),
        full_charge_capacity: full.unwrap_or(0),
        battery_health_percent: health,
        chemistry: chemistry_label(&raw.chemistry),
        cycle_count: raw.cycle_count.filter(|c| *c > 0),
        manufacturer: raw.manufacturer.trim().to_string(),
        serial_number: raw.serial_number.trim().to_string(),
        manufacture_date: raw.manufacture_date.trim().to_string(),
        wear_percent,
        wear_mwh,
        remaining_capacity_mwh: raw.remaining_capacity_mwh,
        voltage_mv: raw.voltage_mv.filter(|v| *v > 0),
        charge_rate_mw: charge,
        discharge_rate_mw: discharge,
        power_online: raw.power_online,
        charging: raw.charging,
        time_to_empty_min,
        time_to_full_min,
        full_runtime_min,
        verdict_level: verdict_level.to_string(),
        verdict,
        advice,
        capacity_source: capacity_source.to_string(),
    }
}

/// Collecte : un objet JSON par batterie.
pub const PS_COLLECT: &str = r#"
$OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
function Wmi-Bat($class) { try { @(Get-CimInstance -Namespace 'root\WMI' -ClassName $class -ErrorAction Stop) } catch { @() } }
function Num($v) { if ($null -eq $v -or "$v" -eq '') { $null } else { try { [long]$v } catch { $null } } }

$w32    = @(Get-CimInstance Win32_Battery -ErrorAction SilentlyContinue)
$static = Wmi-Bat 'BatteryStaticData'
$fullc  = Wmi-Bat 'BatteryFullChargedCapacity'
$cycles = Wmi-Bat 'BatteryCycleCount'
$live   = Wmi-Bat 'BatteryStatus'

# Rapport batterie de Windows (données fixes).
$report = @()
$tmp = Join-Path $env:TEMP ("nitrite_batt_{0}.xml" -f [guid]::NewGuid().ToString('N'))
try {
    & powercfg /batteryreport /xml /output $tmp 2>$null | Out-Null
    if (Test-Path -LiteralPath $tmp) {
        $xml = [xml](Get-Content -LiteralPath $tmp -Raw -ErrorAction Stop)
        # Sans batterie, le nœud est absent : @($null) compterait une batterie fantôme.
        $report = @($xml.BatteryReport.Batteries.Battery | Where-Object { $_ })
    }
} catch {} finally { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }

$count = (@($report.Count, $live.Count, $static.Count, $w32.Count) | Measure-Object -Maximum).Maximum
$out = @()
for ($i = 0; $i -lt $count; $i++) {
    $r = if ($i -lt $report.Count) { $report[$i] } else { $null }
    $l = if ($i -lt $live.Count)   { $live[$i] }   else { $null }
    $s = if ($i -lt $static.Count) { $static[$i] } else { $null }
    $w = if ($i -lt $w32.Count)    { $w32[$i] }    else { $null }
    # Les classes root\WMI se rattachent par InstanceName quand il est connu.
    $inst = if ($l) { $l.InstanceName } elseif ($s) { $s.InstanceName } else { $null }
    $f = if ($inst) { $fullc  | Where-Object { $_.InstanceName -eq $inst } | Select-Object -First 1 } elseif ($i -lt $fullc.Count)  { $fullc[$i] }  else { $null }
    $c = if ($inst) { $cycles | Where-Object { $_.InstanceName -eq $inst } | Select-Object -First 1 } elseif ($i -lt $cycles.Count) { $cycles[$i] } else { $null }
    if ($inst -and $s -and $s.InstanceName -ne $inst) { $s = $static | Where-Object { $_.InstanceName -eq $inst } | Select-Object -First 1 }

    $design = if ($r) { Num $r.DesignCapacity } else { $null }
    $fullv  = if ($r) { Num $r.FullChargeCapacity } else { $null }
    $source = if ($design -or $fullv) { 'powercfg' } else { '' }
    if (-not $design -and $s) { $design = Num $s.DesignedCapacity }
    if (-not $fullv  -and $f) { $fullv  = Num $f.FullChargedCapacity }
    if (-not $source -and ($design -or $fullv)) { $source = 'root\WMI' }
    $cyc = if ($r -and (Num $r.CycleCount)) { Num $r.CycleCount } elseif ($c) { Num $c.CycleCount } else { $null }

    $rt = if ($w) { Num $w.EstimatedRunTime } else { $null }
    if ($rt -and ($rt -ge 71582788 -or $rt -le 0)) { $rt = $null }

    $out += [ordered]@{
        name         = if ($r -and $r.Id) { [string]$r.Id } elseif ($s -and $s.DeviceName) { [string]$s.DeviceName } elseif ($w) { [string]$w.Name } else { '' }
        manufacturer = if ($r -and $r.Manufacturer) { [string]$r.Manufacturer } elseif ($s) { [string]$s.ManufactureName } else { '' }
        serial       = if ($r -and $r.SerialNumber) { [string]$r.SerialNumber } elseif ($s) { [string]$s.SerialNumber } else { '' }
        made         = if ($r) { [string]$r.ManufactureDate } else { '' }
        chemistry    = if ($r -and $r.Chemistry) { [string]$r.Chemistry } else { '' }
        design       = $design
        full         = $fullv
        cycles       = $cyc
        remaining    = if ($l) { Num $l.RemainingCapacity } else { $null }
        voltage      = if ($l) { Num $l.Voltage } else { $null }
        charge_rate  = if ($l) { Num $l.ChargeRate } else { $null }
        discharge_rate = if ($l) { Num $l.DischargeRate } else { $null }
        online       = if ($l) { [bool]$l.PowerOnline } else { $null }
        charging     = if ($l) { [bool]$l.Charging } else { $null }
        discharging  = if ($l) { [bool]$l.Discharging } else { $null }
        critical     = if ($l) { [bool]$l.Critical } else { $null }
        percent      = if ($w) { Num $w.EstimatedChargeRemaining } else { $null }
        status       = if ($w) { Num $w.BatteryStatus } else { $null }
        runtime      = $rt
        source       = if ($source) { $source } else { 'indisponible' }
    }
}
ConvertTo-Json -InputObject @($out) -Depth 3 -Compress
"#;

/// Convertit la sortie JSON de [`PS_COLLECT`].
pub fn parse_ps_json(text: &str) -> Vec<BatteryDetailed> {
    let t = text.trim();
    if t.is_empty() || t == "null" {
        return Vec::new();
    }
    let items: Vec<serde_json::Value> = match serde_json::from_str::<serde_json::Value>(t) {
        Ok(serde_json::Value::Array(a)) => a,
        Ok(v @ serde_json::Value::Object(_)) => vec![v],
        _ => return Vec::new(),
    };
    let num = |v: &serde_json::Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    let text_of = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    items
        .iter()
        .map(|b| {
            let raw = RawBattery {
                name: text_of(&b["name"]),
                manufacturer: text_of(&b["manufacturer"]),
                serial_number: text_of(&b["serial"]),
                manufacture_date: text_of(&b["made"]),
                chemistry: text_of(&b["chemistry"]),
                design_capacity_mwh: num(&b["design"]),
                full_charge_capacity_mwh: num(&b["full"]),
                cycle_count: num(&b["cycles"]),
                remaining_capacity_mwh: num(&b["remaining"]),
                voltage_mv: num(&b["voltage"]),
                charge_rate_mw: num(&b["charge_rate"]),
                discharge_rate_mw: num(&b["discharge_rate"]),
                power_online: b["online"].as_bool(),
                charging: b["charging"].as_bool(),
                discharging: b["discharging"].as_bool(),
                critical: b["critical"].as_bool(),
                charge_percent: num(&b["percent"]),
                status_code: num(&b["status"]),
                windows_runtime_min: num(&b["runtime"]),
            };
            evaluate(&raw, b["source"].as_str().unwrap_or("indisponible"))
        })
        .collect()
}

/// Lit toutes les batteries de la machine. Liste vide = pas de batterie.
#[cfg(target_os = "windows")]
pub fn collect() -> Result<Vec<BatteryDetailed>, String> {
    let out = crate::maintenance::commands::execute_system_command(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", PS_COLLECT],
        90,
    )
    .map_err(|e| e.to_string())?;
    Ok(parse_ps_json(&out.stdout))
}

#[cfg(not(target_os = "windows"))]
pub fn collect() -> Result<Vec<BatteryDetailed>, String> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw() -> RawBattery {
        RawBattery {
            name: "DELL 0FDRT47".into(),
            chemistry: "LiP".into(),
            design_capacity_mwh: Some(56_000),
            full_charge_capacity_mwh: Some(42_000),
            cycle_count: Some(412),
            remaining_capacity_mwh: Some(21_000),
            voltage_mv: Some(11_400),
            discharge_rate_mw: Some(14_000),
            discharging: Some(true),
            power_online: Some(false),
            charge_percent: Some(50),
            status_code: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn health_wear_and_runtime_are_computed_from_readings() {
        let b = evaluate(&raw(), "powercfg");
        assert_eq!(b.battery_health_percent, Some(75.0));
        assert_eq!(b.wear_percent, Some(25.0));
        assert_eq!(b.wear_mwh, Some(14_000));
        assert_eq!(b.time_to_empty_min, Some(90), "21 Wh à 14 W = 1 h 30");
        assert_eq!(b.full_runtime_min, Some(180));
        assert_eq!(b.time_to_full_min, None, "pas de charge en cours");
        assert_eq!(b.chemistry, "Lithium-polymère");
        assert_eq!(b.verdict_level, "warn");
        assert_eq!(b.status, "Sur batterie (décharge)");
        assert!(b.estimated_run_time.starts_with("1 h 30 min"));
    }

    #[test]
    fn missing_capacities_never_become_100_or_0_percent() {
        let mut r = raw();
        r.design_capacity_mwh = None;
        let b = evaluate(&r, "indisponible");
        assert_eq!(b.battery_health_percent, None, "ni 100 % ni 0 % quand la capacité de conception manque");
        assert_eq!(b.wear_percent, None);
        assert_eq!(b.verdict_level, "unknown");

        r.design_capacity_mwh = Some(0);
        assert_eq!(evaluate(&r, "x").battery_health_percent, None, "0 mWh = valeur absente");
    }

    #[test]
    fn verdict_thresholds() {
        let mut r = raw();
        r.full_charge_capacity_mwh = Some(50_400); // 90 %
        assert_eq!(evaluate(&r, "x").verdict_level, "ok");
        r.full_charge_capacity_mwh = Some(44_800); // 80 %
        assert_eq!(evaluate(&r, "x").verdict_level, "ok");
        r.full_charge_capacity_mwh = Some(33_600); // 60 %
        assert_eq!(evaluate(&r, "x").verdict_level, "warn");
        r.full_charge_capacity_mwh = Some(28_000); // 50 %
        assert_eq!(evaluate(&r, "x").verdict_level, "bad");
        // Batterie neuve au-dessus de sa capacité nominale : usure nulle, pas négative.
        r.full_charge_capacity_mwh = Some(57_000);
        let b = evaluate(&r, "x");
        assert_eq!(b.wear_percent, Some(0.0));
        assert_eq!(b.wear_mwh, Some(0));
    }

    #[test]
    fn charging_gives_time_to_full() {
        let mut r = raw();
        r.discharge_rate_mw = Some(0);
        r.discharging = Some(false);
        r.charging = Some(true);
        r.power_online = Some(true);
        r.charge_rate_mw = Some(42_000);
        r.status_code = Some(6);
        let b = evaluate(&r, "x");
        assert_eq!(b.time_to_full_min, Some(30), "21 Wh manquants à 42 W");
        assert_eq!(b.time_to_empty_min, None);
        assert_eq!(b.status, "En charge");
        assert_eq!(b.estimated_run_time, "Charge complète dans 30 min");
    }

    #[test]
    fn json_from_script_is_parsed_per_battery() {
        let json = r#"[{"name":"BAT0","manufacturer":"LGC","serial":"1234","made":"2021-03-14","chemistry":"LION","design":45000,"full":40500,"cycles":120,
            "remaining":40500,"voltage":12600,"charge_rate":0,"discharge_rate":0,"online":true,"charging":false,"discharging":false,"critical":false,
            "percent":100,"status":3,"runtime":null,"source":"powercfg"},
            {"name":"","manufacturer":"","serial":"","made":"","chemistry":"","design":null,"full":null,"cycles":null,"remaining":null,"voltage":null,
            "charge_rate":null,"discharge_rate":null,"online":null,"charging":null,"discharging":null,"critical":null,"percent":80,"status":2,"runtime":null,"source":"indisponible"}]"#;
        let v = parse_ps_json(json);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].battery_health_percent, Some(90.0));
        assert_eq!(v[0].cycle_count, Some(120));
        assert_eq!(v[0].status, "Chargée à 100 %");
        assert_eq!(v[0].estimated_run_time, "Sur secteur");
        assert_eq!(v[1].battery_health_percent, None);
        assert_eq!(v[1].cycle_count, None);
        assert_eq!(v[1].name, "Batterie");
        assert_eq!(v[1].estimated_charge_remaining, 80);
        assert!(parse_ps_json("").is_empty() && parse_ps_json("null").is_empty() && parse_ps_json("[]").is_empty());
    }
}
