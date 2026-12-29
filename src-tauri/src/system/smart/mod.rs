//! Santé des disques, lue directement sur le matériel : table SMART complète
//! des disques SATA (attributs, seuils, valeurs brutes), journal de santé des
//! NVMe, et disques placés dans un boîtier USB (commandes SAT pour le SATA,
//! ponts ASMedia / Realtek / JMicron pour le NVMe).
//!
//! Rien n'est estimé : une valeur que le disque ne fournit pas reste absente,
//! et la méthode de lecture (ou la raison de l'échec) est toujours indiquée.

pub mod ata;
pub mod capacity;
pub mod cdb;
pub mod nvme;
#[cfg(target_os = "windows")]
mod io;

use self::ata::{AtaIdentity, SmartAttr};
use self::nvme::NvmeHealth;
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiskHealth {
    pub index: u32,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    /// "SATA", "NVMe", "USB"…
    pub bus: String,
    /// "HDD (7200 tr/min)", "SSD", "SSD NVMe" ou "Inconnu".
    pub kind: String,
    pub size_bytes: u64,
    pub removable: bool,
    /// Comment les données ont été obtenues ; "indisponible" sinon.
    pub method: String,
    /// Pourquoi rien n'a pu être lu (vide si la lecture a réussi).
    pub error: String,
    pub smart_supported: Option<bool>,
    pub smart_enabled: Option<bool>,
    pub trim_supported: Option<bool>,
    pub sata_speed: String,
    pub temperature_c: Option<i32>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    /// Durée de vie restante en % (SSD), telle que déclarée par le disque.
    pub life_remaining_percent: Option<u8>,
    pub data_written_gb: Option<f64>,
    pub data_read_gb: Option<f64>,
    pub reallocated_sectors: Option<u64>,
    pub pending_sectors: Option<u64>,
    pub uncorrectable_sectors: Option<u64>,
    pub crc_errors: Option<u64>,
    /// "ok", "warn", "bad" ou "unknown".
    pub verdict_level: String,
    pub verdict: String,
    /// Ce qui motive le verdict.
    pub problems: Vec<String>,
    /// Remarques qui ne dégradent pas le verdict (câble, température passée…).
    pub notes: Vec<String>,
    pub attributes: Vec<SmartAttr>,
    pub nvme: Option<NvmeHealth>,
    /// Indice de confiance (sans test de capacité à ce stade).
    pub trust: Option<capacity::Trust>,
}

pub fn bus_name(bus_type: u32) -> &'static str {
    match bus_type {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "IEEE 1394",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        10 => "SAS",
        11 => "SATA",
        12 => "Carte SD",
        13 => "MMC",
        14 => "Virtuel",
        15 => "Disque virtuel",
        16 => "Espaces de stockage",
        17 => "NVMe",
        _ => "Inconnu",
    }
}

fn attr(attrs: &[SmartAttr], id: u8) -> Option<&SmartAttr> {
    attrs.iter().find(|a| a.id == id)
}

/// Durée de vie restante d'un SSD SATA : valeur normalisée du premier
/// attribut d'usure présent. Le choix de l'attribut dépend du constructeur.
fn ssd_life(attrs: &[SmartAttr]) -> Option<u8> {
    [231u8, 233, 202, 169, 177]
        .iter()
        .filter_map(|id| attr(attrs, *id))
        .map(|a| a.current)
        .find(|v| (1..=100).contains(v))
}

