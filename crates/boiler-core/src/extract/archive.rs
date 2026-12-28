use std::io::Read;
use std::path::Path;

use crate::error::{CoreError, Result};

use super::{create_internal_symlink, sanitize_entry_path, validate_link_target};

// Pure-Rust zip/tar container helpers shared by the dispatcher in `mod.rs`
// and the `.deb` unpacker in `installers.rs`. All entry writes go through
// [`sanitize_entry_path`] / [`validate_link_target`] guards.
/// True when the archive hint names a ZIP-family container. `.jar` files are
/// plain ZIP archives (Java just renamed them), so they must never fall through
/// to the tar extractor.
pub(super) fn is_zip_hint(hint: &str) -> bool {
    hint == "zip" || hint == "jar" || hint.ends_with(".zip") || hint.ends_with(".jar")
}

/// True when the file starts with a ZIP local-file/empty-archive/end-of-central-
/// directory magic header (`PK\x03\x04`, `PK\x05\x06`, or `PK\x06\x06`). Used as
/// a last-resort sniff so mislabeled archives still extract correctly.
pub(super) fn sniff_is_zip(archive_path: &Path) -> Result<bool> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(archive_path)?;
    let mut magic = [0u8; 4];
    match file.read_exact(&mut magic) {
        Ok(()) => {}
        // Shorter than a ZIP header: definitely not a ZIP container.
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(CoreError::Io(e)),
    }
    Ok(magic[..2] == *b"PK" && matches!(magic[2..], [0x03, 0x04] | [0x05, 0x06] | [0x06, 0x07]))
}

pub(super) fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

pub(super) fn extract_zip(archive_path: &Path, dest: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(archive_path)?)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();

        // Symlink entries (unix mode bits or the zip crate's own check): safe
        // internal targets are created as real links, anything absolute or
        // escaping the root is still rejected.
        #[cfg(unix)]
        let mode_link = {
            let mode = entry.unix_mode().unwrap_or(0);
            mode != 0 && (mode & 0o170000) == 0o120000
        };
        #[cfg(not(unix))]
        let mode_link = false;
        if mode_link || entry.is_symlink() {
            let mut target = String::new();
            entry.read_to_string(&mut target)?;
            validate_link_target(&raw_name, target.trim())?;
            let out_path = sanitize_entry_path(dest, &raw_name)?;
            ensure_parent(&out_path)?;
            create_internal_symlink(&out_path, target.trim())?;
            continue;
        }

        let out_path = sanitize_entry_path(dest, &raw_name)?;
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        ensure_parent(&out_path)?;
        let mut out = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;

        // Preserve the archive-declared unix mode (executable bit) so games
        // shipped as .zip still run on Linux/macOS hosts. Symlinks were
        // rejected above; setuid/sticky bits are masked off.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(mode) = entry.unix_mode() {
                let mut perms = std::fs::metadata(&out_path)?.permissions();
                perms.set_mode(mode & 0o777);
                std::fs::set_permissions(&out_path, perms)?;
            }
        }
    }
    Ok(())
}

pub(super) fn extract_tar_zst(archive_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let decoder = zstd::stream::read::Decoder::new(file)?;
    extract_tar_reader(decoder, dest)
}

pub(super) fn extract_tar_reader<R: Read>(reader: R, dest: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(reader);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let raw_name = entry.path()?.to_string_lossy().into_owned();

        // Hardlinks can alias arbitrary files outside the entry set: always reject.
        if entry.header().entry_type().is_hard_link() {
            return Err(CoreError::PathTraversal(format!(
                "{raw_name} (hard link in archive)"
            )));
        }

        // Symlinks: safe internal targets (macOS .framework bundles) extract as
        // real links; absolute or root-escaping targets stay rejected.
        if entry.header().entry_type().is_symlink() {
            let target = entry
                .link_name()
                .map_err(|e| CoreError::Archive(e.to_string()))?
                .ok_or_else(|| {
                    CoreError::PathTraversal(format!("{raw_name} (symlink without target)"))
                })?
                .to_string_lossy()
                .into_owned();
            validate_link_target(&raw_name, &target)?;
            let out_path = sanitize_entry_path(dest, &raw_name)?;
            ensure_parent(&out_path)?;
            create_internal_symlink(&out_path, &target)?;
            continue;
        }

        let out_path = sanitize_entry_path(dest, &raw_name)?;
        if entry.header().entry_type().is_dir() {
            std::fs::create_dir_all(&out_path)?;
            continue;
        }
        ensure_parent(&out_path)?;
        let mut out = std::fs::File::create(&out_path)?;
        std::io::copy(&mut entry, &mut out)?;

        // Preserve the executable bit on unix hosts. `Header::mode` errors only
        // on corrupted headers; skip mode restoration in that case.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(mode) = entry.header().mode() {
                let mut perms = std::fs::metadata(&out_path)?.permissions();
                perms.set_mode(mode & 0o777);
                std::fs::set_permissions(&out_path, perms)?;
            }
        }
    }
    Ok(())
}
