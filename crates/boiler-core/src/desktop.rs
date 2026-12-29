//! Desktop integration helpers: `.desktop` shortcut generation for Linux and
//! `boiler://` URL-handler registration, plus launch-plan rendering into a
//! runnable command line. Pure string/path builders — callers decide where to
//! write the results.

use std::path::{Path, PathBuf};

use crate::error::{CoreError, Result};
use crate::install::sanitize_component;

/// Build the contents of a freedesktop `.desktop` shortcut for a game.
/// `exec_line` is the fully quoted command line (see [`render_exec_line`]).
pub fn desktop_entry(
    game_id: &str,
    title: &str,
    exec_line: &str,
    icon_path: Option<&Path>,
) -> String {
    desktop_entry_ex(game_id, title, exec_line, icon_path, None)
}

/// Like [`desktop_entry`], but with an optional `Path=` working directory key
/// (used by the OS Desktop shortcut export so games launch from their own dir).
pub fn desktop_entry_ex(
    game_id: &str,
    title: &str,
    exec_line: &str,
    icon_path: Option<&Path>,
    work_dir: Option<&Path>,
) -> String {
    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Type=Application\n");
    out.push_str(&format!("Name={}\n", desktop_escape(title)));
    out.push_str(&format!(
        "Comment=Launch {} via OpenBoiler\n",
        desktop_escape(game_id)
    ));
    out.push_str(&format!("Exec={exec_line}\n"));
    if let Some(dir) = work_dir {
        out.push_str(&format!(
            "Path={}\n",
            desktop_escape(&dir.display().to_string())
        ));
    }
    if let Some(icon) = icon_path {
        out.push_str(&format!("Icon={}\n", icon.display()));
    }
    out.push_str("Terminal=false\n");
    out.push_str("Categories=Game;\n");
    out.push_str(&format!("StartupWMClass=openboiler-{game_id}\n"));
    out
}

/// Escape a value for inclusion in a `.desktop` key (newlines and leading
/// semicolons are not allowed in field values).
fn desktop_escape(value: &str) -> String {
    value.replace('\n', " ").replace(';', ",")
}

/// Write a `.desktop` shortcut atomically (tmp + rename). `game_id` is
/// sanitized so the filename can never escape `dest_dir`.
pub fn write_desktop_entry(
    dest_dir: &Path,
    game_id: &str,
    title: &str,
    exec_line: &str,
    icon_path: Option<&Path>,
) -> Result<PathBuf> {
    let safe_id = sanitize_component(game_id)?;
    std::fs::create_dir_all(dest_dir)?;
    let path = dest_dir.join(format!("openboiler-{safe_id}.desktop"));
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, desktop_entry(game_id, title, exec_line, icon_path))?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Render a launch plan as a shell-quoted command line suitable for the
/// `Exec=` key of a `.desktop` file or direct execution.
pub fn render_exec_line(program: &str, args: &[String]) -> String {
    let mut parts = vec![shell_quote(program)];
    parts.extend(args.iter().map(|a| shell_quote(a)));
    parts.join(" ")
}

/// POSIX-shell-quote a single argument (always quotes for safety).
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Build the `boiler://` deep-link URL that launches a game in the desktop UI.
pub fn boiler_url(game_id: &str) -> Result<String> {
    let safe_id = sanitize_component(game_id)?;
    Ok(format!("boiler://launch/{safe_id}"))
}

/// Build the content of an XDG `mimeinfo` file registering the `boiler` URL
/// scheme (x-scheme-handler/boiler) for the given desktop entry name.
pub fn boiler_handler_mimeinfo(desktop_file_name: &str) -> String {
    format!(
        r#"[Desktop Entry]
Name=OpenBoiler
Exec={desktop_file_name} %u
Terminal=false
Type=Application
Categories=System;
MimeType=x-scheme-handler/boiler;
"#,
        desktop_file_name = desktop_escape(desktop_file_name)
    )
}

