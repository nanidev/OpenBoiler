//! Bundled offline seed catalog: a real, legally clear FOSS feed that ships
//! inside the binary so first-time launches render genuine entries without any
//! network access. Every entry points at redistributable open-source games
//! (GPL-2.0+ / Zlib) with upstream links and honest redistribution status;
//! artifact URLs are informational upstream references — installs still go
//! through the normal HTTPS + Ed25519 + digest verification seam once a real
//! signed feed is configured.

use serde::Serialize;

/// The bundled seed catalog document (a `repo-v1.json`-shaped manifest).
pub const BUNDLED_SEED_JSON: &str = include_str!("../../../spec/bundled-seed.json");

/// One game entry of the bundled seed catalog, enriched with provenance for
/// first-run display (license, upstream links, redistribution status).
#[derive(Debug, Clone, Serialize)]
pub struct BundledSeedGame {
    pub id: String,
    pub title: String,
    pub version: String,
    pub tags: Vec<String>,
    /// SPDX-style license identifier of the upstream project.
    pub license: String,
    /// Upstream homepage (project website / repository).
    pub homepage: String,
    /// Where the source code lives.
    pub source_url: String,
    /// Human-readable redistribution statement for this entry.
    pub redistribution: String,
}

/// The bundled seed catalog as a parsed document plus per-game provenance.
#[derive(Debug, Clone)]
pub struct BundledSeed {
    pub manifest: serde_json::Value,
    pub games: Vec<BundledSeedGame>,
}

impl Default for BundledSeed {
    fn default() -> Self {
        Self::load()
    }
}

impl BundledSeed {
    /// Parse the embedded seed catalog. The document is compiled in and
    /// validated by tests, so parsing cannot fail at runtime; on the (impossible)
    /// error path an empty manifest is returned rather than panicking.
    pub fn load() -> Self {
        let manifest: serde_json::Value = match serde_json::from_str(BUNDLED_SEED_JSON) {
            Ok(v) => v,
            Err(_) => {
                return Self {
                    manifest: serde_json::json!({ "games": [] }),
                    games: vec![],
                }
            }
        };

        let mut games = Vec::new();
        if let Some(entries) = manifest.get("games").and_then(|g| g.as_array()) {
            for entry in entries {
                let id = entry.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                let title = entry
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let version = entry
                    .get("version")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default();
                let tags = entry
                    .get("tags")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| t.as_str().map(str::to_owned))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                // Provenance lives in the game's `compat`-adjacent metadata block.
                let prov = entry.get("provenance");
                let field = |name: &str| {
                    prov.and_then(|p| p.get(name))
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned()
                };

                games.push(BundledSeedGame {
                    id: id.to_owned(),
                    title: title.to_owned(),
                    version: version.to_owned(),
                    tags,
                    license: field("license"),
                    homepage: field("homepage"),
                    source_url: field("source_url"),
                    redistribution: field("redistribution"),
                });
            }
        }

        Self { manifest, games }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_seed_parses_and_carries_provenance() {
        let seed = BundledSeed::load();
        assert!(seed.games.len() >= 3, "seed catalog must ship real entries");
        for game in &seed.games {
            assert!(!game.id.is_empty());
            assert!(!game.title.is_empty());
            assert!(
                game.homepage.starts_with("https://"),
                "{} homepage must be https",
                game.id
            );
            assert!(!game.license.is_empty(), "{} needs a license", game.id);
            assert!(
                !game.redistribution.is_empty(),
                "{} needs redistribution status",
                game.id
            );
        }
    }

    #[test]
    fn bundled_seed_is_valid_repo_v1_shape() {
        let seed = BundledSeed::load();
        assert_eq!(seed.manifest["version"], 1);
        assert!(seed.manifest["source_id"].is_string());
        assert!(seed.manifest["games"].is_array());
    }
}
