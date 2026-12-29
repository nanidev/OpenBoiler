//! End-to-end backend flow tests for the v1.3.0 OpenBoiler UI shell.
//!
//! These exercise the exact `boiler-core` service flows the Tauri commands in
//! `apps/boiler-ui/src/main.rs` delegate to — settings persistence, save
//! backup/restore (including zip-slip defense), install-health verification,
//! and metadata preservation across upgrades — entirely inside throwaway
//! `tempfile::TempDir` sandboxes so real user directories are never touched.

use std::io::Write as _;
use std::path::Path;

use boiler_core::error::CoreError;
use boiler_core::settings::{AppSettings, PORTABLE_DATA_DIR, PORTABLE_FLAG};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// 1. AppSettings save/load roundtrips, clamping/validation, portable anchoring
// ---------------------------------------------------------------------------

#[test]
fn settings_roundtrip_preserves_every_field() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("boiler-settings.json");

    let settings = AppSettings {
        games_root: Some(dir.path().join("games").to_string_lossy().into_owned()),
        theme: "light".to_owned(),
        density: "compact".to_owned(),
        legacy_ogl_fallback: false,
        start_big_picture: true,
        auto_check_updates: false,
        revision_retention: 2,
        auto_prune_revisions: false,
        glyph_style: "playstation".to_owned(),
        stick_deadzone: 0.5,
        couch_chord_enabled: false,
    };
    boiler_core::settings::save_settings_to(&path, &settings).unwrap();

    let loaded = boiler_core::settings::load_settings_from(&path);
    assert_eq!(loaded, settings);

    // The persisted document is plain UTF-8 JSON without a BOM.
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "settings must not carry a BOM"
    );
    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
}

#[test]
fn settings_clamp_and_validate_edge_cases() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("boiler-settings.json");

    // Out-of-range and invalid values are normalized on save AND on load, so a
    // hand-edited config can never produce nonsense.
    let mut settings = AppSettings {
        revision_retention: 99,
        stick_deadzone: 42.0,
        glyph_style: "bogus".to_owned(),
        theme: "neon".to_owned(),
        density: "huge".to_owned(),
        ..AppSettings::default()
    };
    settings.normalize();
    assert_eq!(
        settings.revision_retention,
        boiler_core::settings::MAX_RETENTION_SETTING
    );
    assert!((settings.stick_deadzone - 0.60).abs() < f64::EPSILON);
    assert_eq!(settings.glyph_style, "auto");
    assert_eq!(settings.theme, "dark");
    assert_eq!(settings.density, "comfortable");

    // Lower clamp bound + non-finite deadzone recovery.
    let mut low = AppSettings {
        revision_retention: 0,
        stick_deadzone: -3.0,
        ..AppSettings::default()
    };
    low.normalize();
    assert_eq!(low.revision_retention, 0); // 0 is a valid retention (keep none)
    assert!((low.stick_deadzone - 0.15).abs() < f64::EPSILON);

    let mut nan = AppSettings {
        stick_deadzone: f64::NAN,
        ..AppSettings::default()
    };
    nan.normalize();
    assert!((nan.stick_deadzone - 0.35).abs() < f64::EPSILON);

    // A file written with garbage still loads as normalized defaults.
    std::fs::write(&path, b"{ not json at all").unwrap();
    let loaded = boiler_core::settings::load_settings_from(&path);
    assert_eq!(loaded, AppSettings::default());
}

#[test]
fn settings_legacy_partial_file_loads_with_defaults() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("boiler-settings.json");
    // A v1-era document missing every field added since still loads.
    std::fs::write(
        &path,
        br#"{"games_root":null,"theme":"light","density":"compact","legacy_ogl_fallback":false}"#,
    )
    .unwrap();
    let loaded = boiler_core::settings::load_settings_from(&path);
    assert_eq!(loaded.theme, "light");
    assert!(!loaded.legacy_ogl_fallback);
    assert_eq!(loaded.revision_retention, 3);
    assert!(loaded.auto_prune_revisions);
    assert!(loaded.couch_chord_enabled);
}

