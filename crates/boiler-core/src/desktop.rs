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
    let mut out = String::new();
    out.push_str("[Desktop Entry]\n");
    out.push_str("Type=Application\n");
    out.push_str(&format!("Name={}\n", desktop_escape(title)));
    out.push_str(&format!(
        "Comment=Launch {} via OpenBoiler\n",
        desktop_escape(game_id)
    ));
    out.push_str(&format!("Exec={exec_line}\n"));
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