/// Remplit les champs de synthèse à partir de la table ATA.
pub fn apply_ata(d: &mut DiskHealth, attrs: Vec<SmartAttr>, identity: Option<AtaIdentity>) {
    if let Some(id) = identity {
        d.model = id.model;
        if !id.serial.is_empty() { d.serial = id.serial; }
        if !id.firmware.is_empty() { d.firmware = id.firmware; }
        d.kind = match id.rotation_rate {
            Some(1) => "SSD".to_string(),
            Some(r) if r > 1 => format!("HDD ({r} tr/min)"),
            _ => d.kind.clone(),
        };
        if id.sectors > 0 && d.size_bytes == 0 {
            d.size_bytes = id.sectors * 512;
        }
        d.smart_supported = Some(id.smart_supported);
        d.smart_enabled = Some(id.smart_enabled);
        d.trim_supported = Some(id.trim_supported);
        d.sata_speed = id.sata_speed;
    }
    let raw = |id: u8| attr(&attrs, id).map(|a| a.raw);
    d.temperature_c = raw(194).or(raw(190)).map(|r| (r & 0xFF) as i32).filter(|t| (1..120).contains(t));
    d.power_on_hours = raw(9).map(|r| r & 0xFFFF_FFFF);
    d.power_cycles = raw(12);
    d.reallocated_sectors = raw(5);
    d.pending_sectors = raw(197);
    d.uncorrectable_sectors = raw(198);
    d.crc_errors = raw(199);
    if d.kind.starts_with("SSD") {
        d.life_remaining_percent = ssd_life(&attrs);
    }
    d.attributes = attrs;
}

pub fn apply_nvme(d: &mut DiskHealth, h: NvmeHealth) {
    d.kind = "SSD NVMe".to_string();
    d.temperature_c = Some(h.temperature_c);
    d.power_on_hours = Some(h.power_on_hours);
    d.power_cycles = Some(h.power_cycles);
    d.life_remaining_percent = Some(100u8.saturating_sub(h.percentage_used));
    d.data_written_gb = Some(h.data_written_gb);
    d.data_read_gb = Some(h.data_read_gb);
    d.uncorrectable_sectors = Some(h.media_errors);
    d.nvme = Some(h);
}

/// Verdict, à la manière de CrystalDiskInfo : « Mauvais » quand le disque
/// annonce lui-même une panne, « Prudence » dès les premiers secteurs
/// défectueux ou une usure avancée.
pub fn evaluate(d: &mut DiskHealth) {
    let mut bad: Vec<String> = Vec::new();
    let mut warn: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let has_data = !d.attributes.is_empty() || d.nvme.is_some();

    for a in &d.attributes {
        match a.status.as_str() {
            "bad" => bad.push(format!("« {} » ({}) est passé sous son seuil ({} ≤ {}) : panne annoncée par le disque.", a.name, a.id, a.current, a.threshold.unwrap_or(0))),
            "warn" if !matches!(a.id, 5 | 196 | 197 | 198) => {
                warn.push(format!("« {} » ({}) est sous son seuil d'usure ({} ≤ {}).", a.name, a.id, a.current, a.threshold.unwrap_or(0)))
            }
            _ => {}
        }
    }
    if let Some(n) = d.reallocated_sectors.filter(|n| *n > 0) {
        warn.push(format!("{n} secteur(s) réalloué(s) : la surface du disque se dégrade."));
    }
    if let Some(n) = d.pending_sectors.filter(|n| *n > 0) {
        warn.push(format!("{n} secteur(s) en attente de réallocation : des données sont peut-être déjà illisibles."));
    }
    if d.nvme.is_none() {
        if let Some(n) = d.uncorrectable_sectors.filter(|n| *n > 0) {
            warn.push(format!("{n} secteur(s) non corrigible(s)."));
        }
    }
    if let Some(h) = &d.nvme {
        for w in &h.warnings {
            if h.critical_warning & 0x02 != 0 && w.starts_with("Température") {
                warn.push(w.clone());
            } else {
                bad.push(format!("Alerte critique du disque : {w}."));
            }
        }
        if h.media_errors > 0 {
            warn.push(format!("{} erreur(s) du support (données non récupérées par le disque).", h.media_errors));
        }
        if h.available_spare <= h.spare_threshold && h.critical_warning & 0x01 == 0 {
            warn.push(format!("Réserve de blocs au seuil ({} % pour un seuil de {} %).", h.available_spare, h.spare_threshold));
        }
        if h.percentage_used >= 100 {
            warn.push(format!("Durée de vie annoncée dépassée ({} % consommés).", h.percentage_used));
        } else if h.percentage_used >= 90 {
            warn.push(format!("Fin de vie proche ({} % de la durée de vie consommés).", h.percentage_used));
        }
        if h.unsafe_shutdowns > 0 {
            notes.push(format!("{} arrêt(s) brutal(aux) (coupure de courant).", h.unsafe_shutdowns));
        }
        if h.critical_temp_minutes > 0 {
            notes.push(format!("{} minute(s) passée(s) à une température critique.", h.critical_temp_minutes));
        }
    } else if let Some(life) = d.life_remaining_percent {
        if life <= 10 {
            warn.push(format!("Usure avancée : {life} % de durée de vie restante (valeur du constructeur)."));
        }
    }
    if let Some(t) = d.temperature_c {
        let limit = if d.kind.starts_with("HDD") { 55 } else { 70 };
        if t >= limit {
            warn.push(format!("Température élevée : {t} °C."));
        }
    }
    if let Some(n) = d.crc_errors.filter(|n| *n > 0) {
        notes.push(format!("{n} erreur(s) CRC : câble ou connecteur SATA à vérifier (le disque lui-même n'est pas en cause)."));
    }
    if d.smart_enabled == Some(false) {
        notes.push("SMART est désactivé sur ce disque.".to_string());
    }

    let (level, verdict) = if !has_data {
        ("unknown", "Santé inconnue : le disque ou son boîtier n'a pas fourni de données.")
    } else if !bad.is_empty() {
        ("bad", "Mauvais : sauvegarder immédiatement et remplacer le disque.")
    } else if !warn.is_empty() {
        ("warn", "Prudence : sauvegarder et surveiller, le disque se dégrade.")
    } else {
        ("ok", "Correct : aucun signe de défaillance.")
    };
    d.verdict_level = level.to_string();
    d.verdict = verdict.to_string();
    bad.extend(warn);
    d.problems = bad;
    d.notes = notes;
    d.trust = Some(capacity::trust(&capacity::TrustInput {
        model: &d.model,
        serial: &d.serial,
        bus: &d.bus,
        size_bytes: d.size_bytes,
        health_read: has_data,
        health_level: level,
        capacity: None,
    }));
}

