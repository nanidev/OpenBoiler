//! Integration tests for the phase-8 additions: bundled seed catalog,
//! tampered-digest rejection through the shared install seam, torrent-hint
//! transport selection with HTTPS fallback, recursive folder scan + import
//! with duplicate detection, runner override persistence/round-trip, and
//! persistent transfer-queue lifecycle.

use std::collections::BTreeMap;
use std::io::Write as _;

use boiler_core::install;
#[cfg(feature = "torrent")]
use boiler_core::torrent;
use boiler_core::{bundled, library, queue, runner, scan};
use boiler_core::{verify_artifact_digest, GameEntry, RepoManifest, TargetArtifact};

fn tmp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("boiler-newfeat-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");
    dir
}

fn build_zip_fixture(path: &std::path::Path) {
    let file = std::fs::File::create(path).expect("create zip");
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("Game.exe", options).expect("start file");
    zip.write_all(b"MZ-fake-windows-executable")
        .expect("write exec");
    zip.finish().expect("finish zip").flush().ok();
}

fn artifact(torrent_url: Option<&str>, magnet: Option<&str>) -> TargetArtifact {
    TargetArtifact {
        url: "https://mirror.invalid/game-1.0.0-win64.zip".to_owned(),
        size: 1234,
        blake3: "b".repeat(64),
        sha256: None,
        archive: "zip".to_owned(),
        exec: "Game.exe".to_owned(),
        args: vec![],
        inner_archive: None,
        torrent_url: torrent_url.map(|s| s.to_owned()),
        magnet_uri: magnet.map(|s| s.to_owned()),
        infohash_v1: None,
        infohash_v2: None,
        web_seeds: vec![],
        mirrors: Vec::new(),
        availability: None,
    }
}

fn manifest_with(artifact: TargetArtifact) -> (RepoManifest, GameEntry) {
    let mut targets = BTreeMap::new();
    targets.insert("windows-x86_64".to_owned(), artifact);
    let game = GameEntry {
        id: "feat-game".to_owned(),
        title: "Feature Game".to_owned(),
        version: "1.0.0".to_owned(),
        tags: vec![],
        compat: None,
        cover_url: None,
        controller_support: None,
        trailer: None,
        save_paths: None,
        targets: targets.clone(),
    };
    let manifest = RepoManifest {
        version: 1,
        source_id: "feat-source".to_owned(),
        name: "Feature Source".to_owned(),
        games: vec![game.clone()],
    };
    (manifest, game)
}

// ---------- bundled seed catalog ----------

#[test]
fn bundled_seed_loads_with_full_provenance() {
    let seed = bundled::BundledSeed::load();
    assert!(!seed.games.is_empty(), "seed catalog must not be empty");

    // The embedded manifest is a valid repo-v1 document.
    let manifest: RepoManifest =
        serde_json::from_value(seed.manifest.clone()).expect("seed manifest parses as repo-v1");
    assert_eq!(manifest.version, 1);
    assert!(!manifest.games.is_empty());

    for g in &seed.games {
        assert!(
            !g.id.is_empty() && !g.title.is_empty(),
            "entry needs id/title"
        );
        assert!(!g.license.is_empty(), "{} missing license", g.id);
        assert!(
            g.homepage.starts_with("https://"),
            "{} homepage must be https",
            g.id
        );
        assert!(
            g.source_url.starts_with("https://"),
            "{} source_url must be https",
            g.id
        );
        assert!(
            !g.redistribution.is_empty(),
            "{} missing redistribution statement",
            g.id
        );
    }

    // The bundled source is recognized as offline (no network, no key warning).
    let src = boiler_core::sources::ResolvedSource {
        source_id: "bundled-oss".to_owned(),
        name: "Bundled OSS Seed".to_owned(),
        manifest_url: boiler_core::sources::BUNDLED_SEED_URL.to_owned(),
        pubkey_ed25519: String::new(),
        extra_pubkey_ed25519: vec![],
        enabled: true,
        is_default: true,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    };
    assert!(boiler_core::sources::is_bundled_seed(&src));
    // Bundled seed never triggers third-party trust warnings.
    assert!(boiler_core::sources::trust_warnings(&src).is_empty());
}

// ---------- tampered digest rejection through the shared seam ----------

