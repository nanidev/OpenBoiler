//! Catalog snapshot types, the on-disk offline cache, and the pure bulk-refresh
//! state machine shared by the `refresh_all_catalogs` Tauri command.
//!
//! Extracted from `main.rs` so the offline-resilience logic (cache write/read,
//! stale fallback, structured per-source errors) is unit-testable without a
//! running Tauri app or network access.

use std::path::{Path, PathBuf};

use boiler_core::sources::ResolvedSource;
use boiler_core::GameEntry;
use serde::{Deserialize, Serialize};

/// Catalog entry enriched with host-support and verification status.
#[derive(Clone, Serialize, Deserialize)]
pub struct CatalogGame {
    #[serde(flatten)]
    pub entry: GameEntry,
    pub source_id: String,
    pub supported_target: Option<String>,
    pub signature_verified: bool,
    /// Honest availability of the host-target artifact URL (separate from
    /// `signature_verified`): "verified" | "unverified" | "dead" | "unknown".
    /// A signed manifest can still point at dead links; the UI shows both.
    pub availability_status: String,
    /// Human-readable note about when/how the artifact was last checked.
    pub availability_note: Option<String>,
    /// Playability label of the native host target ("1-click install",
    /// "via Java", "external installer"); `None` when no native target exists.
    pub playability: Option<String>,
    /// Cross-platform fallback surfaced when the native target is missing or
    /// unverified and a runner for it is detected on this host (e.g. a verified
    /// `windows-x86_64` target on Linux with Wine/Umu → "via Wine/Proton").
    pub fallback_target: Option<String>,
    /// Playability label of the fallback target.
    pub fallback_playability: Option<String>,
    /// Download URL of the fallback artifact (for the external-link gate).
    pub fallback_url: Option<String>,
    /// Byte size of the fallback artifact.
    pub fallback_size: Option<u64>,
}

/// A fetched + verified catalog for one source.
#[derive(Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub source: ResolvedSource,
    pub games: Vec<CatalogGame>,
    pub host_target: String,
}

/// On-disk cache of the last successfully refreshed snapshot per source. When a
/// remote feed is unreachable (offline), `refresh_all_catalogs` falls back to
/// these cached feeds so the Catalog keeps working; the bundled seed catalog
/// always works without network and is never cached here.
pub fn catalog_cache_dir() -> PathBuf {
    boiler_core::sources::user_config_path().with_file_name("catalog-cache")
}

/// Persist a refreshed snapshot into `cache_dir` (best effort: a failed cache
/// write never breaks the refresh itself). The bundled seed is never cached.
pub fn cache_snapshot(cache_dir: &Path, snapshot: &CatalogSnapshot) {
    if boiler_core::sources::is_bundled_seed(&snapshot.source) {
        return; // local seed is always fresh; no cache needed
    }
    if std::fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let safe_id = boiler_core::install::sanitize_component(&snapshot.source.source_id)
        .unwrap_or_else(|_| "source".to_owned());
    if let Ok(bytes) = serde_json::to_vec(snapshot) {
        let _ = std::fs::write(cache_dir.join(format!("{safe_id}.json")), bytes);
    }
}

