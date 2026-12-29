//! Accès bas niveau aux disques physiques (Windows). Tout est en lecture :
//! aucune commande envoyée ici ne modifie le disque.

use super::cdb::{self, TaskFile};
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::DeviceIoControl;

const IOCTL_ATA_PASS_THROUGH: u32 = 0x0004_D02C;
const IOCTL_SCSI_PASS_THROUGH: u32 = 0x0004_D004;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;

pub const BUS_USB: u32 = 7;
pub const BUS_NVME: u32 = 17;

#[repr(C)]
#[derive(Default)]
struct AtaPassThroughEx {
    length: u16,
    ata_flags: u16,
    path_id: u8,
    target_id: u8,
    lun: u8,
    reserved_as_uchar: u8,
    data_transfer_length: u32,
    timeout_value: u32,
    reserved_as_ulong: u32,
    data_buffer_offset: usize,
    previous_task_file: [u8; 8],
    current_task_file: [u8; 8],
}

#[repr(C)]
struct AtaRequest {
    header: AtaPassThroughEx,
    data: [u8; 512],
}

#[repr(C)]
#[derive(Default)]
struct ScsiPassThrough {
    length: u16,
    scsi_status: u8,
    path_id: u8,
    target_id: u8,
    lun: u8,
    cdb_length: u8,
    sense_info_length: u8,
    data_in: u8,
    data_transfer_length: u32,
    timeout_value: u32,
    data_buffer_offset: usize,
    sense_info_offset: u32,
    cdb: [u8; 16],
}

#[repr(C)]
struct ScsiRequest {
    header: ScsiPassThrough,
    sense: [u8; 32],
    data: [u8; 512],
}

// Tailles imposées par Windows 64 bits : une structure mal alignée ferait
// lire n'importe quoi au pilote.
const _: () = assert!(std::mem::size_of::<AtaPassThroughEx>() == 48);
const _: () = assert!(std::mem::size_of::<ScsiPassThrough>() == 56);

pub struct Descriptor {
    pub bus_type: u32,
    pub vendor: String,
    pub product: String,
    pub revision: String,
    pub serial: String,
    pub removable: bool,
}

pub struct Drive {
    file: File,
}

