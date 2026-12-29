use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use boiler_core::fetch;
use boiler_core::install::{self, InstallRecord};
use boiler_core::sources::{resolve_sources, ResolvedSource, SourcesConfig};
use boiler_core::{host_target, SignedRepoManifest};
use boiler_core::{library, runner, sources, updates};

mod feed_cmds;
mod library_cmds;

const USAGE: &str = concat!(
    "OpenBoiler CLI 1.2.1\n",
    "\n",
    "usage: boiler-cli <command> [options]\n",
    "\n",
    "commands:\n",
    "  sources list [--config <path>]\n",
    "      List resolved sources (defaults + user overrides) with trust warnings.\n",
    "      Without --config, falls back to the user config (BOILER_SOURCES_CONFIG /\n",
    "      OGL_SOURCES_CONFIG env vars).\n",
    "\n",
    "  manifest verify [--source <id> | --manifest-url <url>] [--pubkey <b64>] [--config <path>]\n",
    "      Fetch and Ed25519-verify a repo-v1.json manifest (trust set: source key + extra keys).\n",
    "\n",
    "  install --game <id> [--target <key>] [--games-root <path>] [--prefer-torrent] [source/manifest flags]\n",
    "      Download, verify digests, and atomically install a game. With\n",
    "      --prefer-torrent, fetch via a local BitTorrent client when the manifest\n",
    "      advertises torrent hints (HTTPS mirror fallback; digest checks unchanged).\n",
    "\n",
    "  check-updates [--config <path>] [source/manifest flags] [--games-root <path>]\n",
    "      Compare installed games against the verified manifest; list upgradable games.\n",
    "\n",
    "  verify-installed [--game <id>] [--json] [--games-root <path>]\n",
    "      Check installed games' records/executables (BLAKE3/SHA-256 seam); with\n",
    "      --game, check one game. Lists repair hints; exits 1 when unhealthy.\n",
    "\n",
    "  launch --game <id> [--dry-run] [--json] [--games-root <path>]\n",
    "      Launch through the planned runner (Native/Umu/Wine), or a locally imported\n",
    "      game. With --dry-run, print the resolved plan without spawning anything.\n",
    "      Playtime is recorded automatically after the game exits.\n",
    "\n",
    "  uninstall --game <id> [--games-root <path>]\n",
    "      Remove a game directory, its isolated Wine prefix, and retained revisions.\n",
    "\n",
    "  rollback --game <id> [--games-root <path>]\n",
    "      Restore the most recent retained revision of an installed game.\n",
    "\n",
    "  disk-usage [--game <id>] [--json] [--games-root <path>]\n",
    "      Report per-game disk usage (game dir, Wine prefix, shader cache).\n",
    "\n",
    "  runners\n",
    "      List auto-detected Linux runners (umu-run, system wine, Proton/GE-Proton).\n",
    "\n",
    "  list [--all] [--json] [--games-root <path>]\n",
    "      List the unified library (catalog installs + local imports) with meta.\n",
    "      --all includes hidden games; default listing hides them.\n",
    "\n",
    "  import-local --game <id> --title <name> --exec <path> [--kind binary|appimage|wine-exe|native-exe]\n",
    "                [--args \"a b c\"] [--icon <path>] [--env K=V (repeatable)]\n",
    "      Import a manual game entry (Linux binary, AppImage, Wine/Umu .exe, or\n",
    "      native Windows .exe).\n",
    "      With --exec pointing at a directory, recursively scans it for launchable\n",
    "      games and imports every non-duplicate candidate (--dry-run previews).\n",
    "\n",
    "  scan-folder --path <dir> [--games-root <path>] [--json]\n",
    "      Recursively preview launchable games under a folder with derived\n",
    "      id/title/kind defaults and duplicate detection against the library.\n",
    "\n",
    "  remove-local --game <id> [--games-root <path>]\n",
    "      Remove a locally imported game entry.\n",
    "\n",
    "  set-favorite | set-hidden --game <id> --value true|false [--games-root <path>]\n",
    "      Toggle the favorite/hidden flag on a library entry.\n",
    "\n",
    "  add-tag | remove-tag --game <id> --tag <name> [--games-root <path>]\n",
    "      Manage custom tags/collections on a library entry.\n",
    "\n",
    "  playtime --game <id> --add-seconds <n> [--games-root <path>]\n",
    "      Record a playtime session for a library entry.\n",
    "\n",
    "  snapshot export --game <id> --dest <file.zip> [--games-root <path>]\n",
    "      Export local save files to a zip snapshot (with manifest, no cloud).\n",
    "\n",
    "  snapshot import --game <id> --from <file.zip> [--games-root <path>]\n",
    "      Import a save snapshot zip (zip-slip/symlink guarded).\n",
    "\n",
    "  desktop-entry --game <id> [--title <name>] [--dest-dir <dir>] [--exec <program>]\n",
    "                [--icon <path>] [--print-handler] [--games-root <path>]\n",
    "      Generate an XDG .desktop shortcut for a library entry and print the\n",
    "      boiler:// handler registration command.\n",
    "\n",
    "  build-catalog --spec <catalog.json> [--out-json <path>] [--out-md <path>]\n",
    "                [--allow-host <host> (repeatable)]\n",
    "      Reproducible provenance builder: computes real BLAKE3/SHA-256 digests\n",
    "      from allowlisted HTTPS upstream URLs and renders THIRD_PARTY_CATALOG.md.\n",
    "\n",
    "Feed authoring (Ed25519 signing is mandatory; transport never replaces trust):\n",
    "  init-feed --source-id <id> --name <name> [--out-dir <dir>] [--key-seed <file>]\n",
    "            [--trailer-url https://host/trailer.mp4]\n",
    "      Scaffold a signable repo-v1.json, generate (or reuse) an Ed25519 feed\n",
    "      keypair, and write a README with the release workflow. The private seed is\n",
    "      written owner-only; never commit or ship it. --trailer-url records the game's\n",
    "      gameplay trailer (YouTube/Vimeo/PeerTube/Internet Archive/self-hosted video)\n",
    "      in the scaffold README so developers can attach it when editing games.\n",
    "\n",
    "  sign-feed --manifest <repo-v1.json> [--key-seed <file>] [--out <path>]\n",
    "            [--digest <target-key>=<local-file> (repeatable)]\n",
    "      Compute BLAKE3/SHA-256 digests for local artifact files, then sign the\n",
    "      manifest with the feed keypair. Without --key-seed a fresh keypair is\n",
    "      generated and its seed saved beside the manifest.\n",
    "\n",
    "  publish-bundle --source-id <id> --game <id> --title <name> --version <v>\n",
    "                 --artifact <target-key>=<file> (repeatable)\n",
    "                 [--name <feed name>] [--exec <path-in-archive>]\n",
    "                 [--base-url https://host/dir] [--out-dir <dir>] [--key-seed <file>]\n",
    "                 [--cover-url https://host/cover.png]\n",
    "                 [--trailer-url https://host/trailer.mp4 | YouTube/Vimeo/PeerTube/Archive URL]\n",
    "                 [--torrent-url <url>] [--magnet <uri>] [--web-seed <url> (repeatable)]\n",
    "      One-command release bundle: digest local archives (BLAKE3 + SHA-256),\n",
    "      sign repo-v1.json with a generated/reused Ed25519 key, and emit\n",
    "      checksums.txt + PUBLISH.md (source URL / public-key snippets, upload\n",
    "      instructions) plus a self-verification report. Exits 1 if any check fails.\n",
    "\n",
    "  verify-feed --manifest <repo-v1.json> [--pubkey <base64>] [--json]\n",
    "      Local 'Verify & Test Feed' dry run: Ed25519 signature, https-only URLs,\n",
    "      and recomputed digests for artifacts sitting beside the manifest.\n",
    "      Downloads/installs nothing. Exits 1 when any check fails.\n",
    "\n",
    "Torrent transport (optional; downloads still pass digest + path checks):\n",
    "  torrent-limits get | set [--max-download-kbps N] [--max-upload-kbps N]\n",
    "                      [--pause-on-launch true|false] [--seed-ratio-stop N]\n",
    "      Show or update BitTorrent client limits (stored in boiler-torrent.json).\n",
    "\n",
    "  queue list | retry <game-id> | clear [--json] [--games-root <path>]\n",
    "      Inspect the persistent transfer queue (state, transport mode, speed,\n",
    "      ETA, digest verification). `clear` drops finished jobs.\n",
    "\n",
    "  sources add --id <id> --name <name> --url <https://...> [--key <base64-ed25519>] [--yes]\n",
    "      Add a custom/third-party source. Prints the trust warning and requires\n",
    "      explicit confirmation (--yes or interactive) before saving.\n",
    "\n",
    "  help | --help | -h\n",
    "      Print this usage and exit 0.\n"
);

