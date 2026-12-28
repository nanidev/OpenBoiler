// OpenBoiler UI — vanilla JS over Tauri v2 IPC. All verification and
// install logic lives in boiler-core; this file only renders state.
//
// ES-module orchestrator: shared primitives live in core.js, the unified
// cover/trailer media stage in trailer.js, collections/favorites helpers in
// collections.js, and the Settings view + its wiring in settings.js. The
// Downloads / Transfers surface lives in downloads_ui.js, the Library view
// (including its add/scan drawer and import forms) in library_ui.js, the
// detail/configure drawers + command palette in detail_ui.js, and Big Picture
// / couch mode in bigpicture.js, and the Sources view forms + feed wizard in
// sources_ui.js, and the Catalog card/row rendering + batched grid pipeline
// in catalog_ui.js. This file keeps view switching, global event wiring, the
// controller/OSK hooks on the shared `actions` registry (consumed by
// gamepad.js), and startup bootstrap.
import {
  state, actions, $, toast, pushBanner, clearBanners, allGames,
} from "./core.js";
import { toggleTrailerPlayback } from "./trailer.js";
import {
  metaFor, loadCollections, renderCollectionFilterOptions,
  syncCollectionSelects, toggleFavoriteGame, formatPlaytimeShort,
  GENRE_KEYWORDS, filteredGames, catalogPillCounts,
} from "./collections.js";
import {
  renderSettings, applyAppearance, SETTINGS_TABS, activateSettingsTab,
  openRunnerGuideModal,
} from "./settings.js";
import { renderDownloads, refreshQueue, renderQueue, updateQueueBadge, updateSteamFooterBar, startInstall, startSetupInstaller } from "./downloads_ui.js";
import { launchInstalledGame, renderLibrary, syncAvailableUpdates } from "./library_ui.js";
import {
  openDetail, closeDetail, openConfigure, openCouchModal, closeCouchModal,
  closeRunningGameNow, openPalette, closePalette,
  paletteStep, paletteRunSelected,
} from "./detail_ui.js";
import {
  setBigPicture, toggleBigPicture, runBpAction, cycleBpView, cycleBpFilter,
  openQuickOverlay, closeQuickOverlay, quickOverlayOpen, renderGlyphBar,
  applyBigPictureFocus, bpFocusedGame, moveBpFocus, syncBpViewSwitcher,
  activateBpFocus, detailsBpFocus,
} from "./bigpicture.js";
import {
  kbMove, kbJump, kbActivate, anyOverlayOpen, trapTabInOverlay,
} from "./kb_nav.js";
import { oskOpen, closeOsk } from "./osk.js";
import { renderCatalog, syncFavoritePills } from "./catalog_ui.js";
import "./sources_ui.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

