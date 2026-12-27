// Download/install transfer commands: live cancellation registry, progress
// events, and the persistent queue surface (Downloads view). Extracted from
// `main.rs` so the Tauri shell stays a thin adapter.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use boiler_core::error::CoreError;
use boiler_core::fetch;
use boiler_core::install::{self, InstallRecord};
use boiler_core::{host_target, queue};
use serde::Serialize;
use tauri::Emitter;

use crate::feed_commands::fetch_verified;

/// Progress payload emitted on the `boiler://download-progress` event
/// (mirrored on the legacy `ogl://download-progress` alias for compatibility).
#[derive(Clone, Serialize)]
struct ProgressEvent {
    game_id: String,
    bytes_done: u64,
    bytes_total: Option<u64>,
    /// "downloading" | "verifying" | "extracting" | "done"
    phase: String,
}

/// Map a core install phase onto the wire-level event phase string.
fn phase_str(phase: boiler_core::fetch::InstallPhase) -> &'static str {
    match phase {
        boiler_core::fetch::InstallPhase::Downloading => "downloading",
        boiler_core::fetch::InstallPhase::Verifying => "verifying",
        boiler_core::fetch::InstallPhase::Extracting => "extracting",
    }
}

/// Emit a progress event on both the canonical and legacy (OGL-era) channels.
fn emit_progress(app: &tauri::AppHandle, event: ProgressEvent) {
    let _ = app.emit("boiler://download-progress", &event);
    let _ = app.emit("ogl://download-progress", &event);
}

/// Per-game live cancellation handles for in-flight transfers. The UI thread
/// flips a handle when Pause/Cancel is clicked; the blocking install loop polls
/// it between chunk reads, so an active HTTP stream aborts immediately instead
/// of running to completion behind a "paused" badge.
#[derive(Default)]
pub(crate) struct TransferRegistry(Arc<Mutex<HashMap<String, Arc<fetch::TransferControl>>>>);

impl TransferRegistry {
    /// Atomically claim the game id for a new worker: returns `None` when an
    /// active transfer already owns it, so callers can reject duplicate
    /// concurrent downloads instead of spawning a parallel stream on top of
    /// the live one (e.g. Resume clicked while the previous worker still runs).
    fn insert_if_absent(&self, game_id: &str) -> Option<Arc<fetch::TransferControl>> {
        let mut map = self.0.lock().expect("transfer registry");
        match map.entry(game_id.to_owned()) {
            std::collections::hash_map::Entry::Occupied(_) => None,
            std::collections::hash_map::Entry::Vacant(v) => Some(
                v.insert(Arc::new(fetch::TransferControl::default()))
                    .clone(),
            ),
        }
    }

    fn get(&self, game_id: &str) -> Option<Arc<fetch::TransferControl>> {
        self.0
            .lock()
            .expect("transfer registry")
            .get(game_id)
            .cloned()
    }

    fn remove(&self, game_id: &str) -> Option<Arc<fetch::TransferControl>> {
        self.0.lock().expect("transfer registry").remove(game_id)
    }

    /// Clone a handle to the same underlying map so blocking tasks can outlive
    /// the command invocation that created them (`tauri::State` only borrows).
    fn clone_handle(&self) -> TransferRegistry {
        TransferRegistry(self.0.clone())
    }

    /// Ids of every transfer with a live worker in this process. The registry —
    /// not the persisted queue file — is the source of truth for "is this job
    /// actually running right now".
    fn live_ids(&self) -> HashSet<String> {
        self.0
            .lock()
            .expect("transfer registry")
            .keys()
            .cloned()
            .collect()
    }
}