/// Minimal hand-rolled argument parser: `boiler-cli <command> [sub] [--flag value]`.
#[derive(Default)]
pub(crate) struct Args {
    pub(crate) command: String,
    pub(crate) subcommand: Option<String>,
    /// Extra positionals after `<command> <sub>` (e.g. `queue retry <game-id>`).
    pub(crate) positional: Vec<String>,
    pub(crate) flags: Vec<(String, String)>,
}

fn parse_args(argv: &[String]) -> Result<Args> {
    let mut args = Args::default();
    let mut iter = argv.iter().peekable();
    while let Some(arg) = iter.next() {
        if arg == "-h" || arg == "--help" || (args.command.is_empty() && arg == "help") {
            print!("{USAGE}");
            std::process::exit(0);
        }
        if arg.starts_with("--") {
            let key = arg.trim_start_matches('-').to_owned();
            let value = match iter.peek() {
                Some(v) if !v.starts_with("--") => iter.next().cloned().unwrap_or_default(),
                _ => "true".to_owned(),
            };
            args.flags.push((key, value));
        } else if args.command.is_empty() {
            args.command = arg.clone();
        } else if args.subcommand.is_none() {
            args.subcommand = Some(arg.clone());
        } else {
            args.positional.push(arg.clone());
        }
    }
    Ok(args)
}

