use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::error::{CoreError, Result};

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
fn create_internal_symlink(out_path: &Path, target: &str) -> Result<()> {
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

/// True when the archive hint names a ZIP-family container. `.jar` files are
/// plain ZIP archives (Java just renamed them), so they must never fall through
/// to the tar extractor.
fn is_zip_hint(hint: &str) -> bool {
    hint == "zip" || hint == "jar" || hint.ends_with(".zip") || hint.ends_with(".jar")
}

/// True when the file starts with a ZIP local-file/empty-archive/end-of-central-
/// directory magic header (`PK\x03\x04`, `PK\x05\x06`, or `PK\x06\x06`). Used as
/// a last-resort sniff so mislabeled archives still extract correctly.
fn sniff_is_zip(archive_path: &Path) -> Result<bool> {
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
fn extract_nsis(archive_path: &Path, dest: &Path) -> Result<()> {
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
fn extract_inno(archive_path: &Path, dest: &Path) -> Result<()> {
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
fn extract_deb(archive_path: &Path, dest: &Path) -> Result<()> {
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
fn extract_dmg(archive_path: &Path, dest: &Path) -> Result<()> {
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
fn extract_msi(archive_path: &Path, dest: &Path) -> Result<()> {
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
fn extract_7z(archive_path: &Path, dest: &Path) -> Result<()> {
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

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn extract_zip(archive_path: &Path, dest: &Path) -> Result<()> {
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

fn extract_tar_zst(archive_path: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let decoder = zstd::stream::read::Decoder::new(file)?;
    extract_tar_reader(decoder, dest)
}

fn extract_tar_reader<R: Read>(reader: R, dest: &Path) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let root = std::env::temp_dir().join("boiler-extract-test");
        std::fs::create_dir_all(&root).expect("tmp");

        // Backslash-separated paths are only traversal/prefix constructs on
        // Windows; on unix hosts they are ordinary relative file names.
        let mut bad: Vec<&str> = vec!["../escape.txt", "a/../../escape.txt", "/etc/passwd"];
        if cfg!(windows) {
            bad.extend_from_slice(&[
                "..\\escape.txt",
                "C:\\Windows\\evil.dll",
                "\\\\server\\share\\evil.dll",
            ]);
        }
        for bad in bad {
            assert!(
                matches!(
                    sanitize_entry_path(&root, bad),
                    Err(CoreError::PathTraversal(_))
                ),
                "should reject: {bad}"
            );
        }

        let ok = sanitize_entry_path(&root, "bin/game.exe").expect("safe path");
        assert!(ok.starts_with(std::fs::canonicalize(&root).unwrap()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extracts_zip_and_rejects_symlink_entries() {
        use std::io::Write as _;
        use zip::{write::SimpleFileOptions, ZipWriter};

        let dir = std::env::temp_dir().join("boiler-extract-zip-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let archive_path = dir.join("game.zip");
        let dest = dir.join("out");

        // Build a valid zip with a nested file.
        {
            let file = std::fs::File::create(&archive_path).expect("create zip");
            let mut zw = ZipWriter::new(file);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("bin/game.exe", opts).expect("start file");
            zw.write_all(b"MZ-fake-binary").expect("write");
            zw.finish().expect("finish zip");
        }

        extract_archive(&archive_path, &dest, "zip").expect("extract zip");
        let extracted = std::fs::read(dest.join("bin/game.exe")).expect("extracted file");
        assert_eq!(extracted, b"MZ-fake-binary");

        // A zip containing a traversal entry must be rejected at extraction.
        let evil_path = dir.join("evil.zip");
        {
            let file = std::fs::File::create(&evil_path).expect("create evil zip");
            let mut zw = ZipWriter::new(file);
            zw.start_file("../evil.txt", SimpleFileOptions::default())
                .expect("writer allows the name");
            zw.write_all(b"pwned").expect("write");
            zw.finish().expect("finish evil zip");
        }
        let evil_dest = dir.join("evil-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "zip"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn extracts_zip_preserving_executable_bit() {
        use std::io::Write as _;
        use zip::{write::SimpleFileOptions, ZipWriter};

        let dir = std::env::temp_dir().join("boiler-extract-zipmode-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let archive_path = dir.join("game.zip");
        let dest = dir.join("out");

        {
            let file = std::fs::File::create(&archive_path).expect("create zip");
            let mut zw = ZipWriter::new(file);
            // A Linux/macOS game shipped as .zip: the launcher must stay +x.
            let opts = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o755);
            zw.start_file("Xonotic/xonotic.sh", opts)
                .expect("start file");
            zw.write_all(b"#!/bin/sh\n").expect("write");
            zw.finish().expect("finish zip");
        }

        extract_archive(&archive_path, &dest, "zip").expect("extract zip");

        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dest.join("Xonotic/xonotic.sh"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_target_validation_allows_internal_and_rejects_escapes() {
        // Benign macOS .framework-style internal relative symlink.
        assert_eq!(
            validate_link_target(
                "Foo.app/Contents/Frameworks/Bar.framework/Headers",
                "Versions/Current/Headers"
            )
            .expect("internal link"),
            "Versions/Current/Headers"
        );
        // Internal links may use `..` as long as they stay inside the root.
        assert!(validate_link_target("a/b/c/link", "../sibling").is_ok());
        // "Foo/Bar" + "../../inside" resolves to "<root>/inside": still internal.
        assert!(validate_link_target("Foo/Bar/link", "../../inside").is_ok());

        // Drive-letter/UNC targets are only absolute on Windows; on unix hosts
        // they parse as ordinary relative names.
        let mut bad: Vec<&str> = vec!["/etc/passwd"];
        if cfg!(windows) {
            bad.extend_from_slice(&["C:\\Windows\\evil.dll", "\\\\server\\share"]);
        }
        for bad in bad {
            assert!(
                matches!(
                    validate_link_target("Foo/bar", bad),
                    Err(CoreError::PathTraversal(_))
                ),
                "should reject absolute target: {bad}"
            );
        }
        // Relative traversal past the extraction root stays rejected.
        for bad in ["../../../escape", "../../../../out"] {
            assert!(
                matches!(
                    validate_link_target("Foo/Bar/link", bad),
                    Err(CoreError::PathTraversal(_))
                ),
                "should reject escaping target: {bad}"
            );
        }
    }

    #[test]
    fn zip_with_internal_framework_symlink_extracts_cleanly() {
        use std::io::Write as _;
        use zip::{write::SimpleFileOptions, ZipWriter};

        let dir = std::env::temp_dir().join("boiler-extract-internal-link-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let archive_path = dir.join("game.zip");
        let dest = dir.join("out");

        {
            let file = std::fs::File::create(&archive_path).expect("create zip");
            let mut zw = ZipWriter::new(file);
            // A real file the framework link eventually points at.
            let opts = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .unix_permissions(0o644);
            zw.start_file(
                "Foo.app/Contents/Frameworks/Bar.framework/Versions/A/lib",
                opts,
            )
            .expect("start file");
            zw.write_all(b"framework-bytes").expect("write");
            // The benign internal symlink: Headers -> Versions/A. `add_symlink`
            // stamps the S_IFLNK mode bits that `unix_permissions()` masks off.
            zw.add_symlink(
                "Foo.app/Contents/Frameworks/Bar.framework/Headers",
                "Versions/A",
                SimpleFileOptions::default(),
            )
            .expect("add symlink");
            zw.finish().expect("finish zip");
        }

        // Extraction must succeed on every platform: unix creates the real
        // relative link; Windows skips unprivileged links without failing.
        extract_archive(&archive_path, &dest, "zip").expect("internal symlink extracts");
        #[cfg(unix)]
        let link = dest.join("Foo.app/Contents/Frameworks/Bar.framework/Headers");
        #[cfg(unix)]
        {
            assert!(
                link.symlink_metadata().is_ok(),
                "symlink entry materialized"
            );
            let target = std::fs::read_link(&link).expect("read link");
            assert_eq!(target, std::path::Path::new("Versions/A"));
        }
        #[cfg(windows)]
        {
            // The regular framework file next to the link always extracts; the
            // link itself materializes only on privileged/Developer-Mode hosts.
            let lib = dest.join("Foo.app/Contents/Frameworks/Bar.framework/Versions/A/lib");
            assert_eq!(
                std::fs::read(&lib).expect("framework file"),
                b"framework-bytes"
            );
        }

        // An escaping symlink in the same position must still be rejected.
        let evil_path = dir.join("evil-link.zip");
        {
            let file = std::fs::File::create(&evil_path).expect("create evil zip");
            let mut zw = ZipWriter::new(file);
            zw.add_symlink(
                "Foo/escape",
                "../../../../evil",
                SimpleFileOptions::default(),
            )
            .expect("add evil symlink");
            zw.finish().expect("finish evil zip");
        }
        let evil_dest = dir.join("evil-link-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "zip"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tar_internal_symlink_extracts_and_escaping_is_rejected() {
        use tar::{Builder, EntryType, Header};

        let dir = std::env::temp_dir().join("boiler-extract-tar-link-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // Benign internal symlink.
        let archive_path = dir.join("game.tar");
        {
            let file = std::fs::File::create(&archive_path).expect("create tar");
            let mut builder = Builder::new(file);
            let mut header = Header::new_gnu();
            header
                .set_path("Foo.app/Frameworks/Bar.framework/Headers")
                .unwrap();
            header.set_entry_type(EntryType::Symlink);
            header.set_link_name("Versions/A").unwrap();
            #[cfg(unix)]
            header.set_mode(0o777);
            header.set_size(0);
            builder
                .append_data(
                    &mut header,
                    "Foo.app/Frameworks/Bar.framework/Headers",
                    &mut std::io::Cursor::new([]),
                )
                .expect("append symlink");
            builder.finish().expect("finish tar");
        }
        let dest = dir.join("out");
        extract_archive(&archive_path, &dest, "tar").expect("internal tar symlink extracts");

        // Escaping symlink must be rejected.
        let evil_path = dir.join("evil.tar");
        {
            let file = std::fs::File::create(&evil_path).expect("create evil tar");
            let mut builder = Builder::new(file);
            let mut header = Header::new_gnu();
            header.set_path("Foo/escape").unwrap();
            header.set_entry_type(EntryType::Symlink);
            header.set_link_name("../../../../evil").unwrap();
            #[cfg(unix)]
            header.set_mode(0o777);
            header.set_size(0);
            builder
                .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
                .expect("append");
            builder.finish().expect("finish evil tar");
        }
        let evil_dest = dir.join("evil-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "tar"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_tar_gz_with_exec_bit() {
        use tar::{Builder, Header};

        let dir = std::env::temp_dir().join("boiler-extract-targz-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let archive_path = dir.join("game.tar.gz");

        {
            let file = std::fs::File::create(&archive_path).expect("create tar.gz");
            let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            {
                let mut builder = Builder::new(&mut gz);
                let mut header = Header::new_gnu();
                header.set_path("bin/game").expect("set path");
                header.set_size(4);
                #[cfg(unix)]
                header.set_mode(0o755);
                header.set_entry_type(tar::EntryType::Regular);
                builder
                    .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([0u8; 4]))
                    .expect("append");
                builder.finish().expect("finish tar");
            }
            gz.finish().expect("finish gz");
        }

        let dest = dir.join("out");
        extract_archive(&archive_path, &dest, "tar.gz").expect("extract tar.gz");
        assert_eq!(
            std::fs::read(dest.join("bin/game")).expect("file"),
            [0u8; 4]
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dest.join("bin/game"))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_7z_and_rejects_traversal() {
        use sevenz_rust::{SevenZArchiveEntry, SevenZWriter};

        let dir = std::env::temp_dir().join("boiler-extract-7z-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // Build a valid 7z with a nested file.
        let archive_path = dir.join("game.7z");
        {
            let mut zw = SevenZWriter::create(&archive_path).expect("create 7z");
            let mut entry = SevenZArchiveEntry::new();
            entry.name = "bin/game.exe".to_owned();
            entry.has_stream = true;
            zw.push_archive_entry(
                entry,
                Some(std::io::Cursor::new(b"7z-fake-binary".as_slice())),
            )
            .expect("push file");
            zw.finish().expect("finish 7z");
        }

        let dest = dir.join("out");
        extract_archive(&archive_path, &dest, "7z").expect("extract 7z");
        assert_eq!(
            std::fs::read(dest.join("bin/game.exe")).expect("extracted file"),
            b"7z-fake-binary"
        );

        // A 7z containing a traversal entry must be rejected at extraction.
        let evil_path = dir.join("evil.7z");
        {
            let mut zw = SevenZWriter::create(&evil_path).expect("create evil 7z");
            let mut entry = SevenZArchiveEntry::new();
            entry.name = "../evil.txt".to_owned();
            entry.has_stream = true;
            zw.push_archive_entry(entry, Some(std::io::Cursor::new(b"pwned".as_slice())))
                .expect("push evil file");
            zw.finish().expect("finish evil 7z");
        }
        let evil_dest = dir.join("evil-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "7z"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_tar_xz_and_rejects_traversal() {
        let dir = std::env::temp_dir().join("boiler-extract-tarxz-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // Build a plain tar in memory, then xz-encode it.
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_path("bin/game").expect("set path");
            header.set_size(4);
            #[cfg(unix)]
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            builder
                .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([0u8; 4]))
                .expect("append");
            builder.finish().expect("finish tar");
        }

        let archive_path = dir.join("game.tar.xz");
        {
            let file = std::fs::File::create(&archive_path).expect("create tar.xz");
            let mut enc = xz2::write::XzEncoder::new(file, 6);
            std::io::Write::write_all(&mut enc, &tar_bytes).expect("xz encode");
            enc.try_finish().expect("finish xz");
        }

        let dest = dir.join("out");
        extract_archive(&archive_path, &dest, "tar.xz").expect("extract tar.xz");
        assert_eq!(
            std::fs::read(dest.join("bin/game")).expect("file"),
            [0u8; 4]
        );

        // The `txz` alias routes to the same decoder.
        let dest2 = dir.join("out-txz");
        extract_archive(&archive_path, &dest2, "txz").expect("extract txz hint");
        assert_eq!(
            std::fs::read(dest2.join("bin/game")).expect("file"),
            [0u8; 4]
        );

        // A symlink escaping the extraction root must be rejected. (The tar
        // crate itself refuses `..` entry paths at build time, so the escape
        // is carried by the link target -- the same guard real tarballs hit.)
        let mut evil_tar = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut evil_tar);
            let mut header = tar::Header::new_gnu();
            header.set_path("Foo/escape").expect("set path");
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("../../../../evil").expect("link name");
            #[cfg(unix)]
            header.set_mode(0o777);
            header.set_size(0);
            builder
                .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
                .expect("append evil");
            builder.finish().expect("finish evil tar");
        }
        let evil_path = dir.join("evil.tar.xz");
        {
            let file = std::fs::File::create(&evil_path).expect("create evil tar.xz");
            let mut enc = xz2::write::XzEncoder::new(file, 6);
            std::io::Write::write_all(&mut enc, &evil_tar).expect("xz encode");
            enc.try_finish().expect("finish xz");
        }
        let evil_dest = dir.join("evil-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "tar.xz"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_tar_bz2_and_rejects_traversal() {
        let dir = std::env::temp_dir().join("boiler-extract-tarbz2-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_path("bin/game").expect("set path");
            header.set_size(4);
            #[cfg(unix)]
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            builder
                .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([1u8; 4]))
                .expect("append");
            builder.finish().expect("finish tar");
        }

        let archive_path = dir.join("game.tar.bz2");
        {
            let file = std::fs::File::create(&archive_path).expect("create tar.bz2");
            let mut enc = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
            std::io::Write::write_all(&mut enc, &tar_bytes).expect("bz2 encode");
            enc.try_finish().expect("finish bz2");
        }

        let dest = dir.join("out");
        extract_archive(&archive_path, &dest, "tar.bz2").expect("extract tar.bz2");
        assert_eq!(
            std::fs::read(dest.join("bin/game")).expect("file"),
            [1u8; 4]
        );

        // The `tbz2` alias routes to the same decoder.
        let dest2 = dir.join("out-tbz2");
        extract_archive(&archive_path, &dest2, "tbz2").expect("extract tbz2 hint");
        assert_eq!(
            std::fs::read(dest2.join("bin/game")).expect("file"),
            [1u8; 4]
        );

        // A symlink escaping the extraction root must be rejected (see the
        // tar.xz test for why the escape rides on the link target).
        let mut evil_tar = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut evil_tar);
            let mut header = tar::Header::new_gnu();
            header.set_path("Foo/escape").expect("set path");
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_link_name("../../../../evil").expect("link name");
            #[cfg(unix)]
            header.set_mode(0o777);
            header.set_size(0);
            builder
                .append_data(&mut header, "Foo/escape", &mut std::io::Cursor::new([]))
                .expect("append evil");
            builder.finish().expect("finish evil tar");
        }
        let evil_path = dir.join("evil.tar.bz2");
        {
            let file = std::fs::File::create(&evil_path).expect("create evil tar.bz2");
            let mut enc = bzip2::write::BzEncoder::new(file, bzip2::Compression::default());
            std::io::Write::write_all(&mut enc, &evil_tar).expect("bz2 encode");
            enc.try_finish().expect("finish bz2");
        }
        let evil_dest = dir.join("evil-out");
        assert!(matches!(
            extract_archive(&evil_path, &evil_dest, "tar.bz2"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inner_archive_unpacks_nested_zip_behind_same_guards() {
        use std::io::Write as _;
        use zip::{write::SimpleFileOptions, ZipWriter};

        let dir = std::env::temp_dir().join("boiler-extract-inner-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // Build the inner zip first.
        let inner_path = dir.join("inner.zip");
        {
            let file = std::fs::File::create(&inner_path).expect("create inner zip");
            let mut zw = ZipWriter::new(file);
            zw.start_file(
                "engine/data.pak",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .expect("start file");
            zw.write_all(b"inner-payload").expect("write");
            zw.finish().expect("finish inner zip");
        }

        // Wrap it in an outer zip, mimicking a universal bundle.
        let outer_path = dir.join("outer.zip");
        {
            let file = std::fs::File::create(&outer_path).expect("create outer zip");
            let mut zw = ZipWriter::new(file);
            zw.start_file(
                "bundle/inner.zip",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .expect("start file");
            zw.write_all(&std::fs::read(&inner_path).expect("inner bytes"))
                .expect("write");
            zw.finish().expect("finish outer zip");
        }

        // Extract the outer archive, then unpack the declared inner archive.
        let staging = dir.join("staging");
        extract_archive(&outer_path, &staging, "zip").expect("extract outer");
        extract_inner_archive(&staging, "bundle/inner.zip").expect("extract inner");
        assert_eq!(
            std::fs::read(staging.join("engine/data.pak")).expect("inner file"),
            b"inner-payload"
        );

        // A traversal path in the declared inner archive is rejected.
        assert!(matches!(
            extract_inner_archive(&staging, "../evil.zip"),
            Err(CoreError::PathTraversal(_))
        ));
        // A missing declared inner archive fails cleanly.
        assert!(extract_inner_archive(&staging, "bundle/nope.zip").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_hint_is_rejected_by_the_archive_extractor() {
        // `"binary"` artifacts never reach extraction; the explicit error keeps
        // misrouted calls from falling through to the tar decoder.
        let dir = std::env::temp_dir().join("boiler-extract-binary-hint-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let fake_exe = dir.join("game.exe");
        std::fs::write(&fake_exe, b"MZ-fake").expect("write exe");
        assert!(matches!(
            extract_archive(&fake_exe, &dir.join("out"), "binary"),
            Err(CoreError::Archive(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jar_archives_extract_as_zip() {
        use std::io::Write as _;
        use zip::{write::SimpleFileOptions, ZipWriter};

        let dir = std::env::temp_dir().join("boiler-extract-jar-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let archive_path = dir.join("game.jar");

        {
            let file = std::fs::File::create(&archive_path).expect("create jar");
            let mut zw = ZipWriter::new(file);
            let opts = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o644);
            zw.start_file("com/example/Main.class", opts)
                .expect("start file");
            zw.write_all(b"\xCA\xFE\xBA\xBE-class-bytes")
                .expect("write");
            zw.finish().expect("finish jar");
        }

        // Explicit "jar" hint must route to the ZIP extractor, not tar.
        let dest = dir.join("out-jar-hint");
        extract_archive(&archive_path, &dest, "jar").expect("extract with jar hint");
        assert_eq!(
            std::fs::read(dest.join("com/example/Main.class")).expect("class file"),
            b"\xCA\xFE\xBA\xBE-class-bytes"
        );

        // A mislabeled/empty hint still works via the PK magic-byte sniff.
        let dest2 = dir.join("out-auto");
        extract_archive(&archive_path, &dest2, "auto").expect("extract with auto hint");
        assert_eq!(
            std::fs::read(dest2.join("com/example/Main.class")).expect("class file"),
            b"\xCA\xFE\xBA\xBE-class-bytes"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Build a minimal `ar` archive (the `.deb` outer container) from members.
    fn build_ar_archive(members: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut out = Vec::new();
        out.extend_from_slice(b"!<arch>\n");
        for (name, data) in members {
            // 60-byte POSIX ar header: name(16) mtime(12) uid(6) gid(6) mode(8) size(10) `\n`(2).
            let mut header = [b' '; 60];
            let name_field = format!("{name}/");
            header[..name_field.len()].copy_from_slice(name_field.as_bytes());
            let size_text = format!("{:<10}", data.len());
            header[48..58].copy_from_slice(size_text.as_bytes());
            header[58..].copy_from_slice(b"`\n");
            out.extend_from_slice(&header);
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(b'\n'); // even-boundary padding
            }
        }
        out
    }

    /// Gzip-encode a tar containing `bin/game` (mode 0755 on unix).
    fn build_data_tar_gz() -> Vec<u8> {
        use std::io::Write as _;
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            let mut header = tar::Header::new_gnu();
            header.set_path("bin/game").expect("set path");
            header.set_size(4);
            #[cfg(unix)]
            header.set_mode(0o755);
            header.set_entry_type(tar::EntryType::Regular);
            builder
                .append_data(&mut header, "bin/game", &mut std::io::Cursor::new([9u8; 4]))
                .expect("append");
            builder.finish().expect("finish tar");
        }
        let mut gz = Vec::new();
        {
            let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
            std::io::Write::write_all(&mut enc, &tar_bytes).expect("gz encode");
            enc.finish().expect("finish gz");
        }
        gz
    }

    #[test]
    fn extracts_deb_data_tar_payload() {
        let dir = std::env::temp_dir().join(format!("boiler-extract-deb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // A realistic .deb: debian-binary + control.tar.gz (ignored) + data.tar.gz.
        let mut control_tar = Vec::new();
        tar::Builder::new(&mut control_tar)
            .finish()
            .expect("empty control tar");
        let deb_path = dir.join("game.deb");
        std::fs::write(
            &deb_path,
            build_ar_archive(&[
                ("debian-binary", b"2.0\n"),
                ("control.tar.gz", &control_tar),
                ("data.tar.gz", &build_data_tar_gz()),
            ]),
        )
        .expect("write deb");

        let dest = dir.join("out");
        extract_archive(&deb_path, &dest, "deb").expect("extract deb");
        assert_eq!(
            std::fs::read(dest.join("bin/game")).expect("game file"),
            [9u8; 4]
        );

        // The `.deb` filename suffix routes to the same extractor.
        let dest2 = dir.join("out-suffix");
        extract_archive(&deb_path, &dest2, "auto").expect("extract deb via suffix");
        assert_eq!(
            std::fs::read(dest2.join("bin/game")).expect("game file"),
            [9u8; 4]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deb_extraction_rejects_path_traversal() {
        use std::io::Write as _;
        let dir =
            std::env::temp_dir().join(format!("boiler-extract-deb-evil-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // A data.tar.gz whose entry escapes the staging root: the tar reader's
        // sanitize_entry_path guard must reject it exactly like every other format.
        // The `tar` crate refuses `..` names at build time, so the hostile ustar
        // header is assembled by hand (the only way a real-world evil .deb could
        // carry such an entry).
        let mut evil_tar = Vec::new();
        {
            let name = b"../evil.txt";
            let size = 5u64;
            let mut header = [0u8; 512];
            header[..name.len()].copy_from_slice(name);
            // mode/uid/gid/mtime as 7-digit octal + NUL (8-byte fields).
            header[100..108].copy_from_slice(format!("{:07o}\0", 0o644u32).as_bytes());
            header[108..116].copy_from_slice(b"0000000\0");
            header[116..124].copy_from_slice(b"0000000\0");
            header[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
            header[136..148].copy_from_slice(b"00000000000\0");
            header[156] = b'0'; // regular file
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            // Checksum: sum of all header bytes with the chksum field blanked.
            let mut sum = 0u32;
            for (i, b) in header.iter().enumerate() {
                if !(148..156).contains(&i) {
                    sum += u32::from(*b);
                } else {
                    sum += u32::from(b' ');
                }
            }
            header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
            evil_tar.extend_from_slice(&header);
            evil_tar.extend_from_slice(b"pwned");
            evil_tar.resize(1024, 0); // pad to one full data block
            evil_tar.resize(2048, 0); // two 512-byte end-of-archive blocks
        }
        let mut gz = Vec::new();
        {
            let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::default());
            std::io::Write::write_all(&mut enc, &evil_tar).expect("gz encode");
            enc.finish().expect("finish gz");
        }

        let deb_path = dir.join("evil.deb");
        std::fs::write(
            &deb_path,
            build_ar_archive(&[("debian-binary", b"2.0\n"), ("data.tar.gz", &gz)]),
        )
        .expect("write evil deb");

        let dest = dir.join("out");
        assert!(matches!(
            extract_archive(&deb_path, &dest, "deb"),
            Err(CoreError::PathTraversal(_))
        ));

        // A file that is not an ar archive fails with a typed Archive error.
        let fake = dir.join("fake.deb");
        std::fs::write(&fake, b"not an ar archive at all").expect("write fake");
        assert!(matches!(
            extract_archive(&fake, &dir.join("out2"), "deb"),
            Err(CoreError::Archive(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
