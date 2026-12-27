// Catalog/source commands: verified manifest fetching, snapshot building,
// sources CRUD, feed authoring (scaffold/keygen/sign/publish/verify), and
// invite parsing. Extracted from `main.rs` so the Tauri shell stays thin.

use boiler_core::fetch;
use boiler_core::runner;
use boiler_core::sources::{
    load_user_config, parse_feed_invite, preview_remote_feed as core_preview_remote_feed,
    remove_custom_source, resolve_sources, save_user_config, upsert_custom_source, DefaultSource,
    ResolvedSource,
};
use boiler_core::{bundled, host_target, RepoManifest, SignedRepoManifest};
use serde::Deserialize;

use crate::catalog_cache::{CatalogGame, CatalogSnapshot};

pub(crate) fn resolved_sources() -> Result<Vec<ResolvedSource>, String> {
    resolve_sources(&load_user_config()).map_err(|e| e.to_string())
}

fn find_source(source_id: &str) -> Result<ResolvedSource, String> {
    resolved_sources()?
        .into_iter()
        .find(|s| s.source_id == source_id)
        .ok_or_else(|| format!("unknown source: {source_id}"))
}

/// Fetch and cryptographically verify one source's manifest against its
/// trust set (primary key + configured extra keys). The bundled offline seed
/// catalog (`bundled://seed`) never touches the network: it ships inside the
/// binary so first-run always renders real FOSS entries with provenance.
pub(crate) fn fetch_verified(source_id: &str) -> Result<(RepoManifest, ResolvedSource), String> {
    let source = find_source(source_id)?;
    if boiler_core::sources::is_bundled_seed(&source) {
        return bundled_snapshot(&source);
    }
    let text = fetch::fetch_manifest_text(&source.manifest_url)
        .map_err(|e| format!("fetch {}: {e}", source.manifest_url))?;
    let manifest = SignedRepoManifest::parse_and_verify_with_trust(
        &text,
        &source.pubkey_ed25519,
        &source.extra_pubkey_ed25519,
    )
    .map_err(|e| format!("manifest verification failed: {e}"))?;
    Ok((manifest, source))
}

/// Build a catalog snapshot from the bundled offline seed catalog. Entries are
/// marked `signature_verified = false` (the seed is informational until a real
/// signed feed replaces it) but carry full provenance for trust badges.
fn bundled_snapshot(source: &ResolvedSource) -> Result<(RepoManifest, ResolvedSource), String> {
    let seed = bundled::BundledSeed::load();
    let manifest: RepoManifest = serde_json::from_value(seed.manifest.clone())
        .map_err(|e| format!("bundled seed catalog is malformed: {e}"))?;
    Ok((manifest, source.clone()))
}

/// Provenance rows for the bundled seed catalog (license/homepage/etc.),
/// keyed by game id - surfaced in the detail drawer as trust badges.
#[tauri::command]
pub(crate) fn bundled_seed_provenance() -> Vec<bundled::BundledSeedGame> {
    bundled::BundledSeed::load().games
}

/// Build a catalog snapshot from an already-parsed manifest.
fn snapshot_from(
    manifest: RepoManifest,
    source: ResolvedSource,
    signature_verified: bool,
) -> CatalogSnapshot {
    let target = host_target();
    let games = manifest
        .games
        .into_iter()
        .map(|entry| {
            let supported_target = if entry.targets.contains_key(&target) {
                Some(target.clone())
            } else {
                None
            };
            // Availability is reported independently of signature trust: a
            // signed manifest can still point at dead or unverified links.
            let (availability_status, availability_note) = entry
                .targets
                .get(&target)
                .map(|t| match &t.availability {
                    Some(a) => (a.status.clone(), a.note.clone()),
                    None => ("unknown".to_owned(), None),
                })
                .unwrap_or_else(|| ("unknown".to_owned(), None));
            let playability = entry.targets.get(&target).map(|t| {
                boiler_core::resolve_playability(t, &target, &target)
                    .label()
                    .to_owned()
            });
            // Cross-platform compatibility fallback: when the native target is
            // missing or not digest-verified, surface a verified artifact for a
            // *different* OS only when this host has a runner for it (Wine/Umu
            // on Linux, WSL2 on Windows). Never fabricated — the fallback
            // target must itself be `availability.status == "verified"`.
            let native_ok = entry
                .targets
                .get(&target)
                .is_some_and(boiler_core::artifact_is_verified);
            let mut fallback_target = None;
            let mut fallback_playability = None;
            let mut fallback_url = None;
            let mut fallback_size = None;
            if !native_ok {
                let candidate = if target.starts_with("linux") && runner::wine_available() {
                    Some(("windows-x86_64", boiler_core::Playability::ViaWine))
                } else if target.starts_with("windows") && runner::wsl_available() {
                    Some(("linux-x86_64", boiler_core::Playability::ViaWsl))
                } else {
                    None
                };
                if let Some((key, playability_kind)) = candidate {
                    if let Some(t) = entry
                        .targets
                        .get(key)
                        .filter(|t| boiler_core::artifact_is_verified(t))
                    {
                        fallback_target = Some(key.to_owned());
                        fallback_playability = Some(playability_kind.label().to_owned());
                        fallback_url = Some(t.url.clone());
                        fallback_size = Some(t.size);
                    }
                }
            }
            CatalogGame {
                entry,
                source_id: source.source_id.clone(),
                supported_target,
                signature_verified,
                availability_status,
                availability_note,
                playability,
                fallback_target,
                fallback_playability,
                fallback_url,
                fallback_size,
            }
        })
        .collect();
    CatalogSnapshot {
        source,
        games,
        host_target: target,
    }
}

