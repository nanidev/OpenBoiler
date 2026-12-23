//! v1.3.0 regression tests: playtime / `last_played_unix` persistence across
//! game upgrades and manifest reloads, local feed preview edge cases (missing
//! file, malformed JSON), `controller_support` + `inner_archive` roundtrips
//! against the spec/repo-v1.json example document, and partial-archive
//! cleanup on Cancel.

use std::collections::BTreeMap;

use boiler_core::install;
use boiler_core::library::{self, LibrarySource};
use boiler_core::sources::preview_local_feed;
use boiler_core::{GameEntry, RepoManifest, TargetArtifact};

fn tmp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("boiler-v13reg-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");
    dir
}

/// Build a (manifest, game) pair for a single binary artifact whose blake3
/// matches `payload`, so the shared install seam verifies it end to end.
fn binary_manifest(version: &str, payload: &[u8]) -> (RepoManifest, GameEntry) {
    let digest = blake3::hash(payload).to_hex().to_string();
    let mut targets = BTreeMap::new();
    targets.insert(
        "linux-x86_64".to_owned(),
        TargetArtifact {
            url: format!("https://mirror.invalid/game-{version}.bin"),
            size: payload.len() as u64,
            blake3: digest,
            sha256: None,
            archive: "binary".to_owned(),
            exec: "Game.bin".to_owned(),
            args: vec![],
            inner_archive: None,
            torrent_url: None,
            magnet_uri: None,
            infohash_v1: None,
            infohash_v2: None,
            web_seeds: vec![],
            mirrors: Vec::new(),
            availability: None,
        },
    );
    let game = GameEntry {
        id: "playtime-game".to_owned(),
        title: "Playtime Game".to_owned(),
        version: version.to_owned(),
        tags: vec![],
        compat: None,
        cover_url: None,
        controller_support: Some("full".to_owned()),
        trailer: None,
        save_paths: None,
        targets: targets.clone(),
    };
    let manifest = RepoManifest {
        version: 1,
        source_id: "reg-source".to_owned(),
        name: "Regression Source".to_owned(),
        games: vec![game.clone()],
    };
    (manifest, game)
}

fn write_archive(dir: &std::path::Path, version: &str, payload: &[u8]) -> std::path::PathBuf {
    let path = dir.join(format!("game-{version}.bin"));
    std::fs::write(&path, payload).expect("write archive");
    path
}

// ---------- playtime / last_played_unix persistence ----------