pub(crate) fn flag<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    args.flags
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub(crate) fn games_root(args: &Args) -> PathBuf {
    flag(args, "games-root")
        .map(PathBuf::from)
        .unwrap_or_else(install::default_games_root)
}

pub(crate) fn load_sources_config(args: &Args) -> Result<SourcesConfig> {
    match flag(args, "config") {
        Some(path) => {
            let text = std::fs::read_to_string(Path::new(path))
                .with_context(|| format!("reading sources config {path}"))?;
            Ok(serde_json::from_str(&text)?)
        }
        // Fall back to the user config (BOILER_SOURCES_CONFIG / OGL_SOURCES_CONFIG).
        None => Ok(sources::load_user_config()),
    }
}

/// Find the source to use: --source flag, or the first enabled resolved source.
pub(crate) fn resolve_source(args: &Args, config: &SourcesConfig) -> Result<ResolvedSource> {
    let sources = resolve_sources(config).context("resolving sources")?;
    if let Some(id) = flag(args, "source") {
        return sources
            .into_iter()
            .find(|s| s.source_id == id)
            .with_context(|| format!("unknown source: {id}"));
    }
    sources
        .into_iter()
        .find(|s| s.enabled)
        .context("no enabled sources configured; pass --source or add one")
}

pub(crate) fn fetch_verified_manifest(
    args: &Args,
) -> Result<(boiler_core::RepoManifest, ResolvedSource)> {
    let config = load_sources_config(args)?;
    let source = resolve_source(args, &config)?;

    let url = flag(args, "manifest-url")
        .unwrap_or(&source.manifest_url)
        .to_owned();
    let pubkey = flag(args, "pubkey")
        .unwrap_or(&source.pubkey_ed25519)
        .to_owned();

    let text = fetch::fetch_manifest_text(&url).context("fetching manifest")?;
    // Trust set: the source's primary key plus any configured extra keys.
    let manifest = SignedRepoManifest::parse_and_verify_with_trust(
        &text,
        &pubkey,
        &source.extra_pubkey_ed25519,
    )
    .map_err(|e| anyhow::anyhow!("manifest verification failed: {e}"))?;
    Ok((manifest, source))
}

