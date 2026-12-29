//! Per-game save backup & restore: timestamped local `.zip` snapshots with the
//! same path-boundary / symlink / zip-slip guards as [`crate::savesnap`]. No
//! cloud account or network access — backups are plain local zips stored under
//! `<games_root>/.saves-backups/<game_id>/`.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::install::sanitize_component;

/// Directory (under the games root) holding timestamped save backups.
pub const SAVES_BACKUP_DIR: &str = ".saves-backups";

/// Manifest entry recorded inside every backup zip for auditability.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupEntry {
    /// Path of the file inside the zip (`src<N>/<relative path>`).
    path: String,
    size: u64,
}

/// One source root archived into a backup: `index` addresses the zip prefix,
/// `root` is recorded for auditability only (restore never writes there).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupSource {
    index: usize,
    root: String,
}

/// Manifest stored as `boiler-saves.json` inside every backup zip.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupManifest {
    game_id: String,
    created_unix: i64,
    sources: Vec<BackupSource>,
    entries: Vec<BackupEntry>,
}

/// Outcome of a successful backup.
#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    /// Absolute path of the timestamped zip.
    pub zip_path: String,
    /// Number of save files archived.
    pub file_count: usize,
    /// Total bytes of archived save data.
    pub total_bytes: u64,
}

/// One listed backup (newest first from [`list_save_backups`]).
#[derive(Debug, Clone, Serialize)]
pub struct BackupListing {
    pub zip_path: String,
    pub created_unix: i64,
    pub file_count: usize,
    pub total_bytes: u64,
}

/// Conventional per-game save directories inside a game folder (case- and
/// platform-tolerant), matching [`crate::savesnap`]'s conventions.
const SAVE_DIR_NAMES: &[&str] = &["saves", "savegame", "savedata", "profile", "profiles"];

fn game_dir(games_root: &Path, game_id: &str) -> Result<PathBuf> {
    Ok(games_root.join(sanitize_component(game_id)?))
}

/// Collect save files under a directory: known save-directory names plus any
/// `*.sav`/`*.save`/`*.dat` files at the top level. Symlinks are skipped and
/// every nested file must canonicalize under `dir` (boundary guard).
fn collect_save_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue; // never follow symlinks out of the source root
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if ft.is_dir() && SAVE_DIR_NAMES.contains(&name.as_str()) {
            collect_recursive(dir, &path, &mut out)?;
        } else if ft.is_file()
            && (name.ends_with(".sav") || name.ends_with(".save") || name.ends_with(".dat"))
        {
            out.push(path);
        }
    }
    Ok(out)
}

fn collect_recursive(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            collect_recursive(root, &path, out)?;
        } else if ft.is_file() {
            // Boundary check: resolved path must stay under the source root.
            match path.canonicalize() {
                Ok(p) => {
                    if p.starts_with(&canonical_root) {
                        out.push(path);
                    }
                }
                Err(_) => continue,
            }
        }
    }
    Ok(())
}

