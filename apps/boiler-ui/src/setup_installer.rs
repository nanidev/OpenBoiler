// In-app guided setup installer: downloads upstream HTTPS setup wizards /
// installers (.exe, .msi, .AppImage, .dmg, or NSIS/Inno/MSI archives) into the
// managed installers cache and runs them, so games whose only release artifact
// is a GUI installer can be set up inside OpenBoiler without an external
// browser round-trip. Extracted from `platform.rs` to keep both files focused.

use serde::Serialize;

/// Payload for `boiler://external-setup-done` (outcome + detected exec/error).
#[derive(Clone, Serialize)]
struct ExternalSetupDone {
    game_id: String,
    ok: bool,
    detected_exec: Option<String>,
    error: Option<String>,
}

/// Download an upstream setup wizard/installer over HTTPS into the managed
/// installers cache and run it in-app. TLS-only (`https://` required, same
/// rule as [`crate::platform::open_external_url`]); the game id is sanitized
/// against path traversal. The binary itself has no upstream digest, so
/// Windows SmartScreen / UAC remain the publisher trust boundary — the UI says
/// so explicitly before starting. Returns immediately; progress streams on
/// `boiler://download-progress`, completion on `boiler://external-setup-done`.
/// Validate an upstream setup URL before any download: HTTPS-only (TLS is the
/// publisher trust boundary for binaries without digests) and free of control
/// characters/whitespace that could break argument parsing.
fn validate_setup_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() <= "https://".len() {
        return Err(format!("refusing to download non-HTTPS setup URL: {url}"));
    }
    // Reject control characters/whitespace that could break argument parsing.
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn run_external_installer(
    app: tauri::AppHandle,
    game_id: String,
    url: String,
) -> Result<(), String> {
    validate_setup_url(&url)?;
    let safe_id = boiler_core::install::sanitize_component(&game_id).map_err(|e| e.to_string())?;
    std::thread::spawn(move || run_external_setup_worker(app, safe_id, url));
    Ok(())
}

/// Safe on-disk filename: the URL's last path segment (query/fragment stripped,
/// traversal-checked), falling back to a per-game default when the URL carries
/// no usable name.
fn setup_filename(url: &str, game_id: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    if !last.is_empty() && last != "." && last != ".." {
        if let Ok(name) = boiler_core::install::sanitize_component(last) {
            return name;
        }
    }
    #[cfg(target_os = "windows")]
    let fallback = format!("{game_id}-setup.exe");
    #[cfg(not(target_os = "windows"))]
    let fallback = format!("{game_id}-installer");
    fallback
}

/// Emit the terminal `boiler://external-setup-done` event for a setup worker.
fn emit_setup_done(
    app: &tauri::AppHandle,
    game_id: &str,
    ok: bool,
    detected_exec: Option<String>,
    error: Option<String>,
) {
    use tauri::Emitter;
    let _ = app.emit(
        "boiler://external-setup-done",
        ExternalSetupDone {
            game_id: game_id.to_owned(),
            ok,
            detected_exec,
            error,
        },
    );
}

