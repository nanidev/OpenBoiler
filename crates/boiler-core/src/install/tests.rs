use super::*;

/// Build a minimal manifest/game pair around one artifact.
fn binary_manifest(exec: &str, blake3: &str) -> (RepoManifest, GameEntry) {
    let mut targets = std::collections::BTreeMap::new();
    targets.insert(
        "linux-x86_64".to_owned(),
        TargetArtifact {
            url: "https://mirror.invalid/game.AppImage".to_owned(),
            size: 7,
            blake3: blake3.to_owned(),
            sha256: None,
            archive: "binary".to_owned(),
            exec: exec.to_owned(),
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
        id: "bin-game".to_owned(),
        title: "Binary Game".to_owned(),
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
        source_id: "bin-source".to_owned(),
        name: "Binary Source".to_owned(),
        games: vec![game.clone()],
    };
    (manifest, game)
}

#[test]
fn binary_artifact_installs_verified_file_at_exec_path() {
    let dir = std::env::temp_dir().join("boiler-install-binary-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    // A single-file portable executable: digest-verified, copied as-is.
    let payload = b"MZ-portable";
    let archive_path = dir.join("game.exe");
    std::fs::write(&archive_path, payload).expect("write artifact");
    let blake3 = crate::crypto::blake3_hex(payload);

    let (manifest, game) = binary_manifest("Game.bin", &blake3);
    let games_root = dir.join("games");
    let result = install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
        .expect("binary install");

    let installed =
        std::fs::read(games_root.join("bin-game").join("Game.bin")).expect("installed binary");
    assert_eq!(installed, payload);
    assert_eq!(result.record.exec, "Game.bin");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(games_root.join("bin-game").join("Game.bin"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    // A tampered artifact fails digest verification before any copy.
    let (bad_manifest, bad_game) = binary_manifest("Game.bin", &"f".repeat(64));
    let err = install_from_archive(
        &dir.join("games2"),
        &bad_manifest,
        &bad_game,
        "linux-x86_64",
        &archive_path,
    )
    .expect_err("digest mismatch must fail");
    let _ = err;

    // Traversal/absolute exec paths are rejected by the same boundary rules.
    // A failed install cleans up its staging copy of the artifact, so each
    // iteration re-writes the payload before attempting the install.
    for bad_exec in ["../evil.exe", "/etc/passwd"] {
        std::fs::write(&archive_path, payload).expect("rewrite artifact");
        let (m, g) = binary_manifest(bad_exec, &blake3);
        let outcome =
            install_from_archive(&dir.join("games3"), &m, &g, "linux-x86_64", &archive_path);
        assert!(
            matches!(outcome, Err(CoreError::PathTraversal(_))),
            "bad exec {bad_exec:?} should be rejected, got {outcome:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reinstall_retains_revision_and_cleans_up_on_failure() {
    let dir = std::env::temp_dir().join("boiler-install-revision-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");

    let payload = b"revision-payload";
    let archive_path = dir.join("game.exe");
    std::fs::write(&archive_path, payload).expect("write artifact");
    let blake3 = crate::crypto::blake3_hex(payload);
    let (manifest, game) = binary_manifest("Game.bin", &blake3);
    let games_root = dir.join("games");

    // First install lands normally.
    install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
        .expect("first install");

    // Reinstalling replaces the game and retains the previous version as a
    // revision for rollback.
    std::fs::write(&archive_path, payload).expect("rewrite artifact");
    install_from_archive(&games_root, &manifest, &game, "linux-x86_64", &archive_path)
        .expect("reinstall");
    let rev = games_root
        .join(REVISIONS_DIR)
        .join("bin-game")
        .join(game.version.clone());
    assert!(
        rev.is_dir(),
        "previous install should be retained as a revision"
    );

    // A failed reinstall (digest mismatch) must leave the current install
    // untouched and clean up staging/temp artifacts.
    let (_bad_manifest, bad_game) = binary_manifest("Game.bin", &"f".repeat(64));
    std::fs::write(&archive_path, payload).expect("rewrite artifact");
    assert!(install_from_archive(
        &games_root,
        &_bad_manifest,
        &bad_game,
        "linux-x86_64",
        &archive_path
    )
    .is_err());
    assert!(
        games_root
            .join("bin-game")
            .join(INSTALL_RECORD_FILE)
            .is_file(),
        "current install must survive a failed reinstall"
    );
    let leftovers: Vec<_> = std::fs::read_dir(&games_root)
        .expect("read games root")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".old-") || n.starts_with(".staging"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "no temp dirs should remain: {leftovers:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sanitize_component_rejects_traversal_and_separators() {
    for bad in ["", ".", "..", "a/b", "a\\b", "../x", "na\u{0}me"] {
        assert!(
            matches!(sanitize_component(bad), Err(CoreError::PathTraversal(_))),
            "should reject: {bad:?}"
        );
    }
    assert_eq!(sanitize_component("game-1").expect("valid"), "game-1");
}

#[test]
fn install_record_round_trips_through_json() {
    let record = InstallRecord {
        game_id: "g".into(),
        version: "1.0.0".into(),
        source_id: "s".into(),
        target: "windows-x86_64".into(),
        exec: "Game.exe".into(),
        args: vec!["--fullscreen".into()],
        blake3: "ab".repeat(32),
        installed_at_unix: 1_700_000_000,
        compat: None,
        first_launched: false,
    };
    let json = serde_json::to_string(&record).expect("serialize");
    let back: InstallRecord = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(back.game_id, record.game_id);
    assert_eq!(back.blake3, record.blake3);
}

#[test]
fn list_installed_skips_non_game_dirs() {
    let dir = std::env::temp_dir().join("boiler-install-list-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("game-a")).expect("tmp");
    std::fs::create_dir_all(dir.join(".staging-x")).expect("tmp");
    std::fs::write(
			dir.join("game-a").join(INSTALL_RECORD_FILE),
			r#"{"game_id":"game-a","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
		)
		.expect("record");

    let installed = list_installed(&dir).expect("list");
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].game_id, "game-a");

    assert!(!verify_installed(&dir, "game-a").expect("verify")); // exec missing
    std::fs::write(dir.join("game-a").join("e"), b"x").expect("exec");
    assert!(verify_installed(&dir, "game-a").expect("verify"));

    uninstall_game(&dir, "game-a").expect("uninstall");
    assert!(!dir.join("game-a").exists());
    assert!(matches!(
        uninstall_game(&dir, "game-a"),
        Err(CoreError::Io(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disk_usage_report_breaks_down_dirs() {
    let dir = std::env::temp_dir().join("boiler-disk-usage-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("game-a")).expect("tmp");
    std::fs::write(dir.join("game-a").join("big.bin"), vec![1u8; 2048]).expect("file");

    let usage = disk_usage_report(&dir, "game-a").expect("usage");
    assert_eq!(usage.game_id, "game-a");
    assert_eq!(usage.game_dir_bytes, 2048);
    assert_eq!(usage.prefix_bytes, 0);

    // Traversal ids are rejected.
    assert!(matches!(
        disk_usage_report(&dir, "../x"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_report_distinguishes_missing_record_and_exec() {
    let dir = std::env::temp_dir().join("boiler-install-report-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("game-b")).expect("tmp");

    // No record at all.
    let report = verify_installed_report(&dir, "missing").expect("report");
    assert!(!report.installed && !report.record_ok && !report.healthy);
    assert_eq!(report.issues.len(), 1);

    // Record present but exec missing: installed with a repair hint.
    std::fs::write(
			dir.join("game-b").join(INSTALL_RECORD_FILE),
			r#"{"game_id":"game-b","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
		)
		.expect("record");
    let report = verify_installed_report(&dir, "game-b").expect("report");
    assert!(report.installed && report.record_ok);
    assert!(!report.exec_present && !report.healthy);
    assert_eq!(report.issues.len(), 1);

    std::fs::write(dir.join("game-b").join("e"), b"x").expect("exec");
    let report = verify_installed_report(&dir, "game-b").expect("report");
    assert!(report.healthy && report.issues.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn install_record_deserializes_without_first_launched() {
    // Legacy record shape (pre-first_launched) must still parse.
    let legacy: InstallRecord = serde_json::from_str(
        r#"{"game_id":"g","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}"#,
    )
    .expect("legacy record parses");
    assert!(!legacy.first_launched);

    // New records carry the flag explicitly.
    let modern: InstallRecord = serde_json::from_str(
        r#"{"game_id":"g","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0,"first_launched":true}"#,
    )
    .expect("modern record parses");
    assert!(modern.first_launched);
}

#[test]
fn first_launched_is_skipped_when_false_and_persisted_when_true() {
    let base = InstallRecord {
        game_id: "g".into(),
        version: "1.0.0".into(),
        source_id: "s".into(),
        target: "t".into(),
        exec: "e".into(),
        args: vec![],
        blake3: "x".repeat(64),
        installed_at_unix: 0,
        compat: None,
        first_launched: false,
    };
    let json = serde_json::to_value(&base).expect("serialize");
    assert!(
        json.get("first_launched").is_none(),
        "false must be omitted"
    );

    let launched = InstallRecord {
        first_launched: true,
        ..base.clone()
    };
    let json = serde_json::to_value(&launched).expect("serialize");
    assert_eq!(json.get("first_launched"), Some(&serde_json::json!(true)));
}

#[test]
fn mark_first_launched_persists_into_current_and_legacy_records() {
    let dir = std::env::temp_dir().join("boiler-first-launched-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("game-new")).expect("tmp");
    std::fs::create_dir_all(dir.join("game-legacy")).expect("tmp");
    let record_json = |id: &str| {
        format!(
            r#"{{"game_id":"{id}","version":"1.0.0","source_id":"s","target":"t","exec":"e","args":[],"blake3":"x","installed_at_unix":0}}"#
        )
    };
    std::fs::write(
        dir.join("game-new").join(INSTALL_RECORD_FILE),
        record_json("game-new"),
    )
    .expect("record");
    std::fs::write(
        dir.join("game-legacy").join(LEGACY_INSTALL_RECORD_FILE),
        record_json("game-legacy"),
    )
    .expect("record");

    mark_first_launched(&dir, "game-new").expect("mark new");
    mark_first_launched(&dir, "game-legacy").expect("mark legacy");

    let new_rec = read_install_record(&dir, "game-new")
        .expect("read")
        .expect("present");
    assert!(new_rec.first_launched);
    let legacy_rec = read_install_record(&dir, "game-legacy")
        .expect("read")
        .expect("present");
    assert!(legacy_rec.first_launched);
    // The flag round-trips through the rewritten file.
    let raw: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.join("game-new").join(INSTALL_RECORD_FILE)).expect("raw"),
    )
    .expect("json");
    assert_eq!(raw["first_launched"], serde_json::json!(true));

    // Unknown games and traversal ids are rejected.
    assert!(matches!(
        mark_first_launched(&dir, "missing"),
        Err(CoreError::Io(_))
    ));
    assert!(matches!(
        mark_first_launched(&dir, "../x"),
        Err(CoreError::PathTraversal(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}
