use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, Result};

mod archive;
mod installers;

// Re-export the external-tool installer probes so `boiler_core::extract::*`
// keeps its historical flat API after the module split.
pub use installers::{find_innoextract, find_sevenz, innoextract_available, sevenz_available};

use archive::{extract_tar_reader, extract_tar_zst, extract_zip, is_zip_hint, sniff_is_zip};
#[cfg(target_os = "macos")]
use installers::extract_dmg;
#[cfg(target_os = "windows")]
use installers::extract_msi;
use installers::{extract_7z, extract_deb, extract_inno, extract_nsis};
/// Validate that an archive entry path is safe to join under `root`:
/// rejects absolute paths, Windows drive/root prefixes, and any `..` component.
pub fn sanitize_entry_path(root: &Path, entry_path: &str) -> Result<PathBuf> {
    if entry_path.is_empty() {
        return Err(CoreError::PathTraversal(entry_path.to_owned()));
    }
    let candidate = Path::new(entry_path);
    if candidate.is_absolute() {
        return Err(CoreError::PathTraversal(entry_path.to_owned()));
    }
    for comp in candidate.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::PathTraversal(entry_path.to_owned()))
            }
        }
    }

    // Belt-and-braces: the joined, normalized path must stay under `root`.
    let root_abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let joined = root_abs.join(candidate);
    let normalized = normalize(&joined);
    if !normalized.starts_with(&root_abs) {
        return Err(CoreError::PathTraversal(entry_path.to_owned()));
    }
    Ok(normalized)
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Validate a symlink target stored inside an archive.
///
/// Real cross-platform universal archives (e.g. `xonotic-0.8.6.zip`) bundle
/// macOS `.framework` symlinks like
/// `Xonotic.app/Contents/Frameworks/SDL2.framework/Headers -> Versions/Current/Headers`.
/// Those are benign *internal* links and must extract cleanly, while anything
/// absolute (`/`, `C:\`) or that resolves outside the extraction root stays
/// rejected exactly as before. Returns the sanitized target string when safe.
pub fn validate_link_target(link_path: &str, target: &str) -> Result<String> {
    if target.is_empty() {
        return Err(CoreError::PathTraversal(format!(
            "{link_path} (empty symlink target)"
        )));
    }
    let candidate = Path::new(target);
    // Absolute targets (POSIX `/`, Windows drive/root prefixes) are always rejected.
    if candidate.is_absolute() {
        return Err(CoreError::PathTraversal(format!(
            "{link_path} -> {target} (absolute symlink target)"
        )));
    }
    for comp in candidate.components() {
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            return Err(CoreError::PathTraversal(format!(
                "{link_path} -> {target} (absolute symlink target)"
            )));
        }
    }

    // Resolve the target lexically relative to the link's own directory and
    // require the result to stay strictly inside the archive root: a `..` that
    // pops past the first component (or an empty path) means the link escapes.
    let link_dir = Path::new(link_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let joined = link_dir.join(candidate);
    let mut resolved: Vec<PathBuf> = Vec::new();
    for comp in joined.components() {
        match comp {
            Component::Normal(part) => resolved.push(PathBuf::from(part)),
            Component::ParentDir => {
                if resolved.pop().is_none() {
                    return Err(CoreError::PathTraversal(format!(
                        "{link_path} -> {target} (symlink target escapes root)"
                    )));
                }
            }
            // Absolute/prefixed components were rejected above; anything else
            // (CurDir/RootDir) is treated as an escape for safety.
            other => {
                let _ = other;
                return Err(CoreError::PathTraversal(format!(
                    "{link_path} -> {target} (symlink target escapes root)"
                )));
            }
        }
    }
    if resolved.is_empty() {
        return Err(CoreError::PathTraversal(format!(
            "{link_path} -> {target} (symlink target escapes root)"
        )));
    }
    Ok(target.to_owned())
}

