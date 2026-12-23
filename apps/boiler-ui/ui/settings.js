// OpenBoiler UI — settings module: the Settings view (paths, appearance,
// torrent limits), runner pre-flight diagnostics, the Runners & Runtimes Quick
// Setup Guide, CSP-accurate self-check, and redacted diagnostics export.

import { state, $, escapeHtml, toast, showOverlay, actions } from "./core.js";

const { invoke } = window.__TAURI__.core;

export async function renderSettings() {
  if (!state.settings) {
    try { state.settings = await invoke("get_settings"); } catch { state.settings = null; }
  }
  const s = state.settings || {};
  $("set-games-root").value = s.games_root || "";
  $("set-legacy-fallback").checked = s.legacy_ogl_fallback !== false;
  $("set-theme").value = s.theme || "dark";
  $("set-density").value = s.density || "comfortable";
  renderTorrentSettings();
  applyAppearance();
  runSelfCheck();
  renderRunnerGuideSection();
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
  } catch (_) { /* torrent feature unavailable */ }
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