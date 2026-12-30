//! Décodage des clés produit Microsoft stockées dans `DigitalProductId`.
//!
//! Les anciens scripts appliquaient l'algorithme de Windows 7 à toutes les
//! versions. Depuis Windows 8, la clé contient la lettre « N » dont la
//! position est codée à part : sans cette étape, la clé exportée était fausse
//! sur Windows 8, 10 et 11 (25 caractères d'apparence correcte, mais invalides).
//!
//! Limites, à dire clairement dans les exports :
//! - une machine activée par licence numérique ne contient qu'une clé
//!   générique, identique sur tous les PC de la même édition : elle ne permet
//!   pas de réactiver, c'est le matériel ou le compte Microsoft qui porte la
//!   licence ;
//! - Office 2013 et suivants ne conservent que les 5 derniers caractères.

const ALPHABET: &[u8; 24] = b"BCDFGHJKMPQRTVWXY2346789";

/// Position de la clé dans `DigitalProductId` (Windows, Office ≤ 2007).
pub const OFFSET_WINDOWS: usize = 52;
/// Position de la clé dans `DigitalProductId` d'Office 2010.
pub const OFFSET_OFFICE_2010: usize = 808;

/// Décode les 15 octets de clé situés à `offset`. Renvoie `None` si le
/// tableau est trop court ou si la zone est vide (clé effacée après activation
/// en volume).
pub fn decode_digital_product_id(dpid: &[u8], offset: usize) -> Option<String> {
    let mut key: [u8; 15] = dpid.get(offset..offset + 15)?.try_into().ok()?;
    if key.iter().all(|b| *b == 0) {
        return None;
    }
    // Bit 3 du dernier octet : clé au format Windows 8+ (contient un « N »).
    // (Le test historique « (octet / 6) & 1 » revient au même sur une vraie
    // clé, dont la valeur tient sur 114 bits ; lire le bit est plus direct.)
    let has_n = key[14] & 0x08 != 0;
    key[14] &= 0xF7;

    let mut chars = [0u8; 25];
    let mut last = 0usize;
    for slot in chars.iter_mut().rev() {
        let mut cur: u32 = 0;
        for b in key.iter_mut().rev() {
            cur = cur * 256 + *b as u32;
            *b = (cur / 24) as u8;
            cur %= 24;
        }
        *slot = ALPHABET[cur as usize];
        last = cur as usize;
    }

    let mut out: Vec<u8> = if has_n {
        // Le premier caractère décodé donne la position du « N » ; il est
        // remplacé par les caractères suivants, « N » inséré à cette position.
        let mut v = chars[1..].to_vec();
        v.insert(last, b'N');
        v
    } else {
        chars.to_vec()
    };
    for i in [20, 15, 10, 5] {
        out.insert(i, b'-');
    }
    String::from_utf8(out).ok()
}

/// Clés génériques d'installation de Windows 10/11 : elles signalent une
/// licence numérique (ou une activation en volume) et ne sont pas la licence.
const GENERIC_KEYS: &[(&str, &str)] = &[
    ("YTMG3-N6DKC-DKB77-7M9GH-8HVX7", "Famille"),
    ("4CPRK-NM3K3-X6XXQ-RXX86-WXCHW", "Famille N"),
    ("BT79Q-G7N6G-PGBYW-4YWX6-6F4BT", "Famille unilingue"),
    ("VK7JG-NPHTM-C97JM-9MPGT-3V66T", "Professionnel"),
    ("2B87N-8KFHP-DKV6R-Y2C8J-PKCKT", "Professionnel N"),
    ("YNMGQ-8RYV3-4PGQ3-C8XTP-7CFBY", "Éducation"),
    ("XGVPP-NMH47-7TTHJ-W3FW7-8HV2C", "Entreprise"),
    ("TX9XD-98N7V-6WMQ6-BX7FG-H8Q99", "Famille (KMS)"),
    ("W269N-WFGWX-YVC9B-4J6C9-T83GX", "Professionnel (KMS)"),
    ("NW6C2-QMPVW-D7KKK-3GKT6-VCFB2", "Éducation (KMS)"),
    ("NPPR9-FWDCX-D2C8J-H872K-2YT43", "Entreprise (KMS)"),
];

/// Édition correspondant à une clé générique, sinon `None`.
pub fn generic_key_edition(key: &str) -> Option<&'static str> {
    let k = key.trim().to_uppercase();
    GENERIC_KEYS.iter().find(|(g, _)| *g == k).map(|(_, e)| *e)
}

/// Forme attendue : 5 blocs de 5 caractères de l'alphabet des clés (plus « N »).
pub fn looks_like_product_key(key: &str) -> bool {
    let blocks: Vec<&str> = key.split('-').collect();
    blocks.len() == 5
        && blocks.iter().all(|b| b.len() == 5 && b.bytes().all(|c| ALPHABET.contains(&c) || c == b'N'))
}

