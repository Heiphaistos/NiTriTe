//! Essais de bout en bout sur de vrais disques (virtuels, créés pour l'essai) :
//! exécutés sur Windows dans la CI avec `cargo test --lib e2e_ -- --ignored`.
//! Ils effacent uniquement les disques virtuels qu'ils créent eux-mêmes.

use super::exec::{self, Snapshot, VolReader};
use super::layout::DiskEntry;
use super::plan::{self, CopyMethod, PartKind, MIB};
use super::raw::BlockSource;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn diskpart(script: &str) -> String {
    use std::io::Write;
    let mut child = std::process::Command::new("diskpart.exe")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("diskpart");
    child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn powershell(script: &str) -> String {
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).output().expect("powershell");
    assert!(out.status.success(), "PowerShell a échoué : {}\n{}", String::from_utf8_lossy(&out.stderr), script);
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Disque virtuel attaché, détaché et supprimé à la fin de l'essai.
struct Vhd {
    path: PathBuf,
    number: u32,
}

impl Vhd {
    fn create(dir: &Path, name: &str, size_mb: u64) -> Vhd {
        let path = dir.join(format!("{name}.vhd"));
        let _ = std::fs::remove_file(&path);
        let out = diskpart(&format!("create vdisk file=\"{}\" maximum={size_mb} type=expandable\r\nattach vdisk\r\n", path.display()));
        let number = powershell(&format!("(Get-DiskImage -ImagePath '{}').Number", path.display()));
        let number: u32 = number.parse().unwrap_or_else(|_| panic!("disque virtuel non attaché : {out}"));
        Vhd { path, number }
    }
}

impl Drop for Vhd {
    fn drop(&mut self) {
        diskpart(&format!("select vdisk file=\"{}\"\r\ndetach vdisk\r\n", self.path.display()));
        let _ = std::fs::remove_file(&self.path);
    }
}

fn disk(number: u32) -> DiskEntry {
    exec::inventory().expect("inventaire").into_iter().find(|d| d.number == number).expect("disque présent dans l'inventaire")
}

fn job() -> crate::system::jobs::JobHandle {
    crate::system::jobs::start_with("disk-clone", "essai", true, Arc::new(|_| {}))
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u32).wrapping_mul(2654435761).rotate_left(seed as u32 % 13) as u8 ^ seed).collect()
}

/// Source : GPT avec partition EFI (FAT32), partition réservée et données NTFS.
fn build_source(dir: &Path) -> Vhd {
    let v = Vhd::create(dir, "source", 420);
    powershell(&format!(
        "$ErrorActionPreference='Stop'; $n={n}; Initialize-Disk -Number $n -PartitionStyle GPT; \
         Get-Partition -DiskNumber $n -ErrorAction SilentlyContinue | Remove-Partition -Confirm:$false -ErrorAction SilentlyContinue; \
         $e=New-Partition -DiskNumber $n -Size 100MB -GptType '{{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}}'; $null=$e | Format-Volume -FileSystem FAT32 -Confirm:$false -Force; \
         $null=New-Partition -DiskNumber $n -Size 16MB -GptType '{{e3c9e316-0b5c-4db8-817d-f92df00215ae}}'; \
         $d=New-Partition -DiskNumber $n -Size 280MB -GptType '{{ebd0a0a2-b9e5-4433-87c0-68b6b72699c7}}'; $null=$d | Format-Volume -FileSystem NTFS -NewFileSystemLabel 'DONNEES' -Confirm:$false -Force",
        n = v.number
    ));
    let d = disk(v.number);
    assert_eq!(d.partitions.iter().map(|p| p.part.kind).collect::<Vec<_>>(), vec![PartKind::Efi, PartKind::Msr, PartKind::Basic], "{d:?}");
    let efi = PathBuf::from(&d.partitions[0].vol_path);
    std::fs::create_dir_all(efi.join("EFI").join("Boot")).unwrap();
    std::fs::write(efi.join("EFI").join("Boot").join("bootx64.efi"), pattern(300_000, 3)).unwrap();
    let data = PathBuf::from(&d.partitions[2].vol_path);
    std::fs::create_dir_all(data.join("Documents").join("Factures")).unwrap();
    std::fs::write(data.join("lisezmoi.txt"), b"client Dupont").unwrap();
    std::fs::write(data.join("Documents").join("gros.bin"), pattern(9 * 1024 * 1024 + 77, 9)).unwrap();
    std::fs::write(data.join("Documents").join("Factures").join("2026.csv"), pattern(40_000, 5)).unwrap();
    std::fs::hard_link(data.join("lisezmoi.txt"), data.join("Documents").join("lisezmoi-lien.txt")).unwrap();
    std::fs::write(data.join("lisezmoi.txt:origine"), b"flux secondaire").unwrap();
    v
}

