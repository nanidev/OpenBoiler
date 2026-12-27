use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::{extract, fetch, runner, CompatMetadata, GameEntry, RepoManifest, TargetArtifact};

/// Metadata persisted inside each installed game directory.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InstallRecord {
    pub game_id: String,
    pub version: String,
    pub source_id: String,
    pub target: String,
    pub exec: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub blake3: String,
    pub installed_at_unix: u64,
    /// Compatibility hints captured at install time. Optional so records
    /// written before this field existed still deserialize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat: Option<CompatMetadata>,
    /// True once the game has been launched at least once from OpenBoiler.
    /// Drives the one-time Windows Firewall first-launch tip; optional so
    /// records written before this field existed still deserialize.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub first_launched: bool,
}

/// Platform-appropriate default directory for installed games.
/// `BOILER_GAMES_ROOT` (legacy alias: `OGL_GAMES_ROOT`) overrides it.
pub fn default_games_root() -> std::path::PathBuf {
    if let Some(root) = std::env::var("BOILER_GAMES_ROOT")
        .ok()
        .or_else(|| std::env::var("OGL_GAMES_ROOT").ok())
    {
        return std::path::PathBuf::from(root);
    }
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("boiler"))
    } else {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
            .join(".local")
            .join("share")
    };
    base.join("boiler").join("games")
}

pub const INSTALL_RECORD_FILE: &str = "boiler-install.json";

/// Legacy install-record filename from the OpenGameLibrary (OGL) era.
/// Kept so installs written before the rename remain discoverable.
pub const LEGACY_INSTALL_RECORD_FILE: &str = "ogl-install.json";

/// Outcome of a completed install.
#[derive(Debug, Clone)]
pub struct InstallResult {
    pub game_dir: PathBuf,
    pub record: InstallRecord,
}

/// Directory name (under the games root) holding retained previous revisions
/// for staged-swap rollback.
pub const REVISIONS_DIR: &str = ".revisions";

/// Maximum number of previous revisions retained per game.
pub const MAX_RETAINED_REVISIONS: usize = 3;

/// Validate a path component derived from untrusted manifest/user input
/// (`game.id`, `version`): rejects empty values, `.`, `..`, any path separator,
/// and control characters so it can never escape the games root when joined.
pub fn sanitize_component(name: &str) -> Result<String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.chars().any(|c| c.is_control())
    {
        return Err(CoreError::PathTraversal(name.to_owned()));
    }
    Ok(name.to_owned())
}

/// Validate and join a game id under `games_root`, rejecting traversal.
fn game_dir(games_root: &Path, game_id: &str) -> Result<PathBuf> {
    Ok(games_root.join(sanitize_component(game_id)?))
}

/// Download, digest-verify, extract into staging, and atomically swap the
/// game directory into place under `games_root`.
///
/// Staging layout (all inside `games_root`, same volume for atomic rename):
///   `.staging-<game_id>-<version>/`  extraction target
///   `.staging-<game_id>-<version>.archive` downloaded artifact
pub fn install_game(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    on_progress: impl FnMut(fetch::DownloadProgress),
) -> Result<InstallResult> {
    install_game_with_control(games_root, manifest, game, target_key, None, on_progress)
}

/// [`install_game`] with a live cancellation handle and resume support.
///
/// When `control` is provided the download loop aborts immediately on Cancel
/// ([`CoreError::TransferCancelled`]) without deleting the partial archive, so
/// a later Resume continues from the existing byte offset via HTTP Range.
/// Callers that want a fresh start (or an explicit Cancel cleanup) should pass
/// `resume = false`, which clears any leftover staging first.
pub fn install_game_with_control(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    control: Option<&fetch::TransferControl>,
    on_progress: impl FnMut(fetch::DownloadProgress),
) -> Result<InstallResult> {
    install_game_inner(
        games_root,
        manifest,
        game,
        target_key,
        control,
        false,
        on_progress,
    )
}