/// Clé produit de Windows lue dans le registre, avec sa nature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryKey {
    /// Clé propre à cette machine.
    Unique(String),
    /// Clé générique d'une édition : licence numérique ou activation en volume.
    Generic { key: String, edition: &'static str },
    /// Aucune clé exploitable dans le registre.
    Absent,
}

pub fn classify(decoded: Option<String>) -> RegistryKey {
    match decoded {
        Some(k) if looks_like_product_key(&k) => match generic_key_edition(&k) {
            Some(edition) => RegistryKey::Generic { key: k, edition },
            None => RegistryKey::Unique(k),
        },
        _ => RegistryKey::Absent,
    }
}

/// Clé Windows du registre de la machine (`DigitalProductId`).
#[cfg(target_os = "windows")]
pub fn windows_registry_key() -> RegistryKey {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    use winreg::RegKey;
    let dpid: Option<Vec<u8>> = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|k| k.get_raw_value("DigitalProductId").ok())
        .map(|v| v.bytes.to_vec());
    classify(dpid.and_then(|d| decode_digital_product_id(&d, OFFSET_WINDOWS)))
}

#[cfg(not(target_os = "windows"))]
pub fn windows_registry_key() -> RegistryKey {
    RegistryKey::Absent
}

/// Clé Windows à afficher : la clé OEM du firmware si elle existe (`oem`),
/// sinon la clé du registre avec sa nature. Chaîne vide si aucune clé.
pub fn windows_key_display(oem: &str) -> String {
    let oem = oem.trim();
    if !oem.is_empty() {
        return oem.to_string();
    }
    describe_registry_key(windows_registry_key())
}

pub fn describe_registry_key(key: RegistryKey) -> String {
    match key {
        RegistryKey::Unique(k) => k,
        RegistryKey::Generic { key, edition } => format!(
            "{key} (clé générique {edition} : licence numérique liée au matériel ou au compte Microsoft, rien à ressaisir)"
        ),
        RegistryKey::Absent => String::new(),
    }
}

/// Clé Office à afficher : clés complètes du registre (Office 2010 et
/// antérieurs) si elles existent, sinon `fallback` (5 derniers caractères).
pub fn office_key_display(fallback: &str) -> String {
    let full: Vec<String> = office_registry_keys().into_iter().map(|k| format!("{} ({})", k.key, k.product)).collect();
    if full.is_empty() { fallback.to_string() } else { full.join(" ; ") }
}

/// Clé d'une installation Office MSI trouvée dans le registre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeKey {
    pub product: String,
    /// Version du registre : « 12.0 » (2007), « 14.0 » (2010)…
    pub version: String,
    pub key: String,
}

/// Position de la clé selon la version d'Office, `None` si elle n'est pas
/// récupérable (2013 et suivants : seuls les 5 derniers caractères existent).
pub fn office_key_offset(version: &str) -> Option<usize> {
    let major: u32 = version.split('.').next()?.parse().ok()?;
    match major {
        0..=12 => Some(OFFSET_WINDOWS),
        14 => Some(OFFSET_OFFICE_2010),
        _ => None,
    }
}

/// Clés Office MSI complètes présentes dans le registre (Office 2010 et antérieurs).
#[cfg(target_os = "windows")]
pub fn office_registry_keys() -> Vec<OfficeKey> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY};
    use winreg::RegKey;
    let mut found: Vec<OfficeKey> = Vec::new();
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Ok(office) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(r"SOFTWARE\Microsoft\Office", KEY_READ | view)
        else {
            continue;
        };
        for version in office.enum_keys().flatten() {
            let Some(offset) = office_key_offset(&version) else { continue };
            let Ok(reg) = office.open_subkey_with_flags(format!(r"{version}\Registration"), KEY_READ | view) else { continue };
            for guid in reg.enum_keys().flatten() {
                let Ok(entry) = reg.open_subkey_with_flags(&guid, KEY_READ | view) else { continue };
                let Ok(raw) = entry.get_raw_value("DigitalProductID") else { continue };
                let Some(key) = decode_digital_product_id(&raw.bytes, offset).filter(|k| looks_like_product_key(k)) else { continue };
                let product: String = entry.get_value("ProductName").unwrap_or_else(|_| "Microsoft Office".to_string());
                if !found.iter().any(|f| f.key == key) {
                    found.push(OfficeKey { product, version: version.clone(), key });
                }
            }
        }
    }
    found
}

