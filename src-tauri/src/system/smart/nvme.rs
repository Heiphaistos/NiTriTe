//! Décodage du journal « SMART / Health Information » NVMe (page 02h, 512 octets).

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct NvmeHealth {
    pub critical_warning: u8,
    /// Alertes critiques en clair (vide = aucune).
    pub warnings: Vec<String>,
    pub temperature_c: i32,
    pub available_spare: u8,
    pub spare_threshold: u8,
    /// Pourcentage de la durée de vie consommé (peut dépasser 100).
    pub percentage_used: u8,
    pub data_read_gb: f64,
    pub data_written_gb: f64,
    pub host_read_commands: u64,
    pub host_write_commands: u64,
    pub controller_busy_minutes: u64,
    pub power_cycles: u64,
    pub power_on_hours: u64,
    pub unsafe_shutdowns: u64,
    pub media_errors: u64,
    pub error_log_entries: u64,
    pub warning_temp_minutes: u32,
    pub critical_temp_minutes: u32,
    /// Sondes de température supplémentaires présentes (°C).
    pub temp_sensors: Vec<i32>,
}

fn u128_le(b: &[u8]) -> u128 {
    let mut a = [0u8; 16];
    a.copy_from_slice(&b[..16]);
    u128::from_le_bytes(a)
}

fn clamp_u64(v: u128) -> u64 {
    v.min(u64::MAX as u128) as u64
}

/// Une « unité de données » vaut 1000 blocs de 512 octets.
fn units_to_gb(units: u128) -> f64 {
    (units as f64) * 512_000.0 / 1_000_000_000.0
}

/// Contrôle de vraisemblance : un pont USB qui ne comprend pas la commande
/// renvoie souvent des zéros ou du bruit. Température entre -73 et +147 °C,
/// réserves en pourcentage, zone réservée (octets 6 à 31) à zéro.
pub fn looks_like_health_log(log: &[u8]) -> bool {
    if log.len() < 512 {
        return false;
    }
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    (200..=420).contains(&kelvin) && log[3] <= 100 && log[4] <= 100 && log[6..32].iter().all(|b| *b == 0)
}

pub fn parse_health_log(log: &[u8]) -> Option<NvmeHealth> {
    if !looks_like_health_log(log) {
        return None;
    }
    let cw = log[0];
    let mut warnings = Vec::new();
    for (bit, text) in [
        (0x01, "Réserve de blocs sous le seuil"),
        (0x02, "Température hors limites"),
        (0x04, "Fiabilité dégradée (erreurs du support ou internes)"),
        (0x08, "Support passé en lecture seule"),
        (0x10, "Sauvegarde de la mémoire volatile en panne"),
        (0x20, "Mémoire persistante en lecture seule ou peu fiable"),
    ] {
        if cw & bit != 0 {
            warnings.push(text.to_string());
        }
    }
    let kelvin = |o: usize| u16::from_le_bytes([log[o], log[o + 1]]) as i32;
    let temp_sensors = (0..8).map(|i| kelvin(200 + i * 2)).filter(|k| *k != 0).map(|k| k - 273).collect();
    Some(NvmeHealth {
        critical_warning: cw,
        warnings,
        temperature_c: kelvin(1) - 273,
        available_spare: log[3],
        spare_threshold: log[4],
        percentage_used: log[5],
        data_read_gb: units_to_gb(u128_le(&log[32..])),
        data_written_gb: units_to_gb(u128_le(&log[48..])),
        host_read_commands: clamp_u64(u128_le(&log[64..])),
        host_write_commands: clamp_u64(u128_le(&log[80..])),
        controller_busy_minutes: clamp_u64(u128_le(&log[96..])),
        power_cycles: clamp_u64(u128_le(&log[112..])),
        power_on_hours: clamp_u64(u128_le(&log[128..])),
        unsafe_shutdowns: clamp_u64(u128_le(&log[144..])),
        media_errors: clamp_u64(u128_le(&log[160..])),
        error_log_entries: clamp_u64(u128_le(&log[176..])),
        warning_temp_minutes: u32::from_le_bytes([log[192], log[193], log[194], log[195]]),
        critical_temp_minutes: u32::from_le_bytes([log[196], log[197], log[198], log[199]]),
        temp_sensors,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn log(cw: u8, temp_c: i32, spare: u8, thr: u8, used: u8, written_units: u128, hours: u128, media_err: u128) -> Vec<u8> {
        let mut l = vec![0u8; 512];
        l[0] = cw;
        l[1..3].copy_from_slice(&((temp_c + 273) as u16).to_le_bytes());
        l[3] = spare;
        l[4] = thr;
        l[5] = used;
        l[48..64].copy_from_slice(&written_units.to_le_bytes());
        l[112..128].copy_from_slice(&321u128.to_le_bytes());
        l[128..144].copy_from_slice(&hours.to_le_bytes());
        l[160..176].copy_from_slice(&media_err.to_le_bytes());
        l[200..202].copy_from_slice(&((temp_c + 273 + 5) as u16).to_le_bytes());
        l
    }

    #[test]
    fn health_log_fields() {
        let h = parse_health_log(&log(0, 38, 100, 10, 3, 2_000_000, 4321, 0)).unwrap();
        assert_eq!(h.temperature_c, 38);
        assert_eq!((h.available_spare, h.spare_threshold, h.percentage_used), (100, 10, 3));
        assert!((h.data_written_gb - 1024.0).abs() < 0.01, "{}", h.data_written_gb);
        assert_eq!(h.power_on_hours, 4321);
        assert_eq!(h.power_cycles, 321);
        assert_eq!(h.temp_sensors, vec![43]);
        assert!(h.warnings.is_empty());
    }

    #[test]
    fn critical_warning_bits_are_spelled_out() {
        let h = parse_health_log(&log(0x01 | 0x08, 60, 2, 10, 104, 0, 0, 12)).unwrap();
        assert_eq!(h.warnings.len(), 2);
        assert!(h.warnings[0].contains("Réserve") && h.warnings[1].contains("lecture seule"));
        assert_eq!(h.percentage_used, 104);
        assert_eq!(h.media_errors, 12);
    }

    #[test]
    fn zeros_and_noise_are_not_a_health_log() {
        assert!(parse_health_log(&vec![0u8; 512]).is_none(), "tampon vide : 0 kelvin");
        assert!(parse_health_log(&vec![0xFFu8; 512]).is_none());
        let mut noisy = log(0, 40, 100, 10, 1, 0, 0, 0);
        noisy[10] = 7;
        assert!(parse_health_log(&noisy).is_none(), "zone réservée non nulle");
        assert!(parse_health_log(&[0u8; 100]).is_none());
    }
}
