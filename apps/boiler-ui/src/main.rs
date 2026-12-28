// Release builds run as a native Windows GUI subsystem app so launching
// `boiler-ui.exe` never flashes a blank CMD / Windows Terminal window; debug
// builds keep the console for `cargo run` output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Thin Tauri v2 adapter over boiler-core: every command delegates to core logic.
use boiler_core::install::{self, InstallRecord};
use boiler_core::runner::{self, LaunchPlan, RunnerCheck};
use boiler_core::{library, queue, scan, updates};
use serde::Serialize;
use tauri::Manager;

// Focused helper modules extracted from this shell so the catalog offline-cache
// state machine, transfer/queue commands, feed/source commands, and platform
// integration stay unit-testable and each file stays small.
mod catalog_cache;
mod feed_commands;
mod game_commands;
mod platform;
mod services;
mod setup_installer;
mod transfers;
mod win_focus;

use services::InstallHealthView;
use transfers::TransferRegistry;

/// Live count of launched game processes. While > 0 the native XInput poller
/// (see `platform.rs`) stays silent so controller input never leaks into
/// OpenBoiler as ghost clicks.
static GAME_RUNNING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[tauri::command]
fn list_installed() -> Result<Vec<InstallRecord>, String> {
    install::list_installed(&install::default_games_root()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Folder scanning + bulk import (Library)
// ---------------------------------------------------------------------------

/// Recursively scan a folder for game executables/AppImages with duplicate
/// detection against the current library. `dry_run` previews without importing.
#[tauri::command]
fn scan_folder(path: String, dry_run: Option<bool>) -> Result<Vec<scan::ScanCandidate>, String> {
    let root = effective_games_root();
    let candidates =
        scan::scan_folder(std::path::Path::new(&path), &root).map_err(|e| e.to_string())?;
    if !dry_run.unwrap_or(false) {
        import_scan_candidates(&root, &candidates)?;
    }
    Ok(candidates)
}

/// Import every non-duplicate candidate into the library.
fn import_scan_candidates(
    root: &std::path::Path,
    candidates: &[scan::ScanCandidate],
) -> Result<(), String> {
    for candidate in candidates {
        if candidate.duplicate {
            continue;
        }
        let entry = scan::entry_from_candidate(candidate);
        library::import_local_game(root, entry).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Import a single scanned candidate (used by the bulk-import preview UI).
#[tauri::command]
fn import_scan_candidate(exec_path: String) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    // Re-scan the containing folder so id/title/kind/duplicate state stay fresh.
    let dir = std::path::Path::new(&exec_path)
        .parent()
        .ok_or_else(|| "invalid exec path".to_owned())?;
    let candidates = scan::scan_folder(dir, &root).map_err(|e| e.to_string())?;
    let candidate = candidates
        .into_iter()
        .find(|c| c.exec_path == exec_path)
        .ok_or_else(|| "executable no longer found in its folder".to_owned())?;
    if candidate.duplicate {
        return Err(format!(
            "already imported ({}); remove it first or pick another file",
            candidate.duplicate_reason
        ));
    }
    library::import_local_game(&root, scan::entry_from_candidate(&candidate))
        .map_err(|e| e.to_string())
}

/// Fast, bounded sweep of standard OS install locations for games installed
/// outside OpenBoiler (via "Get Installer", distro packages, manual copies)
/// whose executable names are declared by the bundled seed catalog. Detected
/// installs can be adopted into the Library with [`adopt_external_install`].
#[tauri::command]
fn detect_external_installs() -> Result<Vec<scan::ExternalInstall>, String> {
    let root = effective_games_root();
    scan::scan_standard_install_locations(&root).map_err(|e| e.to_string())
}

/// Adopt a detected external installation into the Library so it becomes
/// launchable ("Play (Detected)") alongside installed and imported games.
#[tauri::command]
fn adopt_external_install(exec_path: String) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    // Re-run detection so id/title/kind/duplicate state stay fresh.
    let installs = scan::scan_standard_install_locations(&root).map_err(|e| e.to_string())?;
    let install = installs
        .into_iter()
        .find(|i| i.exec_path == exec_path)
        .ok_or_else(|| "detected installation no longer found".to_owned())?;
    if install.duplicate {
        return Err(format!(
            "already in the library ({}); remove it first",
            install.duplicate_reason
        ));
    }
    let entry = library::LocalGameEntry {
        game_id: install.game_id.clone(),
        title: install.title.clone(),
        exec_path: install.exec_path.clone(),
        kind: install.kind,
        args: Vec::new(),
        env: Default::default(),
        icon_path: None,
        imported_at_unix: 0,
    };
    library::import_local_game(&root, entry).map_err(|e| e.to_string())
}

#[tauri::command]
fn verify_installed(game_id: String) -> Result<bool, String> {
    install::verify_installed(&install::default_games_root(), &game_id).map_err(|e| e.to_string())
}

/// Detailed install-health report for the "Verify / Repair Install" action:
/// record presence/parseability plus executable presence with human-readable issues.
#[tauri::command]
fn verify_install_report(game_id: String) -> Result<InstallHealthView, String> {
    let health = install::verify_installed_report(&install::default_games_root(), &game_id)
        .map_err(|e| e.to_string())?;
    Ok(services::health_view(&health))
}

/// Dry-run launch plan for a game (no process is spawned), with any saved
/// per-game runner overrides applied.
#[tauri::command]
fn launch_dry_run(game_id: String) -> Result<serde_json::Value, String> {
    let root = install::default_games_root();
    let record = install::read_install_record(&root, &game_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("game '{game_id}' is not installed"))?;
    let overrides = game_commands::load_overrides()?
        .remove(&game_id)
        .unwrap_or_default();
    let plan: LaunchPlan =
        runner::plan_launch_with_overrides(&root, &record, record.compat.as_ref(), &overrides);
    let preflight = match plan.preflight() {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("failed: {e}"),
    };
    let mut value = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("game_id".into(), serde_json::json!(record.game_id));
        obj.insert(
            "preflight".into(),
            serde_json::json!({ "status": preflight }),
        );
    }
    Ok(value)
}

#[tauri::command]
fn uninstall_game(game_id: String) -> Result<(), String> {
    install::uninstall_game(&install::default_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn launch_game(app: tauri::AppHandle, game_id: String) -> Result<(), String> {
    let root = install::default_games_root();
    let overrides = game_commands::load_overrides()?
        .remove(&game_id)
        .unwrap_or_default();

    // Step aside BEFORE spawning so the launcher never covers the new window:
    // exit Big Picture fullscreen and minimize; a failed launch restores at once.
    let was_fullscreen = platform::yield_window_for_game(&app);
    // Local imports use the library helper; everything else the verified installer.
    let spawned = (|| -> Result<std::process::Child, String> {
        if let Some(entry) = library::load_local_library(&root)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|e| e.game_id == game_id)
        {
            return library::launch_local_game(&root, &entry).map_err(|e| e.to_string());
        }
        install::launch_game_with_overrides(&root, &game_id, &overrides).map_err(|e| e.to_string())
    })();
    let child = match spawned {
        Ok(child) => child,
        Err(e) => {
            platform::restore_window_after_game(&app, was_fullscreen);
            return Err(e);
        }
    };
    detach_and_track_playtime(child, root, game_id, app, was_fullscreen)
}

/// Detach a spawned game process and record its wall-clock playtime. Also tracks
/// the live game count so the native controller poller can pause input while any
/// game is running (no ghost D-Pad/A clicks into OpenBoiler). The launcher already
/// stepped aside in `launch_game`; this activates the game window and restores
/// the launcher when the last game exits.
fn detach_and_track_playtime(
    mut child: std::process::Child,
    root: std::path::PathBuf,
    game_id: String,
    app: tauri::AppHandle,
    was_fullscreen: bool,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    GAME_RUNNING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Track the live pid so the couch "Close Running Game" action can terminate it.
    let pid = child.id();
    if let Ok(mut pids) = RUNNING_PIDS.lock() {
        pids.push(pid);
    }
    // Stamp recency immediately so "Last Played" shows even for very short runs.
    let _ = library::mark_played(&root, &game_id);
    // Guaranteed foreground activation: a watcher focuses the game's first visible window.
    platform::bring_pid_to_foreground(pid);
    // Detach: the game outlives the IPC call.
    std::thread::spawn(move || {
        let _ = child.wait();
        GAME_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut pids) = RUNNING_PIDS.lock() {
            pids.retain(|p| *p != pid);
        }
        let elapsed = started.elapsed().as_secs();
        if elapsed > 0 {
            // Re-stamp recency at session end too (a long run should count as
            // played "now"), then accrue the playtime.
            let _ = library::mark_played(&root, &game_id);
            let _ = library::add_play_seconds(&root, &game_id, elapsed);
        }
        // Restore the launcher once no game is running anymore: unminimize,
        // re-enter Big Picture fullscreen if it was active before launch, and
        // take focus back.
        if GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            platform::restore_window_after_game(&app, was_fullscreen);
            // Steam-style "session complete" notification: the UI listens for
            // this event and toasts the session length + total playtime.
            use tauri::Emitter;
            let _ = app.emit(
                "boiler://game-exited",
                serde_json::json!({ "game_id": game_id, "session_seconds": elapsed }),
            );
        }
    });
    Ok(())
}

