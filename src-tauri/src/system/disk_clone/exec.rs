//! Exécution du clonage disque à disque (Windows).
//!
//! Garde-fous :
//! - la source n'est ouverte qu'en lecture ;
//! - l'identité de la cible (numéro, série, taille, pas le disque de Windows)
//!   est revérifiée par Windows juste avant l'effacement ;
//! - chaque partition cible est écrite à travers SON volume, verrouillé : il
//!   est matériellement impossible d'écrire en dehors ;
//! - une partition copiée bloc par bloc n'est écrite que si la partition
//!   créée est au moins aussi grande que la source.

use super::files;
use super::layout::{self, DiskEntry, PartEntry};
use super::plan::{ClonePlan, CopyMethod, PartKind, PlanPart};
use super::raw::{self, BlockSink, BlockSource, Progress};
use crate::system::jobs::JobHandle;
use crate::system::usb_workshop::disks::{config_prelude, powershell_json};
use serde::Serialize;
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::IO::DeviceIoControl;

const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
const FSCTL_ALLOW_EXTENDED_DASD_IO: u32 = 0x0009_0083;
#[cfg(test)]
const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
#[cfg(test)]
const FSCTL_GET_VOLUME_BITMAP: u32 = 0x0009_006F;
#[cfg(test)]
const ERROR_MORE_DATA: i32 = 234;

#[derive(Debug, Clone, Serialize, Default)]
pub struct PartReport {
    pub source_number: u32,
    pub label: String,
    pub method: String,
    pub size: u64,
    pub bytes_copied: u64,
    /// Octets illisibles sur la source (remplacés par des zéros).
    pub bytes_unreadable: u64,
    pub files: u64,
    pub error_count: u64,
    pub errors: Vec<String>,
    /// Échantillons relus et comparés à la source, et nombre de différences.
    pub verified: Option<(usize, usize)>,
    pub ok: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct CloneReport {
    pub success: bool,
    pub cancelled: bool,
    pub message: String,
    pub parts: Vec<PartReport>,
    /// Ce qui a été fait pour le démarrage, ou pourquoi rien n'a été fait.
    pub boot: String,
    pub boot_ok: Option<bool>,
    pub warnings: Vec<String>,
    pub duration_secs: u64,
}

struct JobProgress<'a>(&'a JobHandle);

impl Progress for JobProgress<'_> {
    fn add_bytes(&mut self, n: u64) {
        self.0.add_bytes(n);
    }
    fn add_warning(&mut self) {
        self.0.add_warning();
    }
    fn checkpoint(&mut self) -> Result<(), ()> {
        self.0.checkpoint().map_err(|_| ())
    }
}

fn ps(script: &str, timeout: u64) -> Result<Value, String> {
    powershell_json(script, timeout).map_err(|e| {
        if e == crate::system::usb_workshop::disks::TIMEOUT_MSG {
            "Windows n'a pas répondu dans le délai prévu.".to_string()
        } else {
            e
        }
    })
}

pub fn inventory() -> Result<Vec<DiskEntry>, String> {
    use crate::utils::ps::PsEsc;
    let root = crate::utils::paths::app_root_dir();
    let script = format!("$env:NITRITE_ROOT='{}';{}", root.to_string_lossy().ps_esc(), layout::REPORT);
    Ok(layout::parse_report(&ps(&script, 60)?))
}

// ── Instantanés (lecture cohérente d'un volume en cours d'utilisation) ──────

const SNAPSHOT_CREATE: &str = r#"
$ErrorActionPreference='Stop'
$r=([WMICLASS]'Win32_ShadowCopy').Create($config.volume,'ClientAccessible')
if($r.ReturnValue -ne 0){ throw "Windows a refusé de créer l'instantané (code $($r.ReturnValue))." }
$s=Get-CimInstance Win32_ShadowCopy -Filter "ID='$($r.ShadowID)'"
@{id=[string]$r.ShadowID;device=[string]$s.DeviceObject}|ConvertTo-Json -Compress
"#;

const SNAPSHOT_DELETE: &str = r#"
$ErrorActionPreference='SilentlyContinue'
foreach($id in $config.ids){ Get-CimInstance Win32_ShadowCopy -Filter "ID='$id'" | Remove-CimInstance }
'{}'
"#;

fn snapshot_ledger() -> PathBuf {
    crate::utils::paths::temp_dir().join("clone-instantanes.txt")
}

