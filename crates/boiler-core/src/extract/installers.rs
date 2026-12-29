use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};

use super::archive::{ensure_parent, extract_tar_reader};
use super::sanitize_entry_path;

/// Locate a usable 7-Zip command-line binary (`7z` / `7za` / `7zz`) for safely
/// unpacking NSIS `.exe` installer containers. Checks PATH first, then the
/// standard install locations per OS. Returns `None` when 7-Zip is not
/// installed - callers surface that as "external installer" instead of failing
/// silently or executing the installer wizard.
pub fn find_sevenz() -> Option<PathBuf> {
    for program in ["7z", "7za", "7zz"] {
        if let Some(path) = crate::runner::find_on_path(program) {
            return Some(path);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(var) {
            for program in ["7z.exe", "7za.exe"] {
                candidates.push(PathBuf::from(&base).join("7-Zip").join(program));
            }
        }
    }
    #[cfg(unix)]
    for dir in [
        "/usr/bin",
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/snap/bin",
    ] {
        for program in ["7z", "7za", "7zz"] {
            candidates.push(Path::new(dir).join(program).to_path_buf());
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// True when the 7-Zip CLI is available for NSIS `.exe` unpacking. The catalog
/// UI uses this to decide whether `"nsis"` targets stay one-click installable
/// on this host or degrade to an external "Get Installer" link.
pub fn sevenz_available() -> bool {
    find_sevenz().is_some()
}

/// Remove any symlinks under `root` (recursively). 7-Zip can materialize
/// symlink entries from exotic containers; game content never needs them and
/// removing the links themselves (never following them) keeps the staging tree
/// strictly inside the sandbox.
fn strip_symlinks(root: &Path) -> std::io::Result<()> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            std::fs::remove_file(&path)?;
        } else if ft.is_dir() {
            strip_symlinks(&path)?;
        }
    }
    Ok(())
}

/// Unpack an NSIS `.exe` installer container into `dest` **without executing
/// it**: the verified installer bytes are treated purely as a data archive and
/// opened with the external 7-Zip CLI (`7z x`), which understands NSIS's
/// solid LZMA payload. This never runs third-party setup wizards - only a
/// sandboxed unpack into the staging directory.
///
/// Post-conditions enforced here:
/// - every symlink materialized by 7-Zip is removed (never followed);
/// - `$PLUGINSDIR` (installer scaffolding, not game content) is deleted;
/// - extraction failures surface as typed [`CoreError::Archive`] errors, and a
///   missing 7-Zip CLI is reported explicitly so the UI can fall back to an
///   external "Get Installer" link instead of a broken in-app install.
pub(super) fn extract_nsis(archive_path: &Path, dest: &Path) -> Result<()> {
    let sevenz = find_sevenz().ok_or_else(|| {
        CoreError::Archive(
            "NSIS installer unpacking requires the 7-Zip command-line tool \
         (install 7-Zip from https://www.7-zip.org, or download the game manually)"
                .to_owned(),
        )
    })?;
    let status = std::process::Command::new(&sevenz)
        .args(["x", "-y", "-bso0", "-bsp0"])
        .arg(format!("-o{}", dest.display()))
        .arg(archive_path)
        .status()
        .map_err(|e| {
            CoreError::Archive(format!("failed to run 7-Zip ({}): {e}", sevenz.display()))
        })?;
    if !status.success() {
        return Err(CoreError::Archive(format!(
            "7-Zip could not unpack NSIS installer {} (exit {status})",
            archive_path.display()
        )));
    }
    // Defense in depth: 7-Zip refuses `..` entries itself, but never trust an
    // external tool with the sandbox boundary - drop symlinks and installer
    // scaffolding before anything is installed from this tree.
    strip_symlinks(dest)?;
    let pluginsdir = dest.join("$PLUGINSDIR");
    if pluginsdir.is_dir() {
        std::fs::remove_dir_all(&pluginsdir)?;
    }
    Ok(())
}

/// Locate the `innoextract` CLI for safely unpacking InnoSetup `.exe` installer
/// containers. Checks PATH first, then OpenBoiler's own tools folder (beside
/// the running executable), then standard install locations per OS. Returns
/// `None` when innoextract is not installed - callers surface that as an
/// "external installer" fallback instead of executing the setup wizard.
pub fn find_innoextract() -> Option<PathBuf> {
    for program in ["innoextract", "innoextract.exe"] {
        if let Some(path) = crate::runner::find_on_path(program) {
            return Some(path);
        }
    }

    // OpenBoiler's bundled tools folder: <exe dir>/tools (plus the dev layout
    // where the binary sits in target/<profile>/ and tools/ lives at the root).
    if let Ok(exe) = std::env::current_exe() {
        let mut bases: Vec<PathBuf> = Vec::new();
        if let Some(dir) = exe.parent() {
            bases.push(dir.join("tools"));
            bases.push(dir.join("../../tools"));
        }
        for base in bases {
            for program in ["innoextract", "innoextract.exe"] {
                let candidate = base.join(program);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(base) = std::env::var(var) {
            let dir = Path::new(&base).join("innoextract");
            candidates.push(dir.join("innoextract.exe"));
        }
    }
    #[cfg(unix)]
    for dir in ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin"] {
        candidates.push(Path::new(dir).join("innoextract").to_path_buf());
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// True when the `innoextract` CLI is available for InnoSetup `.exe` unpacking.
/// The catalog UI uses this to decide whether `"inno"` targets stay one-click
/// installable on this host or degrade to an external "Get Installer" link.
pub fn innoextract_available() -> bool {
    find_innoextract().is_some()
}

/// Unpack an InnoSetup `.exe` installer container into `dest` **without
/// executing it**: the verified installer bytes are treated purely as a data
/// archive and opened with the external `innoextract` CLI. When innoextract is
/// not installed, a typed [`CoreError::Archive`] error tells the caller to fall
/// back to an external "Get Installer" link instead of running the wizard.
pub(super) fn extract_inno(archive_path: &Path, dest: &Path) -> Result<()> {
    let tool = find_innoextract().ok_or_else(|| {
        CoreError::Archive(
            "InnoSetup installer unpacking requires innoextract \
         (install it from https://dl.exkurtseeker.de/innoextract or download the game manually)"
                .to_owned(),
        )
    })?;
    let status = std::process::Command::new(&tool)
        .args(["--extract", "--output-dir"])
        .arg(dest)
        .arg(archive_path)
        .status()
        .map_err(|e| {
            CoreError::Archive(format!(
                "failed to run innoextract ({}): {e}",
                tool.display()
            ))
        })?;
    if !status.success() {
        return Err(CoreError::Archive(format!(
            "innoextract could not unpack InnoSetup installer {} (exit {status})",
            archive_path.display()
        )));
    }
    // Defense in depth: never trust an external tool with the sandbox boundary.
    strip_symlinks(dest)?;
    Ok(())
}

/// Extract a Debian `.deb` package into `dest` **without any external tools or
/// root privileges**: the outer `ar` container is parsed in pure Rust and its
/// `data.tar.*` payload member (`gz`/`xz`/`zst`/`bz2`/plain) is piped through
/// the exact same guarded tar extractor every other archive format uses, so
/// path traversal, symlink escapes, and hardlinks are rejected identically.
pub(super) fn extract_deb(archive_path: &Path, dest: &Path) -> Result<()> {
    use std::io::{Read as _, Seek as _};

    let mut file = std::fs::File::open(archive_path)?;
    let mut magic = [0u8; 8];
    match file.read_exact(&mut magic) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(CoreError::Archive(format!(
                "{} is truncated: not a valid .deb ar archive",
                archive_path.display()
            )));
        }
        Err(e) => return Err(CoreError::Io(e)),
    }
    if &magic != b"!<arch>\n" {
        return Err(CoreError::Archive(format!(
            "{} is not a valid .deb (missing '!<arch>\\n' ar header)",
            archive_path.display()
        )));
    }

    // Walk the ar member table until the data payload is found. Each member is
    // a 60-byte POSIX ar header followed by `size` bytes of data padded to an
    // even boundary; only `data.tar.*` matters for user-space game content.
    let mut header = [0u8; 60];
    loop {
        let pos = file.stream_position()?;
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(CoreError::Io(e)),
        }
        if &header[58..] != b"`\n" {
            return Err(CoreError::Archive(format!(
                "{}: corrupt ar member header at byte {pos}",
                archive_path.display()
            )));
        }
        // ar names are space-padded and conventionally end with '/': trim both.
        let raw_name = String::from_utf8_lossy(&header[..16])
            .trim()
            .trim_end_matches('/')
            .to_owned();
        let size_text = std::str::from_utf8(&header[48..58]).unwrap_or("").trim();
        let size: u64 = size_text.parse().map_err(|_| {
            CoreError::Archive(format!(
                "{}: bad ar member size '{size_text}'",
                archive_path.display()
            ))
        })?;

        if raw_name == "data.tar" || raw_name.starts_with("data.tar.") {
            let suffix = raw_name
                .strip_prefix("data.tar")
                .unwrap_or("")
                .trim_start_matches('.');
            // Seek back to the payload and hand it to the guarded tar reader.
            file.seek(std::io::SeekFrom::Start(pos + 60))?;
            let payload = file.take(size);
            return match suffix {
                "" => extract_tar_reader(payload, dest),
                "gz" => {
                    let decoder = flate2::read::GzDecoder::new(payload);
                    extract_tar_reader(decoder, dest)
                }
                "xz" => {
                    let decoder = xz2::read::XzDecoder::new(payload);
                    extract_tar_reader(decoder, dest)
                }
                "bz2" => {
                    let decoder = bzip2::read::BzDecoder::new(payload);
                    extract_tar_reader(decoder, dest)
                }
                "zst" => {
                    let decoder = zstd::stream::read::Decoder::new(payload)?;
                    extract_tar_reader(decoder, dest)
                }
                other => Err(CoreError::Archive(format!(
                    "{}: unsupported .deb data payload 'data.tar.{other}'",
                    archive_path.display()
                ))),
            };
        }

        // Skip the member payload (debian-binary, control.tar.*, etc.), padded to even size.
        let pad = size % 2;
        if file
            .seek(std::io::SeekFrom::Current((size + pad) as i64))
            .is_err()
        {
            return Err(CoreError::Archive(format!(
                "{}: truncated ar member '{raw_name}'",
                archive_path.display()
            )));
        }
    }
    Err(CoreError::Archive(format!(
        "{}: no data.tar.* payload found in .deb archive",
        archive_path.display()
    )))
}

/// Recursively copy a mounted disk image's contents into the sandboxed staging
/// directory. Every destination path goes through [`sanitize_entry_path`];
/// symlinks are never followed (a link escaping the mount is skipped, matching
/// the strip-symlinks policy applied to external-tool extractions).
#[cfg(target_os = "macos")]
fn copy_mounted_tree(src: &Path, dest: &Path) -> Result<()> {
    let entries = std::fs::read_dir(src)?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        // Never follow symlinks out of the mounted image.
        if std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = path
            .strip_prefix(src)
            .unwrap_or(Path::new(&name))
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let out_path = sanitize_entry_path(dest, &rel)?;
        let ft = std::fs::metadata(&path)?.file_type();
        if ft.is_dir() {
            std::fs::create_dir_all(&out_path)?;
            copy_mounted_tree(&path, &out_path)?;
        } else {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&path, &out_path)?;
        }
    }
    Ok(())
}