/// Identifiant du fabricant du pont USB dans un chemin de périphérique
/// (« USB\VID_152D&PID_0583\… » → 0x152D).
pub fn usb_vendor_id(pnp_path: &str) -> Option<u16> {
    let upper = pnp_path.to_uppercase();
    let pos = upper.find("VID_")?;
    u16::from_str_radix(upper.get(pos + 4..pos + 8)?, 16).ok()
}

pub const VID_JMICRON: u16 = 0x152D;
pub const VID_ASMEDIA: u16 = 0x174C;
pub const VID_REALTEK: u16 = 0x0BDA;

/// Ponts USB-NVMe à essayer, dans l'ordre. Le protocole JMicron commence par
/// un envoi vers le boîtier : il n'est tenté que sur un pont JMicron reconnu,
/// jamais à l'aveugle.
pub fn nvme_bridges_to_try(vendor: Option<u16>) -> &'static [&'static str] {
    match vendor {
        Some(VID_JMICRON) => &["jmicron"],
        Some(VID_ASMEDIA) => &["asmedia"],
        Some(VID_REALTEK) => &["realtek"],
        _ => &["asmedia", "realtek"],
    }
}

fn fmt_size(bytes: u64) -> String {
    if bytes == 0 {
        return "taille inconnue".to_string();
    }
    let gb = bytes as f64 / 1_000_000_000.0;
    if gb >= 1000.0 { format!("{:.2} To", gb / 1000.0) } else { format!("{gb:.0} Go") }
}

fn opt<T: std::fmt::Display>(v: &Option<T>, unit: &str) -> String {
    match v {
        Some(x) => format!("{x}{unit}"),
        None => "non fourni".to_string(),
    }
}

