use crate::utils::ps::PsEsc;
use serde::Serialize;
use std::process::Command;
use wmi::WMIConnection;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use crate::error::NiTriTeError;

// === Types ===

#[derive(Debug, Clone, Serialize)]
pub struct BiosInfo {
    pub manufacturer: String,
    pub version: String,
    pub release_date: String,
    pub serial_number: String,
    pub smbios_version: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatteryInfo {
    pub name: String,
    pub status: String,
    pub estimated_charge_remaining: u32,
    /// mWh, 0 si inconnue.
    pub design_capacity: u32,
    /// mWh, 0 si inconnue.
    pub full_charge_capacity: u32,
    /// -1 si la santé n'est pas mesurable (capacités non communiquées).
    pub health_percent: f64,
    pub is_plugged: bool,
    /// -1 si indisponible.
    pub estimated_runtime_minutes: i64,
    /// -1 si le nombre de cycles n'est pas communiqué.
    pub cycle_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderSizeEntry {
    pub label: String,
    pub path: String,
    pub size_mb: f64,
    pub size_gb: f64,
    pub file_count: u64,
}

// === WMI structs ===

#[derive(serde::Deserialize)]
#[allow(non_snake_case)]
struct Win32Bios {
    Manufacturer: Option<String>,
    Name: Option<String>,
    Version: Option<String>,
    ReleaseDate: Option<String>,
    SerialNumber: Option<String>,
    SMBIOSMajorVersion: Option<u8>,
    SMBIOSMinorVersion: Option<u8>,
}


// === BIOS ===

pub fn get_bios_info() -> Result<BiosInfo, NiTriTeError> {
    let wmi = WMIConnection::new().map_err(|e| NiTriTeError::Wmi(e.to_string()))?;

    let results: Vec<Win32Bios> = wmi.raw_query("SELECT * FROM Win32_BIOS").map_err(|e| NiTriTeError::Wmi(e.to_string()))?;
    let bios = results
        .into_iter()
        .next()
        .ok_or_else(|| NiTriTeError::System("BIOS non detecte".into()))?;

    let release_date = bios
        .ReleaseDate
        .as_deref()
        .map(parse_wmi_date)
        .unwrap_or_default();

    let smbios = format!(
        "{}.{}",
        bios.SMBIOSMajorVersion.unwrap_or(0),
        bios.SMBIOSMinorVersion.unwrap_or(0)
    );

    Ok(BiosInfo {
        manufacturer: bios.Manufacturer.unwrap_or_default().trim().to_string(),
        version: bios
            .Name
            .or(bios.Version)
            .unwrap_or_default()
            .trim()
            .to_string(),
        release_date,
        serial_number: bios.SerialNumber.unwrap_or_default().trim().to_string(),
        smbios_version: smbios,
    })
}

fn parse_wmi_date(s: &str) -> String {
    // Format WMI : "20230115000000.000000+000"
    if s.len() >= 8 {
        let y = &s[0..4];
        let m = &s[4..6];
        let d = &s[6..8];
        format!("{}/{}/{}", d, m, y)
    } else {
        s.to_string()
    }
}

// === Battery ===

pub fn get_battery_extended() -> Result<Option<BatteryInfo>, NiTriTeError> {
    // Même source que l'onglet Batterie : Win32_Battery seul ne donne pas les
    // capacités, la santé valait alors toujours 100 %.
    let all = crate::system::battery::collect().map_err(NiTriTeError::System)?;
    Ok(all.into_iter().next().map(|b| BatteryInfo {
        name: b.name,
        status: b.status,
        estimated_charge_remaining: b.estimated_charge_remaining,
        design_capacity: b.design_capacity,
        full_charge_capacity: b.full_charge_capacity,
        health_percent: b.battery_health_percent.map(|h| h as f64).unwrap_or(-1.0),
        is_plugged: b.power_online.unwrap_or(false) || b.charging.unwrap_or(false),
        estimated_runtime_minutes: b.time_to_empty_min.map(|m| m as i64).unwrap_or(-1),
        cycle_count: b.cycle_count.map(|c| c as i64).unwrap_or(-1),
    }))
}

// === Folder sizes ===

pub fn get_folder_sizes() -> Result<Vec<FolderSizeEntry>, NiTriTeError> {
    let entries = vec![
        ("Bureau", "%USERPROFILE%\\Desktop"),
        ("Documents", "%USERPROFILE%\\Documents"),
        ("Téléchargements", "%USERPROFILE%\\Downloads"),
        ("AppData Roaming", "%APPDATA%"),
        ("AppData Local", "%LOCALAPPDATA%"),
        ("Temp", "%TEMP%"),
        ("Profil utilisateur", "%USERPROFILE%"),
        ("Program Files", "%PROGRAMFILES%"),
        ("Program Files (x86)", "%PROGRAMFILES(X86)%"),
    ];

    let mut result = Vec::with_capacity(entries.len());

    for (label, path_env) in &entries {
        let expanded = expand_env_path(path_env);
        let (size_mb, file_count) = measure_folder(&expanded);
        result.push(FolderSizeEntry {
            label: label.to_string(),
            path: expanded,
            size_mb,
            size_gb: (size_mb / 1024.0 * 100.0).round() / 100.0,
            file_count,
        });
    }

    Ok(result)
}

fn expand_env_path(path: &str) -> String {
    let mut result = path.to_string();
    let mut start = 0;
    loop {
        let Some(open) = result[start..].find('%') else { break };
        let open = start + open;
        let Some(close_rel) = result[open + 1..].find('%') else { break };
        let close = open + 1 + close_rel;
        let var_name = result[open + 1..close].to_string();
        let value = std::env::var(&var_name)
            .unwrap_or_else(|_| format!("%{}%", var_name));
        let value_len = value.len();
        result = format!("{}{}{}", &result[..open], value, &result[close + 1..]);
        start = open + value_len;
    }
    result
}

fn measure_folder(path: &str) -> (f64, u64) {
    let script = format!(
        r#"try {{ $f=Get-ChildItem -LiteralPath '{}' -Recurse -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum; Write-Output "$($f.Sum),$($f.Count)" }} catch {{ Write-Output '0,0' }}"#,
        path.ps_esc()
    );

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x08000000)
        .output();

    match output {
        Ok(o) => {
            let s = crate::maintenance::commands::decode_output(&o.stdout).trim().to_string();
            let parts: Vec<&str> = s.splitn(2, ',').collect();
            let bytes: f64 = parts.first().and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let count: u64 = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            let mb = (bytes / 1_048_576.0 * 100.0).round() / 100.0;
            (mb, count)
        }
        Err(_) => (0.0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_wmi_date_standard_format() {
        // "20230115000000.000000+000" → "15/01/2023"
        assert_eq!(parse_wmi_date("20230115000000.000000+000"), "15/01/2023");
    }

    #[test]
    fn parse_wmi_date_date_only_8_chars() {
        assert_eq!(parse_wmi_date("20260315"), "15/03/2026");
    }

    #[test]
    fn parse_wmi_date_short_returns_as_is() {
        assert_eq!(parse_wmi_date(""), "");
        assert_eq!(parse_wmi_date("N/A"), "N/A");
    }
}
