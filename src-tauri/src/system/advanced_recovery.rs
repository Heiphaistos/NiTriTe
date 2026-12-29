use serde::Serialize;
use std::io::{Read, Seek, SeekFrom, Write};
use std::time::Instant;

#[cfg(target_os = "windows")]
use std::fs::OpenOptions;
#[cfg(target_os = "windows")]
use std::os::windows::fs::OpenOptionsExt;

const CHUNK: usize = 65_536; // 64 KB — taille standard secteur logique aligné

// ── Structs publiques ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct DiskImageResult {
    pub success: bool,
    pub message: String,
    pub output_path: String,
    /// Secteurs de 4 Ko illisibles après toutes les tentatives (à zéro dans l'image).
    pub bad_sectors: u32,
    pub bytes_copied: u64,
    pub speed_mbs: f64,
    /// L'utilisateur a arrêté l'opération avant la fin.
    pub cancelled: bool,
    /// Octets illisibles.
    pub bad_bytes: u64,
    /// Octets pas encore lus (arrêt avant la fin) : l'image peut être reprise.
    pub pending_bytes: u64,
    /// Part du disque réellement sauvée ; 100 seulement si tout a été lu.
    pub rescued_percent: f64,
    /// Carte des zones (format GNU ddrescue) ; vide si l'image est parfaite.
    pub map_path: String,
    /// Cette exécution a repris une image commencée plus tôt.
    pub resumed: bool,
    /// Premières zones illisibles (position, taille en octets).
    pub bad_regions: Vec<(u64, u64)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SurfaceBlock {
    pub index: u32,
    pub offset_gb: f64,
    pub speed_mbs: f64,
    pub status: String, // "ok" | "slow" | "bad"
}

#[derive(Debug, Clone, Serialize)]
pub struct SurfaceTestResult {
    pub drive: String,
    pub total_blocks: u32,
    /// Blocs réellement lus (inférieur au total si le test a été arrêté).
    pub tested_blocks: u32,
    pub bad_blocks: u32,
    pub slow_blocks: u32,
    pub blocks: Vec<SurfaceBlock>,
    /// Raison pour laquelle le test n'a pas pu se faire, vide sinon.
    pub error: String,
    /// Test arrêté avant la fin : les compteurs ne couvrent que la partie lue.
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeepMftFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified: String,
    pub extension: String,
    pub is_deleted: bool,
    pub source: String, // "recycle_bin" | "usn_journal" | "temp"
}

// ── Création d'image disque brute ──────────────────────────────────────────────

fn get_disk_size_ps(disk_index: u32) -> Option<u64> {
    let ps = format!(
        "try {{ (Get-Disk -Number {} -ErrorAction Stop).Size }} catch {{ 0 }}",
        disk_index
    );
    run_ps_opt(&ps)?.trim().parse::<u64>().ok().filter(|&v| v > 0)
}

/// Règles sur la cible d'une image disque (testables sans disque).
fn image_target_verdict(src_disk: u32, target_disk: u32, fs: &str, free: u64, total: u64) -> Result<(), String> {
    if src_disk == target_disk {
        return Err(format!(
            "Destination refusée : le fichier image serait écrit sur le disque {} lui-même. Choisissez un autre disque (disque USB externe par exemple).",
            src_disk
        ));
    }
    if fs.eq_ignore_ascii_case("FAT32") && total > 4_294_967_295 {
        return Err("Destination refusée : un volume FAT32 limite un fichier à 4 Go. Utilisez un volume NTFS ou exFAT.".into());
    }
    if free < total {
        return Err(format!(
            "Espace insuffisant sur la destination : {:.1} GB libres pour une image de {:.1} GB.",
            free as f64 / 1_073_741_824.0, total as f64 / 1_073_741_824.0
        ));
    }
    Ok(())
}

