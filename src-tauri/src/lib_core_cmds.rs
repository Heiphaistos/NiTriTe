
// === Commandes Systeme ===

/// get_system_info — résultat caché 30s côté Rust (évite WMI répété)
/// Le cache stocke la valeur JSON brute et la renvoie directement au frontend.
#[tauri::command]
async fn get_system_info(state: tauri::State<'_, AppState>) -> Result<serde_json::Value, NiTriTeError> {
    const KEY: &str = "get_system_info";
    const TTL: u64 = 30;
    // Vérification cache
    {
        let cache = state.wmi_cache.lock().await;
        if let Some(entry) = cache.get(KEY) {
            if entry.is_fresh(TTL) {
                return Ok(entry.data.clone());
            }
        }
    }
    // Cache miss — WMI query avec timeout anti-freeze
    let result = wmi_timeout(info::collect_system_info).await?;
    let json = serde_json::to_value(&result)
        .map_err(|e| NiTriTeError::System(e.to_string()))?;
    // Mise en cache
    {
        let mut cache = state.wmi_cache.lock().await;
        cache.insert(KEY.to_string(), CacheEntry {
            data: json.clone(),
            acquired_at: std::time::Instant::now(),
        });
    }
    Ok(json)
}

/// Comment cette copie a-t-elle ete posee : `"installee"` (installeur NSIS) ou
/// `"portable"` ?
///
/// Les deux se mettent a jour, mais pas par le meme chemin : l'installee passe
/// par le plugin officiel de Tauri, la portable par `updater_portable` qui
/// remplace l'executable sur place. Le temoin est `uninstall.exe`, ecrit par
/// NSIS et par lui seul -- `Drivers\` et `logiciel\` ne peuvent plus servir de
/// temoin depuis que les DEUX versions embarquent le contenu complet.
#[tauri::command]
fn est_installee() -> bool {
    crate::updater_portable::est_installee()
}

#[tauri::command]
async fn get_platform_info() -> Result<PlatformInfo, NiTriTeError> {
    tokio::task::spawn_blocking(PlatformInfo::detect)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))
}

// === Monitoring ===

#[tauri::command]
async fn start_monitoring(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    interval_scale: Option<f64>,
) -> Result<(), NiTriTeError> {
    let (interval, process_count) = {
        let config = state.config.lock().await;
        (config.monitor_interval_ms, config.process_count)
    };
    // Profil de performance « leger »/« equilibre » : l'interface demande un
    // echantillonnage moins frequent (x1.5 / x2) sur les petites configurations.
    let scale = interval_scale.filter(|s| s.is_finite()).unwrap_or(1.0).clamp(1.0, 4.0);
    let interval = (interval as f64 * scale) as u64;
    let running = state.monitor_running.clone();
    system::monitor::start_monitoring(window, running, interval, process_count);
    Ok(())
}

#[tauri::command]
async fn stop_monitoring(state: tauri::State<'_, AppState>) -> Result<(), NiTriTeError> {
    state.monitor_running.store(false, Ordering::SeqCst);
    Ok(())
}

// === Reseau ===

