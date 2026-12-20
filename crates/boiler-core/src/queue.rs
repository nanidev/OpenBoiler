//! Persistent download/transfer queue: job state machine (queued → active →
//! done/error/cancelled), transport mode tracking (HTTPS mirror vs torrent),
//! speed/ETA estimation, and atomic persistence so the Downloads view survives
//! restarts. The queue records *state*; actual fetching happens through the
//! shared install/torrent verification seam.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Filename of the persistent queue under the games root.
pub const QUEUE_FILE: &str = ".transfer-queue.json";

/// Process-wide lock serializing every `queue.json` read-modify-write cycle.
/// Concurrent installs each run their own worker thread that loads, mutates and
/// re-saves the whole document; without this lock two workers can interleave
/// load→save and silently clobber each other's job entries (the "downloads
/// vanish from Downloads / Transfers" bug). Every public mutator holds this
/// guard across its full load+save, so 3–4 parallel transfers never lose rows.
fn queue_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Acquire the queue lock, recovering from a poisoned mutex (a panic in one
/// transfer must never wedge the whole Downloads view).
fn lock_queue() -> std::sync::MutexGuard<'static, ()> {
    queue_lock().lock().unwrap_or_else(|e| e.into_inner())
}

/// Monotonic counter folded into temp filenames so concurrent saves from
/// different processes/threads never share a `.tmp` staging name.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Sliding-window download-rate estimator with EMA smoothing.
///
/// Samples `(instant, cumulative_bytes_done)` pairs and derives speed from
/// `delta_bytes / delta_seconds` over a ~1s window — never by dividing a single
/// chunk's bytes by the total elapsed time (the classic "ETA 9662h" bug). The
/// window rate is then exponentially smoothed so the displayed number stays
/// stable while remaining responsive to real speed changes.
#[derive(Debug)]
pub struct SpeedEstimator {
    /// Samples inside the sliding window: `(elapsed, cumulative_bytes)`.
    samples: VecDeque<(f64, u64)>,
    started: Instant,
    smoothed_bps: f64,
}

impl Default for SpeedEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeedEstimator {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            started: Instant::now(),
            smoothed_bps: 0.0,
        }
    }

    /// Fold one progress sample in and return the current smoothed rate in
    /// bytes/second (0 while warming up — callers should render `--`).
    pub fn sample(&mut self, done_bytes: u64) -> f64 {
        let elapsed = self.started.elapsed().as_secs_f64();
        self.samples.push_back((elapsed, done_bytes));
        // Keep only the last ~1s of samples (plus one anchor for the delta).
        while self.samples.len() > 2 && elapsed - self.samples.front().unwrap().0 > 1.0 {
            self.samples.pop_front();
        }

        let instant = if let Some(&(t0, b0)) = self.samples.front() {
            let dt = elapsed - t0;
            let db = done_bytes.saturating_sub(b0);
            if dt > 0.0 && db > 0 {
                db as f64 / dt
            } else {
                0.0
            }
        } else {
            0.0
        };

        // EMA smoothing keeps the readout stable without heavy lag.
        self.smoothed_bps = if self.smoothed_bps <= 0.0 || instant <= 0.0 {
            instant.max(self.smoothed_bps)
        } else {
            self.smoothed_bps * 0.6 + instant * 0.4
        };
        self.smoothed_bps
    }

    /// Current smoothed rate in bytes/second (0 while warming up).
    pub fn rate(&self) -> f64 {
        self.smoothed_bps
    }

    /// Estimated seconds remaining for `remaining_bytes` at the current rate,
    /// or `None` while the estimator is still warming up.
    pub fn eta_seconds(&self, remaining_bytes: u64) -> Option<f64> {
        if self.smoothed_bps > 0.0 {
            Some(remaining_bytes as f64 / self.smoothed_bps)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Active,
    Paused,
    Done,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportMode {
    /// Direct HTTPS mirror download.
    Https,
    /// BitTorrent client (aria2c / transmission-remote / rqbit).
    Torrent,
}

/// One transfer job in the queue.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferJob {
    pub game_id: String,
    pub source_id: String,
    pub state: JobState,
    pub transport: TransportMode,
    /// Total bytes to fetch (manifest-declared size when known).
    pub total_bytes: u64,
    /// Bytes fetched so far.
    pub done_bytes: u64,
    /// Instantaneous/average speed in bytes per second (0 when unknown).
    pub bytes_per_sec: f64,
    /// Last progress update (unix seconds); used for stale-job detection.
    pub updated_unix: u64,
    /// Digest verification state after download completes.
    pub digest_verified: bool,
    /// Error message when `state == Error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Per-mirror failure reasons recorded for failed/aborted transfers so a
    /// single dead link never silently hides working alternatives. Empty for
    /// jobs that never hit the multi-mirror path; absent in older queue files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror_errors: Vec<MirrorError>,
}

/// One failed mirror attempt recorded on a transfer job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MirrorError {
    /// The candidate URL that was tried (primary first, then mirrors).
    pub url: String,
    /// Why this mirror failed (HTTP status, digest mismatch, network error...).
    pub reason: String,
}

