//! Source directory configuration: default/custom source CRUD, user config
//! persistence, trust warnings, and feed resolution. Shareable feed invites
//! and remote/local feed previews live in [`invite`].

mod invite;
pub use invite::*;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(feature = "default-sources")]
pub const DEFAULT_SOURCES_JSON: &str = include_str!("../../../../spec/default-sources.json");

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
mod tests;