/// Vérifie disque, système de fichiers et espace libre de la destination.
/// Chemin réseau (sans lettre) : non vérifiable, accepté. Lettre présente
/// mais vérification impossible : refus (fail-closed).
fn check_image_target(disk_index: u32, output_path: &str, total: u64) -> Result<(), String> {
    let b = output_path.as_bytes();
    if b.len() < 2 || b[1] != b':' {
        return Ok(());
    }
    if !b[0].is_ascii_alphabetic() {
        return Err("Chemin de destination invalide.".into());
    }
    let letter = (b[0] as char).to_ascii_uppercase();
    let ps = format!(
        "try {{ $p = Get-Partition -DriveLetter '{letter}' -ErrorAction Stop; $v = Get-Volume -DriveLetter '{letter}' -ErrorAction Stop; \
         @{{ disk = [int]$p.DiskNumber; fs = [string]$v.FileSystem; free = [string]$v.SizeRemaining }} | ConvertTo-Json -Compress }} catch {{ '' }}"
    );
    let v: serde_json::Value = run_ps_opt(&ps)
        .and_then(|t| serde_json::from_str(t.trim()).ok())
        .ok_or_else(|| format!("Destination refusée : impossible de vérifier le lecteur {}: (admin requis).", letter))?;
    image_target_verdict(
        disk_index,
        v["disk"].as_u64().unwrap_or(u64::from(u32::MAX)) as u32,
        v["fs"].as_str().unwrap_or(""),
        v["free"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        total,
    )
}

/// Extensions acceptées pour un fichier image.
const IMAGE_EXTENSIONS: &[&str] = &["img", "dd", "raw", "bin"];

/// Le fichier image doit porter une extension d'image disque : le chemin
/// vient de l'interface, on n'écrase pas un document ou un exécutable.
fn check_image_file_name(output_path: &str) -> Result<(), String> {
    let ext = std::path::Path::new(output_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "Nom de fichier image refusé : l'extension doit être .{} (reçu « {} »).",
            IMAGE_EXTENSIONS.join(", ."), output_path
        ))
    }
}