/// Rapport texte complet (export individuel et rapport de diagnostic).
pub fn render_text(disks: &[DiskHealth]) -> String {
    let mut o = String::new();
    o.push_str("SANTÉ DES DISQUES\n=================\n");
    if disks.is_empty() {
        o.push_str("Aucun disque physique détecté.\n");
    }
    for d in disks {
        o.push_str(&format!("\nDisque {} — {} ({})\n", d.index, if d.model.is_empty() { "modèle inconnu" } else { &d.model }, fmt_size(d.size_bytes)));
        o.push_str(&format!("  Verdict            : {}\n", d.verdict));
        for p in &d.problems {
            o.push_str(&format!("    ! {p}\n"));
        }
        for n in &d.notes {
            o.push_str(&format!("    · {n}\n"));
        }
        if let Some(t) = &d.trust {
            o.push_str(&format!("  Indice de confiance: {} / 100 — {}\n", t.score, t.label));
            for r in &t.reasons {
                o.push_str(&format!("    · {r}\n"));
            }
        }
        o.push_str(&format!("  Type               : {} — bus {}{}\n", d.kind, d.bus, if d.removable { " (amovible)" } else { "" }));
        o.push_str(&format!("  Numéro de série    : {}\n", if d.serial.is_empty() { "non fourni" } else { &d.serial }));
        o.push_str(&format!("  Micrologiciel      : {}\n", if d.firmware.is_empty() { "non fourni" } else { &d.firmware }));
        o.push_str(&format!("  Lecture            : {}{}\n", d.method, if d.error.is_empty() { String::new() } else { format!(" — {}", d.error) }));
        o.push_str(&format!("  Température        : {}\n", opt(&d.temperature_c, " °C")));
        o.push_str(&format!("  Heures de marche   : {}\n", opt(&d.power_on_hours, " h")));
        o.push_str(&format!("  Mises sous tension : {}\n", opt(&d.power_cycles, "")));
        if d.kind.starts_with("SSD") {
            o.push_str(&format!("  Durée de vie rest. : {}\n", opt(&d.life_remaining_percent, " %")));
        }
        if let Some(w) = d.data_written_gb {
            o.push_str(&format!("  Total écrit        : {w:.0} Go\n"));
        }
        if let Some(r) = d.data_read_gb {
            o.push_str(&format!("  Total lu           : {r:.0} Go\n"));
        }
        if d.nvme.is_none() {
            o.push_str(&format!("  Secteurs réalloués : {}\n", opt(&d.reallocated_sectors, "")));
            o.push_str(&format!("  Secteurs en attente: {}\n", opt(&d.pending_sectors, "")));
            o.push_str(&format!("  Non corrigibles    : {}\n", opt(&d.uncorrectable_sectors, "")));
        }
        if let Some(h) = &d.nvme {
            o.push_str(&format!("  Réserve disponible : {} % (seuil {} %)\n", h.available_spare, h.spare_threshold));
            o.push_str(&format!("  Durée de vie conso.: {} %\n", h.percentage_used));
            o.push_str(&format!("  Erreurs du support : {}\n", h.media_errors));
            o.push_str(&format!("  Entrées du journal d'erreurs : {}\n", h.error_log_entries));
            o.push_str(&format!("  Arrêts brutaux     : {}\n", h.unsafe_shutdowns));
            o.push_str(&format!("  Commandes lues / écrites : {} / {}\n", h.host_read_commands, h.host_write_commands));
            o.push_str(&format!("  Temps contrôleur occupé  : {} min\n", h.controller_busy_minutes));
            o.push_str(&format!("  Temps en alerte / critique de température : {} / {} min\n", h.warning_temp_minutes, h.critical_temp_minutes));
        }
        if !d.attributes.is_empty() {
            o.push_str("\n   ID  Attribut                                   Actuel  Pire  Seuil  Valeur brute\n");
            for a in &d.attributes {
                let mark = match a.status.as_str() { "bad" => "!!", "warn" => " !", _ => "  " };
                o.push_str(&format!(
                    "{mark}{:>3}  {:<42} {:>6}  {:>4}  {:>5}  {} ({})\n",
                    a.id,
                    a.name.chars().take(42).collect::<String>(),
                    a.current,
                    a.worst,
                    a.threshold.map(|t| t.to_string()).unwrap_or_else(|| "—".into()),
                    a.raw_display,
                    a.raw_hex
                ));
            }
        }
    }
    o
}

