use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::{extract, fetch, CompatMetadata, GameEntry, RepoManifest, TargetArtifact};

mod manage;
pub use manage::*;
#[cfg(test)]
mod tests;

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