fn cmd_manifest_verify(args: &Args) -> Result<()> {
    let (manifest, source) = fetch_verified_manifest(args)?;
    println!(
        "OK  {} v{} (source: {}, games: {})",
        manifest.name,
        manifest.version,
        source.source_id,
        manifest.games.len()
    );
    for game in &manifest.games {
        let supported = game.targets.contains_key(&host_target());
        let tags = if game.tags.is_empty() {
            String::new()
        } else {
            format!(" tags={}", game.tags.join(","))
        };
        println!(
            "  - {} {} [{}]{}",
            game.id,
            game.version,
            if supported {
                "supported"
            } else {
                "no host target"
            },
            tags
        );
    }
    Ok(())
}

fn cmd_install(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let (manifest, _source) = fetch_verified_manifest(args)?;
    let game = manifest
        .games
        .iter()
        .find(|g| g.id == game_id)
        .with_context(|| format!("game '{game_id}' not found in verified manifest"))?;

    let default_target = host_target();
    let target = flag(args, "target")
        .map(str::to_owned)
        .unwrap_or(default_target);
    if !game.targets.contains_key(&target) {
        bail!("game '{game_id}' has no target '{target}'");
    }

    let root = games_root(args);
    println!(
        "installing {} v{} -> {}",
        game.id,
        game.version,
        root.display()
    );

    // Optional BitTorrent transport: still goes through digest + path checks.
    if flag(args, "prefer-torrent").is_some() {
        let limits = boiler_core::torrent::load_limits();
        let result = boiler_core::torrent::install_with_transport(
            &root,
            &manifest,
            game,
            &target,
            &limits,
            print_install_progress,
        )?;
        eprintln!();
        println!(
            "installed {} v{} at {}",
            result.record.game_id,
            result.record.version,
            result.game_dir.display()
        );
        return Ok(());
    }

    let result = install::install_game(&root, &manifest, game, &target, print_install_progress)?;
    eprintln!();
    println!(
        "installed {} v{} at {}",
        result.record.game_id,
        result.record.version,
        result.game_dir.display()
    );
    Ok(())
}

/// Render install progress on stderr: byte transfer while downloading, and
/// explicit phase lines once the archive moves into digest verification or
/// extraction (previously indistinguishable from a stalled 100% download).
fn print_install_progress(p: boiler_core::fetch::DownloadProgress) {
    use boiler_core::fetch::InstallPhase;
    match p.phase {
        InstallPhase::Verifying => eprint!("\r  verifying integrity (BLAKE3/SHA-256)...      \r"),
        InstallPhase::Extracting => eprint!("\r  extracting files...                          \r"),
        InstallPhase::Downloading => match p.fraction() {
            Some(f) => eprint!(
                "\r  {:.1}% ({}/{})",
                f * 100.0,
                p.bytes_done,
                p.bytes_total
                    .map_or_else(|| "?".to_owned(), |t| t.to_string())
            ),
            None => eprint!("\r  {} bytes", p.bytes_done),
        },
    }
}

fn print_record(r: &InstallRecord) {
    println!(
        "{:<24} v{:<10} source={:<20} exec={} blake3={}...",
        r.game_id,
        r.version,
        r.source_id,
        r.exec,
        r.blake3.chars().take(12).collect::<String>()
    );
}

fn cmd_verify_installed(args: &Args) -> Result<()> {
    let root = games_root(args);
    let json_only = flag(args, "json").is_some();
    let installed: Vec<_> = match flag(args, "game") {
        Some(id) => vec![install::read_install_record(&root, id)?
            .with_context(|| format!("game '{id}' is not installed under {}", root.display()))?],
        None => install::list_installed(&root).context("listing installed games")?,
    };
    if installed.is_empty() {
        println!("no games installed under {}", root.display());
        return Ok(());
    }

    let mut reports = Vec::with_capacity(installed.len());
    let mut all_ok = true;
    for record in &installed {
        let report = install::verify_installed_report(&root, &record.game_id)?;
        all_ok &= report.healthy;
        if json_only {
            reports.push(serde_json::json!({
                "game_id": record.game_id,
                "version": record.version,
                "source_id": record.source_id,
                "healthy": report.healthy,
                "issues": report.issues,
            }));
        } else {
            print_record(record);
            if report.healthy {
                println!("  verify: OK");
            } else {
                println!("  verify: FAILED (repair needed)");
                for issue in &report.issues {
                    println!("    - {issue}");
                }
            }
        }
    }
    if json_only {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    }
    if !all_ok {
        std::process::exit(1);
    }
    Ok(())
}

