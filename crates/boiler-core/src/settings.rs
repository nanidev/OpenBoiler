//! Persistent user preferences and Portable Mode for OpenBoiler.
//!
//! [`AppSettings`] is the typed settings document persisted as JSON in
//! OpenBoiler's config directory (never requiring manual file edits — the UI
//! Settings view is the only supported editor). When a `portable.flag` file
//! exists next to the executable, Portable Mode activates and every data /
//! cache / install folder anchors relative to the binary instead of the
//! platform user directories.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Filename of the settings document (inside the config directory).
pub const SETTINGS_FILE: &str = "boiler-settings.json";

/// Filename checked next to the executable to activate Portable Mode.
pub const PORTABLE_FLAG: &str = "portable.flag";

/// Directory name created under a portable exe when Portable Mode is active.
pub const PORTABLE_DATA_DIR: &str = "boiler-data";

/// Hard upper bound for [`AppSettings::revision_retention`].
pub const MAX_RETENTION_SETTING: usize = 5;

/// Typed application settings persisted cleanly in OpenBoiler's config
/// directory. Every field is serde-defaulted so files written by older
/// versions keep loading unchanged (additive-only evolution).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Override for the installed-games root; `None` = platform default.
    pub games_root: Option<String>,
    /// `"dark"` or `"light"`.
    pub theme: String,
    /// `"comfortable"` or `"compact"` card density.
    pub density: String,
    /// Keep legacy OGL_* env + ogl-install.json fallbacks enabled.
    pub legacy_ogl_fallback: bool,
    /// Start the app directly in Big Picture Mode.
    pub start_big_picture: bool,
    /// Check configured feeds for updates on launch.
    pub auto_check_updates: bool,
    /// Previous revisions retained per game (clamped to `0..=5`).
    pub revision_retention: usize,
    /// Automatically prune excess revisions after upgrades / at startup.
    pub auto_prune_revisions: bool,
    /// Controller glyph style override: `"auto" | "xbox" | "playstation" | "nintendo"`.
    pub glyph_style: String,
    /// Analog stick deadzone (clamped to `0.15..=0.60`).
    pub stick_deadzone: f64,
    /// Enable the couch Select + Start quick-return chord.
    pub couch_chord_enabled: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            games_root: None,
            theme: "dark".to_owned(),
            density: "comfortable".to_owned(),
            legacy_ogl_fallback: true,
            start_big_picture: false,
            auto_check_updates: true,
            revision_retention: 3,
            auto_prune_revisions: true,
            glyph_style: "auto".to_owned(),
            stick_deadzone: 0.35,
            couch_chord_enabled: true,
        }
    }
}

impl AppSettings {
    /// Clamp user-editable ranges into their documented bounds so a hand-edited
    /// config file can never produce nonsense (retention `0..=5`, deadzone
    /// `0.15..=0.60`). Called on every load and save.
    pub fn normalize(&mut self) {
        if self.revision_retention > MAX_RETENTION_SETTING {
            self.revision_retention = MAX_RETENTION_SETTING;
        }
        if !self.stick_deadzone.is_finite() {
            self.stick_deadzone = 0.35;
        }
        self.stick_deadzone = self.stick_deadzone.clamp(0.15, 0.60);
        match self.glyph_style.as_str() {
            "auto" | "xbox" | "playstation" | "nintendo" => {}
            _ => self.glyph_style = "auto".to_owned(),
        }
        match self.theme.as_str() {
            "dark" | "light" => {}
            _ => self.theme = "dark".to_owned(),
        }
        match self.density.as_str() {
            "comfortable" | "compact" => {}
            _ => self.density = "comfortable".to_owned(),
        }
    }
}

/// The directory a portable install anchors to: the executable's folder, but
/// only when [`PORTABLE_FLAG`] exists there. `None` in normal (installed) mode.
pub fn portable_base() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    portable_base_in(exe.parent()?)
}