export function renderAll() {
  renderCollectionFilterOptions();
  document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
  $(`${state.view}-view`).classList.add("active");
  document.querySelectorAll(".nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.view === state.view));
  if (state.view === "catalog") renderCatalog();
  if (state.view === "library") renderLibrary();
  if (state.view === "downloads") { renderDownloads(); refreshQueue(); }
  if (state.view === "sources" && actions.renderSources) actions.renderSources();
  if (state.view === "settings") renderSettings();
}

// ---------- state loading ----------

export async function refreshCatalogs() {
  toast("Refreshing catalogs…");
  // Double-refresh guard: one unified renderAll() runs when this resolves.
  state.catalogLoading = true;
  try {
    const result = await invoke("refresh_all_catalogs");
    // Per-source failures become dismissible banners with cause + remediation,
    // not raw stacked error toasts.
    state.snapshots = (result && result.snapshots) || [];
    const errors = (result && result.errors) || [];
    const stale = (result && result.stale) || [];
    clearBanners("source-error");
    for (const err of errors) {
      pushBanner({
        kind: "source-error",
        title: `Source failed: ${err.source_id} (${err.cause})`,
        body: err.message,
        remediation: err.remediation,
        action_label: "Retry all sources",
        on_action: refreshCatalogs,
      });
    }
    // Offline resilience: sources served from the last cached snapshot keep the
    // Catalog working; badge them so stale data is never mistaken for fresh.
    for (const sourceId of stale) {
      pushBanner({
        kind: "source-error",
        title: `Showing cached feed: ${sourceId}`,
        body: "This source could not be reached (offline?). The catalog below is the last successfully refreshed copy.",
        remediation: "Reconnect and hit Retry all sources to refresh it.",
      });
    }
    const n = allGames().length;
    if (n > 0) toast(`Catalog refreshed: ${n} verified games`, "success");
  } catch (e) {
    pushBanner({ kind: "source-error", title: "Catalog refresh failed", body: String(e), remediation: "Check your connection, then retry." });
  } finally {
    // Single unified paint: fresh catalog + install badges land in one render.
    state.catalogLoading = false;
    renderAll();
  }
}

export async function refreshInstalled() {
  // Install/uninstall changes disk footprint, so the Library's cached per-game
  // disk sizes are stale (the cache lives in library_ui.js).
  if (actions.clearLibDiskCache) actions.clearLibDiskCache();
  try { state.installed = await invoke("list_installed") || []; }
  catch { state.installed = []; }
  try { state.library = await invoke("library") || []; }
  catch { state.library = []; }
  try { state.rows = await invoke("list_library") || []; }
  catch { state.rows = []; }
  // Bounded sweep of standard OS install locations for externally installed
  // games (best-effort: detection failures never block the Library refresh).
  try { state.externalInstalls = await invoke("detect_external_installs") || []; }
  catch { state.externalInstalls = []; }
}

export function switchView(view) {
  const changed = state.view !== view;
  state.view = view;
  // The quick filter ribbon and #search focus only exist in the catalog: leaving
  // it always drops both so card navigation resumes immediately.
  if (view !== "catalog") { state.bpRibbonFocus = false; state.bpSearchFocus = false; }
  renderAll();
  syncBpViewSwitcher(); // slide the Big Picture tracker highlight to the new view
  // Smooth fade + subtle upward slide on every view switch (sidebar click,
  // [LB / RB], palette). GPU-composited transform/opacity only; the global
  // prefers-reduced-motion block collapses it for motion-sensitive users.
  if (changed) {
    const el = $(`${view}-view`);
    if (el) {
      el.classList.remove("view-enter");
      void el.offsetWidth; // restart the animation on rapid repeats
      el.classList.add("view-enter");
    }
  }
}

export function toggleMode() {
  state.mode = state.mode === "shelf" ? "dense" : "shelf";
  $("view-shelf").classList.toggle("active", state.mode === "shelf");
  $("view-dense").classList.toggle("active", state.mode !== "shelf");
  renderAll();
}

// ---------- native pickers (event delegation covers dynamic content) ----------

document.addEventListener("click", async (e) => {
  const btn = e.target.closest("[data-pick]");
  if (!btn) return;
  e.preventDefault();
  const mode = btn.dataset.pick === "folder" ? "folder" : "file";
  try {
    const picked = await invoke("pick_path", { mode, title: btn.title || null });
    if (picked && btn.dataset.target) $(btn.dataset.target).value = picked;
  } catch (err) { toast(String(err), "error"); }
});

// External links (Homepage, Source code, feed URLs): the Tauri webview does not
// open a system browser on its own, so route every https link through the
// validated `open_external_url` command instead. Delegated so dynamically
// rendered detail drawers and cards are covered too.
document.addEventListener("click", async (e) => {
  const a = e.target.closest('a[href^="https://"]');
  if (!a) return;
  e.preventDefault();
  try { await invoke("open_external_url", { url: a.href }); }
  catch (err) { toast(String(err), "error"); }
});

// ---------- wiring ----------

document.querySelectorAll(".nav-btn").forEach((b) =>
  b.addEventListener("click", () => switchView(b.dataset.view)));
$("view-shelf").addEventListener("click", () => { if (state.mode !== "shelf") toggleMode(); });
$("view-dense").addEventListener("click", () => { if (state.mode !== "dense") toggleMode(); });
$("bigpicture-btn").addEventListener("click", toggleBigPicture);
document.querySelectorAll("[data-bp-action]").forEach((b) =>
  b.addEventListener("click", () => runBpAction(b.dataset.bpAction)));
$("refresh-btn").addEventListener("click", refreshCatalogs);
$("search").addEventListener("input", (e) => { state.query = e.target.value; renderCatalog(); });
$("queue-pill").addEventListener("click", () => switchView("downloads"));

// Persistent Steam-style bottom activity bar: click or Enter/Space opens the
// Downloads / Transfers view (keyboard-accessible via role="button" + tabindex).
{
  const footer = $("steam-footer-bar");
  if (footer) {
    footer.addEventListener("click", () => switchView("downloads"));
    footer.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") { e.preventDefault(); switchView("downloads"); }
    });
  }
}

// ---------- catalog filter bar wiring ----------

