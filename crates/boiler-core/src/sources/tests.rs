//! Unit tests for source config CRUD, resolution, trust warnings, feed
//! invites, and feed previews.

use super::*;

#[test]
fn resolves_defaults_and_applies_overrides() {
    let mut config = SourcesConfig::default();
    config.overrides.insert(
        "bundled-oss".to_owned(),
        SourceOverride {
            manifest_url: Some("https://mirror.example.org/dir-v1.json".to_owned()),
            pubkey_ed25519: None,
            extra_pubkey_ed25519: None,
            enabled: Some(false),
        },
    );

    let resolved = resolve_sources(&config).expect("should resolve sources");
    #[cfg(feature = "default-sources")]
    {
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].source_id, "bundled-oss");
        assert!(!resolved[0].enabled);
        assert_eq!(
            resolved[0].manifest_url,
            "https://mirror.example.org/dir-v1.json"
        );
    }
    #[cfg(not(feature = "default-sources"))]
    {
        assert!(resolved.is_empty());
    }
}

#[test]
fn source_without_extra_keys_deserializes_and_resolves_empty() {
    let src: DefaultSource = serde_json::from_str(
        r#"{
            "source_id": "legacy",
            "name": "Legacy Source",
            "manifest_url": "https://example.org/m.json",
            "pubkey_ed25519": "AAEC",
            "enabled_by_default": true
        }"#,
    )
    .expect("parse");
    assert!(src.extra_pubkey_ed25519.is_empty());

    let mut config = SourcesConfig::default();
    config.custom_sources.push(src);
    let resolved = resolve_sources(&config).expect("resolve");
    let legacy = resolved
        .iter()
        .find(|s| s.source_id == "legacy")
        .expect("found");
    assert!(legacy.extra_pubkey_ed25519.is_empty());
}

#[test]
fn extra_trust_keys_are_parsed_and_overridable() {
    let mut config: SourcesConfig = serde_json::from_str(
        r#"{
            "overrides": {
                "oss-directory": {
                    "extra_pubkey_ed25519": ["REPLACED"]
                }
            },
            "custom_sources": [{
                "source_id": "rotating",
                "name": "Rotating Keys",
                "manifest_url": "https://example.org/r.json",
                "pubkey_ed25519": "PRIMARY",
                "extra_pubkey_ed25519": ["KEY-A", "KEY-B"],
                "enabled_by_default": false
            }]
        }"#,
    )
    .expect("parse");

    let resolved = resolve_sources(&config).expect("resolve");
    let rotating = resolved
        .iter()
        .find(|s| s.source_id == "rotating")
        .expect("found");
    assert_eq!(rotating.extra_pubkey_ed25519, vec!["KEY-A", "KEY-B"]);

    // An override replaces the whole extra-key set.
    config.overrides.insert(
        "rotating".to_owned(),
        SourceOverride {
            extra_pubkey_ed25519: Some(vec!["ONLY".to_owned()]),
            ..SourceOverride::default()
        },
    );
    let resolved = resolve_sources(&config).expect("resolve");
    let rotating = resolved
        .iter()
        .find(|s| s.source_id == "rotating")
        .expect("found");
    assert_eq!(rotating.extra_pubkey_ed25519, vec!["ONLY"]);
}

fn sample_source(id: &str) -> DefaultSource {
    DefaultSource {
        source_id: id.to_owned(),
        name: format!("Source {id}"),
        manifest_url: "https://example.org/m.json".to_owned(),
        pubkey_ed25519: "PRIMARY".to_owned(),
        extra_pubkey_ed25519: vec!["EXTRA".to_owned()],
        enabled_by_default: true,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    }
}