/// Testable core of [`portable_base`]: checks for the flag file beside `exe_dir`.
pub fn portable_base_in(exe_dir: &Path) -> Option<PathBuf> {
    if exe_dir.join(PORTABLE_FLAG).exists() {
        Some(exe_dir.to_path_buf())
    } else {
        None
    }
}

/// Settings document path. Portable Mode anchors it under `<exe>/boiler-data/`;
/// otherwise it lives beside the sources config so both honor the same env
/// overrides (`BOILER_SOURCES_CONFIG` / `OGL_SOURCES_CONFIG`).
pub fn settings_path() -> PathBuf {
    if let Some(base) = portable_base() {
        return base.join(PORTABLE_DATA_DIR).join(SETTINGS_FILE);
    }
    crate::sources::user_config_path().with_file_name(SETTINGS_FILE)
}

/// Load the settings document, falling back to normalized defaults when absent.
pub fn load_settings() -> AppSettings {
    load_settings_from(&settings_path())
}

/// Load a settings document from an explicit path (defaults when missing).
pub fn load_settings_from(path: &Path) -> AppSettings {
    let mut settings = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<AppSettings>(&text).ok())
        .unwrap_or_default();
    settings.normalize();
    settings
}

/// Atomically persist a settings document: write to a sibling temp file, then
/// rename into place so a crash never leaves a half-written config.
pub fn save_settings(settings: &AppSettings) -> crate::error::Result<()> {
    save_settings_to(&settings_path(), settings)
}

/// Persist a settings document to an explicit path (atomically).
pub fn save_settings_to(path: &Path, settings: &AppSettings) -> crate::error::Result<()> {
    let mut normalized = settings.clone();
    normalized.normalize();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&normalized)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Storage manager: breakdown + prune/clear operations over the games root
// ---------------------------------------------------------------------------

/// Byte-size breakdown of everything OpenBoiler keeps on disk under a games
/// root, surfaced by the Settings → Storage tab.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StorageReport {
    /// Active installed-game directories (excluding `.revisions` / staging).
    pub active_bytes: u64,
    /// Retained previous revisions under `.revisions/`.
    pub revisions_bytes: u64,
    /// Download cache: `.staging-*` archives/dirs plus the catalog cache.
    pub cache_bytes: u64,
    /// Games that currently retain at least one revision.
    pub games_with_revisions: usize,
    /// Total retained revision directories across all games.
    pub revision_count: usize,
}

/// Sum of file sizes under `dir` (best effort; unreadable entries count as 0).
fn dir_size(path: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = walkdir_entries(path) else {
        return 0;
    };
    for entry in entries {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Minimal recursive file walk (no external dependency): yields every file
/// under `root`, skipping symlinked directories to stay inside the boundary.
fn walkdir_entries(root: &Path) -> std::io::Result<Vec<std::fs::DirEntry>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                out.push(entry);
            }
        }
    }
    Ok(out)
}

/// Compute the storage breakdown for a games root. `catalog_cache` is optional
/// (the UI shell keeps it beside the sources config, outside the games root).
pub fn storage_report(games_root: &Path, catalog_cache: Option<&Path>) -> StorageReport {
    let mut report = StorageReport::default();
    let Ok(entries) = std::fs::read_dir(games_root) else {
        return report;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name == crate::install::REVISIONS_DIR {
            // Sum every retained revision directory.
            if let Ok(games) = std::fs::read_dir(&path) {
                for game in games.flatten() {
                    let mut count = 0;
                    if let Ok(revs) = std::fs::read_dir(game.path()) {
                        for rev in revs.flatten() {
                            count += 1;
                            report.revisions_bytes =
                                report.revisions_bytes.saturating_add(dir_size(&rev.path()));
                        }
                    }
                    if count > 0 {
                        report.games_with_revisions += 1;
                        report.revision_count += count;
                    }
                }
            }
        } else if name.starts_with(".staging-") || name.ends_with(".part") {
            // Download cache: staging archives, staging dirs, partial files.
            let size = if path.is_dir() {
                dir_size(&path)
            } else {
                dir_size_file(&path)
            };
            report.cache_bytes = report.cache_bytes.saturating_add(size);
        } else {
            report.active_bytes = report.active_bytes.saturating_add(dir_size(&path));
        }
    }
    if let Some(cache) = catalog_cache {
        report.cache_bytes = report.cache_bytes.saturating_add(dir_size(cache));
    }
    report
}

