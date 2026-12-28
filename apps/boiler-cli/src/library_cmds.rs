//! Library-focused CLI commands: listing, local imports/scans, favorites,
//! hidden flags, tags, playtime, save snapshots, and desktop entries.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use boiler_core::{desktop, library, savesnap};

use crate::{flag, games_root, parse_bool_flag, Args};

pub(crate) fn cmd_list(args: &Args) -> Result<()> {
    let root = games_root(args);
    let show_all = flag(args, "all").is_some();
    let json_only = flag(args, "json").is_some();
    let rows = library::list_library(&root)?;
    let visible: Vec<_> = rows
        .into_iter()
        .filter(|row| show_all || !row.meta.hidden)
        .collect();
    if json_only {
        println!("{}", serde_json::to_string_pretty(&visible)?);
        return Ok(());
    }
    if visible.is_empty() {
        println!("library is empty under {}", root.display());
        return Ok(());
    }
    for row in &visible {
        let (kind, id, title) = match &row.source {
            library::LibrarySource::Installed(r) => {
                ("installed", r.game_id.as_str(), r.version.clone())
            }
            library::LibrarySource::Local(e) => ("local    ", e.game_id.as_str(), e.title.clone()),
        };
        let mut flags: Vec<String> = Vec::new();
        if row.meta.favorite {
            flags.push("favorite".to_owned());
        }
        if row.meta.hidden {
            flags.push("hidden".to_owned());
        }
        if !row.meta.tags.is_empty() {
            flags.push(format!("tags={}", row.meta.tags.join(",")));
        }
        let hours = row.meta.play_seconds as f64 / 3600.0;
        println!(
            "[{kind}] {id:<24} {title:<28} playtime={hours:.1}h{}",
            if flags.is_empty() {
                String::new()
            } else {
                format!("  ({})", flags.join(", "))
            }
        );
    }
    Ok(())
}