impl TransferJob {
    /// True when the job ended in a retryable terminal state (error/cancelled)
    /// and can be re-queued with a Retry action.
    pub fn is_retryable(&self) -> bool {
        matches!(self.state, JobState::Error | JobState::Cancelled)
    }
}

impl TransferJob {
    /// Estimated seconds remaining, or `None` when speed/size is unknown.
    pub fn eta_seconds(&self) -> Option<u64> {
        if self.bytes_per_sec <= 0.0 || self.total_bytes == 0 {
            return None;
        }
        let remaining = self.total_bytes.saturating_sub(self.done_bytes);
        Some((remaining as f64 / self.bytes_per_sec) as u64)
    }

    /// Completion fraction in `0.0..=1.0`.
    pub fn fraction(&self) -> Option<f64> {
        if self.total_bytes == 0 {
            None
        } else {
            Some((self.done_bytes as f64 / self.total_bytes as f64).min(1.0))
        }
    }

    /// Fold a progress sample into the job, updating speed via EWMA.
    ///
    /// `elapsed_secs` must be the duration of the *window since the previous
    /// sample* — never the total session elapsed time. Dividing one chunk's
    /// delta bytes by total elapsed seconds underestimates speed wildly (the
    /// "ETA 9662h" bug); prefer [`TransferJob::record_rate`] with a rate from
    /// [`SpeedEstimator`], which owns correct windowing.
    pub fn record_progress(&mut self, done_bytes: u64, elapsed_secs: f64) {
        let delta = done_bytes.saturating_sub(self.done_bytes);
        if elapsed_secs > 0.0 && delta > 0 {
            let instant = delta as f64 / elapsed_secs;
            // Exponential moving average keeps the display stable.
            self.bytes_per_sec = if self.bytes_per_sec <= 0.0 {
                instant
            } else {
                self.bytes_per_sec * 0.7 + instant * 0.3
            };
        }
        self.done_bytes = done_bytes;
        self.updated_unix = now_unix();
    }

    /// Fold a progress sample with an externally smoothed rate (bytes/second)
    /// from [`SpeedEstimator`]. The estimator already owns correct sliding-window
    /// math, so the job simply adopts the smoothed value.
    pub fn record_rate(&mut self, done_bytes: u64, rate_bps: f64) {
        if rate_bps.is_finite() && rate_bps > 0.0 {
            self.bytes_per_sec = rate_bps;
        }
        self.done_bytes = done_bytes;
        self.updated_unix = now_unix();
    }
}

/// True when a partial staging archive (`.part`-style file) exists on disk for
/// `game_id`, matching the install pipeline's `.staging-<game_id>-<version>.archive`
/// layout. Used to decide whether a stale job can resume from its byte offset.
pub fn partial_archive_present(games_root: &Path, game_id: &str) -> bool {
    let Ok(safe) = crate::install::sanitize_component(game_id) else {
        return false;
    };
    let prefix = format!(".staging-{safe}-");
    let Ok(entries) = std::fs::read_dir(games_root) else {
        return false;
    };
    entries.filter_map(|e| e.ok()).any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.starts_with(&prefix) && name.ends_with(".archive")
    })
}

/// Normalize jobs left in a live state (`active`/`queued`) by a previous
/// closed/crashed session into `paused`, so the Downloads view shows a working
/// Resume button instead of a frozen transfer. A job whose partial staging file
/// still exists on disk keeps its byte offset; one with no partial file resets
/// to 0 bytes and a cold speed estimate. Returns how many jobs were normalized.
pub fn normalize_stale_jobs(queue: &mut TransferQueue, games_root: &Path) -> usize {
    let mut changed = 0;
    for job in queue.jobs.values_mut() {
        if !matches!(job.state, JobState::Active | JobState::Queued) {
            continue;
        }
        let partial_present = partial_archive_present(games_root, &job.game_id);
        if !partial_present {
            job.done_bytes = 0;
            job.bytes_per_sec = 0.0;
        }
        job.state = JobState::Paused;
        job.updated_unix = now_unix();
        changed += 1;
    }
    changed
}