/// [`install_game_with_control`] with explicit resume semantics: when `resume`
/// is true an existing partial staging archive is kept and the download
/// continues from its current length (HTTP Range); otherwise leftover staging
/// from a previous failed attempt is cleaned first.
pub fn install_game_resuming(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    control: Option<&fetch::TransferControl>,
    resume: bool,
    on_progress: impl FnMut(fetch::DownloadProgress),
) -> Result<InstallResult> {
    install_game_inner(
        games_root,
        manifest,
        game,
        target_key,
        control,
        resume,
        on_progress,
    )
}

fn install_game_inner(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    control: Option<&fetch::TransferControl>,
    resume: bool,
    mut on_progress: impl FnMut(fetch::DownloadProgress),
) -> Result<InstallResult> {
    let artifact: &TargetArtifact = game.targets.get(target_key).ok_or_else(|| {
        CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no target '{target_key}' for game '{}'", game.id),
        ))
    })?;

    let game_id = sanitize_component(&game.id)?;
    let version = sanitize_component(&game.version)?;

    std::fs::create_dir_all(games_root)?;
    let archive_path = games_root.join(format!(".staging-{game_id}-{version}.archive"));

    // Clean any leftover staging from a previous failed attempt - unless this
    // run explicitly resumes, in which case the partial bytes are the point.
    if !resume {
        cleanup_file(&archive_path)?;
    }

    // 1. Download with multi-mirror fallback: the primary URL is tried first,
    //    then each declared mirror in order. Every per-mirror failure reason is
    //    preserved so one dead link never silently hides working alternatives.
    let urls = artifact.candidate_urls();
    if let Err(e) = fetch::download_artifact_with_mirrors_control(
        &urls,
        &archive_path,
        Some(artifact.size),
        control,
        &mut on_progress,
    ) {
        // A user cancel keeps the partial file for Resume; genuine failures
        // leave nothing behind so bytes are never mixed across servers.
        if !fetch::is_cancel_error(&e) {
            cleanup_file(&archive_path)?;
        }
        return Err(e);
    }

    // 2. Verify + install the downloaded archive, reporting the post-download
    //    verify/extract phases through the same progress callback so UIs never
    //    sit stuck at "100% / ETA 0s" while a large archive is processed.
    let result = install_from_archive_with_phases(
        games_root,
        manifest,
        game,
        target_key,
        &archive_path,
        |phase| {
            on_progress(fetch::DownloadProgress {
                phase,
                ..fetch::DownloadProgress::default()
            });
        },
    );
    cleanup_file(&archive_path)?;
    result
}

/// Install from an already-downloaded archive: verify digests, extract into
/// staging with strict path-boundary checks, write the record, and atomically
/// swap the game directory into place. This is the shared seam used by both
/// [`install_game`] (after download) and offline/repair flows in tests.
pub fn install_from_archive(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    archive_path: &Path,
) -> Result<InstallResult> {
    install_from_archive_with_phases(games_root, manifest, game, target_key, archive_path, |_| {})
}

