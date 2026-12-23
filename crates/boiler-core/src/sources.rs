use crate::SignedRepoManifest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(feature = "default-sources")]
pub const DEFAULT_SOURCES_JSON: &str = include_str!("../../../spec/default-sources.json");

#[cfg(not(feature = "default-sources"))]
pub const DEFAULT_SOURCES_JSON: &str = r#"{"version":1,"sources":[]}"#;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DefaultSourcesFile {
    pub version: u32,
    pub sources: Vec<DefaultSource>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DefaultSource {
    pub source_id: String,
    pub name: String,
    pub manifest_url: String,
    pub pubkey_ed25519: String,
    /// Additional trusted Ed25519 public keys (base64) for key rotation or
    /// multi-signer sources. Optional and backward compatible: manifests and
    /// source files without this field keep working unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_pubkey_ed25519: Vec<String>,
    pub enabled_by_default: bool,
    /// Optional provenance metadata (license, homepage, upstream source URL,
    /// redistribution terms, trademark status). All fields are optional so
    /// pre-existing source files keep deserializing unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redistribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trademark_status: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SourceOverride {
    pub manifest_url: Option<String>,
    pub pubkey_ed25519: Option<String>,
    /// Replaces the trusted extra-key set when present; ignored otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_pubkey_ed25519: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct SourcesConfig {
    #[serde(default)]
    pub overrides: BTreeMap<String, SourceOverride>,
    #[serde(default)]
    pub custom_sources: Vec<DefaultSource>,
}

/// Platform default location for the user's sources config file.
/// `BOILER_SOURCES_CONFIG` (legacy alias: `OGL_SOURCES_CONFIG`) overrides it.
pub fn user_config_path() -> std::path::PathBuf {
    if let Some(p) = std::env::var("BOILER_SOURCES_CONFIG")
        .ok()
        .or_else(|| std::env::var("OGL_SOURCES_CONFIG").ok())
    {
        return std::path::PathBuf::from(p);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("boiler"))
    } else {
        std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/tmp"))
            .join(".config")
    };
    base.join("boiler").join("sources.json")
}

/// Load the user sources config, falling back to defaults when absent.
pub fn load_user_config() -> SourcesConfig {
    load_user_config_from(&user_config_path())
}

/// Load a sources config from an explicit path (defaults when missing/invalid).
pub fn load_user_config_from(path: &std::path::Path) -> SourcesConfig {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<SourcesConfig>(&text).ok())
        .unwrap_or_default()
}

/// Atomically persist the user sources config: write to a sibling temp file,
/// then rename into place so a crash never leaves a half-written config.
pub fn save_user_config(config: &SourcesConfig) -> crate::error::Result<()> {
    save_user_config_to(&user_config_path(), config)
}

/// Atomically persist a sources config to an explicit path.
pub fn save_user_config_to(
    path: &std::path::Path,
    config: &SourcesConfig,
) -> crate::error::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(config)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// Create or replace a custom source (keyed by `source_id`).
pub fn upsert_custom_source(config: &mut SourcesConfig, source: DefaultSource) {
    match config
        .custom_sources
        .iter_mut()
        .find(|s| s.source_id == source.source_id)
    {
        Some(existing) => *existing = source,
        None => config.custom_sources.push(source),
    }
}

/// Remove a custom source and any override targeting it. Default sources are
/// untouched (they can only be disabled via overrides).
pub fn remove_custom_source(config: &mut SourcesConfig, source_id: &str) {
    config.custom_sources.retain(|s| s.source_id != source_id);
    config.overrides.remove(source_id);
}

/// Enable or disable any resolved source (default or custom) by writing an
/// `enabled` override. Returns the updated config for convenience.
pub fn set_source_enabled(
    config: &mut SourcesConfig,
    source_id: &str,
    enabled: bool,
) -> crate::error::Result<()> {
    let entry = config.overrides.entry(source_id.to_owned()).or_default();
    entry.enabled = Some(enabled);
    save_user_config(config)
}

/// Replace the trusted extra-key set for a source via override semantics.
pub fn set_source_extra_keys(
    config: &mut SourcesConfig,
    source_id: &str,
    keys: Vec<String>,
) -> crate::error::Result<()> {
    let entry = config.overrides.entry(source_id.to_owned()).or_default();
    entry.extra_pubkey_ed25519 = Some(keys);
    save_user_config(config)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedSource {
    pub source_id: String,
    pub name: String,
    pub manifest_url: String,
    pub pubkey_ed25519: String,
    /// Additional trusted keys carried through resolution (may be empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_pubkey_ed25519: Vec<String>,
    pub enabled: bool,
    pub is_default: bool,
    /// Provenance metadata carried through resolution (all optional).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redistribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trademark_status: Option<String>,
}

/// A key-rotation / revocation warning surfaced during source trust checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrustWarning {
    /// Which key the warning is about ("primary" or "extra[<index>]").
    pub key: String,
    pub message: String,
}