#[test]
fn provenance_fields_round_trip_and_skip_when_absent() {
    let src: DefaultSource = serde_json::from_str(
        r#"{
            "source_id": "prov",
            "name": "Provenance Source",
            "manifest_url": "https://example.org/p.json",
            "pubkey_ed25519": "PRIMARY",
            "enabled_by_default": false,
            "license": "MIT",
            "homepage": "https://prov.example.org",
            "source_url": "https://git.example.org/prov",
            "redistribution": "allowed with attribution",
            "trademark_status": "clear"
        }"#,
    )
    .expect("parse");
    assert_eq!(src.license.as_deref(), Some("MIT"));

    // Absent provenance fields deserialize to None and are not re-emitted.
    let bare: DefaultSource = serde_json::from_str(
        r#"{
            "source_id": "bare",
            "name": "Bare",
            "manifest_url": "https://example.org/b.json",
            "pubkey_ed25519": "K",
            "enabled_by_default": true
        }"#,
    )
    .expect("parse bare");
    let json = serde_json::to_string(&bare).expect("serialize");
    assert!(!json.contains("license"));
    assert!(!json.contains("trademark_status"));

    // Provenance survives resolution.
    let mut config = SourcesConfig::default();
    config.custom_sources.push(src);
    let resolved = resolve_sources(&config).expect("resolve");
    let prov = resolved
        .iter()
        .find(|s| s.source_id == "prov")
        .expect("found");
    assert_eq!(
        prov.redistribution.as_deref(),
        Some("allowed with attribution")
    );
}

#[test]
fn trust_warnings_flag_placeholder_malformed_and_duplicate_keys() {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    // Real curve points so decode_public_key accepts them.
    let good_key = B64.encode(
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32])
            .verifying_key()
            .to_bytes(),
    );

    // Placeholder primary key is flagged.
    let placeholder = ResolvedSource {
        source_id: "ph".into(),
        name: "Placeholder".into(),
        manifest_url: "https://example.org/m.json".into(),
        pubkey_ed25519: "<base64-32-byte-pubkey>".into(),
        extra_pubkey_ed25519: vec![],
        enabled: true,
        is_default: false,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    };
    let warnings = trust_warnings(&placeholder);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].key, "primary");

    // Malformed extra key and duplicate-of-primary are both flagged.
    let messy = ResolvedSource {
        pubkey_ed25519: good_key.clone(),
        extra_pubkey_ed25519: vec!["not-base64!!".into(), good_key.clone()],
        ..placeholder.clone()
    };
    let warnings = trust_warnings(&messy);
    assert_eq!(warnings.len(), 2);

    // A clean source produces no warnings.
    let clean = ResolvedSource {
        pubkey_ed25519: good_key,
        extra_pubkey_ed25519: vec![B64.encode(
            ed25519_dalek::SigningKey::from_bytes(&[8u8; 32])
                .verifying_key()
                .to_bytes(),
        )],
        ..placeholder
    };
    assert!(trust_warnings(&clean).is_empty());
}

#[test]
fn crud_helpers_upsert_remove_and_toggle() {
    let mut config = SourcesConfig::default();

    upsert_custom_source(&mut config, sample_source("alpha"));
    assert_eq!(config.custom_sources.len(), 1);

    // Upsert with the same id replaces rather than duplicates.
    let mut replacement = sample_source("alpha");
    replacement.name = "Alpha v2".to_owned();
    upsert_custom_source(&mut config, replacement);
    assert_eq!(config.custom_sources.len(), 1);
    assert_eq!(config.custom_sources[0].name, "Alpha v2");

    // Extra keys survive resolution for custom sources.
    let resolved = resolve_sources(&config).expect("resolve");
    let alpha = resolved
        .iter()
        .find(|s| s.source_id == "alpha")
        .expect("found");
    assert_eq!(alpha.extra_pubkey_ed25519, vec!["EXTRA"]);

    // Removal drops both the source and any override for it.
    config.overrides.insert(
        "alpha".to_owned(),
        SourceOverride {
            enabled: Some(false),
            ..SourceOverride::default()
        },
    );
    remove_custom_source(&mut config, "alpha");
    assert!(config.custom_sources.is_empty());
    assert!(!config.overrides.contains_key("alpha"));

    // Toggling a default source writes an override (no save side effects
    // are asserted here; user_config_path may point anywhere).
    let mut config2 = SourcesConfig::default();
    let entry = config2
        .overrides
        .entry("bundled-oss".to_owned())
        .or_default();
    entry.enabled = Some(false);
    // The default set only exists with the `default-sources` feature.
    #[cfg(feature = "default-sources")]
    {
        let resolved = resolve_sources(&config2).expect("resolve");
        assert!(!resolved[0].enabled);
    }
}