#[cfg(target_os = "windows")]
fn usb_parents() -> std::collections::HashMap<u32, String> {
    // Un seul appel, et seulement quand un disque USB n'a pas répondu en SATA.
    let ps = "Get-CimInstance Win32_DiskDrive -ErrorAction SilentlyContinue | ForEach-Object { \
              $p = (Get-PnpDeviceProperty -InstanceId $_.PNPDeviceID -KeyName DEVPKEY_Device_Parent -ErrorAction SilentlyContinue).Data; \
              \"$($_.Index)|$p\" }";
    crate::utils::ps::ps_with_timeout(ps, 20)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (i, p) = l.trim().split_once('|')?;
            Some((i.parse().ok()?, p.to_string()))
        })
        .collect()
}

#[cfg(target_os = "windows")]
fn read_disk(index: u32, parents: &mut Option<std::collections::HashMap<u32, String>>) -> Option<DiskHealth> {
    use self::cdb::{IDENTIFY_DEVICE, SMART_READ_DATA, SMART_READ_THRESHOLDS};
    let drive = io::Drive::open(index)?;
    let desc = drive.descriptor();
    let bus_type = desc.as_ref().map(|d| d.bus_type).unwrap_or(0);
    let mut d = DiskHealth {
        index,
        bus: bus_name(bus_type).to_string(),
        kind: "Inconnu".to_string(),
        size_bytes: drive.size_bytes().unwrap_or(0),
        method: "indisponible".to_string(),
        ..Default::default()
    };
    if let Some(desc) = &desc {
        d.model = format!("{} {}", desc.vendor, desc.product).trim().to_string();
        d.serial = desc.serial.clone();
        d.firmware = desc.revision.clone();
        d.removable = desc.removable;
    }
    // Lecteurs virtuels (ISO monté, VHD, espaces de stockage) : pas de SMART.
    if matches!(bus_type, 14 | 15 | 16) {
        d.error = "disque virtuel : pas de données SMART".to_string();
        evaluate(&mut d);
        return Some(d);
    }

    type Reader<'a> = &'a dyn Fn(&cdb::TaskFile) -> Result<[u8; 512], String>;
    let try_ata = |d: &mut DiskHealth, read: Reader, label: &str| -> Result<(), String> {
        let data = read(&SMART_READ_DATA)?;
        if !ata::looks_like_smart_data(&data) {
            return Err("réponse SMART vide".to_string());
        }
        let thresholds = read(&SMART_READ_THRESHOLDS).ok();
        let identity = read(&IDENTIFY_DEVICE).ok().and_then(|i| ata::parse_identify(&i));
        let attrs = ata::parse_attributes(&data, thresholds.as_ref().map(|t| t.as_slice()));
        d.method = if ata::checksum_ok(&data) { label.to_string() } else { format!("{label} (somme de contrôle incorrecte)") };
        apply_ata(d, attrs, identity);
        Ok(())
    };
    let try_nvme = |d: &mut DiskHealth, log: Result<[u8; 512], String>, label: &str| -> Result<(), String> {
        let h = nvme::parse_health_log(&log?).ok_or_else(|| "réponse invraisemblable".to_string())?;
        d.method = label.to_string();
        apply_nvme(d, h);
        Ok(())
    };

    let direct = |tf: &cdb::TaskFile| drive.ata(tf);
    let through_usb = |tf: &cdb::TaskFile| drive.sat(tf);
    let mut errors: Vec<String> = Vec::new();
    let mut done = false;
    match bus_type {
        io::BUS_NVME => match try_nvme(&mut d, drive.nvme_log_native(), "NVMe (journal de santé)") {
            Ok(()) => done = true,
            Err(e) => errors.push(format!("NVMe : {e}")),
        },
        io::BUS_USB => {
            match try_ata(&mut d, &through_usb, "SMART à travers le boîtier USB (SAT)") {
                Ok(()) => done = true,
                Err(e) => errors.push(format!("SATA en USB : {e}")),
            }
            if !done {
                if try_nvme(&mut d, drive.nvme_log_native(), "NVMe en USB (pilote Windows)").is_ok() {
                    done = true;
                } else {
                    let map = parents.get_or_insert_with(usb_parents);
                    let vendor = map.get(&index).and_then(|p| usb_vendor_id(p));
                    for bridge in nvme_bridges_to_try(vendor) {
                        let (log, label) = match *bridge {
                            "jmicron" => (drive.nvme_log_jmicron(), "NVMe à travers un pont USB JMicron"),
                            "asmedia" => (drive.nvme_log_asmedia(), "NVMe à travers un pont USB ASMedia"),
                            _ => (drive.nvme_log_realtek(), "NVMe à travers un pont USB Realtek"),
                        };
                        match try_nvme(&mut d, log, label) {
                            Ok(()) => { done = true; break; }
                            Err(e) => errors.push(format!("pont {bridge} : {e}")),
                        }
                    }
                }
            }
        }
        _ => {
            match try_ata(&mut d, &direct, "SMART (ATA)") {
                Ok(()) => done = true,
                Err(e) => errors.push(format!("ATA : {e}")),
            }
            if !done {
                // Contrôleurs RAID/SAS qui n'acceptent que la forme SCSI.
                match try_ata(&mut d, &through_usb, "SMART (SAT)") {
                    Ok(()) => done = true,
                    Err(e) => errors.push(format!("SAT : {e}")),
                }
            }
        }
    }
    if !done {
        d.error = if bus_type == io::BUS_USB {
            format!("ce boîtier USB ne transmet pas les commandes de santé ({})", errors.join(" ; "))
        } else {
            errors.join(" ; ")
        };
    }
    evaluate(&mut d);
    Some(d)
}

