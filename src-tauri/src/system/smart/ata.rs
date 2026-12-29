//! Décodage SMART ATA : secteur d'attributs, secteur de seuils, IDENTIFY DEVICE.
//! Aucun accès au matériel ici : ces fonctions reçoivent les 512 octets bruts.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SmartAttr {
    pub id: u8,
    pub name: String,
    pub current: u8,
    pub worst: u8,
    /// Seuil constructeur ; `None` si le secteur de seuils n'a pas pu être lu.
    pub threshold: Option<u8>,
    pub raw: u64,
    /// Les 6 octets bruts, poids fort d'abord (comme CrystalDiskInfo).
    pub raw_hex: String,
    /// Lecture humaine de la valeur brute quand son sens est établi.
    pub raw_display: String,
    /// Attribut « pré-panne » : passer sous le seuil annonce une panne.
    pub prefail: bool,
    /// "ok", "warn" ou "bad".
    pub status: String,
}

/// Nom d'un attribut. Les identifiants sont ceux en usage chez les
/// constructeurs ; un identifiant inconnu est affiché tel quel, sans invention.
pub fn attr_name(id: u8) -> &'static str {
    match id {
        1 => "Taux d'erreurs de lecture",
        2 => "Performance de débit",
        3 => "Temps de mise en rotation",
        4 => "Nombre de démarrages/arrêts",
        5 => "Secteurs réalloués",
        7 => "Taux d'erreurs de positionnement",
        8 => "Performance de positionnement",
        9 => "Heures de fonctionnement",
        10 => "Tentatives de mise en rotation",
        11 => "Tentatives de recalibrage",
        12 => "Nombre de mises sous tension",
        13 => "Taux d'erreurs de lecture logicielles",
        22 => "Niveau d'hélium",
        160 => "Secteurs non corrigibles (SSD)",
        161 => "Blocs de réserve valides",
        163 => "Blocs défectueux d'origine",
        164 => "Nombre total d'effacements",
        165 => "Nombre maximal d'effacements",
        166 => "Nombre minimal d'effacements",
        167 => "Nombre moyen d'effacements",
        168 => "Erreurs du lien SATA (PHY)",
        169 => "Durée de vie restante",
        170 => "Blocs de réserve disponibles",
        171 => "Échecs de programmation",
        172 => "Échecs d'effacement",
        173 => "Niveau d'usure (effacements moyens)",
        174 => "Coupures de courant inattendues",
        175 => "Échecs de programmation (pire puce)",
        176 => "Échecs d'effacement (pire puce)",
        177 => "Niveau d'usure",
        178 => "Blocs de réserve utilisés (pire puce)",
        179 => "Blocs de réserve utilisés (total)",
        180 => "Blocs de réserve inutilisés",
        181 => "Échecs de programmation (total)",
        182 => "Échecs d'effacement (total)",
        183 => "Erreurs de vitesse du lien SATA",
        184 => "Erreurs de bout en bout",
        187 => "Erreurs non corrigibles signalées",
        188 => "Délais de commande dépassés",
        189 => "Écritures à trop grande hauteur de vol",
        190 => "Température du flux d'air",
        191 => "Erreurs dues aux chocs",
        192 => "Arrêts d'urgence (coupures de courant)",
        193 => "Cycles de chargement/déchargement",
        194 => "Température",
        195 => "Erreurs corrigées par ECC",
        196 => "Événements de réallocation",
        197 => "Secteurs en attente de réallocation",
        198 => "Secteurs non corrigibles",
        199 => "Erreurs CRC UltraDMA (câble)",
        200 => "Taux d'erreurs d'écriture",
        201 => "Taux d'erreurs de lecture logicielles",
        202 => "Durée de vie utilisée",
        203 => "Erreurs de fin de course",
        204 => "Corrections ECC logicielles",
        205 => "Taux d'aspérités thermiques",
        206 => "Hauteur de vol",
        207 => "Courant de rotation élevé",
        209 => "Performance de positionnement hors ligne",
        210 => "Vibrations en écriture",
        211 => "Vibrations en écriture",
        212 => "Chocs en écriture",
        220 => "Décalage du disque",
        221 => "Erreurs dues aux chocs (accéléromètre)",
        222 => "Heures en charge",
        223 => "Tentatives de chargement/déchargement",
        224 => "Frottement en charge",
        225 => "Cycles de chargement/déchargement",
        226 => "Temps de chargement",
        227 => "Amplification du couple",
        228 => "Cycles de rétraction (coupure)",
        230 => "Amplitude des têtes / état de protection",
        231 => "Durée de vie restante (SSD)",
        232 => "Endurance restante / réserve disponible",
        233 => "Indicateur d'usure du support",
        234 => "Nombre d'effacements moyen/maximal",
        235 => "Blocs valides / coupures inattendues",
        240 => "Heures de vol des têtes",
        241 => "Total écrit par l'hôte",
        242 => "Total lu par l'hôte",
        243 => "Total écrit par l'hôte (étendu)",
        244 => "Total lu par l'hôte (étendu)",
        245 => "Durée de vie restante (mémoire flash)",
        246 => "Total écrit par l'hôte (secteurs)",
        247 => "Pages programmées par l'hôte",
        248 => "Pages programmées en arrière-plan",
        249 => "Écritures NAND (Go)",
        250 => "Tentatives après erreur de lecture",
        251 => "Réserve minimale restante",
        252 => "Blocs défectueux ajoutés",
        254 => "Chutes libres détectées",
        _ => "",
    }
}