/// [`install_from_archive`] with post-download phase reporting: `on_phase` is
/// invoked with [`fetch::InstallPhase::Verifying`] before digest checks and
/// [`fetch::InstallPhase::Extracting`] before extraction, so callers can show
/// meaningful progress while large archives are processed.
pub fn install_from_archive_with_phases(
    games_root: &Path,
    manifest: &RepoManifest,
    game: &GameEntry,
    target_key: &str,
    archive_path: &Path,
    mut on_phase: impl FnMut(fetch::InstallPhase),
) -> Result<InstallResult> {
    let artifact: &TargetArtifact = game.targets.get(target_key).ok_or_else(|| {
        CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no target '{target_key}' for game '{}'", game.id),
        ))
    })?;

    let game_id = sanitize_component(&game.id)?;
    let version = sanitize_component(&game.version)?;
    let staging = games_root.join(format!(".staging-{game_id}-{version}"));
    let final_dir = games_root.join(&game_id);

    std::fs::create_dir_all(games_root)?;
    cleanup(&staging)?;

    // 1. Verify digests (BLAKE3 always; SHA-256 when declared) before extraction.
    on_phase(fetch::InstallPhase::Verifying);
    crate::verify_artifact_digest(archive_path, artifact)?;

    // 2. Extract into staging with strict path-boundary checks — or, for a
    //    single-file `"binary"` artifact (portable .exe / ELF / AppImage), copy
    //    the already-verified file straight into place at its declared `exec`
    //    path after validating it carries no traversal/absolute components.
    on_phase(fetch::InstallPhase::Extracting);
    std::fs::create_dir_all(&staging)?;
    let extract_result = if artifact.is_binary() {
        install_binary_artifact(archive_path, &staging, artifact)
    } else {
        extract::extract_archive(archive_path, &staging, &artifact.archive).and_then(|()| {
            // Optional nested bundle: unpack a declared inner archive into the
            // same staging root behind identical path-boundary guards.
            match &artifact.inner_archive {
                Some(inner) => extract::extract_inner_archive(&staging, inner),
                None => Ok(()),
            }
        })
    };
    if let Err(e) = extract_result {
        cleanup(&staging)?;
        cleanup_file(archive_path)?;
        return Err(e);
    }

    // 4. Write the install record into staging.
    let record = InstallRecord {
        game_id: game.id.clone(),
        version: game.version.clone(),
        source_id: manifest.source_id.clone(),
        target: target_key.to_owned(),
        exec: artifact.exec.clone(),
        args: artifact.args.clone(),
        blake3: artifact.blake3.clone(),
        installed_at_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        compat: game.compat.clone(),
        first_launched: false,
    };
    std::fs::write(
        staging.join(INSTALL_RECORD_FILE),
        serde_json::to_vec_pretty(&record)?,
    )?;

    // Carry per-game library metadata (playtime, last_played_unix, favorites,
    // tags) across upgrades: boiler-meta.json lives inside the game directory
    // that is about to be replaced, so copy it into staging first. Best effort —
    // a missing or unreadable meta file never blocks an upgrade.
    let carried_meta = final_dir.join(crate::library::GAME_META_FILE);
    if carried_meta.is_file() {
        if let Ok(bytes) = std::fs::read(&carried_meta) {
            let _ = std::fs::write(staging.join(crate::library::GAME_META_FILE), bytes);
        }
    }

    // 5. Staged atomic swap with revision retention: move any existing install
    //    into `.revisions/<game_id>/<version>` (keeping it for rollback), then
    //    rename staging into place. Both renames are same-volume.
    let old_dir = games_root.join(format!(".old-{game_id}"));
    cleanup(&old_dir)?;
    if final_dir.exists() {
        std::fs::rename(&final_dir, &old_dir)?;
        if let Err(e) = retain_revision(games_root, &game_id, &version, &old_dir) {
            // Restore the previous install before surfacing the error so a
            // failed revision retention never leaves the game uninstalled.
            let _ = std::fs::rename(&old_dir, &final_dir);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&staging, &final_dir) {
        // Roll back: restore the previous install if we moved it aside.
        if old_dir.exists() {
            let _ = std::fs::rename(&old_dir, &final_dir);
        }
        return Err(CoreError::Io(e));
    }

    Ok(InstallResult {
        game_dir: final_dir,
        record,
    })
}

/// Install a single-file `"binary"` artifact (portable `.exe`, Linux ELF, or
/// AppImage): the file has already passed BLAKE3/SHA-256 verification by the
/// caller; here its declared `exec` path is validated against traversal and
/// absolute-path escapes, then the verified bytes are copied into staging at
/// that relative path. On unix the copy is made executable (0o755) so AppImages
/// and ELF binaries launch immediately.
fn install_binary_artifact(
    archive_path: &Path,
    staging: &Path,
    artifact: &TargetArtifact,
) -> Result<()> {
    // Same boundary rules as archive entries: reject `..`, absolute paths, and
    // Windows drive/root prefixes before touching the filesystem.
    let rel = extract::sanitize_entry_path(staging, &artifact.exec)?;
    if let Some(parent) = rel.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(archive_path, &rel)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&rel)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&rel, perms)?;
    }
    Ok(())
}