impl Drive {
    /// Ouvre `\\.\PhysicalDriveN`. `None` s'il n'existe pas.
    pub fn open(index: u32) -> Option<Drive> {
        let path = format!(r"\\.\PhysicalDrive{index}");
        // Lecture + écriture demandées : les commandes de passage (même de
        // simple lecture SMART) l'exigent. Partage complet : rien n'est verrouillé.
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(3)
            .open(&path)
            .or_else(|_| std::fs::OpenOptions::new().read(true).share_mode(3).open(&path))
            .ok()
            .map(|file| Drive { file })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.file.as_raw_handle())
    }

    fn ioctl(&self, code: u32, buf: &mut [u8], in_len: usize) -> Result<u32, String> {
        let mut returned = 0u32;
        // SAFETY : `buf` vit pendant l'appel et sert d'entrée (in_len premiers
        // octets) et de sortie (toute sa longueur) ; `returned` est valide.
        unsafe {
            DeviceIoControl(
                self.handle(),
                code,
                Some(buf.as_ptr() as *const _),
                in_len as u32,
                Some(buf.as_mut_ptr() as *mut _),
                buf.len() as u32,
                Some(&mut returned),
                None,
            )
        }
        .map_err(|e| e.message().to_string())?;
        Ok(returned)
    }

    pub fn size_bytes(&self) -> Option<u64> {
        let mut buf = [0u8; 8];
        self.ioctl(IOCTL_DISK_GET_LENGTH_INFO, &mut buf, 0).ok()?;
        Some(u64::from_le_bytes(buf))
    }

    pub fn descriptor(&self) -> Option<Descriptor> {
        // STORAGE_PROPERTY_QUERY { StorageDeviceProperty = 0, PropertyStandardQuery = 0 }
        let mut buf = vec![0u8; 1024];
        let n = self.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &mut buf, 12).ok()? as usize;
        if n < 36 {
            return None;
        }
        let u32_at = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
        let text = |offset: u32| -> String {
            let o = offset as usize;
            if o == 0 || o >= n {
                return String::new();
            }
            let end = buf[o..n].iter().position(|b| *b == 0).map(|p| o + p).unwrap_or(n);
            String::from_utf8_lossy(&buf[o..end]).trim().to_string()
        };
        Some(Descriptor {
            removable: buf[10] != 0,
            vendor: text(u32_at(12)),
            product: text(u32_at(16)),
            revision: text(u32_at(20)),
            serial: text(u32_at(24)),
            bus_type: u32_at(28),
        })
    }

    /// Commande ATA directe (disque SATA interne).
    pub fn ata(&self, tf: &TaskFile) -> Result<[u8; 512], String> {
        let mut req = AtaRequest { header: AtaPassThroughEx::default(), data: [0u8; 512] };
        req.header.length = std::mem::size_of::<AtaPassThroughEx>() as u16;
        req.header.ata_flags = 0x01 | 0x02; // DRDY requis, données entrantes
        req.header.data_transfer_length = 512;
        req.header.timeout_value = 10;
        req.header.data_buffer_offset = std::mem::offset_of!(AtaRequest, data);
        req.header.current_task_file = *tf;
        let size = std::mem::size_of::<AtaRequest>();
        // SAFETY : `req` est une structure `repr(C)` de taille `size`, vue comme octets le temps de l'appel.
        let bytes = unsafe { std::slice::from_raw_parts_mut(&mut req as *mut _ as *mut u8, size) };
        self.ioctl(IOCTL_ATA_PASS_THROUGH, bytes, size)?;
        // Registre d'état renvoyé : bit 0 = erreur.
        if req.header.current_task_file[6] & 0x01 != 0 {
            return Err(format!("le disque a refusé la commande (erreur ATA {:02X}h)", req.header.current_task_file[0]));
        }
        Ok(req.data)
    }

    fn scsi(&self, cdb: &[u8], out: Option<&[u8; 512]>) -> Result<[u8; 512], String> {
        let mut req = ScsiRequest { header: ScsiPassThrough::default(), sense: [0u8; 32], data: [0u8; 512] };
        req.header.length = std::mem::size_of::<ScsiPassThrough>() as u16;
        req.header.cdb_length = cdb.len() as u8;
        req.header.sense_info_length = 32;
        req.header.data_in = if out.is_some() { 0 } else { 1 };
        req.header.data_transfer_length = 512;
        req.header.timeout_value = 10;
        req.header.data_buffer_offset = std::mem::offset_of!(ScsiRequest, data);
        req.header.sense_info_offset = std::mem::offset_of!(ScsiRequest, sense) as u32;
        req.header.cdb[..cdb.len()].copy_from_slice(cdb);
        if let Some(payload) = out {
            req.data = *payload;
        }
        let size = std::mem::size_of::<ScsiRequest>();
        // SAFETY : même principe que pour `ata`.
        let bytes = unsafe { std::slice::from_raw_parts_mut(&mut req as *mut _ as *mut u8, size) };
        self.ioctl(IOCTL_SCSI_PASS_THROUGH, bytes, size)?;
        if req.header.scsi_status != 0 {
            return Err(format!("commande refusée par le boîtier (état SCSI {:02X}h)", req.header.scsi_status));
        }
        Ok(req.data)
    }

    /// Commande ATA à travers un boîtier USB (SAT), forme 12 octets puis 16.
    pub fn sat(&self, tf: &TaskFile) -> Result<[u8; 512], String> {
        self.scsi(&cdb::sat12(tf), None).or_else(|_| self.scsi(&cdb::sat16(tf), None))
    }

    /// Journal SMART NVMe par le pilote Windows (disque NVMe interne).
    pub fn nvme_log_native(&self) -> Result<[u8; 512], String> {
        // STORAGE_PROPERTY_QUERY (8 octets) + STORAGE_PROTOCOL_SPECIFIC_DATA (40) + données (512)
        let attempt = |nsid: u32| -> Result<[u8; 512], String> {
            let mut buf = vec![0u8; 8 + 40 + 512];
            let mut put = |o: usize, v: u32| buf[o..o + 4].copy_from_slice(&v.to_le_bytes());
            put(0, 50); // StorageDeviceProtocolSpecificProperty
            put(4, 0); // PropertyStandardQuery
            put(8, 3); // ProtocolTypeNvme
            put(12, 2); // NVMeDataTypeLogPage
            put(16, 2); // journal 02h
            put(20, nsid);
            put(24, 40); // décalage des données
            put(28, 512);
            let len = buf.len();
            self.ioctl(IOCTL_STORAGE_QUERY_PROPERTY, &mut buf, len)?;
            // Réponse : Version, Size, puis la structure ; les données sont à 8 + ProtocolDataOffset.
            let off = 8 + u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]) as usize;
            let mut out = [0u8; 512];
            out.copy_from_slice(buf.get(off..off + 512).ok_or("réponse trop courte")?);
            Ok(out)
        };
        attempt(0xFFFF_FFFF).or_else(|_| attempt(0))
    }

    pub fn nvme_log_asmedia(&self) -> Result<[u8; 512], String> {
        self.scsi(&cdb::asmedia_smart_log(), None)
    }

    pub fn nvme_log_realtek(&self) -> Result<[u8; 512], String> {
        self.scsi(&cdb::realtek_smart_log(), None)
    }

    pub fn nvme_log_jmicron(&self) -> Result<[u8; 512], String> {
        self.scsi(&cdb::jmicron_command_cdb(), Some(&cdb::jmicron_payload()))?;
        let data = self.scsi(&cdb::jmicron_data_in_cdb(), None)?;
        // Compte rendu lu pour clore l'échange ; son contenu n'est pas exploité.
        let _ = self.scsi(&cdb::jmicron_response_cdb(), None);
        Ok(data)
    }
}