#[cfg(not(target_os = "windows"))]
pub fn office_registry_keys() -> Vec<OfficeKey> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodage inverse, écrit indépendamment du décodeur : construit le
    /// nombre en base 24 à partir de la clé, comme le fait Microsoft.
    fn encode(key: &str) -> [u8; 15] {
        let plain: Vec<u8> = key.bytes().filter(|c| *c != b'-').collect();
        assert_eq!(plain.len(), 25);
        let n_pos = plain.iter().position(|c| *c == b'N');
        let digits: Vec<u32> = match n_pos {
            Some(p) => {
                let mut d = vec![p as u32];
                d.extend(plain.iter().filter(|c| **c != b'N').map(|c| ALPHABET.iter().position(|a| a == c).unwrap() as u32));
                d
            }
            None => plain.iter().map(|c| ALPHABET.iter().position(|a| a == c).unwrap() as u32).collect(),
        };
        assert_eq!(digits.len(), 25);
        let mut value: u128 = 0;
        for d in digits {
            value = value * 24 + d as u128;
        }
        let mut bytes = [0u8; 15];
        bytes.copy_from_slice(&value.to_le_bytes()[..15]);
        if n_pos.is_some() {
            bytes[14] |= 0x08;
        }
        bytes
    }

    fn dpid(key: &str, offset: usize) -> Vec<u8> {
        let mut d = vec![0u8; offset + 15 + 20];
        d[offset..offset + 15].copy_from_slice(&encode(key));
        d
    }

    #[test]
    fn decodes_windows_8_plus_keys_with_n() {
        // Clés génériques publiques de Windows 10/11 : toutes contiennent « N ».
        for (key, _) in GENERIC_KEYS {
            assert_eq!(
                decode_digital_product_id(&dpid(key, OFFSET_WINDOWS), OFFSET_WINDOWS).as_deref(),
                Some(*key),
                "{key}"
            );
        }
    }

    #[test]
    fn n_in_first_and_late_positions() {
        for key in ["NBCDF-GHJKM-PQRTV-WXY23-46789", "BCDFG-HJKMP-QRTVW-XY2N3-46789"] {
            assert_eq!(decode_digital_product_id(&dpid(key, 52), 52).as_deref(), Some(key));
        }
    }

    #[test]
    fn decodes_legacy_keys_without_n() {
        // Format Windows 7 / Office ≤ 2010 : pas de « N ».
        let key = "BCDFG-HJKMP-QRTVW-XY234-6789B";
        assert_eq!(decode_digital_product_id(&dpid(key, 52), 52).as_deref(), Some(key));
        assert_eq!(decode_digital_product_id(&dpid(key, OFFSET_OFFICE_2010), OFFSET_OFFICE_2010).as_deref(), Some(key));
    }

    #[test]
    fn short_or_blank_data_gives_nothing() {
        assert_eq!(decode_digital_product_id(&[0u8; 40], 52), None, "tableau trop court");
        assert_eq!(decode_digital_product_id(&[0u8; 200], 52), None, "zone vide : pas de clé inventée");
        assert_eq!(classify(None), RegistryKey::Absent);
        assert_eq!(classify(Some("BBBBB-BBBBB".into())), RegistryKey::Absent);
    }

    #[test]
    fn generic_keys_are_flagged() {
        assert_eq!(generic_key_edition("vk7jg-nphtm-c97jm-9mpgt-3v66t"), Some("Professionnel"));
        assert_eq!(generic_key_edition("BCDFG-HJKMP-QRTVW-XY2N3-46789"), None);
        assert!(matches!(
            classify(Some("YTMG3-N6DKC-DKB77-7M9GH-8HVX7".into())),
            RegistryKey::Generic { edition: "Famille", .. }
        ));
        assert!(matches!(classify(Some("BCDFG-HJKMP-QRTVW-XY2N3-46789".into())), RegistryKey::Unique(_)));
    }

    #[test]
    fn generic_key_is_explained_not_presented_as_the_licence() {
        let d = describe_registry_key(RegistryKey::Generic { key: "VK7JG-NPHTM-C97JM-9MPGT-3V66T".into(), edition: "Professionnel" });
        assert!(d.starts_with("VK7JG-NPHTM-C97JM-9MPGT-3V66T (clé générique Professionnel"));
        assert_eq!(describe_registry_key(RegistryKey::Absent), "");
        assert_eq!(describe_registry_key(RegistryKey::Unique("BCDFG-HJKMP-QRTVW-XY2N3-46789".into())), "BCDFG-HJKMP-QRTVW-XY2N3-46789");
    }

    #[test]
    fn office_offsets_by_version() {
        assert_eq!(office_key_offset("12.0"), Some(52));
        assert_eq!(office_key_offset("14.0"), Some(808));
        assert_eq!(office_key_offset("15.0"), None, "Office 2013 : clé complète non conservée");
        assert_eq!(office_key_offset("16.0"), None);
        assert_eq!(office_key_offset("Common"), None);
    }
}