fn valid_shadow_id(id: &str) -> bool {
    id.len() == 38 && id.starts_with('{') && id.ends_with('}') && id[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn delete_snapshots(ids: &[String]) {
    let ids: Vec<&String> = ids.iter().filter(|i| valid_shadow_id(i)).collect();
    if !ids.is_empty() {
        let _ = ps(&format!("{}{}", config_prelude(&json!({ "ids": ids })), SNAPSHOT_DELETE), 120);
    }
}

/// Supprime les instantanés qu'un clonage interrompu (plantage, coupure)
/// aurait laissés sur le PC.
pub fn cleanup_stale_snapshots() {
    let path = snapshot_ledger();
    if let Ok(text) = std::fs::read_to_string(&path) {
        let ids: Vec<String> = text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        delete_snapshots(&ids);
        let _ = std::fs::remove_file(&path);
    }
}

pub struct Snapshot {
    id: String,
    /// `\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopyN`
    pub device: String,
}

impl Snapshot {
    pub fn create(volume_root: &str) -> Result<Snapshot, String> {
        let v = ps(&format!("{}{}", config_prelude(&json!({ "volume": volume_root })), SNAPSHOT_CREATE), 300)?;
        let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let device = v.get("device").and_then(Value::as_str).unwrap_or("").to_string();
        if !valid_shadow_id(&id) || !device.starts_with(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy") {
            return Err("Instantané créé mais introuvable.".into());
        }
        // Noté avant usage : s'il n'est pas supprimé normalement, il le sera au prochain lancement.
        if let Some(dir) = snapshot_ledger().parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(snapshot_ledger()) {
            let _ = writeln!(f, "{id}");
        }
        Ok(Snapshot { id, device })
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        delete_snapshots(std::slice::from_ref(&self.id));
        if let Ok(text) = std::fs::read_to_string(snapshot_ledger()) {
            let rest: Vec<&str> = text.lines().filter(|l| l.trim() != self.id && !l.trim().is_empty()).collect();
            if rest.is_empty() {
                let _ = std::fs::remove_file(snapshot_ledger());
            } else {
                let _ = std::fs::write(snapshot_ledger(), rest.join("\n") + "\n");
            }
        }
    }
}

// ── Accès bloc par bloc ─────────────────────────────────────────────────────

fn control(file: &File, code: u32) -> Result<(), String> {
    let mut returned = 0u32;
    // SAFETY : aucun tampon d'entrée ni de sortie ; `returned` est valide.
    unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), code, None, 0, None, 0, Some(&mut returned), None) }.map_err(|e| e.message().to_string())
}

pub struct VolReader {
    file: File,
}

impl VolReader {
    pub fn open(device: &str) -> Result<VolReader, String> {
        let file = OpenOptions::new().read(true).share_mode(3).open(device).map_err(|e| format!("Ouverture en lecture de {device} impossible : {e}"))?;
        let _ = control(&file, FSCTL_ALLOW_EXTENDED_DASD_IO);
        Ok(VolReader { file })
    }

    /// Interdit toute écriture sur le volume le temps de la copie. Échoue si
    /// un fichier y est ouvert (Windows en marche, programme en cours).
    pub fn lock(&self) -> bool {
        control(&self.file, FSCTL_LOCK_VOLUME).is_ok()
    }

    /// Plages occupées d'un volume NTFS, lues directement dans sa carte
    /// d'allocation sur le disque (fonctionne aussi sur un volume verrouillé,
    /// que NTFS traite comme démonté). Renvoie aussi la taille du système de fichiers.
    pub fn ntfs_used_ranges(&mut self) -> Result<(Vec<(u64, u64)>, u64), String> {
        super::ntfs::used_byte_ranges(self)
    }

