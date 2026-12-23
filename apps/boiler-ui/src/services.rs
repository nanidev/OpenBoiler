//! Pure shell-level service helpers extracted from `main.rs` so the settings-
//! aware games-root resolution and install-health mapping are unit-testable
//! without a running Tauri app.

use std::path::PathBuf;

use boiler_core::install;
use boiler_core::settings::AppSettings;
use serde::Serialize;

/// Install-health view sent to the UI: record presence plus executable health
/// with human-readable issues (the "Verify / Repair Install" action).
#[derive(Serialize)]
pub struct InstallHealthView {
    pub installed: bool,
    pub healthy: bool,
    pub issues: Vec<String>,
}

/// Map a core [`install::InstallHealth`] report onto the UI wire view.
pub fn health_view(health: &install::InstallHealth) -> InstallHealthView {
    InstallHealthView {
        installed: health.installed,
        healthy: health.healthy,
        issues: health.issues.clone(),
    }
}

/// Effective games root for a settings document: the saved `games_root`
/// override when present, otherwise the platform default (which itself honors
/// the `BOILER_GAMES_ROOT` / `OGL_GAMES_ROOT` env fallbacks in core).
pub fn effective_games_root_with(settings: &AppSettings) -> PathBuf {
    settings
        .games_root
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(install::default_games_root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_root_override_wins_over_platform_default() {
        let dir = tempfile::tempdir().unwrap();
        let settings = AppSettings {
            games_root: Some(dir.path().to_string_lossy().into_owned()),
            ..AppSettings::default()
        };
        assert_eq!(effective_games_root_with(&settings), dir.path());
    }

    #[test]
    fn missing_override_falls_back_to_core_default() {
        // No games_root override → the platform default (which itself honors
        // BOILER_GAMES_ROOT / OGL_GAMES_ROOT inside boiler-core). Pure path
        // computation: nothing on disk is read or written.
        let settings = AppSettings::default();
        assert_eq!(settings.games_root, None);
        assert_eq!(
            effective_games_root_with(&settings),
            install::default_games_root()
        );
    }

    #[test]
    fn health_view_maps_core_report_fields() {
        let healthy = install::InstallHealth {
            installed: true,
            record_ok: true,
            exec_present: true,
            healthy: true,
            issues: vec![],
        };
        let view = health_view(&healthy);
        assert!(view.installed && view.healthy);
        assert!(view.issues.is_empty());

        let broken = install::InstallHealth {
            installed: true,
            record_ok: true,
            exec_present: false,
            healthy: false,
            issues: vec!["executable missing".to_owned()],
        };
        let view = health_view(&broken);
        assert!(view.installed && !view.healthy);
        assert_eq!(view.issues, vec!["executable missing".to_owned()]);
    }
}