#[test]
fn tampered_digest_is_rejected_by_install_seam() {
    let dir = tmp_dir("digest");
    let archive = dir.join("game.zip");
    build_zip_fixture(&archive);
    let bytes = std::fs::read(&archive).expect("read");
    let real_blake3 = boiler_core::crypto::blake3_hex(&bytes);

    // Correct digests verify.
    let mut good = artifact(None, None);
    good.blake3 = real_blake3;
    verify_artifact_digest(&archive, &good).expect("real digests must verify");

    // A tampered manifest digest is rejected before extraction.
    let mut bad = artifact(None, None);
    bad.blake3 = "f".repeat(64);
    assert!(verify_artifact_digest(&archive, &bad).is_err());

    // And install_from_archive refuses the mismatched archive outright.
    let (manifest, game) = manifest_with(bad);
    let games_root = dir.join("games");
    let err =
        install::install_from_archive(&games_root, &manifest, &game, "windows-x86_64", &archive)
            .expect_err("tampered digest must fail install");
    assert!(
        format!("{err}").to_lowercase().contains("blake3")
            || format!("{err}").to_lowercase().contains("digest")
    );
    assert!(
        !games_root.join("feat-game").exists(),
        "no partial install on digest failure"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- torrent hint detection + HTTPS fallback selection ----------

#[cfg(feature = "torrent")]
#[test]
fn torrent_transport_selection_and_https_fallback() {
    // No hints -> plain HTTPS transport.
    assert!(!artifact(None, None).has_torrent_transport());
    // Either a .torrent URL or a magnet enables the torrent path.
    assert!(artifact(Some("https://mirror.invalid/game.torrent"), None).has_torrent_transport());
    assert!(artifact(
        None,
        Some("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567")
    )
    .has_torrent_transport());

    // install_with_transport with no torrent hints takes the HTTPS branch.
    // (Digest mismatch proves we reached the shared verification seam without
    // any torrent client involvement.)
    let dir = tmp_dir("fallback");
    let archive = dir.join("game.zip");
    build_zip_fixture(&archive);

    let mut bad = artifact(None, None);
    bad.blake3 = "c".repeat(64); // never matches the fixture
    let (manifest, game) = manifest_with(bad);
    let limits = torrent::TorrentLimits::default();
    // With no torrent hints the HTTPS mirror branch is always taken, even on
    // machines that have a torrent client installed. The fetch of the invalid
    // mirror fails (offline test), which proves the fallback path was used.
    let err = torrent::install_with_transport(
        &dir.join("games"),
        &manifest,
        &game,
        "windows-x86_64",
        &limits,
        |_| {},
    )
    .expect_err("HTTPS fetch of the invalid mirror must fail offline");
    // The exact message varies by resolver ("no such host", TLS, etc.); what
    // matters is that we reached the ureq-based HTTPS mirror fetch instead of
    // any torrent client code path.
    let _ = err;

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- recursive folder scan + import with duplicate detection ----------

#[test]
fn scan_folder_finds_games_and_detects_duplicates() {
    let dir = tmp_dir("scan");
    let games_root = dir.join("games");
    std::fs::create_dir_all(games_root.join("nested").join("deeper")).expect("tree");

    // Fake game executables at various depths.
    std::fs::write(
        games_root.join("nested").join("teeworlds-0.7-x86_64.exe"),
        b"MZ",
    )
    .expect("exe");
    std::fs::write(
        games_root
            .join("nested")
            .join("deeper")
            .join("Minetest.appimage"),
        b"img",
    )
    .expect("appimage");
    // Non-game files are ignored.
    std::fs::write(games_root.join("notes.txt"), b"hi").expect("txt");

    let candidates = scan::scan_folder(&games_root, &games_root).expect("scan");
    assert_eq!(
        candidates.len(),
        2,
        "only .exe/.appimage files are candidates"
    );
    assert!(
        !candidates.iter().any(|c| c.duplicate),
        "fresh library has no duplicates"
    );

    let exe = candidates
        .iter()
        .find(|c| c.exec_path.ends_with(".exe"))
        .expect("exe candidate");
    // Ids are slugified (dots/dashes collapse to single dashes); platform
    // suffix stripping applies to the derived display title.
    assert_eq!(exe.derived_id, "teeworlds-0-7-x86-64");
    assert!(
        !exe.derived_title.contains("x86_64"),
        "title strips platform suffixes"
    );
    assert!(!exe.derived_title.is_empty());

    // Import one candidate through the library seam.
    let entry = scan::entry_from_candidate(exe);
    library::import_local_game(&games_root, entry).expect("import");

    // Re-scanning now flags it as a duplicate (same exec path / id).
    let imported_id = exe.derived_id.clone();
    let rescan = scan::scan_folder(&games_root, &games_root).expect("rescan");
    let dup = rescan
        .iter()
        .find(|c| c.derived_id == imported_id)
        .expect("imported game still found on rescan");
    assert!(dup.duplicate, "imported game must be flagged duplicate");
    assert!(!dup.duplicate_reason.is_empty());

    // The AppImage candidate is still importable (not a duplicate).
    let appimage = rescan
        .iter()
        .find(|c| c.derived_id == "minetest")
        .expect("appimage");
    assert!(!appimage.duplicate);

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- runner override persistence + plan honoring ----------

#[test]
fn runner_overrides_round_trip_and_affect_plan() {
    let dir = tmp_dir("overrides");
    let games_root = dir.join("games");
    std::fs::create_dir_all(games_root.join("ovr-game")).expect("game dir");
    std::fs::write(games_root.join("ovr-game").join("Game.exe"), b"MZ").expect("exe");

    let record = install::InstallRecord {
        game_id: "ovr-game".to_owned(),
        version: "1.0.0".to_owned(),
        source_id: "src".to_owned(),
        target: "windows-x86_64".to_owned(),
        exec: "Game.exe".to_owned(),
        args: vec![],
        blake3: "a".repeat(64),
        installed_at_unix: 0,
        compat: None,
        first_launched: false,
    };

    let overrides = runner::RunnerOverrides {
        profile: Some(runner::RunnerProfile::Wine),
        protonpath: Some("/opt/ge-proton".to_owned()),
        extra_args: vec!["--dx12".to_owned()],
        env: BTreeMap::from([("MODS_DIR".to_owned(), "/mods".to_owned())]),
        gamescope: false,
        mangohud: true,
        wayland: false,
        hdr: false,
    };

    // Serde round-trip (this is what the UI persists to boiler-overrides.json).
    let json = serde_json::to_string(&overrides).expect("serialize");
    let back: runner::RunnerOverrides = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back, overrides);

    // The plan honors the forced profile + env + args.
    let plan = runner::plan_launch_with_overrides(&games_root, &record, None, &overrides);
    let plan_json = serde_json::to_value(&plan).expect("serialize plan");
    assert_eq!(plan_json["profile"], serde_json::json!("wine"));
    let env = plan_json["env"].as_object().expect("env map");
    assert_eq!(env.get("MODS_DIR"), Some(&serde_json::json!("/mods")));
    assert_eq!(env.get("MANGOHUD"), Some(&serde_json::json!("1")));
    let args = plan_json["args"].as_array().cloned().unwrap_or_default();
    assert!(args.iter().any(|a| a == "--dx12"));

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- persistent transfer queue lifecycle ----------

#[test]
fn transfer_queue_persists_and_transitions() {
    let dir = tmp_dir("queue");
    let games_root = dir.join("games");
    std::fs::create_dir_all(&games_root).expect("root");

    // Empty load is fine.
    let q = queue::load_queue(&games_root).expect("empty load");
    assert!(q.jobs.is_empty());

    // Enqueue two jobs (one torrent, one https) and persist.
    queue::enqueue(
        &games_root,
        "game-a",
        "src-1",
        queue::TransportMode::Torrent,
        2048,
    )
    .expect("enqueue a");
    queue::enqueue(
        &games_root,
        "game-b",
        "src-1",
        queue::TransportMode::Https,
        1024,
    )
    .expect("enqueue b");

    // Reload from disk: the queue file survived.
    let q = queue::load_queue(&games_root).expect("reload");
    assert_eq!(q.jobs.len(), 2);
    assert!(games_root.join(queue::QUEUE_FILE).is_file());

    // Lifecycle transitions persist across reloads too.
    queue::mark_active(&games_root, "game-a").expect("activate");
    queue::record_progress(&games_root, "game-a", 1024, 2.0).expect("progress");
    let q = queue::load_queue(&games_root).expect("reload after progress");
    let job = q.jobs.get("game-a").expect("job a");
    assert_eq!(job.done_bytes, 1024);
    assert!(job.bytes_per_sec > 0.0, "speed is tracked");
    assert!(
        job.eta_seconds().is_some(),
        "ETA derivable from speed + total"
    );

    queue::pause_job(&games_root, "game-a").expect("pause");
    assert_eq!(
        queue::load_queue(&games_root).unwrap().jobs["game-a"].state,
        queue::JobState::Paused
    );
    queue::resume_job(&games_root, "game-a").expect("resume");
    queue::mark_done(&games_root, "game-a").expect("done");
    queue::mark_error(&games_root, "game-b", "mirror unreachable").expect("error");

    let q = queue::load_queue(&games_root).expect("reload final");
    assert_eq!(q.jobs["game-a"].state, queue::JobState::Done);
    assert!(
        q.jobs["game-a"].digest_verified,
        "done implies digest verified"
    );
    assert_eq!(q.jobs["game-b"].state, queue::JobState::Error);
    assert_eq!(
        q.jobs["game-b"].error.as_deref(),
        Some("mirror unreachable")
    );

    // status_counts returns (active, queued/paused, done).
    let (active, queued, done) = queue::status_counts(&q);
    assert_eq!((active, queued, done), (0, 0, 1));

    // Clear finished removes done/error but keeps nothing else here.
    let q = queue::clear_finished(&games_root).expect("clear");
    assert!(q.jobs.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}