/// Current unix timestamp (seconds), saturating at `i64` bounds.
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS` UTC stamp for backup filenames (no external date crate).
fn timestamp_stamp(unix: i64) -> String {
    let days = div_euclid(unix, 86_400);
    let secs = unix - days * 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

fn div_euclid(a: i64, b: i64) -> i64 {
    a.div_euclid(b)
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 → (y, m, d).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Resolve the source roots for a backup: the game directory plus any extra
/// user-configured save folders. Extra paths must exist and be directories;
/// they are archived read-only and never written to during restore.
fn resolve_sources(
    games_root: &Path,
    game_id: &str,
    extra_paths: &[String],
) -> Result<Vec<PathBuf>> {
    let dir = game_dir(games_root, game_id)?;
    if !dir.is_dir() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("game '{game_id}' is not installed"),
        )));
    }
    let mut sources = vec![dir];
    for extra in extra_paths {
        let path = PathBuf::from(extra.trim());
        if path.as_os_str().is_empty() {
            continue;
        }
        if !path.is_dir() {
            return Err(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("save folder not found: {}", path.display()),
            )));
        }
        sources.push(path);
    }
    Ok(sources)
}

/// Create a timestamped `.zip` backup of the game's save files (conventional
/// locations inside the game directory plus any user-configured `extra_paths`)
/// into `<games_root>/.saves-backups/<game_id>/`. Fails when there is nothing
/// to back up.
pub fn backup_game_saves(
    games_root: &Path,
    game_id: &str,
    extra_paths: &[String],
) -> Result<BackupInfo> {
    let safe = sanitize_component(game_id)?;
    let sources = resolve_sources(games_root, game_id, extra_paths)?;

    // Gather (source index, absolute path) pairs across every source root.
    let mut picked: Vec<(usize, PathBuf)> = Vec::new();
    for (index, root) in sources.iter().enumerate() {
        for file in collect_save_files(root)? {
            picked.push((index, file));
        }
    }
    if picked.is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no save files found for '{game_id}'"),
        )));
    }

    let backup_dir = games_root.join(SAVES_BACKUP_DIR).join(&safe);
    std::fs::create_dir_all(&backup_dir)?;
    let created = now_unix();
    let zip_path = backup_dir.join(format!("saves-{safe}-{}.zip", timestamp_stamp(created)));

    let mut manifest = BackupManifest {
        game_id: safe.clone(),
        created_unix: created,
        sources: sources
            .iter()
            .enumerate()
            .map(|(index, root)| BackupSource {
                index,
                root: root.to_string_lossy().into_owned(),
            })
            .collect(),
        entries: Vec::new(),
    };

    {
        let file = std::fs::File::create(&zip_path)?;
        let mut zw = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (index, path) in &picked {
            let root = &sources[*index];
            let rel = path.strip_prefix(root).unwrap_or(path);
            let name = format!(
                "src{}/{}/{}",
                index,
                safe,
                rel.to_string_lossy().replace('\\', "/")
            );
            zw.start_file(name.clone(), options)?;
            let mut data = std::fs::File::open(path)?;
            let mut buf = Vec::new();
            data.read_to_end(&mut buf)?;
            manifest.entries.push(BackupEntry {
                path: name,
                size: buf.len() as u64,
            });
            zw.write_all(&buf)?;
        }
        zw.start_file("boiler-saves.json", options)?;
        zw.write_all(serde_json::to_vec_pretty(&manifest)?.as_slice())?;
        zw.finish()?;
    }

    Ok(BackupInfo {
        zip_path: zip_path.to_string_lossy().into_owned(),
        file_count: manifest.entries.len(),
        total_bytes: manifest.entries.iter().map(|e| e.size).sum(),
    })
}

/// List available backups for a game, newest first.
pub fn list_save_backups(games_root: &Path, game_id: &str) -> Result<Vec<BackupListing>> {
    let safe = sanitize_component(game_id)?;
    let dir = games_root.join(SAVES_BACKUP_DIR).join(&safe);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("zip") {
            continue;
        }
        // Read the embedded manifest for accurate metadata; fall back to mtime.
        let (created, count, bytes) = match read_backup_manifest(&path) {
            Ok(Some(m)) => (
                m.created_unix,
                m.entries.len(),
                m.entries.iter().map(|e| e.size).sum(),
            ),
            _ => {
                let modified = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .map(|t| {
                        t.duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);
                (modified, 0, 0)
            }
        };
        out.push(BackupListing {
            zip_path: path.to_string_lossy().into_owned(),
            created_unix: created,
            file_count: count,
            total_bytes: bytes,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.created_unix));
    Ok(out)
}

fn read_backup_manifest(zip_path: &Path) -> Result<Option<BackupManifest>> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.name() == "boiler-saves.json" {
            let mut text = String::new();
            entry.read_to_string(&mut text)?;
            return Ok(serde_json::from_str::<BackupManifest>(&text).ok());
        }
    }
    Ok(None)
}

/// Restore a backup zip into the game directory. `zip_path` selects a specific
/// backup; `None` restores the newest one. Zip-slip protection is enforced by
/// [`crate::savesnap::import_save_snapshot`] (no absolute paths, no `..`, no
/// symlinks, every entry must resolve under the game directory).
pub fn restore_game_saves(
    games_root: &Path,
    game_id: &str,
    zip_path: Option<&str>,
) -> Result<Vec<String>> {
    let chosen = match zip_path.map(|p| p.trim()).filter(|p| !p.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => list_save_backups(games_root, game_id)?
            .into_iter()
            .next()
            .map(|b| PathBuf::from(b.zip_path))
            .ok_or_else(|| {
                CoreError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("no save backups found for '{game_id}'"),
                ))
            })?,
    };
    if !chosen.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("backup not found: {}", chosen.display()),
        )));
    }
    // The zip layout is `src<N>/<game_id>/<rel>`; strip the two leading
    // components so savesnap's game-dir-relative restore lands files correctly.
    let staging_dir = unique_staging_dir(games_root, game_id)?;
    std::fs::create_dir_all(&staging_dir)?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&chosen)?)?;
    let mut restored = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();
        if raw_name == "boiler-saves.json" || entry.is_dir() {
            continue;
        }
        // Zip-slip guard (mirrors savesnap::import_save_snapshot).
        if entry.is_symlink() || raw_name.is_empty() {
            return Err(CoreError::PathTraversal(raw_name));
        }
        let candidate = Path::new(&raw_name);
        if candidate.is_absolute()
            || candidate.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            })
        {
            return Err(CoreError::PathTraversal(raw_name));
        }
        // Expected layout: src<N>/<game_id>/<relative save path>.
        let rel = candidate
            .components()
            .skip(2)
            .collect::<std::path::PathBuf>();
        if rel.as_os_str().is_empty() {
            return Err(CoreError::PathTraversal(raw_name));
        }
        let out_path = staging_dir.join(&rel);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
            let canonical_root = staging_dir.canonicalize()?;
            let canonical_parent = parent.canonicalize()?;
            if !canonical_parent.starts_with(&canonical_root) {
                return Err(CoreError::PathTraversal(raw_name));
            }
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        std::fs::write(&out_path, &data)?;
        restored.push(rel.to_string_lossy().replace('\\', "/"));
    }

    // Merge the staged files into the game directory (overwrite on conflict).
    let dir = game_dir(games_root, game_id)?;
    std::fs::create_dir_all(&dir)?;
    merge_dirs(&staging_dir, &dir)?;
    let _ = std::fs::remove_dir_all(&staging_dir);
    Ok(restored)
}

fn unique_staging_dir(games_root: &Path, game_id: &str) -> Result<PathBuf> {
    let safe = sanitize_component(game_id)?;
    for i in 0..1000u32 {
        let dir = games_root.join(format!(".saves-restore-{safe}-{i}"));
        if !dir.exists() {
            return Ok(dir);
        }
    }
    Err(CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a restore staging directory",
    )))
}

/// Recursively copy `src` into `dst`, overwriting existing files. Symlinked
/// entries are skipped (never traversed or copied).
fn merge_dirs(src: &Path, dst: &Path) -> Result<()> {
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ft.is_dir() {
            std::fs::create_dir_all(&target)?;
            merge_dirs(&entry.path(), &target)?;
        } else if ft.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("boiler-saves-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("game-a").join("saves")).expect("tmp");
        std::fs::write(
            dir.join("game-a").join("saves").join("slot1.sav"),
            b"save-data-1",
        )
        .expect("save");
        std::fs::write(dir.join("game-a").join("global.dat"), b"top-level").expect("dat");
        dir
    }

    #[test]
    fn backup_then_restore_round_trips_saves() {
        let root = setup("roundtrip");
        let info = backup_game_saves(&root, "game-a", &[]).expect("backup");
        assert_eq!(info.file_count, 2);
        assert!(info.zip_path.ends_with(".zip"));
        assert!(Path::new(&info.zip_path).is_file());

        // Wipe saves, then restore the newest backup.
        std::fs::remove_dir_all(root.join("game-a").join("saves")).expect("wipe");
        std::fs::remove_file(root.join("game-a").join("global.dat")).expect("wipe2");
        let restored = restore_game_saves(&root, "game-a", None).expect("restore");
        assert!(!restored.is_empty());
        assert_eq!(
            std::fs::read(root.join("game-a").join("saves").join("slot1.sav")).expect("r"),
            b"save-data-1"
        );
        assert_eq!(
            std::fs::read(root.join("game-a").join("global.dat")).expect("r2"),
            b"top-level"
        );
        // Staging directory is cleaned up.
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".saves-restore-"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_includes_extra_save_folders_and_lists_newest_first() {
        let root = setup("extra");
        // A user-configured save folder outside the game directory.
        let extra = root.join("my-cloud-saves");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("profile.dat"), b"cloud-profile").expect("cloud");

        let info = backup_game_saves(&root, "game-a", &[extra.to_string_lossy().into_owned()])
            .expect("backup with extra");
        assert_eq!(info.file_count, 3); // slot1.sav + global.dat + profile.dat

        let listings = list_save_backups(&root, "game-a").expect("list");
        assert_eq!(listings.len(), 1);
        assert_eq!(listings[0].file_count, 3);

        // Restore brings conventional saves back; extra-folder files land in
        // the game dir under their relative name (never written to the source).
        std::fs::remove_dir_all(root.join("game-a").join("saves")).unwrap();
        let restored = restore_game_saves(&root, "game-a", None).expect("restore");
        assert!(restored.iter().any(|r| r.ends_with("slot1.sav")));
        assert_eq!(
            std::fs::read(extra.join("profile.dat")).expect("untouched"),
            b"cloud-profile"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_fails_without_saves_and_rejects_traversal_ids() {
        let root = setup("empty");
        std::fs::create_dir_all(root.join("game-empty")).expect("dir");
        assert!(backup_game_saves(&root, "game-empty", &[]).is_err());
        assert!(backup_game_saves(&root, "../escape", &[]).is_err());
        // Missing extra folder is a typed error.
        assert!(backup_game_saves(
            &root,
            "game-a",
            &[root.join("nope").to_string_lossy().into_owned()]
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_rejects_zip_slip_and_missing_backups() {
        use zip::{write::SimpleFileOptions, ZipWriter};

        let root = setup("slip");
        // Hand-crafted evil zip with the expected src<N>/<id>/ prefix layout.
        let evil_dir = root.join(SAVES_BACKUP_DIR).join("game-a");
        std::fs::create_dir_all(&evil_dir).unwrap();
        let evil = evil_dir.join("saves-game-a-20991231-235959.zip");
        {
            let file = std::fs::File::create(&evil).expect("zip");
            let mut zw = ZipWriter::new(file);
            zw.start_file(
                "src0/game-a/../../escaped.sav",
                SimpleFileOptions::default(),
            )
            .expect("start");
            zw.write_all(b"pwned").expect("write");
            zw.finish().expect("finish");
        }
        assert!(matches!(
            restore_game_saves(&root, "game-a", Some(&evil.to_string_lossy())),
            Err(CoreError::PathTraversal(_))
        ));
        assert!(!root.join("escaped.sav").exists());

        // No backups at all → typed NotFound.
        let root2 = setup("nobackup");
        assert!(restore_game_saves(&root2, "game-a", None).is_err());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }

    #[test]
    fn timestamp_stamp_formats_utc() {
        // 2026-02-14 03:04:05 UTC == 1771038245
        assert_eq!(timestamp_stamp(1_771_038_245), "20260214-030405");
        // Epoch itself.
        assert_eq!(timestamp_stamp(0), "19700101-000000");
    }
}