#[test]
fn last_played_unix_survives_upgrade_and_manifest_reload() {
    let dir = tmp_dir("playtime-upgrade");
    let games_root = dir.join("games");

    // Fresh install of v1.0.0, then record play activity.
    let payload_v1 = b"playtime-game-v1-payload";
    let (manifest_v1, game_v1) = binary_manifest("1.0.0", payload_v1);
    let archive_v1 = write_archive(&dir, "1.0.0", payload_v1);
    install::install_from_archive(
        &games_root,
        &manifest_v1,
        &game_v1,
        "linux-x86_64",
        &archive_v1,
    )
    .expect("install v1");

    library::mark_played(&games_root, "playtime-game").expect("mark played");
    library::add_play_seconds(&games_root, "playtime-game", 1800).expect("add playtime");
    library::set_favorite(&games_root, "playtime-game", true).expect("favorite");

    let before = library::read_meta(&games_root, "playtime-game").expect("meta v1");
    assert!(
        before.last_played_unix > 0,
        "mark_played must stamp a timestamp"
    );
    assert_eq!(before.play_seconds, 1800);
    assert!(before.favorite);

    // Upgrade to v2.0.0: the game directory is replaced wholesale, so the
    // per-game meta file must be carried over or playtime is silently lost.
    let payload_v2 = b"playtime-game-v2-payload-with-different-bytes";
    let (manifest_v2, game_v2) = binary_manifest("2.0.0", payload_v2);
    let archive_v2 = write_archive(&dir, "2.0.0", payload_v2);
    install::install_from_archive(
        &games_root,
        &manifest_v2,
        &game_v2,
        "linux-x86_64",
        &archive_v2,
    )
    .expect("upgrade to v2");

    let after = library::read_meta(&games_root, "playtime-game").expect("meta v2");
    assert_eq!(
        after.last_played_unix, before.last_played_unix,
        "last_played_unix must survive a game upgrade"
    );
    assert_eq!(
        after.play_seconds, 1800,
        "playtime must survive a game upgrade"
    );
    assert!(after.favorite, "favorite flag must survive a game upgrade");

    // Manifest reload (simulated app restart): the unified library listing
    // re-reads records + meta from disk and must still show the metadata.
    let rows = library::list_library(&games_root).expect("list after reload");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    match &row.source {
        LibrarySource::Installed(record) => {
            assert_eq!(record.version, "2.0.0", "upgrade must update the record");
        }
        other => panic!("expected an installed row, got {other:?}"),
    }
    assert_eq!(row.meta.last_played_unix, before.last_played_unix);
    assert_eq!(row.meta.play_seconds, 1800);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade_without_prior_meta_leaves_no_meta_file() {
    // A first-time install must not fabricate a meta file; read_meta returns
    // defaults and the game dir stays free of boiler-meta.json.
    let dir = tmp_dir("playtime-fresh");
    let games_root = dir.join("games");

    let payload = b"fresh-install-payload";
    let (manifest, game) = binary_manifest("1.0.0", payload);
    let archive = write_archive(&dir, "1.0.0", payload);
    install::install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive)
        .expect("fresh install");

    let meta = library::read_meta(&games_root, "playtime-game").expect("default meta");
    assert_eq!(meta.last_played_unix, 0);
    assert!(!dir.join("games/playtime-game/boiler-meta.json").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- local feed preview edge cases ----------

#[test]
fn preview_local_feed_rejects_missing_and_malformed_files() {
    let dir = tmp_dir("preview-edge");

    // Missing file: a clear "not found" error, never a panic or empty preview.
    let missing = dir.join("does-not-exist.json");
    let err = preview_local_feed(missing.to_str().unwrap(), "").expect_err("missing must fail");
    assert!(
        err.to_string().to_lowercase().contains("not found"),
        "unexpected error for missing manifest: {err}"
    );

    // Malformed JSON: the error must point at the repo-v1.json document.
    let bad = dir.join("repo-v1.json");
    std::fs::write(&bad, b"{ this is not valid json !!").expect("write malformed");
    let err = preview_local_feed(bad.to_str().unwrap(), "").expect_err("malformed must fail");
    assert!(
        err.to_string().contains("repo-v1.json"),
        "unexpected error for malformed manifest: {err}"
    );

    // A directory instead of a file must also fail cleanly.
    let as_dir = dir.join("feed-dir");
    std::fs::create_dir_all(&as_dir).expect("mkdir");
    assert!(preview_local_feed(as_dir.to_str().unwrap(), "").is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- controller_support / inner_archive roundtrips ----------

#[test]
fn controller_support_and_inner_archive_roundtrip_via_json() {
    // Every declared controller_support value must survive a serialize ->
    // deserialize cycle, and omitted values must stay absent (backward
    // compatibility with pre-v1.3 manifests).
    for support in [Some("full"), Some("partial"), Some("none"), None] {
        let mut targets = BTreeMap::new();
        targets.insert(
            "windows-x86_64".to_owned(),
            TargetArtifact {
                url: "https://mirror.invalid/rt.zip".to_owned(),
                size: 10,
                blake3: "c".repeat(64),
                sha256: None,
                archive: "zip".to_owned(),
                exec: "Game.exe".to_owned(),
                args: vec![],
                inner_archive: Some("rt_1.0.0/windows-amd64.zip".to_owned()),
                torrent_url: None,
                magnet_uri: None,
                infohash_v1: None,
                infohash_v2: None,
                web_seeds: vec![],
                mirrors: Vec::new(),
                availability: None,
            },
        );
        let game = GameEntry {
            id: "rt-game".to_owned(),
            title: "Roundtrip Game".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec![],
            compat: None,
            cover_url: None,
            controller_support: support.map(|s| s.to_owned()),
            trailer: None,
            save_paths: None,
            targets: targets.clone(),
        };
        let manifest = RepoManifest {
            version: 1,
            source_id: "rt-source".to_owned(),
            name: "Roundtrip Source".to_owned(),
            games: vec![game],
        };

        let json = serde_json::to_string(&manifest).expect("serialize");
        let back: RepoManifest = serde_json::from_str(&json).expect("deserialize");
        let g = &back.games[0];
        assert_eq!(g.controller_support.as_deref(), support);
        assert_eq!(
            g.targets["windows-x86_64"].inner_archive.as_deref(),
            Some("rt_1.0.0/windows-amd64.zip")
        );

        // Omitted optional fields must not appear in the JSON at all, so old
        // parsers keep working on manifests produced by v1.3+.
        if support.is_none() {
            assert!(
                !json.contains("controller_support"),
                "None controller_support must be skipped: {json}"
            );
        }
    }
}

#[test]
fn spec_repo_v1_example_games_deserialize_with_controller_metadata() {
    // The shipped schema example is the contract for feed authors: its games
    // must deserialize into GameEntry with controller_support / inner_archive
    // intact, and re-serialize without loss.
    let spec_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/repo-v1.json");
    let raw = std::fs::read_to_string(&spec_path).expect("read spec/repo-v1.json");
    let doc: serde_json::Value = serde_json::from_str(&raw).expect("spec is valid JSON");

    let games: Vec<GameEntry> =
        serde_json::from_value(doc["games"].clone()).expect("spec games deserialize");
    assert_eq!(games.len(), 3);

    let arena = games
        .iter()
        .find(|g| g.id == "open-arena-x")
        .expect("open-arena-x");
    assert_eq!(arena.controller_support.as_deref(), Some("full"));

    let demo = games
        .iter()
        .find(|g| g.id == "portable-demo")
        .expect("portable-demo");
    let win = &demo.targets["windows-x86_64"];
    assert_eq!(
        win.inner_archive.as_deref(),
        Some("portable-demo_2.0.0/windows-amd64.zip")
    );

    // Trailer metadata parses in both the plain-string and object forms.
    let arena_trailer = arena.trailer.as_ref().expect("open-arena-x trailer");
    assert_eq!(
        arena_trailer.url(),
        "https://mirror.example.org/open-arena-x-trailer.mp4"
    );
    let demo_trailer = demo.trailer.as_ref().expect("portable-demo trailer");
    assert_eq!(
        demo_trailer.title(),
        Some("Portable Demo - Official Trailer")
    );

    // Optional save-path hints parse and survive the roundtrip; games without
    // them deserialize to None (and are skipped on re-serialize).
    assert_eq!(
        arena.save_paths.as_deref(),
        Some(["saves".to_string()].as_slice())
    );
    let demo_saves = demo.save_paths.as_ref().expect("portable-demo save_paths");
    assert_eq!(demo_saves.len(), 2);

    // Roundtrip: re-serializing the parsed games preserves both fields.
    let json = serde_json::to_string(&games).expect("reserialize");
    assert!(json.contains("\"controller_support\":\"full\""));
    assert!(json.contains("portable-demo_2.0.0/windows-amd64.zip"));
    assert!(json.contains("open-arena-x-trailer.mp4"));
    assert!(json.contains("\"save_paths\":[\"saves\"]"));
}

// ---------- partial archive (.part) cleanup on Cancel ----------

#[test]
fn remove_partial_archive_clears_staging_leftovers_only() {
    let dir = tmp_dir("partial-cleanup");
    let games_root = dir.join("games");
    std::fs::create_dir_all(&games_root).expect("games root");

    // Leftover staging archive + staging extraction dir for the cancelled game.
    let partial = games_root.join(".staging-cancel-game-1.0.0.archive");
    std::fs::write(&partial, b"half-downloaded-bytes").expect("write partial");
    let staging_dir = games_root.join(".staging-cancel-game-1.0.0");
    std::fs::create_dir_all(&staging_dir).expect("staging dir");

    // Unrelated files that Cancel must never touch.
    let other_partial = games_root.join(".staging-other-game-2.0.0.archive");
    std::fs::write(&other_partial, b"another-download").expect("write other partial");
    let installed = games_root.join("cancel-game");
    std::fs::create_dir_all(&installed).expect("installed dir");

    install::remove_partial_archive(&games_root, "cancel-game").expect("cancel cleanup");

    assert!(
        !partial.exists(),
        "cancelled staging archive must be removed"
    );
    assert!(staging_dir.exists(), "extraction dirs are not Cancel's job");
    assert!(
        other_partial.exists(),
        "other games' downloads must survive"
    );
    assert!(installed.exists());

    // Cancelling a game with nothing staged is a no-op success.
    install::remove_partial_archive(&games_root, "cancel-game").expect("idempotent cancel");

    let _ = std::fs::remove_dir_all(&dir);
}