#[test]
fn portable_flag_anchors_data_directory() {
    let dir = TempDir::new().unwrap();
    // No flag → normal (installed) mode: nothing anchors to the exe folder.
    assert_eq!(boiler_core::settings::portable_base_in(dir.path()), None);

    // Dropping `portable.flag` beside the executable activates Portable Mode
    // and every data/cache/install folder anchors under `<exe>/boiler-data/`.
    std::fs::write(dir.path().join(PORTABLE_FLAG), b"").unwrap();
    assert_eq!(
        boiler_core::settings::portable_base_in(dir.path()),
        Some(dir.path().to_path_buf())
    );

    // The anchored settings document lives in the portable data directory and
    // roundtrips there (this is exactly what `get_settings`/`save_settings` do).
    let data_dir = dir.path().join(PORTABLE_DATA_DIR);
    let path = data_dir.join(boiler_core::settings::SETTINGS_FILE);
    let settings = AppSettings {
        games_root: Some(dir.path().join("games").to_string_lossy().into_owned()),
        ..AppSettings::default()
    };
    boiler_core::settings::save_settings_to(&path, &settings).unwrap();
    assert!(path.is_file());
    assert_eq!(boiler_core::settings::load_settings_from(&path), settings);
}

// ---------------------------------------------------------------------------
// 2. backup_game_saves / restore_game_saves (temp game dirs + zip-slip defense)
// ---------------------------------------------------------------------------

fn make_game_with_saves(root: &Path, game_id: &str) {
    let saves = root.join(game_id).join("saves");
    std::fs::create_dir_all(&saves).unwrap();
    std::fs::write(saves.join("slot1.sav"), b"save-data-one").unwrap();
    std::fs::write(root.join(game_id).join("global.dat"), b"top-level-dat").unwrap();
}

#[test]
fn save_backup_list_and_restore_roundtrip() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_game_with_saves(root, "game-a");

    // Backup archives the conventional saves folder plus top-level .dat files.
    let info = boiler_core::saves::backup_game_saves(root, "game-a", &[]).unwrap();
    assert_eq!(info.file_count, 2);
    assert_eq!(
        info.total_bytes,
        b"save-data-one".len() as u64 + b"top-level-dat".len() as u64
    );
    assert!(Path::new(&info.zip_path).is_file());

    // The listing carries the embedded manifest metadata.
    let listings = boiler_core::saves::list_save_backups(root, "game-a").unwrap();
    assert_eq!(listings.len(), 1);
    assert_eq!(listings[0].file_count, 2);
    assert_eq!(listings[0].total_bytes, info.total_bytes);

    // Wipe the saves, then restore the newest backup: files come back intact.
    std::fs::remove_dir_all(root.join("game-a").join("saves")).unwrap();
    std::fs::remove_file(root.join("game-a").join("global.dat")).unwrap();
    let restored = boiler_core::saves::restore_game_saves(root, "game-a", None).unwrap();
    assert_eq!(restored.len(), 2);
    assert_eq!(
        std::fs::read(root.join("game-a").join("saves").join("slot1.sav")).unwrap(),
        b"save-data-one"
    );
    assert_eq!(
        std::fs::read(root.join("game-a").join("global.dat")).unwrap(),
        b"top-level-dat"
    );

    // Restore staging directories are cleaned up after a successful merge.
    let leftovers: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".saves-restore-"))
        .collect();
    assert!(leftovers.is_empty(), "staging dirs leaked: {leftovers:?}");
}

#[test]
fn save_backup_missing_folders_are_typed_errors() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // A game that is not installed at all.
    let err = boiler_core::saves::backup_game_saves(root, "ghost", &[]).unwrap_err();
    assert!(err.to_string().contains("not installed"), "{err}");

    // An installed game with no save files anywhere.
    std::fs::create_dir_all(root.join("game-b")).unwrap();
    let err = boiler_core::saves::backup_game_saves(root, "game-b", &[]).unwrap_err();
    assert!(err.to_string().contains("no save files"), "{err}");

    // A configured extra save folder that does not exist.
    make_game_with_saves(root, "game-c");
    let missing = root.join("no-such-folder").to_string_lossy().into_owned();
    let err = boiler_core::saves::backup_game_saves(root, "game-c", std::slice::from_ref(&missing))
        .unwrap_err();
    assert!(err.to_string().contains("save folder not found"), "{err}");

    // Restoring with no backups at all is a clean NotFound error.
    let err = boiler_core::saves::restore_game_saves(root, "game-b", None).unwrap_err();
    assert!(matches!(err, CoreError::Io(_)), "{err:?}");
}