/// The XDG command used to register a `.desktop` file as the `boiler://`
/// handler (returned for display/logging; callers execute it).
pub fn boiler_handler_register_command(desktop_file_path: &Path) -> Result<String> {
    if !desktop_file_path.exists() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "desktop file does not exist: {}",
                desktop_file_path.display()
            ),
        )));
    }
    Ok(format!(
        "xdg-mime default {} x-scheme-handler/boiler",
        desktop_file_path.display()
    ))
}

// ---------- OS Desktop shortcut export (Windows .lnk / XDG / macOS .command) ----------

/// Everything needed to create an OS-level launch shortcut for one game.
#[derive(Debug, Clone)]
pub struct ShortcutSpec<'a> {
    pub game_id: &'a str,
    /// Human-friendly title used for the shortcut display name.
    pub title: &'a str,
    /// Absolute path to the game executable / binary / AppImage.
    pub exec_path: &'a Path,
    /// Command-line arguments passed to the executable.
    pub args: &'a [String],
    /// Working directory the shortcut should launch from (usually the game dir).
    pub work_dir: Option<&'a Path>,
}

/// Sanitize a display title into a safe shortcut base name: strips characters
/// that are illegal or risky in Windows / XDG / macOS filenames, collapses
/// whitespace, trims trailing dots/spaces (Windows reinterprets those), and
/// caps the length. Never returns an empty string.
pub fn sanitize_shortcut_name(title: &str) -> String {
    let mut out = String::with_capacity(title.len().min(80));
    for ch in title.chars() {
        // Illegal on Windows (`<>:"/\|?*`), control characters, and path
        // separators are replaced with a single space.
        if matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || ch.is_control() {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    // Collapse runs of whitespace and trim the edges (including trailing dots).
    let mut collapsed = String::with_capacity(out.len());
    let mut prev_space = false;
    for ch in out.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space && !collapsed.is_empty() {
                collapsed.push(' ');
            }
            prev_space = true;
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    let trimmed = collapsed.trim_end_matches('.').trim_end().to_string();
    if trimmed.is_empty() {
        return "Game".to_string();
    }
    // Hard cap so the filename stays sane on every filesystem (80 chars + ".lnk").
    if trimmed.chars().count() > 80 {
        let cut: String = trimmed.chars().take(80).collect();
        return cut.trim_end().to_string();
    }
    trimmed
}

/// PowerShell single-quote escaping: embedded `'` doubles (`''`).
fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Build the PowerShell script that creates a Windows `.lnk` shortcut via the
/// `WScript.Shell` COM object. Pure string builder — [`write_windows_shortcut`]
/// executes it; tests assert on the payload without touching the real Desktop.
pub fn windows_lnk_powershell(spec: &ShortcutSpec<'_>, lnk_path: &Path) -> String {
    let mut s = String::new();
    s.push_str("$ErrorActionPreference = 'Stop'\n");
    s.push_str("$ws = New-Object -ComObject WScript.Shell\n");
    s.push_str(&format!(
        "$sc = $ws.CreateShortcut({})\n",
        ps_quote(&lnk_path.display().to_string())
    ));
    s.push_str(&format!(
        "$sc.TargetPath = {}\n",
        ps_quote(&spec.exec_path.display().to_string())
    ));
    if let Some(dir) = spec.work_dir {
        s.push_str(&format!(
            "$sc.WorkingDirectory = {}\n",
            ps_quote(&dir.display().to_string())
        ));
    }
    if !spec.args.is_empty() {
        // WScript.Shell parses `.Arguments` like a command line: each argument
        // is wrapped in double quotes (embedded quotes escaped) so spaces and
        // apostrophes survive. The whole string then goes through PowerShell
        // single-quote escaping for safe embedding in the script.
        let args: Vec<String> = spec
            .args
            .iter()
            .map(|a| format!("\"{}\"", a.replace('"', "\\\"")))
            .collect();
        s.push_str(&format!("$sc.Arguments = {}\n", ps_quote(&args.join(" "))));
    }
    s.push_str(&format!(
        "$sc.Description = {}\n",
        ps_quote(&format!("Launch {} via OpenBoiler", spec.title))
    ));
    s.push_str("$sc.Save()\n");
    s
}

/// Create the Windows `.lnk` shortcut on disk by running the generated
/// PowerShell script. Returns the shortcut path.
#[cfg(target_os = "windows")]
pub fn write_windows_shortcut(spec: &ShortcutSpec<'_>, desktop_dir: &Path) -> Result<PathBuf> {
    let safe_id = sanitize_component(spec.game_id)?;
    std::fs::create_dir_all(desktop_dir)?;
    let lnk_path = desktop_dir.join(format!("{}.lnk", sanitize_shortcut_name(spec.title)));
    // Keep the id-based name unique when two games share a display title.
    let lnk_path = if lnk_path.exists() {
        desktop_dir.join(format!("{safe_id}.lnk"))
    } else {
        lnk_path
    };
    let script = windows_lnk_powershell(spec, &lnk_path);
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .map_err(CoreError::Io)?;
    if !status.success() {
        return Err(CoreError::NotFound(
            "PowerShell failed to create the desktop shortcut".to_string(),
        ));
    }
    Ok(lnk_path)
}

/// Create the XDG `.desktop` launcher for a game: one in `applications_dir`
/// (always, e.g. `~/.local/share/applications/`) and a second copy in
/// `desktop_dir` when that folder exists (e.g. `~/Desktop`). Returns every path
/// written. The entry carries `Exec=` and `Path=` keys.
pub fn write_linux_shortcuts(
    spec: &ShortcutSpec<'_>,
    applications_dir: &Path,
    desktop_dir: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let safe_id = sanitize_component(spec.game_id)?;
    let exec_path = spec
        .exec_path
        .to_str()
        .ok_or_else(|| CoreError::NotFound("exec path is not valid UTF-8".to_string()))?;
    let exec_line = render_exec_line(exec_path, spec.args);
    let entry = desktop_entry_ex(spec.game_id, spec.title, &exec_line, None, spec.work_dir);
    let file_name = format!("openboiler-{safe_id}.desktop");

    std::fs::create_dir_all(applications_dir)?;
    let primary = applications_dir.join(&file_name);
    let tmp = primary.with_extension("tmp");
    std::fs::write(&tmp, &entry)?;
    std::fs::rename(&tmp, &primary)?;

    let mut written = vec![primary];
    if let Some(dir) = desktop_dir {
        if dir.is_dir() {
            let copy = dir.join(&file_name);
            std::fs::write(&copy, &entry)?;
            written.push(copy);
        }
    }
    Ok(written)
}

/// Build the contents of a macOS `.command` launcher script for a game. Pure
/// string builder — [`write_macos_command_launcher`] writes it executable.
pub fn macos_command_script(spec: &ShortcutSpec<'_>) -> String {
    let mut s = String::new();
    s.push_str("#!/bin/sh\n");
    if let Some(dir) = spec.work_dir {
        s.push_str(&format!(
            "cd {} || exit 1\n",
            shell_quote(&dir.display().to_string())
        ));
    }
    let mut parts = vec![shell_quote(&spec.exec_path.display().to_string())];
    parts.extend(spec.args.iter().map(|a| shell_quote(a)));
    s.push_str(&format!("exec {} \"$@\"\n", parts.join(" ")));
    s
}

/// Create the executable `.command` launcher on macOS. Returns its path.
#[cfg(target_os = "macos")]
pub fn write_macos_command_launcher(
    spec: &ShortcutSpec<'_>,
    desktop_dir: &Path,
) -> Result<PathBuf> {
    std::fs::create_dir_all(desktop_dir)?;
    let path = desktop_dir.join(format!("{}.command", sanitize_shortcut_name(spec.title)));
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, macos_command_script(spec))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Best-effort user home directory (`HOME`, then `USERPROFILE` on Windows).
fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Cross-platform "Create Desktop Shortcut" entry point: writes the native
/// launcher for the current OS into the user's real Desktop (Windows `.lnk`,
/// Linux XDG `.desktop` + `~/Desktop` copy, macOS executable `.command`).
pub fn create_desktop_shortcut(spec: &ShortcutSpec<'_>) -> Result<PathBuf> {
    let home = user_home().ok_or_else(|| {
        CoreError::NotFound("could not determine the user's home directory".to_string())
    })?;
    #[cfg(target_os = "windows")]
    {
        write_windows_shortcut(spec, &home.join("Desktop"))
    }
    #[cfg(target_os = "macos")]
    {
        write_macos_command_launcher(spec, &home.join("Desktop"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let desktop = home.join("Desktop");
        let desktop_opt = if desktop.is_dir() {
            Some(desktop.as_path())
        } else {
            None
        };
        let paths =
            write_linux_shortcuts(spec, &home.join(".local/share/applications"), desktop_opt)?;
        paths
            .into_iter()
            .next()
            .ok_or_else(|| CoreError::NotFound("no shortcut location was written".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_contains_required_keys() {
        let entry = desktop_entry(
            "game-a",
            "Game: A \" deluxe\"",
            "'/games/game-a/Game.exe'",
            Some(Path::new("/icons/game-a.png")),
        );
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("Type=Application\n"));
        assert!(entry.contains("Exec='/games/game-a/Game.exe'\n"));
        assert!(entry.contains("Icon=/icons/game-a.png\n"));
        // The title keeps its quotes but never breaks the key=value format.
        let name_line = entry
            .lines()
            .find(|l| l.starts_with("Name="))
            .expect("Name line");
        assert_eq!(name_line, "Name=Game: A \" deluxe\"");
    }

    #[test]
    fn desktop_escape_neutralizes_newlines_and_semicolons() {
        assert_eq!(desktop_escape("a\nb;c"), "a b,c");
    }

    #[test]
    fn write_desktop_entry_is_atomic_and_sanitized() {
        let dir = std::env::temp_dir().join("boiler-desktop-test");
        let _ = std::fs::remove_dir_all(&dir);

        let path =
            write_desktop_entry(&dir, "game-a", "Game A", "'/bin/true'", None).expect("write");
        assert_eq!(path, dir.join("openboiler-game-a.desktop"));
        assert!(!dir.join("openboiler-game-a.tmp").exists());
        let content = std::fs::read_to_string(&path).expect("read");
        assert!(content.contains("Name=Game A"));

        // Traversal ids are rejected.
        assert!(matches!(
            write_desktop_entry(&dir, "../evil", "Evil", "'/bin/true'", None),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exec_line_quotes_arguments() {
        let line = render_exec_line(
            "umu-run",
            &[
                "Game.exe".to_owned(),
                "--arg with space".to_owned(),
                "it's".to_owned(),
            ],
        );
        assert_eq!(line, "'umu-run' 'Game.exe' '--arg with space' 'it'\\''s'");
    }

    #[test]
    fn sanitize_shortcut_name_strips_unsafe_characters() {
        assert_eq!(sanitize_shortcut_name("Hollow Knight"), "Hollow Knight");
        // Windows-illegal characters and control chars become spaces.
        assert_eq!(
            sanitize_shortcut_name("Cave: Story > \"Deluxe\"?"),
            "Cave Story Deluxe"
        );
        assert_eq!(
            sanitize_shortcut_name("a\\b/c|d*e?f<g>h|i"),
            "a b c d e f g h i"
        );
        // Trailing dots/spaces (Windows reinterprets them) are trimmed.
        assert_eq!(
            sanitize_shortcut_name("Vampire Survivors...  "),
            "Vampire Survivors"
        );
        // Whitespace runs collapse to single spaces.
        assert_eq!(
            sanitize_shortcut_name("  Too   Many    Spaces  "),
            "Too Many Spaces"
        );
        // Empty / fully-illegal titles fall back to a safe default.
        assert_eq!(sanitize_shortcut_name("***"), "Game");
        assert_eq!(sanitize_shortcut_name(""), "Game");
        // Length is capped for filesystem sanity.
        let long = "x".repeat(200);
        assert_eq!(sanitize_shortcut_name(&long).chars().count(), 80);
    }

    #[test]
    fn windows_lnk_script_quotes_paths_and_arguments_safely() {
        let spec = ShortcutSpec {
            game_id: "game-a",
            title: "Game: A 'deluxe'",
            exec_path: Path::new("C:/games/game-a/Game.exe"),
            args: &["--arg with space".to_owned(), "it's".to_owned()],
            work_dir: Some(Path::new("C:/games/game-a")),
        };
        let script = windows_lnk_powershell(&spec, Path::new("C:/Users/x/Desktop/Game.lnk"));
        // PowerShell single quotes double up; no raw quote can break out.
        assert!(script.contains("$sc.TargetPath = 'C:/games/game-a/Game.exe'"));
        assert!(script.contains("$sc.WorkingDirectory = 'C:/games/game-a'"));
        assert!(script.contains("''deluxe''"));
        // Each argument is command-line quoted; the apostrophe is PS-escaped.
        assert!(script.contains("'\"--arg with space\" \"it''s\"'"));
        assert!(script.contains("$sc.Save()"));
        // Without a work dir or args those keys are simply absent.
        let bare = ShortcutSpec {
            game_id: "g",
            title: "G",
            exec_path: Path::new("/bin/true"),
            args: &[],
            work_dir: None,
        };
        let script2 = windows_lnk_powershell(&bare, Path::new("/tmp/G.lnk"));
        assert!(!script2.contains("WorkingDirectory"));
        assert!(!script2.contains("Arguments"));
    }

    #[test]
    fn linux_shortcut_payload_has_exec_and_path_keys() {
        let dir = std::env::temp_dir().join("boiler-shortcut-linux-test");
        let apps = dir.join("applications");
        let desktop = dir.join("Desktop");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&desktop).expect("tmp desktop");

        let spec = ShortcutSpec {
            game_id: "game-a",
            title: "Game A",
            exec_path: Path::new("/games/game-a/run.sh"),
            args: &[],
            work_dir: Some(Path::new("/games/game-a")),
        };
        // No ~/Desktop copy when the folder is absent.
        let written = write_linux_shortcuts(&spec, &apps, None).expect("write");
        assert_eq!(written.len(), 1);
        // With a Desktop folder present both copies land.
        let written = write_linux_shortcuts(&spec, &apps, Some(&desktop)).expect("write");
        assert_eq!(written.len(), 2);

        let content = std::fs::read_to_string(written[0].clone()).expect("read");
        assert!(content.contains("Exec='/games/game-a/run.sh'"));
        assert!(content.contains("Path=/games/game-a"));
        assert!(content.contains("Name=Game A"));
        // Traversal ids are rejected before any file is touched.
        let evil = ShortcutSpec {
            game_id: "../evil",
            ..spec
        };
        assert!(matches!(
            write_linux_shortcuts(&evil, &apps, None),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn macos_command_script_changes_dir_and_execs() {
        let spec = ShortcutSpec {
            game_id: "game-a",
            title: "Game A",
            exec_path: Path::new("/games/game-a/Game.app/Contents/MacOS/Game"),
            args: &["--fullscreen".to_owned()],
            work_dir: Some(Path::new("/games/game-a")),
        };
        let script = macos_command_script(&spec);
        assert!(script.starts_with("#!/bin/sh\n"));
        assert!(script.contains("cd '/games/game-a' || exit 1"));
        assert!(script
            .contains("exec '/games/game-a/Game.app/Contents/MacOS/Game' '--fullscreen' \"$@\""));
    }

    #[test]
    fn boiler_urls_and_handler_files() {
        assert_eq!(boiler_url("game-a").expect("url"), "boiler://launch/game-a");
        assert!(matches!(
            boiler_url("../x"),
            Err(CoreError::PathTraversal(_))
        ));

        let info = boiler_handler_mimeinfo("openboiler.desktop");
        assert!(info.contains("MimeType=x-scheme-handler/boiler;"));
        assert!(info.contains("Exec=openboiler.desktop %u"));
    }
}