/// Number of launched game processes currently alive. The UI polls this to
/// pause controller navigation while a game is running (see gamepad.js).
#[tauri::command]
fn game_running_count() -> u32 {
    GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Live pids of launched game processes (drives "Close Running Game").
static RUNNING_PIDS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Terminate every running game process (couch quick-return modal action).
/// Returns how many processes were signalled. Best effort per pid.
#[tauri::command]
fn close_running_games() -> Result<usize, String> {
    let pids: Vec<u32> = RUNNING_PIDS.lock().map(|g| g.clone()).unwrap_or_default();
    let mut killed = 0usize;
    for pid in pids {
        #[cfg(windows)]
        let status = std::process::Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/t", "/f"])
            .status();
        #[cfg(not(windows))]
        let status = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        if matches!(&status, Ok(s) if s.success()) {
            killed += 1;
        }
    }
    Ok(killed)
}

// ---------------------------------------------------------------------------
// Desktop integration
// ---------------------------------------------------------------------------

/// Generate an XDG `.desktop` shortcut for a library entry and return the
/// path plus the `boiler://` handler registration command.
#[tauri::command]
fn generate_desktop_entry(
    game_id: String,
    dest_dir: Option<String>,
) -> Result<serde_json::Value, String> {
    let root = effective_games_root();
    let rows = library::list_library(&root).map_err(|e| e.to_string())?;
    let row = rows
        .into_iter()
        .find(|r| match &r.source {
            library::LibrarySource::Installed(rec) => rec.game_id == game_id,
            library::LibrarySource::Local(e) => e.game_id == game_id,
        })
        .ok_or_else(|| format!("game '{game_id}' not found in the library"))?;

    let (title, exec_line, icon) = match &row.source {
        library::LibrarySource::Installed(rec) => (
            rec.game_id.clone(),
            boiler_core::desktop::render_exec_line("boiler-ui", std::slice::from_ref(&game_id)),
            None,
        ),
        library::LibrarySource::Local(e) => (
            e.title.clone(),
            boiler_core::desktop::render_exec_line(&e.exec_path, &e.args),
            e.icon_path.as_deref().map(std::path::PathBuf::from),
        ),
    };

    let dir = dest_dir.map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join(".local/share/applications"))
            .unwrap_or_else(|| root.join(".desktop-entries"))
    });
    let path = boiler_core::desktop::write_desktop_entry(
        &dir,
        &game_id,
        &title,
        &exec_line,
        icon.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(serde_json::json!({
        "path": path.to_string_lossy(),
        "mimeinfo": boiler_core::desktop::boiler_handler_mimeinfo(&file_name),
        "register_command": boiler_core::desktop::boiler_handler_register_command(&path).map_err(|e| e.to_string())?,
        "deep_link": boiler_core::desktop::boiler_url(&game_id).map_err(|e| e.to_string())?,
    }))
}