/// Load the queue and normalize stale live jobs from a previous session in one
/// step (persisting when anything changed). Use this at app startup instead of
/// [`load_queue`] so crashed transfers never render as frozen `active`.
pub fn load_queue_normalized(games_root: &Path) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    if normalize_stale_jobs(&mut queue, games_root) > 0 {
        save_queue(games_root, &queue)?;
    }
    Ok(queue)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The persistent queue document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TransferQueue {
    #[serde(default)]
    pub jobs: BTreeMap<String, TransferJob>,
}

fn queue_path(games_root: &Path) -> PathBuf {
    games_root.join(QUEUE_FILE)
}

/// Load the persistent queue (empty when absent or unreadable). Reads are safe
/// without the lock: [`save_queue`] publishes via atomic rename, so a reader
/// always sees either the complete old or the complete new document.
pub fn load_queue(games_root: &Path) -> Result<TransferQueue> {
    let path = queue_path(games_root);
    if !path.exists() {
        return Ok(TransferQueue::default());
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(serde_json::from_str(&text).unwrap_or_default()),
        Err(_) => Ok(TransferQueue::default()),
    }
}

/// Persist the queue atomically (unique tmp + rename, UTF-8 no BOM). The temp
/// name carries pid + a monotonic counter so concurrent writers never collide
/// on the staging file even if they somehow bypass [`queue_lock`].
pub fn save_queue(games_root: &Path, queue: &TransferQueue) -> Result<()> {
    std::fs::create_dir_all(games_root)?;
    let path = queue_path(games_root);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| QUEUE_FILE.to_owned()),
        std::process::id(),
        seq
    );
    let tmp = games_root.join(tmp_name);
    std::fs::write(&tmp, serde_json::to_vec_pretty(queue)?)?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        // Best-effort cleanup so a failed rename never leaves stray .tmp files.
        let _ = std::fs::remove_file(&tmp);
        return Err(crate::error::CoreError::Io(e));
    }
    Ok(())
}

/// Enqueue (or refresh) a job. Returns the updated queue.
pub fn enqueue(
    games_root: &Path,
    game_id: &str,
    source_id: &str,
    transport: TransportMode,
    total_bytes: u64,
) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    let job = TransferJob {
        game_id: game_id.to_owned(),
        source_id: source_id.to_owned(),
        state: JobState::Queued,
        transport,
        total_bytes,
        done_bytes: 0,
        bytes_per_sec: 0.0,
        updated_unix: now_unix(),
        digest_verified: false,
        error: None,
        mirror_errors: Vec::new(),
    };
    queue.jobs.insert(game_id.to_owned(), job);
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Mark a queued job active.
pub fn mark_active(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        if job.state == JobState::Queued || job.state == JobState::Paused {
            job.state = JobState::Active;
        }
    })
}

/// Record progress for an active job.
pub fn record_progress(
    games_root: &Path,
    game_id: &str,
    done_bytes: u64,
    elapsed_secs: f64,
) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    if let Some(job) = queue.jobs.get_mut(game_id) {
        job.record_progress(done_bytes, elapsed_secs);
    }
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Record progress for an active job using an externally smoothed rate from
/// [`SpeedEstimator`] (bytes/second). Preferred over [`record_progress`]: the
/// estimator owns correct sliding-window math, so speeds and ETAs stay honest.
pub fn record_rate(
    games_root: &Path,
    game_id: &str,
    done_bytes: u64,
    rate_bps: f64,
) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    if let Some(job) = queue.jobs.get_mut(game_id) {
        job.record_rate(done_bytes, rate_bps);
    }
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Mark a job done + digest-verified.
pub fn mark_done(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        job.state = JobState::Done;
        job.digest_verified = true;
    })
}

/// Mark a job failed with an error message.
pub fn mark_error(games_root: &Path, game_id: &str, message: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        job.state = JobState::Error;
        job.error = Some(message.to_owned());
    })
}

