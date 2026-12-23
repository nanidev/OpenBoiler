//! End-to-end 1.0 release flow without any network access:
//! signed manifest (extra-key trust set) -> verify -> digest check ->
//! extract/install record -> dry-run launch plan -> verify-installed -> uninstall.

use std::collections::BTreeMap;
use std::io::Write as _;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use boiler_core::crypto::{blake3_hex, sha256_hex};
use boiler_core::error::CoreError;
use boiler_core::install;
use boiler_core::runner;
use boiler_core::{
    verify_artifact_digest, CompatMetadata, GameEntry, RepoManifest, SignedRepoManifest,
    TargetArtifact,
};
use ed25519_dalek::{Signer, SigningKey};

/// Build a zip fixture containing a single executable.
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

fn build_manifest(archive_size: u64, blake3: String, sha256: String) -> RepoManifest {
    let mut targets = BTreeMap::new();
    targets.insert(
        "windows-x86_64".to_owned(),
        TargetArtifact {
            url: "https://mirror.invalid/game-1.0.0-win64.zip".to_owned(),
            size: archive_size,
            blake3,
            sha256: Some(sha256),
            archive: "zip".to_owned(),
            exec: "Game.exe".to_owned(),
            args: vec!["--fullscreen".to_owned()],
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
    RepoManifest {
        version: 1,
        source_id: "e2e-source".to_owned(),
        name: "E2E Source".to_owned(),
        games: vec![GameEntry {
            id: "e2e-game".to_owned(),
            title: "E2E Game".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec!["test".to_owned()],
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            compat: Some(CompatMetadata {
                umu_game_id: Some("2358720".to_owned()),
                store: Some("steam".to_owned()),
                proton_pref: None,
                dxvk: Some(true),
                vkd3d: None,
            }),
            targets,
        }],
    }
}

fn sign_with(manifest: &RepoManifest, sk: &SigningKey) -> SignedRepoManifest {
    let payload = SignedRepoManifest::canonical_payload(manifest).expect("canonicalize");
    SignedRepoManifest {
        manifest: manifest.clone(),
        signature: B64.encode(sk.sign(&payload).to_bytes()),
    }
}

#[test]
fn end_to_end_signed_manifest_through_uninstall() {
    let dir = std::env::temp_dir().join("boiler-e2e-release-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");

    // --- 1. Build the artifact fixture and its digests. ---
    let archive = dir.join("game-1.0.0-win64.zip");
    build_zip_fixture(&archive);
    let bytes = std::fs::read(&archive).expect("read archive");
    let blake3 = blake3_hex(&bytes);
    let sha256 = sha256_hex(&bytes);

    // --- 2. Sign the manifest with a rotation (extra) key. ---
    let primary_sk = SigningKey::from_bytes(&[7u8; 32]);
    let extra_sk = SigningKey::from_bytes(&([9u8; 32]));
    let primary_b64 = B64.encode(primary_sk.verifying_key().to_bytes());
    let extra_keys = vec![B64.encode(extra_sk.verifying_key().to_bytes())];

    let manifest = build_manifest(bytes.len() as u64, blake3.clone(), sha256.clone());
    let signed = sign_with(&manifest, &extra_sk);
    let doc = serde_json::to_string(&signed).expect("serialize signed manifest");

    // Primary-only verification must reject; the trust set accepts.
    assert!(SignedRepoManifest::parse_and_verify(&doc, &primary_b64).is_err());
    let verified = SignedRepoManifest::parse_and_verify_with_trust(&doc, &primary_b64, &extra_keys)
        .expect("trust-set verification must accept the extra key");

    // A revoked/wrong extra key is rejected.
    let wrong_key = vec![B64.encode(
        SigningKey::from_bytes(&[8u8; 32])
            .verifying_key()
            .to_bytes(),
    )];
    assert!(matches!(
        SignedRepoManifest::parse_and_verify_with_trust(&doc, &primary_b64, &wrong_key),
        Err(CoreError::SignatureInvalid)
    ));

    // Tampering with the payload after signing fails under any trust set.
    let mut tampered = verified.clone();
    tampered.games[0].version = "9.9.9".to_owned();
    assert!(SignedRepoManifest {
        manifest: tampered,
        signature: signed.signature.clone(),
    }
    .verify_with_trust(&primary_b64, &extra_keys)
    .is_err());

    // --- 3. Digest verification of the artifact (BLAKE3 + SHA-256). ---
    let game = &verified.games[0];
    let artifact = game.targets.get("windows-x86_64").expect("target");
    verify_artifact_digest(&archive, artifact).expect("digests must match");

    // --- 4. Install from the local archive (offline seam). ---
    let games_root = dir.join("games");
    let result =
        install::install_from_archive(&games_root, &verified, game, "windows-x86_64", &archive)
            .expect("install from archive");
    assert_eq!(result.record.game_id, "e2e-game");
    assert_eq!(result.record.blake3, blake3);
    assert!(games_root.join("e2e-game").join("Game.exe").is_file());

    // --- 5. Installed listing + health verification. ---
    let installed = install::list_installed(&games_root).expect("list");
    assert_eq!(installed.len(), 1);
    let report = install::verify_installed_report(&games_root, "e2e-game").expect("report");
    assert!(report.installed && report.record_ok && report.exec_present && report.healthy);
    // On Linux hosts a windows-x86_64 record plans Wine/Umu with an isolated
    // prefix that is only created on first launch, so the sole acceptable
    // issue there is the informational "prefix missing" note.
    if cfg!(windows) {
        assert!(report.issues.is_empty());
    } else {
        assert_eq!(report.issues.len(), 1);
        assert!(report.issues[0].contains("Wine prefix missing"));
    }

    // --- 6. Dry-run launch plan serializes and carries compat metadata. ---
    let record = install::read_install_record(&games_root, "e2e-game")
        .expect("read")
        .expect("record present");
    let plan = runner::plan_launch(&games_root, &record, record.compat.as_ref());
    let plan_json = serde_json::to_value(&plan).expect("serialize plan");
    assert!(plan_json["program"].is_string());
    assert!(plan_json["args"].is_array());
    // Compat metadata round-trips through the install record.
    let compat = record.compat.as_ref().expect("compat present");
    assert_eq!(compat.umu_game_id.as_deref(), Some("2358720"));
    assert_eq!(compat.store.as_deref(), Some("steam"));

    // --- 7. Uninstall removes the game directory cleanly. ---
    install::uninstall_game(&games_root, "e2e-game").expect("uninstall");
    assert!(!games_root.join("e2e-game").exists());
    let report = install::verify_installed_report(&games_root, "e2e-game").expect("report");
    assert!(!report.installed && !report.healthy);

    let _ = std::fs::remove_dir_all(&dir);
}