    /// Même information demandée à Windows : sert à recouper la lecture directe (essais).
    #[cfg(test)]
    pub fn ntfs_used_ranges_from_windows(&self) -> Result<(Vec<(u64, u64)>, u64), String> {
        let h = HANDLE(self.file.as_raw_handle());
        let mut data = [0u8; 96];
        let mut ret = 0u32;
        // SAFETY : tampon de sortie local de 96 octets (taille de NTFS_VOLUME_DATA_BUFFER).
        unsafe { DeviceIoControl(h, FSCTL_GET_NTFS_VOLUME_DATA, None, 0, Some(data.as_mut_ptr() as *mut _), data.len() as u32, Some(&mut ret), None) }
            .map_err(|e| format!("Lecture des propriétés NTFS impossible : {}", e.message()))?;
        let sectors = i64::from_le_bytes(data[8..16].try_into().unwrap_or_default()) as u64;
        let total_clusters = i64::from_le_bytes(data[16..24].try_into().unwrap_or_default()) as u64;
        let bytes_per_sector = u32::from_le_bytes(data[40..44].try_into().unwrap_or_default()) as u64;
        let cluster = u32::from_le_bytes(data[44..48].try_into().unwrap_or_default()) as u64;
        if total_clusters == 0 || cluster == 0 || cluster % 512 != 0 {
            return Err("Propriétés NTFS incohérentes.".into());
        }
        let mut ranges: Vec<(u64, u64)> = Vec::new();
        let mut out = vec![0u8; 16 + 4 * 1024 * 1024];
        let mut lcn = 0u64;
        while lcn < total_clusters {
            let input = (lcn as i64).to_le_bytes();
            let mut ret = 0u32;
            // SAFETY : tampons locaux valides pendant l'appel.
            let r = unsafe {
                DeviceIoControl(h, FSCTL_GET_VOLUME_BITMAP, Some(input.as_ptr() as *const _), 8, Some(out.as_mut_ptr() as *mut _), out.len() as u32, Some(&mut ret), None)
            };
            if let Err(e) = &r {
                if (e.code().0 as u32 & 0xFFFF) as i32 != ERROR_MORE_DATA {
                    return Err(format!("Lecture de la carte d'allocation impossible : {}", e.message()));
                }
            }
            if ret < 16 {
                return Err("Carte d'allocation vide.".into());
            }
            let start = i64::from_le_bytes(out[0..8].try_into().unwrap_or_default()) as u64;
            let remaining = i64::from_le_bytes(out[8..16].try_into().unwrap_or_default()) as u64;
            let got = (((ret as usize - 16) * 8) as u64).min(remaining);
            if got == 0 || start > lcn {
                return Err("Carte d'allocation incohérente.".into());
            }
            for (s, l) in raw::used_ranges(&out[16..ret as usize], got, cluster) {
                let (s, l) = (s + start * cluster, l);
                match ranges.last_mut() {
                    // Deux morceaux de carte peuvent se recouvrir ou se toucher.
                    Some((ps, pl)) if s <= *ps + *pl => *pl = (*pl).max(s + l - *ps),
                    _ => ranges.push((s, l)),
                }
            }
            lcn = start + got;
        }
        Ok((ranges, sectors.saturating_mul(bytes_per_sector).max(total_clusters * cluster)))
    }
}

impl BlockSource for VolReader {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        self.file.read_exact(buf).map_err(|e| e.to_string())
    }
}

/// Partition cible, ouverte par son volume et verrouillée : rien ne peut être
/// écrit en dehors d'elle, et personne d'autre n'y écrit pendant la copie.
pub struct PartWriter {
    file: File,
    partition_lba: u64,
    scratch: raw::AlignedBuf,
}

fn partition_device(disk: u32, partition: u32) -> String {
    format!(r"\\.\Harddisk{disk}Partition{partition}")
}

impl PartWriter {
    pub fn open(disk: u32, partition: u32, vol_path: &str, partition_lba: u64) -> Result<PartWriter, String> {
        let dev = if vol_path.is_empty() { partition_device(disk, partition) } else { vol_path.trim_end_matches('\\').to_string() };
        let file = OpenOptions::new().read(true).write(true).share_mode(3).open(&dev).map_err(|e| format!("Ouverture de la partition cible {partition} impossible : {e}"))?;
        control(&file, FSCTL_LOCK_VOLUME).map_err(|e| format!("La partition cible {partition} est utilisée par un autre programme : {e}"))?;
        let _ = control(&file, FSCTL_ALLOW_EXTENDED_DASD_IO);
        Ok(PartWriter { file, partition_lba, scratch: raw::AlignedBuf::new(raw::CHUNK) })
    }

    /// À la fin : Windows oublie l'ancien contenu et reconnaîtra le nouveau système de fichiers.
    pub fn finish(self) {
        let _ = self.file.sync_all();
        let _ = control(&self.file, FSCTL_DISMOUNT_VOLUME);
    }
}

impl BlockSource for PartWriter {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        self.file.read_exact(buf).map_err(|e| e.to_string())
    }
}

impl BlockSink for PartWriter {
    fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
        self.file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        if offset == 0 && buf.len() >= 512 && buf.len() <= raw::CHUNK {
            // Secteur d'amorçage : l'emplacement de la partition y est corrigé.
            let s = &mut self.scratch.as_mut()[..buf.len()];
            s.copy_from_slice(buf);
            raw::patch_hidden_sectors(&mut s[..512], self.partition_lba);
            return self.file.write_all(s).map_err(|e| e.to_string());
        }
        self.file.write_all(buf).map_err(|e| e.to_string())
    }
}

// ── Préparation de la cible ─────────────────────────────────────────────────