/// Inspect, retry, or clear the persistent transfer queue.
fn cmd_queue(args: &Args) -> Result<()> {
    let root = games_root(args);
    match args.subcommand.as_deref() {
        None | Some("list") => {}
        Some("clear") => {
            boiler_core::queue::clear_finished(&root)?;
            println!("cleared finished transfer jobs");
            return Ok(());
        }
        Some("retry") => {
            let game_id = args
                .positional
                .first()
                .ok_or_else(|| anyhow::anyhow!("usage: queue retry <game-id>"))?;
            boiler_core::queue::retry_job(&root, game_id)?;
            println!("re-queued transfer for '{game_id}'");
            return Ok(());
        }
        Some(other) => bail!("usage: queue list|retry <game-id>|clear (got '{other}')"),
    }

    let queue = boiler_core::queue::load_queue(&root)?;
    if flag(args, "json").is_some() {
        println!(
            "{}",
            serde_json::to_string_pretty(&queue.jobs.values().collect::<Vec<_>>())?
        );
        return Ok(());
    }
    if queue.jobs.is_empty() {
        println!("transfer queue is empty");
        return Ok(());
    }
    let (active, queued, done) = boiler_core::queue::status_counts(&queue);
    println!(
        "transfers: {} active, {} queued/paused, {} done",
        active, queued, done
    );
    for job in queue.jobs.values() {
        let speed = if job.bytes_per_sec > 0.0 {
            format!("{:.1} KiB/s", job.bytes_per_sec / 1024.0)
        } else {
            "-".to_owned()
        };
        let eta = job
            .eta_seconds()
            .map_or_else(|| "-".to_owned(), |s| format!("{s}s"));
        println!(
            "  {:<24} {:<9} {:<7} {:>10}/{:<10} speed={speed:<12} eta={eta:<8} digest={}{}",
            job.game_id,
            format!("{:?}", job.state).to_lowercase(),
            format!("{:?}", job.transport).to_lowercase(),
            job.done_bytes,
            job.total_bytes,
            if job.digest_verified { "ok" } else { "-" },
            job.error
                .as_deref()
                .map_or(String::new(), |e| format!("  error={e}")),
        );
        // Surface per-mirror failure reasons so one dead link never hides why.
        for m in &job.mirror_errors {
            println!("      mirror failed: {} ({})", m.url, m.reason);
        }
    }
    Ok(())
}

fn cmd_launch(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let root = games_root(args);

    if flag(args, "dry-run").is_some() {
        return cmd_launch_dry_run(&root, game_id, flag(args, "json").is_some());
    }

    // Locally imported games launch through the library helper; catalog
    // installs go through the planned runner.
    let local = library::load_local_library(&root)?
        .into_iter()
        .find(|e| e.game_id == game_id);
    let started = std::time::Instant::now();
    let mut child = match &local {
        Some(entry) => library::launch_local_game(&root, entry)?,
        None => install::launch_game(&root, game_id)?,
    };
    let status = child.wait()?;

    // Record playtime for the session that just ran (best effort).
    let elapsed = started.elapsed().as_secs();
    if elapsed > 0 {
        if let Err(e) = library::add_play_seconds(&root, game_id, elapsed) {
            eprintln!("warning: could not record playtime: {e}");
        }
    }

    if !status.success() {
        bail!("{game_id} exited with {status}");
    }
    Ok(())
}

