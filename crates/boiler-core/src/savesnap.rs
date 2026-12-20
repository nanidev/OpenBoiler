//! Local save-game snapshots: zip export/import of a game's save directories
//! with strict path-boundary and symlink guards on both directions. No cloud
//! account or network access is required — snapshots are plain local zips.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::install::sanitize_component;

/// Conventional per-game save directories inside a game folder (case- and
/// platform-tolerant matching). Anything else under the game dir is ignored.
const SAVE_DIR_NAMES: &[&str] = &["saves", "savegame", "savedata", "profile", "profiles"];

/// A snapshot manifest entry recorded inside the zip for auditability.
#[derive(Debug, Clone, Serialize)]
struct SnapshotEntry {
    path: String,
    size: u64,
}

fn game_dir(games_root: &Path, game_id: &str) -> Result<PathBuf> {
    Ok(games_root.join(sanitize_component(game_id)?))
}

/// Collect save files under a game directory: known save-directory names plus
/// any `*.sav`/`*.save`/`*.dat` files at the top level. Symlinks are skipped.
fn collect_save_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        // Never follow symlinks out of the game directory.
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue;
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
            // Boundary check: resolved path must stay under the game dir.
            let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            let normalized = match path.canonicalize() {
                Ok(p) => p,
                Err(_) => continue,
            };
            if normalized.starts_with(&canonical_root) {
                out.push(path);
            }
        }
    }
    Ok(())
}

/// Export a zip snapshot of the game's save files into `dest_zip`.
/// Returns the list of archived relative paths. Fails when the game has no
/// save files (nothing to snapshot).
pub fn export_save_snapshot(
    games_root: &Path,
    game_id: &str,
    dest_zip: &Path,
) -> Result<Vec<String>> {
    let dir = game_dir(games_root, game_id)?;
    if !dir.is_dir() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("game '{game_id}' is not installed"),
        )));
    }

    let save_files = collect_save_files(&dir)?;
    if save_files.is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no save files found for '{game_id}'"),
        )));
    }

    let mut manifest_entries: Vec<SnapshotEntry> = Vec::new();
    {
        let file = std::fs::File::create(dest_zip)?;
        let mut zw = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        for path in &save_files {
            let rel = path.strip_prefix(&dir).unwrap_or(path);
            let name = rel.to_string_lossy().replace('\\', "/");
            zw.start_file(name.clone(), options)?;
            let mut data = std::fs::File::open(path)?;
            let mut buf = Vec::new();
            data.read_to_end(&mut buf)?;
            manifest_entries.push(SnapshotEntry {
                path: name,
                size: buf.len() as u64,
            });
            zw.write_all(&buf)?;
        }

        zw.start_file("boiler-snapshot.json", options)?;
        zw.write_all(serde_json::to_vec_pretty(&manifest_entries)?.as_slice())?;
        zw.finish()?;
    }

    Ok(manifest_entries.into_iter().map(|e| e.path).collect())
}

/// Import (restore) a snapshot zip into the game directory. Enforces the same
/// guards as archive extraction: no absolute paths, no `..`, no symlinks, and
/// every entry must resolve under the game directory (zip-slip protection).
pub fn import_save_snapshot(
    games_root: &Path,
    game_id: &str,
    src_zip: &Path,
) -> Result<Vec<String>> {
    let dir = game_dir(games_root, game_id)?;
    std::fs::create_dir_all(&dir)?;
    let canonical_root = dir.canonicalize()?;

    let mut archive = zip::ZipArchive::new(std::fs::File::open(src_zip)?)?;
    let mut restored = Vec::new();

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();

        if raw_name == "boiler-snapshot.json" {
            continue; // audit manifest, not save data
        }

        // Zip-slip guard: reject absolute paths, traversal, and links.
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

        let out_path = dir.join(candidate);
        // Belt-and-braces: the parent must canonicalize under the game dir.
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
            let canonical_parent = parent.canonicalize()?;
            if !canonical_parent.starts_with(&canonical_root) {
                return Err(CoreError::PathTraversal(raw_name));
            }
        }

        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        std::fs::write(&out_path, &data)?;
        restored.push(raw_name);
    }

    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boiler-savesnap-{name}"));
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
    fn export_then_import_round_trips_saves() {
        let root = setup("roundtrip");
        let zip_path = root.join("snapshot.zip");

        let files = export_save_snapshot(&root, "game-a", &zip_path).expect("export");
        assert!(files.contains(&"saves/slot1.sav".to_string()));
        assert!(files.iter().any(|f| f == "global.dat"));
        assert!(zip_path.is_file());

        // Wipe saves, then restore from the snapshot.
        std::fs::remove_dir_all(root.join("game-a").join("saves")).expect("wipe");
        let restored = import_save_snapshot(&root, "game-a", &zip_path).expect("import");
        assert!(!restored.is_empty());
        assert_eq!(
            std::fs::read(root.join("game-a").join("saves").join("slot1.sav")).expect("restored"),
            b"save-data-1"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn export_fails_without_saves_and_for_unknown_games() {
        let root = setup("empty");
        std::fs::create_dir_all(root.join("game-empty")).expect("dir");
        assert!(export_save_snapshot(&root, "game-empty", &root.join("e.zip")).is_err());
        assert!(export_save_snapshot(&root, "../escape", &root.join("e2.zip")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_rejects_zip_slip_entries() {
        use zip::{write::SimpleFileOptions, ZipWriter};

        let root = setup("slip");
        let evil = root.join("evil.zip");
        {
            let file = std::fs::File::create(&evil).expect("zip");
            let mut zw = ZipWriter::new(file);
            zw.start_file("../escaped.sav", SimpleFileOptions::default())
                .expect("start");
            zw.write_all(b"pwned").expect("write");
            zw.finish().expect("finish");
        }
        assert!(matches!(
            import_save_snapshot(&root, "game-a", &evil),
            Err(CoreError::PathTraversal(_))
        ));
        assert!(!root.join("escaped.sav").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
