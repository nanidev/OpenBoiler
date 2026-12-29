// Game/library Tauri commands extracted from the main shell so each file stays
// small: library views, per-game save backups, local imports + metadata, and
// per-game runner overrides / snapshots. Every command is a thin adapter over
// boiler-core (no logic duplicated here).

use std::collections::BTreeMap;

use boiler_core::install::{self, InstallRecord};
use boiler_core::runner::{self, RunnerOverrides};
use boiler_core::{library, savesnap};
use serde::{Deserialize, Serialize};

use crate::services::InstallHealthView;

// ---------------------------------------------------------------------------
// Live game-process tracking (extracted from main.rs to keep it under budget)
// ---------------------------------------------------------------------------

/// Live count of launched game processes. While > 0 the native XInput poller
/// (see `platform.rs`) stays silent so controller input never leaks into
/// OpenBoiler as ghost clicks.
pub(crate) static GAME_RUNNING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Live pids of launched game processes (drives "Close Running Game").
static RUNNING_PIDS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Number of launched game processes currently alive. The UI polls this to
/// pause controller navigation while a game is running (see gamepad.js).
#[tauri::command]
pub(crate) fn game_running_count() -> u32 {
    GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Terminate every running game process (couch quick-return modal action).
/// Returns how many processes were signalled. Best effort per pid.
#[tauri::command]
pub(crate) fn close_running_games() -> Result<usize, String> {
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

/// Record a freshly spawned game process: bump the live count and track its pid.
pub(crate) fn track_game_started(pid: u32) {
    GAME_RUNNING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut pids) = RUNNING_PIDS.lock() {
        pids.push(pid);
    }
}

/// Record a game process exit: drop its pid and decrement the live count.
pub(crate) fn track_game_exited(pid: u32) {
    GAME_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut pids) = RUNNING_PIDS.lock() {
        pids.retain(|p| *p != pid);
    }
}

// ---------------------------------------------------------------------------
// Library views
// ---------------------------------------------------------------------------

/// Library entry enriched with health, runner profile, prefix path, and compat.
#[derive(Serialize)]
pub(crate) struct LibraryGame {
    record: InstallRecord,
    health: InstallHealthView,
    profile: String,
    wine_prefix: Option<String>,
}

#[tauri::command]
pub(crate) fn library() -> Result<Vec<LibraryGame>, String> {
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
            health: crate::services::health_view(&health),
            record,
        });
    }
    Ok(out)
}

/// Unified library rows (catalog installs + local imports) with meta.
#[tauri::command]
pub(crate) fn list_library() -> Result<Vec<library::LibraryRow>, String> {
    library::list_library(&crate::effective_games_root()).map_err(|e| e.to_string())
}

// ---------- per-game save backup / restore (local timestamped zips) ----------

/// Create a timestamped `.zip` backup of a game's save files under
/// `<games_root>/.saves-backups/<game_id>/`. `extra_paths` are optional
/// user-configured save folders archived alongside the conventional ones.
#[tauri::command]
pub(crate) fn backup_game_saves(
    game_id: String,
    extra_paths: Option<Vec<String>>,
) -> Result<boiler_core::saves::BackupInfo, String> {
    let root = crate::effective_games_root();
    boiler_core::saves::backup_game_saves(&root, &game_id, &extra_paths.unwrap_or_default())
        .map_err(|e| e.to_string())
}

/// List a game's save backups, newest first.
#[tauri::command]
pub(crate) fn list_save_backups(
    game_id: String,
) -> Result<Vec<boiler_core::saves::BackupListing>, String> {
    let root = crate::effective_games_root();
    boiler_core::saves::list_save_backups(&root, &game_id).map_err(|e| e.to_string())
}

/// Restore a save backup into the game directory. `zip_path` selects a specific
/// backup; omit it to restore the newest one. Zip-slip guarded.
#[tauri::command]
pub(crate) fn restore_game_saves(
    game_id: String,
    zip_path: Option<String>,
) -> Result<Vec<String>, String> {
    let root = crate::effective_games_root();
    boiler_core::saves::restore_game_saves(&root, &game_id, zip_path.as_deref())
        .map_err(|e| e.to_string())
}

/// Persist that a game has launched at least once (drives the one-time
/// Windows Firewall first-launch tip in the UI). Backward compatible: records
/// without the field simply start as `false`.
#[tauri::command]
pub(crate) fn mark_first_launched(game_id: String) -> Result<(), String> {
    install::mark_first_launched(&crate::effective_games_root(), &game_id)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Local imports + library metadata
// ---------------------------------------------------------------------------

/// Payload for importing a manual game entry (binary/AppImage/Wine .exe).
#[derive(Debug, Deserialize)]
pub(crate) struct LocalGameInput {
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
pub(crate) fn import_local_game(input: LocalGameInput) -> Result<library::LocalGameEntry, String> {
    let root = crate::effective_games_root();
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
pub(crate) fn remove_local_game(game_id: String) -> Result<(), String> {
    library::remove_local_game(&crate::effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn set_favorite(game_id: String, favorite: bool) -> Result<library::GameMeta, String> {
    library::set_favorite(&crate::effective_games_root(), &game_id, favorite)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn set_hidden(game_id: String, hidden: bool) -> Result<library::GameMeta, String> {
    library::set_hidden(&crate::effective_games_root(), &game_id, hidden).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn add_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::add_tag(&crate::effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn remove_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::remove_tag(&crate::effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn add_play_seconds(game_id: String, seconds: u64) -> Result<library::GameMeta, String> {
    library::add_play_seconds(&crate::effective_games_root(), &game_id, seconds)
        .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Per-game runner overrides, snapshots, and disk reports
// ---------------------------------------------------------------------------

/// Per-game runner overrides persisted beside the sources config.
fn overrides_path() -> std::path::PathBuf {
    boiler_core::sources::user_config_path().with_file_name("boiler-overrides.json")
}

pub(crate) fn load_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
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
pub(crate) fn get_runner_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
    load_overrides()
}

#[tauri::command]
pub(crate) fn set_runner_overrides(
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
pub(crate) fn detect_runners() -> Vec<runner::DetectedRunner> {
    runner::detect_runners()
}

/// Structured runner/runtime capability report for the Settings "Runners &
/// Runtimes Quick Setup Guide" and catalog playability badges: live Detected /
/// Not-Installed status per relevant runtime on this host OS.
#[tauri::command]
pub(crate) fn runner_capabilities() -> Vec<runner::RunnerCapability> {
    runner::runner_capabilities()
}

#[tauri::command]
pub(crate) fn disk_usage(game_id: String) -> Result<install::DiskUsage, String> {
    install::disk_usage_report(&crate::effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn backup_prefix(game_id: String, dest: String) -> Result<String, String> {
    runner::backup_prefix(
        &crate::effective_games_root(),
        &game_id,
        std::path::Path::new(&dest),
    )
    .map(|p| p.to_string_lossy().into_owned())
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn clear_shader_cache(game_id: String) -> Result<u64, String> {
    runner::clear_shader_cache(&crate::effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn export_save_snapshot(
    game_id: String,
    dest_zip: String,
) -> Result<Vec<String>, String> {
    savesnap::export_save_snapshot(
        &crate::effective_games_root(),
        &game_id,
        std::path::Path::new(&dest_zip),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn import_save_snapshot(
    game_id: String,
    src_zip: String,
) -> Result<Vec<String>, String> {
    savesnap::import_save_snapshot(
        &crate::effective_games_root(),
        &game_id,
        std::path::Path::new(&src_zip),
    )
    .map_err(|e| e.to_string())
}
