// OpenBoiler UI — settings module: the Settings view (paths, appearance,
// torrent limits), runner pre-flight diagnostics, the Runners & Runtimes Quick
// Setup Guide, CSP-accurate self-check, and redacted diagnostics export.

import { state, $, escapeHtml, formatBytes, toast, showOverlay, actions } from "./core.js";
import { switchView } from "./app.js";

const { invoke } = window.__TAURI__.core;

export async function renderSettings() {
  if (!state.settings) {
    try { state.settings = await invoke("get_settings"); } catch { state.settings = null; }
  }
  const s = state.settings || {};
  // General tab
  $("set-games-root").value = s.games_root || "";
  $("set-legacy-fallback").checked = s.legacy_ogl_fallback !== false;
  $("set-start-bp").checked = !!s.start_big_picture;
  $("set-auto-updates").checked = s.auto_check_updates !== false;
  $("set-theme").value = s.theme || "dark";
  $("set-density").value = s.density || "comfortable";
  // Storage tab
  $("set-retention").value = String(s.revision_retention ?? 3);
  $("set-autoprune").checked = s.auto_prune_revisions !== false;
  // Controllers tab
  $("set-glyph-style").value = s.glyph_style || "auto";
  const dz = Number.isFinite(Number(s.stick_deadzone)) ? Number(s.stick_deadzone) : 0.35;
  $("set-deadzone").value = String(dz);
  $("set-deadzone-label").textContent = dz.toFixed(2);
  $("set-couch-chord").checked = s.couch_chord_enabled !== false;
  renderPortableStatus();
  renderStorageReport();
  updateControllerStatus();
  renderTorrentSettings();
  applyAppearance();
  runSelfCheck();
  renderRunnerGuideSection();
}

// Portable Mode status line (General tab): where settings live and whether the
// portable.flag next to the executable anchors everything to the binary folder.
export async function renderPortableStatus() {
  const el = $("portable-status");
  if (!el) return;
  try {
    const p = await invoke("portable_status");
    el.textContent = p.portable
      ? `● Portable Mode ACTIVE — data, cache and installs anchor to ${p.base_dir} (settings: ${p.settings_path})`
      : `Portable mode off — settings stored at ${p.settings_path}. Drop a "portable.flag" file next to the OpenBoiler executable to make this a portable install.`;
  } catch (_) { el.textContent = ""; }
}

// Storage Manager breakdown (Storage tab): active installs vs retained
// revisions vs download cache, with one-click prune/clear actions.
export async function renderStorageReport() {
  const box = $("storage-report");
  if (!box) return;
  try {
    const r = await invoke("storage_report");
    box.innerHTML = `
      <div class="row"><span class="pill">Active installs</span><span class="grow meta">${formatBytes(r.active_bytes)}</span></div>
      <div class="row"><span class="pill amber">Retained revisions</span><span class="grow meta">${formatBytes(r.revisions_bytes)} — ${r.revision_count} revision${r.revision_count === 1 ? "" : "s"} across ${r.games_with_revisions} game${r.games_with_revisions === 1 ? "" : "s"}</span></div>
      <div class="row"><span class="pill">Download cache</span><span class="grow meta">${formatBytes(r.cache_bytes)} (staging archives, partial files, catalog cache)</span></div>`;
  } catch (e) { box.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(e))}</div>`; }
}

// Live connected-controller status line (Controllers tab).
export function updateControllerStatus() {
  const el = $("controller-status");
  if (!el) return;
  let pads = [];
  try { pads = navigator.getGamepads ? [...navigator.getGamepads()].filter(Boolean) : []; } catch (_) {}
  el.textContent = pads.length
    ? `● ${pads.length} controller${pads.length === 1 ? "" : "s"} connected: ${pads.map((p) => p.id).join(" · ")}`
    : "No controllers connected. Plug in a pad or press any button — OpenBoiler picks it up immediately (Xbox pads work even when plugged in before launch).";
}

// Settings -> Paths & Runners: live "Runners & Runtimes Quick Setup Guide".
export async function renderRunnerGuideSection() {
  const box = $("runner-guide");
  if (!box) return;
  let caps = state.runnerCaps;
  if (!caps) {
    try { caps = await invoke("runner_capabilities") || []; } catch { caps = null; }
    if (caps) state.runnerCaps = caps;
  }
  if (!caps) { box.innerHTML = '<div class="meta">Runner detection unavailable.</div>'; return; }
  const detected = caps.filter((c) => c.detected).length;
  box.innerHTML = `
    <div class="meta" style="margin-bottom:8px">${detected} of ${caps.length} runners/runtimes detected on this machine. OpenBoiler uses them automatically once installed — no manual configuration needed.</div>
    ${renderRunnerGuideRows(caps)}`;
}

export async function renderTorrentSettings() {
  try {
    const [limits, clients] = await Promise.all([
      invoke("get_torrent_limits"),
      invoke("torrent_clients"),
    ]);
    $("tor-dl").value = limits.max_download_kbps ?? "";
    $("tor-ul").value = limits.max_upload_kbps ?? "";
    $("tor-pause-launch").checked = !!limits.pause_on_launch;
    $("tor-ratio").value = limits.seed_ratio_stop ?? "";
    $("torrent-clients-note").textContent = clients.length
      ? "Detected clients: " + clients.join(", ")
      : "No BitTorrent client detected (aria2c / transmission-remote / rqbit); installs fall back to HTTPS mirrors. Install one of these and restart OpenBoiler to enable torrent transport.";
  } catch (e) {
    // Never fail silently: surface why the torrent panel could not load so a
    // backend error is distinguishable from "feature unavailable".
    const note = $("torrent-clients-note");
    if (note) note.textContent = `BitTorrent settings unavailable: ${e}. Installs fall back to HTTPS mirrors.`;
  }
}

export function applyAppearance() {
  const s = state.settings || {};
  document.body.dataset.theme = s.theme || "dark";
  document.body.dataset.density = s.density || "comfortable";
}

export async function saveSettingsForm(patch) {
  try {
    state.settings = { ...(state.settings || {}), ...patch };
    await invoke("save_settings", { settings: state.settings });
    applyAppearance();
    toast("Settings saved", "success");
  } catch (e) { toast(String(e), "error"); }
}

export async function runPreflight() {
  const box = $("preflight-results");
  box.innerHTML = '<div class="meta">Running…</div>';
  try {
    const checks = await invoke("runner_diagnostics");
    box.innerHTML = checks.map((c) => `
      <div class="row">
        <div class="grow"><h3>${escapeHtml(c.profile)} · ${escapeHtml(c.program)}</h3>
        <div class="meta">${c.resolved_path ? escapeHtml(c.resolved_path) : ""}</div></div>
        ${c.available ? '<span class="pill green">&#x2713; available</span>' : '<span class="pill red">&#x26a0; missing / invalid</span>'}
      </div>`).join("");
  } catch (e) { box.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(e))}</div>`; }
}

