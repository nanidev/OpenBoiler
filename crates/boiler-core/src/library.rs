//! Local game import and library metadata: manual entries for Linux binaries,
//! AppImages, native Windows `.exe` files, and Wine/Umu `.exe` imports
//! alongside catalog installs, plus
//! favorites, hidden flags, custom tags/collections, playtime tracking, and
//! offline-safe local icon/cover metadata. All persisted state is written
//! atomically (tmp + rename) as UTF-8 JSON.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::install::{self, sanitize_component};
use crate::runner;

/// How a locally imported game should be launched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalGameKind {
    /// Native executable (Linux binary or native build) spawned directly.
    Binary,
    /// AppImage: executed directly (must carry the executable bit on unix).
    AppImage,
    /// Windows `.exe` launched through Wine/Umu with an isolated prefix.
    WineExe,
    /// Native Windows `.exe` spawned directly (no Wine); runs from the
    /// executable's parent directory so relative data lookups resolve.
    #[serde(rename = "native-exe")]
    NativeExe,
}

/// A manually imported game entry stored in the local library index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalGameEntry {
    pub game_id: String,
    pub title: String,
    /// Path to the executable/binary/AppImage (absolute recommended).
    pub exec_path: String,
    pub kind: LocalGameKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Managed copy of the game icon/cover (see [`copy_icon`]); offline-safe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    pub imported_at_unix: u64,
}

/// Per-game library metadata shared by catalog installs and local imports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameMeta {
    /// Shown with a star in the library view.
    pub favorite: bool,
    /// Excluded from the default library listing (filter: hidden).
    pub hidden: bool,
    /// User-defined tags/collections.
    pub tags: Vec<String>,
    /// Accumulated playtime in seconds.
    pub play_seconds: u64,
    /// Unix timestamp of the most recent launch (0 = never launched).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub last_played_unix: u64,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Filename of the local-library index under the games root.
pub const LOCAL_LIBRARY_FILE: &str = ".local-library.json";
/// Filename of per-game metadata inside each game directory.
pub const GAME_META_FILE: &str = "boiler-meta.json";
/// Directory (under the games root) holding managed icon/cover copies.
pub const ICONS_DIR: &str = ".icons";

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Atomically write JSON to `path` (parent dirs created, tmp + rename).
fn atomic_write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn local_library_path(games_root: &Path) -> PathBuf {
    games_root.join(LOCAL_LIBRARY_FILE)
}

/// Load the local-library index (empty when absent).
pub fn load_local_library(games_root: &Path) -> Result<Vec<LocalGameEntry>> {
    let path = local_library_path(games_root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&text)?)
}

/// Persist the local-library index atomically.
pub fn save_local_library(games_root: &Path, entries: &[LocalGameEntry]) -> Result<()> {
    atomic_write_json(&local_library_path(games_root), entries)
}

/// Import a manual game entry (Linux binary, AppImage, or Wine/Umu .exe).
/// Validates the id and executable path, copies any icon into the managed
/// icons directory, and persists atomically. Fails on duplicate ids.
pub fn import_local_game(games_root: &Path, mut entry: LocalGameEntry) -> Result<LocalGameEntry> {
    let safe_id = sanitize_component(&entry.game_id)?;
    entry.game_id = safe_id.clone();

    if entry.exec_path.trim().is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("local game '{safe_id}' has an empty exec path"),
        )));
    }
    let exec = PathBuf::from(&entry.exec_path);
    if !exec.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "executable for local game '{safe_id}' not found: {}",
                exec.display()
            ),
        )));
    }

    // Reject ids that collide with installed games or existing local entries.
    if install::read_install_record(games_root, &safe_id)?.is_some() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("game '{safe_id}' is already installed from a catalog"),
        )));
    }
    let mut entries = load_local_library(games_root)?;
    if entries.iter().any(|e| e.game_id == safe_id) {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("local game '{safe_id}' is already imported"),
        )));
    }

    // Offline-safe icon: copy into the managed icons dir when provided.
    if let Some(icon) = entry.icon_path.as_deref().filter(|p| !p.trim().is_empty()) {
        match copy_icon(games_root, &safe_id, Path::new(icon))? {
            Some(managed) => entry.icon_path = Some(managed.to_string_lossy().into_owned()),
            None => entry.icon_path = None,
        }
    }

    if entry.imported_at_unix == 0 {
        entry.imported_at_unix = now_unix();
    }
    entries.push(entry.clone());
    save_local_library(games_root, &entries)?;
    Ok(entry)
}