/// The virtual manifest URL of the bundled offline seed catalog. This source
/// never touches the network: its entries ship inside the binary so first-run
/// always renders real, legally clear FOSS games with provenance badges.
pub const BUNDLED_SEED_URL: &str = "bundled://seed";

/// True when a resolved source points at the bundled offline seed catalog.
pub fn is_bundled_seed(source: &ResolvedSource) -> bool {
    source.manifest_url == BUNDLED_SEED_URL || source.source_id == "bundled-oss"
}

/// Inspect a source's trust set and report rotation/revocation hygiene issues:
/// malformed keys, duplicate keys across primary + extras, and placeholder
/// (unconfigured) public keys. Verification itself is unaffected; these are
/// operator-facing warnings only.
pub fn trust_warnings(source: &ResolvedSource) -> Vec<TrustWarning> {
    let mut out = Vec::new();

    // The bundled seed catalog ships inside the binary and is never fetched,
    // so an empty key is expected there - no warning.
    if !is_bundled_seed(source) {
        if source.pubkey_ed25519.trim().is_empty() || source.pubkey_ed25519.starts_with('<') {
            out.push(TrustWarning {
                key: "primary".to_owned(),
                message: format!(
                    "source '{}' has a placeholder/empty primary public key; no manifest from it can ever verify",
                    source.source_id
                ),
            });
        } else if crate::crypto::decode_public_key(&source.pubkey_ed25519).is_err() {
            out.push(TrustWarning {
                key: "primary".to_owned(),
                message: format!(
                    "source '{}' primary public key is malformed and will be skipped during verification",
                    source.source_id
                ),
            });
        }
    }

    for (i, key) in source.extra_pubkey_ed25519.iter().enumerate() {
        if crate::crypto::decode_public_key(key).is_err() {
            out.push(TrustWarning {
                key: format!("extra[{i}]"),
                message: format!(
                    "source '{}' extra trusted key #{i} is malformed; rotate it out of the trust set",
                    source.source_id
                ),
            });
        }
        if key == &source.pubkey_ed25519 {
            out.push(TrustWarning {
                key: format!("extra[{i}]"),
                message: format!(
                    "source '{}' extra trusted key #{i} duplicates the primary key; remove it after rotation completes",
                    source.source_id
                ),
            });
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Shareable feed invites (boiler://add-source deep links + paste snippets)
// ---------------------------------------------------------------------------

/// A parsed feed invite: pre-fill data for the Add Source form. Parsing is
/// pure and never adds, enables, or trusts anything — callers must still run
/// the third-party trust confirmation before saving the source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FeedInvite {
    pub manifest_url: String,
    pub pubkey_ed25519: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

/// Percent-decode a query-component value (`%XX` escapes; `+` means space).
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() + 1 => {
                // Only consume %XX when two hex digits actually follow.
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = bytes
                    .get(i + 2)
                    .copied()
                    .map(|b| b as char)
                    .and_then(|c| c.to_digit(16));
                match (hi, lo) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 3;
                    }
                    _ => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Split a `?a=1&b=2` query string into decoded key/value pairs (last wins).
fn parse_query_pairs(query: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn invite_error(msg: impl Into<String>) -> crate::error::CoreError {
    crate::error::CoreError::Publish(msg.into())
}

/// Validate the shared fields of a parsed invite (https-only URL, real key).
fn finalize_invite(
    manifest_url: String,
    pubkey_ed25519: String,
    name: Option<String>,
    source_id: Option<String>,
) -> crate::error::Result<FeedInvite> {
    if !manifest_url.starts_with("https://") {
        return Err(invite_error(format!(
            "URL must start with https:// (got '{manifest_url}')"
        )));
    }
    if pubkey_ed25519.trim().is_empty() {
        return Err(invite_error(
            "missing Ed25519 public key — ask the publisher for their base64 key",
        ));
    }
    crate::crypto::decode_public_key(pubkey_ed25519.trim()).map_err(|_| {
        invite_error("Ed25519 public key is malformed — expected base64 of 32 raw key bytes")
    })?;
    Ok(FeedInvite {
        manifest_url,
        pubkey_ed25519: pubkey_ed25519.trim().to_owned(),
        name: name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()),
        source_id: source_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
    })
}

/// Parse a shareable feed invite into Add Source pre-fill data. Accepts:
/// - `boiler://add-source?url=<https-url>&key=<base64-pubkey>[&name=..][&id=..]`
///   (aliases `manifest_url=` / `pubkey_ed25519=` also work),
/// - a JSON snippet with `manifest_url`/`url` + `pubkey_ed25519`/`key`,
/// - plain `key=value` or `key: value` lines (same field names).
///
/// Security invariant: this never auto-trusts or auto-adds anything. The
/// result only pre-fills the Add Source form; saving still requires the user
/// to pass the third-party trust confirmation.
pub fn parse_feed_invite(input: &str) -> crate::error::Result<FeedInvite> {
    let text = input.trim();
    if text.is_empty() {
        return Err(invite_error(
            "paste a boiler://add-source link, JSON snippet, or key=value lines",
        ));
    }

    // 1. Deep link: boiler://add-source?...
    if let Some(rest) = text.strip_prefix("boiler://") {
        let (path, query) = match rest.split_once('?') {
            Some((p, q)) => (p, q),
            None => (rest, ""),
        };
        if path != "add-source" {
            return Err(invite_error(format!(
                "unsupported boiler:// link '{path}' — expected boiler://add-source?..."
            )));
        }
        let pairs = parse_query_pairs(query);
        let url = pairs
            .get("url")
            .or_else(|| pairs.get("manifest_url"))
            .cloned()
            .unwrap_or_default();
        let key = pairs
            .get("key")
            .or_else(|| pairs.get("pubkey_ed25519"))
            .cloned()
            .unwrap_or_default();
        return finalize_invite(
            url,
            key,
            pairs.get("name").cloned(),
            pairs.get("id").cloned(),
        );
    }

    // 2. JSON snippet: {"manifest_url": "...", "pubkey_ed25519": "..."}
    if text.starts_with('{') {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| invite_error(format!("invalid JSON snippet: {e}")))?;
        let field = |names: &[&str]| -> Option<String> {
            names.iter().find_map(|n| {
                value
                    .get(*n)
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
                    .or_else(|| {
                        value
                            .get(*n)
                            .filter(|v| !v.is_null())
                            .map(|v| v.to_string())
                    })
            })
        };
        let url = field(&["manifest_url", "url"]).unwrap_or_default();
        let key = field(&["pubkey_ed25519", "key"]).unwrap_or_default();
        return finalize_invite(url, key, field(&["name"]), field(&["id", "source_id"]));
    }

    // 3. Plain key=value / key: value lines (the paste-a-snippet fallback).
    let mut pairs: BTreeMap<String, String> = BTreeMap::new();
    for token in text.split(['\n', '\r', ';']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        // Accept "key=value" and "key: value"; values may contain spaces.
        let (k, v) = if let Some((k, v)) = token.split_once('=') {
            (k, v)
        } else if let Some((k, v)) = token.split_once(':') {
            (k, v)
        } else {
            continue;
        };
        pairs.insert(k.trim().to_lowercase(), percent_decode(v.trim()));
    }
    let url = pairs
        .get("manifest_url")
        .or_else(|| pairs.get("url"))
        .cloned()
        .unwrap_or_default();
    let key = pairs
        .get("pubkey_ed25519")
        .or_else(|| pairs.get("key"))
        .cloned()
        .unwrap_or_default();
    if url.is_empty() && key.is_empty() {
        return Err(invite_error(
            "no manifest_url/url or pubkey_ed25519/key found in the pasted snippet",
        ));
    }
    finalize_invite(
        url,
        key,
        pairs.get("name").cloned(),
        pairs.get("id").cloned(),
    )
}

// ---------------------------------------------------------------------------
// "Test & Preview Feed" preflight (verify a remote feed before saving it)
// ---------------------------------------------------------------------------

/// Structured result of the Add Source preflight check: what the feed claims
/// to be and how much of it is usable on this host. Nothing is installed.
#[derive(Debug, Clone, Serialize)]
pub struct FeedPreview {
    pub name: String,
    pub source_id: String,
    pub total_games: usize,
    /// Host OS key used for the support count (`windows` | `linux` | `macos`).
    pub host_os: String,
    /// How many games in the feed ship a target for the host OS.
    pub games_for_host_os: usize,
    /// Key-rotation hygiene warnings for the supplied trust set (may be empty).
    pub trust_warnings: Vec<TrustWarning>,
}

/// Fetch and verify a remote manifest over HTTPS, then summarize it for the
/// Add Source "Test & Preview" button. Enforces https-only URLs, verifies the
/// Ed25519 signature against `pubkey_ed25519_b64`, and maps failures to clear,
/// actionable messages. The bundled offline seed (`bundled://seed`) is handled
/// without any network access. Never installs or trusts anything by itself.
pub fn preview_remote_feed(
    manifest_url: &str,
    pubkey_ed25519_b64: &str,
) -> crate::error::Result<FeedPreview> {
    let url = manifest_url.trim();

    // The bundled seed ships inside the binary: preview it without network IO.
    if url == BUNDLED_SEED_URL || url.is_empty() {
        let seed = crate::bundled::BundledSeed::load();
        let name = seed
            .manifest
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Bundled FOSS Seed Catalog")
            .to_owned();
        let source_id = seed
            .manifest
            .get("source_id")
            .and_then(|v| v.as_str())
            .unwrap_or("bundled-oss")
            .to_owned();
        let games: Vec<serde_json::Value> = seed
            .manifest
            .get("games")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let host_os = std::env::consts::OS.to_owned();
        return Ok(FeedPreview {
            name,
            source_id,
            total_games: games.len(),
            games_for_host_os: count_games_for_os(&games, &host_os),
            host_os,
            // The seed is exempt from third-party trust warnings by design.
            trust_warnings: Vec::new(),
        });
    }

    if !url.starts_with("https://") {
        return Err(invite_error(format!(
            "URL must start with https:// (got '{url}')"
        )));
    }
    if pubkey_ed25519_b64.trim().is_empty() {
        return Err(invite_error(
            "missing Ed25519 public key — the feed cannot be verified without it",
        ));
    }

    let text = crate::fetch::fetch_manifest_text(url)
        .map_err(|e| invite_error(format!("Network/HTTP error fetching the manifest: {e}")))?;
    let signed: SignedRepoManifest = serde_json::from_str(&text).map_err(|e| {
        invite_error(format!(
            "manifest is not a valid repo-v1.json document: {e}"
        ))
    })?;
    signed.verify(pubkey_ed25519_b64.trim()).map_err(|_| {
        invite_error("Ed25519 signature mismatch — verify the publisher's public key out-of-band")
    })?;

    let host_os = std::env::consts::OS.to_owned();
    let games_for_host_os = signed
        .manifest
        .games
        .iter()
        .filter(|g| g.targets.keys().any(|k| k.starts_with(&host_os)))
        .count();

    // Key hygiene warnings for the supplied key (placeholder/malformed).
    let probe = ResolvedSource {
        source_id: signed.manifest.source_id.clone(),
        name: signed.manifest.name.clone(),
        manifest_url: url.to_owned(),
        pubkey_ed25519: pubkey_ed25519_b64.trim().to_owned(),
        extra_pubkey_ed25519: Vec::new(),
        enabled: true,
        is_default: false,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    };

    Ok(FeedPreview {
        name: signed.manifest.name.clone(),
        source_id: signed.manifest.source_id.clone(),
        total_games: signed.manifest.games.len(),
        games_for_host_os,
        host_os,
        trust_warnings: trust_warnings(&probe),
    })
}

/// Preview a LOCAL manifest file (developer workflow): parse + summarize it,
/// verifying the Ed25519 signature when `pubkey_ed25519_b64` is supplied. An
/// unsigned scaffold previews with an explicit warning instead of failing, so
/// publishers can sanity-check their work-in-progress before signing. Read-only:
/// nothing is installed or trusted by this call.
pub fn preview_local_feed(
    manifest_path: &str,
    pubkey_ed25519_b64: &str,
) -> crate::error::Result<FeedPreview> {
    let path = std::path::Path::new(manifest_path.trim());
    if !path.is_file() {
        return Err(invite_error(format!(
            "manifest file not found: {}",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| invite_error(format!("reading {}: {e}", path.display())))?;

    // Accept both the signed document and a bare unsigned RepoManifest scaffold.
    let (manifest, signature_verified): (crate::RepoManifest, bool) = if let Ok(signed) =
        serde_json::from_str::<SignedRepoManifest>(&text)
    {
        match pubkey_ed25519_b64.trim() {
            "" => (signed.manifest.clone(), false),
            key => {
                signed.verify(key).map_err(|_| {
                        invite_error(
                            "Ed25519 signature mismatch — verify the publisher's public key out-of-band",
                        )
                    })?;
                (signed.manifest.clone(), true)
            }
        }
    } else {
        let bare: crate::RepoManifest = serde_json::from_str(&text).map_err(|e| {
            invite_error(format!(
                "manifest is not a valid repo-v1.json document (signed or unsigned): {e}"
            ))
        })?;
        (bare, false)
    };

    let host_os = std::env::consts::OS.to_owned();
    let games_for_host_os = manifest
        .games
        .iter()
        .filter(|g| g.targets.keys().any(|k| k.starts_with(&host_os)))
        .count();

    // Unsigned local previews are a developer convenience, never trust: say so.
    let mut trust_warnings = Vec::new();
    if !signature_verified {
        trust_warnings.push(TrustWarning {
            key: "primary".to_owned(),
            message: "unsigned manifest — preview only; sign with `boiler-cli sign-feed` and \
                      verify with the publisher's public key before publishing"
                .to_owned(),
        });
    }

    Ok(FeedPreview {
        name: manifest.name.clone(),
        source_id: manifest.source_id.clone(),
        total_games: manifest.games.len(),
        games_for_host_os,
        host_os,
        trust_warnings,
    })
}

/// Count manifest game entries (as raw JSON values) that ship a target for
/// the given OS key (`windows` / `linux` / `macos`).
fn count_games_for_os(games: &[serde_json::Value], host_os: &str) -> usize {
    games
        .iter()
        .filter(|g| {
            g.get("targets")
                .and_then(|t| t.as_object())
                .map(|targets| targets.keys().any(|k| k.starts_with(host_os)))
                .unwrap_or(false)
        })
        .count()
}

pub fn resolve_sources(config: &SourcesConfig) -> Result<Vec<ResolvedSource>, serde_json::Error> {
    let defaults: DefaultSourcesFile = serde_json::from_str(DEFAULT_SOURCES_JSON)?;
    let mut out = Vec::new();

    for src in defaults.sources {
        let ov = config.overrides.get(&src.source_id);
        out.push(ResolvedSource {
            source_id: src.source_id,
            name: src.name,
            manifest_url: ov
                .and_then(|o| o.manifest_url.clone())
                .unwrap_or(src.manifest_url),
            pubkey_ed25519: ov
                .and_then(|o| o.pubkey_ed25519.clone())
                .unwrap_or(src.pubkey_ed25519),
            extra_pubkey_ed25519: ov
                .and_then(|o| o.extra_pubkey_ed25519.clone())
                .unwrap_or(src.extra_pubkey_ed25519),
            enabled: ov.and_then(|o| o.enabled).unwrap_or(src.enabled_by_default),
            is_default: true,
            license: src.license,
            homepage: src.homepage,
            source_url: src.source_url,
            redistribution: src.redistribution,
            trademark_status: src.trademark_status,
        });
    }

    for src in &config.custom_sources {
        let ov = config.overrides.get(&src.source_id);
        out.push(ResolvedSource {
            source_id: src.source_id.clone(),
            name: src.name.clone(),
            manifest_url: ov
                .and_then(|o| o.manifest_url.clone())
                .unwrap_or_else(|| src.manifest_url.clone()),
            pubkey_ed25519: ov
                .and_then(|o| o.pubkey_ed25519.clone())
                .unwrap_or_else(|| src.pubkey_ed25519.clone()),
            extra_pubkey_ed25519: ov
                .and_then(|o| o.extra_pubkey_ed25519.clone())
                .unwrap_or_else(|| src.extra_pubkey_ed25519.clone()),
            enabled: ov.and_then(|o| o.enabled).unwrap_or(src.enabled_by_default),
            is_default: false,
            license: src.license.clone(),
            homepage: src.homepage.clone(),
            source_url: src.source_url.clone(),
            redistribution: src.redistribution.clone(),
            trademark_status: src.trademark_status.clone(),
        });
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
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
        let json = format!(
            r#"{{"manifest_url": "{url}", "pubkey_ed25519": "{key}", "name": "JSON Feed"}}"#
        );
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
        let preview =
            preview_remote_feed(crate::sources::BUNDLED_SEED_URL, "").expect("seed previews");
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
        let preview = preview_local_feed(path.to_str().unwrap(), &kp.public_key_b64())
            .expect("signed preview");
        assert!(preview.trust_warnings.is_empty());

        // Signed manifest + wrong key: fails loudly.
        let other = FeedKeypair::generate();
        assert!(preview_local_feed(path.to_str().unwrap(), &other.public_key_b64()).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