/// Load the last successfully refreshed snapshot for `source_id` from
/// `cache_dir`, or `None` when no usable cache exists.
pub fn load_cached_snapshot(cache_dir: &Path, source_id: &str) -> Option<CatalogSnapshot> {
    let safe_id = boiler_core::install::sanitize_component(source_id).ok()?;
    let text = std::fs::read_to_string(cache_dir.join(format!("{safe_id}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Result of a bulk catalog refresh: successful snapshots plus per-source
/// error messages (a failing source never hides the others). Each error is
/// structured so the UI can render dismissible banners with cause + remediation.
#[derive(Serialize)]
pub struct RefreshAllResult {
    pub snapshots: Vec<CatalogSnapshot>,
    pub errors: Vec<SourceError>,
    /// Sources that could not be refreshed but were served from the on-disk
    /// snapshot cache (offline resilience); the UI badges these as stale.
    pub stale: Vec<String>,
}

/// A per-source refresh failure with actionable remediation copy.
#[derive(Clone, Serialize)]
pub struct SourceError {
    pub source_id: String,
    pub message: String,
    /// Short human cause (network, verification, not-found, .).
    pub cause: String,
    /// One-click remediation hint shown under the banner.
    pub remediation: String,
}

impl SourceError {
    pub fn from_error(source_id: &str, e: &str) -> Self {
        let lower = e.to_lowercase();
        let (cause, remediation) = if lower.contains("refusing non-https") {
            (
                "insecure URL".into(),
                "Sources must use https:// manifest URLs.".into(),
            )
        } else if lower.contains("verification failed") || lower.contains("signature") {
            ("signature verification failed".into(),
			 "The feed's Ed25519 key does not match. Rotate the pinned key or remove this source.".into())
        } else if lower.contains("404") || lower.contains("not found") {
            (
                "feed not found (404)".into(),
                "The manifest URL no longer exists. Update or disable this source.".into(),
            )
        } else if lower.contains("dns")
            || lower.contains("connection")
            || lower.contains("timed out")
        {
            (
                "network unreachable".into(),
                "Check your connection, then retry. Offline? The bundled seed catalog still works."
                    .into(),
            )
        } else {
            (
                "fetch failed".into(),
                "Retry, or inspect the source under Sources.".into(),
            )
        };
        Self {
            source_id: source_id.to_owned(),
            message: e.to_owned(),
            cause,
            remediation,
        }
    }
}

/// Pure bulk-refresh state machine (no Tauri, no network): refresh every enabled
/// source through `fetch_snapshot`, caching each success into `cache_dir`. On
/// failure the last cached snapshot is served as a stale fallback; only a hard
/// failure with no cache at all surfaces as a structured [`SourceError`]. The
/// bundled seed is never read from or written to the cache.
pub fn refresh_all(
    sources: Vec<ResolvedSource>,
    mut fetch_snapshot: impl FnMut(&ResolvedSource) -> Result<CatalogSnapshot, String>,
    cache_dir: &Path,
) -> RefreshAllResult {
    let mut snapshots = Vec::new();
    let mut errors = Vec::new();
    let mut stale = Vec::new();
    for source in sources.into_iter().filter(|s| s.enabled) {
        match fetch_snapshot(&source) {
            Ok(snapshot) => {
                cache_snapshot(cache_dir, &snapshot);
                snapshots.push(snapshot);
            }
            Err(e) => {
                // Offline resilience: serve the last successfully refreshed
                // snapshot for this source instead of dropping it from the
                // Catalog entirely. Only a hard failure with no cache at all
                // surfaces as an error banner.
                match load_cached_snapshot(cache_dir, &source.source_id) {
                    Some(cached) => {
                        stale.push(source.source_id.clone());
                        snapshots.push(cached);
                    }
                    None => errors.push(SourceError::from_error(&source.source_id, &e)),
                }
            }
        }
    }
    RefreshAllResult {
        snapshots,
        errors,
        stale,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boiler_core::GameEntry;

    fn source(source_id: &str, enabled: bool) -> ResolvedSource {
        ResolvedSource {
            source_id: source_id.to_owned(),
            name: format!("Test {source_id}"),
            manifest_url: format!("https://example.com/{source_id}/repo-v1.json"),
            pubkey_ed25519: "key".to_owned(),
            extra_pubkey_ed25519: vec![],
            is_default: false,
            enabled,
            license: None,
            homepage: None,
            source_url: None,
            redistribution: None,
            trademark_status: None,
        }
    }

    fn snapshot(source_id: &str) -> CatalogSnapshot {
        CatalogSnapshot {
            source: source(source_id, true),
            games: vec![CatalogGame {
                entry: GameEntry {
                    id: format!("{source_id}-game"),
                    title: "Test Game".to_owned(),
                    version: "1.0.0".to_owned(),
                    tags: vec![],
                    compat: None,
                    cover_url: None,
                    controller_support: None,
                    trailer: None,
                    save_paths: None,
                    targets: Default::default(),
                },
                source_id: source_id.to_owned(),
                supported_target: None,
                signature_verified: true,
                availability_status: "verified".to_owned(),
                availability_note: None,
                playability: None,
                fallback_target: None,
                fallback_playability: None,
                fallback_url: None,
                fallback_size: None,
            }],
            host_target: "windows-x86_64".to_owned(),
        }
    }

    #[test]
    fn cache_roundtrip_and_seed_never_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("catalog-cache");

        // A normal source caches and reloads byte-identically.
        let snap = snapshot("feed-a");
        cache_snapshot(&cache, &snap);
        assert!(cache.join("feed-a.json").is_file());
        let loaded = load_cached_snapshot(&cache, "feed-a").expect("cached");
        assert_eq!(loaded.source.source_id, "feed-a");
        assert_eq!(loaded.games.len(), 1);

        // The bundled seed is always fresh locally and never touches the cache.
        let mut seed_snap = snapshot("bundled-oss");
        seed_snap.source.manifest_url = boiler_core::sources::BUNDLED_SEED_URL.to_owned();
        cache_snapshot(&cache, &seed_snap);
        assert!(!cache.join("bundled-oss.json").exists());
        assert!(load_cached_snapshot(&cache, "bundled-oss").is_none());

        // Traversal-style source ids can never escape the cache directory.
        assert!(load_cached_snapshot(&cache, "../evil").is_none());
    }

    #[test]
    fn refresh_all_serves_stale_cache_when_feed_fails() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("catalog-cache");

        // First pass: the feed is reachable and gets cached.
        let ok = refresh_all(
            vec![source("feed-a", true)],
            &|_: &ResolvedSource| Ok(snapshot("feed-a")),
            &cache,
        );
        assert_eq!(ok.snapshots.len(), 1);
        assert!(ok.stale.is_empty());
        assert!(ok.errors.is_empty());

        // Second pass: the remote feed is down — the cached snapshot is served
        // as a stale fallback instead of dropping the source from the Catalog.
        let offline = refresh_all(
            vec![source("feed-a", true)],
            &|_: &ResolvedSource| Err("dns error: connection timed out".to_owned()),
            &cache,
        );
        assert_eq!(offline.snapshots.len(), 1);
        assert_eq!(offline.stale, vec!["feed-a".to_owned()]);
        assert!(offline.errors.is_empty());

        // A source with no cache at all surfaces a structured error banner.
        let hard = refresh_all(
            vec![source("feed-b", true)],
            &|_: &ResolvedSource| Err("dns error: connection timed out".to_owned()),
            &cache,
        );
        assert!(hard.snapshots.is_empty());
        assert_eq!(hard.errors.len(), 1);
        assert_eq!(hard.errors[0].cause, "network unreachable");

        // Disabled sources are never refreshed at all.
        let disabled = refresh_all(
            vec![source("feed-c", false)],
            &|_: &ResolvedSource| panic!("disabled source must not be fetched"),
            &cache,
        );
        assert!(disabled.snapshots.is_empty());
        assert!(disabled.errors.is_empty());
    }

    #[test]
    fn source_error_maps_causes_to_remediation() {
        let cases = [
            ("refusing non-https URL", "insecure URL"),
            (
                "manifest verification failed: bad signature",
                "signature verification failed",
            ),
            ("fetch https://x/y: 404 not found", "feed not found (404)"),
            ("dns lookup failed", "network unreachable"),
            ("something else entirely", "fetch failed"),
        ];
        for (message, cause) in cases {
            let err = SourceError::from_error("src", message);
            assert_eq!(err.cause, cause, "cause mapping for {message:?}");
            assert!(!err.remediation.is_empty());
            assert_eq!(err.message, message);
        }
    }
}
