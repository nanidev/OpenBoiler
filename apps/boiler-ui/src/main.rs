// Release builds run as a native Windows GUI subsystem app so launching
// `boiler-ui.exe` never flashes a blank CMD / Windows Terminal window; debug
// builds keep the console for `cargo run` output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Thin Tauri v2 adapter over boiler-core: every command delegates to core logic.
use std::collections::BTreeMap;

use boiler_core::install::{self, InstallRecord};
use boiler_core::runner::{self, LaunchPlan, RunnerCheck, RunnerOverrides};
use boiler_core::{library, queue, savesnap, scan, updates};
use serde::{Deserialize, Serialize};
use tauri::Manager;

// Focused helper modules extracted from this shell so the catalog offline-cache
// state machine, transfer/queue commands, feed/source commands, and platform
// integration stay unit-testable and each file stays small.
mod catalog_cache;
mod feed_commands;
mod platform;
mod services;
mod transfers;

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

/// Library entry enriched with health, runner profile, prefix path, and compat.
#[derive(Serialize)]
struct LibraryGame {
    record: InstallRecord,
    health: InstallHealthView,
    profile: String,
    wine_prefix: Option<String>,
}

#[tauri::command]
fn library() -> Result<Vec<LibraryGame>, String> {
    let root = install::default_games_root();
    let records = install::list_installed(&root).map_err(|e| e.to_string())?;
    let overrides = load_overrides()?;
    let mut out = Vec::with_capacity(records.len());
    for record in records {
        let health =
            install::verify_installed_report(&root, &record.game_id).map_err(|e| e.to_string())?;
        let game_overrides = overrides.get(&record.game_id).cloned().unwrap_or_default();
        let plan = runner::plan_launch_with_overrides(
            &root,
            &record,
            record.compat.as_ref(),
            &game_overrides,
        );
        out.push(LibraryGame {
            profile: plan.profile.to_string(),
            wine_prefix: plan.wine_prefix.map(|p| p.to_string_lossy().into_owned()),
            health: services::health_view(&health),
            record,
        });
    }
    Ok(out)
}

/// Unified library rows (catalog installs + local imports) with meta.
#[tauri::command]
fn list_library() -> Result<Vec<library::LibraryRow>, String> {
    library::list_library(&effective_games_root()).map_err(|e| e.to_string())
}

/// Dry-run launch plan for a game (no process is spawned), with any saved
/// per-game runner overrides applied.
#[tauri::command]
fn launch_dry_run(game_id: String) -> Result<serde_json::Value, String> {
    let root = install::default_games_root();
    let record = install::read_install_record(&root, &game_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("game '{game_id}' is not installed"))?;
    let overrides = load_overrides()?.remove(&game_id).unwrap_or_default();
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
fn launch_game(game_id: String) -> Result<(), String> {
    let root = install::default_games_root();
    let overrides = load_overrides()?.remove(&game_id).unwrap_or_default();

    // Locally imported games launch through the library helper.
    if let Some(entry) = library::load_local_library(&root)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|e| e.game_id == game_id)
    {
        let child = library::launch_local_game(&root, &entry).map_err(|e| e.to_string())?;
        return detach_and_track_playtime(child, root, game_id);
    }

    let child = install::launch_game_with_overrides(&root, &game_id, &overrides)
        .map_err(|e| e.to_string())?;
    detach_and_track_playtime(child, root, game_id)
}