pub(crate) fn cmd_import_local(args: &Args) -> Result<()> {
    let root = games_root(args);
    let exec = flag(args, "exec").context("--exec <path> is required")?;

    // Directory --exec: recursive bulk scan + import with duplicate skipping.
    if Path::new(exec).is_dir() {
        let dry_run = flag(args, "dry-run").is_some();
        return cmd_scan_import_dir(&root, Path::new(exec), dry_run);
    }

    let game_id = flag(args, "game").context("--game <id> is required")?;
    let title = flag(args, "title").context("--title <name> is required")?;
    let kind = match flag(args, "kind").unwrap_or("binary") {
        "binary" => library::LocalGameKind::Binary,
        "appimage" => library::LocalGameKind::AppImage,
        "wine-exe" | "wineexe" => library::LocalGameKind::WineExe,
        // Native Windows .exe (spawned directly, no Wine).
        "native-exe" | "nativeexe" | "native" => library::LocalGameKind::NativeExe,
        other => bail!("unknown --kind '{other}' (binary|appimage|wine-exe|native-exe)"),
    };
    let mut entry = library::LocalGameEntry {
        game_id: game_id.to_owned(),
        title: title.to_owned(),
        exec_path: exec.to_owned(),
        kind,
        args: flag(args, "args")
            .map(|a| a.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default(),
        env: std::collections::BTreeMap::new(),
        icon_path: None,
        imported_at_unix: 0,
    };
    for (_, value) in args.flags.iter().filter(|(k, _)| k == "env") {
        if let Some((k, v)) = value.split_once('=') {
            entry.env.insert(k.to_owned(), v.to_owned());
        }
    }
    let saved = library::import_local_game(&root, entry)?;
    if let Some(icon) = flag(args, "icon") {
        library::copy_icon(&root, &saved.game_id, Path::new(icon))?;
    }
    println!("imported local game '{}' ({:?})", saved.game_id, saved.kind);
    Ok(())
}

pub(crate) fn cmd_remove_local(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    library::remove_local_game(&games_root(args), game_id)?;
    println!("removed local entry {game_id}");
    Ok(())
}

/// Recursively scan a folder and import every non-duplicate candidate.
/// `--dry-run` previews without importing anything.
fn cmd_scan_import_dir(root: &Path, dir: &Path, dry_run: bool) -> Result<()> {
    let candidates = boiler_core::scan::scan_folder(dir, root)?;
    if candidates.is_empty() {
        println!("no launchable games found under {}", dir.display());
        return Ok(());
    }
    let mut imported = 0usize;
    let mut skipped = 0usize;
    for candidate in &candidates {
        if candidate.duplicate {
            println!(
                "skip   {} ({})",
                candidate.derived_id, candidate.duplicate_reason
            );
            skipped += 1;
            continue;
        }
        let entry = boiler_core::scan::entry_from_candidate(candidate);
        if dry_run {
            println!("would-import {:?} {}", entry.kind, entry.game_id);
            imported += 1;
            continue;
        }
        match library::import_local_game(root, entry) {
            Ok(saved) => {
                println!(
                    "imported {:?} {} ({})",
                    saved.kind, saved.game_id, saved.title
                );
                imported += 1;
            }
            Err(e) => {
                eprintln!("failed {}: {e}", candidate.derived_id);
                skipped += 1;
            }
        }
    }
    println!(
        "{}: {} imported, {} skipped (dry-run: {})",
        dir.display(),
        imported,
        skipped,
        dry_run
    );
    Ok(())
}

pub(crate) fn cmd_scan_folder(args: &Args) -> Result<()> {
    // The folder path arrives as `--path <dir>` (or the first positional).
    let dir = flag(args, "path")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let root = games_root(args);
    let candidates = boiler_core::scan::scan_folder(&dir, &root)?;

    if flag(args, "json").is_some() {
        println!("{}", serde_json::to_string_pretty(&candidates)?);
        return Ok(());
    }
    if candidates.is_empty() {
        println!("no launchable games found under {}", dir.display());
        return Ok(());
    }
    for c in &candidates {
        let dup = if c.duplicate {
            format!("  [duplicate: {}]", c.duplicate_reason)
        } else {
            String::new()
        };
        println!(
            "{:<10} {:<24} {}{}",
            format!("{:?}", c.kind),
            c.derived_id,
            c.exec_path,
            dup
        );
    }
    Ok(())
}

pub(crate) fn cmd_set_favorite(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let value = parse_bool_flag(args, "value")?;
    library::set_favorite(&games_root(args), game_id, value)?;
    println!("{game_id} favorite={value}");
    Ok(())
}

pub(crate) fn cmd_set_hidden(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let value = parse_bool_flag(args, "value")?;
    library::set_hidden(&games_root(args), game_id, value)?;
    println!("{game_id} hidden={value}");
    Ok(())
}

pub(crate) fn cmd_add_tag(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let tag = flag(args, "tag").context("--tag <name> is required")?;
    let meta = library::add_tag(&games_root(args), game_id, tag)?;
    println!("{game_id} tags={}", meta.tags.join(", "));
    Ok(())
}

pub(crate) fn cmd_remove_tag(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let tag = flag(args, "tag").context("--tag <name> is required")?;
    let meta = library::remove_tag(&games_root(args), game_id, tag)?;
    println!("{game_id} tags={}", meta.tags.join(", "));
    Ok(())
}

pub(crate) fn cmd_playtime(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let seconds: u64 = flag(args, "add-seconds")
        .context("--add-seconds <n> is required")?
        .parse()
        .context("--add-seconds must be a non-negative integer")?;
    let meta = library::add_play_seconds(&games_root(args), game_id, seconds)?;
    println!(
        "{game_id} total playtime: {:.1}h",
        meta.play_seconds as f64 / 3600.0
    );
    Ok(())
}

pub(crate) fn cmd_snapshot(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let root = games_root(args);
    match args.subcommand.as_deref() {
        Some("export") => {
            let dest = flag(args, "dest").context("--dest <file.zip> is required")?;
            let files = savesnap::export_save_snapshot(&root, game_id, Path::new(dest))?;
            println!("exported {} save file(s) for {game_id}:", files.len());
            for f in &files {
                println!("  - {f}");
            }
        }
        Some("import") => {
            let src = flag(args, "from").context("--from <file.zip> is required")?;
            let files = savesnap::import_save_snapshot(&root, game_id, Path::new(src))?;
            println!("restored {} save file(s) for {game_id}:", files.len());
            for f in &files {
                println!("  - {f}");
            }
        }
        _ => bail!("usage: boiler-cli snapshot export|import --game <id> ..."),
    }
    Ok(())
}

pub(crate) fn cmd_desktop_entry(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let root = games_root(args);

    // Resolve title/exec line from the library (installed or local).
    let rows = library::list_library(&root)?;
    let row = rows
        .iter()
        .find(|r| match &r.source {
            library::LibrarySource::Installed(rec) => rec.game_id == game_id,
            library::LibrarySource::Local(e) => e.game_id == game_id,
        })
        .with_context(|| format!("game '{game_id}' not found in the library"))?;

    let (title, exec_line, icon) = match &row.source {
        library::LibrarySource::Installed(rec) => (
            rec.game_id.clone(),
            flag(args, "exec")
                .map(str::to_owned)
                .unwrap_or_else(|| "boiler-cli launch".to_owned()),
            None,
        ),
        library::LibrarySource::Local(e) => {
            let exec = desktop::render_exec_line(
                &e.exec_path,
                if flag(args, "exec").is_some() {
                    &[]
                } else {
                    &e.args
                },
            );
            (
                e.title.clone(),
                flag(args, "exec")
                    .map(|p| desktop::render_exec_line(p, &e.args))
                    .unwrap_or(exec),
                e.icon_path.as_deref().map(PathBuf::from),
            )
        }
    };

    let dest_dir = flag(args, "dest-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs_home().join(".local/share/applications"));
    let path =
        desktop::write_desktop_entry(&dest_dir, game_id, &title, &exec_line, icon.as_deref())?;
    println!("wrote {}", path.display());

    if flag(args, "print-handler").is_some() {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        println!(
            "boiler:// handler mimeinfo:\n{}",
            desktop::boiler_handler_mimeinfo(&file_name)
        );
        println!(
            "register with: {}",
            desktop::boiler_handler_register_command(&path)?
        );
    }
    println!("deep link: {}", desktop::boiler_url(game_id)?);
    Ok(())
}

pub(crate) fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}
