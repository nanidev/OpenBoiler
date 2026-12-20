use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{CoreError, Result};

const CHUNK_SIZE: usize = 64 * 1024;
const USER_AGENT: &str = concat!("boiler-core/", env!("CARGO_PKG_VERSION"));

/// Live cancellation handle for an in-flight transfer. Shared between the UI
/// thread (which flips [`TransferControl::request_cancel`]) and the blocking
/// download loop (which polls [`TransferControl::is_cancelled`] between chunk
/// reads), so Cancel/Pause aborts an active HTTP stream immediately instead of
/// waiting for it to finish. Cheap to poll: one relaxed atomic load per 64 KiB
/// chunk. Wrap in an `Arc` and keep one per game id in app state.
#[derive(Debug, Default)]
pub struct TransferControl {
    cancelled: AtomicBool,
    paused: AtomicBool,
}

impl TransferControl {
    /// Signal the active download loop to abort as soon as possible and discard
    /// the partial file (user Cancel).
    pub fn request_cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Suspend the active download loop while keeping the partial file on disk
    /// for a later resume (user Pause).
    pub fn request_pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
    }

    /// True once [`TransferControl::request_cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// True once [`TransferControl::request_pause`] has been called.
    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
}

/// True when an error represents a user-initiated transfer abort (Cancel or
/// Pause) rather than a genuine failure (network, digest, mirror exhaustion...).
/// Callers use this to skip error bookkeeping for intentional suspensions.
pub fn is_cancel_error(e: &CoreError) -> bool {
    matches!(e, CoreError::TransferCancelled | CoreError::TransferPaused)
}

fn cancelled() -> CoreError {
    CoreError::TransferCancelled
}

/// Poll a control between chunk reads; returns the abort error when the user
/// requested Cancel or Pause. Shared with the torrent transport so every code
/// path honours live cancellation identically.
pub(crate) fn check_control(control: Option<&TransferControl>) -> Result<()> {
    if let Some(c) = control {
        if c.is_cancelled() {
            return Err(cancelled());
        }
        if c.is_paused() {
            return Err(CoreError::TransferPaused);
        }
    }
    Ok(())
}

/// Outcome of one mirror attempt, kept for per-mirror error reporting so a
/// single dead link never silently hides working alternatives.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MirrorAttempt {
    /// The candidate URL that was tried.
    pub url: String,
    /// Failure reason; `None` when this attempt succeeded.
    pub error: Option<String>,
}

/// Download an artifact trying each candidate URL (primary first, then mirrors)
/// in order until one succeeds. Returns the URL that served the bytes.
///
/// A partial file from a failed attempt is removed before the next mirror is
/// tried so bytes are never mixed across servers; digest verification still
/// runs afterwards regardless of which mirror answered. When every candidate
/// fails, [`CoreError::AllMirrorsFailed`] carries each per-mirror reason.
pub fn download_artifact_with_mirrors(
    urls: &[&str],
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<String> {
    download_artifact_with_mirrors_control(urls, dest, expected_size, None, on_progress)
}

/// [`download_artifact_with_mirrors`] with a live cancellation handle. When the
/// control is cancelled the whole mirror sequence aborts immediately (before any
/// further network I/O) and returns [`CoreError::TransferCancelled`]; partial
/// bytes are never deleted by an abort so a paused transfer can resume from its
/// existing offset.
pub fn download_artifact_with_mirrors_control(
    urls: &[&str],
    dest: &Path,
    expected_size: Option<u64>,
    control: Option<&TransferControl>,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<String> {
    check_control(control)?;
    if urls.is_empty() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no artifact URLs configured (primary or mirrors)",
        )));
    }

    let mut attempts: Vec<MirrorAttempt> = Vec::with_capacity(urls.len());
    for (i, url) in urls.iter().enumerate() {
        match download_artifact_control(url, dest, expected_size, control, &mut on_progress) {
            Ok(()) => return Ok((*url).to_owned()),
            // Propagate the exact abort (Cancel vs Pause) so callers can tell an
            // intentional suspension from a mirror failure.
            Err(e) if is_cancel_error(&e) => return Err(e),
            Err(e) => {
                attempts.push(MirrorAttempt {
                    url: (*url).to_owned(),
                    error: Some(e.to_string()),
                });
                // Never mix partial bytes across servers: start each mirror fresh.
                if i + 1 < urls.len() {
                    let _ = std::fs::remove_file(dest);
                }
            }
        }
    }

    // Single-URL case keeps the original plain error for message compatibility.
    if attempts.len() == 1 {
        return Err(CoreError::Io(std::io::Error::other(
            attempts[0].error.clone().unwrap_or_default(),
        )));
    }
    Err(CoreError::AllMirrorsFailed { attempts })
}

