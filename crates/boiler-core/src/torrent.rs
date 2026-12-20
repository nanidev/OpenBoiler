//! Optional BitTorrent transport for catalog artifacts (feature `torrent`).
//!
//! **Transport only — never trust.** Torrent/magnet metadata changes *how* an
//! archive's bytes reach disk, never *whether* they are trusted: the manifest
//! stays Ed25519-signed, and every downloaded file must still pass BLAKE3 (and
//! SHA-256 when declared) digest verification plus zip-slip/symlink-safe
//! extraction before the atomic install swap. Peers cannot substitute for any
//! of those checks.
//!
//! Downloads are delegated to an external client found on PATH (`aria2c`,
//! `transmission-remote` + `transmission-cli`, or `rqbit`) and always land in a
//! staging file first; when no torrent hints exist or no client is available,
//! callers fall back automatically to the plain HTTPS mirror.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::fetch::DownloadProgress;
use crate::{install, runner, TargetArtifact};

/// User-tunable transfer caps and seeding policy for torrent downloads.
/// Persisted atomically beside the sources config (`boiler-torrent.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentLimits {
    /// Overall download cap in KiB/s (client-native units); `None` = unlimited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_download_kbps: Option<u64>,
    /// Overall upload/seed cap in KiB/s; `None` = unlimited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_upload_kbps: Option<u64>,
    /// Pause all active transfers while a game is launching (best effort).
    pub pause_on_launch: bool,
    /// Stop seeding once this share ratio is reached; `None` = keep seeding.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_ratio_stop: Option<f64>,
}

impl TorrentLimits {
    fn download_cap_arg(&self) -> Option<String> {
        self.max_download_kbps.map(|v| format!("{v}K"))
    }
    fn upload_cap_arg(&self) -> Option<String> {
        self.max_upload_kbps.map(|v| format!("{v}K"))
    }
}

/// Path of the persisted torrent limits file (beside the sources config).
pub fn limits_path() -> PathBuf {
    crate::sources::user_config_path().with_file_name("boiler-torrent.json")
}

/// Load torrent limits (defaults when absent or unreadable).
pub fn load_limits() -> TorrentLimits {
    std::fs::read_to_string(limits_path())
        .ok()
        .and_then(|text| serde_json::from_str::<TorrentLimits>(&text).ok())
        .unwrap_or_default()
}

/// Atomically persist torrent limits (tmp + rename, UTF-8 without BOM).
pub fn save_limits(limits: &TorrentLimits) -> Result<()> {
    let path = limits_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(limits)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// A BitTorrent transport backend driven through an external client CLI.
pub trait TorrentFetcher {
    /// Human-readable client name (e.g. "aria2c").
    fn name(&self) -> &'static str;
    /// True when the backing client binary resolves on PATH.
    fn is_available(&self) -> bool;
    /// Download `artifact`'s torrent/magnet into `dest_archive`, honoring caps.
    fn fetch(
        &self,
        artifact: &TargetArtifact,
        dest_archive: &Path,
        limits: &TorrentLimits,
    ) -> Result<()>;
    /// Best-effort pause of all active transfers (pause-on-launch support).
    fn pause_all(&self) {}
}

/// aria2c backend: understands `.torrent` URLs and magnet URIs directly.
#[derive(Debug, Clone, Default)]
pub struct Aria2cFetcher {
    pub program: String,
}

impl TorrentFetcher for Aria2cFetcher {
    fn name(&self) -> &'static str {
        "aria2c"
    }

    fn is_available(&self) -> bool {
        runner::find_on_path(&self.program).is_some()
    }

    fn fetch(
        &self,
        artifact: &TargetArtifact,
        dest_archive: &Path,
        limits: &TorrentLimits,
    ) -> Result<()> {
        let source = torrent_source(artifact)?;
        let dir = dest_archive
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let file_name = dest_archive
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| invalid("destination archive has no file name"))?;

        let mut cmd = std::process::Command::new(&self.program);
        cmd.arg(format!("--dir={}", dir.display()))
            .arg(format!("--out={file_name}"))
            .arg("--follow-torrent=mem")
            .arg("--seed-time=0");
        if let Some(cap) = limits.download_cap_arg() {
            cmd.arg(format!("--max-overall-download-limit={cap}"));
        }
        if let Some(cap) = limits.upload_cap_arg() {
            cmd.arg(format!("--max-overall-upload-limit={cap}"));
        }
        if let Some(ratio) = limits.seed_ratio_stop {
            cmd.arg(format!("--seed-ratio={ratio}"));
        }
        // Web seeds are passed as additional URIs for the same download.
        for seed in &artifact.web_seeds {
            ensure_https(seed)?;
            cmd.arg(seed);
        }
        cmd.arg(source);
        run_client(&self.program, &mut cmd)
    }

    fn pause_all(&self) {
        // aria2c RPC is out of scope for the thin adapter; pausing is a
        // no-op here and documented as best-effort per client.
    }
}