export async function exportDiagnostics() {
  try {
    const bundle = await invoke("export_diagnostics");
    const blob = new Blob([bundle], { type: "application/json" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = "openboiler-diagnostics.json";
    a.click();
    URL.revokeObjectURL(a.href);
    toast("Diagnostics exported (secrets redacted)", "success");
  } catch (e) { toast(String(e), "error"); }
}

// Self-check: logo asset + the REAL CSP Tauri applies (queried from the app
// config via the app_csp command, not a meta-tag guess).
export function runSelfCheck() {
  const rows = [];
  const logo = new Image();
  const checkCsp = async () => {
    let policy = null;
    try { policy = await invoke("app_csp"); } catch (_) { /* older backend */ }
    if (policy) {
      const ok = /default-src\s+'self'/.test(policy);
      rows.push(["CSP policy (from tauri.conf.json)", ok, policy]);
    } else {
      rows.push(["CSP policy", false, "app_csp command unavailable — cannot verify the active policy"]);
    }
    renderSelfCheck(rows);
  };
  logo.onload = () => { rows.push(["Brand icon asset", true, `icons/logo.png ${logo.width}x${logo.height}`]); checkCsp(); };
  logo.onerror = () => { rows.push(["Brand icon asset", false, "icons/logo.png failed to load"]); checkCsp(); };
  logo.src = "icons/logo.png?check=" + Date.now();
}

export function renderSelfCheck(rows) {
  $("selfcheck-results").innerHTML = rows.map(([name, ok, detail]) => `
    <div class="row"><div class="grow"><h3>${escapeHtml(name)}</h3><div class="meta">${escapeHtml(detail || "")}</div></div>
    ${ok ? '<span class="pill green">&#x2713; ok</span>' : '<span class="pill amber">&#x26a0; note</span>'}</div>`).join("");
}

// "Runners & Runtimes Quick Setup Guide" modal: live Detected / Not Installed
// badges plus what each runtime unlocks and where to get it (official HTTPS
// links routed through the validated open_external_url gate).
export async function openRunnerGuideModal() {
  let caps = state.runnerCaps;
  if (!caps) {
    try { caps = await invoke("runner_capabilities") || []; } catch { caps = []; }
    state.runnerCaps = caps;
  }
  $("detail-panel").innerHTML = `
    <span class="close-x" id="guide-close">&#x2715;</span>
    <h2>Runners &amp; Runtimes Quick Setup Guide</h2>
    <div class="meta">OpenBoiler uses these automatically once installed — zero manual configuration. Detected status is probed live on this machine.</div>
    <div style="margin-top:12px">${renderRunnerGuideRows(caps)}</div>`;
  showOverlay("detail-overlay");
  // Start keyboard/gamepad focus on the first control inside the guide panel.
  $("detail-panel").querySelector("button, input, select, textarea, a[href]")?.focus({ preventScroll: true });
  $("guide-close").addEventListener("click", () => { if (actions.closeDetail) actions.closeDetail(); });
}

export function renderRunnerGuideRows(caps) {
  if (!caps.length) return '<div class="meta">No runner capabilities reported by the backend.</div>';
  return caps.map((c) => `
    <div class="row guide-row">
      <div class="grow">
        <h3>${escapeHtml(c.name)} ${c.detected
          ? '<span class="pill green">&#x2713; Detected</span>'
          : '<span class="pill amber">Not Installed</span>'}</h3>
        <div class="meta">${escapeHtml(c.unlocks)}</div>
        ${c.resolved_path ? `<div class="meta digest">${escapeHtml(c.resolved_path)}</div>` : ""}
      </div>
      ${c.detected ? "" : `<a class="btn secondary ext-link" href="${escapeHtml(c.get_url)}">Get it &#8599;</a>`}
    </div>`).join("");
}

// ---------- settings view wiring (tabs, forms and diagnostics; split out
// with the Settings surface so app.js stays a thin orchestrator) ----------

// ---------- settings tabs (role=tablist, arrow-key switching, persisted) ----------

export const SETTINGS_TABS = ["general", "storage", "sources", "runners", "controllers"];

export function activateSettingsTab(name, focusTab = false) {
  if (!SETTINGS_TABS.includes(name)) name = "general";
  for (const tab of document.querySelectorAll("#settings-tablist [role=tab]")) {
    const on = tab.dataset.settingsTab === name;
    tab.setAttribute("aria-selected", on ? "true" : "false");
    tab.tabIndex = on ? 0 : -1; // roving tabindex across the tab strip
    const pane = $(`spane-${tab.dataset.settingsTab}`);
    if (pane) {
      pane.classList.toggle("hidden", !on);
      // Smooth crossfade when a settings tab panel becomes visible.
      if (on && !pane.classList.contains("hidden")) {
        pane.classList.remove("pane-enter");
        void pane.offsetWidth;
        pane.classList.add("pane-enter");
      }
    }
    if (on && focusTab) tab.focus();
    if (on) {
      try { localStorage.setItem("ogl.settings.tab", name); } catch { /* ignore */ }
      // Lazy per-tab refresh so data is fresh whenever a tab becomes visible.
      if (name === "storage") renderStorageReport();
      if (name === "controllers") updateControllerStatus();
    }
  }
}

for (const tab of document.querySelectorAll("#settings-tablist [role=tab]")) {
  tab.addEventListener("click", () => activateSettingsTab(tab.dataset.settingsTab));
  tab.addEventListener("keydown", (e) => {
    const idx = SETTINGS_TABS.indexOf(tab.dataset.settingsTab);
    let next = null;
    if (e.key === "ArrowRight") next = SETTINGS_TABS[(idx + 1) % SETTINGS_TABS.length];
    else if (e.key === "ArrowLeft") next = SETTINGS_TABS[(idx - 1 + SETTINGS_TABS.length) % SETTINGS_TABS.length];
    else if (e.key === "Home") next = SETTINGS_TABS[0];
    else if (e.key === "End") next = SETTINGS_TABS[SETTINGS_TABS.length - 1];
    if (next) { e.preventDefault(); activateSettingsTab(next, true); }
  });
}

// Restore the last-visited tab (default: General).
try { activateSettingsTab(localStorage.getItem("ogl.settings.tab") || "general"); } catch { /* ignore */ }

// Keep the Controllers-tab status line live while pads connect/disconnect.
window.addEventListener("gamepadconnected", () => { if (state.view === "settings") updateControllerStatus(); });
window.addEventListener("gamepaddisconnected", () => { if (state.view === "settings") updateControllerStatus(); });

$("detect-runners-btn").addEventListener("click", async () => {
  const box = $("preflight-results");
  try {
    const runners = await invoke("detect_runners") || [];
    box.innerHTML = runners.length
      ? runners.map((r) => `<div class="row"><span class="pill">${escapeHtml(r.profile)}</span><span class="grow meta">${escapeHtml(r.name)} — ${escapeHtml(r.path)}</span></div>`).join("")
      : '<div class="meta">No runners detected on this system.</div>';
  } catch (err) { box.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(err))}</div>`; }
});

// General tab: one form covers paths, startup and appearance.
$("general-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await saveSettingsForm({
    games_root: $("set-games-root").value.trim() || null,
    legacy_ogl_fallback: $("set-legacy-fallback").checked,
    start_big_picture: $("set-start-bp").checked,
    auto_check_updates: $("set-auto-updates").checked,
    theme: $("set-theme").value,
    density: $("set-density").value,
  });
});