/// Create a symlink for an archive entry whose target was already validated by
/// [`validate_link_target`]. On Unix the relative link is created directly. On
/// Windows, unprivileged symlink creation usually fails with
/// `ERROR_PRIVILEGE_NOT_HELD` (1314) unless Developer Mode/Admin is enabled;
/// for benign internal links we skip cleanly instead of failing the whole
/// extraction (macOS `.framework` bundles are inert on Windows anyway).
pub(super) fn create_internal_symlink(out_path: &Path, target: &str) -> Result<()> {
    #[cfg(unix)]
    {
        if out_path.symlink_metadata().is_ok() {
            return Ok(()); // entry already present; nothing to do
        }
        std::os::unix::fs::symlink(target, out_path)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        if out_path.symlink_metadata().is_ok() {
            return Ok(());
        }
        match std::os::windows::fs::symlink_file(out_path, target) {
            Ok(()) => Ok(()),
            // 1314 = ERROR_PRIVILEGE_NOT_HELD (no Developer Mode/Admin): the
            // host simply cannot create symlinks unprivileged. 2/3 = the link
            // or its relative target cannot be resolved on this volume. These
            // links are inert metadata on Windows anyway, so skip cleanly
            // instead of failing a whole game extraction over one .framework
            // symlink (the target was already validated as internal).
            Err(e) if matches!(e.raw_os_error(), Some(1314) | Some(2) | Some(3)) => Ok(()),
            Err(e) => Err(CoreError::Io(e)),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (out_path, target);
        Ok(())
    }
}

/// Extract an archive file into `dest`, enforcing path boundaries and
/// rejecting symlinks/hardlinks. Format is inferred from the `archive` hint
/// (`zip`, `jar`, `tar`, `tar.gz`/`tgz`, `tar.zst`, `tar.xz`/`txz`,
/// `tar.bz2`/`tbz2`, `7z`, `nsis`, `deb`, `dmg`, `msi`, `inno`) with a
/// filename-suffix and magic-byte fallback. The explicit `nsis` hint unpacks
/// NSIS `.exe` installer containers with the external 7-Zip CLI (never by
/// executing the installer); `deb` parses the `ar` container in pure Rust;
/// `dmg` mounts read-only via `hdiutil` on macOS; `msi` runs an administrative
/// `msiexec /a` unpack on Windows; `inno` unpacks InnoSetup `.exe` installers
/// with the external `innoextract` CLI when present. Every format lands behind
/// the exact same [`sanitize_entry_path`] destination-root boundary checks.
/// `.jar` archives are ZIP containers, not tarballs. `"binary"` artifacts are
/// single portable executables/AppImages installed by [`crate::install`] and
/// never reach this function; the explicit error below is defense in depth.
pub fn extract_archive(archive_path: &Path, dest: &Path, archive_hint: &str) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let hint = archive_hint.to_ascii_lowercase();
    if hint == "binary" {
        return Err(CoreError::Archive(
            "'binary' artifacts are single portable executables and must be \
             installed directly, not archive-extracted"
                .to_owned(),
        ));
    }
    if hint == "nsis" {
        return extract_nsis(archive_path, dest);
    }
    if hint == "deb" || hint.ends_with(".deb") {
        return extract_deb(archive_path, dest);
    }
    if hint == "inno" {
        return extract_inno(archive_path, dest);
    }
    if hint == "dmg" || hint.ends_with(".dmg") {
        #[cfg(target_os = "macos")]
        {
            return extract_dmg(archive_path, dest);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (archive_path, dest);
            return Err(CoreError::Archive(
                "'.dmg' disk images can only be unpacked on macOS hosts; \
                 download the game manually or use another target build"
                    .to_owned(),
            ));
        }
    }
    if hint == "msi" || hint.ends_with(".msi") {
        #[cfg(target_os = "windows")]
        {
            return extract_msi(archive_path, dest);
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (archive_path, dest);
            return Err(CoreError::Archive(
                "'.msi' packages can only be unpacked on Windows hosts; \
                 download the game manually or use another target build"
                    .to_owned(),
            ));
        }
    }
    if is_zip_hint(&hint) || sniff_is_zip(archive_path)? {
        extract_zip(archive_path, dest)
    } else if hint.contains("zst") {
        extract_tar_zst(archive_path, dest)
    } else if hint == "7z" || hint.ends_with(".7z") {
        extract_7z(archive_path, dest)
    } else if hint.contains("xz") || hint == "txz" {
        let file = std::fs::File::open(archive_path)?;
        let decoder = xz2::read::XzDecoder::new(file);
        extract_tar_reader(decoder, dest)
    } else if hint.contains("bz2") || hint == "tbz2" {
        let file = std::fs::File::open(archive_path)?;
        let decoder = bzip2::read::BzDecoder::new(file);
        extract_tar_reader(decoder, dest)
    } else if hint.contains("gz") || hint == "tgz" {
        let file = std::fs::File::open(archive_path)?;
        let decoder = flate2::read::GzDecoder::new(file);
        extract_tar_reader(decoder, dest)
    } else if hint == "tar" || (!hint.is_empty() && hint != "auto") {
        let file = std::fs::File::open(archive_path)?;
        extract_tar_reader(file, dest)
    } else {
        // Fallback: sniff by filename suffix.
        let name = archive_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.ends_with(".zip") || name.ends_with(".jar") {
            extract_zip(archive_path, dest)
        } else if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
            extract_tar_zst(archive_path, dest)
        } else if name.ends_with(".7z") {
            extract_7z(archive_path, dest)
        } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
            let file = std::fs::File::open(archive_path)?;
            let decoder = xz2::read::XzDecoder::new(file);
            extract_tar_reader(decoder, dest)
        } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
            let file = std::fs::File::open(archive_path)?;
            let decoder = bzip2::read::BzDecoder::new(file);
            extract_tar_reader(decoder, dest)
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            let file = std::fs::File::open(archive_path)?;
            let decoder = flate2::read::GzDecoder::new(file);
            extract_tar_reader(decoder, dest)
        } else if name.ends_with(".tar") {
            let file = std::fs::File::open(archive_path)?;
            extract_tar_reader(file, dest)
        } else if name.ends_with(".deb") {
            extract_deb(archive_path, dest)
        } else if name.ends_with(".dmg") {
            #[cfg(target_os = "macos")]
            {
                extract_dmg(archive_path, dest)
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err(CoreError::Archive(format!(
                    "'.dmg' disk images can only be unpacked on macOS hosts: {}",
                    archive_path.display()
                )))
            }
        } else if name.ends_with(".msi") {
            #[cfg(target_os = "windows")]
            {
                extract_msi(archive_path, dest)
            }
            #[cfg(not(target_os = "windows"))]
            {
                Err(CoreError::Archive(format!(
                    "'.msi' packages can only be unpacked on Windows hosts: {}",
                    archive_path.display()
                )))
            }
        } else {
            Err(CoreError::Io(std::io::Error::other(format!(
                "unsupported archive format: {}",
                archive_path.display()
            ))))
        }
    }
}

/// Unpack a declared inner archive (e.g. `unvanquished_0.56.2/windows-amd64.zip`
/// inside the outer bundle) into the same staging root, behind the identical
/// path-boundary/symlink guards as any top-level artifact. The declared path is
/// resolved relative to the extraction root and must exist after the outer
/// archive has been extracted.
pub fn extract_inner_archive(staging: &Path, inner_rel: &str) -> Result<()> {
    let inner = sanitize_entry_path(staging, inner_rel)?;
    if !inner.is_file() {
        return Err(CoreError::Archive(format!(
            "declared inner archive not found after extraction: {inner_rel}"
        )));
    }
    // The inner archive's own format hint comes from its file extension.
    let hint = inner
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| "auto".to_owned());
    extract_archive(&inner, staging, &hint)
}

#[cfg(test)]
mod tests;
