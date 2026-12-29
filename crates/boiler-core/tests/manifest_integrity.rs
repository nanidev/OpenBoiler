use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use boiler_core::{error::CoreError, GameEntry, RepoManifest, SignedRepoManifest, TargetArtifact};
use ed25519_dalek::{Signer, SigningKey};

fn sample_manifest() -> RepoManifest {
    let mut targets = std::collections::BTreeMap::new();
    targets.insert(
        "windows-x86_64".to_owned(),
        TargetArtifact {
            url: "https://mirror.example.org/game-1.0.0-win64.zip".to_owned(),
            size: 1234,
            blake3: "a".repeat(64),
            sha256: None,
            archive: "zip".to_owned(),
            exec: "Game.exe".to_owned(),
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
    RepoManifest {
        version: 1,
        source_id: "test-source".to_owned(),
        name: "Test Source".to_owned(),
        games: vec![GameEntry {
            id: "game-one".to_owned(),
            title: "Game One".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec!["action".to_owned()],
            compat: None,
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            targets,
        }],
    }
}

fn sign_manifest(manifest: &RepoManifest) -> (SignedRepoManifest, String) {
    let sk = SigningKey::from_bytes(&[42u8; 32]);
    let pubkey_b64 = B64.encode(sk.verifying_key().to_bytes());
    let payload = SignedRepoManifest::canonical_payload(manifest).expect("canonicalize");
    let sig_b64 = B64.encode(sk.sign(&payload).to_bytes());
    (
        SignedRepoManifest {
            manifest: manifest.clone(),
            signature: sig_b64,
        },
        pubkey_b64,
    )
}

#[test]
fn valid_signed_manifest_round_trips_and_verifies() {
    let manifest = sample_manifest();
    let (signed, pubkey_b64) = sign_manifest(&manifest);

    // Serialize the wrapper and re-parse: flatten must preserve the schema.
    let doc = serde_json::to_string(&signed).expect("serialize");
    assert!(doc.contains("\"signature\""));

    let verified = SignedRepoManifest::parse_and_verify(&doc, &pubkey_b64)
        .expect("valid manifest should verify");
    assert_eq!(verified.source_id, "test-source");
    assert_eq!(verified.games.len(), 1);
}

#[test]
fn tampered_manifest_after_signing_fails() {
    let manifest = sample_manifest();
    let (signed, pubkey_b64) = sign_manifest(&manifest);

    // Attacker flips the game title after signing.
    let mut doc: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&signed).expect("serialize")).expect("parse");
    doc["games"][0]["title"] = serde_json::json!("Hijacked Title");
    let tampered_doc = serde_json::to_string(&doc).expect("re-serialize");

    assert!(matches!(
        SignedRepoManifest::parse_and_verify(&tampered_doc, &pubkey_b64),
        Err(CoreError::SignatureInvalid)
    ));
}

#[test]
fn signature_from_wrong_key_fails() {
    let manifest = sample_manifest();
    let (_, _) = sign_manifest(&manifest);

    let attacker_sk = SigningKey::from_bytes(&[99u8; 32]);
    let attacker_pub_b64 = B64.encode(attacker_sk.verifying_key().to_bytes());
    let victim_pub_b64 = B64.encode(
        SigningKey::from_bytes(&[42u8; 32])
            .verifying_key()
            .to_bytes(),
    );

    // Manifest signed by the attacker, checked against the victim's key.
    let payload = SignedRepoManifest::canonical_payload(&manifest).expect("canonicalize");
    let forged = SignedRepoManifest {
        manifest: manifest.clone(),
        signature: B64.encode(attacker_sk.sign(&payload).to_bytes()),
    };

    assert!(matches!(
        forged.verify(&victim_pub_b64),
        Err(CoreError::SignatureInvalid)
    ));
    // And it verifies fine under the attacker's own key (sanity check).
    assert!(forged.verify(&attacker_pub_b64).is_ok());
}

#[test]
fn canonical_payload_is_deterministic() {
    let manifest = sample_manifest();
    let a = SignedRepoManifest::canonical_payload(&manifest).expect("a");
    let b = SignedRepoManifest::canonical_payload(&manifest).expect("b");
    assert_eq!(a, b);
}

#[test]
fn malformed_document_is_typed_json_error() {
    let err = SignedRepoManifest::parse_and_verify("{\"version\":1}", "key").unwrap_err();
    assert!(matches!(err, CoreError::Json(_)));
}