// Reset Defaults: explicit confirmation, then persist the factory document.
$("reset-defaults-btn").addEventListener("click", async () => {
  if (!window.confirm("Reset ALL settings to their factory defaults? (Games root, appearance, storage, controllers)")) return;
  await saveSettingsForm({
    games_root: null, legacy_ogl_fallback: true, start_big_picture: false,
    auto_check_updates: true, theme: "dark", density: "comfortable",
    revision_retention: 3, auto_prune_revisions: true,
    glyph_style: "auto", stick_deadzone: 0.35, couch_chord_enabled: true,
  });
  renderSettings();
});

// Storage tab: retention settings + one-click prune / clear-cache actions.
$("storage-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await saveSettingsForm({
    revision_retention: Number($("set-retention").value),
    auto_prune_revisions: $("set-autoprune").checked,
  });
});

$("prune-revisions-btn").addEventListener("click", async () => {
  try {
    const n = await invoke("prune_revisions");
    toast(n > 0 ? `Pruned ${n} old revision${n === 1 ? "" : "s"}` : "No revisions beyond the retention count", "success");
    renderStorageReport();
  } catch (err) { toast(String(err), "error"); }
});

$("clear-cache-btn").addEventListener("click", async () => {
  try {
    const bytes = await invoke("clear_download_cache");
    toast(`Cleared download cache (${formatBytes(bytes)} reclaimed)`, "success");
    renderStorageReport();
  } catch (err) { toast(String(err), "error"); }
});

