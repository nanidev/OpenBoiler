use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use boiler_core::fetch;
use boiler_core::install::{self, InstallRecord};
use boiler_core::sources::{resolve_sources, ResolvedSource, SourcesConfig};
use boiler_core::{catalog, desktop, library, runner, savesnap, sources, updates};
use boiler_core::{host_target, SignedRepoManifest};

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
struct Args {
    command: String,
    subcommand: Option<String>,
    /// Extra positionals after `<command> <sub>` (e.g. `queue retry <game-id>`).
    positional: Vec<String>,
    flags: Vec<(String, String)>,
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

fn flag<'a>(args: &'a Args, name: &str) -> Option<&'a str> {
    args.flags
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

fn games_root(args: &Args) -> PathBuf {
    flag(args, "games-root")
        .map(PathBuf::from)
        .unwrap_or_else(install::default_games_root)
}

fn load_sources_config(args: &Args) -> Result<SourcesConfig> {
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
fn resolve_source(args: &Args, config: &SourcesConfig) -> Result<ResolvedSource> {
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

fn cmd_sources_list(args: &Args) -> Result<()> {
    let config = load_sources_config(args)?;
    let resolved = resolve_sources(&config).context("resolving sources")?;
    if resolved.is_empty() {
        println!("no sources configured");
        return Ok(());
    }
    for src in &resolved {
        println!(
            "{:<24} {:<36} enabled={:<5} default={:<5} {}",
            src.source_id, src.name, src.enabled, src.is_default, src.manifest_url
        );
        if let Some(license) = &src.license {
            println!("    license: {license}");
        }
        for warning in sources::trust_warnings(src) {
            println!("    warn[{}]: {}", warning.key, warning.message);
        }
    }
    Ok(())
}

fn fetch_verified_manifest(args: &Args) -> Result<(boiler_core::RepoManifest, ResolvedSource)> {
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
        println!("no Linux runners detected (umu-run / wine on PATH, Proton under Steam)");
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

fn cmd_list(args: &Args) -> Result<()> {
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

fn cmd_import_local(args: &Args) -> Result<()> {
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

fn cmd_remove_local(args: &Args) -> Result<()> {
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

fn cmd_scan_folder(args: &Args) -> Result<()> {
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

fn cmd_set_favorite(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let value = parse_bool_flag(args, "value")?;
    library::set_favorite(&games_root(args), game_id, value)?;
    println!("{game_id} favorite={value}");
    Ok(())
}

fn cmd_set_hidden(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let value = parse_bool_flag(args, "value")?;
    library::set_hidden(&games_root(args), game_id, value)?;
    println!("{game_id} hidden={value}");
    Ok(())
}

fn parse_bool_flag(args: &Args, name: &str) -> Result<bool> {
    match flag(args, name) {
        Some("true") | Some("1") | Some("yes") => Ok(true),
        Some("false") | Some("0") | Some("no") => Ok(false),
        _ => bail!("--{name} must be true|false"),
    }
}

fn cmd_add_tag(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let tag = flag(args, "tag").context("--tag <name> is required")?;
    let meta = library::add_tag(&games_root(args), game_id, tag)?;
    println!("{game_id} tags={}", meta.tags.join(", "));
    Ok(())
}

fn cmd_remove_tag(args: &Args) -> Result<()> {
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let tag = flag(args, "tag").context("--tag <name> is required")?;
    let meta = library::remove_tag(&games_root(args), game_id, tag)?;
    println!("{game_id} tags={}", meta.tags.join(", "));
    Ok(())
}

fn cmd_playtime(args: &Args) -> Result<()> {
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

fn cmd_snapshot(args: &Args) -> Result<()> {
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

fn cmd_desktop_entry(args: &Args) -> Result<()> {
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

fn dirs_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Reproducible provenance catalog builder: reads a JSON spec with an
/// allowlist and game/artifact entries, downloads each artifact over HTTPS,
/// computes real BLAKE3/SHA-256 digests, and writes the catalog files.
fn cmd_build_catalog(args: &Args) -> Result<()> {
    let spec_path = flag(args, "spec").context("--spec <catalog.json> is required")?;
    let text = std::fs::read_to_string(Path::new(spec_path))
        .with_context(|| format!("reading catalog spec {spec_path}"))?;
    #[derive(serde::Deserialize)]
    struct Spec {
        #[serde(default)]
        allow_hosts: Vec<String>,
        games: Vec<catalog::CatalogGame>,
    }
    let spec: Spec = serde_json::from_str(&text).context("parsing catalog spec")?;

    let mut built = catalog::ProvenanceCatalog {
        generated_by: format!("boiler-cli {} build-catalog", env!("CARGO_PKG_VERSION")),
        games: Vec::new(),
    };
    for mut game in spec.games {
        for artifact in &mut game.artifacts {
            *artifact = catalog::compute_artifact_digests(&artifact.url, &spec.allow_hosts)
                .with_context(|| format!("computing digests for {}", artifact.url))?;
        }
        built.games.push(game);
    }

    let out_dir = PathBuf::from("spec");
    let json_path = flag(args, "out-json")
        .map(PathBuf::from)
        .unwrap_or_else(|| out_dir.join("third-party-catalog.json"));
    let md_path = flag(args, "out-md")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("THIRD_PARTY_CATALOG.md"));
    catalog::write_catalog_files(&json_path, &md_path, &built)?;
    println!("wrote {} and {}", json_path.display(), md_path.display());
    Ok(())
}

/// Scaffold a signable repo-v1.json feed plus an Ed25519 keypair and README.
fn cmd_init_feed(args: &Args) -> Result<()> {
    use boiler_core::feedkey::{write_private_seed, FeedKeypair};

    let source_id = flag(args, "source-id").context("--source-id <id> is required")?;
    let name = flag(args, "name").context("--name <name> is required")?;
    let out_dir: PathBuf = flag(args, "out-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{source_id}-feed")));

    // Optional gameplay trailer (https-only, same rule as every remote URL):
    // recorded in the scaffold README so developers attach it when editing games.
    let trailer_url = flag(args, "trailer-url");
    if let Some(t) = trailer_url {
        if !t.starts_with("https://") {
            bail!("--trailer-url must be an https:// URL, got '{t}'");
        }
    }

    // Reuse an existing seed when provided, otherwise generate a fresh keypair.
    let (keypair, seed_path, generated_seed) = match flag(args, "key-seed") {
        Some(path) => {
            let seed = std::fs::read_to_string(Path::new(path))
                .with_context(|| format!("reading private seed {path}"))?;
            (
                FeedKeypair::from_private_seed_b64(&seed)?,
                PathBuf::from(path),
                false,
            )
        }
        None => {
            let kp = FeedKeypair::generate();
            let path = out_dir.join("feed-private-seed.txt");
            write_private_seed(&path, &kp.private_seed_b64())?;
            (kp, path, true)
        }
    };

    std::fs::create_dir_all(&out_dir)?;
    let manifest_path = out_dir.join("repo-v1.json");
    if manifest_path.exists() && flag(args, "force").is_none() {
        bail!(
            "{} already exists (pass --force to overwrite the scaffold)",
            manifest_path.display()
        );
    }

    // Unsigned scaffold: fill in games, then run `sign-feed` to produce the
    // host-ready signed document. The signature field is intentionally empty.
    let manifest = boiler_core::RepoManifest {
        version: 1,
        source_id: source_id.to_owned(),
        name: name.to_owned(),
        games: Vec::new(),
    };
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;

    // Trailer scaffolding note: shows developers both accepted manifest forms.
    let trailer_note = match trailer_url {
        Some(t) => format!(
            "\n\nGameplay trailer (recorded from --trailer-url; add it to your game entry as\n\
             either a plain string or an object with optional poster/title):\n\n\
             \t\"trailer\": \"{t}\"\n\n\
             \t\"trailer\": {{ \"url\": \"{t}\", \"poster\": \"https://host/poster.jpg\", \"title\": \"Official Trailer\" }}\n"
        ),
        None => "\n\nOptional gameplay trailer: add a `\"trailer\"` field to a game entry -- either a\n\
                 plain https URL string or `{ \"url\": ..., \"poster\": ..., \"title\": ... }`.\n\
                 YouTube / Vimeo / PeerTube / Internet Archive embeds and self-hosted\n\
                 .mp4/.webm all work; `publish-bundle --trailer-url <https://...>` attaches one.\n"
            .to_owned(),
    };

    let readme = format!(
        "# {name} feed\n\n\
         Files:\n\
         - repo-v1.json   unsigned manifest scaffold (edit `games`, keep HTTPS urls)\n\
         - {}   Ed25519 private seed -- NEVER commit or ship this file.\n\n\
         Public key (publish out-of-band so clients can pin it):\n\n    {}\n\n\
         Release workflow:\n\
         1. Edit repo-v1.json: add games with per-target artifacts (url, size, archive,\n\
            exec). Optional torrent hints: torrent_url / magnet_uri / web_seeds.\n\
         2. Compute digests and sign in one step:\n\n\
            boiler-cli sign-feed --manifest repo-v1.json \\\n\
                --digest <target-key>=<local-file> [--key-seed {}]\n\n\
         3. Host the signed repo-v1.json over HTTPS alongside your artifacts.\n\
         4. Clients add this source with `boiler-cli sources add` and verify every\n\
            download with Ed25519 + BLAKE3/SHA-256 before install.\n{trailer_note}",
        seed_path.display(),
        keypair.public_key_b64(),
        seed_path.display(),
    );
    std::fs::write(out_dir.join("README.md"), readme)?;

    println!("scaffold written to {}", out_dir.display());
    println!("  manifest:   {}", manifest_path.display());
    if generated_seed {
        println!(
            "  private seed: {} (owner-only; never commit)",
            seed_path.display()
        );
    }
    println!("  public key:  {}", keypair.public_key_b64());
    println!();
    println!("next steps:");
    println!(
        "  1. Edit repo-v1.json: add games with per-target artifacts (url, size, archive, exec)"
    );
    println!("     optional fields: controller_support (full|partial), inner_archive (<path/inside/outer.zip>), trailer (https URL or object)");
    println!(
        "  2. Compute digests + sign:  boiler-cli sign-feed --manifest {} [--digest <target-key>=<file>]",
        manifest_path.display()
    );
    println!("  3. Verify the signed feed:  boiler-cli verify-feed --manifest repo-v1.json --pubkey <public-key>");
    Ok(())
}

/// Compute BLAKE3/SHA-256 digests for local artifact files and sign the manifest.
fn cmd_sign_feed(args: &Args) -> Result<()> {
    use boiler_core::feedkey::{write_private_seed, FeedKeypair};

    let manifest_path = flag(args, "manifest").context("--manifest <repo-v1.json> is required")?;
    let text = std::fs::read_to_string(Path::new(manifest_path))
        .with_context(|| format!("reading manifest {manifest_path}"))?;
    // Accept both the unsigned scaffold and an already-signed document.
    let mut manifest: boiler_core::RepoManifest = serde_json::from_str(&text)
        .context("parsing manifest (expected a repo-v1.json document)")?;

    // --digest <target-key>=<local-file> (repeatable): fill in real digests.
    for entry in args.flags.iter().filter(|(k, _)| k == "digest") {
        let (key, path) = entry.1.split_once('=').with_context(|| {
            format!(
                "--digest expects <target-key>=<local-file>, got '{}'",
                entry.1
            )
        })?;
        let digests = boiler_core::feedkey::compute_file_digests(Path::new(path))
            .with_context(|| format!("computing digests for {path}"))?;
        let mut updated = false;
        for game in &mut manifest.games {
            if let Some(artifact) = game.targets.get_mut(key) {
                artifact.size = digests.size;
                artifact.blake3 = digests.blake3.clone();
                artifact.sha256 = Some(digests.sha256.clone());
                updated = true;
            }
        }
        if !updated {
            bail!("no target '{key}' found in any game of the manifest");
        }
    }

    // Key resolution: explicit seed file, or generate + save beside the manifest.
    let (keypair, note) = match flag(args, "key-seed") {
        Some(path) => {
            let seed = std::fs::read_to_string(Path::new(path))
                .with_context(|| format!("reading private seed {path}"))?;
            (FeedKeypair::from_private_seed_b64(&seed)?, None)
        }
        None => {
            let kp = FeedKeypair::generate();
            let seed_path = Path::new(manifest_path)
                .parent()
                .unwrap_or(Path::new("."))
                .join("feed-private-seed.txt");
            write_private_seed(&seed_path, &kp.private_seed_b64())?;
            (kp, Some(seed_path))
        }
    };

    let signed = keypair.sign_manifest(&manifest)?;
    // Verify our own signature before writing so a bad scaffold fails loudly.
    boiler_core::SignedRepoManifest::parse_and_verify_with_trust(
        &serde_json::to_string(&signed)?,
        &keypair.public_key_b64(),
        &[],
    )
    .map_err(|e| anyhow::anyhow!("self-verification failed: {e}"))?;

    let out_path = flag(args, "out")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(manifest_path));
    std::fs::write(&out_path, serde_json::to_vec_pretty(&signed)?)?;
    println!(
        "signed {} ({} games)",
        out_path.display(),
        manifest.games.len()
    );
    if let Some(seed_path) = note {
        println!(
            "new private seed: {} (owner-only; never commit)",
            seed_path.display()
        );
    }
    println!("public key: {}", keypair.public_key_b64());
    println!();
    println!("next steps:");
    println!("  1. Host the signed manifest over HTTPS alongside your artifact archives");
    println!(
        "  2. Verify locally first:  boiler-cli verify-feed --manifest {} --pubkey <public-key>",
        out_path.display()
    );
    println!("  3. Add it in OpenBoiler ? Sources (or `boiler-cli sources add`) and share the public key out-of-band");
    Ok(())
}

/// One-command release bundle: digests + signature + publish docs + self-check.
fn cmd_publish_bundle(args: &Args) -> Result<()> {
    use boiler_core::feedkey::{write_private_seed, BundleArtifact, BundleOptions, FeedKeypair};

    let source_id = flag(args, "source-id").context("--source-id <id> is required")?;
    let game_id = flag(args, "game").context("--game <id> is required")?;
    let title = flag(args, "title").context("--title <name> is required")?;
    let version = flag(args, "version").context("--version <v> is required")?;

    let mut artifacts = Vec::new();
    for entry in args.flags.iter().filter(|(k, _)| k == "artifact") {
        let (key, path) = entry.1.split_once('=').with_context(|| {
            format!("--artifact expects <target-key>=<file>, got '{}'", entry.1)
        })?;
        artifacts.push(BundleArtifact {
            target_key: key.to_owned(),
            file_path: PathBuf::from(path),
            exec: flag(args, "exec").map(str::to_owned),
        });
    }
    if artifacts.is_empty() {
        bail!("at least one --artifact <target-key>=<file> is required");
    }
    // Captured before `artifacts` moves into BundleOptions (used for the tip below).
    let has_universal_target = artifacts
        .iter()
        .any(|a| a.target_key.ends_with("universal"));

    let out_dir = flag(args, "out-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("{source_id}-feed")));

    // Key resolution: reuse an explicit seed, or generate + save owner-only.
    let (keypair, generated_seed, seed_path) = match flag(args, "key-seed") {
        Some(path) => {
            let seed = std::fs::read_to_string(Path::new(path))
                .with_context(|| format!("reading private seed {path}"))?;
            (FeedKeypair::from_private_seed_b64(&seed)?, false, None)
        }
        None => {
            std::fs::create_dir_all(&out_dir)?;
            let kp = FeedKeypair::generate();
            let path = out_dir.join("feed-private-seed.txt");
            write_private_seed(&path, &kp.private_seed_b64())?;
            (kp, true, Some(path))
        }
    };

    let opts = BundleOptions {
        source_id: source_id.to_owned(),
        name: flag(args, "name").unwrap_or_default().to_owned(),
        game_id: game_id.to_owned(),
        title: title.to_owned(),
        version: version.to_owned(),
        artifacts,
        base_url: flag(args, "base-url").map(str::to_owned),
        cover_url: flag(args, "cover-url").map(str::to_owned),
        controller_support: flag(args, "controller-support").map(str::to_owned),
        trailer_url: flag(args, "trailer-url").map(str::to_owned),
        inner_archive: flag(args, "inner-archive").map(str::to_owned),
        torrent_url: flag(args, "torrent-url").map(str::to_owned),
        magnet_uri: flag(args, "magnet").map(str::to_owned),
        web_seeds: args
            .flags
            .iter()
            .filter(|(k, _)| k == "web-seed")
            .map(|(_, v)| v.clone())
            .collect(),
        out_dir: Some(out_dir),
    };

    let mut report = boiler_core::feedkey::build_release_bundle(&opts, &keypair)?;
    report.generated_seed = generated_seed;
    report.private_seed_path = seed_path.as_ref().map(|p| p.to_string_lossy().into_owned());

    println!("release bundle written to {}", report.out_dir);
    println!("  manifest:   {}", report.manifest_path);
    println!("  checksums:  {}", report.checksums_path);
    println!("  publish doc:{}", report.publish_doc_path);
    if generated_seed {
        println!(
            "  private seed:{} (owner-only; NEVER commit or ship this file)",
            report.private_seed_path.as_deref().unwrap_or("?")
        );
    }
    println!("  public key: {}", report.public_key_b64);
    println!("  fingerprint (verify out-of-band): {}", report.fingerprint);

    // Copyable one-click invite link for players/developers. Recipients paste
    // it into OpenBoiler ? Sources ? Add Source; it only pre-fills the form.
    let manifest_url = match &opts.base_url {
        Some(base) => format!("{}/repo-v1.json", base.trim_end_matches('/')),
        None => "https://REPLACE-WITH-HOST/repo-v1.json".to_owned(),
    };
    println!(
        "  share link: {}",
        boiler_core::feedkey::build_share_link(
            &manifest_url,
            &report.public_key_b64,
            Some(&opts.name),
        )
    );

    let mut failed = 0;
    for c in &report.checks {
        let mark = if c.ok { "ok  " } else { "FAIL" };
        println!("  [{mark}] {}: {}", c.name, c.detail);
        if !c.ok {
            failed += 1;
        }
    }
    if failed > 0 || !report.all_ok() {
        bail!("self-verification reported {failed} failing check(s)");
    }
    println!(
        "self-verification: all {} checks passed",
        report.checks.len()
    );

    // Clear next steps so a first-time publisher knows exactly what to do.
    println!();
    println!("next steps:");
    println!("  1. Upload the artifact archive(s) and repo-v1.json to an https host");
    if opts.base_url.is_none() {
        println!("     (then re-run with --base-url https://your-host so URLs are real), or edit the manifest URLs by hand");
    }
    println!(
        "  2. Verify the published feed:   boiler-cli verify-feed --manifest {} --pubkey <public-key>",
        report.manifest_path
    );
    println!("  3. Add it in OpenBoiler ? Sources (paste the share link above; recipients confirm trust)");
    if opts.controller_support.is_none() {
        println!(
            "  tip: --controller-support full|partial labels controller support on the game card"
        );
    }
    if opts.trailer_url.is_none() {
        println!(
            "  tip: --trailer-url <https://...> attaches a gameplay trailer (YouTube/Vimeo/PeerTube/self-hosted video)"
        );
    }
    if opts.inner_archive.is_none() && has_universal_target {
        println!("  tip: wrapped bundles can declare --inner-archive <path/inside/outer.zip>");
    }
    Ok(())
}

/// Local "Verify & Test Feed" dry run (signature + https URLs + local digests).
fn cmd_verify_feed(args: &Args) -> Result<()> {
    let manifest_path = flag(args, "manifest").context("--manifest <repo-v1.json> is required")?;
    let checks =
        boiler_core::feedkey::verify_feed_bundle(Path::new(manifest_path), flag(args, "pubkey"))?;

    let failed = checks.iter().filter(|c| !c.ok).count();
    if flag(args, "json").is_some() {
        println!("{}", serde_json::to_string_pretty(&checks)?);
    } else {
        for c in &checks {
            let mark = if c.ok { "ok  " } else { "FAIL" };
            println!("[{mark}] {}: {}", c.name, c.detail);
        }
    }
    if failed > 0 {
        eprintln!("{failed} check(s) failed - fix the feed before publishing.");
        std::process::exit(1);
    }
    println!("feed verified: all {} checks passed", checks.len());
    println!();
    println!("next steps:");
    println!(
        "  1. Host repo-v1.json + artifact archives over HTTPS (URLs in the manifest must match)"
    );
    println!("  2. Share the public key out-of-band so clients can pin it");
    println!("  3. Add the source in OpenBoiler ? Sources, or: boiler-cli sources add --source-id <id> --manifest-url <https://.../repo-v1.json> --pubkey <public-key>");
    Ok(())
}

/// Show or update BitTorrent client limits.
fn cmd_torrent_limits(args: &Args) -> Result<()> {
    let mut limits = boiler_core::torrent::load_limits();
    match args.subcommand.as_deref() {
        None | Some("get") => {}
        Some("set") => {
            if let Some(v) = flag(args, "max-download-kbps") {
                limits.max_download_kbps = Some(
                    v.parse()
                        .context("--max-download-kbps must be a non-negative integer")?,
                );
            }
            if let Some(v) = flag(args, "max-upload-kbps") {
                limits.max_upload_kbps = Some(
                    v.parse()
                        .context("--max-upload-kbps must be a non-negative integer")?,
                );
            }
            if let Some(v) = flag(args, "pause-on-launch") {
                limits.pause_on_launch = matches!(v, "true" | "1" | "yes");
            }
            if let Some(v) = flag(args, "seed-ratio-stop") {
                limits.seed_ratio_stop =
                    Some(v.parse().context("--seed-ratio-stop must be a number")?);
            }
            boiler_core::torrent::save_limits(&limits)?;
        }
        Some(other) => bail!("usage: torrent-limits get|set [...] (got '{other}')"),
    }

    println!(
        "torrent limits ({})",
        boiler_core::torrent::limits_path().display()
    );
    println!(
        "  max_download_kbps: {}",
        limits
            .max_download_kbps
            .map_or("unlimited".to_owned(), |v| v.to_string())
    );
    println!(
        "  max_upload_kbps:   {}",
        limits
            .max_upload_kbps
            .map_or("unlimited".to_owned(), |v| v.to_string())
    );
    println!("  pause_on_launch:   {}", limits.pause_on_launch);
    println!(
        "  seed_ratio_stop:   {}",
        limits
            .seed_ratio_stop
            .map_or("keep seeding".to_owned(), |v| format!("{v}"))
    );
    let clients = boiler_core::torrent::available_clients();
    if clients.is_empty() {
        println!("  clients detected: none (aria2c / transmission-remote / rqbit)");
    } else {
        println!("  clients detected: {}", clients.join(", "));
    }
    Ok(())
}

/// Add a custom/third-party source after an explicit trust confirmation.
fn cmd_sources_add(args: &Args) -> Result<()> {
    let id = flag(args, "id").context("--id <id> is required")?;
    let name = flag(args, "name").context("--name <name> is required")?;
    let url = flag(args, "url").context("--url <https://...> is required")?;
    if !url.starts_with("https://") {
        bail!("manifest_url must be https:// (got '{url}')");
    }

    println!("{}", boiler_core::feedkey::THIRD_PARTY_FEED_WARNING);
    let confirmed = flag(args, "yes").is_some() || confirm_prompt()?;
    if !confirmed {
        eprintln!("aborted: source not added");
        std::process::exit(2);
    }

    let mut config = load_sources_config(args)?;
    if config.custom_sources.iter().any(|s| s.source_id == id) {
        bail!("source '{id}' already exists in custom sources");
    }
    // Without a pinned key the source can never verify: refuse rather than warn.
    let pubkey = flag(args, "key").context("--key <base64-ed25519> is required")?;
    config.custom_sources.push(sources::DefaultSource {
        source_id: id.to_owned(),
        name: name.to_owned(),
        manifest_url: url.to_owned(),
        pubkey_ed25519: pubkey.to_owned(),
        extra_pubkey_ed25519: Vec::new(),
        enabled_by_default: true,
        license: flag(args, "license").map(str::to_owned),
        homepage: flag(args, "homepage").map(str::to_owned),
        source_url: None,
        redistribution: flag(args, "redistribution").map(str::to_owned),
        trademark_status: None,
    });
    sources::save_user_config(&config)?;
    println!(
        "added custom source '{id}' to {}",
        sources::user_config_path().display()
    );
    Ok(())
}

/// Interactive y/N confirmation on stdin (used for third-party feed warnings).
fn confirm_prompt() -> Result<bool> {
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
        ("sources", Some("list")) => cmd_sources_list(&args),
        ("sources", Some("add")) => cmd_sources_add(&args),
        ("init-feed", _) => cmd_init_feed(&args),
        ("sign-feed", _) => cmd_sign_feed(&args),
        ("publish-bundle", _) => cmd_publish_bundle(&args),
        ("verify-feed", _) => cmd_verify_feed(&args),
        ("torrent-limits", _) => cmd_torrent_limits(&args),
        ("manifest", Some("verify")) => cmd_manifest_verify(&args),
        ("install", _) => cmd_install(&args),
        ("check-updates", _) => cmd_check_updates(&args),
        ("verify-installed", _) => cmd_verify_installed(&args),
        ("launch", _) => cmd_launch(&args),
        ("uninstall", _) => cmd_uninstall(&args),
        ("rollback", _) => cmd_rollback(&args),
        ("disk-usage", _) => cmd_disk_usage(&args),
        ("runners", _) => cmd_runners(&args),
        ("list", _) => cmd_list(&args),
        ("scan-folder", _) => cmd_scan_folder(&args),
        ("import-local", _) => cmd_import_local(&args),
        ("remove-local", _) => cmd_remove_local(&args),
        ("queue", _) => cmd_queue(&args),
        ("set-favorite", _) => cmd_set_favorite(&args),
        ("set-hidden", _) => cmd_set_hidden(&args),
        ("add-tag", _) => cmd_add_tag(&args),
        ("remove-tag", _) => cmd_remove_tag(&args),
        ("playtime", _) => cmd_playtime(&args),
        ("snapshot", Some(_)) => cmd_snapshot(&args),
        ("desktop-entry", _) => cmd_desktop_entry(&args),
        ("build-catalog", _) => cmd_build_catalog(&args),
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
