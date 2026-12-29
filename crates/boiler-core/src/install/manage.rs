use std::path::Path;

use serde::Serialize;

use super::{cleanup, cleanup_file, read_install_record, sanitize_component, REVISIONS_DIR};
use crate::error::{CoreError, Result};
use crate::runner;

/// Verify an installed game: record exists and the declared executable is present.
pub fn verify_installed(games_root: &Path, game_id: &str) -> Result<bool> {
    Ok(verify_installed_report(games_root, game_id)?.healthy)
}

/// Structured install-health report used by repair checks and the UI library view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallHealth {
    pub installed: bool,
    /// The install record parsed successfully (false when missing or corrupt).
    pub record_ok: bool,
    /// The declared executable exists on disk.
    pub exec_present: bool,
    /// True when the game is fully healthy and launchable.
    pub healthy: bool,
    /// Human-readable problems found during verification (empty when healthy).
    pub issues: Vec<String>,
}

/// Verify an installed game with a detailed report: record presence/parseability,
/// executable presence, and isolated-prefix state for Wine-based installs.
pub fn verify_installed_report(games_root: &Path, game_id: &str) -> Result<InstallHealth> {
    let mut issues = Vec::new();
    let safe_id = sanitize_component(game_id)?;

    let record = match read_install_record(games_root, &safe_id)? {
        Some(record) => record,
        None => {
            return Ok(InstallHealth {
                installed: false,
                record_ok: false,
                exec_present: false,
                healthy: false,
                issues: vec![format!("no install record found for '{safe_id}'")],
            });
        }
    };

    let exec_path = games_root.join(&safe_id).join(&record.exec);
    let exec_present = exec_path.is_file();
    if !exec_present {
        issues.push(format!("executable missing: {}", exec_path.display()));
    }

    // Wine-based installs on Linux also expect the isolated prefix directory.
    let plan = runner::plan_launch(games_root, &record, record.compat.as_ref());
    if let Some(prefix) = &plan.wine_prefix {
        if !prefix.exists() {
            issues.push(format!(
                "isolated Wine prefix missing: {} (will be recreated on launch)",
                prefix.display()
            ));
        }
    }

    let healthy = exec_present;
    Ok(InstallHealth {
        installed: true,
        record_ok: true,
        exec_present,
        healthy,
        issues,
    })
}

/// Spawn the installed game through its planned runner (Native, Umu, or Wine).
pub fn launch_game(games_root: &Path, game_id: &str) -> Result<std::process::Child> {
    launch_game_with_overrides(games_root, game_id, &runner::RunnerOverrides::default())
}

/// Spawn the installed game with per-game runner overrides applied to the plan.
pub fn launch_game_with_overrides(
    games_root: &Path,
    game_id: &str,
    overrides: &runner::RunnerOverrides,
) -> Result<std::process::Child> {
    let safe_id = sanitize_component(game_id)?;
    let record = read_install_record(games_root, &safe_id)?.ok_or_else(|| {
        CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("game '{safe_id}' is not installed"),
        ))
    })?;
    let exec_path = games_root.join(&safe_id).join(&record.exec);
    if !exec_path.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("executable missing: {}", exec_path.display()),
        )));
    }

    let plan =
        runner::plan_launch_with_overrides(games_root, &record, record.compat.as_ref(), overrides);
    // Fail early with a typed error when the Linux runner/driver is absent.
    plan.preflight()?;
    plan.ensure_prefix()?;

    let mut cmd = std::process::Command::new(&plan.program);
    plan.apply_to_command(&mut cmd);
    // Run from the planned working directory (the executable's parent for
    // native plans, so nested layouts resolve relative data paths) and fall
    // back to the game install root when a legacy plan carries no cwd.
    let child = cmd
        .args(&plan.args)
        .current_dir(plan.cwd.as_deref().unwrap_or(&games_root.join(&safe_id)))
        .spawn()?;
    // Grant the game process permission to take foreground focus immediately
    // (no-op on non-Windows hosts).
    runner::allow_child_foreground(child.id());
    Ok(child)
}

/// Remove an installed game directory and its isolated Wine prefix (if any).
pub fn uninstall_game(games_root: &Path, game_id: &str) -> Result<()> {
    let safe_id = sanitize_component(game_id)?;
    let dir = games_root.join(&safe_id);
    if !dir.exists() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("game '{safe_id}' is not installed"),
        )));
    }
    cleanup(&dir)?;
    // Also drop the isolated prefix and retained revisions so uninstall
    // leaves no residue behind.
    let prefix = runner::isolated_prefix(games_root, &safe_id);
    if prefix.exists() {
        cleanup(&prefix)?;
    }
    let revisions = games_root.join(REVISIONS_DIR).join(&safe_id);
    if revisions.exists() {
        cleanup(&revisions)?;
    }
    Ok(())
}

/// Disk-usage breakdown for one installed game.
#[derive(Debug, Clone, Serialize)]
pub struct DiskUsage {
    pub game_id: String,
    /// Bytes used by the game directory itself.
    pub game_dir_bytes: u64,
    /// Bytes used by the isolated Wine prefix (`.prefixes/<game_id>`).
    pub prefix_bytes: u64,
    /// Bytes used by the shader cache inside the prefix (`D3DSCache`).
    pub shader_cache_bytes: u64,
}

/// Compute the disk-usage breakdown for a game: game directory, isolated Wine
/// prefix, and shader cache within it. The game id is sanitized so the report
/// can never be pointed outside the games root.
pub fn disk_usage_report(games_root: &Path, game_id: &str) -> Result<DiskUsage> {
    let safe_id = sanitize_component(game_id)?;
    let prefix = runner::isolated_prefix(games_root, &safe_id);
    Ok(DiskUsage {
        game_id: safe_id.clone(),
        game_dir_bytes: runner::dir_size(&games_root.join(&safe_id)),
        prefix_bytes: runner::dir_size(&prefix),
        shader_cache_bytes: runner::dir_size(&runner::shader_cache_dir(games_root, &safe_id)),
    })
}

/// Delete the partial staging archive for a game (Cancel action). Best effort:
/// returns `Ok` when there is nothing to remove. The path mirrors the install
/// pipeline's `.staging-<game_id>-<version>.archive` layout; any versioned
/// leftovers are removed too so Cancel always frees the disk space.
pub fn remove_partial_archive(games_root: &Path, game_id: &str) -> Result<()> {
    let safe = sanitize_component(game_id)?;
    if games_root.exists() {
        for entry in std::fs::read_dir(games_root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!(".staging-{safe}-")) && name.ends_with(".archive") {
                cleanup_file(&entry.path())?;
            }
        }
    }
    Ok(())
}