/// Extract per-mirror failure details when a download failed because every
/// mirror was exhausted; `None` for any other error shape. Used to record
/// structured failures in the transfer queue and UI error banners.
pub fn mirror_attempts_from_error(e: &CoreError) -> Option<&[MirrorAttempt]> {
    match e {
        CoreError::AllMirrorsFailed { attempts } => Some(attempts),
        _ => None,
    }
}

/// Lifecycle phase of an install pipeline, reported through the same
/// progress callback as byte transfer so listeners can distinguish digest
/// verification and archive extraction from the download itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallPhase {
    /// Bytes are being transferred (the default for [`DownloadProgress`]).
    #[default]
    Downloading,
    /// The downloaded archive is being digest-verified (BLAKE3/SHA-256).
    Verifying,
    /// The verified archive is being extracted into staging.
    Extracting,
}

/// Progress snapshot emitted during artifact downloads and the post-download
/// verify/extract phases. `phase` defaults to [`InstallPhase::Downloading`],
/// so existing byte-progress listeners keep working unchanged.
#[derive(Debug, Clone, Copy)]
pub struct DownloadProgress {
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub phase: InstallPhase,
}

impl Default for DownloadProgress {
    fn default() -> Self {
        Self {
            bytes_done: 0,
            bytes_total: None,
            phase: InstallPhase::Downloading,
        }
    }
}

impl DownloadProgress {
    /// Completion fraction in `0.0..=1.0`, or `None` when total size is unknown.
    pub fn fraction(&self) -> Option<f64> {
        match self.bytes_total {
            Some(total) if total > 0 => Some(self.bytes_done as f64 / total as f64),
            _ => None,
        }
    }
}

/// Reject any URL that is not HTTPS (catalogs and artifacts must be secure).
fn ensure_https(url: &str) -> Result<()> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("refusing non-HTTPS URL: {url}"),
        )))
    }
}

/// Fetch a manifest document over HTTPS and return the raw body.
pub fn fetch_manifest_text(url: &str) -> Result<String> {
    ensure_https(url)?;
    let mut resp = ureq::get(url).header("User-Agent", USER_AGENT).call()?;
    resp.body_mut().read_to_string().map_err(CoreError::from)
}