#[tauri::command]
pub(crate) fn list_sources() -> Result<Vec<ResolvedSource>, String> {
    resolved_sources()
}

#[tauri::command]
pub(crate) fn refresh_catalog(source_id: String) -> Result<CatalogSnapshot, String> {
    let (manifest, source) = fetch_verified(&source_id)?;
    Ok(snapshot_from(manifest, source, true))
}

/// Import a local repo-v1.json fixture file. When `pubkey_b64` is provided the
/// manifest signature is enforced against it; otherwise the catalog loads as
/// explicitly-unverified demo/fixture data (badged in the UI).
#[tauri::command]
pub(crate) fn import_catalog_file(
    path: String,
    pubkey_b64: Option<String>,
) -> Result<CatalogSnapshot, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("reading {path}: {e}"))?;
    let signed: SignedRepoManifest =
        serde_json::from_str(&text).map_err(|e| format!("parsing manifest: {e}"))?;

    let source = ResolvedSource {
        source_id: signed.manifest.source_id.clone(),
        name: signed.manifest.name.clone(),
        manifest_url: format!("file://{path}"),
        pubkey_ed25519: pubkey_b64.clone().unwrap_or_default(),
        extra_pubkey_ed25519: vec![],
        is_default: false,
        enabled: true,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    };

    let verified = match &pubkey_b64 {
        Some(key) => {
            signed
                .verify(key)
                .map_err(|e| format!("manifest verification failed: {e}"))?;
            true
        }
        None => false,
    };
    Ok(snapshot_from(signed.manifest, source, verified))
}

/// Bulk catalog refresh with offline resilience: every enabled source is
/// refreshed through the verified fetch path and cached to disk; unreachable
/// sources fall back to their last cached snapshot (badged stale in the UI).
/// The state machine itself lives in [`crate::catalog_cache::refresh_all`] so it stays
/// unit-testable without network or Tauri.
#[tauri::command]
pub(crate) fn refresh_all_catalogs() -> Result<crate::catalog_cache::RefreshAllResult, String> {
    let sources = resolved_sources()?;
    Ok(crate::catalog_cache::refresh_all(
        sources,
        &|source: &ResolvedSource| {
            let (manifest, src) = fetch_verified(&source.source_id)?;
            Ok(snapshot_from(manifest, src, true))
        },
        &crate::catalog_cache::catalog_cache_dir(),
    ))
}

/// Trust warnings (placeholder/malformed/duplicate keys) for one source.
#[tauri::command]
pub(crate) fn trust_warnings(
    source_id: String,
) -> Result<Vec<boiler_core::sources::TrustWarning>, String> {
    Ok(boiler_core::sources::trust_warnings(&find_source(
        &source_id,
    )?))
}

// ---------------------------------------------------------------------------
// Guided feed authoring (Create & Sign Feed wizard)
// ---------------------------------------------------------------------------