const PREPARE: &str = r#"
$ErrorActionPreference='Stop'
$d=Get-Disk -Number ([int]$config.number)
$serial=([string]$d.SerialNumber).Trim(); if(!$serial){ $serial=([string]$d.UniqueId).Trim() }
if($d.IsSystem -or $d.IsBoot -or $d.IsReadOnly -or $d.IsOffline -or [uint64]$d.Size -ne [uint64]$config.size -or $serial -cne [string]$config.serial){
  throw 'IDENTITE'
}
if([string]$d.PartitionStyle -ne 'RAW'){ Clear-Disk -Number $d.Number -RemoveData -RemoveOEM -Confirm:$false }
Initialize-Disk -Number $d.Number -PartitionStyle ([string]$config.style)
# En GPT, Windows crée d'office une partition réservée : on repart d'un disque vide.
Get-Partition -DiskNumber $d.Number -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false -ErrorAction SilentlyContinue
$out=@()
foreach($p in $config.parts){
  $a=@{DiskNumber=$d.Number;Size=[uint64]$p.size}
  if([string]$config.style -eq 'GPT' -and $p.gptType){ $a.GptType=[string]$p.gptType }
  $n=New-Partition @a
  if([string]$config.style -eq 'MBR'){
    if([int]$p.mbrType -ge 0){ Set-Partition -DiskNumber $d.Number -PartitionNumber $n.PartitionNumber -MbrType ([uint16]$p.mbrType) }
    if($p.active){ Set-Partition -DiskNumber $d.Number -PartitionNumber $n.PartitionNumber -IsActive $true }
  }
  if($p.hide){ try { Set-Partition -DiskNumber $d.Number -PartitionNumber $n.PartitionNumber -IsHidden $true -NoDefaultDriveLetter $true } catch {} }
  if($p.format){
    $f=@{FileSystem=[string]$p.format;Confirm=$false;Force=$true}
    if($p.label){ $f.NewFileSystemLabel=[string]$p.label }
    $null=Get-Partition -DiskNumber $d.Number -PartitionNumber $n.PartitionNumber | Format-Volume @f
  }
  $n=Get-Partition -DiskNumber $d.Number -PartitionNumber $n.PartitionNumber
  $vp=[string](@($n.AccessPaths | Where-Object { $_ -like '\\?\Volume*' } | Select-Object -First 1))
  $out+=@{source=[int]$p.source;number=[int]$n.PartitionNumber;offset=[uint64]$n.Offset;size=[uint64]$n.Size;volPath=$vp}
}
ConvertTo-Json -InputObject @($out) -Depth 4 -Compress
"#;

#[derive(Debug, Clone)]
struct TargetPart {
    source: u32,
    number: u32,
    offset: u64,
    size: u64,
    vol_path: String,
}

fn prepare_config(target: &DiskEntry, plan: &ClonePlan) -> Value {
    json!({
        "number": target.number, "size": target.size, "serial": target.serial, "style": plan.style,
        "parts": plan.parts.iter().map(|p| json!({
            "source": p.source_number, "size": p.size, "gptType": p.gpt_type,
            "mbrType": p.mbr_type.map(|v| v as i32).unwrap_or(-1), "active": p.active,
            "hide": p.kind == PartKind::Recovery,
            "format": if p.method == CopyMethod::Files { p.fs.as_str() } else { "" },
            "label": p.label,
        })).collect::<Vec<_>>(),
    })
}

fn prepare_target(target: &DiskEntry, plan: &ClonePlan) -> Result<Vec<TargetPart>, String> {
    let v = ps(&format!("{}{}", config_prelude(&prepare_config(target, plan)), PREPARE), 600).map_err(|e| {
        if e.contains("IDENTITE") {
            "Le disque cible n'est plus celui qui a été choisi (débranché, remplacé ou devenu disque système). Rien n'a été effacé.".to_string()
        } else {
            format!("Préparation du disque cible impossible : {e}")
        }
    })?;
    let rows: Vec<&Value> = match &v {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![&v],
        _ => vec![],
    };
    let parts: Vec<TargetPart> = rows
        .into_iter()
        .filter_map(|r| {
            Some(TargetPart {
                source: r.get("source")?.as_u64()? as u32,
                number: r.get("number")?.as_u64()? as u32,
                offset: r.get("offset")?.as_u64()?,
                size: r.get("size")?.as_u64()?,
                vol_path: r.get("volPath").and_then(Value::as_str).unwrap_or("").to_string(),
            })
        })
        .collect();
    if parts.len() != plan.parts.len() {
        return Err("Windows n'a pas créé toutes les partitions prévues sur la cible.".into());
    }
    Ok(parts)
}