/// transmission backend (`transmission-remote` against a running daemon).
#[derive(Debug, Clone, Default)]
pub struct TransmissionFetcher {
    pub remote: String,
}

impl TorrentFetcher for TransmissionFetcher {
    fn name(&self) -> &'static str {
        "transmission-remote"
    }

    fn is_available(&self) -> bool {
        runner::find_on_path(&self.remote).is_some()
    }

    fn fetch(
        &self,
        artifact: &TargetArtifact,
        dest_archive: &Path,
        limits: &TorrentLimits,
    ) -> Result<()> {
        let source = torrent_source(artifact)?;
        let dir = dest_archive
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));

        // 1. Add the torrent/magnet with download directory + caps, then wait
        //    for completion in one call (`--wait` blocks until done).
        let mut add = std::process::Command::new(&self.remote);
        add.arg("-a").arg(source).arg("-w").arg(dir).arg("--wait");
        if let Some(cap) = limits.download_cap_arg() {
            // transmission-remote takes plain KiB/s numbers.
            add.arg("--speed-down").arg(cap.trim_end_matches('K'));
        }
        if let Some(cap) = limits.upload_cap_arg() {
            add.arg("--speed-limit").arg(cap.trim_end_matches('K'));
        }
        run_client(&self.remote, &mut add)?;

        // 2. Remove the torrent from the client (keeps the downloaded files).
        let mut remove = std::process::Command::new(&self.remote);
        remove.arg("-a").arg(source).arg("--remove");
        let _ = remove.status();
        Ok(())
    }

    fn pause_all(&self) {
        // Best effort: stop every torrent the daemon knows about. Seeding
        // resumes when the user restarts transfers manually.
        let _ = std::process::Command::new(&self.remote)
            .arg("--stop-all")
            .status();
    }
}

/// rqbit backend (single-binary BitTorrent client with a CLI download mode).
#[derive(Debug, Clone, Default)]
pub struct RqbitFetcher {
    pub program: String,
}

impl TorrentFetcher for RqbitFetcher {
    fn name(&self) -> &'static str {
        "rqbit"
    }

    fn is_available(&self) -> bool {
        runner::find_on_path(&self.program).is_some()
    }

    fn fetch(
        &self,
        artifact: &TargetArtifact,
        dest_archive: &Path,
        limits: &TorrentLimits,
    ) -> Result<()> {
        let source = torrent_source(artifact)?;
        let dir = dest_archive
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));

        let mut cmd = std::process::Command::new(&self.program);
        cmd.arg("download").arg("--out-dir").arg(dir).arg(source);
        if let Some(cap) = limits.download_cap_arg() {
            cmd.arg("--max-download-rate").arg(cap);
        }
        if let Some(cap) = limits.upload_cap_arg() {
            cmd.arg("--max-upload-rate").arg(cap);
        }
        run_client(&self.program, &mut cmd)
    }
}

