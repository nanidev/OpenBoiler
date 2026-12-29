use super::*;
use crate::GameEntry;
use std::collections::BTreeMap;

/// publish-bundle/verify-feed auto-detect: platform package containers
/// (.dmg/.msi/.deb) get their own archive tags; portable executables and
/// AppImages stay `"binary"`; unknown extensions fall through to the suffix.
#[test]
fn infers_archive_tags_for_platform_packages() {
    assert_eq!(infer_archive_tag(Path::new("Game-1.0.dmg")), "dmg");
    assert_eq!(infer_archive_tag(Path::new("Game-1.0.msi")), "msi");
    assert_eq!(infer_archive_tag(Path::new("game_1.0_amd64.deb")), "deb");
    // Existing behavior preserved:
    assert_eq!(infer_archive_tag(Path::new("g.tar.zst")), "tar.zst");
    assert_eq!(infer_archive_tag(Path::new("Tool.AppImage")), "binary");
    assert_eq!(infer_archive_tag(Path::new("Setup.exe")), "binary");
    assert_eq!(infer_archive_tag(Path::new("thing.rar")), "rar");
}

fn sample_manifest() -> RepoManifest {
    RepoManifest {
        version: 1,
        source_id: "test-feed".to_owned(),
        name: "Test Feed".to_owned(),
        games: vec![GameEntry {
            id: "g".to_owned(),
            title: "G".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec![],
            compat: None,
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            targets: BTreeMap::from([(
                "linux-x86_64".to_owned(),
                crate::TargetArtifact {
                    url: "https://mirror.example.org/g.tar.zst".to_owned(),
                    size: 1024,
                    blake3: "ab".to_owned(),
                    sha256: None,
                    archive: "tar.zst".to_owned(),
                    exec: "bin/g".to_owned(),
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
            )]),
        }],
    }
}

#[test]
fn generated_keypair_signs_and_verifies() {
    let kp = FeedKeypair::generate();
    let manifest = sample_manifest();
    let signed = kp.sign_manifest(&manifest).expect("sign");

    // The wrapper round-trips through JSON and verifies under the public key.
    let json = serde_json::to_string(&signed).expect("serialize");
    let verified =
        SignedRepoManifest::parse_and_verify(&json, &kp.public_key_b64()).expect("verify");
    assert_eq!(verified.games.len(), 1);

    // A different key must reject the signature.
    let other = FeedKeypair::generate();
    assert!(SignedRepoManifest::parse_and_verify(&json, &other.public_key_b64()).is_err());
}

#[test]
fn private_seed_round_trips() {
    let kp = FeedKeypair::generate();
    let restored = FeedKeypair::from_private_seed_b64(&kp.private_seed_b64()).expect("restore");
    assert_eq!(restored.public_key_b64(), kp.public_key_b64());

    // Malformed seeds are rejected, never silently accepted.
    assert!(FeedKeypair::from_private_seed_b64("not-base64!!").is_err());
    let short = B64.encode([1u8; 16]);
    assert!(FeedKeypair::from_private_seed_b64(&short).is_err());
}

#[test]
fn file_digests_match_crypto_helpers() {
    let dir = std::env::temp_dir().join("boiler-feedkey-digest-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp");
    let file = dir.join("artifact.bin");
    std::fs::write(&file, b"feed authoring payload").expect("write");

    let digests = compute_file_digests(&file).expect("digests");
    assert_eq!(digests.size, b"feed authoring payload".len() as u64);
    assert_eq!(
        digests.blake3,
        crypto::blake3_hex(b"feed authoring payload")
    );
    assert_eq!(
        digests.sha256,
        crypto::sha256_hex(b"feed authoring payload")
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn warning_text_mentions_key_license_and_ip() {
    for needle in ["Ed25519", "license", "IP"] {
        assert!(THIRD_PARTY_FEED_WARNING.contains(needle));
    }
}

#[test]
fn share_link_round_trips_through_the_invite_parser() {
    let kp = FeedKeypair::generate();
    let link = build_share_link(
        "https://feeds.example.org/repo-v1.json",
        &kp.public_key_b64(),
        Some("My Dev Feed"),
    );
    assert!(link.starts_with("boiler://add-source?"));

    // The generated link must parse back to the exact same values.
    let invite = crate::sources::parse_feed_invite(&link).expect("share link parses");
    assert_eq!(
        invite.manifest_url,
        "https://feeds.example.org/repo-v1.json"
    );
    assert_eq!(invite.pubkey_ed25519, kp.public_key_b64());
    assert_eq!(invite.name.as_deref(), Some("My Dev Feed"));

    // Names with spaces/specials survive percent-encoding.
    let link = build_share_link(
        "https://x.org/m.json",
        &kp.public_key_b64(),
        Some("A B+C/D=1"),
    );
    let invite = crate::sources::parse_feed_invite(&link).expect("encoded name parses");
    assert_eq!(invite.name.as_deref(), Some("A B+C/D=1"));
}

#[test]
fn publish_doc_contains_share_link_and_commercial_guidance() {
    let dir = tmp_bundle_dir("publish-doc");
    let artifact = dir.join("game.tar.zst");
    std::fs::write(&artifact, b"payload").expect("write");
    let kp = FeedKeypair::generate();
    let opts = BundleOptions {
        source_id: "doc-feed".into(),
        name: "Doc Feed".into(),
        game_id: "g".into(),
        title: "G".into(),
        version: "1.0.0".into(),
        artifacts: vec![BundleArtifact {
            target_key: "linux-x86_64".into(),
            file_path: artifact,
            exec: None,
        }],
        base_url: Some("https://host.dev/dl".into()),
        out_dir: Some(dir.join("bundle")),
        ..Default::default()
    };
    let report = build_release_bundle(&opts, &kp).expect("bundle");
    let doc = std::fs::read_to_string(&report.publish_doc_path).expect("read PUBLISH.md");
    assert!(doc.contains("boiler://add-source?url=https%3A%2F%2Fhost.dev%2Fdl%2Frepo-v1.json"));
    assert!(doc.contains("Commercial, proprietary & paid games"));
    assert!(doc.contains("Per-buyer tokenized HTTPS feed"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fingerprint_is_stable_and_key_specific() {
    let kp = FeedKeypair::generate();
    let fp = public_key_fingerprint_b64(&kp.public_key_b64()).expect("fingerprint");
    // 8 colon-separated groups of 8 hex chars (full SHA-256, 64 nibbles).
    assert_eq!(fp.split(':').count(), 8);
    assert!(fp.split(':').all(|g| g.len() == 8));
    // Same key -> same fingerprint; different key -> different fingerprint.
    let restored = FeedKeypair::from_private_seed_b64(&kp.private_seed_b64()).expect("restore");
    assert_eq!(
        public_key_fingerprint_b64(&restored.public_key_b64()).expect("fp2"),
        fp
    );
    let other = FeedKeypair::generate();
    assert_ne!(
        public_key_fingerprint_b64(&other.public_key_b64()).expect("fp3"),
        fp
    );
    // Malformed keys are rejected, never silently fingerprinted.
    assert!(public_key_fingerprint_b64("!!!not-base64").is_err());
}

fn tmp_bundle_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("boiler-publish-test-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");
    dir
}

#[test]
fn release_bundle_builds_signs_and_self_verifies() {
    let dir = tmp_bundle_dir("build");
    let artifact = dir.join("game-1.0.0.tar.zst");
    std::fs::write(&artifact, b"fake game archive payload").expect("write artifact");

    let kp = FeedKeypair::generate();
    let opts = BundleOptions {
        source_id: "dev-feed".into(),
        name: "Dev Feed".into(),
        game_id: "my-game".into(),
        title: "My Game".into(),
        version: "1.0.0".into(),
        artifacts: vec![BundleArtifact {
            target_key: "linux-x86_64".into(),
            file_path: artifact.clone(),
            exec: Some("bin/my-game".into()),
        }],
        base_url: Some("https://example-host.dev/downloads".into()),
        out_dir: Some(dir.join("bundle")),
        ..Default::default()
    };

    let report = build_release_bundle(&opts, &kp).expect("bundle");
    assert!(report.all_ok(), "checks failed: {:?}", report.checks);
    assert!(report.manifest_path.ends_with("repo-v1.json"));
    assert!(std::path::Path::new(&report.publish_doc_path).is_file());
    assert!(std::path::Path::new(&report.checksums_path).is_file());

    // The written manifest verifies under the publisher key via the exact
    // consumer path, and carries real digests + https URL.
    let json = std::fs::read_to_string(&report.manifest_path).expect("read manifest");
    let verified =
        SignedRepoManifest::parse_and_verify_with_trust(&json, &kp.public_key_b64(), &[])
            .expect("consumer verify");
    let target = &verified.games[0].targets["linux-x86_64"];
    assert!(target.url.starts_with("https://example-host.dev/"));
    assert_eq!(
        target.blake3,
        crypto::blake3_hex(b"fake game archive payload")
    );
    assert_eq!(
        target.sha256.as_deref(),
        Some(crypto::sha256_hex(b"fake game archive payload").as_str())
    );

    // A wrong key must reject the bundle signature (tamper rejection).
    let other = FeedKeypair::generate();
    assert!(SignedRepoManifest::parse_and_verify(&json, &other.public_key_b64()).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_feed_bundle_rejects_tampered_digest_and_bad_url() {
    let dir = tmp_bundle_dir("tamper");
    let artifact = dir.join("game.tar.zst");
    std::fs::write(&artifact, b"original payload").expect("write");

    let kp = FeedKeypair::generate();
    let opts = BundleOptions {
        source_id: "t-feed".into(),
        name: String::new(),
        game_id: "g".into(),
        title: "G".into(),
        version: "0.1.0".into(),
        artifacts: vec![BundleArtifact {
            target_key: "linux-x86_64".into(),
            file_path: artifact.clone(),
            exec: None,
        }],
        base_url: Some("https://host.dev/x".into()),
        out_dir: Some(dir.join("bundle")),
        ..Default::default()
    };
    let report = build_release_bundle(&opts, &kp).expect("bundle");
    assert!(report.all_ok());

    // Simulate a co-located bundle (artifact beside the manifest) and then
    // tamper with it: digest checks must now fail.
    let colocated = dir.join("bundle").join("game.tar.zst");
    std::fs::copy(&artifact, &colocated).expect("co-locate artifact");
    std::fs::write(&colocated, b"tampered payload!!").expect("tamper");
    let checks = verify_feed_bundle(Path::new(&report.manifest_path), Some(&kp.public_key_b64()))
        .expect("verify runs");
    assert!(checks
        .iter()
        .any(|c| !c.ok && c.name.starts_with("blake3/")));

    // No public key -> signature check fails loudly, never silently passes.
    let checks = verify_feed_bundle(Path::new(&report.manifest_path), None).expect("verify runs");
    assert!(checks
        .iter()
        .any(|c| !c.ok && c.name == "ed25519-signature"));

    // Non-https base URLs are rejected at build time.
    let bad = BundleOptions {
        source_id: "t-feed-bad".into(),
        base_url: Some("http://insecure.dev/x".into()),
        artifacts: opts.artifacts.clone(),
        ..Default::default()
    };
    assert!(build_release_bundle(&bad, &kp).is_err());

    // Non-https trailer URLs are rejected at build time too.
    let bad_trailer = BundleOptions {
        source_id: "t-feed-bad-trailer".into(),
        base_url: Some("https://host.dev/x".into()),
        trailer_url: Some("http://insecure.dev/t.mp4".into()),
        artifacts: opts.artifacts.clone(),
        ..Default::default()
    };
    assert!(build_release_bundle(&bad_trailer, &kp).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundle_with_https_trailer_round_trips_and_verifies() {
    let dir = tmp_bundle_dir("trailer");
    let artifact = dir.join("game.tar.zst");
    std::fs::write(&artifact, b"trailer payload").expect("write");

    let kp = FeedKeypair::generate();
    let opts = BundleOptions {
        source_id: "tr-feed".into(),
        name: String::new(),
        game_id: "g".into(),
        title: "G".into(),
        version: "1.0.0".into(),
        artifacts: vec![BundleArtifact {
            target_key: "linux-x86_64".into(),
            file_path: artifact,
            exec: None,
        }],
        base_url: Some("https://host.dev/x".into()),
        trailer_url: Some("https://www.youtube.com/watch?v=abc12345678".into()),
        out_dir: Some(dir.join("bundle")),
        ..Default::default()
    };
    let report = build_release_bundle(&opts, &kp).expect("bundle");
    assert!(report.all_ok(), "checks failed: {:?}", report.checks);

    // The written manifest carries the trailer and re-verifies cleanly.
    let json = std::fs::read_to_string(&report.manifest_path).expect("read manifest");
    let verified =
        SignedRepoManifest::parse_and_verify_with_trust(&json, &kp.public_key_b64(), &[])
            .expect("consumer verify");
    assert_eq!(
        verified.games[0].trailer,
        Some(crate::Trailer::Url(
            "https://www.youtube.com/watch?v=abc12345678".into()
        ))
    );

    let _ = std::fs::remove_dir_all(&dir);
}