/// Remove a local import (index entry + managed icon + metadata). Catalog
/// installs are untouched.
pub fn remove_local_game(games_root: &Path, game_id: &str) -> Result<()> {
    let safe_id = sanitize_component(game_id)?;
    let mut entries = load_local_library(games_root)?;
    let before = entries.len();
    entries.retain(|e| e.game_id != safe_id);
    if entries.len() == before {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("local game '{safe_id}' is not imported"),
        )));
    }
    save_local_library(games_root, &entries)?;

    // Drop the managed icon and any metadata for the entry.
    let icons = games_root.join(ICONS_DIR);
    if icons.is_dir() {
        for icon in std::fs::read_dir(&icons)?.filter_map(|e| e.ok()) {
            let stem_matches = icon
                .path()
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s == safe_id)
                .unwrap_or(false);
            if stem_matches {
                let _ = std::fs::remove_file(icon.path());
            }
        }
    }
    Ok(())
}

/// Copy an icon/cover file into the managed icons directory (atomic tmp +
/// rename). Returns `None` when the source path does not exist.
pub fn copy_icon(games_root: &Path, game_id: &str, src: &Path) -> Result<Option<PathBuf>> {
    if !src.is_file() {
        return Ok(None);
    }
    let safe_id = sanitize_component(game_id)?;
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 8)
        .unwrap_or("img");
    let dest_dir = games_root.join(ICONS_DIR);
    std::fs::create_dir_all(&dest_dir)?;
    let dest = dest_dir.join(format!("{safe_id}.{ext}"));
    let tmp = dest.with_extension("tmp");
    std::fs::copy(src, &tmp)?;
    std::fs::rename(&tmp, &dest)?;
    Ok(Some(dest))
}

/// Path of the per-game metadata file for an installed game directory.
fn meta_path(games_root: &Path, game_id: &str) -> Result<PathBuf> {
    let safe_id = sanitize_component(game_id)?;
    Ok(games_root.join(safe_id).join(GAME_META_FILE))
}

/// Read per-game metadata (defaults when absent).
pub fn read_meta(games_root: &Path, game_id: &str) -> Result<GameMeta> {
    let path = meta_path(games_root, game_id)?;
    if !path.exists() {
        return Ok(GameMeta::default());
    }
    let text = std::fs::read_to_string(&path)?;
    Ok(serde_json::from_str(&text)?)
}

/// Write per-game metadata atomically.
pub fn write_meta(games_root: &Path, game_id: &str, meta: &GameMeta) -> Result<()> {
    let path = meta_path(games_root, game_id)?;
    atomic_write_json(&path, meta)
}

/// Toggle the favorite flag; returns the updated metadata.
pub fn set_favorite(games_root: &Path, game_id: &str, favorite: bool) -> Result<GameMeta> {
    let mut meta = read_meta(games_root, game_id)?;
    meta.favorite = favorite;
    write_meta(games_root, game_id, &meta)?;
    Ok(meta)
}

/// Toggle the hidden flag; returns the updated metadata.
pub fn set_hidden(games_root: &Path, game_id: &str, hidden: bool) -> Result<GameMeta> {
    let mut meta = read_meta(games_root, game_id)?;
    meta.hidden = hidden;
    write_meta(games_root, game_id, &meta)?;
    Ok(meta)
}