/// Move a replaced install into the revision store and prune old revisions so
/// at most [`MAX_RETAINED_REVISIONS`] per game are kept.
fn retain_revision(games_root: &Path, game_id: &str, version: &str, old_dir: &Path) -> Result<()> {
    let rev_root = games_root.join(REVISIONS_DIR).join(game_id);
    std::fs::create_dir_all(&rev_root)?;

    // A revision of the same version would be ambiguous; drop it first.
    cleanup(&rev_root.join(version))?;
    if let Err(e) = std::fs::rename(old_dir, rev_root.join(version)) {
        // Keep the old install reachable under its staging name on failure.
        return Err(CoreError::Io(e));
    }

    let mut revisions: Vec<PathBuf> = std::fs::read_dir(&rev_root)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    // Newest first by modification time; oldest beyond the cap are removed.
    revisions.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH)
    });
    while revisions.len() > MAX_RETAINED_REVISIONS {
        let oldest = revisions.remove(0);
        cleanup(&oldest)?;
    }
    Ok(())
}

/// Roll an installed game back to its most recent retained revision.
/// Returns the restored install record. Fails when no revision exists.
pub fn rollback_game(games_root: &Path, game_id: &str) -> Result<InstallRecord> {
    let game_id = sanitize_component(game_id)?;
    let rev_root = games_root.join(REVISIONS_DIR).join(&game_id);
    if !rev_root.is_dir() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no retained revisions to roll back for '{game_id}'"),
        )));
    }

    let mut revisions: Vec<PathBuf> = std::fs::read_dir(&rev_root)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    if revisions.is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no retained revisions to roll back for '{game_id}'"),
        )));
    }
    // Most recently modified revision wins.
    revisions.sort_by_key(|p| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH)
    });
    let chosen = revisions.last().expect("non-empty").clone();

    let record_path = chosen.join(INSTALL_RECORD_FILE);
    let record: InstallRecord = serde_json::from_slice(&std::fs::read(&record_path)?)?;

    // Atomic-ish swap: current install aside, revision into place.
    let final_dir = games_root.join(&game_id);
    let aside = games_root.join(format!(".rollback-old-{game_id}"));
    cleanup(&aside)?;
    if final_dir.exists() {
        std::fs::rename(&final_dir, &aside)?;
    }
    if let Err(e) = std::fs::rename(&chosen, &final_dir) {
        if aside.exists() {
            let _ = std::fs::rename(&aside, &final_dir);
        }
        return Err(CoreError::Io(e));
    }
    cleanup(&aside)?;

    Ok(record)
}

/// Read the install record for a game, if installed. Falls back to the
/// legacy `ogl-install.json` filename so pre-rename installs still load.
pub fn read_install_record(games_root: &Path, game_id: &str) -> Result<Option<InstallRecord>> {
    let dir = game_dir(games_root, game_id)?;
    for name in [INSTALL_RECORD_FILE, LEGACY_INSTALL_RECORD_FILE] {
        let path = dir.join(name);
        if path.exists() {
            let bytes = std::fs::read(&path)?;
            return Ok(Some(serde_json::from_slice(&bytes)?));
        }
    }
    Ok(None)
}

/// Mark a game as launched at least once (persists `first_launched = true`
/// into its install record, whether it lives in `boiler-install.json` or the
/// legacy `ogl-install.json`). Written atomically via tmp + rename. Fails when
/// the game is not installed.
pub fn mark_first_launched(games_root: &Path, game_id: &str) -> Result<()> {
    let safe_id = sanitize_component(game_id)?;
    let dir = games_root.join(&safe_id);
    let mut record_path = None;
    for name in [INSTALL_RECORD_FILE, LEGACY_INSTALL_RECORD_FILE] {
        let path = dir.join(name);
        if path.exists() {
            record_path = Some(path);
            break;
        }
    }
    let path = record_path.ok_or_else(|| {
        CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("game '{safe_id}' is not installed"),
        ))
    })?;
    let mut record: InstallRecord = serde_json::from_slice(&std::fs::read(&path)?)?;
    if record.first_launched {
        return Ok(());
    }
    record.first_launched = true;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&record)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// List installed games by scanning `games_root` for install records.