// Populate the genre dropdown from the shared keyword map so pills and the
// select can never drift apart.
for (const genre of Object.keys(GENRE_KEYWORDS)) {
  const opt = document.createElement("option");
  opt.value = genre;
  opt.textContent = genre;
  $("genre-filter").appendChild(opt);
}

$("genre-filter").addEventListener("change", (e) => {
  state.catalogFilter.genre = e.target.value || "";
  renderCatalog();
});
$("sort-select").addEventListener("change", (e) => {
  state.catalogFilter.sort = e.target.value;
  renderCatalog();
});
$("runner-guide-btn").addEventListener("click", openRunnerGuideModal);

// Catalog Favorites pill: mirrors the Library "Favorites only" filter so both
// surfaces stay in sync and favorites are one click away from the catalog.
$("catalog-favorites-pill").addEventListener("click", () => {
  state.filters.favoritesOnly = !state.filters.favoritesOnly;
  syncFavoritePills();
  renderCatalog();
  renderLibrary();
});

// Collection filter selects (Catalog + Library) share one filter value so both
// surfaces always browse the same shelf.
for (const id of ["collection-filter", "lib-collection-filter"]) {
  $(id).addEventListener("change", (e) => {
    state.filters.collection = e.target.value;
    syncCollectionSelects();
    renderAll();
  });
}

document.addEventListener("keydown", (e) => {
  const typing = ["INPUT", "TEXTAREA"].includes(document.activeElement?.tagName);

  // Focus trap: while a modal overlay is open, Tab cycles inside it.
  if (e.key === "Tab" && trapTabInOverlay(e)) return;

  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    openPalette();
    return;
  }
  if (e.key === "F11") { e.preventDefault(); toggleBigPicture(); return; }
  if (e.key === "Escape") {
    // Esc closes the OSK first, then the Quick Overlay, then palettes/drawers.
    if (oskOpen()) { closeOsk(); return; }
    if (quickOverlayOpen()) { closeQuickOverlay(); return; }
    closePalette(); closeDetail(); return;
  }
  if (e.key === "/" && !typing) { e.preventDefault(); $("search").focus(); return; }

  if (!$("palette-overlay").classList.contains("hidden")) {
    if (e.key === "ArrowDown") { e.preventDefault(); paletteStep(1); }
    if (e.key === "ArrowUp") { e.preventDefault(); paletteStep(-1); }
    if (e.key === "Enter") { e.preventDefault(); paletteRunSelected(); }
    return;
  }

  // Arrow-key / Home / End grid navigation over the Catalog and Library views.
  // Skipped while typing or when a form control owns the arrows natively, and
  // never while a modal overlay is open (the trap above handles those).
  const ae = document.activeElement;
  const inFormCtl = !!ae && (["INPUT", "TEXTAREA", "SELECT"].includes(ae.tagName) || ae.isContentEditable);
  const gridNavKeys = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End"];

  // Arrow-key guard for lingering chrome focus: after clicking the Big Picture
  // toggle or a topbar/sidebar control, browser spatial-focus drift can land
  // back on #bigpicture-btn and re-trigger it. Swallow the native behavior and
  // route arrows cleanly into the active view's list/grid — or cycle the
  // Settings tabs when in Settings — with no overlay open.
  const onChromeCtl = !!ae && !inFormCtl && (
    ae.id === "bigpicture-btn" ||
    !!(ae.closest && (ae.closest("#topbar") || ae.closest(".topbar") ||
                      ae.closest("#sidebar") || ae.closest(".sidebar")))
  );
  if (onChromeCtl && gridNavKeys.includes(e.key) && !anyOverlayOpen()) {
    e.preventDefault();
    if (state.view === "settings") {
      const tabs = SETTINGS_TABS;
      let cur = -1;
      for (const t of document.querySelectorAll("#settings-tablist [role=tab]")) {
        if (t.getAttribute("aria-selected") === "true") cur = tabs.indexOf(t.dataset.settingsTab);
      }
      if (cur < 0) cur = 0;
      let next = null;
      if (e.key === "ArrowRight" || e.key === "ArrowDown") next = tabs[(cur + 1) % tabs.length];
      else if (e.key === "ArrowLeft" || e.key === "ArrowUp") next = tabs[(cur - 1 + tabs.length) % tabs.length];
      else if (e.key === "Home") next = tabs[0];
      else if (e.key === "End") next = tabs[tabs.length - 1];
      if (next) activateSettingsTab(next, true);
    } else if (state.view === "catalog" || state.view === "library") {
      switch (e.key) {
        case "ArrowUp": kbMove(0, -1); break;
        case "ArrowDown": kbMove(0, 1); break;
        case "ArrowLeft": kbMove(-1, 0); break;
        case "ArrowRight": kbMove(1, 0); break;
        case "Home": kbJump(false); break;
        case "End": kbJump(true); break;
      }
    } else if (["downloads", "sources"].includes(state.view) && typeof actions.gpStepView === "function") {
      // Hand off to the shared controller focus stepper so keyboard and gamepad
      // users move through the same control list.
      const dy = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1
        : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
      if (dy) actions.gpStepView(dy);
    }
    return;
  }

  if (!anyOverlayOpen() && !inFormCtl && (state.view === "catalog" || state.view === "library")) {
    if (gridNavKeys.includes(e.key)) {
      e.preventDefault();
      switch (e.key) {
        case "ArrowUp": kbMove(0, -1); break;
        case "ArrowDown": kbMove(0, 1); break;
        case "ArrowLeft": kbMove(-1, 0); break;
        case "ArrowRight": kbMove(1, 0); break;
        case "Home": kbJump(false); break;
        case "End": kbJump(true); break;
      }
      return;
    }
    // Enter activates the focused card/row (buttons and links keep native behavior).
    if (e.key === "Enter" && ae?.tagName !== "BUTTON" && ae?.tagName !== "A") {
      e.preventDefault();
      kbActivate();
    }
  }
});