/// Hand-build a *stored* (uncompressed) zip so the fixture can carry entry
/// names no sane writer would emit (`../../evil.txt`), proving the restore
/// guard rejects real malicious archives rather than writer-sanitized ones.
fn write_raw_zip(path: &Path, entries: &[(&str, &[u8])]) {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                *slot = c;
            }
        }
        let mut crc = 0xFFFF_FFFFu32;
        for b in data {
            crc = table[((crc ^ *b as u32) & 0xFF) as usize] ^ (crc >> 8);
        }
        !crc
    }

    let mut central = Vec::new();
    let mut body = Vec::new();
    for (name, data) in entries {
        let crc = crc32(data);
        let offset = body.len() as u32;
        body.extend_from_slice(&0x0403_4b50u32.to_le_bytes()); // local header sig
        body.extend_from_slice(&20u16.to_le_bytes()); // version needed
        body.extend_from_slice(&0u16.to_le_bytes()); // flags
        body.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        body.extend_from_slice(&0u16.to_le_bytes()); // mod time
        body.extend_from_slice(&0u16.to_le_bytes()); // mod date
        body.extend_from_slice(&crc.to_le_bytes());
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&(name.len() as u16).to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes()); // extra len
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes()); // central sig
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        central.extend_from_slice(&0u16.to_le_bytes()); // time
        central.extend_from_slice(&0u16.to_le_bytes()); // date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(&body);
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes()); // EOCD sig
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    std::fs::write(path, out).unwrap();
}

#[test]
fn restore_rejects_malicious_zip_slip_entries() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    make_game_with_saves(root, "game-a");

    // A legitimate backup first, so the backups directory exists.
    let info = boiler_core::saves::backup_game_saves(root, "game-a", &[]).unwrap();

    // Drop a malicious zip (traversal entry) into the game's backup folder and
    // ask for it explicitly — restore must refuse before writing anything.
    let evil_zip = root
        .join(boiler_core::saves::SAVES_BACKUP_DIR)
        .join("game-a")
        .join("evil.zip");
    write_raw_zip(&evil_zip, &[("../../evil.txt", b"pwned".as_slice())]);
    let err =
        boiler_core::saves::restore_game_saves(root, "game-a", Some(&evil_zip.to_string_lossy()))
            .unwrap_err();
    assert!(matches!(err, CoreError::PathTraversal(_)), "{err:?}");
    // Nothing escaped the games root.
    assert!(!dir.path().join("evil.txt").exists());
    assert!(!root.join("evil.txt").exists());

    // The legitimate backup still restores cleanly afterwards.
    let restored =
        boiler_core::saves::restore_game_saves(root, "game-a", Some(&info.zip_path)).unwrap();
    assert_eq!(restored.len(), 2);
}

// ---------------------------------------------------------------------------
// 3. verify_install_report: healthy / missing executable / corrupted metadata
// ---------------------------------------------------------------------------

fn write_install_record(root: &Path, game_id: &str, exec: &str) {
    let record = serde_json::json!({
        "game_id": game_id,
        "version": "1.0.0",
        "source_id": "test-feed",
        "target": "windows-x86_64",
        "exec": exec,
        "args": [],
        "blake3": "0".repeat(64),
        "installed_at_unix": 1_700_000_000u64,
    });
    let game_dir = root.join(game_id);
    std::fs::create_dir_all(&game_dir).unwrap();
    std::fs::write(
        game_dir.join(boiler_core::install::INSTALL_RECORD_FILE),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
}

#[test]
fn install_health_healthy_missing_exec_and_corrupt_record() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // Healthy: record + executable both present.
    write_install_record(root, "game-ok", "game.exe");
    std::fs::write(root.join("game-ok").join("game.exe"), b"MZ-fake").unwrap();
    let health = boiler_core::install::verify_installed_report(root, "game-ok").unwrap();
    assert!(health.installed && health.record_ok && health.exec_present && health.healthy);
    assert!(health.issues.is_empty());

    // Missing executable: installed but unhealthy with an actionable issue.
    write_install_record(root, "game-broken", "game.exe");
    let health = boiler_core::install::verify_installed_report(root, "game-broken").unwrap();
    assert!(health.installed && health.record_ok);
    assert!(!health.exec_present && !health.healthy);
    assert_eq!(health.issues.len(), 1);
    assert!(
        health.issues[0].contains("executable missing"),
        "{:?}",
        health.issues
    );

    // Corrupted install record: the parse failure surfaces as a typed error
    // (the UI renders it as a repair hint), never as a silent "healthy".
    write_install_record(root, "game-corrupt", "game.exe");
    std::fs::write(
        root.join("game-corrupt")
            .join(boiler_core::install::INSTALL_RECORD_FILE),
        b"{ truncated json",
    )
    .unwrap();
    let err = boiler_core::install::verify_installed_report(root, "game-corrupt").unwrap_err();
    assert!(err.to_string().contains("key must be a string"), "{err}");

    // Unknown game: clean "not installed" report, never a panic.
    let health = boiler_core::install::verify_installed_report(root, "game-ghost").unwrap();
    assert!(!health.installed && !health.healthy);
}