/// Add a tag (case-insensitive dedupe); returns the updated metadata.
pub fn add_tag(games_root: &Path, game_id: &str, tag: &str) -> Result<GameMeta> {
    let tag = tag.trim();
    if tag.is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "tag must not be empty",
        )));
    }
    let mut meta = read_meta(games_root, game_id)?;
    if !meta.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
        meta.tags.push(tag.to_owned());
        write_meta(games_root, game_id, &meta)?;
    }
    Ok(meta)
}

/// Remove a tag (case-insensitive); returns the updated metadata.
pub fn remove_tag(games_root: &Path, game_id: &str, tag: &str) -> Result<GameMeta> {
    let mut meta = read_meta(games_root, game_id)?;
    meta.tags.retain(|t| !t.eq_ignore_ascii_case(tag));
    write_meta(games_root, game_id, &meta)?;
    Ok(meta)
}

/// Record a playtime session of `seconds` (clamped to >= 0); returns updated meta.
pub fn add_play_seconds(games_root: &Path, game_id: &str, seconds: u64) -> Result<GameMeta> {
    let mut meta = read_meta(games_root, game_id)?;
    meta.play_seconds = meta.play_seconds.saturating_add(seconds);
    write_meta(games_root, game_id, &meta)?;
    Ok(meta)
}

/// Stamp the "last played" timestamp for a launch. Called when a game process
/// is spawned so the library can show recency even before playtime accrues.
pub fn mark_played(games_root: &Path, game_id: &str) -> Result<GameMeta> {
    let mut meta = read_meta(games_root, game_id)?;
    meta.last_played_unix = now_unix();
    write_meta(games_root, game_id, &meta)?;
    Ok(meta)
}

/// A library row: catalog install record or local import, enriched with meta.
#[derive(Debug, Clone, Serialize)]
pub struct LibraryRow {
    #[serde(flatten)]
    pub source: LibrarySource,
    pub meta: GameMeta,
}

/// Which kind of entry a [`LibraryRow`] describes.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "entry_kind", rename_all = "lowercase")]
pub enum LibrarySource {
    Installed(install::InstallRecord),
    Local(LocalGameEntry),
}

/// List the unified library: catalog installs + local imports with metadata.
pub fn list_library(games_root: &Path) -> Result<Vec<LibraryRow>> {
    let mut rows = Vec::new();
    for record in install::list_installed(games_root)? {
        let meta = read_meta(games_root, &record.game_id).unwrap_or_default();
        rows.push(LibraryRow {
            source: LibrarySource::Installed(record),
            meta,
        });
    }
    for entry in load_local_library(games_root)? {
        let meta = read_meta(games_root, &entry.game_id).unwrap_or_default();
        rows.push(LibraryRow {
            source: LibrarySource::Local(entry),
            meta,
        });
    }
    rows.sort_by(|a, b| match (&a.source, &b.source) {
        (LibrarySource::Installed(x), LibrarySource::Installed(y)) => x.game_id.cmp(&y.game_id),
        (LibrarySource::Local(x), LibrarySource::Local(y)) => x.game_id.cmp(&y.game_id),
        (LibrarySource::Installed(_), LibrarySource::Local(_)) => std::cmp::Ordering::Less,
        (LibrarySource::Local(_), LibrarySource::Installed(_)) => std::cmp::Ordering::Greater,
    });
    Ok(rows)
}

