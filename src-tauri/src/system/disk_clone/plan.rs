//! Plan de clonage disque à disque : quelles partitions créer sur la cible,
//! de quelle taille, et comment copier chacune. Aucun accès au matériel ici.
//!
//! Règles :
//! - les partitions de service (EFI, réservée Microsoft, récupération) gardent leur taille ;
//! - cible plus grande : la plus grande partition NTFS de données prend la place en plus ;
//! - cible plus petite : les partitions de données sont réduites jusqu'à leur
//!   contenu + une marge ; si même ainsi ça ne tient pas, le plan est refusé
//!   avec les chiffres ;
//! - une partition recopiée à taille égale ou supérieure l'est bloc par bloc
//!   (clone exact) ; une partition réduite l'est fichier par fichier.

use serde::{Deserialize, Serialize};

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
/// Place réservée aux tables de partitions et à l'alignement.
pub const OVERHEAD: u64 = 4 * MIB;
/// Windows ne sait pas formater en FAT32 au-delà de 32 Gio.
const FAT32_FORMAT_LIMIT: u64 = 32 * GIB;
const MBR_LIMIT: u64 = 2 * 1024 * GIB;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartKind {
    /// Partition système EFI (démarrage UEFI).
    Efi,
    /// Partition réservée Microsoft : vide, simplement recréée.
    Msr,
    Recovery,
    /// Partition de données ou de système (Windows).
    Basic,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SrcPart {
    pub number: u32,
    pub offset: u64,
    pub size: u64,
    /// Octets occupés ; `None` si le volume n'est pas lisible.
    pub used: Option<u64>,
    /// "NTFS", "FAT32", "exFAT" ou vide si non reconnu.
    pub fs: String,
    pub label: String,
    pub letter: Option<char>,
    pub kind: PartKind,
    pub gpt_type: String,
    pub mbr_type: Option<u8>,
    pub active: bool,
    /// Contient un dossier Windows : le démarrage sera reconstruit dessus.
    pub has_windows: bool,
    /// "off", "unlocked" ou "locked".
    pub bitlocker: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SrcDisk {
    pub number: u32,
    pub size: u64,
    /// "GPT" ou "MBR".
    pub style: String,
    pub sector_size: u32,
    pub partitions: Vec<SrcPart>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyMethod {
    /// Rien à copier (partition réservée).
    None,
    /// NTFS : seuls les blocs occupés sont recopiés, à l'identique.
    UsedClusters,
    /// Toute la partition, bloc par bloc.
    Raw,
    /// Formatage puis copie fichier par fichier.
    Files,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanPart {
    pub source_number: u32,
    pub source_size: u64,
    pub size: u64,
    pub kind: PartKind,
    pub fs: String,
    pub label: String,
    pub letter: Option<char>,
    pub gpt_type: String,
    pub mbr_type: Option<u8>,
    pub active: bool,
    pub has_windows: bool,
    pub method: CopyMethod,
    /// Le système de fichiers doit être étendu après la copie (partition agrandie).
    pub extend_after: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClonePlan {
    pub style: String,
    pub target_size: u64,
    pub parts: Vec<PlanPart>,
    /// Espace laissé libre en fin de disque.
    pub unallocated: u64,
    /// Octets à copier (estimation pour la progression).
    pub bytes_to_copy: u64,
    pub warnings: Vec<String>,
}

fn round_up_mib(v: u64) -> u64 {
    v.div_ceil(MIB) * MIB
}

fn round_down_mib(v: u64) -> u64 {
    v / MIB * MIB
}

fn resizable(p: &SrcPart) -> bool {
    p.kind == PartKind::Basic
        && match p.fs.as_str() {
            "NTFS" | "exFAT" => true,
            // Réduire = reformater : impossible en FAT32 au-delà de 32 Gio.
            "FAT32" => round_up_mib(p.size) <= FAT32_FORMAT_LIMIT,
            _ => false,
        }
}

/// Taille minimale d'une partition réduite : contenu + 10 % (au moins 1 Gio,
/// ou 1/16 de la partition si elle fait moins de 16 Gio), sans jamais dépasser
/// sa taille d'origine.
pub fn min_size(p: &SrcPart) -> Option<u64> {
    let used = p.used?;
    let floor = if p.fs == "NTFS" { 64 * MIB } else { 34 * MIB };
    let margin = (used / 10).max(if p.size >= 16 * GIB { GIB } else { p.size / 16 });
    Some(round_up_mib(used + margin).max(floor).min(round_up_mib(p.size)))
}

fn gb(v: u64) -> String {
    format!("{:.1} Go", v as f64 / 1e9)
}

pub fn plan(src: &SrcDisk, target_size: u64, target_sector_size: u32) -> Result<ClonePlan, String> {
    let mut parts: Vec<&SrcPart> = src.partitions.iter().collect();
    parts.sort_by_key(|p| p.offset);
    if parts.is_empty() {
        return Err("Le disque source ne contient aucune partition.".into());
    }
    if src.style != "GPT" && src.style != "MBR" {
        return Err(format!("Table de partitions non prise en charge : {}.", src.style));
    }
    if src.style == "MBR" && parts.len() > 4 {
        return Err("Disque MBR avec plus de 4 partitions (partitions logiques) : non pris en charge.".into());
    }
    if let Some(p) = parts.iter().find(|p| p.bitlocker == "locked") {
        return Err(format!(
            "La partition {} est verrouillée par BitLocker : déverrouillez-la avant de cloner.",
            p.letter.map(|l| format!("{l}:")).unwrap_or_else(|| p.number.to_string())
        ));
    }
    let mut warnings = Vec::new();
    let mut usable = round_down_mib(target_size).saturating_sub(OVERHEAD);
    if src.style == "MBR" && target_size > MBR_LIMIT {
        usable = MBR_LIMIT - OVERHEAD;
        warnings.push("Disque source en MBR : seuls les 2 premiers To de la cible sont utilisables. Le reste restera libre.".into());
    }
    let same_sectors = src.sector_size == target_sector_size;
    if !same_sectors {
        warnings.push(format!(
            "Les deux disques n'ont pas la même taille de secteur ({} et {} octets) : les partitions sont recopiées fichier par fichier.",
            src.sector_size, target_sector_size
        ));
    }

    let total: u64 = parts.iter().map(|p| round_up_mib(p.size)).sum();
    let mut sizes: Vec<u64> = parts.iter().map(|p| round_up_mib(p.size)).collect();

    if total > usable {
        // Cible plus petite : réduire les partitions de données.
        let fixed: u64 = parts.iter().zip(&sizes).filter(|(p, _)| !resizable(p)).map(|(_, s)| *s).sum();
        let mut mins = Vec::new();
        for p in parts.iter().filter(|p| resizable(p)) {
            match min_size(p) {
                Some(m) => mins.push(m),
                None => {
                    return Err(format!(
                        "La cible est plus petite que la source et le contenu de la partition {} n'est pas lisible : impossible de la réduire.",
                        p.number
                    ))
                }
            }
        }
        let min_total: u64 = fixed + mins.iter().sum::<u64>();
        if min_total > usable {
            return Err(format!(
                "La cible est trop petite : il faut au moins {} (contenu + marge), elle fait {}. Libérez de la place sur la source ou prenez un disque plus grand.",
                gb(min_total + OVERHEAD),
                gb(target_size)
            ));
        }
        // Chaque partition de données reçoit son minimum, puis le reste est
        // réparti au prorata de ce qu'elle perd.
        let spare = usable - min_total;
        let lost_total: u64 = parts.iter().zip(&sizes).filter(|(p, _)| resizable(p)).zip(&mins).map(|((_, s), m)| *s - *m).sum();
        let mut it = mins.iter();
        for (i, p) in parts.iter().enumerate() {
            if resizable(p) {
                let m = *it.next().expect("un minimum par partition réductible");
                let lost = sizes[i] - m;
                let share = if lost_total == 0 { 0 } else { (spare as u128 * lost as u128 / lost_total as u128) as u64 };
                sizes[i] = round_down_mib(m + share).min(sizes[i]).max(m);
            }
        }
    } else if total < usable {
        // Cible plus grande : la plus grande partition NTFS de données grandit.
        let extra = usable - total;
        let grow = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| p.kind == PartKind::Basic && p.fs == "NTFS")
            .max_by_key(|(_, p)| p.size)
            .map(|(i, _)| i);
        match grow {
            Some(i) => sizes[i] += round_down_mib(extra),
            None => warnings.push(format!("{} resteront libres en fin de disque (aucune partition NTFS à agrandir).", gb(extra))),
        }
    }

    let mut out = Vec::new();
    let mut bytes_to_copy = 0u64;
    for (p, size) in parts.iter().zip(&sizes) {
        let src_size = round_up_mib(p.size);
        let method = match p.kind {
            PartKind::Msr => CopyMethod::None,
            // Petite et toujours en FAT32 : recréée puis recopiée, le démarrage est reconstruit ensuite.
            PartKind::Efi => CopyMethod::Files,
            _ if *size < src_size => CopyMethod::Files,
            _ if !same_sectors && !p.fs.is_empty() => CopyMethod::Files,
            _ if p.fs == "NTFS" => CopyMethod::UsedClusters,
            _ => CopyMethod::Raw,
        };
        if method == CopyMethod::Files && p.fs == "FAT32" && *size > FAT32_FORMAT_LIMIT {
            return Err(format!("La partition {} est en FAT32 de plus de 32 Go et devrait être reformatée, ce que Windows ne sait pas faire. Utilisez une cible avec la même taille de secteur.", p.number));
        }
        if method == CopyMethod::Raw && !same_sectors {
            return Err(format!("La partition {} ne peut être recopiée qu'à l'identique, ce qui exige deux disques de même taille de secteur.", p.number));
        }
        if method == CopyMethod::Files && p.fs.is_empty() {
            return Err(format!("La partition {} n'a pas de système de fichiers reconnu : elle ne peut être recopiée qu'à l'identique, et la cible ne le permet pas.", p.number));
        }
        if method == CopyMethod::Raw && p.fs.is_empty() && p.kind != PartKind::Msr {
            warnings.push(format!("Partition {} non reconnue par Windows : recopiée bloc par bloc, sans vérification de son contenu.", p.number));
        }
        if p.bitlocker == "unlocked" {
            warnings.push(format!(
                "La partition {} est chiffrée par BitLocker (déverrouillée) : sa copie ne sera PAS chiffrée. Réactivez BitLocker sur le nouveau disque.",
                p.letter.map(|l| format!("{l}:")).unwrap_or_else(|| p.number.to_string())
            ));
        }
        if method == CopyMethod::Files && p.kind == PartKind::Basic && p.has_windows {
            warnings.push("La partition Windows est réduite : elle est recopiée fichier par fichier et le démarrage est reconstruit. Vérifiez que le nouveau disque démarre avant d'effacer l'ancien.".into());
        }
        bytes_to_copy += match method {
            CopyMethod::None => 0,
            CopyMethod::Raw => src_size,
            CopyMethod::UsedClusters | CopyMethod::Files => p.used.unwrap_or(src_size),
        };
        out.push(PlanPart {
            source_number: p.number,
            source_size: p.size,
            size: *size,
            kind: p.kind,
            fs: p.fs.clone(),
            label: p.label.clone(),
            letter: p.letter,
            gpt_type: p.gpt_type.clone(),
            mbr_type: p.mbr_type,
            active: p.active,
            has_windows: p.has_windows,
            method,
            extend_after: method == CopyMethod::UsedClusters && *size > src_size,
        });
    }
    let allocated: u64 = out.iter().map(|p| p.size).sum();
    Ok(ClonePlan {
        style: src.style.clone(),
        target_size,
        parts: out,
        unallocated: round_down_mib(target_size).saturating_sub(OVERHEAD).saturating_sub(allocated),
        bytes_to_copy,
        warnings,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn part(number: u32, kind: PartKind, fs: &str, size: u64, used: Option<u64>) -> SrcPart {
        SrcPart {
            number, offset: number as u64 * 1000 * GIB, size, used, fs: fs.into(), label: String::new(), letter: None, kind,
            gpt_type: String::new(), mbr_type: None, active: false, has_windows: false, bitlocker: "off".into(),
        }
    }

    /// Disque Windows typique : EFI 100 Mio, MSR 16 Mio, C: NTFS, récupération 600 Mio.
    pub(crate) fn windows_disk(c_size: u64, c_used: u64) -> SrcDisk {
        let mut c = part(3, PartKind::Basic, "NTFS", c_size, Some(c_used));
        c.has_windows = true;
        c.letter = Some('C');
        SrcDisk {
            number: 0,
            size: c_size + 800 * MIB,
            style: "GPT".into(),
            sector_size: 512,
            partitions: vec![
                part(1, PartKind::Efi, "FAT32", 100 * MIB, Some(30 * MIB)),
                part(2, PartKind::Msr, "", 16 * MIB, None),
                c,
                part(4, PartKind::Recovery, "NTFS", 600 * MIB, Some(500 * MIB)),
            ],
        }
    }

    #[test]
    fn same_size_target_is_an_exact_clone() {
        let src = windows_disk(465 * GIB, 200 * GIB);
        let exact: u64 = src.partitions.iter().map(|x| x.size).sum::<u64>() + OVERHEAD;
        let p = plan(&src, exact, 512).unwrap();
        assert_eq!(p.parts.len(), 4);
        assert_eq!(p.parts.iter().map(|x| x.method).collect::<Vec<_>>(), vec![CopyMethod::Files, CopyMethod::None, CopyMethod::UsedClusters, CopyMethod::UsedClusters]);
        assert!(p.parts.iter().all(|x| x.size == round_up_mib(x.source_size)));
        assert!(!p.parts[2].extend_after);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    #[test]
    fn bigger_target_grows_the_windows_partition_only() {
        let src = windows_disk(232 * GIB, 150 * GIB);
        let p = plan(&src, 1000 * GIB, 512).unwrap();
        assert_eq!(p.parts[0].size, 100 * MIB);
        assert_eq!(p.parts[3].size, 600 * MIB);
        assert!(p.parts[2].size > 990 * GIB, "{}", p.parts[2].size / GIB);
        assert!(p.parts[2].extend_after && p.parts[2].method == CopyMethod::UsedClusters);
        assert!(p.unallocated < MIB * 2);
        let total: u64 = p.parts.iter().map(|x| x.size).sum();
        assert!(total + OVERHEAD <= 1000 * GIB);
    }

    #[test]
    fn smaller_target_shrinks_data_and_copies_it_file_by_file() {
        // 1 To avec 120 Go occupés vers un SSD de 256 Go.
        let src = windows_disk(930 * GIB, 120 * GIB);
        let p = plan(&src, 238 * GIB, 512).unwrap();
        let c = &p.parts[2];
        assert_eq!(c.method, CopyMethod::Files);
        assert!(c.size >= 132 * GIB && c.size <= 238 * GIB, "{}", c.size / GIB);
        assert_eq!(p.parts[3].method, CopyMethod::UsedClusters, "la récupération garde sa taille : clone exact");
        assert!(p.warnings.iter().any(|w| w.contains("fichier par fichier")));
        let total: u64 = p.parts.iter().map(|x| x.size).sum();
        assert!(total + OVERHEAD <= 238 * GIB);
    }

    #[test]
    fn target_too_small_is_refused_with_figures() {
        let src = windows_disk(930 * GIB, 300 * GIB);
        let e = plan(&src, 238 * GIB, 512).unwrap_err();
        assert!(e.contains("trop petite") && e.contains("Go"), "{e}");
    }

    #[test]
    fn two_data_partitions_share_the_space_in_proportion() {
        let mut src = windows_disk(400 * GIB, 100 * GIB);
        src.partitions.push(part(5, PartKind::Basic, "NTFS", 500 * GIB, Some(50 * GIB)));
        let p = plan(&src, 480 * GIB, 512).unwrap();
        let (c, d) = (&p.parts[2], &p.parts[4]);
        assert!(c.size >= min_size(&src.partitions[2]).unwrap());
        assert!(d.size >= min_size(&src.partitions[4]).unwrap());
        assert!(c.size < 400 * GIB && d.size < 500 * GIB);
        let total: u64 = p.parts.iter().map(|x| x.size).sum();
        assert!(total + OVERHEAD <= 480 * GIB && total + OVERHEAD + 8 * MIB > 480 * GIB, "tout l'espace est utilisé");
    }

    #[test]
    fn locked_bitlocker_and_unknown_layouts_are_refused() {
        let mut src = windows_disk(200 * GIB, 50 * GIB);
        src.partitions[2].bitlocker = "locked".into();
        assert!(plan(&src, 500 * GIB, 512).unwrap_err().contains("BitLocker"));
        src.partitions[2].bitlocker = "unlocked".into();
        assert!(plan(&src, 500 * GIB, 512).unwrap().warnings.iter().any(|w| w.contains("PAS chiffrée")));
        let mut mbr = windows_disk(200 * GIB, 50 * GIB);
        mbr.style = "MBR".into();
        mbr.partitions.push(part(5, PartKind::Basic, "NTFS", GIB, Some(MIB)));
        assert!(plan(&mbr, 500 * GIB, 512).unwrap_err().contains("plus de 4"));
        let mut raw = windows_disk(200 * GIB, 50 * GIB);
        raw.style = "RAW".into();
        assert!(plan(&raw, 500 * GIB, 512).is_err());
    }

    #[test]
    fn unknown_filesystem_is_cloned_raw_or_refused_never_guessed() {
        let mut src = windows_disk(100 * GIB, 20 * GIB);
        src.partitions.push(part(5, PartKind::Other, "", 50 * GIB, None));
        let p = plan(&src, 200 * GIB, 512).unwrap();
        assert_eq!(p.parts[4].method, CopyMethod::Raw);
        assert_eq!(p.parts[4].size, 50 * GIB);
        assert!(p.warnings.iter().any(|w| w.contains("non reconnue")));
        // Cible trop petite pour garder cette partition entière.
        assert!(plan(&src, 60 * GIB, 512).is_err());
    }

    #[test]
    fn different_sector_sizes_force_file_copy() {
        let src = windows_disk(200 * GIB, 50 * GIB);
        let p = plan(&src, 500 * GIB, 4096).unwrap();
        assert_eq!(p.parts[2].method, CopyMethod::Files);
        assert!(p.warnings.iter().any(|w| w.contains("taille de secteur")));
    }

    #[test]
    fn mbr_target_over_2tb_is_capped() {
        let mut src = windows_disk(200 * GIB, 50 * GIB);
        src.style = "MBR".into();
        src.partitions.truncate(3);
        let p = plan(&src, 4000 * GIB, 512).unwrap();
        let total: u64 = p.parts.iter().map(|x| x.size).sum();
        assert!(total <= MBR_LIMIT);
        assert!(p.warnings.iter().any(|w| w.contains("2 premiers To")));
    }
}