/// Mark a job failed, recording per-mirror failure reasons so the Downloads
/// view can show exactly which URLs were tried and why each one failed.
pub fn mark_error_with_mirrors(
    games_root: &Path,
    game_id: &str,
    message: &str,
    mirror_errors: Vec<MirrorError>,
) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    if let Some(job) = queue.jobs.get_mut(game_id) {
        job.state = JobState::Error;
        job.error = Some(message.to_owned());
        job.mirror_errors = mirror_errors;
        job.updated_unix = now_unix();
    }
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Re-queue a failed or cancelled job for another attempt (Retry action).
/// Resets progress and clears the previous error/mirror reasons. Returns an
/// error when no matching retryable job exists.
pub fn retry_job(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    match queue.jobs.get_mut(game_id) {
        Some(job) if job.is_retryable() => {
            job.state = JobState::Queued;
            job.done_bytes = 0;
            job.bytes_per_sec = 0.0;
            job.digest_verified = false;
            job.error = None;
            job.mirror_errors.clear();
            job.updated_unix = now_unix();
        }
        Some(_) => {
            return Err(crate::error::CoreError::NotFound(format!(
                "job '{game_id}' is not in a retryable state"
            )))
        }
        None => {
            return Err(crate::error::CoreError::NotFound(format!(
                "no transfer job for game '{game_id}'"
            )))
        }
    }
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Record an aborted/cancelled transfer with its reason (user abort or install
/// failure after download), keeping it visible in Downloads with Retry.
pub fn mark_cancelled(games_root: &Path, game_id: &str, reason: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        job.state = JobState::Cancelled;
        job.error = Some(reason.to_owned());
    })
}

/// Pause an active/queued job.
pub fn pause_job(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        if matches!(job.state, JobState::Active | JobState::Queued) {
            job.state = JobState::Paused;
        }
    })
}

/// Resume a paused/queued job.
pub fn resume_job(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        if matches!(job.state, JobState::Paused | JobState::Queued) {
            job.state = JobState::Active;
        }
    })
}

/// Cancel a job (terminal state).
pub fn cancel_job(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    transition(games_root, game_id, |job| {
        if !matches!(job.state, JobState::Done | JobState::Cancelled) {
            job.state = JobState::Cancelled;
        }
    })
}

/// Remove a finished/cancelled/errored job from the queue.
pub fn remove_job(games_root: &Path, game_id: &str) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    queue.jobs.remove(game_id);
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Drop all jobs in terminal states (done/error/cancelled).
pub fn clear_finished(games_root: &Path) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    queue.jobs.retain(|_, job| {
        !matches!(
            job.state,
            JobState::Done | JobState::Error | JobState::Cancelled
        )
    });
    save_queue(games_root, &queue)?;
    Ok(queue)
}

fn transition(
    games_root: &Path,
    game_id: &str,
    f: impl FnOnce(&mut TransferJob),
) -> Result<TransferQueue> {
    let _guard = lock_queue();
    let mut queue = load_queue(games_root)?;
    if let Some(job) = queue.jobs.get_mut(game_id) {
        f(job);
        job.updated_unix = now_unix();
    }
    save_queue(games_root, &queue)?;
    Ok(queue)
}