// Sources tab: subscribe to an HTTPS feed (same trust gate as the Sources view).
$("set-feed-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const url = $("set-feed-url").value.trim();
  if (!/^https:\/\//i.test(url)) { toast("Feed URL must be https://", "error"); return; }
  let warning = "Third-party feeds are UNTRUSTED until verified.";
  try { warning = await invoke("third_party_feed_warning"); } catch (_) { /* keep default */ }
  if (!window.confirm(warning + "\n\nAdd this untrusted source anyway?")) return;
  try {
    let host = url;
    try { host = new URL(url).hostname; } catch (_) { /* keep raw */ }
    const id = "feed-" + host.replace(/[^a-z0-9]+/gi, "-").replace(/^-+|-+$/g, "").toLowerCase();
    state.sources = await invoke("upsert_source", { source: {
      sourceId: id, name: host, manifestUrl: url,
      pubkeyEd25519: $("set-feed-pubkey").value.trim(), extraPubkeyEd25519: [],
    } });
    e.target.reset();
    toast("Feed subscribed — manage it under Sources", "success");
  } catch (err) { toast(String(err), "error"); }
});

// Sources tab: preview a local repo-v1.json file without saving anything.
$("test-local-feed-btn").addEventListener("click", async () => {
  const out = $("set-feed-result");
  try {
    const path = await invoke("pick_path", { mode: "file", title: "Choose a local feed manifest (repo-v1.json)" });
    if (!path) return;
    out.innerHTML = '<div class="meta">Verifying…</div>';
    const p = await invoke("preview_local_feed", { manifestPath: path, pubkeyEd25519: "" });
    out.innerHTML = `<div class="row"><span class="pill green">&#x2713; valid local feed</span><span class="grow meta">${escapeHtml(p.name || "(unnamed)")}${p.source_id ? ` [${escapeHtml(p.source_id)}]` : ""} — ${p.total_games} games, ${p.games_for_host_os} for this OS</span></div>`;
  } catch (err) {
    out.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(err))}</div>`;
  }
});

$("goto-sources-btn").addEventListener("click", () => switchView("sources"));

// Controllers tab: glyph style, deadzone slider and couch chord toggle.
$("set-deadzone").addEventListener("input", () => {
  $("set-deadzone-label").textContent = Number($("set-deadzone").value).toFixed(2);
});

$("controllers-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await saveSettingsForm({
    glyph_style: $("set-glyph-style").value,
    stick_deadzone: Number($("set-deadzone").value),
    couch_chord_enabled: $("set-couch-chord").checked,
  });
});

$("torrent-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const num = (id) => { const v = $(id).value.trim(); return v === "" ? null : Number(v); };
  try {
    await invoke("set_torrent_limits", { limits: {
      max_download_kbps: num("tor-dl"),
      max_upload_kbps: num("tor-ul"),
      pause_on_launch: $("tor-pause-launch").checked,
      seed_ratio_stop: num("tor-ratio"),
    } });
    toast("Torrent limits saved", "success");
  } catch (err) { toast(String(err), "error"); }
});

$("run-preflight").addEventListener("click", runPreflight);
$("export-diagnostics").addEventListener("click", exportDiagnostics);