/// Drop guard that always detaches a mounted `.dmg`, even on error paths.
#[cfg(target_os = "macos")]
struct DmgMountGuard {
    mount: PathBuf,
}

#[cfg(target_os = "macos")]
impl Drop for DmgMountGuard {
    fn drop(&mut self) {
        let _ = std::process::Command::new("hdiutil")
            .args(["detach"])
            .arg(&self.mount)
            .arg("-force")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = std::fs::remove_dir_all(&self.mount);
    }
}

/// Mount a verified `.dmg` read-only via `hdiutil`, copy its contents into the
/// sandboxed staging directory behind [`sanitize_entry_path`] guards, and always
/// detach cleanly (Drop guard covers every error path). Never executes anything
/// inside the image.
#[cfg(target_os = "macos")]
pub(super) fn extract_dmg(archive_path: &Path, dest: &Path) -> Result<()> {
    let mount = std::env::temp_dir().join(format!(
        "boiler-dmg-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&mount)?;
    let guard = DmgMountGuard {
        mount: mount.clone(),
    };

    let status = std::process::Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount)
        .arg(archive_path)
        .status()
        .map_err(|e| CoreError::Archive(format!("failed to run hdiutil (mount): {e}")))?;
    if !status.success() {
        return Err(CoreError::Archive(format!(
            "hdiutil could not mount {} (exit {status})",
            archive_path.display()
        )));
    }

    copy_mounted_tree(&mount, dest)?;
    // The guard detaches the image here and on every early-return above.
    drop(guard);
    Ok(())
}

/// Unpack a Windows `.msi` package into `dest` **without running any setup UI**:
/// `msiexec /a` performs an administrative (extract-only) install of the
/// verified package into the staging directory. The redundant copy of the
/// source `.msi` that msiexec drops inside TARGETDIR is removed afterwards, and
/// symlinks are stripped as defense in depth - every surviving path stays under
/// `dest`.
#[cfg(target_os = "windows")]
pub(super) fn extract_msi(archive_path: &Path, dest: &Path) -> Result<()> {
    let target = std::fs::canonicalize(dest).unwrap_or_else(|_| dest.to_path_buf());
    // msiexec requires an absolute TARGETDIR; /qn keeps the administrative
    // unpack fully silent (no progress UI) for unattended installs.
    let status = std::process::Command::new("msiexec")
        .args(["/a"])
        .arg(archive_path)
        .args(["/qn", "TARGETDIR="])
        .arg(&target)
        .status()
        .map_err(|e| CoreError::Archive(format!("failed to run msiexec: {e}")))?;
    if !status.success() {
        return Err(CoreError::Archive(format!(
            "msiexec could not unpack {} (exit {status})",
            archive_path.display()
        )));
    }

    // Administrative installs copy the source .msi into TARGETDIR; it is pure
    // redundancy inside the staging tree, so drop any same-named file.
    if let Some(name) = archive_path.file_name() {
        remove_file_named_recursive(&target, name)?;
    }
    strip_symlinks(&target)?;
    Ok(())
}

/// Remove every regular file named `name` under `root` (bounded, symlink-safe).
#[cfg(target_os = "windows")]
fn remove_file_named_recursive(root: &Path, name: &std::ffi::OsStr) -> Result<()> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            remove_file_named_recursive(&path, name)?;
        } else if path.file_name() == Some(name) {
            let _ = std::fs::remove_file(&path);
        }
    }
    Ok(())
}

