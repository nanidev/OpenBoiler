//! Recursive folder scanning for bulk local-game import: discovers candidate
//! executables (Linux binaries, AppImages, Windows `.exe`), derives sensible
//! id/title/platform defaults from the file name and container directory, and
//! detects duplicates against the existing library before anything is imported.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{CoreError, Result};
use crate::library::{self, LocalGameEntry, LocalGameKind};

/// Maximum recursion depth for folder scans (protects against symlink loops
/// and pathological trees).
pub const MAX_SCAN_DEPTH: usize = 8;

/// A candidate found by [`scan_folder`], not yet imported.
#[derive(Debug, Clone, Serialize)]
pub struct ScanCandidate {
    /// Absolute path to the executable / AppImage.
    pub exec_path: String,
    /// Derived game id (sanitized file stem, lowercased).
    pub derived_id: String,
    /// Human-friendly title derived from the file name.
    pub derived_title: String,
    /// Launch kind inferred from extension and container directory.
    pub kind: LocalGameKind,
    /// True when a library entry with this id or exec path already exists.
    pub duplicate: bool,
    /// Why it is a duplicate (empty when not).
    pub duplicate_reason: String,
}

/// Recursively scan `root` for launchable games. Returns candidates sorted by
/// path; duplicates are flagged but never dropped so the caller can preview.
/// Duplicates are detected against the library at `games_root`.
pub fn scan_folder(root: &Path, games_root: &Path) -> Result<Vec<ScanCandidate>> {
    if !root.is_dir() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("scan root is not a directory: {}", root.display()),
        )));
    }

    let existing = existing_index(games_root)?;
    let mut out = Vec::new();
    scan_dir(root, 0, &existing, &mut out)?;
    out.sort_by(|a, b| a.exec_path.cmp(&b.exec_path));
    Ok(out)
}

fn existing_index(games_root: &Path) -> Result<ExistingIndex> {
    let mut ids = std::collections::BTreeSet::new();
    let mut execs = std::collections::BTreeSet::new();
    for record in crate::install::list_installed(games_root)? {
        ids.insert(record.game_id);
    }
    for entry in library::load_local_library(games_root)? {
        ids.insert(entry.game_id.clone());
        execs.insert(normalize_exec(&entry.exec_path));
    }
    Ok(ExistingIndex { ids, execs })
}

struct ExistingIndex {
    ids: std::collections::BTreeSet<String>,
    execs: std::collections::BTreeSet<String>,
}

fn normalize_exec(path: &str) -> String {
    // Canonicalize when possible (resolves `..`, case, and separator form);
    // fall back to a component-wise join for paths that do not exist yet.
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    // Strip the Windows verbatim prefix (`\\?\`) so both sides compare equal.
    let text: String = canonical.to_string_lossy().into_owned();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    text.replace('\\', "/").to_lowercase()
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    existing: &ExistingIndex,
    out: &mut Vec<ScanCandidate>,
) -> Result<()> {
    if depth > MAX_SCAN_DEPTH {
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        // Unreadable subdirectories are skipped, not fatal.
        Err(_) => return Ok(()),
    };

    for entry in entries.flatten() {
        let path = entry.path();
        // Never follow symlinks during scans (loop + escape protection).
        if std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();

        // macOS .app bundles: only Contents/MacOS holds the launchable Mach-O
        // binary; scan just that directory instead of the whole bundle.
        #[cfg(target_os = "macos")]
        if name.ends_with(".app") && path.is_dir() {
            scan_dir(&path.join("Contents/MacOS"), depth + 1, existing, out)?;
            continue;
        }

        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            scan_dir(&path, depth + 1, existing, out)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }

        let kind = classify(&name, &path);
        let Some(kind) = kind else { continue };

        let stem = Path::new(&name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        let derived_id = derive_id(&stem);
        let derived_title = derive_title(&stem);

        let exec_norm = normalize_exec(&path.to_string_lossy());
        let duplicate = existing.ids.contains(&derived_id) || existing.execs.contains(&exec_norm);
        let duplicate_reason = if existing.execs.contains(&exec_norm) {
            "executable already imported".to_owned()
        } else if existing.ids.contains(&derived_id) {
            format!("game id '{derived_id}' already exists")
        } else {
            String::new()
        };

        out.push(ScanCandidate {
            exec_path: path.to_string_lossy().into_owned(),
            derived_id,
            derived_title,
            kind,
            duplicate,
            duplicate_reason,
        });
    }
    Ok(())
}

/// True when `path` sits directly inside `<Name>.app/Contents/MacOS/`.
#[cfg(target_os = "macos")]
fn in_macos_bundle(path: &Path) -> bool {
    let Some(macos_dir) = path.parent() else {
        return false;
    };
    if macos_dir.file_name().map(|n| n != "MacOS").unwrap_or(true) {
        return false;
    }
    // Contents/<nothing>/.. chain: MacOS -> Contents -> <Name>.app
    let Some(bundle) = macos_dir.parent().and_then(|p| p.parent()) else {
        return false;
    };
    bundle
        .file_name()
        .map(|n| n.to_string_lossy().ends_with(".app"))
        .unwrap_or(false)
}

/// Classify a file as a launchable game by extension and container hints.
fn classify(name: &str, path: &Path) -> Option<LocalGameKind> {
    let lower = name.to_lowercase();

    // macOS .app bundles: the Mach-O binary inside Contents/MacOS has no
    // extension; treat any file there as a native launch target.
    #[cfg(target_os = "macos")]
    if in_macos_bundle(path) {
        return Some(LocalGameKind::Binary);
    }

    if lower.ends_with(".appimage") {
        return Some(LocalGameKind::AppImage);
    }
    if lower.ends_with(".exe") {
        // On Windows hosts there is no Wine: .exe files are native executables.
        if cfg!(target_os = "windows") {
            return Some(LocalGameKind::NativeExe);
        }
        // Elsewhere, .exe files (including inside Wine-prefix-like containers)
        // are launched via wine.
        let _ = path;
        return Some(LocalGameKind::WineExe);
    }
    None
}