// ── Finitions : extension, démarrage ────────────────────────────────────────

const FINISH: &str = r#"
$ErrorActionPreference='Stop'
$n=[int]$config.number
try { Update-HostStorageCache } catch {}
$notes=@()
foreach($e in $config.extend){
  $script="select disk $n`r`nselect partition $([int]$e)`r`nextend filesystem`r`n"
  $ErrorActionPreference='Continue'
  $o=($script | & diskpart.exe 2>&1 | Out-String)
  $dp=$LASTEXITCODE
  $ErrorActionPreference='Stop'
  if($dp -ne 0){ $notes+="La partition $e n'a pas pu être étendue à toute sa place (diskpart code $dp) : à étendre dans la Gestion des disques." }
}
function Free-Letter($skip){
  foreach($c in 'Z','Y','X','W','V','U','T','S','R','Q','P','O','N'){
    if($c -ne $skip -and !(Test-Path -LiteralPath ($c+':\')) -and !(Get-Volume -DriveLetter $c -ErrorAction SilentlyContinue)){ return $c }
  }
  throw 'Aucune lettre de lecteur libre.'
}
$boot=$null;$code=$null
if([int]$config.windows -gt 0){
  $w=Free-Letter ''
  Add-PartitionAccessPath -DiskNumber $n -PartitionNumber ([int]$config.windows) -AccessPath ($w+':\')
  try {
    $s=$w
    if([int]$config.system -ne [int]$config.windows){
      $s=Free-Letter $w
      Add-PartitionAccessPath -DiskNumber $n -PartitionNumber ([int]$config.system) -AccessPath ($s+':\')
    }
    try {
      # Une mise en veille prolongée enregistrée sur la source ne doit pas être reprise par la copie.
      Remove-Item -LiteralPath ($w+':\hiberfil.sys') -Force -ErrorAction SilentlyContinue
      $fw=if([string]$config.style -eq 'GPT'){'UEFI'}else{'BIOS'}
      $ErrorActionPreference='Continue'
      $boot=(& bcdboot.exe ($w+':\Windows') /s ($s+':') /f $fw 2>&1 | Out-String)
      $code=$LASTEXITCODE
      $ErrorActionPreference='Stop'
      if([string]$config.style -eq 'MBR'){ Set-Partition -DiskNumber $n -PartitionNumber ([int]$config.system) -IsActive $true }
    } finally {
      if($s -ne $w){ Remove-PartitionAccessPath -DiskNumber $n -PartitionNumber ([int]$config.system) -AccessPath ($s+':\') -ErrorAction SilentlyContinue }
    }
  } finally {
    Remove-PartitionAccessPath -DiskNumber $n -PartitionNumber ([int]$config.windows) -AccessPath ($w+':\') -ErrorAction SilentlyContinue
  }
}
@{boot=$boot;code=$code;notes=@($notes)}|ConvertTo-Json -Depth 3 -Compress
"#;

/// Partitions (numéros sur la cible) : Windows, et celle qui porte le démarrage.
fn boot_partitions(plan: &ClonePlan, targets: &[TargetPart]) -> Option<(u32, u32)> {
    let number_of = |p: &PlanPart| targets.iter().find(|t| t.source == p.source_number).map(|t| t.number);
    let windows = plan.parts.iter().find(|p| p.has_windows && p.kind == PartKind::Basic)?;
    let system = if plan.style == "GPT" {
        plan.parts.iter().find(|p| p.kind == PartKind::Efi)?
    } else {
        plan.parts.iter().find(|p| p.active).unwrap_or(windows)
    };
    Some((number_of(windows)?, number_of(system)?))
}

// ── Copie d'une partition ───────────────────────────────────────────────────

fn source_device(disk: &DiskEntry, part: &PartEntry) -> String {
    if !part.vol_path.is_empty() {
        part.vol_path.trim_end_matches('\\').to_string()
    } else {
        partition_device(disk.number, part.part.number)
    }
}

fn copy_raw(job: &JobHandle, source: &DiskEntry, sp: &PartEntry, target: &DiskEntry, tp: &TargetPart, pp: &PlanPart, rep: &mut PartReport) -> Result<bool, String> {
    let src_size = sp.part.size;
    if tp.size < src_size {
        return Err(format!(
            "La partition créée sur la cible ({} octets) est plus petite que la source ({} octets) : copie refusée avant toute écriture.",
            tp.size, src_size
        ));
    }
    let device = source_device(source, sp);
    let mut reader = VolReader::open(&device)?;
    // Volume utilisé : s'il appartient au Windows en marche, lecture depuis un
    // instantané temporaire. Sur tout autre disque (celui d'un client en
    // boîtier, par exemple) on ne crée PAS d'instantané : cela écrirait dessus.
    let mut _snapshot = None;
    if !reader.lock() {
        if sp.part.fs == "NTFS" && !sp.vol_path.is_empty() && live_system(source) {
            job.set_message(format!("Partition {} en cours d'utilisation : création d'un instantané…", sp.part.number));
            let snap = Snapshot::create(&sp.vol_path)?;
            reader = VolReader::open(&snap.device)?;
            rep.note = SNAPSHOT_NOTE.into();
            _snapshot = Some(snap);
        } else if sp.part.fs.is_empty() {
            // Pas de système de fichiers monté : rien n'y écrit.
        } else {
            return Err(format!(
                "La partition {} est utilisée par un programme : fermez les fichiers et fenêtres ouverts dessus, puis relancez.",
                sp.part.letter.map(|l| format!("{l}:")).unwrap_or_else(|| sp.part.number.to_string())
            ));
        }
    }
    let ranges = match pp.method {
        CopyMethod::UsedClusters => match reader.ntfs_used_ranges() {
            Ok((r, fs_size)) if fs_size <= src_size + 4096 => r,
            Ok(_) => return Err("Le système de fichiers dépasse sa partition : copie refusée.".into()),
            Err(e) => {
                rep.note = format!("{} Carte d'allocation illisible ({e}) : partition copiée en entier.", rep.note).trim().to_string();
                vec![(0, src_size)]
            }
        },
        _ => vec![(0, src_size)],
    };
    let sector = target.sector_size.max(512) as u64;
    let mut writer = PartWriter::open(target.number, tp.number, &tp.vol_path, tp.offset / sector)?;
    let mut progress = JobProgress(job);
    let stats = raw::copy_ranges(&mut reader, &mut writer, &ranges, tp.size, &mut progress)?;
    rep.bytes_copied = stats.bytes_copied;
    rep.bytes_unreadable = stats.bytes_unreadable;
    if stats.cancelled {
        writer.finish();
        return Ok(false);
    }
    // Relecture d'échantillons sur la cible, avant que Windows ne monte la copie
    // (il y écrirait aussitôt son journal, ce qui fausserait la comparaison).
    job.set_message(format!("Vérification de la partition {}…", sp.part.number));
    rep.verified = Some(raw::verify_sample(&mut reader, &mut writer, &ranges, 96, 4096, &mut progress));
    writer.finish();
    Ok(true)
}

const SNAPSHOT_NOTE: &str = "Lue depuis un instantané temporaire de Windows (créé pour la copie, supprimé à la fin).";

/// Le disque source est celui du Windows en cours d'exécution.
fn live_system(source: &DiskEntry) -> bool {
    source.is_system || source.is_boot
}

fn copy_files(job: &JobHandle, source: &DiskEntry, sp: &PartEntry, tp: &TargetPart, pp: &PlanPart, rep: &mut PartReport) -> Result<bool, String> {
    if tp.vol_path.is_empty() {
        return Err(format!("La partition {} a été créée mais Windows n'y donne pas accès.", tp.number));
    }
    let src_root = if !sp.vol_path.is_empty() {
        sp.vol_path.clone()
    } else if let Some(l) = sp.part.letter {
        format!(r"\\?\{l}:\")
    } else {
        return Err(format!("Windows ne donne pas accès au contenu de la partition {}.", sp.part.number));
    };
    // Volume du Windows en marche (verrouillage refusé) : lecture depuis un
    // instantané temporaire. Jamais sur un autre disque : cela écrirait dessus.
    let mut _snapshot = None;
    let mut root = src_root.clone();
    let in_use = VolReader::open(src_root.trim_end_matches('\\')).map(|r| !r.lock()).unwrap_or(false);
    if in_use && sp.part.fs == "NTFS" && live_system(source) {
        job.set_message(format!("Partition {} en cours d'utilisation : création d'un instantané…", sp.part.number));
        let snap = Snapshot::create(&src_root)?;
        root = format!(r"{}\", snap.device);
        rep.note = SNAPSHOT_NOTE.into();
        _snapshot = Some(snap);
    } else if in_use {
        rep.note = "Des fichiers étaient ouverts sur cette partition pendant la copie : ceux qui n'ont pas pu être lus sont listés.".into();
    }
    let opts = files::Options { ntfs_target: pp.fs == "NTFS", exclude_root: files::WINDOWS_ROOT_EXCLUSIONS };
    let mut progress = JobProgress(job);
    let stats = files::copy_tree(std::path::Path::new(&root), std::path::Path::new(&tp.vol_path), &opts, &mut progress)?;
    rep.bytes_copied = stats.bytes;
    rep.files = stats.files + stats.hard_links;
    rep.error_count = stats.error_count;
    // Les chemins sont montrés tels que le technicien les connaît, pas ceux de l'instantané.
    let shown = sp.part.letter.map(|l| format!(r"{l}:\")).unwrap_or_else(|| format!(r"[partition {}]\", sp.part.number));
    rep.errors = stats.errors.iter().map(|e| e.replacen(&root, &shown, 1)).collect();
    if stats.without_security > 0 {
        rep.note = format!("{} {} fichier(s) copié(s) sans leurs droits d'accès.", rep.note, stats.without_security).trim().to_string();
    }
    Ok(!stats.cancelled)
}

fn method_label(m: CopyMethod) -> &'static str {
    match m {
        CopyMethod::None => "recréée (réservée, vide)",
        CopyMethod::UsedClusters => "copie exacte des blocs occupés",
        CopyMethod::Raw => "copie exacte bloc par bloc",
        CopyMethod::Files => "copie fichier par fichier",
    }
}

/// Clone `source` sur `target` selon `plan`. Les garde-fous sur le choix des
/// disques sont à faire AVANT (voir `disk_clone_start`).
pub fn run_clone(job: &JobHandle, source: &DiskEntry, target: &DiskEntry, plan: &ClonePlan) -> CloneReport {
    let started = std::time::Instant::now();
    let mut report = CloneReport { warnings: plan.warnings.clone(), ..Default::default() };
    let finish = |mut r: CloneReport, success: bool, cancelled: bool, message: String| {
        r.success = success;
        r.cancelled = cancelled;
        r.message = message;
        r.duration_secs = started.elapsed().as_secs();
        r
    };
    cleanup_stale_snapshots();
    job.set_total_bytes(plan.bytes_to_copy.max(1));
    job.set_message("Préparation du disque cible (effacement et création des partitions)…");
    if job.checkpoint().is_err() {
        return finish(report, false, true, "Clonage annulé avant toute écriture : le disque cible n'a pas été touché.".into());
    }
    let targets = match prepare_target(target, plan) {
        Ok(t) => t,
        Err(e) => return finish(report, false, false, e),
    };
    let mut all_ok = true;
    for pp in &plan.parts {
        let mut rep = PartReport {
            source_number: pp.source_number,
            label: if pp.label.is_empty() { pp.letter.map(|l| format!("{l}:")).unwrap_or_default() } else { pp.label.clone() },
            method: method_label(pp.method).into(),
            size: pp.size,
            ok: true,
            ..Default::default()
        };
        let (Some(sp), Some(tp)) = (source.partitions.iter().find(|p| p.part.number == pp.source_number), targets.iter().find(|t| t.source == pp.source_number)) else {
            rep.ok = false;
            rep.note = "Partition introuvable.".into();
            report.parts.push(rep);
            return finish(report, false, false, "Le disque source a changé pendant le clonage. Le disque cible est incomplet.".into());
        };
        job.set_message(format!("Partition {} sur {} — {}", pp.source_number, plan.parts.len(), method_label(pp.method)));
        let outcome = match pp.method {
            CopyMethod::None => Ok(true),
            CopyMethod::UsedClusters | CopyMethod::Raw => copy_raw(job, source, sp, target, tp, pp, &mut rep),
            CopyMethod::Files => copy_files(job, source, sp, tp, pp, &mut rep),
        };
        match outcome {
            Ok(true) => {
                if rep.bytes_unreadable > 0 || rep.error_count > 0 || rep.verified.is_some_and(|(_, bad)| bad > 0) {
                    rep.ok = false;
                    all_ok = false;
                }
                report.parts.push(rep);
            }
            Ok(false) => {
                rep.ok = false;
                report.parts.push(rep);
                return finish(report, false, true, "Clonage arrêté : le disque cible est INCOMPLET et ne doit pas être utilisé tel quel. Le disque source n'a pas été modifié.".into());
            }
            Err(e) => {
                rep.ok = false;
                rep.note = e.clone();
                report.parts.push(rep);
                return finish(report, false, false, format!("{e} Le disque cible est incomplet ; le disque source n'a pas été modifié."));
            }
        }
    }
    job.set_message("Finitions : extension des partitions et démarrage…");
    let extend: Vec<u32> = plan.parts.iter().filter(|p| p.extend_after).filter_map(|p| targets.iter().find(|t| t.source == p.source_number).map(|t| t.number)).collect();
    let boot = boot_partitions(plan, &targets);
    let config = json!({
        "number": target.number, "style": plan.style, "extend": extend,
        "windows": boot.map(|b| b.0).unwrap_or(0), "system": boot.map(|b| b.1).unwrap_or(0),
    });
    match ps(&format!("{}{}", config_prelude(&config), FINISH), 600) {
        Ok(v) => {
            if let Some(notes) = v.get("notes").and_then(Value::as_array) {
                report.warnings.extend(notes.iter().filter_map(|n| n.as_str().map(String::from)));
            }
            match (boot, v.get("code").and_then(Value::as_i64)) {
                (Some(_), Some(0)) => {
                    report.boot = "Démarrage reconstruit sur le nouveau disque (bcdboot).".into();
                    report.boot_ok = Some(true);
                }
                (Some(_), code) => {
                    let detail = v.get("boot").and_then(Value::as_str).unwrap_or("").trim().chars().take(300).collect::<String>();
                    report.boot = format!("Le démarrage n'a PAS pu être reconstruit (bcdboot code {}). {detail}", code.map(|c| c.to_string()).unwrap_or_else(|| "inconnu".into()));
                    report.boot_ok = Some(false);
                    all_ok = false;
                }
                (None, _) => report.boot = "Aucun Windows trouvé sur la source : rien à reconstruire pour le démarrage (disque de données).".into(),
            }
        }
        Err(e) => {
            report.boot = format!("Finitions impossibles : {e}");
            report.boot_ok = boot.map(|_| false);
            all_ok = false;
        }
    }
    let message = if all_ok {
        "Clonage terminé. Avant d'effacer l'ancien disque, vérifiez que le nouveau démarre et que les données s'ouvrent.".to_string()
    } else {
        "Clonage terminé AVEC DES ANOMALIES : lisez le détail par partition avant d'utiliser le nouveau disque.".to_string()
    };
    finish(report, all_ok, false, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_ids_are_validated_before_being_sent_to_powershell() {
        assert!(valid_shadow_id("{3f2504e0-4f89-11d3-9a0c-0305e82c3301}"));
        assert!(!valid_shadow_id("{3f2504e0-4f89-11d3-9a0c-0305e82c3301}' ; Remove-Item C:\\"));
        assert!(!valid_shadow_id(""));
    }

    #[test]
    fn boot_partitions_are_picked_by_role() {
        use super::super::plan::{plan, tests::windows_disk, GIB};
        let src = windows_disk(200 * GIB, 50 * GIB);
        let p = plan(&src, 500 * GIB, 512).unwrap();
        let targets: Vec<TargetPart> = p.parts.iter().enumerate().map(|(i, x)| TargetPart { source: x.source_number, number: i as u32 + 1, offset: 0, size: x.size, vol_path: String::new() }).collect();
        assert_eq!(boot_partitions(&p, &targets), Some((3, 1)));
        // Disque de données : rien à reconstruire.
        let mut data = windows_disk(200 * GIB, 50 * GIB);
        data.partitions[2].has_windows = false;
        let p = plan(&data, 500 * GIB, 512).unwrap();
        assert_eq!(boot_partitions(&p, &targets), None);
        // MBR sans partition système séparée : Windows porte lui-même le démarrage.
        let mut mbr = windows_disk(200 * GIB, 50 * GIB);
        mbr.style = "MBR".into();
        mbr.partitions.retain(|x| x.number == 3);
        let p = plan(&mbr, 500 * GIB, 512).unwrap();
        let t = vec![TargetPart { source: 3, number: 1, offset: 0, size: 0, vol_path: String::new() }];
        assert_eq!(boot_partitions(&p, &t), Some((1, 1)));
    }

    #[test]
    fn prepare_config_formats_only_file_copied_partitions() {
        use super::super::plan::{plan, tests::windows_disk, GIB};
        let src = windows_disk(930 * GIB, 120 * GIB);
        let p = plan(&src, 238 * GIB, 512).unwrap();
        let target = DiskEntry {
            id: "2|S|1".into(), number: 2, name: "T".into(), serial: "S".into(), size: 238 * GIB, style: "RAW".into(), bus: "USB".into(),
            sector_size: 512, is_system: false, is_boot: false, read_only: false, offline: false, hosts_app: false, partitions: vec![],
        };
        let c = prepare_config(&target, &p);
        let formats: Vec<&str> = c["parts"].as_array().unwrap().iter().map(|x| x["format"].as_str().unwrap()).collect();
        assert_eq!(formats, vec!["FAT32", "", "NTFS", ""]);
        assert_eq!(c["parts"][3]["hide"], true);
        assert_eq!((c["number"].as_u64(), c["serial"].as_str()), (Some(2), Some("S")));
    }
}