pub fn create_disk_image(
    disk_index: u32,
    output_path: String,
    app: &tauri::AppHandle,
) -> DiskImageResult {
    let fail = |msg: &str| DiskImageResult {
        success: false,
        message: msg.to_string(),
        output_path: output_path.clone(),
        bad_sectors: 0,
        bytes_copied: 0,
        speed_mbs: 0.0,
        cancelled: false,
        bad_bytes: 0,
        pending_bytes: 0,
        rescued_percent: 0.0,
        map_path: String::new(),
        resumed: false,
        bad_regions: Vec::new(),
    };

    if let Err(msg) = check_image_file_name(&output_path) {
        return fail(&msg);
    }

    let total_bytes = match get_disk_size_ps(disk_index) {
        Some(s) => s,
        None => return fail("Taille disque introuvable — droits Administrateur requis."),
    };

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, total_bytes);
        return fail("Disponible sur Windows uniquement.");
    }

    #[cfg(target_os = "windows")]
    {
        use crate::system::disk_clone::raw::{BlockSink, BlockSource, Progress};
        use crate::system::rescue::{self, Map, Status};

        struct Source(std::fs::File);
        impl BlockSource for Source {
            fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
                self.0.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
                self.0.read_exact(buf).map_err(|e| e.to_string())
            }
        }
        struct Image(std::fs::File);
        impl BlockSink for Image {
            fn write_at(&mut self, offset: u64, buf: &[u8]) -> Result<(), String> {
                self.0.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
                self.0.write_all(buf).map_err(|e| e.to_string())
            }
        }
        struct JobProgress<'a>(&'a crate::system::jobs::JobHandle);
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

        let disk_path = format!(r"\\.\PhysicalDrive{}", disk_index);
        let src = match OpenOptions::new()
            .read(true)
            .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE
            .open(&disk_path)
        {
            Ok(f) => f,
            Err(e) => return fail(&format!("Ouverture disque {} impossible: {} (admin requis)", disk_path, e)),
        };

        // Reprise : une image commencée plus tôt, avec sa carte, pour ce même disque.
        let map_path = format!("{output_path}.carte");
        let previous = std::fs::read_to_string(&map_path).ok().and_then(|t| Map::parse(&t, total_bytes));
        let image_len = std::fs::metadata(&output_path).map(|m| m.len()).ok();
        let resumed = previous.is_some() && image_len == Some(total_bytes);
        let mut map = if resumed { previous.unwrap_or_else(|| Map::new(total_bytes)) } else { Map::new(total_bytes) };

        // Garde-fous avant d'écrire des centaines de Go (fail-closed) :
        // - image écrite SUR le disque qu'on image → le fichier grossit sur la
        //   source elle-même jusqu'à saturer le disque ;
        // - FAT32 plafonne un fichier à 4 Go ; espace libre insuffisant
        //   (en reprise, la place est déjà réservée par le fichier existant).
        if let Err(msg) = check_image_target(disk_index, &output_path, if resumed { 0 } else { total_bytes }) {
            return fail(&msg);
        }
        if let Some(parent) = std::path::Path::new(&output_path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let dst = match if resumed {
            OpenOptions::new().write(true).open(&output_path)
        } else {
            // La place est réservée d'emblée : une destination trop petite échoue ici, pas au bout de 3 h.
            std::fs::File::create(&output_path).and_then(|f| f.set_len(total_bytes).map(|_| f))
        } {
            Ok(f) => f,
            Err(e) => return fail(&format!("Création fichier image impossible: {}", e)),
        };

        let job = crate::system::jobs::start(
            app,
            "image",
            &format!("Image du disque {disk_index} vers {output_path}"),
            true,
        );
        job.set_total_bytes(total_bytes);
        let already = map.bytes(Status::Done);
        if resumed {
            job.set_bytes_done(already);
            job.set_message(format!("Reprise : {:.2} GB déjà sauvés", already as f64 / 1_073_741_824.0));
        } else {
            job.set_message("Lecture du disque…");
        }

        let save_map = |m: &Map| {
            let tmp = format!("{map_path}.tmp");
            if std::fs::write(&tmp, m.to_text()).is_ok() {
                let _ = std::fs::rename(&tmp, &map_path);
            }
        };
        save_map(&map);
        let (mut source, mut image) = (Source(src), Image(dst));
        let outcome = rescue::run(&mut source, &mut image, &mut map, &rescue::Options::default(), &mut JobProgress(&job), &mut |m, phase| {
            save_map(m);
            let bad = m.bytes(Status::Bad);
            job.set_message(if bad > 0 { format!("{phase} — {} Ko illisibles jusqu'ici", bad / 1024) } else { phase.to_string() });
        });
        let flush_err = image.0.sync_all().err().map(|e| e.to_string());
        drop(image);
        save_map(&map);

        let sum = rescue::summary(&map);
        // Durée active (pauses exclues) : c'est elle qui donne le débit réel.
        let elapsed = job.snapshot().elapsed_secs.max(1) as f64;
        let speed_mbs = ((sum.rescued_bytes.saturating_sub(already)) as f64 / 1_048_576.0) / elapsed;
        let perfect = sum.complete && sum.bad_bytes == 0;
        if perfect && flush_err.is_none() && outcome.is_ok() {
            // Rien à reprendre ni à signaler : la carte n'a plus d'utilité.
            let _ = std::fs::remove_file(&map_path);
        }
        let gb = |b: u64| b as f64 / 1_073_741_824.0;
        let result = |success: bool, cancelled: bool, message: String| {
            job.finish_with(success, message.clone());
            DiskImageResult {
                success,
                message,
                output_path: output_path.clone(),
                bad_sectors: sum.bad_bytes.div_ceil(4096) as u32,
                bytes_copied: sum.rescued_bytes,
                speed_mbs,
                cancelled,
                bad_bytes: sum.bad_bytes,
                pending_bytes: sum.pending_bytes,
                rescued_percent: sum.rescued_percent,
                map_path: if perfect { String::new() } else { map_path.clone() },
                resumed,
                bad_regions: sum.bad_regions.clone(),
            }
        };
        // Une écriture en échec (cible pleine, disque USB débranché) ne doit
        // jamais être présentée comme un succès.
        if let Some(e) = outcome.as_ref().err().cloned().or(flush_err) {
            return result(false, false, format!(
                "{e} — {:.2} GB sauvés jusque-là. L'image et sa carte sont conservées : corrigez la destination puis relancez avec le même fichier pour reprendre.",
                gb(sum.rescued_bytes)
            ));
        }
        if outcome.map(|o| o.cancelled).unwrap_or(false) || !sum.complete {
            return result(false, true, format!(
                "Arrêté à {:.2} % ({:.2} GB sauvés, {:.2} GB restent à lire). L'image et sa carte sont conservées : relancez avec le même fichier pour reprendre là où ça s'est arrêté. Cette image est INCOMPLÈTE.",
                sum.rescued_percent, gb(sum.rescued_bytes), gb(sum.pending_bytes)
            ));
        }
        if sum.bad_bytes > 0 {
            return result(true, false, format!(
                "{:.2} % du disque sauvé ({:.2} GB). {} zone(s) illisible(s) totalisant {} Ko, laissées à zéro dans l'image et listées dans la carte.",
                sum.rescued_percent, gb(sum.rescued_bytes), sum.bad_areas, sum.bad_bytes.div_ceil(1024)
            ));
        }
        result(true, false, format!("Image complète : {:.2} GB, aucune zone illisible ({:.1} MB/s).", gb(sum.rescued_bytes), speed_mbs))
    }
}