// Canonical channel is boiler://download-progress; the backend also mirrors
// progress on the legacy ogl://download-progress alias for compatibility.
// Phases: "downloading" (byte transfer), "verifying" / "extracting"
// (post-download work that used to look like a stalled 100% download).
listen("boiler://download-progress", (event) => {
  const p = event.payload;
  if (!p || !["downloading", "verifying", "extracting"].includes(p.phase)) return;
  // Ignore events for jobs the backend already reports terminal: a late event
  // from an aborting worker must never resurrect a cancelled/done drawer entry.
  const job = state.jobs.find((j) => j.game_id === p.game_id);
  if (job && ["cancelled", "done", "error"].includes(job.state)) return;
  state.queue.set(p.game_id, { bytesDone: p.bytes_done, bytesTotal: p.bytes_total, phase: p.phase });
  // Mirror the live values into the in-memory queue rows so the Downloads /
  // Transfers view and the drawer render identical numbers between polls.
  if (job && job.state === "active") {
    job.done_bytes = p.bytes_done;
    if (p.bytes_total != null) job.total_bytes = p.bytes_total;
  }
  renderQueue();
  updateQueueBadge();
  updateSteamFooterBar(); // keep the persistent Steam-style bottom bar live
  if (state.view === "downloads") renderDownloads();
});

// Steam-style "Session finished" toast: Rust emits boiler://game-exited (see
// detach_and_track_playtime) once the last game exits and the window is back.
listen("boiler://game-exited", async (event) => {
  const p = event.payload;
  if (!p || !p.game_id) return;
  state.gameRunning = false;
  try { await refreshInstalled(); } catch (_) { /* best effort */ }
  renderAll();
  const title = allGames().find((x) => x.id === p.game_id)?.title || p.game_id;
  if (p.session_seconds >= 60) {
    toast(`Session finished · ${title} (+${Math.round(p.session_seconds / 60)}m played · Total ${formatPlaytimeShort(metaFor(p.game_id).play_seconds)})`, "success");
  } else {
    toast(`Session finished · ${title}`);
  }
});

// The `boiler://external-setup-done` handler (auto-adopt into the Library) and
// the `[data-run-setup]` delegation below live with the rest of the setup flow.

// In-app guided setup installer: one delegated listener covers every surface
// that renders primaryInstallButton() — #catalog-grid cards, the Big Picture
// hero, and the Game Detail sheet — so re-rendered buttons need no per-node wiring.
document.addEventListener("click", (e) => {
  const btn = e.target.closest("[data-run-setup]");
  if (!btn) return;
  startSetupInstaller(btn.dataset.runSetup, btn.dataset.setupUrl);
});