pub fn list_installed(games_root: &Path) -> Result<Vec<InstallRecord>> {
    let mut out = Vec::new();
    if !games_root.exists() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(games_root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        for name in [INSTALL_RECORD_FILE, LEGACY_INSTALL_RECORD_FILE] {
            let record_path = path.join(name);
            if record_path.exists() {
                let bytes = std::fs::read(&record_path)?;
                out.push(serde_json::from_slice(&bytes)?);
                break;
            }
        }
    }
    out.sort_by(|a, b| a.game_id.cmp(&b.game_id));
    Ok(out)
}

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

fn cleanup(path: &Path) -> Result<()> {
    if path.exists() {
        std::fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn cleanup_file(path: &Path) -> Result<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal manifest/game pair around one artifact.
    fn binary_manifest(exec: &str, blake3: &str) -> (RepoManifest, GameEntry) {
        let mut targets = std::collections::BTreeMap::new();
        targets.insert(
            "linux-x86_64".to_owned(),
            TargetArtifact {
                url: "https://mirror.invalid/game.AppImage".to_owned(),
                size: 7,
                blake3: blake3.to_owned(),
                sha256: None,
                archive: "binary".to_owned(),
                exec: exec.to_owned(),
                args: vec![],
                inner_archive: None,
                torrent_url: None,
                magnet_uri: None,
                infohash_v1: None,
                infohash_v2: None,
                web_seeds: vec![],
                mirrors: Vec::new(),
                availability: None,
            },
        );
        let game = GameEntry {
            id: "bin-game".to_owned(),
            title: "Binary Game".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec![],
            compat: None,
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            targets: targets.clone(),
        };
        let manifest = RepoManifest {
            version: 1,
            source_id: "bin-source".to_owned(),
            name: "Binary Source".to_owned(),
            games: vec![game.clone()],
        };
        (manifest, game)
    }

    #[test]
    fn binary_artifact_installs_verified_file_at_exec_path() {
        let dir = std::env::temp_dir().join("boiler-install-binary-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // A single-file portable executable: digest-verified, copied as-is.
        let payload = b"MZ-portable";
        let archive_path = dir.join("game.exe");
        std::fs::write(&archive_path, payload).expect("write artifact");
        let blake3 = crate::crypto::blake3_hex(payload);

        let (manifest, game) = binary_manifest("Game.bin", &blake3);
        let games_root = dir.join("games");
        let result =
            install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
                .expect("binary install");

        let installed =
            std::fs::read(games_root.join("bin-game").join("Game.bin")).expect("installed binary");
        assert_eq!(installed, payload);
        assert_eq!(result.record.exec, "Game.bin");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(games_root.join("bin-game").join("Game.bin"))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }

        // A tampered artifact fails digest verification before any copy.
        let (bad_manifest, bad_game) = binary_manifest("Game.bin", &"f".repeat(64));
        let err = install_from_archive(
            &dir.join("games2"),
            &bad_manifest,
            &bad_game,
            "linux-x86_64",
            &archive_path,
        )
        .expect_err("digest mismatch must fail");
        let _ = err;

        // Traversal/absolute exec paths are rejected by the same boundary rules.
        // A failed install cleans up its staging copy of the artifact, so each
        // iteration re-writes the payload before attempting the install.
        for bad_exec in ["../evil.exe", "/etc/passwd"] {
            std::fs::write(&archive_path, payload).expect("rewrite artifact");
            let (m, g) = binary_manifest(bad_exec, &blake3);
            let outcome =
                install_from_archive(&dir.join("games3"), &m, &g, "linux-x86_64", &archive_path);
            assert!(
                matches!(outcome, Err(CoreError::PathTraversal(_))),
                "bad exec {bad_exec:?} should be rejected, got {outcome:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reinstall_retains_revision_and_cleans_up_on_failure() {
        let dir = std::env::temp_dir().join("boiler-install-revision-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        let payload = b"revision-payload";
        let archive_path = dir.join("game.exe");
        std::fs::write(&archive_path, payload).expect("write artifact");
        let blake3 = crate::crypto::blake3_hex(payload);
        let (manifest, game) = binary_manifest("Game.bin", &blake3);
        let games_root = dir.join("games");

        // First install lands normally.
        install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
            .expect("first install");

        // Reinstalling replaces the game and retains the previous version as a
        // revision for rollback.
        std::fs::write(&archive_path, payload).expect("rewrite artifact");
        install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
            .expect("reinstall");
        let rev = games_root
            .join(REVISIONS_DIR)
            .join("bin-game")
            .join(game.version.clone());
        assert!(
            rev.is_dir(),
            "previous install should be retained as a revision"
        );

        // A failed reinstall (digest mismatch) must leave the current install
        // untouched and clean up staging/temp artifacts.
        let (_bad_manifest, bad_game) = binary_manifest("Game.bin", &"f".repeat(64));
        std::fs::write(&archive_path, payload).expect("rewrite artifact");
        assert!(install_from_archive(
            &games_root,
            &_bad_manifest,
            &bad_game,
            "linux-x86_64",
            &archive_path
        )
        .is_err());
        assert!(
            games_root
                .join("bin-game")
                .join(INSTALL_RECORD_FILE)
                .is_file(),
            "current install must survive a failed reinstall"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&games_root)
            .expect("read games root")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".old-") || n.starts_with(".staging"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no temp dirs should remain: {leftovers:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_component_rejects_traversal_and_separators() {
        for bad in ["", ".", "..", "a/b", "a\\b", "../x", "na\u{0}me"] {
            assert!(
                matches!(sanitize_component(bad), Err(CoreError::PathTraversal(_))),
                "should reject: {bad:?}"
            );
        }
        assert_eq!(sanitize_component("game-1").expect("valid"), "game-1");
    }

    #[test]
    fn install_record_round_trips_through_json() {
        let record = InstallRecord {
            game_id: "g".into(),
            version: "1.0.0".into(),
            source_id: "s".into(),
            target: "windows-x86_64".into(),
            exec: "Game.exe".into(),
            args: vec!["--fullscreen".into()],
            blake3: "ab".repeat(32),
            installed_at_unix: 1_700_000_000,
            compat: None,
            first_launched: false,
        };
        let json = serde_json::to_string(&record).expect("serialize");
        let back: InstallRecord = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.game_id, record.game_id);
        assert_eq!(back.blake3, record.blake3);
    }

    #[test]
    fn list_installed_skips_non_game_dirs() {
        let dir = std::env::temp_dir().join("boiler-install-list-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game-a")).expect("tmp");
        std::fs::create_dir_all(dir.join(".staging-x")).expect("tmp");
        std::fs::write(
			dir.join("game-a").join(INSTALL_RECORD_FILE),
			r#"{"game_id":"game-a","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
		)
		.expect("record");

        let installed = list_installed(&dir).expect("list");
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].game_id, "game-a");

        assert!(!verify_installed(&dir, "game-a").expect("verify")); // exec missing
        std::fs::write(dir.join("game-a").join("e"), b"x").expect("exec");
        assert!(verify_installed(&dir, "game-a").expect("verify"));

        uninstall_game(&dir, "game-a").expect("uninstall");
        assert!(!dir.join("game-a").exists());
        assert!(matches!(
            uninstall_game(&dir, "game-a"),
            Err(CoreError::Io(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_usage_report_breaks_down_dirs() {
        let dir = std::env::temp_dir().join("boiler-disk-usage-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game-a")).expect("tmp");
        std::fs::write(dir.join("game-a").join("big.bin"), vec![1u8; 2048]).expect("file");

        let usage = disk_usage_report(&dir, "game-a").expect("usage");
        assert_eq!(usage.game_id, "game-a");
        assert_eq!(usage.game_dir_bytes, 2048);
        assert_eq!(usage.prefix_bytes, 0);

        // Traversal ids are rejected.
        assert!(matches!(
            disk_usage_report(&dir, "../x"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_report_distinguishes_missing_record_and_exec() {
        let dir = std::env::temp_dir().join("boiler-install-report-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game-b")).expect("tmp");

        // No record at all.
        let report = verify_installed_report(&dir, "missing").expect("report");
        assert!(!report.installed && !report.record_ok && !report.healthy);
        assert_eq!(report.issues.len(), 1);

        // Record present but exec missing: installed with a repair hint.
        std::fs::write(
			dir.join("game-b").join(INSTALL_RECORD_FILE),
			r#"{"game_id":"game-b","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
		)
		.expect("record");
        let report = verify_installed_report(&dir, "game-b").expect("report");
        assert!(report.installed && report.record_ok);
        assert!(!report.exec_present && !report.healthy);
        assert_eq!(report.issues.len(), 1);

        std::fs::write(dir.join("game-b").join("e"), b"x").expect("exec");
        let report = verify_installed_report(&dir, "game-b").expect("report");
        assert!(report.healthy && report.issues.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_record_deserializes_without_first_launched() {
        // Legacy record shape (pre-first_launched) must still parse.
        let legacy: InstallRecord = serde_json::from_str(
            r#"{"game_id":"g","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
        )
        .expect("legacy record parses");
        assert!(!legacy.first_launched);

        // New records carry the flag explicitly.
        let modern: InstallRecord = serde_json::from_str(
            r#"{"game_id":"g","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0,"first_launched":true}"#,
        )
        .expect("modern record parses");
        assert!(modern.first_launched);
    }

    #[test]
    fn first_launched_is_skipped_when_false_and_persisted_when_true() {
        let base = InstallRecord {
            game_id: "g".into(),
            version: "1.0.0".into(),
            source_id: "s".into(),
            target: "t".into(),
            exec: "e".into(),
            args: vec![],
            blake3: "x".repeat(64),
            installed_at_unix: 0,
            compat: None,
            first_launched: false,
        };
        let json = serde_json::to_value(&base).expect("serialize");
        assert!(
            json.get("first_launched").is_none(),
            "false must be omitted"
        );

        let launched = InstallRecord {
            first_launched: true,
            ..base.clone()
        };
        let json = serde_json::to_value(&launched).expect("serialize");
        assert_eq!(json.get("first_launched"), Some(&serde_json::json!(true)));
    }

    #[test]
    fn mark_first_launched_persists_into_current_and_legacy_records() {
        let dir = std::env::temp_dir().join("boiler-first-launched-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game-new")).expect("tmp");
        std::fs::create_dir_all(dir.join("game-legacy")).expect("tmp");
        let record_json = |id: &str| {
            format!(
                r#"{{"game_id":"{id}","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}}"#
            )
        };
        std::fs::write(
            dir.join("game-new").join(INSTALL_RECORD_FILE),
            record_json("game-new"),
        )
        .expect("record");
        std::fs::write(
            dir.join("game-legacy").join(LEGACY_INSTALL_RECORD_FILE),
            record_json("game-legacy"),
        )
        .expect("record");

        mark_first_launched(&dir, "game-new").expect("mark new");
        mark_first_launched(&dir, "game-legacy").expect("mark legacy");

        let new_rec = read_install_record(&dir, "game-new")
            .expect("read")
            .expect("present");
        assert!(new_rec.first_launched);
        let legacy_rec = read_install_record(&dir, "game-legacy")
            .expect("read")
            .expect("present");
        assert!(legacy_rec.first_launched);
        // The flag round-trips through the rewritten file.
        let raw: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.join("game-new").join(INSTALL_RECORD_FILE)).expect("raw"),
        )
        .expect("json");
        assert_eq!(raw["first_launched"], serde_json::json!(true));

        // Unknown games and traversal ids are rejected.
        assert!(matches!(
            mark_first_launched(&dir, "missing"),
            Err(CoreError::Io(_))
        ));
        assert!(matches!(
            mark_first_launched(&dir, "../x"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