fn dir_size_file(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Delete retained revisions beyond `keep` per game (most recently modified
/// revisions win), returning the number of revision directories removed.
/// Mirrors [`crate::install::retain_revision`]'s ordering so manual pruning and
/// automatic retention agree on what "oldest" means.
pub fn prune_revisions(games_root: &Path, keep: usize) -> crate::error::Result<usize> {
    let rev_root = games_root.join(crate::install::REVISIONS_DIR);
    if !rev_root.exists() {
        return Ok(0);
    }
    let mut removed = 0usize;
    for game in std::fs::read_dir(&rev_root)? {
        let game = game?;
        if !game.path().is_dir() {
            continue;
        }
        let mut revisions: Vec<PathBuf> = std::fs::read_dir(game.path())?
            .flatten()
            .map(|e| e.path())
            .collect();
        // Oldest first by modification time (same key as retain_revision);
        // the path breaks ties deterministically when mtimes collide.
        revisions.sort_by_key(|p| {
            (
                std::fs::metadata(p)
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH),
                p.clone(),
            )
        });
        while revisions.len() > keep {
            let oldest = revisions.remove(0);
            if remove_dir_tree(&oldest).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// Delete every download-cache artifact under the games root (`.staging-*`
/// archives/dirs and `*.part` partial files), returning bytes reclaimed.
pub fn clear_download_cache(games_root: &Path) -> crate::error::Result<u64> {
    let mut freed = 0u64;
    let Ok(entries) = std::fs::read_dir(games_root) else {
        return Ok(0);
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(".staging-") || name.ends_with(".part")) {
            continue;
        }
        let path = entry.path();
        let size = if path.is_dir() {
            dir_size(&path)
        } else {
            dir_size_file(&path)
        };
        if remove_path_any(&path).is_ok() {
            freed = freed.saturating_add(size);
        }
    }
    Ok(freed)
}

/// Remove a file or directory tree (best-effort, no symlink following into
/// the tree: symlinked entries are unlinked, never traversed).
fn remove_path_any(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        remove_dir_tree(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn remove_dir_tree(path: &Path) -> std::io::Result<()> {
    if !path.is_symlink() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let child = entry.path();
            if child.is_dir() && !child.is_symlink() {
                remove_dir_tree(&child)?;
            } else {
                std::fs::remove_file(&child)?;
            }
        }
    }
    std::fs::remove_dir(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("boiler-settings-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_roundtrip_and_old_files_load() {
        let dir = tmpdir("roundtrip");
        let path = dir.join(SETTINGS_FILE);
        // A v1-era file missing every new field still loads with defaults.
        std::fs::write(&path, br#"{"games_root":null,"theme":"light","density":"compact","legacy_ogl_fallback":false}"#).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded.theme, "light");
        assert!(!loaded.legacy_ogl_fallback);
        assert_eq!(loaded.revision_retention, 3);
        assert!(loaded.auto_prune_revisions);
        assert!(loaded.couch_chord_enabled);
        assert!((loaded.stick_deadzone - 0.35).abs() < f64::EPSILON);

        // Save + reload preserves everything and normalizes on the way out.
        let settings = AppSettings {
            games_root: Some(r"C:\Games".to_owned()),
            revision_retention: 99,          // clamped to 5 on save
            stick_deadzone: 42.0,            // clamped to 0.60
            glyph_style: "bogus".to_owned(), // falls back to auto
            ..AppSettings::default()
        };
        save_settings_to(&path, &settings).unwrap();
        let reloaded = load_settings_from(&path);
        assert_eq!(reloaded.games_root.as_deref(), Some(r"C:\Games"));
        assert_eq!(reloaded.revision_retention, MAX_RETENTION_SETTING);
        assert!((reloaded.stick_deadzone - 0.60).abs() < f64::EPSILON);
        assert_eq!(reloaded.glyph_style, "auto");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn portable_flag_anchors_to_exe_dir() {
        let dir = tmpdir("portable");
        assert_eq!(portable_base_in(&dir), None);
        std::fs::write(dir.join(PORTABLE_FLAG), b"").unwrap();
        assert_eq!(portable_base_in(&dir), Some(dir.clone()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn storage_report_breaks_down_active_revisions_cache() {
        let dir = tmpdir("storage");
        // Active install: game-a/ with one 10-byte file.
        std::fs::create_dir_all(dir.join("game-a")).unwrap();
        std::fs::write(dir.join("game-a").join("data.bin"), vec![7u8; 10]).unwrap();
        // Revisions: .revisions/game-b/1.0.0 (6 bytes) + game-c/2.0.0 (4 bytes).
        let rev_b = dir
            .join(crate::install::REVISIONS_DIR)
            .join("game-b")
            .join("1.0.0");
        std::fs::create_dir_all(&rev_b).unwrap();
        std::fs::write(rev_b.join("old.bin"), vec![3u8; 6]).unwrap();
        let rev_c = dir
            .join(crate::install::REVISIONS_DIR)
            .join("game-c")
            .join("2.0.0");
        std::fs::create_dir_all(&rev_c).unwrap();
        std::fs::write(rev_c.join("old.bin"), vec![1u8; 4]).unwrap();
        // Download cache: a staging archive + a partial file.
        std::fs::write(dir.join(".staging-game-d-1.0.0.archive"), vec![9u8; 25]).unwrap();
        std::fs::write(dir.join("game-e.part"), vec![5u8; 5]).unwrap();

        let report = storage_report(&dir, None);
        assert_eq!(report.active_bytes, 10);
        assert_eq!(report.revisions_bytes, 10);
        assert_eq!(report.cache_bytes, 30);
        assert_eq!(report.games_with_revisions, 2);
        assert_eq!(report.revision_count, 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_keeps_newest_and_clear_cache_frees_bytes() {
        let dir = tmpdir("prune");
        let rev_root = dir.join(crate::install::REVISIONS_DIR).join("game-a");
        for (i, version) in ["1.0.0", "1.1.0", "1.2.0"].iter().enumerate() {
            let vdir = rev_root.join(version);
            std::fs::create_dir_all(&vdir).unwrap();
            std::fs::write(vdir.join("f.bin"), vec![1u8; 4]).unwrap();
            let _ = i; // creation order + name tiebreak keep ordering deterministic
        }
        // keep=1 → two oldest removed.
        assert_eq!(prune_revisions(&dir, 1).unwrap(), 2);
        assert!(!rev_root.join("1.0.0").exists());
        assert!(!rev_root.join("1.1.0").exists());
        assert!(rev_root.join("1.2.0").exists());

        // Download cache clear reclaims staging + partial bytes only.
        std::fs::write(dir.join(".staging-x-1.0.0.archive"), vec![2u8; 8]).unwrap();
        std::fs::write(dir.join("game-y.part"), vec![2u8; 3]).unwrap();
        std::fs::create_dir_all(dir.join("game-z")).unwrap();
        assert_eq!(clear_download_cache(&dir).unwrap(), 11);
        assert!(!dir.join(".staging-x-1.0.0.archive").exists());
        assert!(!dir.join("game-y.part").exists());
        assert!(dir.join("game-z").is_dir()); // active installs untouched
        std::fs::remove_dir_all(&dir).ok();
    }
}