/// The first available backend, preferring aria2c.
pub fn detect_fetcher() -> Option<Box<dyn TorrentFetcher>> {
    let aria = Aria2cFetcher::default();
    if aria.is_available() {
        return Some(Box::new(aria));
    }
    let transmission = TransmissionFetcher::default();
    if transmission.is_available() {
        return Some(Box::new(transmission));
    }
    let rqbit = RqbitFetcher::default();
    if rqbit.is_available() {
        return Some(Box::new(rqbit));
    }
    None
}

/// Names of all torrent clients found on PATH (for diagnostics/UI badges).
pub fn available_clients() -> Vec<&'static str> {
    let mut out = Vec::new();
    if Aria2cFetcher::default().is_available() {
        out.push("aria2c");
    }
    if TransmissionFetcher::default().is_available() {
        out.push("transmission-remote");
    }
    if RqbitFetcher::default().is_available() {
        out.push("rqbit");
    }
    out
}

/// Pick the torrent source: prefer an explicit `.torrent` URL, else magnet.
fn torrent_source(artifact: &TargetArtifact) -> Result<&str> {
    if let Some(url) = &artifact.torrent_url {
        ensure_https(url)?;
        return Ok(url);
    }
    if let Some(magnet) = &artifact.magnet_uri {
        if magnet.starts_with("magnet:?") {
            return Ok(magnet);
        }
        return Err(invalid("magnet_uri must start with 'magnet:?'"));
    }
    Err(invalid("artifact has no torrent_url or magnet_uri"))
}

fn ensure_https(url: &str) -> Result<()> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(invalid(&format!("refusing non-HTTPS URL: {url}")))
    }
}

fn invalid(message: &str) -> CoreError {
    CoreError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    ))
}

/// Run an external client command, mapping failures to typed errors.
fn run_client(program: &str, cmd: &mut std::process::Command) -> Result<()> {
    let status = cmd
        .status()
        .map_err(|e| CoreError::Io(std::io::Error::other(format!("{program}: {e}"))))?;
    if !status.success() {
        return Err(CoreError::Io(std::io::Error::other(format!(
            "{program} exited with {status}"
        ))));
    }
    Ok(())
}