(async function init() {
  // Late-bound orchestrator actions for every leaf module. Registering them
  // here (instead of importing ./app.js from the views) keeps the ES-module
  // graph a strict DAG: no view module can trigger a circular-import TDZ
  // ReferenceError before renderCatalog() paints.
  Object.assign(actions, {
    refreshInstalled, renderAll, closeDetail,
    // (renderCatalog / scheduleCatalogBatches self-register from catalog_ui.js.)
    renderLibrary, renderDownloads, startInstall, runSetupInstaller: startSetupInstaller,
    openDetail, openConfigure, switchView, toggleMode, refreshCatalogs,
    syncAvailableUpdates, catalogPillCounts,
    launchInstalledGame, filteredGames,
    // Controller / Big Picture / OSK hooks consumed by gamepad.js through the
    // typed `actions` registry (replaces the old window.* function bus).
    applyBigPictureFocus, moveBpFocus, bpFocusedGame,
    toggleFavoriteGame, quickOverlayOpen, closeQuickOverlay, openQuickOverlay,
    toggleTrailerPlayback, closePalette, toggleBigPicture, cycleBpView, cycleBpFilter,
    detailsBpFocus, activateBpFocus, renderGlyphBar, openCouchModal, closeCouchModal,
    activateSettingsTab, kbMove,
    // HTML5 Select+Start chord detection (gamepad.js) mirrors the native
    // `boiler://couch-chord` listener wired at the bottom of init().
    onCouchChord: async () => {
      try { await invoke("focus_main_window"); } catch (_) {}
      openCouchModal();
    },
  });

  // Custom Collections / Shelves load synchronously from localStorage so the
  // first paint already shows shelf chips and filter options.
  state.collections = loadCollections();
  try { state.isWindows = (await invoke("host_platform")) === "windows"; }
  catch { state.isWindows = /Windows/i.test(navigator.userAgent); }
  // Default the local-import runner to a native .exe on Windows hosts.
  if (state.isWindows) { const k = $("li-kind"); if (k) k.value = "native-exe"; }
  try { state.sources = await invoke("list_sources") || []; } catch { state.sources = []; }
  try { state.settings = await invoke("get_settings"); applyAppearance(); } catch { /* defaults */ }
  // Big Picture launch flag: Rust already set native fullscreen in setup();
  // mirror the CSS layout + glyph bar so `--big-picture` boots straight in.
  let bpActive = false;
  try { bpActive = !!(await invoke("big_picture_active")); } catch (_) { /* older backend */ }
  if (bpActive) await setBigPicture(true, false);
  // "Start in Big Picture Mode" setting: enter BP layout on launch too.
  else if (state.settings && state.settings.start_big_picture) await setBigPicture(true, false);
  // First paint happens NOW: app shell + first batch of catalog cards from the
  // bundled seed. The heavy work that used to block startup — per-game library
  // verification and the OS install-location sweep behind "▶ Play (Detected)"
  // badges, plus runner capability detection — runs after paint and updates
  // badges smoothly when it lands.
  renderAll();
  // Double-refresh fix: refreshInstalled() only updates badges; the unified
  // renderAll() in refreshCatalogs()'s finally paints the grid exactly once.
  refreshInstalled().catch((e) => toast(String(e), "error"));
  invoke("runner_capabilities").then((caps) => { state.runnerCaps = caps || []; }).catch(() => {});
  refreshQueue(); // non-blocking; keeps the header badge in sync after restarts
  refreshCatalogs(); // non-blocking; bundled seed renders offline, remote sources may fail gracefully
  // Auto-check updates on launch (Settings → General). Non-blocking: results
  // populate the live "⬆ Update" badges in Library / detail sheets and raise a
  // dismissible banner when anything can be updated.
  if (!state.settings || state.settings.auto_check_updates !== false) {
    invoke("check_updates")
      .then((results) => {
        const updates = (results || []).filter((r) => r && r.game_id);
        if (!updates.length) return;
        syncAvailableUpdates(updates);
        renderLibrary(); // refresh badges even while another view is active
        pushBanner({
          kind: "update-available",
          title: `${updates.length} update${updates.length === 1 ? "" : "s"} available`,
          body: updates.slice(0, 4).map((u) => `${u.game_id}: v${u.installed_version} → v${u.latest_version}`).join("\n"),
          remediation: "Open the Library and use ⬆ Update to reinstall the newest build.",
          action_label: "View in Library",
          on_action: () => switchView("library"),
        });
      })
      .catch(() => { /* silent: update checks are best-effort */ });
  }

  // Couch quick-return modal wiring: native Select+Start chord events arrive
  // from Rust (works even while a game is running and input is paused); the
  // HTML5 backend calls actions.onCouchChord() directly. B/Start/Guide closes.
  $("couch-resume").addEventListener("click", closeCouchModal);
  $("couch-close-game").addEventListener("click", () => closeRunningGameNow());
  listen("boiler://couch-chord", () => {
    invoke("focus_main_window").catch(() => {});
    openCouchModal();
  });
})();
