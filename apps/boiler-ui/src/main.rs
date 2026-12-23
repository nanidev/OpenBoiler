// Release builds run as a native Windows GUI subsystem app so launching
// `boiler-ui.exe` never flashes a blank CMD / Windows Terminal window; debug
// builds keep the console for `cargo run` output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Thin Tauri v2 adapter over boiler-core: every command delegates to core logic.
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use boiler_core::fetch;
use boiler_core::install::{self, InstallRecord};
use boiler_core::runner::{self, LaunchPlan, RunnerCheck, RunnerOverrides};
use boiler_core::sources::{
    load_user_config, parse_feed_invite, preview_remote_feed as core_preview_remote_feed,
    remove_custom_source, resolve_sources, save_user_config, upsert_custom_source, DefaultSource,
    ResolvedSource,
};
use boiler_core::{
    bundled, desktop, error::CoreError, host_target, library, queue, savesnap, scan, updates,
    GameEntry, RepoManifest, SignedRepoManifest,
};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

/// Native OS file/folder picker (Tauri dialog plugin). Returns the chosen path
/// or `None` when the user cancels. Runs on a blocking thread so the async
/// command never stalls the main thread while the modal is open.
#[tauri::command]
async fn pick_path(
    app: tauri::AppHandle,
    mode: String,
    title: Option<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::{DialogExt, FilePath};

    // `Dialog` is Clone (wraps an owned AppHandle), so the blocking task can
    // own it without borrowing from `app`.
    let dialog = app.dialog().clone();

    tauri::async_runtime::spawn_blocking(move || {
        let mut builder = dialog.file();
        if let Some(t) = title {
            builder = builder.set_title(t);
        }
        let picked = if mode == "folder" {
            builder.blocking_pick_folder()
        } else {
            builder.blocking_pick_file()
        };
        Ok(match picked {
            Some(FilePath::Path(p)) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Open a URL in the user's default system browser (Homepage / Source code
/// links). Strictly validates the scheme: only `https://` is accepted, so a
/// compromised or malicious catalog can never smuggle `file:`/`javascript:`/
/// arbitrary executables through this command. Lightweight OS launch via
/// std::process — no extra dependencies.
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() <= "https://".len() {
        return Err(format!("refusing to open non-HTTPS URL: {url}"));
    }
    // Reject control characters/whitespace that could break argument parsing.
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".into());
    }
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", &url])
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(&url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(&url).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("browser launcher exited with {s}")),
        Err(e) => Err(format!("failed to launch browser: {e}")),
    }
}

/// Reveal an installed game's folder in the system file manager. The path is
/// resolved server-side from the sanitized game id (never a raw UI-supplied
/// path), so this can only ever open a directory under the games root.
#[tauri::command]
fn open_install_folder(game_id: String) -> Result<(), String> {
    let safe_id = boiler_core::install::sanitize_component(&game_id).map_err(|e| e.to_string())?;
    let dir = effective_games_root().join(&safe_id);
    if !dir.is_dir() {
        return Err(format!("'{safe_id}' is not installed"));
    }
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("explorer").arg(&dir).status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(&dir).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(&dir).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("file manager exited with {s}")),
        Err(e) => Err(format!("failed to launch file manager: {e}")),
    }
}

/// Catalog entry enriched with host-support and verification status.
#[derive(Clone, Serialize, Deserialize)]
struct CatalogGame {
    #[serde(flatten)]
    entry: GameEntry,
    source_id: String,
    supported_target: Option<String>,
    signature_verified: bool,
    /// Honest availability of the host-target artifact URL (separate from
    /// `signature_verified`): "verified" | "unverified" | "dead" | "unknown".
    /// A signed manifest can still point at dead links; the UI shows both.
    availability_status: String,
    /// Human-readable note about when/how the artifact was last checked.
    availability_note: Option<String>,
    /// Playability label of the native host target ("1-click install",
    /// "via Java", "external installer"); `None` when no native target exists.
    playability: Option<String>,
    /// Cross-platform fallback surfaced when the native target is missing or
    /// unverified and a runner for it is detected on this host (e.g. a verified
    /// `windows-x86_64` target on Linux with Wine/Umu → "via Wine/Proton").
    fallback_target: Option<String>,
    /// Playability label of the fallback target.
    fallback_playability: Option<String>,
    /// Download URL of the fallback artifact (for the external-link gate).
    fallback_url: Option<String>,
    /// Byte size of the fallback artifact.
    fallback_size: Option<u64>,
}

/// A fetched + verified catalog for one source.
#[derive(Serialize, Deserialize)]
struct CatalogSnapshot {
    source: ResolvedSource,
    games: Vec<CatalogGame>,
    host_target: String,
}

/// On-disk cache of the last successfully refreshed snapshot per source. When a
/// remote feed is unreachable (offline), `refresh_all_catalogs` falls back to
/// these cached feeds so the Catalog keeps working; the bundled seed catalog
/// always works without network and is never cached here.
fn catalog_cache_dir() -> std::path::PathBuf {
    boiler_core::sources::user_config_path().with_file_name("catalog-cache")
}

fn cache_snapshot(snapshot: &CatalogSnapshot) {
    if boiler_core::sources::is_bundled_seed(&snapshot.source) {
        return; // local seed is always fresh; no cache needed
    }
    let dir = catalog_cache_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let safe_id = boiler_core::install::sanitize_component(&snapshot.source.source_id)
        .unwrap_or_else(|_| "source".to_owned());
    // Best-effort: a failed cache write never breaks the refresh itself.
    if let Ok(bytes) = serde_json::to_vec(snapshot) {
        let _ = std::fs::write(dir.join(format!("{safe_id}.json")), bytes);
    }
}