/// Install a game preferring BitTorrent transport when the manifest declares
/// hints and a client is available, falling back automatically to the HTTPS
/// mirror. Either way the archive lands in staging first and goes through the
/// mandatory digest + extraction checks before the atomic swap.
pub fn install_with_transport(
    games_root: &Path,
    manifest: &crate::RepoManifest,
    game: &crate::GameEntry,
    target_key: &str,
    limits: &TorrentLimits,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<install::InstallResult> {
    install_with_transport_control(
        games_root,
        manifest,
        game,
        target_key,
        limits,
        None,
        false,
        on_progress,
    )
}

/// [`install_with_transport`] with a live cancellation handle and resume flag.
/// The HTTPS branch honours both natively (abort mid-stream, Range-resume from
/// the partial archive). External torrent clients run to completion once
/// started, but cancellation is still checked before launch so a Cancel that
/// arrives while queued never begins a new transfer.
#[allow(clippy::too_many_arguments)] // transport seam: every parameter is load-bearing
pub fn install_with_transport_control(
    games_root: &Path,
    manifest: &crate::RepoManifest,
    game: &crate::GameEntry,
    target_key: &str,
    limits: &TorrentLimits,
    control: Option<&crate::fetch::TransferControl>,
    resume: bool,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<install::InstallResult> {
    // Abort before any work when the user already cancelled/paused this job.
    crate::fetch::check_control(control)?;

    let artifact = game
        .targets
        .get(target_key)
        .ok_or_else(|| invalid(&format!("no target '{target_key}' for game '{}'", game.id)))?;

    if !artifact.has_torrent_transport() {
        return install::install_game_resuming(
            games_root,
            manifest,
            game,
            target_key,
            control,
            resume,
            on_progress,
        );
    }

    let Some(fetcher) = detect_fetcher() else {
        // No torrent client installed: transparent HTTPS mirror fallback.
        return install::install_game_resuming(
            games_root,
            manifest,
            game,
            target_key,
            control,
            resume,
            on_progress,
        );
    };

    let game_id = install::sanitize_component(&game.id)?;
    let version = install::sanitize_component(&game.version)?;
    std::fs::create_dir_all(games_root)?;
    let archive_path = games_root.join(format!(".staging-{game_id}-{version}.archive"));

    fetcher.fetch(artifact, &archive_path, limits)?;

    // Cancel may have arrived while the external client was running; never
    // start verification/extraction for an aborted transfer. A Pause keeps the
    // downloaded archive so a later resume can verify/install it directly.
    if let Some(c) = control {
        if c.is_cancelled() {
            let _ = std::fs::remove_file(&archive_path);
            return Err(crate::error::CoreError::TransferCancelled);
        }
        if c.is_paused() {
            return Err(crate::error::CoreError::TransferPaused);
        }
    }

    // Mandatory verification seam: BLAKE3/SHA-256 + zip-slip/symlink checks +
    // atomic swap happen inside install_from_archive regardless of transport.
    // Torrent transfers report no byte progress, so the verify/extract phases
    // are surfaced through the same callback to keep listeners informed.
    let result = install::install_from_archive_with_phases(
        games_root,
        manifest,
        game,
        target_key,
        &archive_path,
        |phase| {
            on_progress(DownloadProgress {
                phase,
                ..DownloadProgress::default()
            });
        },
    );
    let _ = std::fs::remove_file(&archive_path);
    result
}

/// Best-effort pause of all active transfers when `pause_on_launch` is set.
pub fn maybe_pause_for_launch(limits: &TorrentLimits) {
    if limits.pause_on_launch {
        if let Some(fetcher) = detect_fetcher() {
            fetcher.pause_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact_with_torrent() -> TargetArtifact {
        serde_json::from_str(
            r#"{
				"url": "https://mirror.example.org/game.tar.zst",
				"size": 1024,
				"blake3": "ab",
				"archive": "tar.zst",
				"exec": "bin/game",
				"args": [],
				"torrent_url": "https://mirror.example.org/game.torrent"
			}"#,
        )
        .expect("parse")
    }

    #[test]
    fn torrent_source_prefers_torrent_url_and_rejects_non_https() {
        let artifact = artifact_with_torrent();
        assert_eq!(
            torrent_source(&artifact).expect("source"),
            "https://mirror.example.org/game.torrent"
        );

        let mut magnet_only = artifact.clone();
        magnet_only.torrent_url = None;
        magnet_only.magnet_uri = Some("magnet:?xt=urn:btih:aa".to_owned());
        assert_eq!(
            torrent_source(&magnet_only).expect("source"),
            "magnet:?xt=urn:btih:aa"
        );

        let mut bad_magnet = artifact.clone();
        bad_magnet.torrent_url = None;
        bad_magnet.magnet_uri = Some("http://example.org/x".to_owned());
        assert!(torrent_source(&bad_magnet).is_err());

        let plain = TargetArtifact {
            torrent_url: None,
            magnet_uri: None,
            ..artifact_with_torrent()
        };
        assert!(!plain.has_torrent_transport());
        assert!(torrent_source(&plain).is_err());
    }

    #[test]
    fn limits_round_trip_atomically() {
        let dir = std::env::temp_dir().join("boiler-torrent-limits-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");

        // Exercise the pure serialization half of the atomic writer.
        let limits = TorrentLimits {
            max_download_kbps: Some(1024),
            max_upload_kbps: None,
            pause_on_launch: true,
            seed_ratio_stop: Some(2.0),
        };
        let json = serde_json::to_string_pretty(&limits).expect("serialize");
        let back: TorrentLimits = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, limits);

        // Defaults omit the optional caps on the wire.
        let default_json = serde_json::to_string(&TorrentLimits::default()).expect("serialize");
        assert!(!default_json.contains("max_download_kbps"));
        assert!(default_json.contains("\"pause_on_launch\":false"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_fetcher_never_panics() {
        // Availability depends on the host; the contract is only that probing
        // never fails and returns a coherent result.
        let _ = detect_fetcher();
        let _ = available_clients();
    }
}