// ── Test de surface (lecture secteur par secteur) ──────────────────────────────

/// Seuil au-delà duquel la lecture d'un bloc de 64 Ko est comptée « lente ».
const SLOW_BLOCK_MS: u128 = 200;

pub fn surface_test_volume(
    drive_letter: String,
    app: &tauri::AppHandle,
) -> SurfaceTestResult {
    let clean = drive_letter.trim().trim_end_matches(':').to_uppercase();
    let refused = |drive: String, error: String| SurfaceTestResult {
        drive, total_blocks: 0, tested_blocks: 0, bad_blocks: 0, slow_blocks: 0,
        blocks: vec![], error, cancelled: false,
    };
    // Validation : exactement une lettre A-Z
    if clean.len() != 1 || !clean.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false) {
        return refused(clean, format!("Lecteur invalide : « {drive_letter} »."));
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        return refused(clean, "Disponible sur Windows uniquement.".into());
    }

    #[cfg(target_os = "windows")]
    {
        let vol_size_ps = format!(
            "try {{ (Get-Volume -DriveLetter '{}' -ErrorAction Stop).Size }} catch {{ 0 }}",
            clean
        );
        let total_bytes: u64 = run_ps_opt(&vol_size_ps)
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);

        if total_bytes == 0 {
            return refused(clean.clone(), format!("Taille du volume {clean}: introuvable (lecteur absent ou non monté)."));
        }

        let vol_path = format!(r"\\.\{}:", clean);
        let mut f = match OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x08000000) // FILE_FLAG_SEQUENTIAL_SCAN
            .open(&vol_path)
        {
            Ok(f) => f,
            Err(e) => return refused(clean.clone(), format!("Ouverture du volume {clean}: impossible ({e}) — droits administrateur requis.")),
        };

        let total_blocks = (total_bytes / CHUNK as u64) as u32;
        let max_sample_points: usize = 2000;
        let sample_every = std::cmp::max(1, total_blocks as usize / max_sample_points);

        // Lecture seule : rien n'est écrit sur le volume testé.
        let job = crate::system::jobs::start(app, "surface", &format!("Test de surface du volume {clean}:"), true);
        job.set_total_bytes(total_blocks as u64 * CHUNK as u64);
        job.set_message("Lecture de tous les blocs du volume…");

        let mut buf = vec![0u8; CHUNK];
        let mut bad_blocks: u32 = 0;
        let mut slow_blocks: u32 = 0;
        let mut blocks: Vec<SurfaceBlock> = Vec::with_capacity(max_sample_points);
        let mut tested: u32 = 0;
        let mut cancelled = false;

        for i in 0..total_blocks {
            if job.checkpoint().is_err() {
                cancelled = true;
                break;
            }
            let t0 = Instant::now();
            let status = match f.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    if t0.elapsed().as_millis() > SLOW_BLOCK_MS {
                        slow_blocks += 1;
                        "slow"
                    } else {
                        "ok"
                    }
                }
                Err(_) => {
                    bad_blocks += 1;
                    job.add_warning();
                    let next_pos = (i as u64 + 1) * CHUNK as u64;
                    let _ = f.seek(SeekFrom::Start(next_pos));
                    "bad"
                }
            };
            tested = i + 1;

            if (i as usize).is_multiple_of(sample_every) {
                // Durée en secondes à la microseconde : arrondir à la
                // milliseconde plafonnait le débit affiché à 62,5 MB/s.
                let secs = t0.elapsed().as_secs_f64().max(1e-6);
                blocks.push(SurfaceBlock {
                    index: i,
                    offset_gb: (i as f64 * CHUNK as f64) / 1_073_741_824.0,
                    // Un bloc illisible n'a pas de débit.
                    speed_mbs: if status == "bad" { 0.0 } else { (CHUNK as f64 / 1_048_576.0) / secs },
                    status: status.to_string(),
                });
            }
            job.set_bytes_done(tested as u64 * CHUNK as u64);
        }

        let message = format!(
            "{}{} bloc(s) lus sur {} — {} illisible(s), {} lent(s) (plus de {} ms).",
            if cancelled { "Test arrêté à la demande. " } else { "" },
            tested, total_blocks, bad_blocks, slow_blocks, SLOW_BLOCK_MS
        );
        job.finish_with(!cancelled, message);

        SurfaceTestResult {
            drive: clean,
            total_blocks,
            tested_blocks: tested,
            bad_blocks,
            slow_blocks,
            blocks,
            error: String::new(),
            cancelled,
        }
    }
}

