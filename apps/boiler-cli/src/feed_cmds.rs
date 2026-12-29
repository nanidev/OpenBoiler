//! Feed authoring & transport CLI commands: provenance catalog building,
//! feed scaffolding/signing/publishing/verification, torrent limits, and
//! custom source onboarding.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _, Result};
use boiler_core::{catalog, sources};

use boiler_core::sources::resolve_sources;

use crate::{confirm_prompt, flag, load_sources_config, Args};

pub(crate) fn cmd_sources_list(args: &Args) -> Result<()> {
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

/// Reproducible provenance catalog builder: reads a JSON spec with an
/// allowlist and game/artifact entries, downloads each artifact over HTTPS,
/// computes real BLAKE3/SHA-256 digests, and writes the catalog files.
pub(crate) fn cmd_build_catalog(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_init_feed(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_sign_feed(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_publish_bundle(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_verify_feed(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_torrent_limits(args: &Args) -> Result<()> {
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
pub(crate) fn cmd_sources_add(args: &Args) -> Result<()> {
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