/// Lit la santé de tous les disques physiques.
pub fn read_all() -> Vec<DiskHealth> {
    #[cfg(target_os = "windows")]
    {
        let mut parents = None;
        (0..32u32).filter_map(|i| read_disk(i, &mut parents)).collect()
    }
    #[cfg(not(target_os = "windows"))]
    { Vec::new() }
}

#[tauri::command]
pub async fn get_disks_health() -> Result<Vec<DiskHealth>, crate::error::NiTriTeError> {
    tokio::task::spawn_blocking(read_all).await.map_err(|e| crate::error::NiTriTeError::System(e.to_string()))
}

/// Rapport texte prêt à enregistrer.
#[tauri::command]
pub async fn get_disks_health_report() -> Result<String, crate::error::NiTriTeError> {
    tokio::task::spawn_blocking(|| render_text(&read_all())).await.map_err(|e| crate::error::NiTriTeError::System(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sata(attrs: &[(u8, u16, u8, u8, u64)], th: &[(u8, u8)], rot: u16) -> DiskHealth {
        let data = ata::tests::sector(attrs);
        let thr = ata::tests::thresholds(th);
        let id = ata::tests::identify("WDC WD10EZEX-00BN5A0", "WD-WCC3F1234567", "01.01A01", 1_953_525_168, rot);
        let mut d = DiskHealth { bus: "SATA".into(), kind: "Inconnu".into(), ..Default::default() };
        apply_ata(&mut d, ata::parse_attributes(&data, Some(&thr)), ata::parse_identify(&id));
        evaluate(&mut d);
        d
    }

    #[test]
    fn healthy_hdd_is_ok_with_all_fields() {
        let d = sata(&[(5, 0x33, 200, 200, 0), (9, 0x32, 90, 90, 8760), (12, 0x32, 100, 100, 512), (194, 0x22, 110, 100, 37), (197, 0x32, 200, 200, 0), (198, 0x30, 200, 200, 0), (199, 0x3E, 200, 200, 0)], &[(5, 140)], 7200);
        assert_eq!(d.verdict_level, "ok");
        assert_eq!(d.kind, "HDD (7200 tr/min)");
        assert_eq!(d.model, "WDC WD10EZEX-00BN5A0");
        assert_eq!((d.temperature_c, d.power_on_hours, d.power_cycles), (Some(37), Some(8760), Some(512)));
        assert_eq!(d.reallocated_sectors, Some(0));
        assert_eq!(d.life_remaining_percent, None, "pas d'usure SSD sur un disque dur");
        assert_eq!(d.size_bytes, 1_953_525_168 * 512);
        assert!(d.problems.is_empty());
    }

    #[test]
    fn first_bad_sectors_mean_caution_and_threshold_means_bad() {
        let d = sata(&[(5, 0x33, 199, 199, 12), (197, 0x32, 200, 200, 3), (199, 0x3E, 200, 200, 40)], &[(5, 140)], 5400);
        assert_eq!(d.verdict_level, "warn");
        assert_eq!(d.problems.len(), 2);
        assert!(d.notes.iter().any(|n| n.contains("CRC") && n.contains("câble")), "le câble ne dégrade pas le verdict");
        let d = sata(&[(5, 0x33, 100, 100, 2000)], &[(5, 140)], 5400);
        assert_eq!(d.verdict_level, "bad");
        assert!(d.problems[0].contains("sous son seuil"));
    }

    #[test]
    fn ssd_wear_comes_from_the_drive_only() {
        let d = sata(&[(9, 0x32, 99, 99, 100), (231, 0x13, 8, 8, 0)], &[], 1);
        assert_eq!(d.kind, "SSD");
        assert_eq!(d.life_remaining_percent, Some(8));
        assert_eq!(d.verdict_level, "warn");
        // Aucun attribut d'usure : la durée de vie reste inconnue, pas « 100 % ».
        let d = sata(&[(9, 0x32, 99, 99, 100)], &[], 1);
        assert_eq!(d.life_remaining_percent, None);
        assert_eq!(d.verdict_level, "ok");
    }

    #[test]
    fn nvme_verdicts() {
        let mk = |log: Vec<u8>| {
            let mut d = DiskHealth { bus: "NVMe".into(), ..Default::default() };
            apply_nvme(&mut d, nvme::parse_health_log(&log).unwrap());
            evaluate(&mut d);
            d
        };
        let ok = mk(nvme::tests::log(0, 41, 100, 10, 4, 1_000_000, 900, 0));
        assert_eq!(ok.verdict_level, "ok");
        assert_eq!(ok.life_remaining_percent, Some(96));
        assert_eq!(ok.kind, "SSD NVMe");
        assert_eq!(mk(nvme::tests::log(0, 41, 100, 10, 95, 0, 0, 0)).verdict_level, "warn");
        assert_eq!(mk(nvme::tests::log(0, 41, 100, 10, 1, 0, 0, 7)).verdict_level, "warn");
        assert_eq!(mk(nvme::tests::log(0x02, 80, 100, 10, 1, 0, 0, 0)).verdict_level, "warn", "alerte de température seule");
        let bad = mk(nvme::tests::log(0x04, 41, 100, 10, 1, 0, 0, 0));
        assert_eq!(bad.verdict_level, "bad");
        assert!(bad.problems[0].contains("Fiabilité"));
    }

    #[test]
    fn no_data_is_unknown_never_ok() {
        let mut d = DiskHealth { bus: "USB".into(), error: "boîtier muet".into(), ..Default::default() };
        evaluate(&mut d);
        assert_eq!(d.verdict_level, "unknown");
        let txt = render_text(&[d]);
        assert!(txt.contains("Santé inconnue") && txt.contains("non fourni") && txt.contains("boîtier muet"));
    }

    #[test]
    fn usb_bridge_is_chosen_by_vendor_and_jmicron_never_blind() {
        assert_eq!(usb_vendor_id(r"USB\VID_152D&PID_0583\DD564198838B8"), Some(VID_JMICRON));
        assert_eq!(usb_vendor_id(r"usb\vid_0bda&pid_9210\012345"), Some(VID_REALTEK));
        assert_eq!(usb_vendor_id(r"SCSI\DISK&VEN_X"), None);
        assert_eq!(nvme_bridges_to_try(Some(VID_JMICRON)), &["jmicron"]);
        assert_eq!(nvme_bridges_to_try(Some(VID_ASMEDIA)), &["asmedia"]);
        assert!(!nvme_bridges_to_try(None).contains(&"jmicron"));
        assert!(!nvme_bridges_to_try(Some(0x1234)).contains(&"jmicron"));
    }

    #[test]
    fn report_lists_every_attribute_with_raw_values() {
        let d = sata(&[(5, 0x33, 199, 199, 12), (194, 0x22, 110, 100, 37)], &[(5, 140)], 7200);
        let txt = render_text(&[d]);
        assert!(txt.contains("Secteurs réalloués"), "{txt}");
        assert!(txt.contains("00000000000C") && txt.contains("37 °C") && txt.contains("140"));
        assert!(txt.contains("Prudence"));
    }
}