/// Detach a spawned game process and record its wall-clock playtime. Also
/// tracks the live game count so the native controller poller can pause input
/// while any game is running (no ghost D-Pad/A clicks into OpenBoiler).
fn detach_and_track_playtime(
    mut child: std::process::Child,
    root: std::path::PathBuf,
    game_id: String,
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

// ---------- per-game save backup / restore (local timestamped zips) ----------

/// Create a timestamped `.zip` backup of a game's save files under
/// `<games_root>/.saves-backups/<game_id>/`. `extra_paths` are optional
/// user-configured save folders archived alongside the conventional ones.
#[tauri::command]
fn backup_game_saves(
    game_id: String,
    extra_paths: Option<Vec<String>>,
) -> Result<boiler_core::saves::BackupInfo, String> {
    let root = effective_games_root();
    boiler_core::saves::backup_game_saves(&root, &game_id, &extra_paths.unwrap_or_default())
        .map_err(|e| e.to_string())
}

/// List a game's save backups, newest first.
#[tauri::command]
fn list_save_backups(game_id: String) -> Result<Vec<boiler_core::saves::BackupListing>, String> {
    let root = effective_games_root();
    boiler_core::saves::list_save_backups(&root, &game_id).map_err(|e| e.to_string())
}

/// Restore a save backup into the game directory. `zip_path` selects a specific
/// backup; omit it to restore the newest one. Zip-slip guarded.
#[tauri::command]
fn restore_game_saves(game_id: String, zip_path: Option<String>) -> Result<Vec<String>, String> {
    let root = effective_games_root();
    boiler_core::saves::restore_game_saves(&root, &game_id, zip_path.as_deref())
        .map_err(|e| e.to_string())
}

/// Persist that a game has launched at least once (drives the one-time
/// Windows Firewall first-launch tip in the UI). Backward compatible: records
/// without the field simply start as `false`.
#[tauri::command]
fn mark_first_launched(game_id: String) -> Result<(), String> {
    install::mark_first_launched(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Local imports, library metadata, overrides, snapshots, desktop integration
// ---------------------------------------------------------------------------

/// Payload for importing a manual game entry (binary/AppImage/Wine .exe).
#[derive(Debug, Deserialize)]
struct LocalGameInput {
    game_id: String,
    title: String,
    exec_path: String,
    /// "binary" | "appimage" | "wine-exe" | "native-exe"
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Optional icon/cover path copied into the managed icons directory.
    #[serde(default)]
    icon_path: Option<String>,
}

fn default_kind() -> String {
    "binary".to_owned()
}

#[tauri::command]
fn import_local_game(input: LocalGameInput) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    let kind = match input.kind.as_str() {
        "binary" => library::LocalGameKind::Binary,
        "appimage" => library::LocalGameKind::AppImage,
        "wine-exe" | "wineexe" => library::LocalGameKind::WineExe,
        // Native Windows .exe (spawned directly, no Wine).
        "native-exe" | "nativeexe" | "native" => library::LocalGameKind::NativeExe,
        other => return Err(format!("unknown kind '{other}'")),
    };
    let entry = library::LocalGameEntry {
        game_id: input.game_id,
        title: input.title,
        exec_path: input.exec_path,
        kind,
        args: input.args,
        env: input.env,
        icon_path: None,
        imported_at_unix: 0,
    };
    let saved = library::import_local_game(&root, entry).map_err(|e| e.to_string())?;
    if let Some(icon) = &input.icon_path {
        library::copy_icon(&root, &saved.game_id, std::path::Path::new(icon))
            .map_err(|e| e.to_string())?;
    }
    Ok(saved)
}

#[tauri::command]
fn remove_local_game(game_id: String) -> Result<(), String> {
    library::remove_local_game(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_favorite(game_id: String, favorite: bool) -> Result<library::GameMeta, String> {
    library::set_favorite(&effective_games_root(), &game_id, favorite).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_hidden(game_id: String, hidden: bool) -> Result<library::GameMeta, String> {
    library::set_hidden(&effective_games_root(), &game_id, hidden).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::add_tag(&effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::remove_tag(&effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_play_seconds(game_id: String, seconds: u64) -> Result<library::GameMeta, String> {
    library::add_play_seconds(&effective_games_root(), &game_id, seconds).map_err(|e| e.to_string())
}

/// Per-game runner overrides persisted beside the sources config.
fn overrides_path() -> std::path::PathBuf {
    boiler_core::sources::user_config_path().with_file_name("boiler-overrides.json")
}

fn load_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
    let path = overrides_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        Err(_) => Ok(BTreeMap::new()),
    }
}

fn save_overrides(map: &BTreeMap<String, RunnerOverrides>) -> Result<(), String> {
    let path = overrides_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Atomic tmp + rename so a crash never leaves half-written state.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_runner_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
    load_overrides()
}

#[tauri::command]
fn set_runner_overrides(
    game_id: String,
    overrides: Option<RunnerOverrides>,
) -> Result<BTreeMap<String, RunnerOverrides>, String> {
    let mut map = load_overrides()?;
    match overrides {
        Some(o) => {
            map.insert(game_id, o);
        }
        None => {
            map.remove(&game_id);
        }
    }
    save_overrides(&map)?;
    Ok(map)
}

#[tauri::command]
fn detect_runners() -> Vec<runner::DetectedRunner> {
    runner::detect_runners()
}

/// Structured runner/runtime capability report for the Settings "Runners &
/// Runtimes Quick Setup Guide" and catalog playability badges: live Detected /
/// Not-Installed status per relevant runtime on this host OS.
#[tauri::command]
fn runner_capabilities() -> Vec<runner::RunnerCapability> {
    runner::runner_capabilities()
}

#[tauri::command]
fn disk_usage(game_id: String) -> Result<install::DiskUsage, String> {
    install::disk_usage_report(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn backup_prefix(game_id: String, dest: String) -> Result<String, String> {
    runner::backup_prefix(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&dest),
    )
    .map(|p| p.to_string_lossy().into_owned())
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_shader_cache(game_id: String) -> Result<u64, String> {
    runner::clear_shader_cache(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn export_save_snapshot(game_id: String, dest_zip: String) -> Result<Vec<String>, String> {
    savesnap::export_save_snapshot(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&dest_zip),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn import_save_snapshot(game_id: String, src_zip: String) -> Result<Vec<String>, String> {
    savesnap::import_save_snapshot(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&src_zip),
    )
    .map_err(|e| e.to_string())
}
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
            library,
            list_library,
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
            backup_game_saves,
            list_save_backups,
            restore_game_saves,
            mark_first_launched,
            platform::host_platform,
            platform::set_big_picture,
            platform::big_picture_active,
            platform::quit_app,
            platform::allow_game_firewall,
            check_updates,
            import_local_game,
            remove_local_game,
            set_favorite,
            set_hidden,
            add_tag,
            remove_tag,
            add_play_seconds,
            get_runner_overrides,
            set_runner_overrides,
            detect_runners,
            runner_capabilities,
            disk_usage,
            backup_prefix,
            clear_shader_cache,
            export_save_snapshot,
            import_save_snapshot,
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