// ---------------------------------------------------------------------------
// 4. boiler-meta.json preservation across simulated game upgrades
// ---------------------------------------------------------------------------

fn build_zip_artifact(path: &Path, exec_name: &str) -> String {
    let file = std::fs::File::create(path).unwrap();
    let mut zw = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zw.start_file(exec_name, options).unwrap();
    zw.write_all(b"MZ-fake-executable").unwrap();
    zw.finish().unwrap();
    boiler_core::crypto::blake3_file_hex(path).unwrap()
}

fn manifest_for(
    version: &str,
    blake3: &str,
) -> (boiler_core::RepoManifest, boiler_core::GameEntry) {
    let game_json = serde_json::json!({
        "id": "game-up",
        "title": "Upgrade Test",
        "version": version,
        "tags": [],
        "targets": {
            "windows-x86_64": {
                "url": format!("https://example.com/game-{version}.zip"),
                "size": 1024u64,
                "blake3": blake3,
                "archive": "zip",
                "exec": "game.exe"
            }
        }
    });
    let game: boiler_core::GameEntry = serde_json::from_value(game_json).unwrap();
    let manifest = boiler_core::RepoManifest {
        version: 1,
        source_id: "test-feed".to_owned(),
        name: "Test Feed".to_owned(),
        games: vec![game.clone()],
    };
    (manifest, game)
}

#[test]
fn upgrade_preserves_library_metadata_and_retains_revision() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    // --- v1.0.0 install from a real digest-verified zip artifact. ---
    let v1_zip = dir.path().join("game-1.0.0.zip");
    let v1_digest = build_zip_artifact(&v1_zip, "game.exe");
    let (manifest_v1, game_v1) = manifest_for("1.0.0", &v1_digest);
    let result = boiler_core::install::install_from_archive_with_phases(
        root,
        &manifest_v1,
        &game_v1,
        "windows-x86_64",
        &v1_zip,
        |_| {},
    )
    .unwrap();
    assert_eq!(result.record.version, "1.0.0");
    assert!(root.join("game-up").join("game.exe").is_file());

    // The player accumulates library metadata (playtime, favorite, tags).
    let meta = boiler_core::library::GameMeta {
        favorite: true,
        hidden: false,
        tags: vec!["rustrover".to_owned(), "coop".to_owned()],
        play_seconds: 3600,
        last_played_unix: 1_700_001_234,
    };
    boiler_core::library::write_meta(root, "game-up", &meta).unwrap();

    // --- v1.1.0 upgrade over the existing install. ---
    let v2_zip = dir.path().join("game-1.1.0.zip");
    let v2_digest = build_zip_artifact(&v2_zip, "game.exe");
    let (manifest_v2, game_v2) = manifest_for("1.1.0", &v2_digest);
    let result = boiler_core::install::install_from_archive_with_phases(
        root,
        &manifest_v2,
        &game_v2,
        "windows-x86_64",
        &v2_zip,
        |_| {},
    )
    .unwrap();
    assert_eq!(result.record.version, "1.1.0");

    // boiler-meta.json survived the atomic swap: playtime/favorites/tags intact.
    let carried = boiler_core::library::read_meta(root, "game-up").unwrap();
    assert!(carried.favorite);
    assert_eq!(carried.play_seconds, 3600);
    assert_eq!(carried.last_played_unix, 1_700_001_234);
    assert_eq!(
        carried.tags,
        vec!["rustrover".to_owned(), "coop".to_owned()]
    );

    // The replaced v1.0.0 install is retained as a revision for rollback.
    let rev_root = root
        .join(boiler_core::install::REVISIONS_DIR)
        .join("game-up");
    let revisions: Vec<_> = std::fs::read_dir(&rev_root)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(revisions.len(), 1, "exactly one revision must be retained");
    assert!(revisions[0]
        .join(boiler_core::install::INSTALL_RECORD_FILE)
        .is_file());

    // Rollback restores the v1.0.0 record and the metadata still reads back.
    let rolled = boiler_core::install::rollback_game(root, "game-up").unwrap();
    assert_eq!(rolled.version, "1.0.0");
    let after_rollback = boiler_core::library::read_meta(root, "game-up").unwrap();
    assert_eq!(after_rollback.play_seconds, 3600);
}