/// Spawn a locally imported game: binaries/AppImages run directly; Wine/Umu
/// `.exe` entries run through `wine` with an isolated prefix under the games
/// root (created on demand).
pub fn launch_local_game(games_root: &Path, entry: &LocalGameEntry) -> Result<std::process::Child> {
    let exec = PathBuf::from(&entry.exec_path);
    if !exec.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "local game '{}' executable not found: {}",
                entry.game_id,
                exec.display()
            ),
        )));
    }

    let mut command = match entry.kind {
        // Native binaries, AppImages, and native Windows .exe files all run
        // directly from the executable's parent directory.
        LocalGameKind::Binary | LocalGameKind::AppImage | LocalGameKind::NativeExe => {
            #[cfg(unix)]
            if matches!(entry.kind, LocalGameKind::Binary | LocalGameKind::AppImage) {
                // Adopted/externally installed files may lack the executable
                // bit (downloads, copied AppImages): ensure 0o755 before spawn.
                use std::os::unix::fs::PermissionsExt as _;
                if let Ok(meta) = std::fs::metadata(&exec) {
                    let mut perms = meta.permissions();
                    if perms.mode() & 0o111 == 0 {
                        perms.set_mode(0o755);
                        let _ = std::fs::set_permissions(&exec, perms);
                    }
                }
            }
            let mut c = std::process::Command::new(&exec);
            c.args(&entry.args);
            c.current_dir(exec.parent().unwrap_or(Path::new("/")));
            c
        }
        LocalGameKind::WineExe => {
            let prefix = runner::isolated_prefix(games_root, &entry.game_id);
            std::fs::create_dir_all(&prefix)?;
            let mut c = std::process::Command::new("wine");
            c.arg(&exec).args(&entry.args);
            c.env("WINEPREFIX", &prefix);
            c
        }
    };
    for (key, value) in &entry.env {
        command.env(key, value);
    }
    // AppImage FUSE resilience: when /dev/fuse is unavailable the runtime's
    // self-mount fails; APPIMAGE_EXTRACT_AND_RUN=1 makes it extract to a temp
    // dir and run instead. Explicit entry env values take precedence.
    if matches!(entry.kind, LocalGameKind::AppImage)
        && !entry.env.contains_key("APPIMAGE_EXTRACT_AND_RUN")
    {
        if let Some(appimage_env) =
            runner::appimage_extract_and_run_env(&exec, runner::appimage_fuse_available())
        {
            for (key, value) in appimage_env {
                command.env(key, value);
            }
        }
    }
    let child = command.spawn()?;
    // Grant the game process permission to take foreground focus immediately
    // (no-op on non-Windows hosts).
    runner::allow_child_foreground(child.id());
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boiler-library-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        dir
    }

    fn sample_entry(id: &str, exec: &Path) -> LocalGameEntry {
        LocalGameEntry {
            game_id: id.to_owned(),
            title: format!("Local {id}"),
            exec_path: exec.to_string_lossy().into_owned(),
            kind: LocalGameKind::Binary,
            args: vec![],
            env: BTreeMap::new(),
            icon_path: None,
            imported_at_unix: 0,
        }
    }

    #[test]
    fn import_local_game_round_trips_and_rejects_duplicates() {
        let dir = tmp_dir("import");
        let exec = dir.join("mybin");
        std::fs::write(&exec, b"#!/bin/sh\n").expect("exec");

        let entry = import_local_game(&dir, sample_entry("local-one", &exec)).expect("import");
        assert_eq!(entry.game_id, "local-one");
        assert_ne!(entry.imported_at_unix, 0);

        // Persisted atomically: no tmp file left behind.
        assert!(!dir.join(".local-library.json.tmp").exists());

        let loaded = load_local_library(&dir).expect("load");
        assert_eq!(loaded.len(), 1);

        // Duplicate import fails with a typed error.
        let err = import_local_game(&dir, sample_entry("local-one", &exec)).unwrap_err();
        assert!(matches!(err, CoreError::Io(_)));

        // Traversal ids are rejected before any write.
        let mut evil = sample_entry("../escape", &exec);
        evil.game_id = "../escape".to_owned();
        assert!(matches!(
            import_local_game(&dir, evil),
            Err(CoreError::PathTraversal(_))
        ));

        remove_local_game(&dir, "local-one").expect("remove");
        assert!(load_local_library(&dir).expect("load").is_empty());
        let err = remove_local_game(&dir, "local-one").unwrap_err();
        assert!(matches!(err, CoreError::Io(_)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_requires_existing_executable() {
        let dir = tmp_dir("missing-exec");
        let mut entry = sample_entry("ghost", Path::new("/nonexistent/game.bin"));
        entry.exec_path = "/nonexistent/game.bin".to_owned();
        let err = import_local_game(&dir, entry).unwrap_err();
        assert!(matches!(err, CoreError::Io(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_favorites_tags_hidden_and_playtime() {
        let dir = tmp_dir("meta");

        // Absent metadata reads as defaults.
        assert_eq!(read_meta(&dir, "g").expect("meta"), GameMeta::default());

        set_favorite(&dir, "g", true).expect("fav");
        add_tag(&dir, "g", "Roguelike").expect("tag");
        add_tag(&dir, "g", "roguelike").expect("dedupe"); // case-insensitive dedupe
        add_play_seconds(&dir, "g", 3600).expect("play");

        let meta = read_meta(&dir, "g").expect("meta");
        assert!(meta.favorite);
        assert_eq!(meta.tags, vec!["Roguelike".to_owned()]);
        assert_eq!(meta.play_seconds, 3600);

        remove_tag(&dir, "g", "ROGUELIKE").expect("untag");
        assert!(read_meta(&dir, "g").expect("meta").tags.is_empty());

        set_hidden(&dir, "g", true).expect("hide");
        assert!(read_meta(&dir, "g").expect("meta").hidden);

        // Empty tags are rejected.
        assert!(add_tag(&dir, "g", "  ").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icon_copy_is_managed_and_offline_safe() {
        let dir = tmp_dir("icon");
        let src_dir = std::env::temp_dir().join("boiler-library-icon-src");
        let _ = std::fs::remove_dir_all(&src_dir);
        std::fs::create_dir_all(&src_dir).expect("tmp");
        let icon_src = src_dir.join("cover.png");
        std::fs::write(&icon_src, b"fake-png").expect("icon");

        let exec = dir.join("game");
        std::fs::write(&exec, b"x").expect("exec");
        let mut entry = sample_entry("iced", &exec);
        entry.icon_path = Some(icon_src.to_string_lossy().into_owned());

        let imported = import_local_game(&dir, entry).expect("import");
        let managed = PathBuf::from(imported.icon_path.as_deref().expect("icon copied"));
        assert!(managed.starts_with(dir.join(ICONS_DIR)));
        assert_eq!(std::fs::read(&managed).expect("copied"), b"fake-png");

        // Removing the import also drops the managed icon.
        remove_local_game(&dir, "iced").expect("remove");
        assert!(!managed.exists());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src_dir);
    }

    #[test]
    fn list_library_unifies_installed_and_local() {
        let dir = tmp_dir("unified");
        // A catalog-style install record.
        let game_dir = dir.join("cat-game");
        std::fs::create_dir_all(&game_dir).expect("dir");
        std::fs::write(
			game_dir.join(install::INSTALL_RECORD_FILE),
			r#"{"game_id":"cat-game","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
		)
		.expect("record");

        let exec = dir.join("local-bin");
        std::fs::write(&exec, b"x").expect("exec");
        import_local_game(&dir, sample_entry("loc-game", &exec)).expect("import");

        set_favorite(&dir, "cat-game", true).expect("fav");
        mark_played(&dir, "cat-game").expect("mark played");

        let rows = list_library(&dir).expect("library");
        assert_eq!(rows.len(), 2);
        assert!(matches!(&rows[0].source, LibrarySource::Installed(r) if r.game_id == "cat-game"));
        assert!(rows[0].meta.favorite);
        assert!(
            rows[0].meta.last_played_unix > 0,
            "last played stamp should persist"
        );
        assert!(matches!(&rows[1].source, LibrarySource::Local(e) if e.game_id == "loc-game"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