/// Snapshot the persisted queue for the UI, overlaying the live worker set so a
/// job with a running transfer always reports `active` even if an earlier code
/// path (or a crashed session's normalization) left it `paused` on disk. This
/// is deliberately NOT `load_queue_normalized`: stale-job recovery belongs to
/// app startup, while these commands run continuously against live workers.
fn current_jobs(registry: &TransferRegistry) -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    let mut jobs: Vec<queue::TransferJob> = queue::load_queue(&root)
        .map_err(|e| e.to_string())?
        .jobs
        .into_values()
        .collect();
    let live = registry.live_ids();
    for job in &mut jobs {
        // Only repair stale live states (paused/queued) that a crashed-session
        // normalization or an interrupted worker left behind; terminal states
        // written by the user (cancelled) or the worker (done/error) always win.
        if live.contains(&job.game_id)
            && matches!(job.state, queue::JobState::Paused | queue::JobState::Queued)
        {
            job.state = queue::JobState::Active;
        }
    }
    Ok(jobs)
}

/// Install a game on a worker thread, emitting progress events to the UI.
/// The transfer is tracked in the persistent queue (Downloads view) and uses
/// torrent transport when hints exist and a client is available (HTTPS fallback).
#[tauri::command]
pub(crate) async fn install_game(
    app: tauri::AppHandle,
    state: tauri::State<'_, TransferRegistry>,
    source_id: String,
    game_id: String,
    // Optional explicit target key for runner-fallback installs (e.g. a
    // verified `windows-x86_64` build installed on Linux via Wine/Proton).
    // `None` resolves the native host target as before.
    target: Option<String>,
) -> Result<InstallRecord, String> {
    // Live cancellation handle shared with queue_pause/queue_cancel. Claiming
    // the id atomically rejects a second install for the same game while its
    // worker is still running; other games may download concurrently.
    let Some(control) = state.insert_if_absent(&game_id) else {
        return Err(format!("a transfer for '{game_id}' is already running"));
    };
    // The worker closure owns `game_id`; keep a key clone for registry cleanup.
    let registry_key = game_id.clone();

    // Track this transfer in the persistent queue *before* any I/O so every
    // Catalog install shows up immediately in Downloads / Transfers (with live
    // speed/ETA and Pause/Cancel), not just in the mini drawer. The row is
    // refreshed with real size/transport once the manifest resolves, or removed
    // if the install fails before a download can start. All queue.json writes
    // are serialized process-wide inside boiler_core::queue.
    let root = crate::effective_games_root();
    let _ = queue::enqueue(&root, &game_id, &source_id, queue::TransportMode::Https, 0);
    let _ = queue::mark_active(&root, &game_id);

    let result = tauri::async_runtime::spawn_blocking(move || -> Result<InstallRecord, String> {
        // Early-failure helper: drop the placeholder row so a manifest error
        // never leaves a phantom "active" transfer behind.
        let fail_early = |msg: String| -> String {
            let _ = queue::remove_job(&root, &game_id);
            msg
        };

        let (manifest, _source) =
            fetch_verified(&source_id).map_err(|e| fail_early(e.to_string()))?;
        let game = manifest
            .games
            .iter()
            .find(|g| g.id == game_id)
            .cloned()
            .ok_or_else(|| {
                fail_early(format!("game '{game_id}' not found in verified manifest"))
            })?;

        // Runner-fallback installs pass an explicit target key; everything else
        // resolves the native host target. The verified-artifact guard below
        // applies to whichever target is chosen.
        let target = match target {
            Some(t) if !t.trim().is_empty() => t,
            _ => host_target(),
        };
        if !game.targets.contains_key(&target) {
            return Err(fail_early(format!(
                "no target '{target}' for game '{game_id}'"
            )));
        }
        // Hard guard: never enqueue an in-app download/digest check for a
        // target that was never confirmed against a real artifact (empty or
        // missing BLAKE3, availability != "verified"). The UI renders these as
        // external "Get Installer" links; this is defense in depth so a stale
        // renderer can never trigger `BLAKE3 digest mismatch: expected , got …`.
        if let Some(t) = game.targets.get(&target) {
            if !boiler_core::artifact_is_verified(t) {
                return Err(fail_early(format!(
                    "'{game_id}' has no digest-verified artifact for '{target}' — \
					 use the official download page instead of in-app install"
                )));
            }
        }

        // Refresh the placeholder row with the real artifact size and transport.
        let transport = if game
            .targets
            .get(&target)
            .map(|t| t.has_torrent_transport())
            .unwrap_or(false)
        {
            queue::TransportMode::Torrent
        } else {
            queue::TransportMode::Https
        };
        let total_bytes = game.targets.get(&target).map(|t| t.size).unwrap_or(0);
        let _ = queue::enqueue(&root, &game_id, &source_id, transport, total_bytes);
        let _ = queue::mark_active(&root, &game_id);

        let emit_game = game_id.clone();
        // Sliding-window speed estimator: rate comes from delta bytes over a
        // ~1s window (EMA-smoothed), never chunk-delta / total-elapsed.
        let mut speed = queue::SpeedEstimator::new();
        let result = boiler_core::torrent::install_with_transport_control(
            &root,
            &manifest,
            &game,
            &target,
            &boiler_core::torrent::load_limits(),
            Some(&control),
            false,
            |p| {
                if p.phase == fetch::InstallPhase::Downloading {
                    let rate = speed.sample(p.bytes_done);
                    let _ = queue::record_rate(&root, &game_id, p.bytes_done, rate);
                }
                emit_progress(
                    &app,
                    ProgressEvent {
                        game_id: emit_game.clone(),
                        bytes_done: p.bytes_done,
                        bytes_total: p.bytes_total,
                        phase: phase_str(p.phase).into(),
                    },
                );
            },
        );

        match &result {
            Ok(_) => {
                let _ = queue::mark_done(&root, &game_id);
                emit_progress(
                    &app,
                    ProgressEvent {
                        game_id: game_id.clone(),
                        bytes_done: 0,
                        bytes_total: None,
                        phase: "done".into(),
                    },
                );
            }
            Err(e) => {
                // A user Cancel/Pause is not a failure: the queue row already
                // carries the right state (cancelled/paused) and partial bytes.
                if matches!(e, CoreError::TransferCancelled) {
                    let _ = queue::mark_cancelled(&root, &game_id, "transfer cancelled");
                    // The worker has aborted, so it is now safe to free the disk:
                    // `queue_cancel` deliberately skips this while we still write.
                    let _ = install::remove_partial_archive(&root, &game_id);
                } else if fetch::is_cancel_error(e) {
                    // TransferPaused: `queue_pause` owns the paused state and the
                    // partial file stays on disk for Resume — nothing to record.
                } else {
                    // Record per-mirror failure reasons when the download exhausted
                    // every candidate URL so Downloads shows why each mirror failed.
                    let attempts = boiler_core::fetch::mirror_attempts_from_error(e);
                    match attempts {
                        Some(attempts) => {
                            let mirror_errors: Vec<queue::MirrorError> = attempts
                                .iter()
                                .map(|a| queue::MirrorError {
                                    url: a.url.clone(),
                                    reason: a
                                        .error
                                        .clone()
                                        .unwrap_or_else(|| "unknown error".into()),
                                })
                                .collect();
                            let msg = e.to_string();
                            let _ = queue::mark_error_with_mirrors(
                                &root,
                                &game_id,
                                &msg,
                                mirror_errors,
                            );
                        }
                        None => {
                            let _ = queue::mark_error(&root, &game_id, &e.to_string());
                        }
                    }
                }
            }
        }

        match result {
            Ok(r) => Ok(r.record),
            // Surface user Cancel/Pause with a stable prefix so the UI can tell
            // an intentional suspension apart from a red install-failure toast.
            Err(CoreError::TransferCancelled) => Err("cancelled: transfer cancelled".into()),
            Err(CoreError::TransferPaused) => Err("paused: transfer paused".into()),
            Err(e) => Err(e.to_string()),
        }
    })
    .await;

    // Always free the registry entry once the worker exits (or fails to start),
    // so Pause/Cancel/Resume never race a stale handle.
    let _ = state.remove(&registry_key);

    match result {
        Ok(inner) => inner,
        Err(join_err) => Err(join_err.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Downloads / Transfers queue (persistent, shared with the CLI)
// ---------------------------------------------------------------------------

/// All tracked transfers (active/queued/paused/done/error/cancelled). Jobs left
/// `active` by a previous closed/crashed session are normalized to `paused` on
/// load so the Downloads view always offers a working Resume.
#[tauri::command]
pub(crate) fn queue_list(
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    current_jobs(&state)
}

/// Pause an active transfer: signals the live download loop to abort its HTTP
/// stream immediately (the `.part` staging file stays on disk) and marks the
/// job paused with its current byte offset so Resume continues where it left off.
#[tauri::command]
pub(crate) fn queue_pause(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    // Suspend the live stream first: the download loop aborts between chunk
    // reads and keeps the partial staging file for a later Range resume. The
    // registry handle stays until the worker exits so its cleanup never races
    // with this command; Resume inserts a fresh control anyway.
    if let Some(control) = state.get(&game_id) {
        control.request_pause();
    }
    queue::pause_job(&root, &game_id).map_err(|e| e.to_string())?;
    current_jobs(&state)
}

/// Resume a paused or queued transfer: re-arms the job and restarts its install
/// task, which continues from the preserved partial file via HTTP Range.
#[tauri::command]
pub(crate) async fn queue_resume(
    app: tauri::AppHandle,
    state: tauri::State<'_, TransferRegistry>,
    game_id: String,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    // Snapshot the job before resuming so we can relaunch its transfer.
    let job = queue::load_queue(&root)
        .map_err(|e| e.to_string())?
        .jobs
        .get(&game_id)
        .cloned();
    let Some(job) = job else {
        return Err(format!("no transfer job for game '{game_id}'"));
    };
    if !matches!(job.state, queue::JobState::Paused | queue::JobState::Queued) {
        return Err(format!(
            "job '{game_id}' cannot be resumed from {:?}",
            job.state
        ));
    }
    // Reject Resume while a worker for this game is still alive: spawning here
    // would run two parallel streams writing the same staging archive.
    if state.get(&game_id).is_some() {
        return Err(format!("a transfer for '{game_id}' is already running"));
    }

    let queue = queue::resume_job(&root, &game_id).map_err(|e| e.to_string())?;
    spawn_resume_transfer(
        app,
        state.clone_handle(),
        root.clone(),
        game_id.clone(),
        job.source_id,
    );

    Ok(queue.jobs.into_values().collect())
}

/// Relaunch a paused transfer on a blocking thread. The install pipeline resumes
/// from the existing partial staging archive (HTTP Range) and reports progress
/// through the same events as a fresh install.
fn spawn_resume_transfer(
    app: tauri::AppHandle,
    registry: TransferRegistry,
    root: std::path::PathBuf,
    game_id: String,
    source_id: String,
) {
    // Atomic claim: if a worker for this id appeared between the command's
    // check and here, skip the spawn instead of running a duplicate stream —
    // and roll the job back to paused so it never sits orphaned `active`.
    let Some(control) = registry.insert_if_absent(&game_id) else {
        let _ = queue::pause_job(&root, &game_id);
        return;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let outcome = run_transfer_resume(&app, &root, &game_id, &source_id, &control);
        let _ = registry.remove(&game_id);
        outcome
    });
}

/// Shared resume worker: re-resolves the manifest, marks the job active, and
/// runs the install pipeline with `resume = true` so partial bytes are kept.
fn run_transfer_resume(
    app: &tauri::AppHandle,
    root: &std::path::Path,
    game_id: &str,
    source_id: &str,
    control: &fetch::TransferControl,
) -> Result<(), String> {
    let (manifest, _source) = fetch_verified(source_id)?;
    // Cancel/Pause may have arrived while the verified manifest was being
    // fetched: honour it before touching the network download at all.
    if control.is_cancelled() {
        let _ = queue::mark_cancelled(root, game_id, "transfer cancelled");
        let _ = install::remove_partial_archive(root, game_id);
        return Err("cancelled: transfer cancelled".into());
    }
    if control.is_paused() {
        // `queue_pause` owns the paused state; just stop before downloading.
        return Err("paused: transfer paused".into());
    }
    let Some(game) = manifest.games.iter().find(|g| g.id == game_id).cloned() else {
        return Err(format!("game '{game_id}' not found in verified manifest"));
    };
    let target = host_target();
    if !game.targets.contains_key(&target) {
        return Err(format!("no target '{target}' for game '{game_id}'"));
    }

    let _ = queue::mark_active(root, game_id);
    let mut speed = queue::SpeedEstimator::new();
    // Seed the estimator with the preserved offset so resumed transfers show a
    // sane rate immediately instead of dividing all historical bytes into one window.
    let resumed_bytes = queue::load_queue(root)
        .ok()
        .and_then(|q| q.jobs.get(game_id).map(|j| j.done_bytes))
        .unwrap_or(0);
    let _ = speed.sample(resumed_bytes);

    let result = boiler_core::torrent::install_with_transport_control(
        root,
        &manifest,
        &game,
        &target,
        &boiler_core::torrent::load_limits(),
        Some(control),
        true,
        |p| {
            if p.phase == fetch::InstallPhase::Downloading {
                let rate = speed.sample(p.bytes_done);
                let _ = queue::record_rate(root, game_id, p.bytes_done, rate);
            }
            emit_progress(
                app,
                ProgressEvent {
                    game_id: game_id.to_owned(),
                    bytes_done: p.bytes_done,
                    bytes_total: p.bytes_total,
                    phase: phase_str(p.phase).into(),
                },
            );
        },
    );

    match &result {
        Ok(_) => {
            let _ = queue::mark_done(root, game_id);
            emit_progress(
                app,
                ProgressEvent {
                    game_id: game_id.to_owned(),
                    bytes_done: 0,
                    bytes_total: None,
                    phase: "done".into(),
                },
            );
        }
        Err(CoreError::TransferCancelled) => {
            // Cancel during resume: the queue row is already cancelled by the
            // command; keep it terminal and free the disk now that the worker
            // has actually aborted (deleting earlier would race the writer).
            let _ = queue::mark_cancelled(root, game_id, "transfer cancelled");
            let _ = install::remove_partial_archive(root, game_id);
        }
        Err(e) if fetch::is_cancel_error(e) => {
            // Pause during resume: `queue_pause` owns the paused state and the
            // partial archive stays on disk for the next Resume.
        }
        Err(e) => {
            let _ = queue::mark_error(root, game_id, &e.to_string());
        }
    }
    result.map(|_| ()).map_err(|e| e.to_string())
}

/// Re-queue a failed or cancelled transfer (Retry action in Downloads).
#[tauri::command]
pub(crate) fn queue_retry(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    queue::retry_job(&root, &game_id).map_err(|e| e.to_string())?;
    current_jobs(&state)
}

/// Cancel a transfer: signals the live download loop to abort immediately,
/// deletes the partial staging file, and clears the job from the active set.
#[tauri::command]
pub(crate) fn queue_cancel(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    // Abort the stream first so no bytes are written after cancellation. The
    // registry handle stays until the worker exits; when a live worker owns the
    // id it deletes the staging archive itself right after aborting, because
    // removing the file underneath an active writer would race (and silently
    // fail on Windows). With no worker running (e.g. cancel from paused) the
    // partial is freed here immediately.
    let live_worker = state.get(&game_id).is_some();
    if let Some(control) = state.get(&game_id) {
        control.request_cancel();
    }
    queue::cancel_job(&root, &game_id).map_err(|e| e.to_string())?;
    if !live_worker {
        let _ = install::remove_partial_archive(&root, &game_id);
    }
    current_jobs(&state)
}

/// Remove finished/cancelled/errored jobs from the persisted queue.
#[tauri::command]
pub(crate) fn queue_clear() -> Result<Vec<queue::TransferJob>, String> {
    let root = crate::effective_games_root();
    Ok(queue::clear_finished(&root)
        .map_err(|e| e.to_string())?
        .jobs
        .into_values()
        .collect())
}
