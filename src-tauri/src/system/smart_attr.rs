//! Décodage de la table d'attributs SMART ATA (MSStorageDriver_FailurePredictData,
//! champ `VendorSpecific`).
//!
//! `Get-StorageReliabilityCounter` n'expose pas le nombre de secteurs
//! réalloués : le lire là donnait toujours « 0 », y compris sur un disque en
//! fin de vie. La valeur réelle est l'attribut SMART 5, lu ici. Les disques
//! NVMe et la plupart des boîtiers USB n'exposent pas cette table : la valeur
//! est alors absente, jamais remplacée par zéro.

/// Attributs utiles au diagnostic. `None` = non exposé par le disque.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AtaSmart {
    /// Attribut 5 — secteurs réalloués.
    pub reallocated: Option<u64>,
    /// Attribut 197 — secteurs en attente de réallocation.
    pub pending: Option<u64>,
    /// Attribut 198 — secteurs irrécupérables hors ligne.
    pub offline_uncorrectable: Option<u64>,
}

/// Décode `VendorSpecific` : 2 octets de version puis 30 entrées de 12 octets
/// (identifiant, drapeaux ×2, valeur, pire valeur, valeur brute ×6, réservé).
pub fn parse_vendor_specific(data: &[u8]) -> AtaSmart {
    let mut out = AtaSmart::default();
    if data.len() < 2 + 12 {
        return out;
    }
    for entry in data[2..].as_chunks::<12>().0.iter().take(30) {
        let id = entry[0];
        if id == 0 {
            continue;
        }
        let mut raw = [0u8; 8];
        raw[..6].copy_from_slice(&entry[5..11]);
        let value = u64::from_le_bytes(raw);
        match id {
            5 => out.reallocated = Some(value),
            197 => out.pending = Some(value),
            198 => out.offline_uncorrectable = Some(value),
            _ => {}
        }
    }
    out
}

/// Décode la forme hexadécimale produite par le script PowerShell.
pub fn parse_hex(hex: &str) -> AtaSmart {
    let h = hex.trim();
    if h.is_empty() || !h.len().is_multiple_of(2) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return AtaSmart::default();
    }
    let bytes: Vec<u8> = (0..h.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&h[i..i + 2], 16).ok())
        .collect();
    parse_vendor_specific(&bytes)
}

/// Fragment PowerShell : remplit `$__smart` (index de disque → table SMART en
/// hexadécimal). Le lien se fait par l'identifiant PnP du disque.
pub const PS_SMART_MAP: &str = r#"
$__smart = @{}
try {
    $__pnp = @{}
    Get-CimInstance Win32_DiskDrive -ErrorAction SilentlyContinue | ForEach-Object {
        if ($_.PNPDeviceID) { $__pnp[([string]$_.PNPDeviceID).ToUpperInvariant()] = [int]$_.Index }
    }
    Get-CimInstance -Namespace root\wmi -ClassName MSStorageDriver_FailurePredictData -ErrorAction SilentlyContinue | ForEach-Object {
        $__inst = ([string]$_.InstanceName).ToUpperInvariant() -replace '_\d+$',''
        if ($__pnp.ContainsKey($__inst) -and $_.VendorSpecific) {
            $__smart[$__pnp[$__inst]] = -join ($_.VendorSpecific | ForEach-Object { '{0:x2}' -f $_ })
        }
    }
} catch {}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn table(attrs: &[(u8, u64)]) -> Vec<u8> {
        let mut d = vec![0u8; 362];
        d[0] = 0x10;
        for (i, (id, raw)) in attrs.iter().enumerate() {
            let o = 2 + i * 12;
            d[o] = *id;
            d[o + 3] = 100;
            d[o + 4] = 100;
            d[o + 5..o + 11].copy_from_slice(&raw.to_le_bytes()[..6]);
        }
        d
    }

    #[test]
    fn reads_reallocated_pending_and_uncorrectable() {
        let t = table(&[(1, 0), (5, 24), (9, 31_337), (197, 8), (198, 3)]);
        let s = parse_vendor_specific(&t);
        assert_eq!(s.reallocated, Some(24));
        assert_eq!(s.pending, Some(8));
        assert_eq!(s.offline_uncorrectable, Some(3));
    }

    #[test]
    fn healthy_disk_reports_zero_not_absent() {
        let s = parse_vendor_specific(&table(&[(5, 0), (197, 0)]));
        assert_eq!(s.reallocated, Some(0));
        assert_eq!(s.pending, Some(0));
        assert_eq!(s.offline_uncorrectable, None, "attribut non exposé : absent, pas zéro");
    }

    #[test]
    fn missing_table_means_unknown() {
        assert_eq!(parse_vendor_specific(&[]), AtaSmart::default());
        assert_eq!(parse_hex(""), AtaSmart::default());
        assert_eq!(parse_hex("zz"), AtaSmart::default());
        assert_eq!(parse_hex("abc"), AtaSmart::default());
    }

    #[test]
    fn hex_round_trip() {
        let t = table(&[(5, 1_000_000)]);
        let hex: String = t.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(parse_hex(&hex).reallocated, Some(1_000_000));
    }
}