/// Print the resolved launch plan (human-readable + JSON) without spawning.
fn cmd_launch_dry_run(root: &Path, game_id: &str, json_only: bool) -> Result<()> {
    // Locally imported games get a synthesized plan mirroring launch_local_game.
    let local = library::load_local_library(root)?
        .into_iter()
        .find(|e| e.game_id == game_id);
    if let Some(entry) = &local {
        let exec = PathBuf::from(&entry.exec_path);
        let (profile, program, args, wine_prefix) = match entry.kind {
            boiler_core::library::LocalGameKind::Binary
            | boiler_core::library::LocalGameKind::AppImage
            | boiler_core::library::LocalGameKind::NativeExe => (
                runner::RunnerProfile::Native,
                exec.display().to_string(),
                entry.args.clone(),
                None,
            ),
            boiler_core::library::LocalGameKind::WineExe => (
                runner::RunnerProfile::Wine,
                "wine".to_owned(),
                std::iter::once(exec.display().to_string())
                    .chain(entry.args.iter().cloned())
                    .collect(),
                Some(runner::isolated_prefix(root, &entry.game_id)),
            ),
        };
        let mut env: std::collections::BTreeMap<String, String> = entry.env.clone();
        if let Some(prefix) = &wine_prefix {
            env.insert("WINEPREFIX".to_owned(), prefix.display().to_string());
        }
        // Native plans run from the executable's parent (mirrors
        // launch_local_game); Wine/Umu plans run from the games root.
        let cwd = match profile {
            runner::RunnerProfile::Native => exec.parent().map(PathBuf::from),
            _ => None,
        };
        let plan = runner::LaunchPlan {
            profile,
            program,
            args,
            env,
            wine_prefix,
            cwd,
            runner_program: None,
        };
        return print_launch_plan(root, game_id, &plan, "local import", None, json_only);
    }

    let record = install::read_install_record(root, game_id)?
        .with_context(|| format!("game '{game_id}' is not installed under {}", root.display()))?;
    let plan = runner::plan_launch(root, &record, record.compat.as_ref());
    print_launch_plan(
        root,
        game_id,
        &plan,
        "catalog install",
        record.compat.as_ref(),
        json_only,
    )
}

fn print_launch_plan(
    _root: &Path,
    game_id: &str,
    plan: &runner::LaunchPlan,
    origin: &str,
    compat: Option<&boiler_core::CompatMetadata>,
    json_only: bool,
) -> Result<()> {
    // Preflight status is reported but never fatal in dry-run mode.
    let preflight = match plan.preflight() {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("failed: {e}"),
    };

    if !json_only {
        println!("dry-run launch plan for '{game_id}' ({origin})");
        println!("  profile:   {}", plan.profile);
        println!("  program:   {}", plan.program);
        println!(
            "  args:      {}",
            if plan.args.is_empty() {
                "(none)".to_owned()
            } else {
                plan.args.join(" ")
            }
        );
        for (key, value) in &plan.env {
            println!("  env:       {key}={value}");
        }
        if let Some(prefix) = &plan.wine_prefix {
            println!("  prefix:    {}", prefix.display());
        }
        match &plan.cwd {
            Some(cwd) => println!("  cwd:       {}", cwd.display()),
            None => println!("  cwd:       (inherited from launcher)"),
        }
        if let Some(compat) = compat {
            println!(
                "  compat:    umu_game_id={:?} store={:?} proton_pref={:?} dxvk={:?} vkd3d={:?}",
                compat.umu_game_id, compat.store, compat.proton_pref, compat.dxvk, compat.vkd3d
            );
        }
        println!("  preflight: {preflight}");
    }

    let mut value = serde_json::to_value(plan)?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("game_id".to_owned(), serde_json::json!(game_id));
        obj.insert("origin".to_owned(), serde_json::json!(origin));
        obj.insert(
            "preflight".to_owned(),
            serde_json::json!({ "status": preflight }),
        );
    }
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn cmd_uninstall(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    install::uninstall_game(&games_root(args), game_id)?;
    println!("uninstalled {game_id}");
    Ok(())
}

fn cmd_check_updates(args: &Args) -> Result<()> {
    let (manifest, source) = fetch_verified_manifest(args)?;
    let root = games_root(args);
    let available = updates::check_updates_for_root(&root, &manifest)?;
    if available.is_empty() {
        println!(
            "everything installed is up to date (source: {})",
            source.source_id
        );
        return Ok(());
    }
    for update in &available {
        println!(
            "{}: {} -> {}",
            update.game_id, update.installed_version, update.latest_version
        );
    }
    Ok(())
}

fn cmd_rollback(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let record = install::rollback_game(&games_root(args), game_id)?;
    println!("rolled back {} to v{}", record.game_id, record.version);
    Ok(())
}