/// Counts for the header badge: (active, queued, done).
pub fn status_counts(queue: &TransferQueue) -> (usize, usize, usize) {
    let mut active = 0;
    let mut queued = 0;
    let mut done = 0;
    for job in queue.jobs.values() {
        match job.state {
            JobState::Active => active += 1,
            JobState::Queued | JobState::Paused => queued += 1,
            JobState::Done => done += 1,
            _ => {}
        }
    }
    (active, queued, done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("boiler-queue-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn queue_round_trips_and_transitions() {
        let root = temp_root("roundtrip");
        enqueue(&root, "game-a", "src", TransportMode::Https, 1000).unwrap();
        mark_active(&root, "game-a").unwrap();

        let mut q = load_queue(&root).unwrap();
        assert_eq!(q.jobs["game-a"].state, JobState::Active);
        q.jobs.get_mut("game-a").unwrap().record_progress(500, 2.0);
        save_queue(&root, &q).unwrap();

        let q = load_queue(&root).unwrap();
        assert_eq!(q.jobs["game-a"].done_bytes, 500);
        assert!(q.jobs["game-a"].bytes_per_sec > 0.0);
        assert_eq!(q.jobs["game-a"].eta_seconds(), Some(2));

        mark_done(&root, "game-a").unwrap();
        let q = load_queue(&root).unwrap();
        assert_eq!(q.jobs["game-a"].state, JobState::Done);
        assert!(q.jobs["game-a"].digest_verified);

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn pause_resume_cancel_and_counts() {
        let root = temp_root("controls");
        enqueue(&root, "g1", "src", TransportMode::Torrent, 0).unwrap();
        enqueue(&root, "g2", "src", TransportMode::Https, 0).unwrap();
        mark_active(&root, "g1").unwrap();

        pause_job(&root, "g1").unwrap();
        let q = load_queue(&root).unwrap();
        assert_eq!(q.jobs["g1"].state, JobState::Paused);

        resume_job(&root, "g1").unwrap();
        cancel_job(&root, "g2").unwrap();
        mark_done(&root, "g1").unwrap();

        let q = load_queue(&root).unwrap();
        let (active, queued, done) = status_counts(&q);
        assert_eq!((active, queued, done), (0, 0, 1));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn speed_estimator_uses_window_deltas_not_total_elapsed() {
        let mut est = SpeedEstimator::new();
        // Warm-up: first sample has no window yet, rate stays 0 (UI shows "--").
        assert_eq!(est.sample(1024), 0.0);
        assert!(est.eta_seconds(50_000).is_none());

        // Simulate a fast transfer: sleep briefly, then push more bytes. The
        // rate must reflect delta_bytes / window_seconds, NOT total elapsed.
        std::thread::sleep(std::time::Duration::from_millis(120));
        let rate = est.sample(1024 + 1_024_000);
        assert!(rate > 0.0, "rate must be positive after a real window");

        // ETA is strictly remaining / smoothed speed.
        let eta = est.eta_seconds(1_000_000).expect("eta while warm");
        assert!((eta - 1_000_000.0 / rate).abs() < 1e-6);

        // A stalled transfer (no new bytes) must not inflate the estimate.
        std::thread::sleep(std::time::Duration::from_millis(50));
        let stalled = est.sample(1024 + 1_024_000);
        assert!(stalled <= rate * 1.0001, "stall must not increase speed");
    }

    #[test]
    fn record_rate_folds_smoothed_speed_into_job() {
        let root = temp_root("rate");
        enqueue(&root, "g", "src", TransportMode::Https, 2_000).unwrap();
        mark_active(&root, "g").unwrap();

        // 1 MB/s smoothed rate over a 2 KB job => ETA ~0.002s => Some(0).
        let q = record_rate(&root, "g", 1_000, 1_048_576.0).unwrap();
        let job = &q.jobs["g"];
        assert_eq!(job.done_bytes, 1_000);
        assert!((job.bytes_per_sec - 1_048_576.0).abs() < 1e-6);
        assert_eq!(job.eta_seconds(), Some(0));

        // Non-finite / zero rates never poison the stored speed.
        let mut job2 = q.jobs["g"].clone();
        job2.record_rate(1_500, f64::NAN);
        assert!(job2.bytes_per_sec.is_finite());
        assert_eq!(job2.done_bytes, 1_500);

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn stale_active_jobs_normalize_to_paused_on_load() {
        let root = temp_root("stale");
        enqueue(&root, "crashed", "src", TransportMode::Https, 5_000).unwrap();
        mark_active(&root, "crashed").unwrap();
        record_rate(&root, "crashed", 2_500, 1024.0).unwrap();

        // No partial file on disk: offset resets to 0 and speed goes cold.
        let q = load_queue_normalized(&root).unwrap();
        assert_eq!(q.jobs["crashed"].state, JobState::Paused);
        assert_eq!(q.jobs["crashed"].done_bytes, 0);
        assert_eq!(q.jobs["crashed"].bytes_per_sec, 0.0);

        // With a partial staging file present the byte offset is preserved so
        // Resume continues from exactly where the crash happened.
        enqueue(&root, "partial", "src", TransportMode::Https, 5_000).unwrap();
        mark_active(&root, "partial").unwrap();
        record_rate(&root, "partial", 3_000, 2048.0).unwrap();
        let staging = root.join(".staging-partial-1.0.0.archive");
        std::fs::write(&staging, [0u8; 3_000]).unwrap();

        let q = load_queue_normalized(&root).unwrap();
        assert_eq!(q.jobs["partial"].state, JobState::Paused);
        assert_eq!(q.jobs["partial"].done_bytes, 3_000);
        std::fs::remove_file(&staging).ok();

        // Terminal states are never touched.
        enqueue(&root, "finished", "src", TransportMode::Https, 0).unwrap();
        mark_done(&root, "finished").unwrap();
        let q = load_queue_normalized(&root).unwrap();
        assert_eq!(q.jobs["finished"].state, JobState::Done);

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn clear_finished_keeps_live_jobs() {
        let root = temp_root("clear");
        enqueue(&root, "live", "src", TransportMode::Https, 0).unwrap();
        enqueue(&root, "finished", "src", TransportMode::Https, 0).unwrap();
        mark_done(&root, "finished").unwrap();

        let q = clear_finished(&root).unwrap();
        assert!(q.jobs.contains_key("live"));
        assert!(!q.jobs.contains_key("finished"));

        std::fs::remove_dir_all(&root).ok();
    }
}