/// Background worker: stream the installer into `<games_root>/.installers/
/// <game_id>/`, run it with the launcher stepped aside (Big Picture fullscreen
/// exit + minimize), then sweep standard OS install locations for a freshly
/// detected executable so the UI can auto-adopt it into the Library.
fn run_external_setup_worker(app: tauri::AppHandle, game_id: String, url: String) {
    use std::process::Command;
    use tauri::Emitter;

    let root = crate::effective_games_root();
    let dir = root.join(".installers").join(&game_id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        emit_setup_done(
            &app,
            &game_id,
            false,
            None,
            Some(format!("cache error: {e}")),
        );
        return;
    }
    let dest = dir.join(setup_filename(&url, &game_id));

    // Stream via boiler-core's HTTPS-only fetch helper (the same TLS-enforced
    // path digest-verified installs use), throttling progress events to ~120ms
    // so the Steam footer activity bar stays live without flooding IPC.
    let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
    if let Err(e) = boiler_core::fetch::download_artifact(&url, &dest, None, |p| {
        let done_now = p.bytes_total.map(|t| p.bytes_done >= t).unwrap_or(false);
        if last_emit.elapsed() >= std::time::Duration::from_millis(120) || done_now {
            last_emit = std::time::Instant::now();
            let _ = app.emit(
                "boiler://download-progress",
                serde_json::json!({
                    "game_id": game_id,
                    "phase": "downloading",
                    "bytes_done": p.bytes_done,
                    "bytes_total": p.bytes_total,
                }),
            );
        }
    }) {
        emit_setup_done(
            &app,
            &game_id,
            false,
            None,
            Some(format!("download failed: {e}")),
        );
        return;
    }

    // AppImages (and other bare binaries) must be executable to run on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.to_ascii_lowercase().ends_with(".appimage") {
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
        }
    }

    // MSI packages are not directly executable: hand them to the Windows
    // installer service instead of spawning the .msi as a process.
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let is_msi = dest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("msi"));
        if is_msi {
            let mut c = Command::new("msiexec.exe");
            c.args(["/i", &dest.to_string_lossy()]);
            c
        } else {
            let mut c = Command::new(&dest);
            c.current_dir(&dir);
            c
        }
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new(&dest);
        c.current_dir(&dir);
        c
    };

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            emit_setup_done(
                &app,
                &game_id,
                false,
                None,
                Some(format!("spawn failed: {e}")),
            );
            return;
        }
    };

    // Let the wizard take foreground focus and step the launcher aside (exit
    // Big Picture fullscreen + minimize) exactly like a launched game.
    boiler_core::runner::allow_child_foreground(child.id());
    let was_fullscreen = crate::platform::yield_window_for_game(&app);
    // Block until the wizard finishes (a GUI installer can run for minutes).
    let _ = child.wait();
    crate::platform::restore_window_after_game(&app, was_fullscreen);

    // Sweep standard OS install locations: when the wizard placed the game in a
    // known location, report its executable so the UI can auto-adopt it.
    let detected = boiler_core::scan::scan_standard_install_locations(&root)
        .unwrap_or_default()
        .into_iter()
        .find(|i| i.game_id == game_id && !i.duplicate)
        .map(|i| i.exec_path);
    emit_setup_done(&app, &game_id, true, detected, None);
}

#[cfg(test)]
mod tests {
    use super::{setup_filename, validate_setup_url};

    #[test]
    fn accepts_https_urls() {
        assert!(validate_setup_url("https://example.com/setup.exe").is_ok());
        assert!(validate_setup_url("https://example.com/a.zip?token=1#frag").is_ok());
    }

    #[test]
    fn rejects_non_https_schemes() {
        assert!(validate_setup_url("http://example.com/setup.exe").is_err());
        assert!(validate_setup_url("file:///C:/Windows/setup.exe").is_err());
        assert!(validate_setup_url("ftp://example.com/setup.exe").is_err());
    }

    #[test]
    fn rejects_empty_host_and_bare_scheme() {
        assert!(validate_setup_url("https://").is_err());
        assert!(validate_setup_url("").is_err());
        assert!(validate_setup_url("https").is_err());
    }

    #[test]
    fn rejects_whitespace_and_control_chars() {
        assert!(validate_setup_url(" https://example.com/setup.exe").is_err());
        assert!(validate_setup_url("https://example.com/se tup.exe").is_err());
        assert!(validate_setup_url("https://example.com/set\tup.exe").is_err());
        assert!(validate_setup_url("https://example.com/setup\n.exe").is_err());
    }

    #[test]
    fn filename_uses_last_path_segment() {
        assert_eq!(
            setup_filename("https://x.dev/a/b/setup.exe", "g"),
            "setup.exe"
        );
        // Query strings and fragments never leak into the on-disk name.
        assert_eq!(
            setup_filename("https://x.dev/setup.exe?token=1#frag", "g"),
            "setup.exe"
        );
    }

    #[test]
    fn filename_falls_back_for_unusable_segments() {
        // Empty last segments (query-only URLs), traversal dots, and trailing
        // slashes all fall back to the per-game default name.
        assert_eq!(
            setup_filename("https://x.dev/?q=1", "coolgame"),
            "coolgame-setup.exe"
        );
        assert_eq!(
            setup_filename("https://x.dev/..", "coolgame"),
            "coolgame-setup.exe"
        );
        assert_eq!(
            setup_filename("https://x.dev/.", "coolgame"),
            "coolgame-setup.exe"
        );
        assert_eq!(
            setup_filename("https://x.dev/dir/", "coolgame"),
            "coolgame-setup.exe"
        );
    }
}