fn cmd_disk_usage(args: &Args) -> Result<()> {
    let root = games_root(args);
    let json_only = flag(args, "json").is_some();
    let ids: Vec<String> = match flag(args, "game") {
        Some(id) => vec![id.to_owned()],
        None => install::list_installed(&root)?
            .into_iter()
            .map(|r| r.game_id)
            .collect(),
    };
    if ids.is_empty() {
        println!("no games installed under {}", root.display());
        return Ok(());
    }
    let mut reports = Vec::with_capacity(ids.len());
    for id in &ids {
        reports.push(install::disk_usage_report(&root, id)?);
    }
    if json_only {
        println!("{}", serde_json::to_string_pretty(&reports)?);
        return Ok(());
    }
    for report in &reports {
        let mib = |b: u64| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0));
        println!("{}:", report.game_id);
        println!("  game dir:      {}", mib(report.game_dir_bytes));
        println!("  wine prefix:   {}", mib(report.prefix_bytes));
        println!("  shader cache:  {}", mib(report.shader_cache_bytes));
    }
    Ok(())
}

fn cmd_runners(_args: &Args) -> Result<()> {
    let detected = runner::detect_runners();
    if detected.is_empty() {
        println!("no Linux runners detected (umu-run / wine, Proton compatibility directories)");
        return Ok(());
    }
    for r in &detected {
        println!(
            "{:<10} {:<24} {}",
            format!("{:?}", r.profile),
            r.name,
            r.path
        );
    }
    Ok(())
}

pub(crate) fn parse_bool_flag(args: &Args, name: &str) -> Result<bool> {
    match flag(args, name) {
        Some("true") | Some("1") | Some("yes") => Ok(true),
        Some("false") | Some("0") | Some("no") => Ok(false),
        _ => bail!("--{name} must be true|false"),
    }
}

/// Interactive y/N confirmation on stdin (used for third-party feed warnings).
pub(crate) fn confirm_prompt() -> Result<bool> {
    use std::io::{BufRead, Write as _};
    eprint!("Add this untrusted source anyway? type 'yes' to confirm: ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "yes" | "y"))
}

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = parse_args(&argv)?;
    match (args.command.as_str(), args.subcommand.as_deref()) {
        ("sources", Some("list")) => feed_cmds::cmd_sources_list(&args),
        ("sources", Some("add")) => feed_cmds::cmd_sources_add(&args),
        ("init-feed", _) => feed_cmds::cmd_init_feed(&args),
        ("sign-feed", _) => feed_cmds::cmd_sign_feed(&args),
        ("publish-bundle", _) => feed_cmds::cmd_publish_bundle(&args),
        ("verify-feed", _) => feed_cmds::cmd_verify_feed(&args),
        ("torrent-limits", _) => feed_cmds::cmd_torrent_limits(&args),
        ("manifest", Some("verify")) => cmd_manifest_verify(&args),
        ("install", _) => cmd_install(&args),
        ("check-updates", _) => cmd_check_updates(&args),
        ("verify-installed", _) => cmd_verify_installed(&args),
        ("launch", _) => cmd_launch(&args),
        ("uninstall", _) => cmd_uninstall(&args),
        ("rollback", _) => cmd_rollback(&args),
        ("disk-usage", _) => cmd_disk_usage(&args),
        ("runners", _) => cmd_runners(&args),
        ("list", _) => library_cmds::cmd_list(&args),
        ("scan-folder", _) => library_cmds::cmd_scan_folder(&args),
        ("import-local", _) => library_cmds::cmd_import_local(&args),
        ("remove-local", _) => library_cmds::cmd_remove_local(&args),
        ("queue", _) => cmd_queue(&args),
        ("set-favorite", _) => library_cmds::cmd_set_favorite(&args),
        ("set-hidden", _) => library_cmds::cmd_set_hidden(&args),
        ("add-tag", _) => library_cmds::cmd_add_tag(&args),
        ("remove-tag", _) => library_cmds::cmd_remove_tag(&args),
        ("playtime", _) => library_cmds::cmd_playtime(&args),
        ("snapshot", Some(_)) => library_cmds::cmd_snapshot(&args),
        ("desktop-entry", _) => library_cmds::cmd_desktop_entry(&args),
        ("build-catalog", _) => feed_cmds::cmd_build_catalog(&args),
        _ if args.command.is_empty() => {
            print!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("unknown command: {}\n", args.command);
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
}