/// Extract a `.7z` container into `dest`. Pure-Rust decoder; every entry goes
/// through the exact same [`sanitize_entry_path`] destination-root boundary
/// check as zip/tar entries. The 7z format exposes no symlink/hardlink entry
/// types, so nothing link-like can materialize here.
pub(super) fn extract_7z(archive_path: &Path, dest: &Path) -> Result<()> {
    use sevenz_rust::SevenZReader;

    let mut reader = SevenZReader::open(archive_path, sevenz_rust::Password::empty())
        .map_err(|e| CoreError::Archive(format!("7z open failed: {e}")))?;
    // The decoder callback speaks `sevenz_rust::Error`; guard failures are
    // captured as the original `CoreError` (so zip-slip stays typed) and
    // re-raised after iteration stops.
    let mut failure: Option<CoreError> = None;
    reader
        .for_each_entries(|entry, mut data| {
            if failure.is_some() {
                return Ok(false); // stop at the first guard failure
            }
            let raw_name = entry.name().to_owned();
            let outcome = (|| -> Result<()> {
                let out_path = sanitize_entry_path(dest, &raw_name)?;
                if entry.is_directory() || raw_name.ends_with('/') || raw_name.ends_with('\\') {
                    std::fs::create_dir_all(&out_path)?;
                    return Ok(());
                }
                ensure_parent(&out_path)?;
                let mut out = std::fs::File::create(&out_path)?;
                std::io::copy(&mut data, &mut out)?;
                Ok(())
            })();
            if let Err(e) = outcome {
                failure = Some(e);
                return Ok(false);
            }
            Ok(true)
        })
        .map_err(|e| CoreError::Archive(format!("7z extraction failed: {e}")))?;
    match failure {
        Some(e) => Err(e),
        None => Ok(()),
    }
}
