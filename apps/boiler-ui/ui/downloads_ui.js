// OpenBoiler UI — Downloads / Transfers view, mini transfer drawer, install
// flow and the queue poll loop. Split out of app.js so the orchestrator stays
// focused; catalog/library state still flows through core.js `state`.
import {
  state, actions, $, escapeHtml, formatBytes, formatSpeed, jobIsDownloading,
  formatEta, toast, pushBanner,
  allGames, isInstalled, effectiveTarget, externalUrlFor,
} from "./core.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

// Click-clobber guard: renderDownloads() replaces #downloads-list's innerHTML on
// every progress event and poll tick. A re-render landing between mousedown and
// mouseup destroys the pressed button, so the browser never fires `click` — which
// made Pause/Cancel look dead during active transfers. While any pointer button
// is held we defer row re-renders and flush them once the press completes.
let downloadsRenderPending = false;
document.addEventListener("pointerdown", () => { state.pointerHeld = true; }, true);
document.addEventListener("pointerup", () => {
  state.pointerHeld = false;
  if (downloadsRenderPending) { downloadsRenderPending = false; renderDownloads(); }
}, true);

// ---------- Downloads / Transfers view ----------

export function jobStateBadge(job) {
  switch (job.state) {
    case "active": return '<span class="pill green">active</span>';
    case "queued": return '<span class="pill">queued</span>';
    case "paused": return '<span class="pill amber">paused</span>';
    case "done": return `<span class="pill green">&#x2713; done${job.digest_verified ? " · digest verified" : ""}</span>`;
    case "error": return '<span class="pill red">&#x26a0; error</span>';
    default: return '<span class="pill">cancelled</span>';
  }
}

export function jobEtaSeconds(job) {
  if (!job.bytes_per_sec || job.bytes_per_sec <= 0 || !job.total_bytes) return null;
  const remaining = Math.max(0, job.total_bytes - job.done_bytes);
  return remaining / job.bytes_per_sec;
}