fn check_clone(target: u32, expect_method: CopyMethod, report: &exec::CloneReport) {
    assert!(report.success, "{report:#?}");
    assert!(report.parts.iter().all(|p| p.ok && p.bytes_unreadable == 0 && p.error_count == 0), "{report:#?}");
    let t = disk(target);
    assert_eq!(t.style, "GPT");
    assert_eq!(t.partitions.iter().map(|p| p.part.kind).collect::<Vec<_>>(), vec![PartKind::Efi, PartKind::Msr, PartKind::Basic], "{t:#?}");
    assert_eq!((t.partitions[0].part.fs.as_str(), t.partitions[2].part.fs.as_str()), ("FAT32", "NTFS"));
    assert_eq!(t.partitions[2].part.label, "DONNEES");
    let efi = PathBuf::from(&t.partitions[0].vol_path);
    assert_eq!(std::fs::read(efi.join("EFI").join("Boot").join("bootx64.efi")).unwrap(), pattern(300_000, 3));
    let data = PathBuf::from(&t.partitions[2].vol_path);
    assert_eq!(std::fs::read(data.join("lisezmoi.txt")).unwrap(), b"client Dupont");
    assert_eq!(std::fs::read(data.join("Documents").join("gros.bin")).unwrap(), pattern(9 * 1024 * 1024 + 77, 9));
    assert_eq!(std::fs::read(data.join("Documents").join("Factures").join("2026.csv")).unwrap(), pattern(40_000, 5));
    assert_eq!(std::fs::read(data.join("Documents").join("lisezmoi-lien.txt")).unwrap(), b"client Dupont");
    assert_eq!(std::fs::read(data.join("lisezmoi.txt:origine")).unwrap(), b"flux secondaire");
    let ntfs = report.parts.iter().find(|p| p.source_number == t.partitions[2].part.number || p.label == "DONNEES").unwrap();
    assert_eq!(ntfs.method, match expect_method {
        CopyMethod::UsedClusters => "copie exacte des blocs occupés",
        _ => "copie fichier par fichier",
    });
    // Le système de fichiers occupe bien toute sa partition (étendu si la cible est plus grande).
    let (psize, vsize) = (t.partitions[2].part.size, t.partitions[2].vol_size);
    assert!(vsize + 2 * MIB >= psize, "système de fichiers non étendu : {vsize} sur {psize}");
    assert!(report.boot_ok.is_none(), "pas de Windows sur la source : aucun démarrage à reconstruire");
}

fn source_fingerprint(d: &DiskEntry) -> Vec<(u32, u64, u64, Option<u64>)> {
    d.partitions.iter().map(|p| (p.part.number, p.part.offset, p.part.size, p.part.used)).collect()
}