fn load_cached_snapshot(source_id: &str) -> Option<CatalogSnapshot> {
    let safe_id = boiler_core::install::sanitize_component(source_id).ok()?;
    let text = std::fs::read_to_string(catalog_cache_dir().join(format!("{safe_id}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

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
struct TransferRegistry(Arc<Mutex<HashMap<String, Arc<fetch::TransferControl>>>>);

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
    fn live_ids(&self) -> Vec<String> {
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
    let root = effective_games_root();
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

fn resolved_sources() -> Result<Vec<ResolvedSource>, String> {
    resolve_sources(&load_user_config()).map_err(|e| e.to_string())
}

fn find_source(source_id: &str) -> Result<ResolvedSource, String> {
    resolved_sources()?
        .into_iter()
        .find(|s| s.source_id == source_id)
        .ok_or_else(|| format!("unknown source: {source_id}"))
}

/// Fetch and cryptographically verify one source's manifest against its
/// trust set (primary key + configured extra keys). The bundled offline seed
/// catalog (`bundled://seed`) never touches the network: it ships inside the
/// binary so first-run always renders real FOSS entries with provenance.
fn fetch_verified(source_id: &str) -> Result<(RepoManifest, ResolvedSource), String> {
    let source = find_source(source_id)?;
    if boiler_core::sources::is_bundled_seed(&source) {
        return bundled_snapshot(&source);
    }
    let text = fetch::fetch_manifest_text(&source.manifest_url)
        .map_err(|e| format!("fetch {}: {e}", source.manifest_url))?;
    let manifest = SignedRepoManifest::parse_and_verify_with_trust(
        &text,
        &source.pubkey_ed25519,
        &source.extra_pubkey_ed25519,
    )
    .map_err(|e| format!("manifest verification failed: {e}"))?;
    Ok((manifest, source))
}

/// Build a catalog snapshot from the bundled offline seed catalog. Entries are
/// marked `signature_verified = false` (the seed is informational until a real
/// signed feed replaces it) but carry full provenance for trust badges.
fn bundled_snapshot(source: &ResolvedSource) -> Result<(RepoManifest, ResolvedSource), String> {
    let seed = bundled::BundledSeed::load();
    let manifest: RepoManifest = serde_json::from_value(seed.manifest.clone())
        .map_err(|e| format!("bundled seed catalog is malformed: {e}"))?;
    Ok((manifest, source.clone()))
}

/// Provenance rows for the bundled seed catalog (license/homepage/etc.),
/// keyed by game id - surfaced in the detail drawer as trust badges.
#[tauri::command]
fn bundled_seed_provenance() -> Vec<bundled::BundledSeedGame> {
    bundled::BundledSeed::load().games
}

/// Build a catalog snapshot from an already-parsed manifest.
fn snapshot_from(
    manifest: RepoManifest,
    source: ResolvedSource,
    signature_verified: bool,
) -> CatalogSnapshot {
    let target = host_target();
    let games = manifest
        .games
        .into_iter()
        .map(|entry| {
            let supported_target = if entry.targets.contains_key(&target) {
                Some(target.clone())
            } else {
                None
            };
            // Availability is reported independently of signature trust: a
            // signed manifest can still point at dead or unverified links.
            let (availability_status, availability_note) = entry
                .targets
                .get(&target)
                .map(|t| match &t.availability {
                    Some(a) => (a.status.clone(), a.note.clone()),
                    None => ("unknown".to_owned(), None),
                })
                .unwrap_or_else(|| ("unknown".to_owned(), None));
            let playability = entry.targets.get(&target).map(|t| {
                boiler_core::resolve_playability(t, &target, &target)
                    .label()
                    .to_owned()
            });
            // Cross-platform compatibility fallback: when the native target is
            // missing or not digest-verified, surface a verified artifact for a
            // *different* OS only when this host has a runner for it (Wine/Umu
            // on Linux, WSL2 on Windows). Never fabricated — the fallback
            // target must itself be `availability.status == "verified"`.
            let native_ok = entry
                .targets
                .get(&target)
                .is_some_and(boiler_core::artifact_is_verified);
            let mut fallback_target = None;
            let mut fallback_playability = None;
            let mut fallback_url = None;
            let mut fallback_size = None;
            if !native_ok {
                let candidate = if target.starts_with("linux") && runner::wine_available() {
                    Some(("windows-x86_64", boiler_core::Playability::ViaWine))
                } else if target.starts_with("windows") && runner::wsl_available() {
                    Some(("linux-x86_64", boiler_core::Playability::ViaWsl))
                } else {
                    None
                };
                if let Some((key, playability_kind)) = candidate {
                    if let Some(t) = entry
                        .targets
                        .get(key)
                        .filter(|t| boiler_core::artifact_is_verified(t))
                    {
                        fallback_target = Some(key.to_owned());
                        fallback_playability = Some(playability_kind.label().to_owned());
                        fallback_url = Some(t.url.clone());
                        fallback_size = Some(t.size);
                    }
                }
            }
            CatalogGame {
                entry,
                source_id: source.source_id.clone(),
                supported_target,
                signature_verified,
                availability_status,
                availability_note,
                playability,
                fallback_target,
                fallback_playability,
                fallback_url,
                fallback_size,
            }
        })
        .collect();
    CatalogSnapshot {
        source,
        games,
        host_target: target,
    }
}

#[tauri::command]
fn list_sources() -> Result<Vec<ResolvedSource>, String> {
    resolved_sources()
}

#[tauri::command]
fn refresh_catalog(source_id: String) -> Result<CatalogSnapshot, String> {
    let (manifest, source) = fetch_verified(&source_id)?;
    Ok(snapshot_from(manifest, source, true))
}

/// Import a local repo-v1.json fixture file. When `pubkey_b64` is provided the
/// manifest signature is enforced against it; otherwise the catalog loads as
/// explicitly-unverified demo/fixture data (badged in the UI).
#[tauri::command]
fn import_catalog_file(
    path: String,
    pubkey_b64: Option<String>,
) -> Result<CatalogSnapshot, String> {
    let text = std::fs::read_to_string(&path).map_err(|e| format!("reading {path}: {e}"))?;
    let signed: SignedRepoManifest =
        serde_json::from_str(&text).map_err(|e| format!("parsing manifest: {e}"))?;

    let source = ResolvedSource {
        source_id: signed.manifest.source_id.clone(),
        name: signed.manifest.name.clone(),
        manifest_url: format!("file://{path}"),
        pubkey_ed25519: pubkey_b64.clone().unwrap_or_default(),
        extra_pubkey_ed25519: vec![],
        is_default: false,
        enabled: true,
        license: None,
        homepage: None,
        source_url: None,
        redistribution: None,
        trademark_status: None,
    };

    let verified = match &pubkey_b64 {
        Some(key) => {
            signed
                .verify(key)
                .map_err(|e| format!("manifest verification failed: {e}"))?;
            true
        }
        None => false,
    };
    Ok(snapshot_from(signed.manifest, source, verified))
}

/// Result of a bulk catalog refresh: successful snapshots plus per-source
/// error messages (a failing source never hides the others). Each error is
/// structured so the UI can render dismissible banners with cause + remediation.
#[derive(Serialize)]
struct RefreshAllResult {
    snapshots: Vec<CatalogSnapshot>,
    errors: Vec<SourceError>,
    /// Sources that could not be refreshed but were served from the on-disk
    /// snapshot cache (offline resilience); the UI badges these as stale.
    stale: Vec<String>,
}

/// A per-source refresh failure with actionable remediation copy.
#[derive(Clone, Serialize)]
struct SourceError {
    source_id: String,
    message: String,
    /// Short human cause (network, verification, not-found, .).
    cause: String,
    /// One-click remediation hint shown under the banner.
    remediation: String,
}

impl SourceError {
    fn from_error(source_id: &str, e: &str) -> Self {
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

#[tauri::command]
fn refresh_all_catalogs() -> Result<RefreshAllResult, String> {
    let sources = resolved_sources()?;
    let mut snapshots = Vec::new();
    let mut errors = Vec::new();
    let mut stale = Vec::new();
    for source in sources.into_iter().filter(|s| s.enabled) {
        match refresh_catalog(source.source_id.clone()) {
            Ok(snapshot) => {
                cache_snapshot(&snapshot);
                snapshots.push(snapshot);
            }
            Err(e) => {
                // Offline resilience: serve the last successfully refreshed
                // snapshot for this source instead of dropping it from the
                // Catalog entirely. Only a hard failure with no cache at all
                // surfaces as an error banner.
                match load_cached_snapshot(&source.source_id) {
                    Some(cached) => {
                        stale.push(source.source_id.clone());
                        snapshots.push(cached);
                    }
                    None => errors.push(SourceError::from_error(&source.source_id, &e)),
                }
            }
        }
    }
    Ok(RefreshAllResult {
        snapshots,
        errors,
        stale,
    })
}

/// Trust warnings (placeholder/malformed/duplicate keys) for one source.
#[tauri::command]
fn trust_warnings(source_id: String) -> Result<Vec<boiler_core::sources::TrustWarning>, String> {
    Ok(boiler_core::sources::trust_warnings(&find_source(
        &source_id,
    )?))
}

#[tauri::command]
fn list_installed() -> Result<Vec<InstallRecord>, String> {
    install::list_installed(&install::default_games_root()).map_err(|e| e.to_string())
}

/// Install a game on a worker thread, emitting progress events to the UI.
/// The transfer is tracked in the persistent queue (Downloads view) and uses
/// torrent transport when hints exist and a client is available (HTTPS fallback).
#[tauri::command]
async fn install_game(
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
    let root = effective_games_root();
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
fn queue_list(
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    current_jobs(&state)
}

/// Pause an active transfer: signals the live download loop to abort its HTTP
/// stream immediately (the `.part` staging file stays on disk) and marks the
/// job paused with its current byte offset so Resume continues where it left off.
#[tauri::command]
fn queue_pause(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = effective_games_root();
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
async fn queue_resume(
    app: tauri::AppHandle,
    state: tauri::State<'_, TransferRegistry>,
    game_id: String,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = effective_games_root();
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
fn queue_retry(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = effective_games_root();
    queue::retry_job(&root, &game_id).map_err(|e| e.to_string())?;
    current_jobs(&state)
}

/// Cancel a transfer: signals the live download loop to abort immediately,
/// deletes the partial staging file, and clears the job from the active set.
#[tauri::command]
fn queue_cancel(
    game_id: String,
    state: tauri::State<'_, TransferRegistry>,
) -> Result<Vec<queue::TransferJob>, String> {
    let root = effective_games_root();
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
fn queue_clear() -> Result<Vec<queue::TransferJob>, String> {
    let root = effective_games_root();
    Ok(queue::clear_finished(&root)
        .map_err(|e| e.to_string())?
        .jobs
        .into_values()
        .collect())
}

// ---------------------------------------------------------------------------
// Folder scanning + bulk import (Library)
// ---------------------------------------------------------------------------

/// Recursively scan a folder for game executables/AppImages with duplicate
/// detection against the current library. `dry_run` previews without importing.
#[tauri::command]
fn scan_folder(path: String, dry_run: Option<bool>) -> Result<Vec<scan::ScanCandidate>, String> {
    let root = effective_games_root();
    let candidates =
        scan::scan_folder(std::path::Path::new(&path), &root).map_err(|e| e.to_string())?;
    if !dry_run.unwrap_or(false) {
        import_scan_candidates(&root, &candidates)?;
    }
    Ok(candidates)
}

/// Import every non-duplicate candidate into the library.
fn import_scan_candidates(
    root: &std::path::Path,
    candidates: &[scan::ScanCandidate],
) -> Result<(), String> {
    for candidate in candidates {
        if candidate.duplicate {
            continue;
        }
        let entry = scan::entry_from_candidate(candidate);
        library::import_local_game(root, entry).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Import a single scanned candidate (used by the bulk-import preview UI).
#[tauri::command]
fn import_scan_candidate(exec_path: String) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    // Re-scan the containing folder so id/title/kind/duplicate state stay fresh.
    let dir = std::path::Path::new(&exec_path)
        .parent()
        .ok_or_else(|| "invalid exec path".to_owned())?;
    let candidates = scan::scan_folder(dir, &root).map_err(|e| e.to_string())?;
    let candidate = candidates
        .into_iter()
        .find(|c| c.exec_path == exec_path)
        .ok_or_else(|| "executable no longer found in its folder".to_owned())?;
    if candidate.duplicate {
        return Err(format!(
            "already imported ({}); remove it first or pick another file",
            candidate.duplicate_reason
        ));
    }
    library::import_local_game(&root, scan::entry_from_candidate(&candidate))
        .map_err(|e| e.to_string())
}

/// Fast, bounded sweep of standard OS install locations for games installed
/// outside OpenBoiler (via "Get Installer", distro packages, manual copies)
/// whose executable names are declared by the bundled seed catalog. Detected
/// installs can be adopted into the Library with [`adopt_external_install`].
#[tauri::command]
fn detect_external_installs() -> Result<Vec<scan::ExternalInstall>, String> {
    let root = effective_games_root();
    scan::scan_standard_install_locations(&root).map_err(|e| e.to_string())
}

/// Adopt a detected external installation into the Library so it becomes
/// launchable ("Play (Detected)") alongside installed and imported games.
#[tauri::command]
fn adopt_external_install(exec_path: String) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    // Re-run detection so id/title/kind/duplicate state stay fresh.
    let installs = scan::scan_standard_install_locations(&root).map_err(|e| e.to_string())?;
    let install = installs
        .into_iter()
        .find(|i| i.exec_path == exec_path)
        .ok_or_else(|| "detected installation no longer found".to_owned())?;
    if install.duplicate {
        return Err(format!(
            "already in the library ({}); remove it first",
            install.duplicate_reason
        ));
    }
    let entry = library::LocalGameEntry {
        game_id: install.game_id.clone(),
        title: install.title.clone(),
        exec_path: install.exec_path.clone(),
        kind: install.kind,
        args: Vec::new(),
        env: Default::default(),
        icon_path: None,
        imported_at_unix: 0,
    };
    library::import_local_game(&root, entry).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Guided feed authoring (Create & Sign Feed wizard)
// ---------------------------------------------------------------------------

/// Scaffold a publishable feed folder: repo-v1.json template + README.
#[tauri::command]
fn scaffold_feed(
    dest_dir: String,
    source_id: String,
    name: Option<String>,
) -> Result<serde_json::Value, String> {
    let dir = std::path::PathBuf::from(&dest_dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {dest_dir}: {e}"))?;

    let manifest = RepoManifest {
        version: 1,
        source_id: source_id.clone(),
        name: name.unwrap_or_else(|| format!("{source_id} FOSS feed")),
        games: vec![],
    };

    let manifest_path = dir.join("repo-v1.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("writing repo-v1.json: {e}"))?;

    let readme = dir.join("README.md");
    std::fs::write(
        &readme,
        format!(
            "# {source_id}\n\n\
             Signed OpenBoiler feed. Publish this folder over HTTPS and add it as a source.\n\n\
             1. Generate a keypair: `boiler-cli init-feed --out .`\n\
             2. Sign the manifest: `boiler-cli sign-feed --manifest repo-v1.json --key-seed seed.txt`\n\
             3. Host `repo-v1.json` + artifacts over HTTPS.\n"
        ),
    )
    .map_err(|e| format!("writing README.md: {e}"))?;

    Ok(serde_json::json!({
        "dir": dir.to_string_lossy(),
        "manifest_path": manifest_path.to_string_lossy(),
        "readme_path": readme.to_string_lossy(),
    }))
}

/// Generate an Ed25519 feed keypair; optionally persist the private seed.
#[tauri::command]
fn generate_feed_key(save_private_to: Option<String>) -> Result<serde_json::Value, String> {
    let pair = boiler_core::feedkey::FeedKeypair::generate();
    if let Some(ref path) = save_private_to {
        boiler_core::feedkey::write_private_seed(
            std::path::Path::new(path),
            &pair.private_seed_b64(),
        )
        .map_err(|e| format!("saving private seed: {e}"))?;
    }
    let mut out = serde_json::Map::new();
    out.insert(
        "public_key_b64".into(),
        serde_json::json!(pair.public_key_b64()),
    );
    // SHA-256 fingerprint so publishers can confirm the key out-of-band.
    match boiler_core::feedkey::public_key_fingerprint_b64(&pair.public_key_b64()) {
        Ok(fp) => {
            out.insert("fingerprint".into(), serde_json::json!(fp));
        }
        Err(e) => {
            out.insert("fingerprint_error".into(), serde_json::json!(e.to_string()));
        }
    }
    if let Some(ref path) = save_private_to {
        out.insert("private_seed_path".into(), serde_json::json!(path));
    }
    Ok(serde_json::Value::Object(out))
}

/// One-command release bundle for the wizard: digest local archives, sign a
/// fresh repo-v1.json, and emit checksums + PUBLISH.md + self-verification.
#[tauri::command]
fn publish_feed_bundle(options: serde_json::Value) -> Result<serde_json::Value, String> {
    use boiler_core::feedkey::{write_private_seed, BundleArtifact, BundleOptions, FeedKeypair};

    let str_field = |key: &str| options.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    let source_id = str_field("source_id")
        .filter(|s| !s.is_empty())
        .ok_or("source_id is required")?;
    let game_id = str_field("game_id")
        .filter(|s| !s.is_empty())
        .ok_or("game_id is required")?;
    let title = str_field("title")
        .filter(|s| !s.is_empty())
        .ok_or("title is required")?;
    let version = str_field("version")
        .filter(|s| !s.is_empty())
        .ok_or("version is required")?;

    let artifact_entries = options
        .get("artifacts")
        .and_then(|v| v.as_array())
        .ok_or("artifacts[] is required")?;
    if artifact_entries.is_empty() {
        return Err("at least one artifact file is required".into());
    }
    let mut artifacts = Vec::new();
    for entry in artifact_entries {
        let target_key = entry
            .get("target_key")
            .and_then(|v| v.as_str())
            .ok_or("artifact.target_key")?;
        let file_path = entry
            .get("file_path")
            .and_then(|v| v.as_str())
            .ok_or("artifact.file_path")?;
        artifacts.push(BundleArtifact {
            target_key: target_key.to_owned(),
            file_path: std::path::PathBuf::from(file_path),
            exec: entry
                .get("exec")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
        });
    }

    // Key resolution: reuse the wizard's seed file, or generate + save owner-only.
    let seed_file = str_field("private_seed_file");
    let (keypair, generated_seed) = match &seed_file {
        Some(path) => {
            let seed =
                std::fs::read_to_string(path).map_err(|e| format!("reading private seed: {e}"))?;
            (
                FeedKeypair::from_private_seed_b64(seed.trim()).map_err(|e| e.to_string())?,
                false,
            )
        }
        None => (FeedKeypair::generate(), true),
    };

    let out_dir = std::path::PathBuf::from(
        str_field("out_dir")
            .filter(|s| !s.is_empty())
            .ok_or("out_dir is required")?,
    );
    if generated_seed {
        std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
        let seed_path = out_dir.join("feed-private-seed.txt");
        write_private_seed(&seed_path, &keypair.private_seed_b64())
            .map_err(|e| format!("saving private seed: {e}"))?;
    }

    let opts = BundleOptions {
        source_id,
        name: str_field("name").unwrap_or_default(),
        game_id,
        title,
        version,
        artifacts,
        base_url: str_field("base_url"),
        cover_url: str_field("cover_url").filter(|s| !s.is_empty()),
        torrent_url: str_field("torrent_url"),
        magnet_uri: str_field("magnet_uri"),
        web_seeds: options
            .get("web_seeds")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        controller_support: str_field("controller_support"),
        trailer_url: str_field("trailer_url").filter(|s| !s.is_empty()),
        inner_archive: str_field("inner_archive"),
        out_dir: Some(out_dir),
    };

    let mut report =
        boiler_core::feedkey::build_release_bundle(&opts, &keypair).map_err(|e| e.to_string())?;
    report.generated_seed = generated_seed;
    if generated_seed {
        report.private_seed_path = Some(
            std::path::Path::new(&report.out_dir)
                .join("feed-private-seed.txt")
                .to_string_lossy()
                .into_owned(),
        );
    }
    serde_json::to_value(&report).map_err(|e| e.to_string())
}

/// Local "Verify & Test Feed" dry run: signature + https URLs + local digests.
#[tauri::command]
fn verify_feed_bundle(
    manifest_path: String,
    pubkey_b64: Option<String>,
) -> Result<serde_json::Value, String> {
    let checks = boiler_core::feedkey::verify_feed_bundle(
        std::path::Path::new(&manifest_path),
        pubkey_b64.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    serde_json::to_value(&checks).map_err(|e| e.to_string())
}

/// Sign a repo-v1.json manifest with an Ed25519 private seed (b64 or file),
/// computing real BLAKE3/SHA-256 digests for `--digest`-style local files and
/// self-verifying the signature before writing.
#[tauri::command]
fn sign_feed_manifest(
    manifest_path: String,
    private_key_b64: Option<String>,
    private_seed_file: Option<String>,
) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("reading {manifest_path}: {e}"))?;
    let mut manifest: RepoManifest =
        serde_json::from_str(&text).map_err(|e| format!("parsing manifest: {e}"))?;

    // Compute real digests for any local artifact files sitting beside the
    // manifest (target key == file name), mirroring CLI `--digest` behavior.
    let dir = std::path::Path::new(&manifest_path)
        .parent()
        .unwrap_or(std::path::Path::new("."));
    for game in &mut manifest.games {
        for (key, target) in game.targets.iter_mut() {
            let abs = dir.join(key);
            if abs.is_file() {
                match boiler_core::feedkey::compute_file_digests(&abs) {
                    Ok(d) => {
                        target.size = d.size;
                        target.blake3 = d.blake3;
                        target.sha256 = Some(d.sha256);
                    }
                    Err(e) => return Err(format!("digesting {}: {e}", abs.to_string_lossy())),
                }
            }
        }
    }

    let seed_b64 = match (private_key_b64, private_seed_file) {
        (_, Some(path)) => std::fs::read_to_string(&path)
            .map_err(|e| format!("reading seed file: {e}"))?
            .trim()
            .to_owned(),
        (Some(k), _) => k.trim().to_owned(),
        (None, None) => return Err("provide private_key_b64 or private_seed_file".into()),
    };
    let pair = boiler_core::feedkey::FeedKeypair::from_private_seed_b64(&seed_b64)
        .map_err(|e| format!("invalid private seed: {e}"))?;

    let signed = pair
        .sign_manifest(&manifest)
        .map_err(|e| format!("signing manifest: {e}"))?;
    let signed_text = serde_json::to_string(&signed).map_err(|e| e.to_string())?;

    // Self-verify before writing so a bad key never produces a broken feed.
    SignedRepoManifest::parse_and_verify_with_trust(&signed_text, &pair.public_key_b64(), &[])
        .map_err(|e| format!("self-verification failed: {e}"))?;

    let out_path = std::path::Path::new(&manifest_path).with_file_name("repo-v1.signed.json");
    std::fs::write(&out_path, signed_text.as_bytes())
        .map_err(|e| format!("writing signed manifest: {e}"))?;

    Ok(serde_json::json!({
        "signed_path": out_path.to_string_lossy(),
        "public_key_b64": pair.public_key_b64(),
        "verified": true,
    }))
}

#[tauri::command]
fn verify_installed(game_id: String) -> Result<bool, String> {
    install::verify_installed(&install::default_games_root(), &game_id).map_err(|e| e.to_string())
}

/// Detailed install-health report for the "Verify / Repair Install" action:
/// record presence/parseability plus executable presence with human-readable issues.
#[tauri::command]
fn verify_install_report(game_id: String) -> Result<InstallHealthView, String> {
    let health = install::verify_installed_report(&install::default_games_root(), &game_id)
        .map_err(|e| e.to_string())?;
    Ok(InstallHealthView {
        installed: health.installed,
        healthy: health.healthy,
        issues: health.issues,
    })
}

/// Library entry enriched with health, runner profile, prefix path, and compat.
#[derive(Serialize)]
struct LibraryGame {
    record: InstallRecord,
    health: InstallHealthView,
    profile: String,
    wine_prefix: Option<String>,
}

#[derive(Serialize)]
struct InstallHealthView {
    installed: bool,
    healthy: bool,
    issues: Vec<String>,
}

#[tauri::command]
fn library() -> Result<Vec<LibraryGame>, String> {
    let root = install::default_games_root();
    let records = install::list_installed(&root).map_err(|e| e.to_string())?;
    let overrides = load_overrides()?;
    let mut out = Vec::with_capacity(records.len());
    for record in records {
        let health =
            install::verify_installed_report(&root, &record.game_id).map_err(|e| e.to_string())?;
        let game_overrides = overrides.get(&record.game_id).cloned().unwrap_or_default();
        let plan = runner::plan_launch_with_overrides(
            &root,
            &record,
            record.compat.as_ref(),
            &game_overrides,
        );
        out.push(LibraryGame {
            profile: plan.profile.to_string(),
            wine_prefix: plan.wine_prefix.map(|p| p.to_string_lossy().into_owned()),
            health: InstallHealthView {
                installed: health.installed,
                healthy: health.healthy,
                issues: health.issues,
            },
            record,
        });
    }
    Ok(out)
}

/// Unified library rows (catalog installs + local imports) with meta.
#[tauri::command]
fn list_library() -> Result<Vec<library::LibraryRow>, String> {
    library::list_library(&effective_games_root()).map_err(|e| e.to_string())
}

/// Dry-run launch plan for a game (no process is spawned), with any saved
/// per-game runner overrides applied.
#[tauri::command]
fn launch_dry_run(game_id: String) -> Result<serde_json::Value, String> {
    let root = install::default_games_root();
    let record = install::read_install_record(&root, &game_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("game '{game_id}' is not installed"))?;
    let overrides = load_overrides()?.remove(&game_id).unwrap_or_default();
    let plan: LaunchPlan =
        runner::plan_launch_with_overrides(&root, &record, record.compat.as_ref(), &overrides);
    let preflight = match plan.preflight() {
        Ok(()) => "ok".to_owned(),
        Err(e) => format!("failed: {e}"),
    };
    let mut value = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("game_id".into(), serde_json::json!(record.game_id));
        obj.insert(
            "preflight".into(),
            serde_json::json!({ "status": preflight }),
        );
    }
    Ok(value)
}

#[tauri::command]
fn uninstall_game(game_id: String) -> Result<(), String> {
    install::uninstall_game(&install::default_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn launch_game(game_id: String) -> Result<(), String> {
    let root = install::default_games_root();
    let overrides = load_overrides()?.remove(&game_id).unwrap_or_default();

    // Locally imported games launch through the library helper.
    if let Some(entry) = library::load_local_library(&root)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|e| e.game_id == game_id)
    {
        let child = library::launch_local_game(&root, &entry).map_err(|e| e.to_string())?;
        return detach_and_track_playtime(child, root, game_id);
    }

    let child = install::launch_game_with_overrides(&root, &game_id, &overrides)
        .map_err(|e| e.to_string())?;
    detach_and_track_playtime(child, root, game_id)
}

/// Detach a spawned game process and record its wall-clock playtime. Also
/// tracks the live game count so the native controller poller can pause input
/// while any game is running (no ghost D-Pad/A clicks into OpenBoiler).
fn detach_and_track_playtime(
    mut child: std::process::Child,
    root: std::path::PathBuf,
    game_id: String,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    GAME_RUNNING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Track the live pid so the couch "Close Running Game" action can terminate it.
    let pid = child.id();
    if let Ok(mut pids) = RUNNING_PIDS.lock() {
        pids.push(pid);
    }
    // Stamp recency immediately so "Last Played" shows even for very short runs.
    let _ = library::mark_played(&root, &game_id);
    // Detach: the game outlives the IPC call.
    std::thread::spawn(move || {
        let _ = child.wait();
        GAME_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut pids) = RUNNING_PIDS.lock() {
            pids.retain(|p| *p != pid);
        }
        let elapsed = started.elapsed().as_secs();
        if elapsed > 0 {
            // Re-stamp recency at session end too (a long run should count as
            // played "now"), then accrue the playtime.
            let _ = library::mark_played(&root, &game_id);
            let _ = library::add_play_seconds(&root, &game_id, elapsed);
        }
    });
    Ok(())
}

/// Number of launched game processes currently alive. The UI polls this to
/// pause controller navigation while a game is running (see gamepad.js).
#[tauri::command]
fn game_running_count() -> u32 {
    GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Live pids of launched game processes (drives "Close Running Game").
static RUNNING_PIDS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Terminate every running game process (couch quick-return modal action).
/// Returns how many processes were signalled. Best effort per pid.
#[tauri::command]
fn close_running_games() -> Result<usize, String> {
    let pids: Vec<u32> = RUNNING_PIDS.lock().map(|g| g.clone()).unwrap_or_default();
    let mut killed = 0usize;
    for pid in pids {
        #[cfg(windows)]
        let status = std::process::Command::new("taskkill")
            .args(["/pid", &pid.to_string(), "/t", "/f"])
            .status();
        #[cfg(not(windows))]
        let status = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        if matches!(&status, Ok(s) if s.success()) {
            killed += 1;
        }
    }
    Ok(killed)
}

/// Bring the main window to the foreground (couch Select+Start quick-return).
#[tauri::command]
fn focus_main_window(app: tauri::AppHandle) -> Result<(), String> {
    match app.get_webview_window("main") {
        Some(w) => {
            let _ = w.unminimize();
            let _ = w.set_focus();
            Ok(())
        }
        None => Err("no main window".to_owned()),
    }
}

// ---------- per-game save backup / restore (local timestamped zips) ----------

/// Create a timestamped `.zip` backup of a game's save files under
/// `<games_root>/.saves-backups/<game_id>/`. `extra_paths` are optional
/// user-configured save folders archived alongside the conventional ones.
#[tauri::command]
fn backup_game_saves(
    game_id: String,
    extra_paths: Option<Vec<String>>,
) -> Result<boiler_core::saves::BackupInfo, String> {
    let root = effective_games_root();
    boiler_core::saves::backup_game_saves(&root, &game_id, &extra_paths.unwrap_or_default())
        .map_err(|e| e.to_string())
}

/// List a game's save backups, newest first.
#[tauri::command]
fn list_save_backups(game_id: String) -> Result<Vec<boiler_core::saves::BackupListing>, String> {
    let root = effective_games_root();
    boiler_core::saves::list_save_backups(&root, &game_id).map_err(|e| e.to_string())
}

/// Restore a save backup into the game directory. `zip_path` selects a specific
/// backup; omit it to restore the newest one. Zip-slip guarded.
#[tauri::command]
fn restore_game_saves(game_id: String, zip_path: Option<String>) -> Result<Vec<String>, String> {
    let root = effective_games_root();
    boiler_core::saves::restore_game_saves(&root, &game_id, zip_path.as_deref())
        .map_err(|e| e.to_string())
}

/// Persist that a game has launched at least once (drives the one-time
/// Windows Firewall first-launch tip in the UI). Backward compatible: records
/// without the field simply start as `false`.
#[tauri::command]
fn mark_first_launched(game_id: String) -> Result<(), String> {
    install::mark_first_launched(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

/// Host OS identifier (`std::env::consts::OS`), so the frontend can gate
/// Windows-only affordances without guessing from the user agent.
#[tauri::command]
fn host_platform() -> &'static str {
    std::env::consts::OS
}

/// Toggle native window fullscreen for Big Picture / couch mode. Used by the
/// UI's gamepad toggle button (and mirrored by the `--big-picture` launch
/// flag, which boots handhelds/HTPCs straight into fullscreen). The CSS
/// `.big-picture` layout class is applied separately by the frontend.
#[tauri::command]
fn set_big_picture(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_owned())?;
    window
        .set_fullscreen(enabled)
        .map_err(|e| format!("fullscreen toggle failed: {e}"))
}

/// Whether native fullscreen (Big Picture) is currently active. The frontend
/// uses this at startup to sync its `.big-picture` layout with a launch that
/// passed `--big-picture` on the command line.
#[tauri::command]
fn big_picture_active(app: tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_fullscreen().ok())
        .unwrap_or(false)
}

/// Exit the application from the Big Picture Quick Overlay ("Quit OpenBoiler").
#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

/// Escape a value for embedding inside a PowerShell single-quoted string
/// (only `'` needs doubling). Used to build injection-proof netsh arguments.
#[cfg(target_os = "windows")]
fn ps_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Request a Windows Firewall inbound-allow rule for an installed game's
/// verified executable via an elevated (UAC) PowerShell `netsh advfirewall`
/// call. The executable path is resolved strictly from the install record
/// inside the managed games root — arbitrary frontend-supplied paths are never
/// accepted, and traversal or symlink escapes are rejected.
#[cfg(target_os = "windows")]
#[tauri::command]
fn allow_game_firewall(game_id: String) -> Result<String, String> {
    use std::process::Command;

    let root = effective_games_root();
    let safe_id = install::sanitize_component(&game_id).map_err(|e| e.to_string())?;
    let record = install::read_install_record(&root, &safe_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("game '{safe_id}' is not installed"))?;

    // Resolve the executable strictly inside the managed game directory.
    let game_dir = root.join(&safe_id);
    let canon_dir = game_dir
        .canonicalize()
        .map_err(|_| format!("game directory missing for '{safe_id}'"))?;
    let exec_path = game_dir.join(&record.exec);
    let canon_exec = exec_path.canonicalize().map_err(|_| {
        format!(
            "executable '{}' is missing — repair the install before allowing firewall access",
            record.exec
        )
    })?;
    if !canon_exec.is_file() || !canon_exec.starts_with(&canon_dir) {
        return Err(
            "refusing to allow firewall access for a path outside the managed game directory"
                .to_owned(),
        );
    }

    // Rule name and program path are embedded as PowerShell single-quoted
    // strings (only `'` doubled), so no user/record-controlled character can
    // break out into additional commands. The inner script writes a marker on
    // success; the outer elevated shell waits for it, then we inspect the
    // marker to distinguish "rule added" from "UAC canceled".
    let rule_name = format!("OpenBoiler - {}", record.game_id);
    let inner = format!(
        "$ErrorActionPreference='Stop'; netsh advfirewall firewall add rule name={} dir=in action=allow program={} enable=yes profile=private,public; Set-Content -LiteralPath (Join-Path $env:TEMP 'openboiler-fw-marker.txt') 'ok'",
        ps_single_quote(&rule_name),
        ps_single_quote(&canon_exec.to_string_lossy())
    );
    let marker = std::env::temp_dir().join("openboiler-fw-marker.txt");
    let _ = std::fs::remove_file(&marker);

    // Outer shell: raise UAC via Start-Process -Verb RunAs and wait for the
    // elevated child. The inner script is passed as a base64 (-EncodedCommand)
    // argument so no quoting can survive into the elevated process. A canceled
    // UAC prompt (or one blocked by group policy) surfaces as a Win32Exception
    // with ERROR_CANCELLED (1223); catching it here keeps the raw PowerShell
    // exception trace away from the user and maps to a clean status instead.
    let encoded = encode_powershell_base64(&inner);
    let outer = format!(
        "$ErrorActionPreference='Stop'; try {{ Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand',{}) -Verb RunAs -Wait }} catch [System.ComponentModel.Win32Exception] {{ exit 1223 }} catch {{ exit 1 }}",
        ps_single_quote(&encoded)
    );

    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
        .status()
        .map_err(|e| format!("failed to launch the Windows UAC elevation prompt: {e}"))?;

    // ERROR_CANCELLED (1223): the user declined the UAC prompt or policy
    // blocked elevation. Report it plainly instead of a raw exception trace.
    if status.code() == Some(1223) {
        return Err("The UAC prompt was canceled, so no firewall rule was added. You can retry any time — single-player and joining online servers work without this rule; only hosting requires inbound access.".to_owned());
    }

    // The marker only exists when netsh actually succeeded inside the
    // elevated process; a failed elevation leaves it absent.
    let added = status.success() && marker.exists();
    let _ = std::fs::remove_file(&marker);
    if added {
        Ok(format!(
            "Firewall rule '{rule_name}' added for {}",
            canon_exec.display()
        ))
    } else {
        Err("The Windows Firewall rule was not added — the UAC prompt may have been canceled, or elevation is blocked by policy.".to_owned())
    }
}

/// UTF-16LE base64 encoding expected by `powershell.exe -EncodedCommand`,
/// implemented locally so no extra dependency or helper process is needed.
#[cfg(target_os = "windows")]
fn encode_powershell_base64(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity((bytes.len() / 3 + 1) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Non-Windows stub: firewall rules are a Windows-only concept.
#[cfg(not(target_os = "windows"))]
#[tauri::command]
fn allow_game_firewall(_game_id: String) -> Result<String, String> {
    Err("Windows Firewall management is only available on Windows; this action is unsupported on this platform.".to_owned())
}

// ---------------------------------------------------------------------------
// Local imports, library metadata, overrides, snapshots, desktop integration
// ---------------------------------------------------------------------------

/// Payload for importing a manual game entry (binary/AppImage/Wine .exe).
#[derive(Debug, Deserialize)]
struct LocalGameInput {
    game_id: String,
    title: String,
    exec_path: String,
    /// "binary" | "appimage" | "wine-exe" | "native-exe"
    #[serde(default = "default_kind")]
    kind: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Optional icon/cover path copied into the managed icons directory.
    #[serde(default)]
    icon_path: Option<String>,
}

fn default_kind() -> String {
    "binary".to_owned()
}

#[tauri::command]
fn import_local_game(input: LocalGameInput) -> Result<library::LocalGameEntry, String> {
    let root = effective_games_root();
    let kind = match input.kind.as_str() {
        "binary" => library::LocalGameKind::Binary,
        "appimage" => library::LocalGameKind::AppImage,
        "wine-exe" | "wineexe" => library::LocalGameKind::WineExe,
        // Native Windows .exe (spawned directly, no Wine).
        "native-exe" | "nativeexe" | "native" => library::LocalGameKind::NativeExe,
        other => return Err(format!("unknown kind '{other}'")),
    };
    let entry = library::LocalGameEntry {
        game_id: input.game_id,
        title: input.title,
        exec_path: input.exec_path,
        kind,
        args: input.args,
        env: input.env,
        icon_path: None,
        imported_at_unix: 0,
    };
    let saved = library::import_local_game(&root, entry).map_err(|e| e.to_string())?;
    if let Some(icon) = &input.icon_path {
        library::copy_icon(&root, &saved.game_id, std::path::Path::new(icon))
            .map_err(|e| e.to_string())?;
    }
    Ok(saved)
}

#[tauri::command]
fn remove_local_game(game_id: String) -> Result<(), String> {
    library::remove_local_game(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_favorite(game_id: String, favorite: bool) -> Result<library::GameMeta, String> {
    library::set_favorite(&effective_games_root(), &game_id, favorite).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_hidden(game_id: String, hidden: bool) -> Result<library::GameMeta, String> {
    library::set_hidden(&effective_games_root(), &game_id, hidden).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::add_tag(&effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
fn remove_tag(game_id: String, tag: String) -> Result<library::GameMeta, String> {
    library::remove_tag(&effective_games_root(), &game_id, &tag).map_err(|e| e.to_string())
}

#[tauri::command]
fn add_play_seconds(game_id: String, seconds: u64) -> Result<library::GameMeta, String> {
    library::add_play_seconds(&effective_games_root(), &game_id, seconds).map_err(|e| e.to_string())
}

/// Per-game runner overrides persisted beside the sources config.
fn overrides_path() -> std::path::PathBuf {
    boiler_core::sources::user_config_path().with_file_name("boiler-overrides.json")
}

fn load_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
    let path = overrides_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        Err(_) => Ok(BTreeMap::new()),
    }
}

fn save_overrides(map: &BTreeMap<String, RunnerOverrides>) -> Result<(), String> {
    let path = overrides_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Atomic tmp + rename so a crash never leaves half-written state.
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_runner_overrides() -> Result<BTreeMap<String, RunnerOverrides>, String> {
    load_overrides()
}

#[tauri::command]
fn set_runner_overrides(
    game_id: String,
    overrides: Option<RunnerOverrides>,
) -> Result<BTreeMap<String, RunnerOverrides>, String> {
    let mut map = load_overrides()?;
    match overrides {
        Some(o) => {
            map.insert(game_id, o);
        }
        None => {
            map.remove(&game_id);
        }
    }
    save_overrides(&map)?;
    Ok(map)
}

#[tauri::command]
fn detect_runners() -> Vec<runner::DetectedRunner> {
    runner::detect_runners()
}

/// Structured runner/runtime capability report for the Settings "Runners &
/// Runtimes Quick Setup Guide" and catalog playability badges: live Detected /
/// Not-Installed status per relevant runtime on this host OS.
#[tauri::command]
fn runner_capabilities() -> Vec<runner::RunnerCapability> {
    runner::runner_capabilities()
}

#[tauri::command]
fn disk_usage(game_id: String) -> Result<install::DiskUsage, String> {
    install::disk_usage_report(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn backup_prefix(game_id: String, dest: String) -> Result<String, String> {
    runner::backup_prefix(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&dest),
    )
    .map(|p| p.to_string_lossy().into_owned())
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn clear_shader_cache(game_id: String) -> Result<u64, String> {
    runner::clear_shader_cache(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn export_save_snapshot(game_id: String, dest_zip: String) -> Result<Vec<String>, String> {
    savesnap::export_save_snapshot(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&dest_zip),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn import_save_snapshot(game_id: String, src_zip: String) -> Result<Vec<String>, String> {
    savesnap::import_save_snapshot(
        &effective_games_root(),
        &game_id,
        std::path::Path::new(&src_zip),
    )
    .map_err(|e| e.to_string())
}

/// Generate an XDG `.desktop` shortcut for a library entry and return the
/// path plus the `boiler://` handler registration command.
#[tauri::command]
fn generate_desktop_entry(
    game_id: String,
    dest_dir: Option<String>,
) -> Result<serde_json::Value, String> {
    let root = effective_games_root();
    let rows = library::list_library(&root).map_err(|e| e.to_string())?;
    let row = rows
        .into_iter()
        .find(|r| match &r.source {
            library::LibrarySource::Installed(rec) => rec.game_id == game_id,
            library::LibrarySource::Local(e) => e.game_id == game_id,
        })
        .ok_or_else(|| format!("game '{game_id}' not found in the library"))?;

    let (title, exec_line, icon) = match &row.source {
        library::LibrarySource::Installed(rec) => (
            rec.game_id.clone(),
            desktop::render_exec_line("boiler-ui", std::slice::from_ref(&game_id)),
            None,
        ),
        library::LibrarySource::Local(e) => (
            e.title.clone(),
            desktop::render_exec_line(&e.exec_path, &e.args),
            e.icon_path.as_deref().map(std::path::PathBuf::from),
        ),
    };

    let dir = dest_dir.map(std::path::PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join(".local/share/applications"))
            .unwrap_or_else(|| root.join(".desktop-entries"))
    });
    let path = desktop::write_desktop_entry(&dir, &game_id, &title, &exec_line, icon.as_deref())
        .map_err(|e| e.to_string())?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(serde_json::json!({
        "path": path.to_string_lossy(),
        "mimeinfo": desktop::boiler_handler_mimeinfo(&file_name),
        "register_command": desktop::boiler_handler_register_command(&path).map_err(|e| e.to_string())?,
        "deep_link": desktop::boiler_url(&game_id).map_err(|e| e.to_string())?,
    }))
}

/// Create a native desktop shortcut (Windows .lnk / Linux .desktop / macOS
/// command launcher) for a library entry and return the written path.
#[tauri::command]
fn create_desktop_shortcut(game_id: String) -> Result<String, String> {
    let root = effective_games_root();
    let rows = library::list_library(&root).map_err(|e| e.to_string())?;
    let row = rows
        .into_iter()
        .find(|r| match &r.source {
            library::LibrarySource::Installed(rec) => rec.game_id == game_id,
            library::LibrarySource::Local(e) => e.game_id == game_id,
        })
        .ok_or_else(|| format!("game '{game_id}' not found in the library"))?;

    let (title, exec_path, args, work_dir) = match &row.source {
        library::LibrarySource::Installed(rec) => {
            let dir = root.join(&rec.game_id);
            let wd = if dir.is_dir() { Some(dir) } else { None };
            (
                rec.game_id.clone(),
                std::path::PathBuf::from(&rec.exec),
                rec.args.clone(),
                wd,
            )
        }
        library::LibrarySource::Local(e) => {
            let exec = std::path::PathBuf::from(&e.exec_path);
            let wd = exec.parent().map(|p| p.to_path_buf());
            (e.title.clone(), exec, e.args.clone(), wd)
        }
    };

    let spec = desktop::ShortcutSpec {
        game_id: &game_id,
        title: &title,
        exec_path: &exec_path,
        args: &args,
        work_dir: work_dir.as_deref(),
    };
    desktop::create_desktop_shortcut(&spec)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

/// Compare installed games against each enabled source's verified manifest.
#[tauri::command]
fn check_updates() -> Result<serde_json::Value, String> {
    let sources = resolved_sources()?;
    let root = effective_games_root();
    let mut out = Vec::new();
    for source in sources.into_iter().filter(|s| s.enabled) {
        match fetch_verified(&source.source_id) {
            Ok((manifest, _)) => {
                let available =
                    updates::check_updates_for_root(&root, &manifest).map_err(|e| e.to_string())?;
                for u in available {
                    out.push(serde_json::json!({
                        "source_id": source.source_id,
                        "game_id": u.game_id,
                        "installed_version": u.installed_version,
                        "latest_version": u.latest_version,
                    }));
                }
            }
            Err(e) => out.push(serde_json::json!({
                "source_id": source.source_id,
                "error": e,
            })),
        }
    }
    Ok(serde_json::Value::Array(out))
}

#[tauri::command]
fn rollback_game(game_id: String) -> Result<InstallRecord, String> {
    install::rollback_game(&effective_games_root(), &game_id).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Sources CRUD (persisted atomically to BOILER_SOURCES_CONFIG / OGL fallback)
// ---------------------------------------------------------------------------

/// Payload for creating or updating a custom source.
#[derive(Debug, Deserialize)]
struct SourceInput {
    source_id: String,
    name: String,
    manifest_url: String,
    pubkey_ed25519: String,
    #[serde(default)]
    extra_pubkey_ed25519: Vec<String>,
    /// Optional provenance metadata (license, homepage, upstream URL, etc.).
    #[serde(default)]
    license: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    redistribution: Option<String>,
    #[serde(default)]
    trademark_status: Option<String>,
}

#[tauri::command]
fn upsert_source(source: SourceInput) -> Result<Vec<ResolvedSource>, String> {
    if source.source_id.trim().is_empty() {
        return Err("source_id must not be empty".into());
    }
    let mut config = load_user_config();
    upsert_custom_source(
        &mut config,
        DefaultSource {
            source_id: source.source_id.clone(),
            name: source.name,
            manifest_url: source.manifest_url,
            pubkey_ed25519: source.pubkey_ed25519,
            extra_pubkey_ed25519: source.extra_pubkey_ed25519,
            enabled_by_default: true,
            license: source.license,
            homepage: source.homepage,
            source_url: source.source_url,
            redistribution: source.redistribution,
            trademark_status: source.trademark_status,
        },
    );
    save_user_config(&config).map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_source(source_id: String) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    remove_custom_source(&mut config, &source_id);
    save_user_config(&config).map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_source_enabled(source_id: String, enabled: bool) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    boiler_core::sources::set_source_enabled(&mut config, &source_id, enabled)
        .map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

#[tauri::command]
fn update_source_extra_keys(
    source_id: String,
    keys: Vec<String>,
) -> Result<Vec<ResolvedSource>, String> {
    let mut config = load_user_config();
    boiler_core::sources::set_source_extra_keys(&mut config, &source_id, keys)
        .map_err(|e| e.to_string())?;
    resolve_sources(&config).map_err(|e| e.to_string())
}

/// Parse a pasted `boiler://add-source?...` invite link or JSON/key-value
/// snippet into form fields. Pure parsing only: this NEVER adds or trusts a
/// source — the UI still requires explicit review + third-party confirmation.
#[tauri::command]
fn parse_feed_invite_command(input: String) -> Result<serde_json::Value, String> {
    let invite = parse_feed_invite(&input).map_err(|e| e.to_string())?;
    serde_json::to_value(&invite).map_err(|e| e.to_string())
}

/// "Test & Preview" preflight: fetch a remote manifest over HTTPS, verify its
/// Ed25519 signature against the pinned public key, and summarize what the
/// feed offers for this OS. Read-only — nothing is saved or trusted here.
#[tauri::command]
fn preview_feed(manifest_url: String, pubkey_ed25519: String) -> Result<serde_json::Value, String> {
    let preview =
        core_preview_remote_feed(&manifest_url, &pubkey_ed25519).map_err(|e| e.to_string())?;
    serde_json::to_value(&preview).map_err(|e| e.to_string())
}

/// "Test Local Feed File…" preflight: parse + summarize a local repo-v1.json
/// (signed or unsigned scaffold) for the developer feed workflow. Read-only —
/// nothing is installed, saved, or trusted here.
#[tauri::command]
fn preview_local_feed(
    manifest_path: String,
    pubkey_ed25519: String,
) -> Result<serde_json::Value, String> {
    let preview = boiler_core::sources::preview_local_feed(&manifest_path, &pubkey_ed25519)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(&preview).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Settings + diagnostics (typed IPC for the Settings view)
// ---------------------------------------------------------------------------

/// Typed app settings live in `boiler_core::settings` (Portable Mode aware);
/// the shell just exposes them over IPC.
type AppSettings = boiler_core::settings::AppSettings;

#[tauri::command]
fn get_settings() -> Result<AppSettings, String> {
    Ok(boiler_core::settings::load_settings())
}

#[tauri::command]
fn save_settings(settings: AppSettings) -> Result<(), String> {
    boiler_core::settings::save_settings(&settings).map_err(|e| e.to_string())
}

/// Portable Mode status for the Settings → General tab.
#[derive(Serialize)]
struct PortableStatus {
    portable: bool,
    base_dir: Option<String>,
    settings_path: String,
}

#[tauri::command]
fn portable_status() -> PortableStatus {
    let base = boiler_core::settings::portable_base();
    PortableStatus {
        portable: base.is_some(),
        base_dir: base.as_ref().map(|p| p.to_string_lossy().into_owned()),
        settings_path: boiler_core::settings::settings_path()
            .to_string_lossy()
            .into_owned(),
    }
}

/// Storage manager breakdown (active installs vs `.revisions` vs download cache).
#[tauri::command]
fn storage_report() -> Result<boiler_core::settings::StorageReport, String> {
    let root = effective_games_root();
    Ok(boiler_core::settings::storage_report(
        &root,
        Some(&catalog_cache_dir()),
    ))
}

/// Delete retained revisions beyond the configured retention (Settings → Storage).
#[tauri::command]
fn prune_revisions() -> Result<usize, String> {
    let settings = boiler_core::settings::load_settings();
    let root = effective_games_root();
    boiler_core::settings::prune_revisions(&root, settings.revision_retention)
        .map_err(|e| e.to_string())
}

/// Delete download-cache artifacts (staging archives + partial files).
#[tauri::command]
fn clear_download_cache() -> Result<u64, String> {
    let root = effective_games_root();
    boiler_core::settings::clear_download_cache(&root).map_err(|e| e.to_string())
}

/// Trust warning text shown before adding/enabling a third-party or custom feed.
#[tauri::command]
fn third_party_feed_warning() -> String {
    boiler_core::feedkey::THIRD_PARTY_FEED_WARNING.to_owned()
}

/// Current BitTorrent client limits (Settings view).
#[tauri::command]
fn get_torrent_limits() -> Result<boiler_core::torrent::TorrentLimits, String> {
    Ok(boiler_core::torrent::load_limits())
}

/// Persist BitTorrent client limits.
#[tauri::command]
fn set_torrent_limits(limits: boiler_core::torrent::TorrentLimits) -> Result<(), String> {
    boiler_core::torrent::save_limits(&limits).map_err(|e| e.to_string())
}

/// BitTorrent clients detected on PATH (aria2c / transmission-remote / rqbit).
#[tauri::command]
fn torrent_clients() -> Vec<&'static str> {
    boiler_core::torrent::available_clients()
}

/// Effective games root honoring the saved setting (env fallbacks stay in core).
fn effective_games_root() -> std::path::PathBuf {
    get_settings()
        .ok()
        .and_then(|s| s.games_root)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(install::default_games_root)
}

#[tauri::command]
fn runner_diagnostics() -> Vec<RunnerCheck> {
    runner::runner_diagnostics()
}

/// The CSP policy actually applied by Tauri (from tauri.conf.json), so the
/// self-check reports the real policy instead of guessing from a meta tag.
#[tauri::command]
fn app_csp(app: tauri::AppHandle) -> Option<String> {
    use tauri::utils::config::{Csp, CspDirectiveSources};
    match app.config().app.security.csp.as_ref()? {
        Csp::Policy(policy) => Some(policy.clone()),
        Csp::DirectiveMap(map) => {
            let mut parts: Vec<String> = map
                .iter()
                .map(|(directive, sources)| {
                    let joined = match sources {
                        CspDirectiveSources::Inline(s) => s.clone(),
                        CspDirectiveSources::List(l) => l.join(" "),
                    };
                    format!("{directive} {joined}")
                })
                .collect();
            parts.sort();
            Some(parts.join("; "))
        }
    }
}

/// Export a diagnostics bundle as JSON with secrets/tokens redacted.
#[tauri::command]
fn export_diagnostics() -> Result<String, String> {
    fn redact(key: &str, value: &str) -> String {
        let lower = key.to_lowercase();
        if lower.contains("token") || lower.contains("secret") || lower.contains("password") {
            "[REDACTED]".to_owned()
        } else {
            value.to_owned()
        }
    }

    let env_redacted: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| k.starts_with("BOILER_") || k.starts_with("OGL_"))
        .map(|(k, v)| (k.clone(), redact(&k, &v)))
        .collect();

    let bundle = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "games_root": effective_games_root().to_string_lossy(),
        "sources_config": boiler_core::sources::user_config_path().to_string_lossy(),
        "settings": get_settings().unwrap_or_default(),
        "env": env_redacted,
        "runner_checks": runner::runner_diagnostics(),
    });
    serde_json::to_string_pretty(&bundle).map_err(|e| e.to_string())
}

// ---------- native Windows gamepad input (XInput) ----------
// WebView2 frequently ignores controllers that were connected before launch and
// drops `gamepadconnected` events, so on Windows we poll XInput directly from a
// background thread at ~60 Hz. The DLL is loaded dynamically via LoadLibraryW +
// GetProcAddress — zero new Cargo dependencies. State changes (and connect /
// disconnect transitions) are emitted as `boiler://gamepad-input` Tauri events,
// which ui/gamepad.js merges with the HTML5 Gamepad API feed so Xbox pads work
// immediately even when plugged in before OpenBoiler launched.

/// Serialized snapshot of one controller slot, sent to the UI on every change.
#[cfg(target_os = "windows")]
#[derive(Clone, Serialize)]
struct GamepadInputState {
    connected: bool,
    name: String,
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    a: bool,
    b: bool,
    x: bool,
    y: bool,
    lb: bool,
    rb: bool,
    lt: bool,
    rt: bool,
    back: bool,
    start: bool,
    guide: bool,
}

/// Live count of launched game processes. While > 0 the native XInput poller
/// stays silent so controller input never leaks into OpenBoiler as ghost clicks.
static GAME_RUNNING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Spawn the native XInput polling thread (Windows only). A no-op elsewhere —
/// on Linux/macOS the HTML5 Gamepad API backend in gamepad.js covers every pad.
/// The main window handle lets the poller pause input while OpenBoiler is
/// unfocused (e.g. a launched game has focus).
#[cfg(target_os = "windows")]
fn spawn_native_gamepad_poller(app: tauri::AppHandle, window: Option<tauri::WebviewWindow>) {
    std::thread::spawn(move || unsafe { native_gamepad_loop(app, window) });
}

#[cfg(not(target_os = "windows"))]
fn spawn_native_gamepad_poller(_app: tauri::AppHandle, _window: Option<tauri::WebviewWindow>) {}

/// ~60 Hz XInput poll loop. Emits `boiler://gamepad-input` whenever any of the
/// four slots changes state (buttons, sticks past deadzone, connect/disconnect).
#[cfg(target_os = "windows")]
unsafe fn native_gamepad_loop(app: tauri::AppHandle, poll_window: Option<tauri::WebviewWindow>) {
    use std::ffi::c_void;

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut c_void) -> u32;

    // XINPUT_STATE (16 bytes): packet number, face/shoulder buttons, triggers,
    // and the two thumbsticks.
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct XInputState {
        dw_packet_number: u32,
        w_buttons: u16,
        b_left_trigger: u8,
        b_right_trigger: u8,
        s_thumb_lx: i16,
        s_thumb_ly: i16,
        s_thumb_rx: i16,
        s_thumb_ry: i16,
    }

    // XINPUT_GAMEPAD button flags.
    const BTN_LB: u16 = 0x0100;
    const BTN_RB: u16 = 0x0200;
    const BTN_BACK: u16 = 0x0008;
    const BTN_START: u16 = 0x0010;
    const BTN_GUIDE: u16 = 0x0400; // surfaced by some wrappers / Game Bar mappings
    const BTN_A: u16 = 0x1000;
    const BTN_B: u16 = 0x2000;
    const BTN_X: u16 = 0x4000;
    const BTN_Y: u16 = 0x8000;

    // Thumbstick deadzone matching the HTML5 backend in gamepad.js.
    const DEADZONE: i16 = (0.35 * i16::MAX as f32) as i16;

    // Analog trigger press threshold (XInput triggers are 0..=255). Past this
    // the trigger counts as pressed for the [LT / RT] Big Picture filter cycle.
    const TRIGGER_PRESSED: u8 = 30;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(
            module: *mut c_void,
            proc_name: *const u8,
        ) -> Option<unsafe extern "system" fn()>;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    // Prefer xinput1_4.dll (Windows 8+), fall back to the Vista-era xinput9_1_0.
    let mut module: *mut c_void = std::ptr::null_mut();
    for dll in ["xinput1_4.dll", "xinput9_1_0.dll"] {
        let name = wide(dll);
        module = LoadLibraryW(name.as_ptr());
        if !module.is_null() {
            break;
        }
    }
    if module.is_null() {
        return; // XInput unavailable: the HTML5 Gamepad API backend still works.
    }
    let mut get_state_proc: Option<unsafe extern "system" fn()> = None;
    for proc in ["XInputGetState", "XInputGetState@12"] {
        let name: Vec<u8> = proc.bytes().chain(std::iter::once(0)).collect();
        if let Some(f) = GetProcAddress(module, name.as_ptr()) {
            get_state_proc = Some(f);
            break;
        }
    }
    let Some(get_state_raw) = get_state_proc else {
        FreeLibrary(module);
        return;
    };
    let xinput_get_state: XInputGetStateFn = std::mem::transmute(get_state_raw);

    #[derive(Default, Clone, Copy, PartialEq)]
    struct SlotSnapshot {
        connected: bool,
        buttons: u16,
        dx: bool,
        dy: bool,
        lt: bool,
        rt: bool,
    }

    let mut prev = [SlotSnapshot::default(); 4];
    loop {
        for slot in 0..4u32 {
            let mut state = XInputState::default();
            let connected =
                xinput_get_state(slot, &mut state as *mut XInputState as *mut c_void) == 0;

            // Directional inputs: D-pad buttons plus the left stick past deadzone.
            // XInput's thumbstick Y axis is positive UP (sThumbLY > 0 = pushed up),
            // matching screen-up focus movement — the opposite sign of most HTML5
            // Gamepad API pads, so the comparisons must NOT be mirrored here.
            let (up, down, left, right) = if connected {
                (
                    state.w_buttons & 0x0001 != 0 || state.s_thumb_ly > DEADZONE,
                    state.w_buttons & 0x0002 != 0 || state.s_thumb_ly < -DEADZONE,
                    state.w_buttons & 0x0004 != 0 || state.s_thumb_lx < -DEADZONE,
                    state.w_buttons & 0x0008 != 0 || state.s_thumb_lx > DEADZONE,
                )
            } else {
                (false, false, false, false)
            };

            // Pause controller input while a launched game is running or the
            // OpenBoiler window is unfocused: playing a game with the same pad
            // must never send ghost D-Pad/A clicks to OpenBoiler in the background.
            // The snapshot still tracks live state so inputs held across the
            // pause do not re-fire as fresh edges when focus returns.
            let paused = GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed) > 0
                || poll_window
                    .as_ref()
                    .map(|w| !w.is_focused().unwrap_or(true))
                    .unwrap_or(false);
            // Analog triggers past the press threshold ([LT / RT] filter cycle).
            let (lt, rt) = if connected {
                (
                    state.b_left_trigger >= TRIGGER_PRESSED,
                    state.b_right_trigger >= TRIGGER_PRESSED,
                )
            } else {
                (false, false)
            };

            if paused {
                // Couch Select + Start quick-return chord: fires on the rising
                // edge of Back+Start held together EVEN WHILE input is paused
                // (a game is running or the window is unfocused), so the couch
                // player can always summon OpenBoiler back to the foreground.
                let both_now =
                    connected && state.w_buttons & (BTN_BACK | BTN_START) == (BTN_BACK | BTN_START);
                let prev_snap = prev[slot as usize];
                let both_before =
                    prev_snap.buttons & (BTN_BACK | BTN_START) == (BTN_BACK | BTN_START);
                if both_now && !both_before {
                    let _ = app.emit("boiler://couch-chord", serde_json::json!({ "slot": slot }));
                }
                prev[slot as usize] = SlotSnapshot {
                    connected,
                    buttons: if connected { state.w_buttons } else { 0 },
                    dx: left || right,
                    dy: up || down,
                    lt,
                    rt,
                };
                continue;
            }

            let snap = SlotSnapshot {
                connected,
                buttons: if connected { state.w_buttons } else { 0 },
                dx: left || right,
                dy: up || down,
                lt,
                rt,
            };
            if snap == prev[slot as usize] {
                continue; // no change in this slot: stay quiet until something moves.
            }
            prev[slot as usize] = snap;

            let payload = GamepadInputState {
                connected,
                name: format!("Xbox Controller ({})", slot + 1),
                up,
                down,
                left,
                right,
                a: connected && state.w_buttons & BTN_A != 0,
                b: connected && state.w_buttons & BTN_B != 0,
                x: connected && state.w_buttons & BTN_X != 0,
                y: connected && state.w_buttons & BTN_Y != 0,
                lb: connected && state.w_buttons & BTN_LB != 0,
                rb: connected && state.w_buttons & BTN_RB != 0,
                lt,
                rt,
                back: connected && state.w_buttons & BTN_BACK != 0,
                start: connected && state.w_buttons & BTN_START != 0,
                guide: connected && state.w_buttons & BTN_GUIDE != 0,
            };
            let _ = app.emit("boiler://gamepad-input", &payload);
        }
        std::thread::sleep(std::time::Duration::from_millis(16)); // ~60 Hz
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Shared per-game cancellation/pause handles for live transfers.
        .manage(TransferRegistry::default())
        // One-shot stale-job recovery: any `active`/`queued` job left behind by
        // a previously closed/crashed session is transitioned to `paused` on
        // disk before the UI can poll, so frozen transfers never persist across
        // restarts. Runtime commands deliberately use the non-normalizing
        // `current_jobs` overlay instead, so live workers are never overwritten.
        .setup(|app| {
            // `--big-picture` boots handhelds/HTPCs (Steam Deck, ROG Ally,
            // living-room PCs) straight into fullscreen couch mode; the UI's
            // gamepad toggle button flips the same state at runtime.
            if std::env::args().any(|a| a == "--big-picture") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_fullscreen(true);
                }
            }
            let root = effective_games_root();
            if let Err(e) = queue::load_queue_normalized(&root) {
                eprintln!("queue startup normalization skipped: {e}");
            }
            // Auto-prune retained revisions beyond the user's configured count
            // (Settings → Storage). Best effort: failures never block startup.
            let settings = boiler_core::settings::load_settings();
            if settings.auto_prune_revisions {
                match boiler_core::settings::prune_revisions(&root, settings.revision_retention) {
                    Ok(0) => {}
                    Ok(n) => eprintln!("auto-pruned {n} old revision(s)"),
                    Err(e) => eprintln!("revision auto-prune skipped: {e}"),
                }
            }
            // Native XInput poller (~60 Hz, Windows only): makes controllers that
            // were plugged in before launch work immediately despite WebView2's
            // flaky `gamepadconnected` delivery. No-op on other platforms. The
            // window handle lets the poller pause while OpenBoiler is unfocused.
            spawn_native_gamepad_poller(app.handle().clone(), app.get_webview_window("main"));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_sources,
            refresh_catalog,
            refresh_all_catalogs,
            import_catalog_file,
            trust_warnings,
            list_installed,
            library,
            list_library,
            install_game,
            verify_installed,
            verify_install_report,
            uninstall_game,
            rollback_game,
            launch_game,
            launch_dry_run,
            game_running_count,
            close_running_games,
            focus_main_window,
            backup_game_saves,
            list_save_backups,
            restore_game_saves,
            mark_first_launched,
            host_platform,
            set_big_picture,
            big_picture_active,
            quit_app,
            allow_game_firewall,
            check_updates,
            import_local_game,
            remove_local_game,
            set_favorite,
            set_hidden,
            add_tag,
            remove_tag,
            add_play_seconds,
            get_runner_overrides,
            set_runner_overrides,
            detect_runners,
            runner_capabilities,
            disk_usage,
            backup_prefix,
            clear_shader_cache,
            export_save_snapshot,
            import_save_snapshot,
            generate_desktop_entry,
            create_desktop_shortcut,
            upsert_source,
            delete_source,
            set_source_enabled,
            update_source_extra_keys,
            parse_feed_invite_command,
            preview_feed,
            get_settings,
            save_settings,
            portable_status,
            storage_report,
            prune_revisions,
            clear_download_cache,
            runner_diagnostics,
            export_diagnostics,
            third_party_feed_warning,
            get_torrent_limits,
            set_torrent_limits,
            torrent_clients,
            pick_path,
            open_external_url,
            open_install_folder,
            preview_local_feed,
            app_csp,
            bundled_seed_provenance,
            queue_list,
            queue_pause,
            queue_resume,
            queue_retry,
            queue_cancel,
            queue_clear,
            scan_folder,
            import_scan_candidate,
            detect_external_installs,
            adopt_external_install,
            scaffold_feed,
            generate_feed_key,
            sign_feed_manifest,
            publish_feed_bundle,
            verify_feed_bundle,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenBoiler");
}