/// Download `url` into `dest`, resuming from an existing partial file when the
/// server supports range requests. Reports progress via `on_progress`.
///
/// Resume semantics: if `dest` already exists, a `Range: bytes=<len>-` request
/// is attempted. A `206` response appends; any other status restarts from zero.
pub fn download_artifact(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<()> {
    download_artifact_control(url, dest, expected_size, None, on_progress)
}

/// [`download_artifact`] with a live cancellation handle. The chunk-read loop
/// polls the control between reads and aborts with
/// [`CoreError::TransferCancelled`] as soon as Cancel is requested; the partial
/// file stays on disk so a later resume can continue via HTTP Range requests.
pub fn download_artifact_control(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    control: Option<&TransferControl>,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<()> {
    check_control(control)?;
    ensure_https(url)?;
    let existing_len = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);

    // Return all statuses so 206/416 can be handled explicitly.
    let mut req = ureq::get(url)
        .header("User-Agent", USER_AGENT)
        .config()
        .http_status_as_error(false)
        .build();
    if existing_len > 0 {
        req = req.header("Range", format!("bytes={existing_len}-"));
    }

    let resp = req.call()?;
    let status = resp.status().as_u16();

    if status == 416 && existing_len > 0 {
        // Range beyond end of file: existing download is already complete.
        on_progress(DownloadProgress {
            bytes_done: existing_len,
            bytes_total: expected_size.or(Some(existing_len)),
            phase: InstallPhase::Downloading,
        });
        return Ok(());
    }
    if !(200..300).contains(&status) {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("GET {url}: unexpected HTTP status {status}"),
        )));
    }

    let resumed = status == 206;
    let headers = resp.headers();
    let total: Option<u64> = if resumed {
        // Content-Range: bytes start-end/total
        headers
            .get("Content-Range")
            .and_then(|v| v.to_str().ok())
            .and_then(|r| r.rsplit('/').next())
            .and_then(|t| t.parse::<u64>().ok())
            .or(expected_size)
    } else {
        headers
            .get("Content-Length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .or(expected_size)
    };

    let mut file = if resumed && existing_len > 0 {
        std::fs::OpenOptions::new().append(true).open(dest)?
    } else {
        std::fs::File::create(dest)?
    };

    let mut done: u64 = if resumed { existing_len } else { 0 };
    on_progress(DownloadProgress {
        bytes_done: done,
        bytes_total: total,
        phase: InstallPhase::Downloading,
    });

    let mut reader = resp.into_body().into_reader();
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        // Live cancellation/pause: abort between chunk reads, keeping the partial
        // file intact so Resume can continue from this exact offset.
        check_control(control)?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        on_progress(DownloadProgress {
            bytes_done: done,
            bytes_total: total,
            phase: InstallPhase::Downloading,
        });
    }
    file.flush()?;

    if let Some(expected) = expected_size {
        if done != expected {
            return Err(CoreError::Io(std::io::Error::other(format!(
                "download size mismatch for {url}: expected {expected} bytes, got {done}"
            ))));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_https_urls_are_rejected_before_any_network_io() {
        for url in [
            "http://example.org/manifest.json",
            "ftp://example.org/game.zip",
            "/local/path/game.zip",
            "",
        ] {
            assert!(
                matches!(ensure_https(url), Err(CoreError::Io(_))),
                "should reject: {url}"
            );
        }
        assert!(ensure_https("https://example.org/manifest.json").is_ok());
    }

    #[test]
    fn pre_cancelled_control_aborts_without_network_io() {
        let control = TransferControl::default();
        assert!(!control.is_cancelled());
        control.request_cancel();
        assert!(control.is_cancelled());

        // A cancelled control must abort before any request is issued: even a
        // syntactically-valid HTTPS URL that would fail/hang on the network
        // still returns TransferCancelled immediately.
        let dest = std::env::temp_dir().join("boiler-fetch-cancel-test.bin");
        let err = download_artifact_control(
            "https://invalid.invalid/game.zip",
            &dest,
            None,
            Some(&control),
            |_| {},
        )
        .expect_err("cancelled control must abort");
        assert!(
            is_cancel_error(&err),
            "expected TransferCancelled, got: {err}"
        );

        let err = download_artifact_with_mirrors_control(
            &[
                "https://invalid.invalid/a.zip",
                "https://invalid.invalid/b.zip",
            ],
            &dest,
            None,
            Some(&control),
            |_| {},
        )
        .expect_err("cancelled control must abort mirror sequence");
        assert!(is_cancel_error(&err));

        // Genuine failures are never misclassified as cancellations.
        assert!(!is_cancel_error(&CoreError::SignatureInvalid));
    }

    #[test]
    fn progress_fraction_computes() {
        let p = DownloadProgress {
            bytes_done: 50,
            bytes_total: Some(200),
            ..DownloadProgress::default()
        };
        assert!((p.fraction().unwrap() - 0.25).abs() < f64::EPSILON);

        let unknown = DownloadProgress {
            bytes_done: 50,
            bytes_total: None,
            ..DownloadProgress::default()
        };
        assert!(unknown.fraction().is_none());

        let zero_total = DownloadProgress {
            bytes_done: 0,
            bytes_total: Some(0),
            ..DownloadProgress::default()
        };
        assert!(zero_total.fraction().is_none());
    }
}