/// Scaffold a publishable feed folder: repo-v1.json template + README.
#[tauri::command]
pub(crate) fn scaffold_feed(
    dest_dir: String,
    source_id: String,
    name: Option<String>,
) -> Result<serde_json::Value, String> {
    let dir = std::path::PathBuf::from(&dest_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {dest_dir}: {e}"))?;

    let manifest = RepoManifest {
        version: 1,
        source_id: source_id.clone(),
        name: name.unwrap_or_else(|| format!("{source_id} FOSS feed")),
        games: vec![],
    };

    let manifest_path = dir.join("repo-v1.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("writing repo-v1.json: {e}"))?;

    let readme = dir.join("README.md");
    std::fs::write(
        &readme,
        format!(
            "# {source_id}\n\n\
			 Signed OpenBoiler feed. Publish this folder over HTTPS and add it as a source.\n\n\
			 1. Generate a keypair: `boiler-cli init-feed --out .`\n\
			 2. Sign the manifest: `boiler-cli sign-feed --manifest repo-v1.json --key-seed seed.txt`\n\
			 3. Host `repo-v1.json` + artifacts over HTTPS.\n"
        ),
    )
    .map_err(|e| format!("writing README.md: {e}"))?;

    Ok(serde_json::json!({
        "dir": dir.to_string_lossy(),
        "manifest_path": manifest_path.to_string_lossy(),
        "readme_path": readme.to_string_lossy(),
    }))
}

/// Generate an Ed25519 feed keypair; optionally persist the private seed.
#[tauri::command]
pub(crate) fn generate_feed_key(
    save_private_to: Option<String>,
) -> Result<serde_json::Value, String> {
    let pair = boiler_core::feedkey::FeedKeypair::generate();
    if let Some(ref path) = save_private_to {
        boiler_core::feedkey::write_private_seed(
            std::path::Path::new(path),
            &pair.private_seed_b64(),
        )
        .map_err(|e| format!("saving private seed: {e}"))?;
    }
    let mut out = serde_json::Map::new();
    out.insert(
        "public_key_b64".into(),
        serde_json::json!(pair.public_key_b64()),
    );
    // SHA-256 fingerprint so publishers can confirm the key out-of-band.
    match boiler_core::feedkey::public_key_fingerprint_b64(&pair.public_key_b64()) {
        Ok(fp) => {
            out.insert("fingerprint".into(), serde_json::json!(fp));
        }
        Err(e) => {
            out.insert("fingerprint_error".into(), serde_json::json!(e.to_string()));
        }
    }
    if let Some(ref path) = save_private_to {
        out.insert("private_seed_path".into(), serde_json::json!(path));
    }
    Ok(serde_json::Value::Object(out))
}

/// One-command release bundle for the wizard: digest local archives, sign a
/// fresh repo-v1.json, and emit checksums + PUBLISH.md + self-verification.
#[tauri::command]
pub(crate) fn publish_feed_bundle(options: serde_json::Value) -> Result<serde_json::Value, String> {
    use boiler_core::feedkey::{write_private_seed, BundleArtifact, BundleOptions, FeedKeypair};

    let str_field = |key: &str| options.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let source_id = str_field("source_id")
        .filter(|s| !s.is_empty())
        .ok_or("source_id is required")?;
    let game_id = str_field("game_id")
        .filter(|s| !s.is_empty())
        .ok_or("game_id is required")?;
    let title = str_field("title")
        .filter(|s| !s.is_empty())
        .ok_or("title is required")?;
    let version = str_field("version")
        .filter(|s| !s.is_empty())
        .ok_or("version is required")?;

    let artifact_entries = options
        .get("artifacts")
        .and_then(|v| v.as_array())
        .ok_or("artifacts[] is required")?;
    if artifact_entries.is_empty() {
        return Err("at least one artifact file is required".into());
    }
    let mut artifacts = Vec::new();
    for entry in artifact_entries {
        let target_key = entry
            .get("target_key")
            .and_then(|v| v.as_str())
            .ok_or("artifact.target_key")?;
        let file_path = entry
            .get("file_path")
            .and_then(|v| v.as_str())
            .ok_or("artifact.file_path")?;
        artifacts.push(BundleArtifact {
            target_key: target_key.to_owned(),
            file_path: std::path::PathBuf::from(file_path),
            exec: entry
                .get("exec")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
        });
    }

    // Key resolution: reuse the wizard's seed file, or generate + save owner-only.
    let seed_file = str_field("private_seed_file");
    let (keypair, generated_seed) = match &seed_file {
        Some(path) => {
            let seed =
                std::fs::read_to_string(path).map_err(|e| format!("reading private seed: {e}"))?;
            (
                FeedKeypair::from_private_seed_b64(seed.trim()).map_err(|e| e.to_string())?,
                false,
            )
        }
        None => (FeedKeypair::generate(), true),
    };

    let out_dir = std::path::PathBuf::from(
        str_field("out_dir")
            .filter(|s| !s.is_empty())
            .ok_or("out_dir is required")?,
    );
    if generated_seed {
        std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let seed_path = out_dir.join("feed-private-seed.txt");
        write_private_seed(&seed_path, &keypair.private_seed_b64())
            .map_err(|e| format!("saving private seed: {e}"))?;
    }

    let opts = BundleOptions {
        source_id,
        name: str_field("name").unwrap_or_default(),
        game_id,
        title,
        version,
        artifacts,
        base_url: str_field("base_url"),
        cover_url: str_field("cover_url").filter(|s| !s.is_empty()),
        torrent_url: str_field("torrent_url"),
        magnet_uri: str_field("magnet_uri"),
        web_seeds: options
            .get("web_seeds")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        controller_support: str_field("controller_support"),
        trailer_url: str_field("trailer_url").filter(|s| !s.is_empty()),
        inner_archive: str_field("inner_archive"),
        out_dir: Some(out_dir),
    };

    let mut report =
        boiler_core::feedkey::build_release_bundle(&opts, &keypair).map_err(|e| e.to_string())?;
    report.generated_seed = generated_seed;
    if generated_seed {
        report.private_seed_path = Some(
            std::path::Path::new(&report.out_dir)
                .join("feed-private-seed.txt")
                .to_string_lossy()
                .into_owned(),
        );
    }
    serde_json::to_value(&report).map_err(|e| e.to_string())
}

/// Local "Verify & Test Feed" dry run: signature + https URLs + local digests.
#[tauri::command]
pub(crate) fn verify_feed_bundle(
    manifest_path: String,
    pubkey_b64: Option<String>,
) -> Result<serde_json::Value, String> {
    let checks = boiler_core::feedkey::verify_feed_bundle(
        std::path::Path::new(&manifest_path),
        pubkey_b64.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    serde_json::to_value(&checks).map_err(|e| e.to_string())
}

/// Sign a repo-v1.json manifest with an Ed25519 private seed (b64 or file),
/// computing real BLAKE3/SHA-256 digests for `--digest`-style local files and
/// self-verifying the signature before writing.
#[tauri::command]
pub(crate) fn sign_feed_manifest(
    manifest_path: String,
    private_key_b64: Option<String>,
    private_seed_file: Option<String>,
) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("reading {manifest_path}: {e}"))?;
    let mut manifest: RepoManifest =
        serde_json::from_str(&text).map_err(|e| format!("parsing manifest: {e}"))?;

    // Compute real digests for any local artifact files sitting beside the
    // manifest (target key == file name), mirroring CLI `--digest` behavior.
    let dir = std::path::Path::new(&manifest_path)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    for game in &mut manifest.games {
        for (key, target) in game.targets.iter_mut() {
            let abs = dir.join(key);
            if abs.is_file() {
                match boiler_core::feedkey::compute_file_digests(&abs) {
                    Ok(d) => {
                        target.size = d.size;
                        target.blake3 = d.blake3;
                        target.sha256 = Some(d.sha256);
                    }
                    Err(e) => return Err(format!("digesting {}: {e}", abs.to_string_lossy())),
                }
            }
        }
    }

    let seed_b64 = match (private_key_b64, private_seed_file) {
        (_, Some(path)) => std::fs::read_to_string(&path)
            .map_err(|e| format!("reading seed file: {e}"))?
            .trim()
            .to_owned(),
        (Some(k), _) => k.trim().to_owned(),
        (None, None) => return Err("provide private_key_b64 or private_seed_file".into()),
    };
    let pair = boiler_core::feedkey::FeedKeypair::from_private_seed_b64(&seed_b64)
        .map_err(|e| format!("invalid private seed: {e}"))?;

    let signed = pair
        .sign_manifest(&manifest)
        .map_err(|e| format!("signing manifest: {e}"))?;
    let signed_text = serde_json::to_string(&signed).map_err(|e| e.to_string())?;

    // Self-verify before writing so a bad key never produces a broken feed.
    SignedRepoManifest::parse_and_verify_with_trust(&signed_text, &pair.public_key_b64(), &[])
        .map_err(|e| format!("self-verification failed: {e}"))?;

    let out_path = std::path::Path::new(&manifest_path).with_file_name("repo-v1.signed.json");
    std::fs::write(&out_path, signed_text.as_bytes())
        .map_err(|e| format!("writing signed manifest: {e}"))?;

    Ok(serde_json::json!({
        "signed_path": out_path.to_string_lossy(),
        "public_key_b64": pair.public_key_b64(),
        "verified": true,
    }))
}

// ---------------------------------------------------------------------------
// Sources CRUD (persisted atomically to BOILER_SOURCES_CONFIG / OGL fallback)
// ---------------------------------------------------------------------------

/// Payload for creating or updating a custom source.
#[derive(Debug, Deserialize)]
pub(crate) struct SourceInput {
    source_id: String,
    name: String,
    manifest_url: String,
    pubkey_ed25519: String,
    #[serde(default)]
    extra_pubkey_ed25519: Vec<String>,
    /// Optional provenance metadata (license, homepage, upstream URL, etc.).
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    redistribution: Option<String>,
    #[serde(default)]
    trademark_status: Option<String>,
}

#[tauri::command]
pub(crate) fn upsert_source(source: SourceInput) -> Result<Vec<ResolvedSource>, String> {
    if source.source_id.trim().is_empty() {
        return Err("source_id must not be empty".into());
    }
    let mut config = load_user_config();
    upsert_custom_source(
        &mut config,
        DefaultSource {
            source_id: source.source_id.clone(),
            name: source.name,
            manifest_url: source.manifest_url,
            pubkey_ed25519: source.pubkey_ed25519,
            extra_pubkey_ed25519: source.extra_pubkey_ed25519,
            enabled_by_default: true,
            license: source.license,
            homepage: source.homepage,
            source_url: source.source_url,
            redistribution: source.redistribution,
            trademark_status: source.trademark_status,
        },
    );
    save_user_config(&config).map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn delete_source(source_id: String) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    remove_custom_source(&mut config, &source_id);
    save_user_config(&config).map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn set_source_enabled(
    source_id: String,
    enabled: bool,
) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    boiler_core::sources::set_source_enabled(&mut config, &source_id, enabled)
        .map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) fn update_source_extra_keys(
    source_id: String,
    keys: Vec<String>,
) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    boiler_core::sources::set_source_extra_keys(&mut config, &source_id, keys)
        .map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

/// Parse a pasted `boiler://add-source?...` invite link or JSON/key-value
/// snippet into form fields. Pure parsing only: this NEVER adds or trusts a
/// source — the UI still requires explicit review + third-party confirmation.
#[tauri::command]
pub(crate) fn parse_feed_invite_command(input: String) -> Result<serde_json::Value, String> {
    let invite = parse_feed_invite(&input).map_err(|e| e.to_string())?;
    serde_json::to_value(&invite).map_err(|e| e.to_string())
}

/// "Test & Preview" preflight: fetch a remote manifest over HTTPS, verify its
/// Ed25519 signature against the pinned public key, and summarize what the
/// feed offers for this OS. Read-only — nothing is saved or trusted here.
#[tauri::command]
pub(crate) fn preview_feed(
    manifest_url: String,
    pubkey_ed25519: String,
) -> Result<serde_json::Value, String> {
    let preview =
        core_preview_remote_feed(&manifest_url, &pubkey_ed25519).map_err(|e| e.to_string())?;
    serde_json::to_value(&preview).map_err(|e| e.to_string())
}

/// "Test Local Feed File…" preflight: parse + summarize a local repo-v1.json
/// (signed or unsigned scaffold) for the developer feed workflow. Read-only —
/// nothing is installed, saved, or trusted here.
#[tauri::command]
pub(crate) fn preview_local_feed(
    manifest_path: String,
    pubkey_ed25519: String,
) -> Result<serde_json::Value, String> {
    let preview = boiler_core::sources::preview_local_feed(&manifest_path, &pubkey_ed25519)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(&preview).map_err(|e| e.to_string())
}

/// Trust warning text shown before adding/enabling a third-party or custom feed.
#[tauri::command]
pub(crate) fn third_party_feed_warning() -> String {
    boiler_core::feedkey::THIRD_PARTY_FEED_WARNING.to_owned()
}