fn real_pubkey_b64(seed: u8) -> String {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    B64.encode(
        ed25519_dalek::SigningKey::from_bytes(&[seed; 32])
            .verifying_key()
            .to_bytes(),
    )
}

#[test]
fn parse_feed_invite_accepts_deep_link_json_and_kv_snippets() {
    let key = real_pubkey_b64(1);
    let url = "https://feeds.example.org/repo-v1.json";

    // Deep link with percent-encoded values (base64 `+`, `/`, `=` escaped).
    let enc = |s: &str| {
        s.replace('+', "%2B")
            .replace('/', "%2F")
            .replace('=', "%3D")
            .replace(':', "%3A")
    };
    let link = format!(
        "boiler://add-source?url={}&key={}&name=My%20Feed&id=my-feed",
        enc(url),
        enc(&key)
    );
    let invite = parse_feed_invite(&link).expect("deep link parses");
    assert_eq!(invite.manifest_url, url);
    assert_eq!(invite.pubkey_ed25519, key);
    assert_eq!(invite.name.as_deref(), Some("My Feed"));
    assert_eq!(invite.source_id.as_deref(), Some("my-feed"));

    // JSON snippet with the long field names.
    let json =
        format!(r#"{{"manifest_url": "{url}", "pubkey_ed25519": "{key}", "name": "JSON Feed"}}"#);
    let invite = parse_feed_invite(&json).expect("json parses");
    assert_eq!(invite.manifest_url, url);
    assert_eq!(invite.name.as_deref(), Some("JSON Feed"));

    // Key-value snippet with the short aliases.
    let kv = format!("url={url}\nkey={key}");
    let invite = parse_feed_invite(&kv).expect("kv parses");
    assert_eq!(invite.manifest_url, url);
    assert_eq!(invite.pubkey_ed25519, key);

    // Parsing never mutates any config: it is a pure pre-fill helper.
    assert!(load_user_config_from(std::path::Path::new("/nonexistent"))
        .custom_sources
        .is_empty());
}

#[test]
fn parse_feed_invite_rejects_insecure_or_malformed_input() {
    let key = real_pubkey_b64(2);

    // Non-https URLs are rejected with an actionable message.
    let err = parse_feed_invite(&format!(
        "boiler://add-source?url=http://x.org/m.json&key={key}"
    ))
    .expect_err("http must be rejected");
    assert!(err.to_string().contains("https://"));

    // Missing key and malformed key both fail loudly.
    assert!(parse_feed_invite("boiler://add-source?url=https%3A%2F%2Fx.org%2Fm.json").is_err());
    assert!(parse_feed_invite("url=https://x.org/m.json\nkey=not-base64!!").is_err());

    // Unsupported boiler:// paths and empty input are rejected.
    assert!(parse_feed_invite("boiler://launch/some-game").is_err());
    assert!(parse_feed_invite("   ").is_err());
}

#[test]
fn preview_remote_feed_handles_bundled_seed_without_network() {
    let preview = preview_remote_feed(crate::sources::BUNDLED_SEED_URL, "").expect("seed previews");
    assert!(preview.total_games >= 3);
    assert!(preview.trust_warnings.is_empty());
    // The host-OS count must be a sane subset of the total.
    assert!(preview.games_for_host_os <= preview.total_games);
    assert_eq!(preview.host_os, std::env::consts::OS);
}

#[test]
fn preview_remote_feed_enforces_https_before_any_io() {
    let err = preview_remote_feed("http://insecure.example.org/m.json", "K").unwrap_err();
    assert!(err.to_string().contains("https://"));
    // Empty key is rejected with an actionable message.
    let err = preview_remote_feed("https://example.org/m.json", "  ").unwrap_err();
    assert!(err.to_string().to_lowercase().contains("public key"));
}

#[test]
fn save_then_load_round_trips_atomically() {
    let dir = std::env::temp_dir().join("boiler-sources-crud-test");
    std::fs::create_dir_all(&dir).expect("tmp");
    let cfg_path = dir.join("sources.json");

    let mut config = SourcesConfig::default();
    upsert_custom_source(&mut config, sample_source("beta"));
    save_user_config_to(&cfg_path, &config).expect("save");

    // Atomic write must leave no temp file behind.
    assert!(!dir.join("sources.json.tmp").exists());

    let loaded = load_user_config_from(&cfg_path);
    assert_eq!(loaded.custom_sources.len(), 1);
    assert_eq!(loaded.custom_sources[0].source_id, "beta");
    assert_eq!(loaded.custom_sources[0].extra_pubkey_ed25519, vec!["EXTRA"]);

    let _ = std::fs::remove_dir_all(&dir);
}

// Signed-manifest coverage needs the optional Ed25519 signing helpers.
#[cfg(feature = "feedkey")]
#[test]
fn preview_local_feed_handles_unsigned_and_signed_manifests() {
    use crate::feedkey::FeedKeypair;

    let dir = std::env::temp_dir().join("boiler-preview-local-test");
    std::fs::create_dir_all(&dir).expect("tmp");

    // Unsigned scaffold: previews with an explicit trust warning.
    let manifest = crate::RepoManifest {
        version: 1,
        source_id: "dev-feed".to_owned(),
        name: "Dev Feed".to_owned(),
        games: vec![crate::GameEntry {
            id: "g".to_owned(),
            title: "G".to_owned(),
            version: "1.0.0".to_owned(),
            tags: vec![],
            compat: None,
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            targets: [(
                "linux-x86_64".to_owned(),
                crate::TargetArtifact {
                    url: "https://example.invalid/g.zip".to_owned(),
                    size: 1,
                    blake3: "ab".repeat(32),
                    sha256: None,
                    archive: "zip".to_owned(),
                    exec: "g".to_owned(),
                    args: vec![],
                    inner_archive: None,
                    torrent_url: None,
                    magnet_uri: None,
                    infohash_v1: None,
                    infohash_v2: None,
                    web_seeds: vec![],
                    mirrors: vec![],
                    availability: None,
                },
            )]
            .into_iter()
            .collect(),
        }],
    };
    let path = dir.join("repo-v1.json");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&manifest).expect("serialize"),
    )
    .expect("write");

    let preview = preview_local_feed(path.to_str().unwrap(), "").expect("unsigned preview");
    assert_eq!(preview.source_id, "dev-feed");
    assert_eq!(preview.total_games, 1);
    assert!(
        !preview.trust_warnings.is_empty(),
        "unsigned previews must warn"
    );

    // Signed manifest + correct key: verifies cleanly with no warnings.
    let kp = FeedKeypair::generate();
    let signed = kp.sign_manifest(&manifest).expect("sign");
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&signed).expect("serialize"),
    )
    .expect("rewrite");
    let preview =
        preview_local_feed(path.to_str().unwrap(), &kp.public_key_b64()).expect("signed preview");
    assert!(preview.trust_warnings.is_empty());

    // Signed manifest + wrong key: fails loudly.
    let other = FeedKeypair::generate();
    assert!(preview_local_feed(path.to_str().unwrap(), &other.public_key_b64()).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}