/// Le secteur est-il une réponse plausible ? (pas un tampon vide, au moins un attribut)
pub fn looks_like_smart_data(sector: &[u8]) -> bool {
    sector.len() >= 512 && sector[2..362].chunks_exact(12).any(|e| e[0] != 0) && sector[..512].iter().any(|b| *b != 0)
}

/// Somme de contrôle du secteur (la somme des 512 octets vaut 0 modulo 256).
pub fn checksum_ok(sector: &[u8]) -> bool {
    sector.len() >= 512 && sector[..512].iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0
}

fn raw_display(id: u8, raw: u64) -> String {
    match id {
        // Température : octet de poids faible. Les autres octets portent
        // souvent le minimum et le maximum, d'où une valeur brute énorme.
        190 | 194 => {
            let t = raw & 0xFF;
            let (min, max) = ((raw >> 16) & 0xFF, (raw >> 32) & 0xFF);
            if min > 0 && max >= t && max < 120 && min <= t {
                format!("{t} °C (min {min}, max {max})")
            } else {
                format!("{t} °C")
            }
        }
        9 | 240 => {
            let h = raw & 0xFFFF_FFFF;
            format!("{h} h ({:.0} jours)", h as f64 / 24.0)
        }
        3 => format!("{} ms", raw & 0xFFFF),
        _ => raw.to_string(),
    }
}

/// Décode le secteur d'attributs, complété par le secteur de seuils s'il est fourni.
pub fn parse_attributes(data: &[u8], thresholds: Option<&[u8]>) -> Vec<SmartAttr> {
    let mut out = Vec::new();
    if data.len() < 362 {
        return out;
    }
    let seuils: std::collections::HashMap<u8, u8> = thresholds
        .filter(|t| t.len() >= 362)
        .map(|t| t[2..362].chunks_exact(12).filter(|e| e[0] != 0).map(|e| (e[0], e[1])).collect())
        .unwrap_or_default();
    for e in data[2..362].chunks_exact(12) {
        let id = e[0];
        if id == 0 {
            continue;
        }
        let flags = u16::from_le_bytes([e[1], e[2]]);
        let mut raw8 = [0u8; 8];
        raw8[..6].copy_from_slice(&e[5..11]);
        let raw = u64::from_le_bytes(raw8);
        let threshold = thresholds.is_some().then(|| seuils.get(&id).copied().unwrap_or(0));
        let prefail = flags & 1 != 0;
        let current = e[3];
        // Sous le seuil : panne annoncée (pré-panne) ou usure dépassée.
        let below = matches!(threshold, Some(t) if t > 0 && current <= t);
        let status = if below {
            if prefail { "bad" } else { "warn" }
        } else if matches!(id, 5 | 196 | 197 | 198) && raw > 0 {
            "warn"
        } else {
            "ok"
        };
        let name = attr_name(id);
        out.push(SmartAttr {
            id,
            name: if name.is_empty() { format!("Attribut constructeur {id}") } else { name.to_string() },
            current,
            worst: e[4],
            threshold,
            raw,
            raw_hex: e[5..11].iter().rev().map(|b| format!("{b:02X}")).collect(),
            raw_display: raw_display(id, raw),
            prefail,
            status: status.to_string(),
        });
    }
    out
}