/// Create a native desktop shortcut (Windows .lnk / Linux .desktop / macOS
/// command launcher) for a library entry and return the written path.
#[tauri::command]
fn create_desktop_shortcut(game_id: String) -> Result<String, String> {
    let root = effective_games_root();
    let rows = library::list_library(&root).map_err(|e| e.to_string())?;
    let row = rows
        .into_iter()
        .find(|r| match &r.source {
            library::LibrarySource::Installed(rec) => rec.game_id == game_id,
            library::LibrarySource::Local(e) => e.game_id == game_id,
        })
        .ok_or_else(|| format!("game '{game_id}' not found in the library"))?;

    let (title, exec_path, args, work_dir) = match &row.source {
        library::LibrarySource::Installed(rec) => {
            let dir = root.join(&rec.game_id);
            let wd = if dir.is_dir() { Some(dir) } else { None };
            (
                rec.game_id.clone(),
                std::path::PathBuf::from(&rec.exec),
                rec.args.clone(),
                wd,
            )
        }
        library::LibrarySource::Local(e) => {
            let exec = std::path::PathBuf::from(&e.exec_path);
            let wd = exec.parent().map(|p| p.to_path_buf());
            (e.title.clone(), exec, e.args.clone(), wd)
        }
    };

    let spec = boiler_core::desktop::ShortcutSpec {
        game_id: &game_id,
        title: &title,
        exec_path: &exec_path,
        args: &args,
        work_dir: work_dir.as_deref(),
    };
    boiler_core::desktop::create_desktop_shortcut(&spec)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

/// Compare installed games against each enabled source's verified manifest.
#[tauri::command]
fn check_updates() -> Result<serde_json::Value, String> {
    let sources = feed_commands::resolved_sources()?;
    let root = effective_games_root();
    let mut out = Vec::new();
    for source in sources.into_iter().filter(|s| s.enabled) {
        match feed_commands::fetch_verified(&source.source_id) {
            Ok((manifest, _)) => {
                let available =
                    updates::check_updates_for_root(&root, &manifest).map_err(|e| e.to_string())?;
                for u in available {
                    out.push(serde_json::json!({
                        "source_id": source.source_id,
                        "game_id": u.game_id,
                        "installed_version": u.installed_version,
                        "latest_version": u.latest_version,
                    }));
                }
            }
            Err(e) => out.push(serde_json::json!({
                "source_id": source.source_id,
                "error": e,
            })),
        }
    }
    Ok(serde_json::Value::Array(out))
}

#[tauri::command]
fn rollback_game(game_id: String) -> Result<InstallRecord, String> {
    install::rollback_game(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Settings + diagnostics (typed IPC for the Settings view)
// ---------------------------------------------------------------------------

/// Typed app settings live in `boiler_core::settings` (Portable Mode aware);
/// the shell just exposes them over IPC.
type AppSettings = boiler_core::settings::AppSettings;

#[tauri::command]
fn get_settings() -> Result<AppSettings, String> {
    Ok(boiler_core::settings::load_settings())
}

#[tauri::command]
fn save_settings(settings: AppSettings) -> Result<(), String> {
    boiler_core::settings::save_settings(&settings).map_err(|e| e.to_string())
}

/// Portable Mode status for the Settings → General tab.
#[derive(Serialize)]
struct PortableStatus {
    portable: bool,
    base_dir: Option<String>,
    settings_path: String,
}

#[tauri::command]
fn portable_status() -> PortableStatus {
    let base = boiler_core::settings::portable_base();
    PortableStatus {
        portable: base.is_some(),
        base_dir: base.as_ref().map(|p| p.to_string_lossy().into_owned()),
        settings_path: boiler_core::settings::settings_path()
            .to_string_lossy()
            .into_owned(),
    }
}

/// Storage manager breakdown (active installs vs `.revisions` vs download cache).
#[tauri::command]
fn storage_report() -> Result<boiler_core::settings::StorageReport, String> {
    let root = effective_games_root();
    Ok(boiler_core::settings::storage_report(
        &root,
        Some(&catalog_cache::catalog_cache_dir()),
    ))
}

/// Delete retained revisions beyond the configured retention (Settings → Storage).
#[tauri::command]
fn prune_revisions() -> Result<usize, String> {
    let settings = boiler_core::settings::load_settings();
    let root = effective_games_root();
    boiler_core::settings::prune_revisions(&root, settings.revision_retention)
        .map_err(|e| e.to_string())
}

/// Delete download-cache artifacts (staging archives + partial files).
#[tauri::command]
fn clear_download_cache() -> Result<u64, String> {
    let root = effective_games_root();
    boiler_core::settings::clear_download_cache(&root).map_err(|e| e.to_string())
}

/// Current BitTorrent client limits (Settings view).
#[tauri::command]
fn get_torrent_limits() -> Result<boiler_core::torrent::TorrentLimits, String> {
    Ok(boiler_core::torrent::load_limits())
}

/// Persist BitTorrent client limits.
#[tauri::command]
fn set_torrent_limits(limits: boiler_core::torrent::TorrentLimits) -> Result<(), String> {
    boiler_core::torrent::save_limits(&limits).map_err(|e| e.to_string())
}

/// BitTorrent clients detected on PATH (aria2c / transmission-remote / rqbit).
#[tauri::command]
fn torrent_clients() -> Vec<&'static str> {
    boiler_core::torrent::available_clients()
}

/// Effective games root honoring the saved setting (env fallbacks stay in core;
/// the pure resolution logic lives in [`services::effective_games_root_with`]).
fn effective_games_root() -> std::path::PathBuf {
    services::effective_games_root_with(&get_settings().unwrap_or_default())
}

#[tauri::command]
fn runner_diagnostics() -> Vec<RunnerCheck> {
    runner::runner_diagnostics()
}

/// The CSP policy actually applied by Tauri (from tauri.conf.json), so the
/// self-check reports the real policy instead of guessing from a meta tag.
#[tauri::command]
fn app_csp(app: tauri::AppHandle) -> Option<String> {
    use tauri::utils::config::{Csp, CspDirectiveSources};
    match app.config().app.security.csp.as_ref()? {
        Csp::Policy(policy) => Some(policy.clone()),
        Csp::DirectiveMap(map) => {
            let mut parts: Vec<String> = map
                .iter()
                .map(|(directive, sources)| {
                    let joined = match sources {
                        CspDirectiveSources::Inline(s) => s.clone(),
                        CspDirectiveSources::List(l) => l.join(" "),
                    };
                    format!("{directive} {joined}")
                })
                .collect();
            parts.sort();
            Some(parts.join("; "))
        }
    }
}

/// Export a diagnostics bundle as JSON with secrets/tokens redacted.
#[tauri::command]
fn export_diagnostics() -> Result<String, String> {
    fn redact(key: &str, value: &str) -> String {
        let lower = key.to_lowercase();
        if lower.contains("token") || lower.contains("secret") || lower.contains("password") {
            "[REDACTED]".to_owned()
        } else {
            value.to_owned()
        }
    }

    let env_redacted: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("BOILER_") || k.starts_with("OGL_"))
        .map(|(k, v)| (k.clone(), redact(&k, &v)))
        .collect();

    let bundle = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "games_root": effective_games_root().to_string_lossy(),
        "sources_config": boiler_core::sources::user_config_path().to_string_lossy(),
        "settings": get_settings().unwrap_or_default(),
        "env": env_redacted,
        "runner_checks": runner::runner_diagnostics(),
    });
    serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Shared per-game cancellation/pause handles for live transfers.
        .manage(TransferRegistry::default())
        // One-shot stale-job recovery: any `active`/`queued` job left behind by
        // a previously closed/crashed session is transitioned to `paused` on
        // disk before the UI can poll, so frozen transfers never persist across
        // restarts. Runtime commands deliberately use the non-normalizing
        // `current_jobs` overlay instead, so live workers are never overwritten.
        .setup(|app| {
            // `--big-picture` boots handhelds/HTPCs (Steam Deck, ROG Ally,
            // living-room PCs) straight into fullscreen couch mode; the UI's
            // gamepad toggle button flips the same state at runtime.
            if std::env::args().any(|a| a == "--big-picture") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_fullscreen(true);
                }
            }
            let root = effective_games_root();
            if let Err(e) = queue::load_queue_normalized(&root) {
                eprintln!("queue startup normalization skipped: {e}");
            }
            // Auto-prune retained revisions beyond the user's configured count
            // (Settings → Storage). Best effort: failures never block startup.
            let settings = boiler_core::settings::load_settings();
            if settings.auto_prune_revisions {
                match boiler_core::settings::prune_revisions(&root, settings.revision_retention) {
                    Ok(0) => {}
                    Ok(n) => eprintln!("auto-pruned {n} old revision(s)"),
                    Err(e) => eprintln!("revision auto-prune skipped: {e}"),
                }
            }
            // Native XInput poller (~60 Hz, Windows only): makes controllers that
            // were plugged in before launch work immediately despite WebView2's
            // flaky `gamepadconnected` delivery. No-op on other platforms. The
            // window handle lets the poller pause while OpenBoiler is unfocused.
            platform::spawn_native_gamepad_poller(
                app.handle().clone(),
                app.get_webview_window("main"),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            feed_commands::list_sources,
            feed_commands::refresh_catalog,
            feed_commands::refresh_all_catalogs,
            feed_commands::import_catalog_file,
            feed_commands::trust_warnings,
            list_installed,
            game_commands::library,
            game_commands::list_library,
            transfers::install_game,
            verify_installed,
            verify_install_report,
            uninstall_game,
            rollback_game,
            launch_game,
            launch_dry_run,
            game_running_count,
            close_running_games,
            platform::focus_main_window,
            game_commands::backup_game_saves,
            game_commands::list_save_backups,
            game_commands::restore_game_saves,
            game_commands::mark_first_launched,
            platform::host_platform,
            platform::set_big_picture,
            platform::big_picture_active,
            platform::quit_app,
            platform::allow_game_firewall,
            check_updates,
            game_commands::import_local_game,
            game_commands::remove_local_game,
            game_commands::set_favorite,
            game_commands::set_hidden,
            game_commands::add_tag,
            game_commands::remove_tag,
            game_commands::add_play_seconds,
            game_commands::get_runner_overrides,
            game_commands::set_runner_overrides,
            game_commands::detect_runners,
            game_commands::runner_capabilities,
            game_commands::disk_usage,
            game_commands::backup_prefix,
            game_commands::clear_shader_cache,
            game_commands::export_save_snapshot,
            game_commands::import_save_snapshot,
            generate_desktop_entry,
            create_desktop_shortcut,
            feed_commands::upsert_source,
            feed_commands::delete_source,
            feed_commands::set_source_enabled,
            feed_commands::update_source_extra_keys,
            feed_commands::parse_feed_invite_command,
            feed_commands::preview_feed,
            get_settings,
            save_settings,
            portable_status,
            storage_report,
            prune_revisions,
            clear_download_cache,
            runner_diagnostics,
            export_diagnostics,
            feed_commands::third_party_feed_warning,
            get_torrent_limits,
            set_torrent_limits,
            torrent_clients,
            platform::pick_path,
            platform::open_external_url,
            platform::open_install_folder,
            setup_installer::run_external_installer,
            feed_commands::preview_local_feed,
            app_csp,
            feed_commands::bundled_seed_provenance,
            transfers::queue_list,
            transfers::queue_pause,
            transfers::queue_resume,
            transfers::queue_retry,
            transfers::queue_cancel,
            transfers::queue_clear,
            scan_folder,
            import_scan_candidate,
            detect_external_installs,
            adopt_external_install,
            feed_commands::scaffold_feed,
            feed_commands::generate_feed_key,
            feed_commands::sign_feed_manifest,
            feed_commands::publish_feed_bundle,
            feed_commands::verify_feed_bundle,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenBoiler");
}