#[test]
#[ignore = "crée et efface des disques virtuels : Windows administrateur uniquement (CI)"]
fn e2e_clone_to_bigger_and_smaller_disks() {
    let dir = std::env::temp_dir().join(format!("nitrite-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = build_source(&dir);
    let src = disk(source.number);
    let before = source_fingerprint(&src);

    // 1. Vers un disque plus GRAND : copie exacte des blocs occupés, puis extension.
    let bigger = Vhd::create(&dir, "plus-grand", 900);
    let big = disk(bigger.number);
    assert!(big.target_refusal(&src).is_none());
    let p = plan::plan(&src.as_source(), big.size, big.sector_size).unwrap();
    assert_eq!(p.parts[2].method, CopyMethod::UsedClusters);
    assert!(p.parts[2].extend_after && p.parts[2].size > 700 * MIB);
    let report = exec::run_clone(&job(), &src, &big, &p);
    assert!(report.parts[2].verified.is_some_and(|(n, bad)| n > 0 && bad == 0), "{report:#?}");
    assert!(report.parts[2].bytes_copied < 200 * MIB, "seuls les blocs occupés sont copiés : {report:#?}");
    check_clone(bigger.number, CopyMethod::UsedClusters, &report);

    // 2. Vers un disque plus PETIT : la partition de données est réduite et recopiée fichier par fichier.
    let smaller = Vhd::create(&dir, "plus-petit", 260);
    let small = disk(smaller.number);
    let p = plan::plan(&src.as_source(), small.size, small.sector_size).unwrap();
    assert_eq!(p.parts[2].method, CopyMethod::Files);
    assert!(p.parts[2].size < 280 * MIB);
    let report = exec::run_clone(&job(), &src, &small, &p);
    check_clone(smaller.number, CopyMethod::Files, &report);
    let t = disk(smaller.number);
    let data = PathBuf::from(&t.partitions[2].vol_path);
    let (id1, n1) = super::files::tests::file_id(&data.join("lisezmoi.txt"));
    let (id2, n2) = super::files::tests::file_id(&data.join("Documents").join("lisezmoi-lien.txt"));
    assert_eq!((id1, n1, n2), (id2, 2, 2), "le lien physique est recréé, pas dupliqué");

    // 3. Disque trop petit : refusé par le plan, avant toute écriture.
    let tiny = Vhd::create(&dir, "trop-petit", 150);
    let e = plan::plan(&src.as_source(), disk(tiny.number).size, 512).unwrap_err();
    assert!(e.contains("trop petite"), "{e}");

    // 4. La source est strictement inchangée.
    let after = disk(source.number);
    assert_eq!(source_fingerprint(&after), before);
    let data = PathBuf::from(&after.partitions[2].vol_path);
    assert_eq!(std::fs::read(data.join("Documents").join("gros.bin")).unwrap(), pattern(9 * 1024 * 1024 + 77, 9));

    // 5. Garde-fou d'identité : si le disque cible n'est plus le même, rien n'est effacé.
    let mut impostor = disk(bigger.number);
    impostor.serial = "AUTRE-DISQUE".into();
    let p = plan::plan(&src.as_source(), impostor.size, impostor.sector_size).unwrap();
    let report = exec::run_clone(&job(), &src, &impostor, &p);
    assert!(!report.success && report.message.contains("Rien n'a été effacé"), "{report:#?}");
    let still = disk(bigger.number);
    assert_eq!(std::fs::read(PathBuf::from(&still.partitions[2].vol_path).join("lisezmoi.txt")).unwrap(), b"client Dupont");

    drop((tiny, smaller, bigger, source));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "crée un instantané du disque système : Windows administrateur uniquement (CI)"]
fn e2e_snapshot_of_the_running_system_is_readable_block_by_block() {
    let root = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\";
    let snap = Snapshot::create(&root).expect("instantané");
    let mut reader = VolReader::open(&snap.device).expect("ouverture de l'instantané");
    let (ranges, fs_size) = reader.ntfs_used_ranges().expect("carte d'allocation");
    // La lecture directe du disque et la réponse de Windows doivent coïncider exactement.
    let (from_windows, size_windows) = reader.ntfs_used_ranges_from_windows().expect("carte d'allocation (Windows)");
    assert_eq!(fs_size, size_windows);
    assert_eq!(ranges.len(), from_windows.len(), "nombre de plages occupées");
    assert!(ranges == from_windows, "la carte lue sur le disque diffère de celle de Windows");
    assert!(!ranges.is_empty() && fs_size > 1024 * MIB);
    assert!(ranges.windows(2).all(|w| w[0].0 + w[0].1 < w[1].0), "plages triées et disjointes");
    let used: u64 = ranges.iter().map(|r| r.1).sum();
    assert!(used > 512 * MIB && used <= fs_size, "{used} sur {fs_size}");
    let mut buf = super::raw::AlignedBuf::new(4096);
    reader.read_at(0, buf.as_mut()).expect("lecture du premier secteur");
    assert_eq!(&buf.as_mut()[3..11], b"NTFS    ");
    // Les fichiers de l'instantané sont lisibles par leur chemin.
    assert!(Path::new(&format!(r"{}\Windows\System32\config", snap.device)).exists());
    let id_listed = std::fs::read_to_string(crate::utils::paths::temp_dir().join("clone-instantanes.txt")).unwrap_or_default();
    assert!(!id_listed.trim().is_empty(), "l'instantané est noté pour être supprimé même après un plantage");
    drop(reader);
    drop(snap);
    let left = std::fs::read_to_string(crate::utils::paths::temp_dir().join("clone-instantanes.txt")).unwrap_or_default();
    assert!(left.trim().is_empty(), "instantané supprimé à la fin");
}

#[test]
#[ignore = "crée et efface un disque virtuel : Windows administrateur uniquement (CI)"]
fn e2e_undelete_finds_and_recovers_really_deleted_files() {
    use crate::system::undelete::{self, Chance};
    // Un disque virtuel accepte l'effacement des blocs à la suppression (TRIM),
    // comme un SSD : le contenu relu serait alors vide, cas que NiTriTe signale.
    // Pour vérifier la récupération du contenu lui-même, on se place dans le cas
    // d'un disque dur : TRIM coupé le temps de l'essai.
    struct TrimOff;
    impl Drop for TrimOff {
        fn drop(&mut self) {
            let _ = std::process::Command::new("fsutil").args(["behavior", "set", "DisableDeleteNotify", "0"]).output();
        }
    }
    let set = std::process::Command::new("fsutil").args(["behavior", "set", "DisableDeleteNotify", "1"]).output().expect("fsutil");
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stdout));
    let _trim = TrimOff;
    let dir = std::env::temp_dir().join(format!("nitrite-e2e-undelete-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let vhd = Vhd::create(&dir, "supprimes", 300);
    powershell(&format!(
        "$ErrorActionPreference='Stop'; $n={n}; Initialize-Disk -Number $n -PartitionStyle MBR; \
         $d=New-Partition -DiskNumber $n -UseMaximumSize; $null=$d | Format-Volume -FileSystem NTFS -NewFileSystemLabel 'ESSAI' -Confirm:$false -Force",
        n = vhd.number
    ));
    let d = disk(vhd.number);
    let vol = d.partitions[0].vol_path.clone();
    let root = PathBuf::from(&vol);
    std::fs::create_dir_all(root.join("Photos").join("Vacances")).unwrap();
    let mut photo = pattern(700_000, 4);
    photo[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    // Écriture forcée sur le disque : un fichier supprimé avant que Windows
    // ne l'ait réellement écrit n'a jamais existé sur le disque.
    for (path, data) in [(root.join("Photos").join("Vacances").join("plage été.jpg"), &photo[..]), (root.join("petit mot.txt"), &b"rendez-vous mardi"[..])] {
        use std::io::Write;
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(data).unwrap();
        f.sync_all().unwrap();
    }
    std::fs::write(root.join("a garder.txt"), b"toujours la").unwrap();
    // Suppression définitive (pas de corbeille), puis fermeture propre du volume.
    std::fs::remove_file(root.join("Photos").join("Vacances").join("plage été.jpg")).unwrap();
    std::fs::remove_file(root.join("petit mot.txt")).unwrap();
    let device = vol.trim_end_matches('\\').to_string();
    {
        // Le verrouillage force Windows à écrire la MFT sur le disque.
        let flush = VolReader::open(&device).unwrap();
        assert!(flush.lock(), "volume d'essai verrouillable");
    }
    let mut src = VolReader::open(&device).unwrap();
    let scan = undelete::scan(&mut src, 10_000, &|_, _| true, &mut |_, _| true).expect("lecture de la MFT");
    assert!(scan.records_total >= 16 && scan.records_read == scan.records_total, "{} / {}", scan.records_read, scan.records_total);
    let names: Vec<&str> = scan.files.iter().map(|f| f.name.as_str()).collect();
    assert!(!names.contains(&"a garder.txt"), "un fichier présent n'est jamais listé comme supprimé : {names:?}");
    let found = scan.files.iter().find(|f| f.name == "plage été.jpg").unwrap_or_else(|| panic!("photo supprimée introuvable : {names:?}"));
    assert_eq!((found.size, found.chance, found.folder.as_str(), found.folder_complete), (700_000, Chance::Good, "Photos\\Vacances", true));
    let mut out = Vec::new();
    let r = undelete::recover(&mut src, &scan.boot, &scan.mft_runs, found, &mut out, &mut |_| true).expect("récupération");
    assert!(!r.all_zero, "contenu vide alors que le TRIM est coupé");
    assert!(out == photo, "le contenu récupéré est identique à l'original, octet pour octet");
    assert_eq!(undelete::verdict(found, &r, &out[..32]).0, "ok");
    // Petit fichier rangé dans la MFT elle-même.
    let small = scan.files.iter().find(|f| f.name == "petit mot.txt").unwrap_or_else(|| panic!("petit fichier introuvable : {names:?}"));
    assert_eq!(small.chance, Chance::Excellent);
    let mut out = Vec::new();
    undelete::recover(&mut src, &scan.boot, &scan.mft_runs, small, &mut out, &mut |_| true).unwrap();
    assert_eq!(out, b"rendez-vous mardi");
    drop(src);
    drop(vhd);
    let _ = std::fs::remove_dir_all(&dir);
}
