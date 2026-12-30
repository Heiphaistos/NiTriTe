//! Inventaire des disques pour le clonage : lecture (PowerShell, une fois),
//! interprétation et garde-fous sur le choix de la cible.

use super::plan::{PartKind, SrcDisk, SrcPart};
use serde::Serialize;
use serde_json::Value;

/// Tous les disques, avec ce qu'il faut pour refuser une mauvaise cible.
pub const REPORT: &str = r#"
$ErrorActionPreference='Stop'
$enc=@{}
try { Get-CimInstance -Namespace 'root\cimv2\Security\MicrosoftVolumeEncryption' -ClassName Win32_EncryptableVolume -ErrorAction Stop | ForEach-Object {
  $lock=0; try { $lock=[int]($_ | Invoke-CimMethod -MethodName GetLockStatus -ErrorAction Stop).LockStatus } catch {}
  $conv=0; try { $conv=[int]($_ | Invoke-CimMethod -MethodName GetConversionStatus -ErrorAction Stop).ConversionStatus } catch {}
  $enc[[string]$_.DeviceID]=if($lock -eq 1){'locked'}elseif($conv -ne 0){'unlocked'}else{'off'}
} } catch {}
$appLetter=''
if($env:NITRITE_ROOT -match '^([A-Za-z]):'){ $appLetter=$Matches[1].ToUpper() }
$rows=@(Get-Disk | Sort-Object Number | ForEach-Object {
  $disk=$_
  $parts=@(Get-Partition -DiskNumber $disk.Number -ErrorAction SilentlyContinue | Sort-Object Offset)
  $hosts=$false
  $plist=@($parts | ForEach-Object {
    $p=$_
    $v=$null; try { $v=$p | Get-Volume -ErrorAction Stop } catch {}
    $letter=''; if($p.DriveLetter -and [char]::IsLetter([char]$p.DriveLetter)){ $letter=[string]$p.DriveLetter }
    if($letter -and $letter.ToUpper() -eq $appLetter){ $hosts=$true }
    $volPath=[string](@($p.AccessPaths | Where-Object { $_ -like '\\?\Volume*' } | Select-Object -First 1))
    $root=if($letter){ $letter+':\' } else { $volPath }
    $win=$false
    if($root -and $v -and $v.FileSystem){ try { $win=Test-Path -LiteralPath ($root+'Windows\System32\config\SYSTEM') } catch {} }
    $bl='off'; if($volPath -and $enc.ContainsKey($volPath)){ $bl=$enc[$volPath] }
    @{number=[int]$p.PartitionNumber;offset=[uint64]$p.Offset;size=[uint64]$p.Size;
      gptType=[string]$p.GptType;mbrType=if($null -ne $p.MbrType){[int]$p.MbrType}else{-1};
      active=[bool]$p.IsActive;letter=$letter;volPath=$volPath;
      fs=if($v){[string]$v.FileSystem}else{''};label=if($v){[string]$v.FileSystemLabel}else{''};
      volSize=if($v){[uint64]$v.Size}else{0};free=if($v){[uint64]$v.SizeRemaining}else{0};
      hasWindows=$win;bitlocker=$bl}
  })
  $serial=([string]$disk.SerialNumber).Trim()
  @{number=[int]$disk.Number;name=([string]$disk.FriendlyName).Trim();serial=$serial;uniqueId=([string]$disk.UniqueId).Trim();
    size=[uint64]$disk.Size;style=[string]$disk.PartitionStyle;bus=[string]$disk.BusType;
    sector=[int]$disk.LogicalSectorSize;isSystem=[bool]$disk.IsSystem;isBoot=[bool]$disk.IsBoot;
    readOnly=[bool]$disk.IsReadOnly;offline=[bool]$disk.IsOffline;hostsApp=$hosts;partitions=$plist}
})
ConvertTo-Json -InputObject $rows -Depth 6 -Compress
"#;

const GPT_EFI: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
const GPT_MSR: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";
const GPT_RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
const GPT_BASIC: &str = "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7";

#[derive(Debug, Clone, Serialize)]
pub struct PartEntry {
    #[serde(flatten)]
    pub part: SrcPart,
    /// Chemin `\\?\Volume{…}\` ; vide si Windows n'expose pas de volume.
    pub vol_path: String,
    /// Taille du système de fichiers (0 si illisible) : peut être inférieure à la partition.
    pub vol_size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskEntry {
    /// Identité stable : numéro, série, taille. Revérifiée avant toute écriture.
    pub id: String,
    pub number: u32,
    pub name: String,
    pub serial: String,
    pub size: u64,
    pub style: String,
    pub bus: String,
    pub sector_size: u32,
    pub is_system: bool,
    pub is_boot: bool,
    pub read_only: bool,
    pub offline: bool,
    /// NiTriTe est lancé depuis ce disque.
    pub hosts_app: bool,
    pub partitions: Vec<PartEntry>,
}

pub fn kind_of(style: &str, gpt_type: &str, mbr_type: Option<u8>) -> PartKind {
    if style == "GPT" {
        let g = gpt_type.trim_matches(|c| c == '{' || c == '}').to_ascii_lowercase();
        match g.as_str() {
            GPT_EFI => PartKind::Efi,
            GPT_MSR => PartKind::Msr,
            GPT_RECOVERY => PartKind::Recovery,
            GPT_BASIC => PartKind::Basic,
            _ => PartKind::Other,
        }
    } else {
        match mbr_type {
            Some(0x27) => PartKind::Recovery,
            Some(0xEF) => PartKind::Efi,
            Some(0x01 | 0x04 | 0x06 | 0x07 | 0x0B | 0x0C | 0x0E) => PartKind::Basic,
            _ => PartKind::Other,
        }
    }
}

fn str_of(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn u64_of(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn bool_of(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

pub fn parse_report(raw: &Value) -> Vec<DiskEntry> {
    let rows: Vec<&Value> = match raw {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![raw],
        _ => vec![],
    };
    rows.into_iter()
        .filter_map(|d| {
            let number = d.get("number")?.as_u64()? as u32;
            let size = u64_of(d, "size");
            if size == 0 {
                return None;
            }
            let style = str_of(d, "style");
            let serial = match str_of(d, "serial") {
                s if s.is_empty() => str_of(d, "uniqueId"),
                s => s,
            };
            let partitions = d
                .get("partitions")
                .map(|p| match p {
                    Value::Array(a) => a.iter().collect::<Vec<_>>(),
                    Value::Object(_) => vec![p],
                    _ => vec![],
                })
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| {
                    let pnum = p.get("number")?.as_u64()? as u32;
                    let psize = u64_of(p, "size");
                    if psize == 0 {
                        return None;
                    }
                    let gpt_type = str_of(p, "gptType");
                    let mbr_type = p.get("mbrType").and_then(Value::as_i64).filter(|v| (0..=255).contains(v)).map(|v| v as u8);
                    let fs = match str_of(p, "fs").as_str() {
                        "NTFS" => "NTFS",
                        "FAT32" => "FAT32",
                        "exFAT" => "exFAT",
                        // FAT16, ReFS, RAW… : jamais reformaté ni réduit, copie à l'identique seulement.
                        _ => "",
                    }
                    .to_string();
                    let vol_size = u64_of(p, "volSize");
                    let free = u64_of(p, "free");
                    // « Occupé » n'est connu que si Windows lit le volume ; sinon inconnu, jamais 0.
                    let used = (!fs.is_empty() && vol_size > 0 && free <= vol_size).then(|| vol_size - free);
                    Some(PartEntry {
                        part: SrcPart {
                            number: pnum,
                            offset: u64_of(p, "offset"),
                            size: psize,
                            used,
                            fs,
                            label: str_of(p, "label"),
                            letter: str_of(p, "letter").chars().next().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase()),
                            kind: kind_of(&style, &gpt_type, mbr_type),
                            gpt_type,
                            mbr_type,
                            active: bool_of(p, "active"),
                            has_windows: bool_of(p, "hasWindows"),
                            bitlocker: match str_of(p, "bitlocker").as_str() {
                                "locked" => "locked",
                                "unlocked" => "unlocked",
                                _ => "off",
                            }
                            .to_string(),
                        },
                        vol_path: str_of(p, "volPath"),
                        vol_size,
                    })
                })
                .collect();
            Some(DiskEntry {
                id: format!("{number}|{serial}|{size}"),
                number,
                name: str_of(d, "name"),
                serial,
                size,
                style,
                bus: str_of(d, "bus"),
                sector_size: u64_of(d, "sector").max(512) as u32,
                is_system: bool_of(d, "isSystem"),
                is_boot: bool_of(d, "isBoot"),
                read_only: bool_of(d, "readOnly"),
                offline: bool_of(d, "offline"),
                hosts_app: bool_of(d, "hostsApp"),
                partitions,
            })
        })
        .collect()
}

impl DiskEntry {
    pub fn as_source(&self) -> SrcDisk {
        SrcDisk {
            number: self.number,
            size: self.size,
            style: self.style.clone(),
            sector_size: self.sector_size,
            partitions: self.partitions.iter().map(|p| p.part.clone()).collect(),
        }
    }

    /// Texte que le technicien doit taper pour autoriser l'effacement de ce disque.
    pub fn confirmation(&self) -> String {
        format!("EFFACER DISQUE {}", self.number)
    }

    /// Raison pour laquelle ce disque ne peut pas être une SOURCE, ou `None`.
    pub fn source_refusal(&self) -> Option<String> {
        if self.offline {
            return Some("Disque hors ligne.".into());
        }
        if self.partitions.is_empty() {
            return Some("Aucune partition à cloner.".into());
        }
        None
    }

    /// Raison pour laquelle ce disque ne peut pas être la CIBLE (il sera
    /// entièrement effacé), ou `None`.
    pub fn target_refusal(&self, source: &DiskEntry) -> Option<String> {
        if self.number == source.number || self.id == source.id {
            return Some("C'est le disque source.".into());
        }
        if self.is_system || self.is_boot {
            return Some("C'est le disque sur lequel Windows tourne en ce moment : il ne peut pas être effacé.".into());
        }
        if self.hosts_app {
            return Some("NiTriTe est lancé depuis ce disque.".into());
        }
        if self.read_only {
            return Some("Disque protégé en écriture.".into());
        }
        if self.offline {
            return Some("Disque hors ligne.".into());
        }
        if !self.serial.is_empty() && self.serial == source.serial && self.size == source.size && self.name == source.name {
            return Some("Même modèle, même numéro de série et même taille que la source : Windows ne permet pas de les distinguer à coup sûr.".into());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report() -> Value {
        json!([
          {"number":0,"name":"Samsung SSD 980","serial":"S1","uniqueId":"U0","size":500107862016u64,"style":"GPT","bus":"NVMe","sector":512,
           "isSystem":true,"isBoot":true,"readOnly":false,"offline":false,"hostsApp":false,"partitions":[
             {"number":1,"offset":1048576,"size":104857600,"gptType":"{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}","mbrType":-1,"active":false,"letter":"","volPath":"\\\\?\\Volume{a}\\","fs":"FAT32","label":"","volSize":100663296,"free":70000000,"hasWindows":false,"bitlocker":"off"},
             {"number":2,"offset":105906176,"size":16777216,"gptType":"{E3C9E316-0B5C-4DB8-817D-F92DF00215AE}","mbrType":-1,"active":false,"letter":"","volPath":"","fs":"","label":"","volSize":0,"free":0,"hasWindows":false,"bitlocker":"off"},
             {"number":3,"offset":122683392,"size":499000000000u64,"gptType":"{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}","mbrType":-1,"active":false,"letter":"C","volPath":"\\\\?\\Volume{c}\\","fs":"NTFS","label":"Windows","volSize":499000000000u64,"free":300000000000u64,"hasWindows":true,"bitlocker":"unlocked"}
           ]},
          {"number":1,"name":"USB Enclosure","serial":"","uniqueId":"USB-X","size":256060514304u64,"style":"MBR","bus":"USB","sector":512,
           "isSystem":false,"isBoot":false,"readOnly":false,"offline":false,"hostsApp":false,"partitions":
             {"number":1,"offset":1048576,"size":256000000000u64,"gptType":"","mbrType":7,"active":true,"letter":"E","volPath":"\\\\?\\Volume{e}\\","fs":"RAW","label":"","volSize":0,"free":0,"hasWindows":false,"bitlocker":"off"}},
          {"number":2,"name":"Clé NiTriTe","serial":"K","uniqueId":"","size":32000000000u64,"style":"MBR","bus":"USB","sector":512,
           "isSystem":false,"isBoot":false,"readOnly":false,"offline":false,"hostsApp":true,"partitions":[]}
        ])
    }

    #[test]
    fn report_is_read_without_inventing_values() {
        let d = parse_report(&report());
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].partitions.iter().map(|p| p.part.kind).collect::<Vec<_>>(), vec![PartKind::Efi, PartKind::Msr, PartKind::Basic]);
        let c = &d[0].partitions[2].part;
        assert_eq!((c.letter, c.used, c.has_windows, c.bitlocker.as_str()), (Some('C'), Some(199_000_000_000), true, "unlocked"));
        assert_eq!(d[0].partitions[1].part.used, None, "partition réservée : occupation inconnue, pas zéro");
        // Une partition seule arrive comme un objet, pas comme une liste.
        let e = &d[1].partitions[0].part;
        assert_eq!((e.kind, e.fs.as_str(), e.used, e.active), (PartKind::Basic, "", None, true));
        assert_eq!(d[1].serial, "USB-X", "sans numéro de série, l'identifiant unique sert d'identité");
        assert_eq!(d[1].id, "1|USB-X|256060514304");
    }

    #[test]
    fn target_guards() {
        let d = parse_report(&report());
        let (sys, usb, key) = (&d[0], &d[1], &d[2]);
        assert!(sys.target_refusal(usb).unwrap().contains("Windows tourne"));
        assert!(usb.target_refusal(usb).unwrap().contains("source"));
        assert!(key.target_refusal(sys).unwrap().contains("NiTriTe"));
        assert!(usb.target_refusal(sys).is_none());
        let mut ro = usb.clone();
        ro.read_only = true;
        assert!(ro.target_refusal(sys).is_some());
        // Deux disques impossibles à distinguer : refus.
        let mut twin = usb.clone();
        twin.number = 5;
        twin.id = "5|USB-X|256060514304".into();
        assert!(twin.target_refusal(usb).unwrap().contains("distinguer"));
        assert!(key.source_refusal().is_some());
        assert_eq!(usb.confirmation(), "EFFACER DISQUE 1");
    }

    #[test]
    fn partition_kinds() {
        assert_eq!(kind_of("GPT", "{DE94BBA4-06D1-4D40-A16A-BFD50179D6AC}", None), PartKind::Recovery);
        assert_eq!(kind_of("GPT", "{0fc63daf-8483-4772-8e79-3d69d8477de4}", None), PartKind::Other);
        assert_eq!(kind_of("MBR", "", Some(0x27)), PartKind::Recovery);
        assert_eq!(kind_of("MBR", "", Some(0x0C)), PartKind::Basic);
        assert_eq!(kind_of("MBR", "", Some(0x83)), PartKind::Other);
        assert_eq!(kind_of("MBR", "", None), PartKind::Other);
    }
}
