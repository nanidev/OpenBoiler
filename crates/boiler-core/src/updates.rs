//! Update checks: compare installed games against verified manifests to find
//! newer versions, then reuse the staged atomic install (which retains the
//! previous revision) for the actual update/rollback flow.

use serde::Serialize;

use crate::error::Result;
use crate::install::{self, InstallRecord};
use crate::{GameEntry, RepoManifest};

/// An installed game with a newer manifest version available.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateAvailable {
    pub game_id: String,
    pub installed_version: String,
    pub latest_version: String,
}

/// Compare `installed` records against the games in `manifest`. Games present
/// in both with a different manifest version are reported as updatable.
/// Version comparison is exact-string inequality (any change is an update);
/// manifests are already signature-verified before reaching this function.
pub fn check_updates(installed: &[InstallRecord], manifest: &RepoManifest) -> Vec<UpdateAvailable> {
    let mut out = Vec::new();
    for record in installed {
        if let Some(game) = find_game(manifest, &record.game_id) {
            if game.version != record.version {
                out.push(UpdateAvailable {
                    game_id: record.game_id.clone(),
                    installed_version: record.version.clone(),
                    latest_version: game.version.clone(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.game_id.cmp(&b.game_id));
    out
}

/// Check updates for everything installed under `games_root` against one
/// verified manifest.
pub fn check_updates_for_root(
    games_root: &std::path::Path,
    manifest: &RepoManifest,
) -> Result<Vec<UpdateAvailable>> {
    let installed = install::list_installed(games_root)?;
    Ok(check_updates(&installed, manifest))
}

/// Find a game entry by id in a manifest.
pub fn find_game<'a>(manifest: &'a RepoManifest, game_id: &str) -> Option<&'a GameEntry> {
    manifest.games.iter().find(|g| g.id == game_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompatMetadata, TargetArtifact};
    use std::collections::BTreeMap;

    fn record(id: &str, version: &str) -> InstallRecord {
        InstallRecord {
            game_id: id.into(),
            version: version.into(),
            source_id: "s".into(),
            target: "linux-x86_64".into(),
            exec: "e".into(),
            args: vec![],
            blake3: "x".repeat(64),
            installed_at_unix: 0,
            compat: None,
            first_launched: false,
        }
    }

    fn game(id: &str, version: &str) -> GameEntry {
        let mut targets = BTreeMap::new();
        targets.insert(
            "linux-x86_64".to_owned(),
            TargetArtifact {
                url: "https://example.org/g.tar.zst".into(),
                size: 1,
                blake3: "x".repeat(64),
                sha256: None,
                archive: "tar.zst".into(),
                exec: "e".into(),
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
        GameEntry {
            id: id.into(),
            title: id.into(),
            version: version.into(),
            tags: vec![],
            compat: Option::<CompatMetadata>::None,
            cover_url: None,
            controller_support: None,
            trailer: None,
            save_paths: None,
            targets,
        }
    }

    #[test]
    fn detects_version_drift_and_ignores_current_games() {
        let manifest = RepoManifest {
            version: 1,
            source_id: "s".into(),
            name: "S".into(),
            games: vec![game("alpha", "2.0.0"), game("beta", "1.0.0")],
        };
        let installed = vec![record("alpha", "1.0.0"), record("beta", "1.0.0")];

        let updates = check_updates(&installed, &manifest);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].game_id, "alpha");
        assert_eq!(updates[0].installed_version, "1.0.0");
        assert_eq!(updates[0].latest_version, "2.0.0");
    }

    #[test]
    fn games_missing_from_manifest_are_not_updates() {
        let manifest = RepoManifest {
            version: 1,
            source_id: "s".into(),
            name: "S".into(),
            games: vec![],
        };
        assert!(check_updates(&[record("gone", "1.0.0")], &manifest).is_empty());
    }
}