#[tauri::command]
async fn get_network_overview() -> Result<system::network::NetworkOverview, NiTriTeError> {
    tokio::task::spawn_blocking(system::network::get_network_overview)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn get_connections() -> Result<Vec<system::network::ConnectionInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(system::network::get_connections)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn ping_host(host: String) -> Result<system::network::PingResult, NiTriTeError> {
    tokio::task::spawn_blocking(move || system::network::ping_host(&host))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Installer ===

#[tauri::command]
async fn get_apps() -> Result<Vec<installer::manager::AppEntry>, NiTriTeError> {
    Ok(installer::manager::get_default_apps())
}

#[tauri::command]
async fn get_tools() -> Result<Vec<installer::manager::ToolEntry>, NiTriTeError> {
    Ok(installer::manager::get_tools())
}

/// Reconstruit l'AppEntry complet (winget_id + choco_id + url) depuis le
/// catalogue via app_id, avec repli synthetique si absent — pour que la
/// chaine de fallback (winget -> chocolatey -> scoop -> telechargement
/// direct) ait toutes les methodes disponibles, pas seulement winget.
fn resolve_app_entry(app_id: &Option<String>, winget_id: &Option<String>) -> installer::manager::AppEntry {
    let entry = app_id.as_ref().and_then(|aid| {
        installer::manager::get_default_apps().into_iter().find(|a| &a.id == aid)
    });
    entry.unwrap_or_else(|| installer::manager::AppEntry {
        id: app_id.clone().unwrap_or_default(),
        name: app_id.clone().unwrap_or_default(),
        description: String::new(),
        category: String::new(),
        winget_id: winget_id.clone().filter(|w| !w.is_empty()),
        choco_id: None,
        url: None,
        icon: String::new(),
    })
}

#[tauri::command]
async fn install_app(app_id: Option<String>, winget_id: Option<String>, window: tauri::Window) -> Result<installer::winget::InstallResult, NiTriTeError> {
    let entry = resolve_app_entry(&app_id, &winget_id);
    tokio::task::spawn_blocking(move || installer::smart_install::install_app_smart(&entry, &window))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn uninstall_app(app_id: Option<String>, winget_id: Option<String>) -> Result<installer::winget::InstallResult, NiTriTeError> {
    let entry = resolve_app_entry(&app_id, &winget_id);
    tokio::task::spawn_blocking(move || installer::smart_install::uninstall_app_smart(&entry))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

/// Ids du catalogue deja installes sur ce poste (registre + winget export).
/// Appele une fois a l'ouverture de Master Install : permet d'afficher
/// « Installe » et le bouton de desinstallation sans avoir a reinstaller
/// l'app dans la session.
#[tauri::command]
async fn detect_installed_catalog_apps() -> Result<Vec<String>, NiTriTeError> {
    tokio::task::spawn_blocking(|| {
        let apps = installer::manager::get_default_apps();
        installer::smart_install::detect_installed(&apps)
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))
}

#[tauri::command]
async fn check_winget() -> Result<bool, NiTriTeError> {
    Ok(installer::winget::check_winget())
}

#[tauri::command]
async fn list_upgradable() -> Result<Vec<installer::winget::WingetPackage>, NiTriTeError> {
    tokio::task::spawn_blocking(installer::winget::list_upgradable)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn upgrade_all(excluded_ids: Option<Vec<String>>, window: tauri::Window) -> Result<(), NiTriTeError> {
    let excluded = excluded_ids.unwrap_or_default();
    tokio::task::spawn_blocking(move || installer::winget::upgrade_all(excluded, &window))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Terminal multi-shell ===

#[tauri::command]
async fn detect_shells() -> Result<Vec<maintenance::terminal::ShellInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::terminal::detect_shells)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))
}

/// Commandes « rapides » de TerminalPage.vue (QUICK_COMMANDS), en lecture
/// seule : elles s'exécutent sans confirmation. Toute autre chaîne passe par
/// une boîte de dialogue NATIVE (hors WebView, donc impossible à valider depuis
/// un script injecté) qui affiche la commande exacte avant de la lancer avec les
/// droits administrateur de l'application.
const TERMINAL_READONLY_COMMANDS: &[&str] = &[
    "ipconfig /all",
    "ping -n 4 8.8.8.8",
    "tasklist /fo table",
    r#"powershell -NoProfile -Command "Get-CimInstance Win32_LogicalDisk | Format-Table DeviceID,FreeSpace,Size""#,
    r#"powershell -NoProfile -Command "Get-CimInstance -Namespace root/wmi MSAcpi_ThermalZoneTemperature | Format-Table InstanceName,CurrentTemperature""#,
    "net statistics workstation | findstr /i statistics",
    "netstat -ano | findstr LISTENING",
    "set",
    "sc query type= all state= running",
    "wevtutil qe System /c:5 /rd:true /f:text",
];

fn terminal_needs_confirmation(command: &str) -> bool {
    !TERMINAL_READONLY_COMMANDS.contains(&command.trim())
}

/// Terminal voulu par l'utilisateur (page Terminal : il tape ses propres
/// commandes), donc pas réductible à une liste blanche. Garde-fou : toute
/// commande hors de la liste ci-dessus exige une confirmation native.
#[tauri::command]
async fn run_in_shell(app: tauri::AppHandle, shell_id: String, command: String) -> Result<maintenance::terminal::ShellResult, NiTriTeError> {
    // Sécurité : longueur maximale de la commande pour éviter les abus
    if command.len() > 8192 {
        return Err(NiTriTeError::System("Commande trop longue (max 8192 caractères)".into()));
    }
    // Sécurité : bloquer les caractères nuls qui peuvent tronquer les arguments
    if command.contains('\0') {
        return Err(NiTriTeError::System("Commande contient des caractères nuls invalides".into()));
    }
    tokio::task::spawn_blocking(move || {
        if terminal_needs_confirmation(&command) {
            use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
            let apercu: String = command.chars().take(800).collect();
            let ok = app
                .dialog()
                .message(format!(
                    "Exécuter cette commande avec les droits administrateur ({shell_id}) ?\n\n{apercu}"
                ))
                .title("NiTriTe — confirmation du terminal")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("Exécuter".into(), "Annuler".into()))
                .blocking_show();
            if !ok {
                return Err(NiTriTeError::CommandDenied("Commande annulée par l'utilisateur".into()));
            }
        }
        maintenance::terminal::run_in_shell(&shell_id, &command, 120)
    })
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Browser Cleanup ===

#[tauri::command]
async fn get_browser_cache_sizes() -> Result<Vec<maintenance::browser_cleanup::BrowserCacheInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::browser_cleanup::get_browser_cache_sizes)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))
}