/// Derive a sanitized game id from a file stem: lowercase, non-alphanumerics
/// collapsed to `-`, trimmed of leading/trailing separators.
pub fn derive_id(stem: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true; // swallow leading dashes
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "game".to_owned()
    } else {
        out
    }
}

/// Platform suffix tokens stripped from file stems before title derivation.
const PLATFORM_SUFFIXES: &[&str] = &[
    ".x86_64", "-x86_64", "_x86_64", ".win64", "-win64", "_win64", ".linux", "-linux", "_linux",
];

/// Derive a display title from a file stem: split on `-`/`_`, title-case words.
pub fn derive_title(stem: &str) -> String {
    let mut cleaned = stem.to_owned();
    // Strip platform suffixes in any separator form (.x86_64, -win64, _linux, …).
    loop {
        let lower = cleaned.to_lowercase();
        let matched = PLATFORM_SUFFIXES.iter().find(|s| lower.ends_with(*s));
        match matched {
            Some(suffix) => cleaned.truncate(cleaned.len() - suffix.len()),
            None => break,
        }
    }
    let cleaned = cleaned.replace(['-', '_'], " ");
    cleaned
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Build a [`LocalGameEntry`] from a scan candidate (id/title defaults applied,
/// no uniqueness check â€” the caller decides how to resolve duplicates).
pub fn entry_from_candidate(candidate: &ScanCandidate) -> LocalGameEntry {
    LocalGameEntry {
        game_id: candidate.derived_id.clone(),
        title: candidate.derived_title.clone(),
        exec_path: candidate.exec_path.clone(),
        kind: candidate.kind,
        args: Vec::new(),
        env: Default::default(),
        icon_path: None,
        imported_at_unix: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_ids_and_titles() {
        assert_eq!(derive_id("Super-Tux_Kart-1.4"), "super-tux-kart-1-4");
        assert_eq!(derive_id("--weird__name--"), "weird-name");
        assert_eq!(derive_id(""), "game");
        // Platform suffixes are stripped; version tokens keep their casing.
        assert_eq!(
            derive_title("teeworlds-0.7.5.4-x86_64"),
            "Teeworlds 0.7.5.4"
        );
        assert_eq!(derive_title("Game-win64"), "Game");
    }

    #[test]
    fn classifies_executables() {
        let dir = std::env::temp_dir().join(format!("boiler-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Game.exe");
        std::fs::write(&exe, b"").unwrap();
        let expected_exe_kind = if cfg!(target_os = "windows") {
            LocalGameKind::NativeExe
        } else {
            LocalGameKind::WineExe
        };
        assert_eq!(classify("Game.exe", &exe), Some(expected_exe_kind));

        let appimage = dir.join("Tool-1.0-x86_64.AppImage");
        std::fs::write(&appimage, b"").unwrap();
        assert_eq!(
            classify("Tool-1.0-x86_64.AppImage", &appimage),
            Some(LocalGameKind::AppImage)
        );

        let readme = dir.join("readme.txt");
        std::fs::write(&readme, b"").unwrap();
        assert_eq!(classify("readme.txt", &readme), None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scan_finds_candidates_and_flags_duplicates() {
        let root = std::env::temp_dir().join(format!("boiler-scan-root-{}", std::process::id()));
        let games_root =
            std::env::temp_dir().join(format!("boiler-scan-lib-{}", std::process::id()));
        std::fs::create_dir_all(root.join("nested/deep")).unwrap();
        std::fs::write(root.join("nested/deep/Alpha.exe"), b"").unwrap();
        std::fs::write(root.join("Beta.AppImage"), b"").unwrap();

        // Pre-import Alpha under its derived id so the scan flags it as a duplicate.
        library::import_local_game(
            &games_root,
            LocalGameEntry {
                game_id: derive_id("Alpha").as_str().into(),
                title: "Alpha".into(),
                exec_path: root
                    .join("nested/deep/Alpha.exe")
                    .to_string_lossy()
                    .into_owned(),
                kind: LocalGameKind::WineExe,
                args: vec![],
                env: Default::default(),
                icon_path: None,
                imported_at_unix: 0,
            },
        )
        .unwrap();

        let candidates = scan_folder(&root, &games_root).unwrap();
        assert_eq!(candidates.len(), 2, "{candidates:?}");
        let alpha = candidates
            .iter()
            .find(|c| c.derived_id == "alpha")
            .expect("alpha candidate present");
        let idx = library::load_local_library(&games_root).unwrap();
        assert!(!idx.is_empty(), "pre-import failed");
        assert_eq!(
            normalize_exec(&idx[0].exec_path),
            normalize_exec(&alpha.exec_path),
            "normalized exec paths differ: {:?} vs {:?}",
            idx[0].exec_path,
            alpha.exec_path
        );
        assert!(alpha.duplicate, "duplicate not flagged");
        assert!(!alpha.duplicate_reason.is_empty());
        let beta = candidates.iter().find(|c| c.derived_id == "beta").unwrap();
        assert!(!beta.duplicate);
        assert_eq!(beta.kind, LocalGameKind::AppImage);

        library::remove_local_game(&games_root, "alpha").ok();
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&games_root).ok();
    }
}