/// Informations d'identification (IDENTIFY DEVICE, 256 mots de 16 bits).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct AtaIdentity {
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub sectors: u64,
    /// `Some(0)` : pas de rotation déclarée ; `Some(1)` : SSD ; sinon tours/minute.
    pub rotation_rate: Option<u16>,
    pub smart_supported: bool,
    pub smart_enabled: bool,
    pub trim_supported: bool,
    /// Débit SATA négocié : "1,5 Gbit/s", "3 Gbit/s", "6 Gbit/s".
    pub sata_speed: String,
}

fn ata_string(id: &[u8], first_word: usize, words: usize) -> String {
    // Chaque mot est stocké octets inversés.
    let mut s = String::new();
    for w in first_word..first_word + words {
        let (hi, lo) = (id[w * 2 + 1], id[w * 2]);
        for b in [hi, lo] {
            s.push(if (0x20..0x7F).contains(&b) { b as char } else { ' ' });
        }
    }
    s.trim().to_string()
}

pub fn parse_identify(id: &[u8]) -> Option<AtaIdentity> {
    if id.len() < 512 {
        return None;
    }
    let word = |n: usize| u16::from_le_bytes([id[n * 2], id[n * 2 + 1]]);
    let model = ata_string(id, 27, 20);
    if model.is_empty() {
        return None;
    }
    let lba28 = (word(60) as u64) | ((word(61) as u64) << 16);
    let lba48 = (0..4).fold(0u64, |acc, i| acc | ((word(100 + i) as u64) << (16 * i)));
    let rot = word(217);
    let cur = word(77);
    let sata_speed = match (cur >> 1) & 0x7 {
        1 => "1,5 Gbit/s",
        2 => "3 Gbit/s",
        3 => "6 Gbit/s",
        _ => "",
    };
    Some(AtaIdentity {
        model,
        serial: ata_string(id, 10, 10),
        firmware: ata_string(id, 23, 4),
        sectors: if word(83) & 0x0400 != 0 && lba48 != 0 { lba48 } else { lba28 },
        rotation_rate: (rot != 0xFFFF).then_some(rot),
        smart_supported: word(82) & 1 != 0,
        smart_enabled: word(85) & 1 != 0,
        trim_supported: word(169) & 1 != 0,
        sata_speed: sata_speed.to_string(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sector(attrs: &[(u8, u16, u8, u8, u64)]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        s[0] = 0x10;
        for (i, (id, flags, cur, worst, raw)) in attrs.iter().enumerate() {
            let o = 2 + i * 12;
            s[o] = *id;
            s[o + 1..o + 3].copy_from_slice(&flags.to_le_bytes());
            s[o + 3] = *cur;
            s[o + 4] = *worst;
            s[o + 5..o + 11].copy_from_slice(&raw.to_le_bytes()[..6]);
        }
        let sum = s[..511].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        s[511] = 0u8.wrapping_sub(sum);
        s
    }

    pub(crate) fn thresholds(t: &[(u8, u8)]) -> Vec<u8> {
        let mut s = vec![0u8; 512];
        for (i, (id, th)) in t.iter().enumerate() {
            s[2 + i * 12] = *id;
            s[3 + i * 12] = *th;
        }
        s
    }

    #[test]
    fn attributes_are_decoded_with_thresholds_and_status() {
        let data = sector(&[
            (5, 0x0033, 100, 100, 8),
            (9, 0x0032, 87, 87, 12_345),
            (194, 0x0022, 64, 40, 0x0000_0033_0012_0024),
            (197, 0x0032, 100, 100, 0),
            (1, 0x000F, 30, 30, 77),
            (233, 0x0032, 5, 5, 0),
            (199, 0x003E, 200, 200, 3),
        ]);
        let th = thresholds(&[(5, 36), (1, 44), (233, 10), (9, 0)]);
        assert!(checksum_ok(&data) && looks_like_smart_data(&data));
        let a = parse_attributes(&data, Some(&th));
        assert_eq!(a.len(), 7);
        let by = |id: u8| a.iter().find(|x| x.id == id).unwrap();
        assert_eq!(by(5).raw, 8);
        assert_eq!(by(5).status, "warn", "secteurs réalloués > 0");
        assert_eq!(by(5).threshold, Some(36));
        assert_eq!(by(5).raw_hex, "000000000008");
        assert_eq!(by(9).raw_display, "12345 h (514 jours)");
        assert_eq!(by(194).raw_display, "36 °C (min 18, max 51)");
        assert_eq!(by(197).status, "ok");
        assert_eq!(by(1).status, "bad", "pré-panne sous le seuil");
        assert_eq!(by(233).status, "warn", "usure sous le seuil, pas pré-panne");
        assert_eq!(by(199).status, "ok");
        assert_eq!(by(199).threshold, Some(0), "attribut sans seuil dans le secteur de seuils");
    }

    #[test]
    fn without_thresholds_none_is_invented() {
        let data = sector(&[(1, 0x000F, 1, 1, 0), (250, 0, 100, 100, 5)]);
        let a = parse_attributes(&data, None);
        assert_eq!(a[0].threshold, None);
        assert_eq!(a[0].status, "ok", "sans seuil lu, pas de verdict sur le seuil");
        assert_eq!(a[1].name, "Tentatives après erreur de lecture");
        assert_eq!(parse_attributes(&sector(&[(123, 0, 1, 1, 0)]), None)[0].name, "Attribut constructeur 123");
    }

    #[test]
    fn empty_or_garbage_sector_is_rejected() {
        assert!(!looks_like_smart_data(&vec![0u8; 512]));
        assert!(!looks_like_smart_data(&[1, 2, 3]));
        assert!(parse_attributes(&[0u8; 10], None).is_empty());
    }

    pub(crate) fn identify(model: &str, serial: &str, fw: &str, sectors: u64, rot: u16) -> Vec<u8> {
        let mut id = vec![0u8; 512];
        let mut put = |first: usize, words: usize, text: &str| {
            let mut bytes = text.as_bytes().to_vec();
            bytes.resize(words * 2, b' ');
            for w in 0..words {
                id[(first + w) * 2 + 1] = bytes[w * 2];
                id[(first + w) * 2] = bytes[w * 2 + 1];
            }
        };
        put(27, 20, model);
        put(10, 10, serial);
        put(23, 4, fw);
        let mut setw = |n: usize, v: u16| id[n * 2..n * 2 + 2].copy_from_slice(&v.to_le_bytes());
        setw(83, 0x0400);
        for i in 0..4 {
            setw(100 + i, (sectors >> (16 * i)) as u16);
        }
        setw(217, rot);
        setw(82, 1);
        setw(85, 1);
        setw(169, 1);
        setw(77, 3 << 1);
        id
    }

    #[test]
    fn identify_strings_and_capacity() {
        let id = identify("Samsung SSD 870 EVO 1TB", "S5Y1NX0R123456", "SVT02B6Q", 1_953_525_168, 1);
        let i = parse_identify(&id).unwrap();
        assert_eq!(i.model, "Samsung SSD 870 EVO 1TB");
        assert_eq!(i.serial, "S5Y1NX0R123456");
        assert_eq!(i.firmware, "SVT02B6Q");
        assert_eq!(i.sectors, 1_953_525_168);
        assert_eq!(i.rotation_rate, Some(1));
        assert!(i.smart_supported && i.smart_enabled && i.trim_supported);
        assert_eq!(i.sata_speed, "6 Gbit/s");
        assert!(parse_identify(&vec![0u8; 512]).is_none());
    }
}
