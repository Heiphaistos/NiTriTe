//! Construction des commandes envoyées aux disques. Uniquement des LECTURES :
//! SMART READ DATA / READ THRESHOLDS / IDENTIFY côté ATA, Get Log Page côté NVMe.
//! Les formats des ponts USB-NVMe suivent ceux de smartmontools (scsinvme.cpp).

/// Registres ATA dans l'ordre de `ATA_PASS_THROUGH_EX.CurrentTaskFile` :
/// features, sector count, LBA low, LBA mid, LBA high, device, command, réservé.
pub type TaskFile = [u8; 8];

pub const SMART_READ_DATA: TaskFile = [0xD0, 1, 0, 0x4F, 0xC2, 0xA0, 0xB0, 0];
pub const SMART_READ_THRESHOLDS: TaskFile = [0xD1, 1, 0, 0x4F, 0xC2, 0xA0, 0xB0, 0];
pub const IDENTIFY_DEVICE: TaskFile = [0, 1, 0, 0, 0, 0xA0, 0xEC, 0];

/// ATA PASS-THROUGH (12) : protocole 4 (PIO, données entrantes), longueur
/// donnée par le compteur de secteurs, en blocs, sens périphérique → hôte.
pub fn sat12(tf: &TaskFile) -> [u8; 12] {
    [0xA1, 4 << 1, 0x0E, tf[0], tf[1], tf[2], tf[3], tf[4], tf[5], tf[6], 0, 0]
}

/// ATA PASS-THROUGH (16), pour les ponts qui refusent la forme à 12 octets.
pub fn sat16(tf: &TaskFile) -> [u8; 16] {
    [0x85, 4 << 1, 0x0E, 0, tf[0], 0, tf[1], 0, tf[2], 0, tf[3], 0, tf[4], tf[5], tf[6], 0]
}

/// Get Log Page (02h, journal SMART, 512 octets) : opcode admin 02h,
/// CDW10 = (nombre de mots de 32 bits - 1) << 16 | identifiant du journal.
const NVME_GET_LOG_PAGE: u8 = 0x02;
const NVME_SMART_LOG_CDW10: u32 = ((512 / 4 - 1) << 16) | 0x02;

/// Pont ASMedia (ASM236x) : commande constructeur E6h.
pub fn asmedia_smart_log() -> [u8; 16] {
    let mut c = [0u8; 16];
    let hi = (NVME_SMART_LOG_CDW10 >> 16) as u16;
    c[0] = 0xE6;
    c[1] = NVME_GET_LOG_PAGE;
    c[3] = NVME_SMART_LOG_CDW10 as u8;
    c[6] = (hi >> 8) as u8;
    c[7] = hi as u8;
    c
}

/// Pont Realtek (RTL9210/9211) : commande constructeur E4h, taille en petit-boutiste.
pub fn realtek_smart_log() -> [u8; 16] {
    let mut c = [0u8; 16];
    c[0] = 0xE4;
    c[1..3].copy_from_slice(&512u16.to_le_bytes());
    c[3] = NVME_GET_LOG_PAGE;
    c[4] = NVME_SMART_LOG_CDW10 as u8;
    c
}

/// Pont JMicron (JMS583…) : trois échanges sur l'opcode A1h. Octet 1 :
/// bit 7 = commande d'administration, bits bas = phase.
pub const JMICRON_SIGNATURE: u32 = 0x454d_564e; // « NVME »
fn jmicron_cdb(phase: u8) -> [u8; 12] {
    let mut c = [0u8; 12];
    c[0] = 0xA1;
    c[1] = 0x80 | phase;
    c[3..6].copy_from_slice(&[0x00, 0x02, 0x00]); // 512, gros-boutiste sur 24 bits
    c
}
/// Phase 0 : envoi de la commande NVMe (512 octets sortants).
pub fn jmicron_command_cdb() -> [u8; 12] { jmicron_cdb(0x0) }
/// Phase 2 : lecture des données (512 octets entrants).
pub fn jmicron_data_in_cdb() -> [u8; 12] { jmicron_cdb(0x2) }
/// Phase F : compte rendu de la commande.
pub fn jmicron_response_cdb() -> [u8; 12] { jmicron_cdb(0xF) }

/// Charge utile de la phase 0 : la commande NVMe en mots de 32 bits petit-boutistes.
pub fn jmicron_payload() -> [u8; 512] {
    let mut p = [0u8; 512];
    let mut put = |word: usize, v: u32| p[word * 4..word * 4 + 4].copy_from_slice(&v.to_le_bytes());
    put(0, JMICRON_SIGNATURE);
    put(2, NVME_GET_LOG_PAGE as u32);
    put(3, 0xFFFF_FFFF); // tous les espaces de noms
    put(12, NVME_SMART_LOG_CDW10);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sat_commands_carry_the_smart_registers() {
        assert_eq!(sat12(&SMART_READ_DATA), [0xA1, 0x08, 0x0E, 0xD0, 0x01, 0x00, 0x4F, 0xC2, 0xA0, 0xB0, 0, 0]);
        assert_eq!(sat16(&SMART_READ_THRESHOLDS), [0x85, 0x08, 0x0E, 0, 0xD1, 0, 0x01, 0, 0x00, 0, 0x4F, 0, 0xC2, 0xA0, 0xB0, 0]);
        assert_eq!(sat12(&IDENTIFY_DEVICE)[9], 0xEC);
    }

    #[test]
    fn only_read_commands_exist() {
        // B0h/D0h et D1h : lectures SMART ; ECh : identification. Aucune
        // commande d'écriture, de formatage, de sécurité ou de micrologiciel.
        for tf in [SMART_READ_DATA, SMART_READ_THRESHOLDS, IDENTIFY_DEVICE] {
            assert!(matches!(tf[6], 0xB0 | 0xEC));
            if tf[6] == 0xB0 {
                assert!(matches!(tf[0], 0xD0 | 0xD1), "sous-commande SMART de lecture");
            }
        }
    }

    #[test]
    fn bridge_commands_match_the_reference_layout() {
        let a = asmedia_smart_log();
        assert_eq!((a[0], a[1], a[3], a[6], a[7]), (0xE6, 0x02, 0x02, 0x00, 0x7F));
        let r = realtek_smart_log();
        assert_eq!(&r[..5], &[0xE4, 0x00, 0x02, 0x02, 0x02]);
        assert_eq!(&jmicron_command_cdb()[..6], &[0xA1, 0x80, 0, 0x00, 0x02, 0x00]);
        assert_eq!(jmicron_data_in_cdb()[1], 0x82);
        assert_eq!(jmicron_response_cdb()[1], 0x8F);
        let p = jmicron_payload();
        assert_eq!(&p[..4], b"NVME");
        assert_eq!(p[8], 0x02);
        assert_eq!(&p[12..16], &[0xFF; 4]);
        assert_eq!(&p[48..52], &[0x02, 0x00, 0x7F, 0x00]);
    }
}