#[tauri::command]
async fn clean_browser_cache(browser_ids: Vec<String>) -> Result<Vec<maintenance::browser_cleanup::CleanupResult>, NiTriTeError> {
    tokio::task::spawn_blocking(move || maintenance::browser_cleanup::clean_browser_cache(browser_ids))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Event Logs ===

#[tauri::command]
async fn get_event_logs(log_name: String, count: u32) -> Result<Vec<system::eventlog::EventLogEntry>, NiTriTeError> {
    tokio::task::spawn_blocking(move || system::eventlog::get_event_logs(&log_name, count))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Drivers Recommandes ===

#[tauri::command]
async fn get_recommended_drivers() -> Result<Vec<system::drivers::DriverStatus>, NiTriTeError> {
    tokio::task::spawn_blocking(system::drivers::get_recommended_drivers)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Scripts File Management ===

#[tauri::command]
async fn list_script_files(dir: String) -> Result<Vec<scripts::executor::ScriptFileInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(move || scripts::executor::list_script_files(&dir))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn read_script_file(path: String) -> Result<String, NiTriTeError> {
    tokio::task::spawn_blocking(move || scripts::executor::read_script_file(&path))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn save_script_file(path: String, content: String) -> Result<(), NiTriTeError> {
    tokio::task::spawn_blocking(move || scripts::executor::save_script_file(&path, &content))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Reports ===

#[tauri::command]
async fn list_reports() -> Result<Vec<ReportInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(|| {
        let backup_dir = utils::paths::backups_dir();
        let mut reports = Vec::new();

        if backup_dir.exists() {
            for entry in std::fs::read_dir(&backup_dir).map_err(NiTriTeError::Io)? {
                let entry = entry.map_err(NiTriTeError::Io)?;
                let meta = entry.metadata().map_err(NiTriTeError::Io)?;
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".json") || name.ends_with(".txt") {
                    let modified_secs = meta.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let created = chrono::DateTime::from_timestamp(modified_secs as i64, 0)
                        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "Inconnu".to_string());
                    reports.push(ReportInfo {
                        name,
                        path: entry.path().to_string_lossy().to_string(),
                        size_bytes: meta.len(),
                        created,
                    });
                }
            }
        }

        reports.sort_by(|a, b| b.created.cmp(&a.created));
        Ok(reports)
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?
}

// === Maintenance ===

#[tauri::command]
async fn empty_recycle_bin() -> Result<maintenance::cleanup::CleanupResult, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::cleanup::empty_recycle_bin)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn clean_temp_files() -> Result<maintenance::cleanup::CleanupResult, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::cleanup::clean_temp_files)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn run_disk_cleanup() -> Result<maintenance::cleanup::CleanupResult, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::cleanup::run_disk_cleanup)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn get_startup_programs() -> Result<Vec<maintenance::cleanup::StartupEntry>, NiTriTeError> {
    tokio::task::spawn_blocking(maintenance::cleanup::get_startup_programs)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn run_system_command(cmd: String, args: Vec<String>, timeout_secs: Option<u64>) -> Result<maintenance::commands::CommandResult, NiTriTeError> {
    validate_ui_command(&cmd, &args)?;
    // 60 s par défaut ; les opérations longues (scan Defender : plusieurs
    // minutes à plusieurs heures) passent `timeoutSecs`, sinon elles étaient
    // tuées à 60 s et signalées en erreur. Borné à 12 h, jamais illimité.
    let timeout = timeout_secs.unwrap_or(60).clamp(1, 12 * 3600);
    tokio::task::spawn_blocking(move || {
        let args_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        maintenance::commands::execute_system_command(&cmd, &args_refs, timeout)
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?
}

/// Validation pour les commandes UI/système (plus permissive que is_safe() qui cible l'IA).
/// Bloque les opérations destructives, détecte l'injection shell sur les args passés à cmd.exe.
fn validate_ui_command(cmd: &str, args: &[String]) -> Result<(), NiTriTeError> {
    let cmd_lower = cmd.to_lowercase();
    let cmd_base = std::path::Path::new(&cmd_lower)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&cmd_lower)
        .to_string();

    // Commandes vraiment destructives — jamais autorisées
    const BLOCKED: &[&str] = &[
        "format", "fdisk", "dd", "mkfs", "deltree",
        "cipher /w", "sdelete",
    ];
    if BLOCKED.iter().any(|b| cmd_base == *b) {
        return Err(NiTriTeError::CommandDenied(format!("Commande interdite: {}", cmd)));
    }

    // Quand cmd.exe shell-exécute des args, vérifier l'injection
    if cmd_base == "cmd" {
        let shell_args: String = args.iter()
            .skip_while(|a| a.to_lowercase() == "/c" || a.to_lowercase() == "/k")
            .cloned().collect::<Vec<_>>().join(" ");
        let dangerous_patterns = [
            "rm -rf", "del /f /s", "format ", "rmdir /s /q",
            "rd /s /q", "> nul", "reg delete", "bcdedit",
        ];
        let shell_lower = shell_args.to_lowercase();
        for pat in dangerous_patterns {
            if shell_lower.contains(pat) {
                return Err(NiTriTeError::CommandDenied(
                    format!("Argument cmd.exe potentiellement destructif: {}", pat)
                ));
            }
        }
    }

    // PowerShell — bloquer opérations matérielles destructives
    if cmd_base == "powershell" || cmd_base == "pwsh" {
        let ps_args: String = args.iter().cloned().collect::<Vec<_>>().join(" ");
        let ps_lower = ps_args.to_lowercase();
        let dangerous_ps = [
            "format-volume", "clear-disk", "initialize-disk",
            "stop-computer", "restart-computer",
        ];
        for pat in &dangerous_ps {
            if ps_lower.contains(pat) {
                return Err(NiTriTeError::CommandDenied(
                    format!("Argument PowerShell destructif bloqué: {}", pat)
                ));
            }
        }
    }

    Ok(())
}

#[tauri::command]
async fn disable_startup_program(name: String, location: String) -> Result<maintenance::cleanup::CleanupResult, NiTriTeError> {
    tokio::task::spawn_blocking(move || maintenance::cleanup::disable_startup_program(&name, &location))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

/// `%TEMP%` est un dossier PARTAGÉ par toutes les applications de la machine
/// (pas propre à NiTriTe) — le nettoyage de sortie n'y supprime QUE ce qui
/// porte le nom de l'app elle-même. Le mot générique "tauri" matchait aussi
/// les artefacts temp d'autres applications Tauri installées sur la même
/// machine, un risque de suppression collatérale de données appartenant à
/// une application tierce (plusieurs autres apps de ce parc sont elles aussi
/// construites avec Tauri).
fn is_own_temp_entry(name: &str) -> bool {
    name.contains("nitrite")
}

// === Nettoyage sortie ===

#[tauri::command]
async fn cleanup_on_exit(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), NiTriTeError> {
    // 0. Aucun processus enfant ne survit : llama-server gardait le modele
    //    (plusieurs Go) en memoire apres la fermeture.
    ai::llamacpp::stop_server(&state.llamacpp_process).await;

    tokio::task::spawn_blocking(move || {
        // 0 bis. Opérations suivies arrêtées, puis tout outil sans fenêtre
        //    (PowerShell, robocopy, dism…) encore attaché à NiTriTe est tué
        //    avec sa descendance : rien ne continue à tourner, invisible, sur
        //    le PC du client une fois la fenêtre fermée.
        let stopped = system::jobs::cancel_all();
        if stopped > 0 {
            std::thread::sleep(std::time::Duration::from_millis(800));
        }
        let killed = system::jobs::kill_hidden_children();
        if stopped + killed > 0 {
            tracing::info!("fermeture : {stopped} opération(s) arrêtée(s), {killed} processus auxiliaire(s) tué(s)");
        }

        // 1. Logs applicatif (.logs/ a cote de l'exe, la ou logging.rs ecrit).
        //    Surtout pas `current_dir()` : lance depuis un terminal ouvert dans
        //    un autre projet, NiTriTe effacait le `.logs` de CE projet.
        let logs_candidates = [
            Some(crate::utils::paths::app_root_dir().join(".logs")),
            std::env::var("APPDATA").ok().map(|a| std::path::PathBuf::from(a).join("com.nitrite.tool").join("logs")),
        ];
        for candidate in logs_candidates.iter().flatten() {
            if candidate.exists() {
                let _ = std::fs::remove_dir_all(candidate);
            }
        }

        // 2. Fichiers temp Tauri dans %LOCALAPPDATA%\com.nitrite.tool\EBWebView\...
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let tauri_cache = std::path::PathBuf::from(&local).join("com.nitrite.tool");
            for sub in &["EBWebView", "logs", "temp"] {
                let p = tauri_cache.join(sub);
                if p.exists() { let _ = std::fs::remove_dir_all(&p); }
            }
        }

        // 3. Dossier temp interne de l'app (rapports, fichiers temporaires)
        let app_temp = crate::utils::paths::temp_dir();
        if app_temp.exists() { let _ = std::fs::remove_dir_all(&app_temp); }

        // 5. Fichiers temp Windows portant "nitrite" dans le nom
        if let Ok(temp) = std::env::var("TEMP") {
            if let Ok(entries) = std::fs::read_dir(&temp) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if is_own_temp_entry(&name) {
                        if entry.path().is_dir() {
                            let _ = std::fs::remove_dir_all(entry.path());
                        } else {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                }
            }
        }

        // 6. Mode zero-trace : les donnees WebView2 (EBWebView dans
        //    %LOCALAPPDATA%\com.nitrite.tool) sont VERROUILLEES tant que la
        //    fenetre est ouverte — impossible de les supprimer depuis le
        //    processus en cours (c'est le defaut qui laissait une trace et
        //    risquait de corrompre le profil). On delegue donc leur suppression
        //    a un nettoyeur DETACHE qui attend la fin de nitrite.exe puis efface.
        if crate::utils::config::AppConfig::load().zero_trace {
            spawn_detached_trace_cleaner();
        }
    })
    .await
    .map_err(|e| NiTriTeError::System(e.to_string()))?;

    // Forcer la fermeture après nettoyage
    app.exit(0);
    Ok(())
}

/// Lance un script de nettoyage DETACHE (hors de l'arbre de processus de NiTriTe,
/// donc il survit a la fermeture) qui attend la disparition de nitrite.exe puis
/// efface les traces laissees sur le PC du client : donnees WebView2, dossiers
/// %LOCALAPPDATA%/%APPDATA%\com.nitrite.tool, et se supprime lui-meme.
/// Ne touche PAS aux livrables volontaires (sauvegardes, telechargements).
#[cfg(target_os = "windows")]
fn spawn_detached_trace_cleaner() {
    use std::os::windows::process::CommandExt;
    // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW : aucune
    // console, groupe de processus independant -> ne meurt pas avec l'app.
    const DETACHED: u32 = 0x0000_0008 | 0x0000_0200 | 0x0800_0000;

    let pid = std::process::id();
    // Nom de script unique pour ne pas collisionner entre deux instances.
    let script = std::env::temp_dir().join(format!("nitrite_cleanup_{pid}.cmd"));
    // %~f0 = le script lui-meme (auto-suppression finale). On attend la fin du
    // PID exact (pas juste le nom) pour ne pas effacer sous une 2e instance.
    let body = format!(
        "@echo off\r\n\
         :wait\r\n\
         tasklist /FI \"PID eq {pid}\" | find \"{pid}\" >nul && (ping -n 2 127.0.0.1 >nul & goto wait)\r\n\
         rmdir /s /q \"%LOCALAPPDATA%\\com.nitrite.tool\" 2>nul\r\n\
         rmdir /s /q \"%APPDATA%\\com.nitrite.tool\" 2>nul\r\n\
         rmdir /s /q \"%LOCALAPPDATA%\\Nitrite\" 2>nul\r\n\
         del /f /q \"%TEMP%\\nitrite*\" 2>nul\r\n\
         for /d %%D in (\"%TEMP%\\nitrite*\") do rmdir /s /q \"%%D\" 2>nul\r\n\
         for /d %%D in (\"%ProgramData%\\NiTriTe-*\") do rmdir /s /q \"%%D\" 2>nul\r\n\
         del \"%~f0\" 2>nul\r\n"
    );
    if std::fs::write(&script, body).is_err() {
        return;
    }
    let _ = std::process::Command::new("cmd")
        .args(["/c", &script.to_string_lossy()])
        .creation_flags(DETACHED)
        .spawn();
}

#[cfg(not(target_os = "windows"))]
fn spawn_detached_trace_cleaner() {}

// === Backup ===

#[tauri::command]
async fn create_backup(items: Vec<String>, format: String, custom_path: Option<String>) -> Result<backup::collector::BackupManifest, NiTriTeError> {
    tokio::task::spawn_blocking(move || backup::collector::create_backup(items, format, custom_path))
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[tauri::command]
async fn list_backups() -> Result<Vec<backup::collector::BackupEntryInfo>, NiTriTeError> {
    tokio::task::spawn_blocking(backup::collector::list_backups)
        .await
        .map_err(|e| NiTriTeError::System(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_asks_confirmation_for_anything_but_the_readonly_quick_commands() {
        assert!(!terminal_needs_confirmation("ipconfig /all"));
        assert!(!terminal_needs_confirmation(
            r#"powershell -NoProfile -Command "Get-CimInstance -Namespace root/wmi MSAcpi_ThermalZoneTemperature | Format-Table InstanceName,CurrentTemperature""#
        ));
        assert!(terminal_needs_confirmation("wmic logicaldisk get caption,freespace,size"));
        assert!(terminal_needs_confirmation("ipconfig /all & del /q C:\\x"));
        assert!(terminal_needs_confirmation("powershell -EncodedCommand AAAA"));
        assert!(terminal_needs_confirmation(""));
    }

    #[test]
    fn blocked_commands_are_rejected() {
        assert!(validate_ui_command("format", &[]).is_err());
        assert!(validate_ui_command("fdisk", &[]).is_err());
        assert!(validate_ui_command("deltree", &[]).is_err());
        assert!(validate_ui_command("sdelete", &[]).is_err());
    }

    #[test]
    fn safe_commands_are_allowed() {
        assert!(validate_ui_command("ipconfig", &[]).is_ok());
        assert!(validate_ui_command("netstat", &["-an".to_string()]).is_ok());
        assert!(validate_ui_command("sfc", &["/scannow".to_string()]).is_ok());
    }

    #[test]
    fn cmd_with_destructive_arg_blocked() {
        let args = vec!["/c".to_string(), "del /f /s C:\\important".to_string()];
        assert!(validate_ui_command("cmd", &args).is_err());
        let args2 = vec!["/c".to_string(), "rmdir /s /q C:\\data".to_string()];
        assert!(validate_ui_command("cmd", &args2).is_err());
        let args3 = vec!["/c".to_string(), "reg delete HKLM\\SOFTWARE".to_string()];
        assert!(validate_ui_command("cmd", &args3).is_err());
    }

    #[test]
    fn cmd_with_safe_arg_allowed() {
        let args = vec!["/c".to_string(), "ipconfig /all".to_string()];
        assert!(validate_ui_command("cmd", &args).is_ok());
    }

    #[test]
    fn blocked_command_with_full_path_rejected() {
        assert!(validate_ui_command("C:\\Windows\\format.exe", &[]).is_err());
        assert!(validate_ui_command("C:\\bin\\fdisk.exe", &[]).is_err());
    }

    // ── is_own_temp_entry ─────────────────────────────────────────────────────

    #[test]
    fn own_app_temp_entries_matched() {
        assert!(is_own_temp_entry("nitrite-report-1234.tmp"));
        assert!(is_own_temp_entry("nitrite_export_20260805"));
    }

    #[test]
    fn other_tauri_apps_temp_entries_not_matched() {
        // Régression : %TEMP% est partagé par toutes les apps de la machine.
        // "tauri" seul matchait aussi les dossiers temp d'autres apps Tauri
        // (ForgeChat, ForgeEmu, PlexMetaForge...) installées sur ce parc.
        assert!(!is_own_temp_entry("forgechat-tauri-updater"));
        assert!(!is_own_temp_entry("tauri-webview-cache"));
    }

    #[test]
    fn unrelated_temp_entries_not_matched() {
        assert!(!is_own_temp_entry("chrome_cache_1234"));
        assert!(!is_own_temp_entry("random_folder"));
    }
}
