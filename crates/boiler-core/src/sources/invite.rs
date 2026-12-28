// ---------------------------------------------------------------------------
// Shareable feed invites (boiler://add-source deep links + paste snippets)
// ---------------------------------------------------------------------------

//! Shareable feed invites (`boiler://add-source` deep links + paste snippets)
//! and the read-only "Test & Preview Feed" preflight for remote/local feeds.

use super::{trust_warnings, ResolvedSource, TrustWarning, BUNDLED_SEED_URL};
use crate::SignedRepoManifest;
use serde::Serialize;
use std::collections::BTreeMap;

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