// ── Scan MFT approfondi (USN Journal + Corbeille + Temp) ──────────────────────

pub fn deep_mft_scan_advanced(drive: String) -> Vec<DeepMftFile> {
    let clean = drive.trim_end_matches(':').to_uppercase();
    // Validation : exactement une lettre A-Z
    if clean.len() != 1 || !clean.chars().next().map(|c| c.is_ascii_uppercase()).unwrap_or(false) {
        return vec![];
    }
    let vol = format!("{}:", clean);

    let ps = format!(
        r#"
# Sortie UTF-8 : les noms de fichiers récupérés sont souvent accentués (FR
# « Téléchargements », « Résumé.docx »…) → sinon mojibake dans la liste.
$OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$result = @()
$vol = '{vol}'

# 1 — Corbeille Windows (tous profils utilisateurs)
try {{
    $bin = "$vol\`$Recycle.Bin"
    if (Test-Path $bin) {{
        Get-ChildItem -Path $bin -Recurse -Force -ErrorAction SilentlyContinue |
        Where-Object {{ -not $_.PSIsContainer }} |
        Select-Object -First 300 |
        ForEach-Object {{
            $result += @{{
                name = $_.Name
                path = $_.FullName
                size_bytes = $_.Length
                modified = $_.LastWriteTime.ToString('s')
                extension = $_.Extension.ToLower()
                is_deleted = $true
                source = 'recycle_bin'
            }}
        }}
    }}
}} catch {{}}

# 3 — Fichiers temporaires récupérables sur ce volume
try {{
    $temps = @("$vol\Windows\Temp")
    foreach ($t in $temps) {{
        if (Test-Path $t) {{
            Get-ChildItem -Path $t -Force -ErrorAction SilentlyContinue |
            Where-Object {{ -not $_.PSIsContainer -and $_.Length -gt 0 }} |
            Select-Object -First 50 |
            ForEach-Object {{
                $result += @{{
                    name = $_.Name
                    path = $_.FullName
                    size_bytes = $_.Length
                    modified = $_.LastWriteTime.ToString('s')
                    extension = $_.Extension.ToLower()
                    is_deleted = $false
                    source = 'temp'
                }}
            }}
        }}
    }}
}} catch {{}}

# 4 — Fichiers récents accédés mais supprimés (Recent folder)
try {{
    $recent = "$env:APPDATA\Microsoft\Windows\Recent"
    if (Test-Path $recent) {{
        Get-ChildItem -Path $recent -Force -ErrorAction SilentlyContinue |
        Where-Object {{ -not $_.PSIsContainer -and $_.Extension -eq '.lnk' }} |
        Select-Object -First 100 |
        ForEach-Object {{
            $sh = New-Object -ComObject WScript.Shell
            try {{
                $lnk = $sh.CreateShortcut($_.FullName)
                $target = $lnk.TargetPath
                # Uniquement les cibles du volume analysé, et réellement absentes.
                if ($target -and $target.StartsWith($vol, [System.StringComparison]::OrdinalIgnoreCase) -and -not (Test-Path -LiteralPath $target)) {{
                    $result += @{{
                        name = [System.IO.Path]::GetFileName($target)
                        path = $target
                        size_bytes = 0
                        modified = $_.LastWriteTime.ToString('s')
                        extension = [System.IO.Path]::GetExtension($target).ToLower()
                        is_deleted = $true
                        source = 'recent_lnk'
                    }}
                }}
            }} catch {{}}
        }}
    }}
}} catch {{}}

# Dédoublonnage par chemin. (Select-Object -Unique compare les tables de
# hachage par leur nom de type : il ne gardait qu'UN seul résultat.)
$seen = @{{}}
$result = @($result | Where-Object {{ if ($seen.ContainsKey($_.path)) {{ $false }} else {{ $seen[$_.path] = $true; $true }} }} | Select-Object -First 500)
if ($result.Count -eq 0) {{ Write-Output '[]' }}
elseif ($result.Count -eq 1) {{ Write-Output "[$($result | ConvertTo-Json -Compress -Depth 2)]" }}
else {{ $result | ConvertTo-Json -Compress -Depth 2 }}
"#,
        vol = vol
    );

    let mut files: Vec<DeepMftFile> = run_ps_opt(&ps)
        .and_then(|t| {
            let t = t.trim();
            if t.is_empty() || t == "[]" { return Some(vec![]); }
            let j = if t.starts_with('{') { format!("[{}]", t) } else { t.to_string() };
            serde_json::from_str::<Vec<serde_json::Value>>(&j).ok()
        })
        .map(|vals| vals.into_iter().map(|v| {
            DeepMftFile {
                name:       v["name"].as_str().unwrap_or("").to_string(),
                path:       v["path"].as_str().unwrap_or("").to_string(),
                size_bytes: v["size_bytes"].as_u64().unwrap_or(0),
                modified:   v["modified"].as_str().unwrap_or("").to_string(),
                extension:  v["extension"].as_str().unwrap_or("").to_string(),
                is_deleted: v["is_deleted"].as_bool().unwrap_or(false),
                source:     v["source"].as_str().unwrap_or("").to_string(),
            }
        }).collect())
        .unwrap_or_default();

    // Journal USN, lu directement : la date est celle de la suppression
    // enregistrée par NTFS et le chemin est le dossier d'origine réel.
    // (L'ancienne lecture passait par `fsutil usn readdata`, qui ne lit pas le
    // journal, et datait chaque entrée de l'heure du scan.)
    if let Some(letter) = clean.chars().next() {
        let scan = crate::system::data_recovery::usn::read_deleted(letter, 300);
        for (e, dir) in scan.entries {
            let path = if dir.is_empty() { format!("{letter}:") } else { format!("{}\\{}", dir.trim_end_matches('\\'), e.name) };
            let extension = std::path::Path::new(&e.name)
                .extension()
                .map(|x| format!(".{}", x.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            files.push(DeepMftFile {
                name: e.name,
                path,
                size_bytes: 0,
                modified: e.deleted_at,
                extension,
                is_deleted: true,
                source: "usn_journal".into(),
            });
        }
    }
    files
}

// ── Génération de rapport HTML professionnel ───────────────────────────────────

pub fn generate_recovery_report(
    title: String,
    files_json: String,
    output_path: String,
) -> Result<String, String> {
    // Un rapport vide produit par une liste illisible serait trompeur : on refuse.
    let files: Vec<serde_json::Value> = serde_json::from_str(&files_json)
        .map_err(|e| format!("Liste de fichiers illisible, rapport non généré : {e}"))?;
    let ext_ok = std::path::Path::new(&output_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
        .unwrap_or(false);
    if !ext_ok {
        return Err("Le rapport doit être enregistré avec l'extension .html.".into());
    }
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let total = files.len();
    let total_size: u64 = files.iter().filter_map(|f| f["size_bytes"].as_u64()).sum();
    let deleted_count = files.iter().filter(|f| f["is_deleted"].as_bool().unwrap_or(false)).count();

    let rows: String = files.iter().map(|f| {
        let name    = f["name"].as_str().unwrap_or("-");
        let path    = f["path"].as_str().unwrap_or("-");
        let size    = f["size_bytes"].as_u64().unwrap_or(0);
        let modif   = f["modified"].as_str().filter(|m| !m.is_empty()).unwrap_or("-");
        let ext     = f["extension"].as_str().unwrap_or("-");
        let source  = f["source"].as_str().unwrap_or("-");
        let deleted = if f["is_deleted"].as_bool().unwrap_or(false) {
            "<span class='badge-del'>Supprimé</span>"
        } else {
            "<span class='badge-ok'>Actif</span>"
        };
        format!(
            "<tr><td class='col-name'>{}</td><td class='col-path'>{}</td><td class='col-size'>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(name), esc(path), if size > 0 { fmt_size(size) } else { "inconnue".to_string() }, esc(modif), esc(ext), esc(source), deleted
        )
    }).collect();

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="fr">
<head>
<meta charset="UTF-8">
<title>{title}</title>
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  body {{ font-family: 'Segoe UI', Tahoma, sans-serif; background: #0d0d11; color: #e0e0e8; padding: 28px; line-height: 1.5; }}
  h1 {{ color: #f97316; font-size: 22px; border-bottom: 2px solid #f97316; padding-bottom: 10px; margin-bottom: 20px; }}
  .stats {{ display: flex; gap: 16px; flex-wrap: wrap; margin-bottom: 24px; }}
  .stat {{ background: #1a1a24; border: 1px solid #2e2e3a; border-radius: 8px; padding: 14px 22px; min-width: 140px; }}
  .stat .lbl {{ font-size: 10px; color: #888; text-transform: uppercase; letter-spacing: 1px; margin-bottom: 4px; }}
  .stat .val {{ font-size: 22px; font-weight: 700; color: #f97316; }}
  table {{ width: 100%; border-collapse: collapse; font-size: 12.5px; }}
  thead th {{ background: #1a1a24; color: #888; font-size: 10px; text-transform: uppercase; letter-spacing: 0.8px; padding: 10px 12px; text-align: left; border-bottom: 1px solid #2e2e3a; }}
  td {{ padding: 7px 12px; border-bottom: 1px solid #1e1e28; vertical-align: top; }}
  tr:hover td {{ background: #15151f; }}
  .col-name {{ font-weight: 600; color: #e0e0f0; max-width: 200px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
  .col-path {{ color: #777; font-size: 11px; max-width: 280px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
  .col-size {{ color: #a0a0c0; white-space: nowrap; }}
  .badge-del {{ background: rgba(239,68,68,0.15); color: #f87171; border: 1px solid rgba(239,68,68,0.3); border-radius: 4px; padding: 1px 7px; font-size: 10px; }}
  .badge-ok {{ background: rgba(34,197,94,0.15); color: #4ade80; border: 1px solid rgba(34,197,94,0.3); border-radius: 4px; padding: 1px 7px; font-size: 10px; }}
  .footer {{ margin-top: 28px; font-size: 11px; color: #444; text-align: center; border-top: 1px solid #1e1e28; padding-top: 12px; }}
</style>
</head>
<body>
<h1>🔍 {title}</h1>
<div class="stats">
  <div class="stat"><div class="lbl">Généré le</div><div class="val" style="font-size:13px;margin-top:2px">{now}</div></div>
  <div class="stat"><div class="lbl">Fichiers trouvés</div><div class="val">{total}</div></div>
  <div class="stat"><div class="lbl">Fichiers supprimés</div><div class="val" style="color:#f87171">{deleted_count}</div></div>
  <div class="stat"><div class="lbl">Taille totale</div><div class="val" style="font-size:15px;margin-top:4px">{total_size_fmt}</div></div>
</div>
<table>
<thead>
  <tr><th>Nom</th><th>Chemin</th><th>Taille</th><th>Date</th><th>Extension</th><th>Source</th><th>Statut</th></tr>
</thead>
<tbody>{rows}</tbody>
</table>
<div class="footer">Rapport généré par <strong>NiTriTe v{version}</strong> — Outil de récupération et diagnostic professionnel</div>
</body>
</html>"#,
        title           = esc(&title),
        now             = now,
        total           = total,
        deleted_count   = deleted_count,
        total_size_fmt  = fmt_size(total_size),
        rows            = rows,
        version         = env!("CARGO_PKG_VERSION"),
    );

    std::fs::write(&output_path, html.as_bytes())
        .map_err(|e| format!("Écriture rapport: {}", e))?;

    Ok(output_path)
}

// ── Helpers internes ───────────────────────────────────────────────────────────

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
     .replace('<', "&lt;")
     .replace('>', "&gt;")
     .replace('"', "&quot;")
}

fn fmt_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1_073_741_824 => format!("{:.1} GB", b as f64 / 1_073_741_824.0),
        b if b >= 1_048_576     => format!("{:.1} MB", b as f64 / 1_048_576.0),
        b if b >= 1_024         => format!("{:.1} KB", b as f64 / 1_024.0),
        b => format!("{} B", b),
    }
}

/// PowerShell avec délai maximal (15 min : le scan MFT profond d'un gros
/// volume est long, mais un Get-Disk figé sur un disque mourant ne doit plus
/// bloquer le thread indéfiniment). Sortie décodée UTF-8 puis OEM FR.
fn run_ps_opt(script: &str) -> Option<String> {
    crate::maintenance::commands::execute_system_command(
        "powershell", &["-NoProfile", "-NonInteractive", "-Command", script], 900,
    ).ok().map(|o| o.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_target_rules() {
        const TB2: u64 = 2_000_398_934_016;
        assert!(image_target_verdict(1, 1, "NTFS", u64::MAX, TB2).is_err(), "même disque refusé");
        assert!(image_target_verdict(1, 2, "FAT32", u64::MAX, TB2).is_err(), "FAT32 > 4 Go refusé");
        assert!(image_target_verdict(1, 2, "NTFS", TB2 - 1, TB2).is_err(), "espace insuffisant");
        assert!(image_target_verdict(1, 2, "exFAT", TB2, TB2).is_ok());
        assert!(check_image_target(0, r"\\nas\images\disk.img", TB2).is_ok(), "chemin réseau non vérifiable");
        assert!(check_image_target(0, "1:\\x.img", TB2).is_err());
    }

    #[test]
    fn image_file_name_rules() {
        assert!(check_image_file_name(r"E:\Images\disque1.img").is_ok());
        assert!(check_image_file_name(r"E:\x.DD").is_ok());
        assert!(check_image_file_name(r"E:\Documents\compta.xlsx").is_err());
        assert!(check_image_file_name(r"C:\Windows\System32\ntoskrnl.exe").is_err());
        assert!(check_image_file_name(r"E:\sansextension").is_err());
    }

    #[test]
    fn report_refuses_bad_input_and_bad_extension() {
        assert!(generate_recovery_report("t".into(), "pas du json".into(), "x.html".into()).is_err());
        assert!(generate_recovery_report("t".into(), "[]".into(), "x.exe".into()).is_err());
    }

    // ── esc ───────────────────────────────────────────────────────────────────

    #[test]
    fn esc_replaces_html_entities() {
        assert_eq!(esc("<b>"), "&lt;b&gt;");
        assert_eq!(esc("a & b"), "a &amp; b");
        assert_eq!(esc("\"quoted\""), "&quot;quoted&quot;");
    }

    #[test]
    fn esc_plain_text_unchanged() {
        assert_eq!(esc("hello world"), "hello world");
    }

    #[test]
    fn esc_empty_string() {
        assert_eq!(esc(""), "");
    }

    #[test]
    fn esc_xss_payload_sanitized() {
        let out = esc("<script>alert(\"xss\")</script>");
        assert!(!out.contains('<'));
        assert!(!out.contains('>'));
        assert!(!out.contains('"'));
        assert!(out.contains("&lt;script&gt;"));
    }

    // ── fmt_size ──────────────────────────────────────────────────────────────

    #[test]
    fn fmt_size_gb_boundary() {
        assert_eq!(fmt_size(1_073_741_824), "1.0 GB");
        assert_eq!(fmt_size(2_147_483_648), "2.0 GB");
    }

    #[test]
    fn fmt_size_mb_boundary() {
        assert_eq!(fmt_size(1_048_576), "1.0 MB");
        assert_eq!(fmt_size(5_242_880), "5.0 MB");
    }

    #[test]
    fn fmt_size_kb_boundary() {
        assert_eq!(fmt_size(1_024), "1.0 KB");
        assert_eq!(fmt_size(2_048), "2.0 KB");
    }

    #[test]
    fn fmt_size_bytes_below_kb() {
        assert_eq!(fmt_size(0), "0 B");
        assert_eq!(fmt_size(512), "512 B");
        assert_eq!(fmt_size(1_023), "1023 B");
    }
}