export function renderDownloads() {
  const list = $("downloads-list");
  if (!list) return;
  // Never swap rows out from under a held pointer press: the deferred re-render
  // flushes on pointerup (see the click-clobber guard above).
  if (state.pointerHeld) { downloadsRenderPending = true; return; }
  // Fallback merge: a direct install may still be fetching its manifest before
  // queue.json gets an entry, so any game visibly downloading in the drawer but
  // missing from the persisted queue is synthesized as an "active" row. This
  // guarantees Downloads / Transfers never shows "No transfers" mid-download.
  const jobIds = new Set(state.jobs.map((j) => j.game_id));
  const pendingJobs = [...state.queue.entries()]
    .filter(([id]) => !jobIds.has(id))
    .map(([id, live]) => ({
      game_id: id,
      source_id: "catalog",
      state: "active",
      transport: "https",
      total_bytes: live.bytesTotal || 0,
      done_bytes: live.bytesDone || 0,
      bytes_per_sec: 0,
      updated_unix: Date.now() / 1000,
      digest_verified: false,
    }));
  const jobs = pendingJobs.concat(state.jobs).sort((a, b) => (b.updated_unix || 0) - (a.updated_unix || 0));
  $("downloads-empty").classList.toggle("hidden", jobs.length > 0);

  const active = jobs.filter((j) => j.state === "active" || j.state === "queued");
  const done = jobs.filter((j) => j.state === "done");
  const failed = jobs.filter((j) => ["error", "cancelled"].includes(j.state));
  $("queue-summary").textContent = jobs.length === 0
    ? "No transfers yet."
    : `${active.length} active/queued · ${done.length} completed · ${failed.length} failed`;

  list.innerHTML = jobs.map((rawJob) => {
    // Single source of truth for live telemetry: merge the newest progress-event
    // values (the drawer's state) into the persisted queue row so the Downloads /
    // Transfers rows and the mini drawer always show identical bytes/percentage.
    const live = state.queue.get(rawJob.game_id);
    const job = live && rawJob.state === "active"
      ? { ...rawJob, done_bytes: live.bytesDone ?? rawJob.done_bytes, total_bytes: live.bytesTotal || rawJob.total_bytes }
      : rawJob;
    // A live verifying/extracting phase means the byte stream already ended, so
    // speed/ETA must not render even though the job is still "active".
    const postDownloadPhase = !!(live && ["verifying", "extracting"].includes(live.phase));
    const cancelling = state.cancelling.has(rawJob.game_id);
    const pct = job.total_bytes > 0 ? Math.min(100, (job.done_bytes / job.total_bytes) * 100) : null;
    // Speed/ETA only while actively downloading: paused/done/error rows show a
    // clean byte counter instead of stale telemetry.
    const downloading = jobIsDownloading(job) && !postDownloadPhase;
    const speed = downloading ? formatSpeed(job.bytes_per_sec) : "";
    const eta = downloading ? formatEta(jobEtaSeconds(job)) : "";
    // Per-mirror failure reasons so one dead link never hides alternatives.
    const mirrorErrors = Array.isArray(job.mirror_errors) && job.mirror_errors.length > 0
      ? `<details class="meta mirror-errors"><summary>${job.mirror_errors.length} mirror${job.mirror_errors.length === 1 ? "" : "s"} failed</summary>
          <ul>${job.mirror_errors.map((m) => `<li><code>${escapeHtml(m.url)}</code><div>${escapeHtml(m.reason)}</div></li>`).join("")}</ul>
        </details>`
      : "";
    const pausing = state.pausing.has(rawJob.game_id);
    const retryable = ["error", "cancelled"].includes(job.state);
    // Live post-download phases (from the progress event stream) override the
    // byte readout so large archives never look frozen at 100% / ETA 0s.
    const phaseLabel = job.state === "active" && postDownloadPhase
      ? (live.phase === "verifying" ? "Verifying integrity&hellip;" : "Extracting files&hellip;")
      : null;
    return `
    <div class="row">
      <div class="grow">
        <h3>${escapeHtml(job.game_id)} ${jobStateBadge(job)}
          <span class="pill" title="Transport mode">${job.transport === "torrent" ? "BitTorrent" : "HTTPS mirror"}</span>
        </h3>
        <div class="meta">${phaseLabel ?? `${formatBytes(job.done_bytes)} / ${job.total_bytes > 0 ? formatBytes(job.total_bytes) : "?"}${speed ? ` · ${speed}` : ""}${eta ? ` · ETA ${eta}` : ""}`} · source: ${escapeHtml(job.source_id)}${job.state === "done" && job.digest_verified ? ' · <span class="pill green" title="BLAKE3/SHA-256 verified after download">&#x2713; digest verified</span>' : ""}</div>
        ${job.error ? `<div class="meta" style="color:var(--red,#e5534b)">${escapeHtml(job.error)}</div>` : ""}
        ${mirrorErrors}
        ${phaseLabel ? `
        <div class="progress-track"><div class="progress-fill indeterminate" style="width:100%"></div></div>`
        : (job.state === "active" || job.state === "queued") && pct != null ? `
        <div class="progress-track"><div class="progress-fill" style="width:${pct.toFixed(1)}%"></div></div>` : ""}
      </div>
      ${(job.state === "active" || job.state === "queued") && !cancelling && !pausing ? `<button class="btn secondary" data-queue-pause="${escapeHtml(job.game_id)}">Pause</button>` : ""}
      ${pausing ? `<button class="btn secondary" disabled>Pausing&hellip;</button>` : ""}
      ${cancelling ? `<button class="btn secondary" disabled>Cancelling&hellip;</button>` : ""}
      ${job.state === "paused" ? `<button class="btn secondary" data-queue-resume="${escapeHtml(job.game_id)}">Resume</button>` : ""}
      ${retryable && !cancelling ? `<button class="btn" data-queue-retry="${escapeHtml(job.game_id)}" title="Re-queue this transfer">&#x21bb; Retry</button>` : ""}
      ${job.state === "done" ? `<button class="btn secondary" data-open-folder="${escapeHtml(job.game_id)}" title="Show the installed game's folder">Open Install Folder</button>` : ""}
      ${!["done", "cancelled"].includes(job.state) ? `<button class="btn danger" data-queue-cancel="${escapeHtml(job.game_id)}"${cancelling ? " disabled" : ""}>Cancel</button>` : ""}
    </div>`;
  }).join("");

  list.querySelectorAll("[data-open-folder]").forEach((b) => b.addEventListener("click", async () => {
    try { await invoke("open_install_folder", { gameId: b.dataset.openFolder }); }
    catch (e) { toast(String(e), "error"); }
  }));

  list.querySelectorAll("[data-queue-pause]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.queuePause;
    if (state.pausing.has(id)) return; // ignore double-clicks while the worker suspends
    state.pausing.add(id);
    renderDownloads(); // immediately show "Pausing…" so the click always feels acknowledged
    try {
      state.jobs = await invoke("queue_pause", { gameId: id });
      syncDrawerWithJobs();
      refreshQueueUi();
    } catch (e) { toast(`Pause failed for ${id}: ${e}`, "error"); }
    finally { state.pausing.delete(id); renderDownloads(); }
  }));
  list.querySelectorAll("[data-queue-resume]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.queueResume;
    // A fresh transfer for this game supersedes any leftover cancelling state.
    state.cancelling.delete(id);
    try { state.jobs = await invoke("queue_resume", { gameId: id }); syncDrawerWithJobs(); refreshQueueUi(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-queue-retry]").forEach((b) => b.addEventListener("click", async () => {
    try { state.jobs = await invoke("queue_retry", { gameId: b.dataset.queueRetry }); renderDownloads(); updateQueueBadge(); refreshQueue(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-queue-cancel]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.queueCancel;
    if (state.cancelling.has(id)) return; // ignore double-clicks while the worker aborts
    state.cancelling.add(id);
    renderDownloads(); // immediately show "Cancelling…" with buttons disabled
    try {
      state.jobs = await invoke("queue_cancel", { gameId: id });
      // Immediate feedback without waiting for the next poll or a manual Refresh:
      // drop the drawer entry now and clear the cancelling flag when the backend
      // already reports a terminal (cancelled) state; otherwise syncDrawerWithJobs
      // confirms it on the first poll tick once the worker aborts.
      const job = state.jobs.find((j) => j.game_id === id);
      if (!job || ["cancelled", "done", "error"].includes(job.state)) {
        state.queue.delete(id);
        renderQueue();
        state.cancelling.delete(id);
      }
      syncDrawerWithJobs();
      refreshQueueUi();
    } catch (e) {
      // Clear the in-flight flag so the row never sticks on "Cancelling…" after
      // an IPC failure, and surface a clean error toast.
      state.cancelling.delete(id);
      toast(`Cancel failed for ${id}: ${e}`, "error");
      renderDownloads();
    }
  }));
}

export function updateQueueBadge() {
  const active = state.jobs.filter((j) => j.state === "active" || j.state === "queued").length;
  const badge = $("queue-badge");
  const pill = $("queue-pill");
  if (badge) {
    badge.textContent = String(active);
    badge.classList.toggle("hidden", active === 0);
  }
  if (pill) {
    $("queue-pill-count").textContent = String(active);
    pill.classList.toggle("hidden", active === 0);
  }
  updateSteamFooterBar();
}

// ---------- persistent Steam-style bottom activity & download bar ----------

// Always-visible transfer telemetry strip at the bottom of <main> (mirrors the
// Steam client's download bar): live phase + per-job bytes/speed/ETA while a
// transfer runs, a paused summary when suspended, and an idle "manage
// downloads" state otherwise. Clicking / pressing Enter on it opens Downloads.
export function updateSteamFooterBar() {
  const bar = $("steam-footer-bar");
  if (!bar) return;
  const fill = $("steam-footer-fill");
  const statusEl = $("steam-footer-status");
  const detailEl = $("steam-footer-detail");
  const pctEl = $("steam-footer-pct");

  const activeJobs = state.jobs.filter((j) => j.state === "active" || j.state === "queued");
  const pausedCount = state.jobs.filter((j) => j.state === "paused").length;
  const doneCount = state.jobs.filter((j) => j.state === "done").length;

  const setFill = (pct) => { if (fill) fill.style.width = `${Math.max(0, Math.min(100, pct))}%`; };

  if (activeJobs.length > 0) {
    // Lead job: prefer an actively downloading one, else the newest active/queued.
    const live = state.queue.get(activeJobs[0].game_id);
    const job = live && ["verifying", "extracting"].includes(live.phase)
      ? { ...activeJobs[0], _phase: live.phase }
      : activeJobs.find((j) => j.state === "active") || activeJobs[0];
    const prog = state.queue.get(job.game_id);
    const total = (prog && prog.bytesTotal) || job.total_bytes || 0;
    const done = (prog && prog.bytesDone != null ? prog.bytesDone : job.done_bytes) || 0;
    const pct = total > 0 ? Math.min(100, (done / total) * 100) : 0;
    const phase = job._phase
      ? (job._phase === "verifying" ? "VERIFYING" : "EXTRACTING")
      : "DOWNLOADING";
    const speed = jobIsDownloading(job) && !job._phase ? formatSpeed(job.bytes_per_sec) : "";
    const eta = jobIsDownloading(job) && !job._phase ? formatEta(jobEtaSeconds(job)) : "";
    bar.classList.add("is-active");
    if (statusEl) statusEl.textContent = `${phase} ${activeJobs.indexOf(job) + 1} OF ${activeJobs.length}`;
    if (detailEl) {
      detailEl.textContent = [
        job.game_id,
        total > 0 ? `${formatBytes(done)}/${formatBytes(total)}` : formatBytes(done),
        speed, eta ? `ETA ${eta}` : "",
      ].filter(Boolean).join(" · ");
    }
    if (pctEl) pctEl.textContent = `${Math.round(pct)}%`;
    setFill(pct);
    return;
  }

  bar.classList.remove("is-active");
  if (pausedCount > 0) {
    if (statusEl) statusEl.textContent = "DOWNLOADS PAUSED";
    if (detailEl) detailEl.textContent = `${pausedCount} paused transfer${pausedCount === 1 ? "" : "s"} — click to resume`;
    if (pctEl) pctEl.textContent = "";
    setFill(0);
    return;
  }

  if (statusEl) statusEl.textContent = "MANAGE DOWNLOADS";
  if (detailEl) {
    detailEl.textContent = doneCount > 0
      ? `All downloads complete (${doneCount} finished)`
      : "No active transfers";
  }
  if (pctEl) pctEl.textContent = "";
  setFill(0);
}

let queuePollTimer = null;

// Drop drawer entries whose job has left the active set (done/cancelled/paused
// confirmed by the backend), so the mini drawer never outlives its transfer.
export function syncDrawerWithJobs() {
  let changed = false;
  for (const id of [...state.queue.keys()]) {
    // Keep entries whose install is still starting: queue.json may not have an
    // entry yet while the backend fetches/verifies the manifest.
    if (state.pendingInstalls.has(id)) continue;
    const job = state.jobs.find((j) => j.game_id === id);
    if (!job || !["active", "queued"].includes(job.state)) { state.queue.delete(id); changed = true; }
  }
  // A cancel is confirmed once the backend reports a terminal (or paused) state.
  for (const id of [...state.cancelling]) {
    const job = state.jobs.find((j) => j.game_id === id);
    if (!job || !["active", "queued"].includes(job.state)) state.cancelling.delete(id);
  }
  if (changed) renderQueue();
}

// Re-render the Downloads view and keep the poll timer alive exactly as long as
// there is live work (active/queued jobs or an in-flight cancel). Called after
// every queue mutation so UI updates never require a manual Refresh.
export function refreshQueueUi() {
  updateQueueBadge(); // also refreshes the Steam footer bar
  if (state.view === "downloads") renderDownloads();
  const hasActive = state.jobs.some((j) => j.state === "active" || j.state === "queued") || state.cancelling.size > 0;
  if (hasActive && !queuePollTimer) {
    queuePollTimer = setInterval(async () => {
      try {
        state.jobs = await invoke("queue_list") || [];
        syncDrawerWithJobs();
        updateQueueBadge();
        if (state.view === "downloads") renderDownloads();
        if (!state.jobs.some((j) => j.state === "active" || j.state === "queued") && state.cancelling.size === 0) {
          clearInterval(queuePollTimer); queuePollTimer = null;
        }
      } catch (_) { /* transient */ }
    }, 2500);
  } else if (!hasActive && queuePollTimer) {
    clearInterval(queuePollTimer); queuePollTimer = null;
  }
}

export async function refreshQueue() {
  try { state.jobs = await invoke("queue_list") || []; }
  catch { state.jobs = []; }
  // Keep optimistic rows for transfers the backend hasn't persisted yet (it
  // writes queue.json a moment after install_game is accepted), so poll ticks
  // never flicker the footer bar back to idle mid-download. Once the game
  // leaves pendingInstalls, the next refreshQueue() drops the synthetic row.
  for (const id of state.pendingInstalls) {
    if (!state.jobs.some((j) => j.game_id === id)) upsertOptimisticJob(id);
  }
  syncDrawerWithJobs();
  refreshQueueUi();
}

// Optimistically seed an active queue row the moment a UI-initiated transfer
// starts. The Steam footer bar and header badge derive their live state from
// state.jobs (backend `queue_list`), which stays empty until the worker has
// persisted queue.json — without this row #steam-footer-bar would sit idle on
// "MANAGE DOWNLOADS" while boiler://download-progress events already flow.
// The next refreshQueue() replaces state.jobs with backend truth, so a
// synthetic entry disappears automatically once the backend stops reporting it.
function upsertOptimisticJob(gameId) {
  if (state.jobs.some((j) => j.game_id === gameId)) return;
  state.jobs = [{
    game_id: gameId, source_id: "catalog", state: "active", transport: "https",
    total_bytes: null, done_bytes: 0, bytes_per_sec: 0, speed_bps: 0,
    updated_unix: Date.now() / 1000, digest_verified: false, mirror_errors: [],
  }, ...state.jobs];
}

// ---------- install + live progress drawer ----------

export async function startInstall(gameId) {
  const g = allGames().find((x) => x.id === gameId);
  if (!g || isInstalled(gameId)) return;
  // Hard UI guard: unverified / empty-digest targets never enqueue an in-app
  // download (that would fail with "BLAKE3 digest mismatch: expected , got").
  const eff = effectiveTarget(g);
  if (!eff) {
    const url = externalUrlFor(g);
    pushBanner({
      kind: "external-installer",
      title: `${g.title}: official download required`,
      body: g.availability_note || "This game has no digest-verified in-app artifact for your OS.",
      action_label: url ? "Open Download Page" : null,
      on_action: url ? async () => { await invoke("open_external_url", { url }); } : null,
    });
    return;
  }
  // A fresh install supersedes any leftover "Cancelling…" state for this game.
  state.cancelling.delete(gameId);
  state.pendingInstalls.add(gameId);
  upsertOptimisticJob(gameId); // footer bar + badge go live on the very first frame
  state.queue.set(gameId, { bytesDone: 0, bytesTotal: null, phase: "downloading" });
  state.queueDismissed = false; // new activity re-opens the drawer
  renderQueue();
  refreshQueueUi(); // show the pending row in Downloads / Transfers right away and start queue polling
  refreshQueue().catch(() => { /* transient — optimistic row keeps telemetry live */ });
  toast(`Download queued: ${g.title}`);
  try {
    // Runner-fallback installs (e.g. a verified Windows build on Linux via
    // Wine/Proton) pass the fallback target key explicitly; native installs
    // leave it null so the backend resolves the host target itself.
    await invoke("install_game", { sourceId: g.source_id, gameId, target: eff.viaRunner ? eff.key : null });
    toast(`${gameId} installed and verified`, "success");
    setTimeout(() => { state.queue.delete(gameId); renderQueue(); }, 1500);
    await actions.refreshInstalled();
    refreshQueue();
    actions.renderAll();
  } catch (e) {
    // The backend prefixes user Cancel/Pause aborts so they never surface as a
    // red install-failure toast; the Downloads row/drawer reflect the real state.
    const msg = String(e);
    if (!msg.startsWith("cancelled:") && !msg.startsWith("paused:")) {
      toast(`Install failed: ${e}`, "error");
    }
    refreshQueue();
  } finally {
    state.pendingInstalls.delete(gameId);
    renderQueue();
  }
}

// ---------- in-app guided setup installer (external HTTPS wizards) ----------

// Download an upstream setup wizard (.exe/.msi/.AppImage/.dmg or NSIS/Inno/MSI
// archive) over HTTPS and hand it to the backend worker, which runs it and
// reports back on `boiler://external-setup-done` (handled in app.js). Shares
// the live queue/drawer/footer-bar telemetry with digest-verified installs.
export async function startSetupInstaller(gameId, url) {
  if (!gameId || !url) return;
  // Hard guard: never stack a second setup download on top of a live one.
  if (state.pendingInstalls.has(gameId)) return;
  state.pendingInstalls.add(gameId);
  upsertOptimisticJob(gameId); // footer bar + badge go live on the very first frame
  state.queue.set(gameId, { bytesDone: 0, bytesTotal: null, phase: "downloading" });
  state.queueDismissed = false; // new activity re-opens the drawer
  renderQueue();
  refreshQueueUi(); // keep queue polling alive for the whole wizard download lifecycle
  refreshQueue().catch(() => { /* transient — optimistic row keeps telemetry live */ });
  toast(`Downloading upstream setup wizard for ${gameId} (unverified upstream binary — Windows SmartScreen / UAC will verify publisher)…`);
  try {
    await invoke("run_external_installer", { gameId, url });
  } catch (e) {
    state.queue.delete(gameId);
    state.pendingInstalls.delete(gameId);
    renderQueue();
    refreshQueue().catch(() => {}); // drop the optimistic row; backend truth wins
    toast(`Setup failed for ${gameId}: ${e}`, "error");
  }
}

// Setup wizard worker finished: clear the live transfer telemetry, then either
// auto-adopt the freshly installed executable into the Library or nudge the
// user to scan for it when detection found nothing (custom install folders).
listen("boiler://external-setup-done", async (event) => {
  const p = event.payload;
  if (!p || !p.game_id) return;
  state.queue.delete(p.game_id);
  state.pendingInstalls.delete(p.game_id);
  renderQueue();
  updateSteamFooterBar();
  // Drop any optimistic queue row for this game and resync with the backend so
  // the footer bar settles to its idle state exactly when the wizard is done.
  refreshQueue().catch(() => {});
  if (!p.ok) {
    toast(`Setup failed for ${p.game_id}: ${p.error || "unknown error"}`, "error");
    return;
  }
  try {
    if (p.detected_exec) {
      // Auto-adopt: the wizard installed into a standard OS location.
      await invoke("adopt_external_install", { execPath: p.detected_exec });
      await actions.refreshInstalled();
      actions.renderAll();
      toast(`✓ ${p.game_id} installed and added to your Library!`, "success");
    } else {
      await actions.refreshInstalled();
      actions.renderAll();
      pushBanner({
        kind: "external-setup",
        title: `Setup finished for ${p.game_id}`,
        body: "If you installed to a custom folder, use Library → Add / Scan Games to link the executable.",
        action_label: "Open Library",
        on_action: () => actions.switchView("library"),
      });
    }
  } catch (err) {
    toast(`Could not finish setup for ${p.game_id}: ${err}`, "error");
  }
});

export function renderQueue() {
  const drawer = $("queue-drawer");
  // The mini drawer stays out of the way when empty or explicitly dismissed;
  // it reappears automatically when a new transfer starts.
  const visible = state.queue.size > 0 && !state.queueDismissed;
  drawer.classList.toggle("hidden", !visible);
  $("queue-items").innerHTML = [...state.queue.entries()].map(([id, p]) => {
    const pct = p.bytesTotal ? Math.min(100, (p.bytesDone / p.bytesTotal) * 100) : null;
    // Post-download phases replace the stuck "100.0%" readout with a clear label.
    const phaseLabel = p.phase === "verifying" ? "Verifying integrity&hellip;"
      : p.phase === "extracting" ? "Extracting files&hellip;"
      : null;
    return `
      <div class="queue-item">
        <div class="label"><span>${escapeHtml(id)}</span><span>${phaseLabel ?? (pct != null ? pct.toFixed(1) + "%" : formatBytes(p.bytesDone))}</span></div>
        <div class="progress-track"><div class="progress-fill${phaseLabel ? " indeterminate" : ""}" style="width:${phaseLabel ? 100 : (pct ?? 4)}%"></div></div>
      </div>`;
  }).join("");
  updateSteamFooterBar(); // drawer + footer bar always show identical telemetry
}

// ---------- queue controls wiring (split out with the Downloads surface) ----------

$("queue-clear-btn").addEventListener("click", async () => {
  try { state.jobs = await invoke("queue_clear") || []; renderDownloads(); updateQueueBadge(); }
  catch (e) { toast(String(e), "error"); }
});

// ---------- queue mini-drawer dismissal ----------

$("queue-drawer-close").addEventListener("click", () => {
  state.queueDismissed = true;
  renderQueue();
});
