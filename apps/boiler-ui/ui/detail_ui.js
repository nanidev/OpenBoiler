// OpenBoiler UI — detail drawer (catalog game sheet), configure drawer, couch
// quick-return modal and the command palette. Split out of app.js; shared
// state/primitives still come from core.js.
import {
  state, actions, $, escapeHtml, formatBytes, toast, showOverlay, restoreOverlayFocus,
  allGames, hostTargetKey, isInstalled, isInLibrary, isBundledSeedSource,
  effectiveTarget, primaryInstallButton,
} from "./core.js";
import { mediaStageHtml, stopTrailerPlayback, wireTrailerControls } from "./trailer.js";
import {
  metaFor, formatPlaytimeShort, formatLastPlayed, formatPlaytime,
  gameCollectionIds, createCollection, toggleGameInCollection,
} from "./collections.js";
// One-way edges only (settings/detail never import ./app.js or each other in a
// cycle): cross-view work goes through the core.js `actions` registry.
import { openRunnerGuideModal } from "./settings.js";
import { openOsk } from "./osk.js";
import {
  launchInstalledGame, runVerifyRepair, savePathsFor, setSavePathsFor,
  backupSavesNow, restoreSavesNow,
} from "./library_ui.js";

const { invoke } = window.__TAURI__.core;

// ---------- detail drawer (catalog) ----------

// Steam-style compatibility / telemetry strip: platform + runner readiness,
// controller support, and the download/disk footprint of the effective target.
function hubTelemetryStrip(g) {
  const host = hostTargetKey() || "this OS";
  let readiness;
  if (isInstalled(g.id)) {
    readiness = `<span class="pill green">&#x2713; Installed &amp; ready</span>`;
  } else if (isInLibrary(g.id)) {
    readiness = '<span class="pill green">&#x2713; In Library</span>';
  } else {
    const eff = effectiveTarget(g);
    if (eff && !eff.viaRunner) readiness = `<span class="pill green" title="Digest-verified native build for ${escapeHtml(host)}">&#x2713; Native on ${escapeHtml(host)}</span>`;
    else if (eff) {
      const runner = g.fallback_playability === "via Wine/Proton" ? "Wine/Proton"
        : g.fallback_playability === "WSL2" ? "WSL2" : (g.fallback_target || "runner");
      readiness = `<span class="pill green" title="${escapeHtml(g.fallback_playability || "Runner fallback build")}">&#x2713; Playable via ${escapeHtml(runner)}</span>`;
    } else {
      readiness = '<span class="pill amber">&#x2197; External Installer</span>';
    }
  }
  const controller = g.controller_support === "full"
    ? '<span class="pill green" title="Full controller support declared">&#x1F3AE; Full Controller Support</span>'
    : g.controller_support === "partial"
      ? '<span class="pill amber" title="Playable with a controller; some menus may need keyboard/mouse">&#x1F3AE; Partial Controller</span>'
      : '<span class="pill" title="No controller support declared in the manifest">&#x2328;&#xFE0E; Keyboard &amp; Mouse</span>';
  const eff = effectiveTarget(g);
  const size = (eff && eff.artifact && eff.artifact.size) || null;
  const footprint = size ? `<span class="pill" title="Download / disk footprint of the ${escapeHtml(eff.key)} target">&#x1F4BE; ${escapeHtml(formatBytes(size))}</span>` : "";
  return `
    <div class="hub-telemetry" role="group" aria-label="Compatibility and telemetry">
      ${readiness}
      ${controller}
      ${footprint || '<span class="pill" title="No digest-verified target for this OS">&#x1F4BE; Check target table</span>'}
    </div>`;
}

export function openDetail(gameId) {
  const g = allGames().find((x) => x.id === gameId);
  if (!g) return;
  state.selectedGame = g;
  // Lazy bundled-seed provenance fetch: cached on state after the first call,
  // and this sheet re-renders once it resolves so the Official Links card can
  // appear without reopening the game.
  if (state.seedProvenance === null) {
    invoke("bundled_seed_provenance")
      .then((rows) => {
        state.seedProvenance = rows || [];
        if (state.selectedGame && state.selectedGame.id === g.id) openDetail(g.id);
      })
      .catch(() => { /* provenance is best-effort; links simply stay hidden */ });
  }
  const host = hostTargetKey();
  const targetRows = Object.entries(g.targets || {}).map(([key, t]) => {
    // Never advertise a BLAKE3 digest we do not have: unverified/empty-digest
    // targets show an explicit marker instead of "?" or "Install (0 B)".
    // Present digests as a compact truncated monospace pill with one-click Copy
    // instead of a multi-line hex wall.
    const digestCell = t.blake3
      ? `<span class="digest-pill"><span class="digest-text" title="${escapeHtml(t.blake3)}">${escapeHtml(`${t.blake3.slice(0, 8)}\u2026${t.blake3.slice(-6)}`)}</span><button type="button" class="digest-copy" data-copy-digest="${escapeHtml(t.blake3)}" title="Copy BLAKE3 digest">Copy</button></span>`
      : '<span class="pill amber">no digest - external download</span>';
    const note = key === host && t.availability?.note
      ? ` <span class="meta">${escapeHtml(t.availability.note)}</span>`
      : "";
    return `
    <tr${key === host ? ' style="background:rgba(255,255,255,0.04)"' : ""}>
      <td>${escapeHtml(key)}${key === host ? " (this OS)" : ""}</td>
      <td>${formatBytes(t.size)}</td>
      <td class="digest">${digestCell}${note}</td>
    </tr>`;
  }).join("");

  // Bundled seed provenance (license/homepage/redistribution) when available:
  // rendered as a clean "Official Links & Provenance" sidebar card.
  const prov = state.seedProvenance && state.seedProvenance.find((p) => p.id === g.id);
  const provCard = prov ? `
    <div class="hub-card">
      <h3 class="hub-card-title">Official Links &amp; Provenance</h3>
      <div style="margin-bottom:8px"><span class="pill" title="License declared by the bundled seed catalog">${escapeHtml(prov.license)}</span></div>
      ${prov.homepage ? `<a class="btn secondary hub-link" href="${escapeHtml(prov.homepage)}" target="_blank" rel="noreferrer">&#127760; Official Website</a>` : ""}
      ${prov.source_url ? `<a class="btn secondary hub-link" href="${escapeHtml(prov.source_url)}" target="_blank" rel="noreferrer">&#128187; Source Code</a>` : ""}
      <div class="meta" style="margin-top:8px" title="Redistribution terms from the bundled seed catalog">${escapeHtml(prov.redistribution)}</div>
    </div>` : "";

  // Steam-style hero sheet header: favorite toggle and playtime/last-played
  // stats for installed games. The cover art and the trailer share ONE unified
  // 16:9 media stage (see trailer.js `mediaStageHtml`).
  const meta = metaFor(g.id);
  const owned = isInstalled(g.id) || isInLibrary(g.id);
  const playBits = [];
  if (owned && meta.play_seconds > 0) playBits.push(formatPlaytimeShort(meta.play_seconds));
  if (owned && meta.last_played_unix > 0) {
    const last = formatLastPlayed(meta.last_played_unix);
    if (last) playBits.push(`Last played ${last}`);
  }
  const heroStats = owned
    ? `<div class="hero-stats">${playBits.length
        ? playBits.map((b) => `<span class="pill">${escapeHtml(b)}</span>`).join("")
        : '<span class="pill">Not played yet</span>'}</div>`
    : "";

  // Unified cover/trailer media stage (zero third-party scripts until pressed).
  const stageHtml = mediaStageHtml(g);

  // Two-column Steam Hub layout: main column (title, stats, actions, digest
  // table) + sidebar (official links, clickable tags, collections). Collapses
  // to a single column under 860px via the .hub-grid media query.
  $("detail-panel").innerHTML = `
    <span class="close-x" id="detail-close">&#x2715;</span>
    ${stageHtml}
    <div class="hub-grid">
      <div class="hub-main">
        <div class="hero-title-row">
          <h2>${escapeHtml(g.title)}</h2>
          ${owned ? `<button class="btn secondary hero-fav" id="detail-favorite" title="${meta.favorite ? "Remove from favorites" : "Add to favorites"}">${meta.favorite ? "&#9733; Favorited" : "&#9734; Favorite"}</button>` : ""}
        </div>
        ${heroStats}
        ${hubTelemetryStrip(g)}
        <div class="meta" style="color:var(--muted)">v${escapeHtml(g.version)} · source badge: <span class="pill">${escapeHtml(g.source_id)}</span></div>
        <div style="display:flex;gap:8px;margin-bottom:6px">
          ${g.signature_verified ? '<span class="pill green">&#x2713; Ed25519 signature verified</span>' : ""}
          ${isBundledSeedSource(g.source_id) ? '<span class="pill amber" title="Bundled offline seed catalog — provenance shown, no remote signature yet">seed · bundled</span>' : ""}
          <span class="pill" title="BLAKE3 digests enforced before extraction">BLAKE3 enforced</span>
        </div>
        <div style="margin-top:16px;display:flex;gap:8px;flex-wrap:wrap">
          ${isInstalled(g.id)
            ? '<button class="btn secondary" id="detail-launch">Launch</button>'
            : primaryInstallButton(g)}
          ${(() => {
            const upd = state.updatesAvailable[g.id];
            return isInstalled(g.id) && upd && upd.latest_version
              ? `<button class="btn" id="detail-update" title="Download and verify v${escapeHtml(upd.latest_version)} (currently v${escapeHtml(upd.installed_version || g.version)})">&#x2B06; Update to v${escapeHtml(upd.latest_version)}</button>`
              : "";
          })()}
          ${isInstalled(g.id) ? '<button class="btn secondary" id="detail-verify-repair" title="Check the installed executable still exists on disk; reinstall if it is missing or corrupt">&#128295; Verify / Repair Install</button>' : ""}
          ${isInLibrary(g.id) ? '<button class="btn secondary" id="detail-configure" title="Runner profile, environment overrides, saves and shortcuts">&#x2699; Configure</button>' : ""}
          <button class="btn secondary" id="detail-runner-guide">Runner Setup Guide</button>
          ${isInstalled(g.id) ? '<button class="btn secondary" id="detail-backup-saves" title="Zip this game\'s save files into .saves-backups under the games root">Backup Saves (.zip)</button><button class="btn secondary" id="detail-restore-saves" title="Restore the newest local save backup">Restore Saves…</button>' : ""}
        </div>
        <table class="detail-table">
          <tr><th>Target</th><th>Size</th><th>BLAKE3 digest</th></tr>
          ${targetRows}
        </table>
      </div>
      <aside class="hub-aside">
        ${provCard}
        ${(g.tags || []).length ? `
        <div class="hub-card">
          <h3 class="hub-card-title">Genres &amp; Tags</h3>
          <div>${(g.tags || []).map((t) => `<button type="button" class="tag tag-link" data-hub-tag="${escapeHtml(t)}" title="Filter the Catalog by “${escapeHtml(t)}”">${escapeHtml(t)}</button>`).join("")}</div>
        </div>` : ""}
        <div class="hub-card">
          <h3 class="hub-card-title">Collections / Shelves</h3>
          <div class="collections-row" id="detail-collections">
            ${state.collections.length
              ? state.collections.map((c) => `<label class="check-row collection-chip"><input type="checkbox" data-col-toggle="${escapeHtml(c.id)}"${gameCollectionIds(g.id).includes(c.id) ? " checked" : ""} /><span>${escapeHtml(c.name)}</span></label>`).join("")
              : '<span class="meta">none yet — create your first shelf below</span>'}
            <span class="collections-create">
              <input id="detail-new-collection" type="text" placeholder="New collection name…" maxlength="40" aria-label="New collection name" />
              <button class="btn secondary" id="detail-create-collection" type="button" title="Create a collection and add this game to it">+ Create</button>
            </span>
          </div>
        </div>
      </aside>
    </div>
    ${state.bigPicture || state.gamepadActive ? '<div class="detail-hint-bar">[D-Pad] Move · [A] Select · [X] Watch Trailer · [B] Close</div>' : ""}`;

  showOverlay("detail-overlay");
  // Move DOM focus inside the sheet immediately so keyboard Tab and gamepad
  // D-pad navigation start within the modal instead of behind it. Select the
  // PRIMARY content action first (never the ✕ close button): focusing
  // #detail-close made a single [A] press instantly dismiss the whole sheet,
  // and marking it .bp-focus shows the glowing blue selection ring right away.
  const panel = $("detail-panel");
  const primaryAction = ["#detail-launch", "#detail-install", "[data-run-setup]", "#detail-update", "#detail-favorite", ".hub-main button", ".hub-aside button"]
    .map((sel) => panel.querySelector(sel))
    .find(Boolean);
  if (primaryAction) {
    primaryAction.classList.add("bp-focus");
    try { primaryAction.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  }
  // One-click digest copy (clipboard API with a textarea fallback).
  for (const btn of $("detail-panel").querySelectorAll("[data-copy-digest]")) {
    btn.addEventListener("click", async () => {
      const text = btn.dataset.copyDigest;
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) await navigator.clipboard.writeText(text);
        else {
          const ta = document.createElement("textarea");
          ta.value = text;
          document.body.appendChild(ta);
          ta.select();
          document.execCommand("copy");
          ta.remove();
        }
        toast("BLAKE3 digest copied", "success");
      } catch (_) { toast("Copy failed", "error"); }
    });
  }
  $("detail-close").addEventListener("click", closeDetail);
  // ▶ Watch Trailer / ✕ Show Cover are handled by ONE delegated listener on
  // #detail-overlay (trailer.js `wireTrailerControls`, installed at startup),
  // so the very first click always works no matter how this panel re-renders.
  const favBtn = $("detail-favorite");
  if (favBtn) favBtn.addEventListener("click", async () => {
    try {
      await invoke("set_favorite", { gameId: g.id, favorite: !meta.favorite });
      await actions.refreshInstalled();
      openDetail(g.id); // re-render the sheet with the new star state
    } catch (err) { toast(`Favorite failed: ${err}`, "error"); }
  });
  const installBtn = $("detail-install");
  if (installBtn) installBtn.addEventListener("click", () => { closeDetail(); actions.startInstall(g.id); });
  // In-app guided setup wizard download (external HTTPS installer targets).
  for (const btn of $("detail-panel").querySelectorAll("[data-run-setup]")) {
    btn.addEventListener("click", () => {
      closeDetail();
      if (actions.runSetupInstaller) actions.runSetupInstaller(btn.dataset.runSetup, btn.dataset.setupUrl);
    });
  }
  const updateBtn = $("detail-update");
  if (updateBtn) updateBtn.addEventListener("click", () => { closeDetail(); actions.startInstall(g.id); });
  const configureBtn = $("detail-configure");
  if (configureBtn) configureBtn.addEventListener("click", () => openConfigure(g.id));
  const launchBtn = $("detail-launch");
  if (launchBtn) launchBtn.addEventListener("click", () => launchInstalledGame(g.id));
  const verifyRepairBtn = $("detail-verify-repair");
  if (verifyRepairBtn) verifyRepairBtn.addEventListener("click", () => runVerifyRepair(g.id));
  $("detail-runner-guide").addEventListener("click", openRunnerGuideModal);
  const backupSavesBtn = $("detail-backup-saves");
  if (backupSavesBtn) backupSavesBtn.addEventListener("click", () => backupSavesNow(g.id));
  const restoreSavesBtn = $("detail-restore-saves");
  if (restoreSavesBtn) restoreSavesBtn.addEventListener("click", () => restoreSavesNow(g.id));

  // Collections / Shelves: checkbox chips toggle membership, the inline form
  // creates a new shelf that starts out holding this game.
  const sheet = $("detail-panel");
  sheet.querySelectorAll("[data-col-toggle]").forEach((cb) =>
    cb.addEventListener("change", () => {
      toggleGameInCollection(g.id, cb.dataset.colToggle);
      actions.renderAll();
      openDetail(g.id); // re-render the sheet so chips reflect the new state
    }));
  const newColInput = $("detail-new-collection");
  const createFromSheet = () => {
    const col = createCollection(newColInput.value, g.id);
    if (col) openDetail(g.id);
  };
  $("detail-create-collection").addEventListener("click", createFromSheet);
  newColInput.addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    // Big Picture + controller: Enter opens the On-Screen Keyboard instead of
    // submitting an empty/typed-on-controller value; desktop creates directly.
    if (state.bigPicture && state.gamepadActive) openOsk(newColInput, "New Collection Name");
    else createFromSheet();
  });
  // Big Picture + controller: activating the new-collection field opens the
  // Steam-style On-Screen Virtual Keyboard so couch users can type a shelf name.
  // gamepad.js routes [A] on the focused input through its click event.
  newColInput.addEventListener("click", () => {
    if (state.bigPicture && state.gamepadActive) openOsk(newColInput, "New Collection Name");
  });

  // Clickable Genres & Tags: close the sheet, apply the tag as a Catalog
  // filter (genre dropdown when it matches a bucket, search query otherwise),
  // and jump straight to the filtered catalog.
  for (const chip of $("detail-panel").querySelectorAll("[data-hub-tag]")) {
    chip.addEventListener("click", () => {
      const tag = chip.dataset.hubTag;
      closeDetail();
      const genreSel = $("genre-filter");
      const inGenres = [...((genreSel && genreSel.options) || [])].some((o) => o.value === tag);
      if (inGenres) {
        state.catalogFilter.genre = tag;
        if (genreSel) genreSel.value = tag;
      } else {
        state.query = tag;
        const searchEl = $("search");
        if (searchEl) searchEl.value = tag;
      }
      actions.switchView("catalog"); // switchView re-renders the catalog immediately
    });
  }
}

export function closeDetail() {
  const overlay = $("detail-overlay");
  if (overlay.classList.contains("hidden")) return; // nothing open: no focus churn
  stopTrailerPlayback(); // audio must never keep playing behind the app
  // Strip any stale controller focus ring so it can never bleed into the next modal.
  for (const el of $("detail-panel").querySelectorAll(".bp-focus")) el.classList.remove("bp-focus");
  overlay.classList.add("hidden");
  state.selectedGame = null;
  restoreOverlayFocus();
}

// ---------- couch quick-return modal (Select + Start chord) ----------

export function openCouchModal() {
  const s = state.settings || {};
  if (s.couch_chord_enabled === false) return; // user disabled the chord
  const overlay = $("couch-overlay");
  if (!overlay || !overlay.classList.contains("hidden")) return; // already open
  showOverlay("couch-overlay");
}

export function closeCouchModal() {
  const overlay = $("couch-overlay");
  if (overlay && !overlay.classList.contains("hidden")) {
    overlay.classList.add("hidden");
    restoreOverlayFocus();
  }
}

export async function closeRunningGameNow() {
  try {
    const killed = await invoke("close_running_games");
    toast(killed ? `Closed ${killed} running game process(es)` : "No running games found", killed ? "success" : "error");
  } catch (e) { toast(String(e), "error"); }
  closeCouchModal();
}

// ---------- configure drawer (installed + local games) ----------

export async function openConfigure(gameId) {
  const row = state.rows.find((r) => r.game_id === gameId);
  if (!row) return;
  const meta = metaFor(gameId);
  let overrides = {};
  try {
    const all = await invoke("get_runner_overrides");
    overrides = (all && all[gameId]) || {};
  } catch (_) { /* defaults */ }

  const envPairs = Object.entries(overrides.env || {}).map(([k, v]) => `${k}=${v}`).join("\n");
  // Per-game Steam/SDL controller mapping state (env injection via runner.rs).
  const sdlMapping = String((overrides.env || {}).SDL_GAMECONTROLLERCONFIG || "").trim();
  const isLocal = row.entry_kind === "local";
  let disk = null;
  try { disk = await invoke("disk_usage", { gameId }); } catch (_) { /* optional */ }

  $("detail-panel").innerHTML = `
    <span class="close-x" id="configure-close">&#x2715;</span>
    <h2>${escapeHtml(isLocal ? row.title : gameId)}</h2>
    <div class="meta" style="color:var(--muted)">${escapeHtml(gameId)} · ${isLocal ? "local import" : "catalog install"}${row.kind ? ` · ${escapeHtml(row.kind)}` : ""}</div>

      <h3 class="section-title">Launch</h3>
    <form id="configure-form" class="settings-form">
      <label>Executable / working dir override
        <span class="path-field">
          <input id="cfg-exec" type="text" value="${escapeHtml(row.exec_path || row.exec || "")}" ${isLocal ? "" : "readonly"} />
          ${isLocal ? '<button class="btn secondary pick-btn" type="button" data-pick="file" data-target="cfg-exec" title="Browse">…</button>' : ""}
        </span>
      </label>
      ${!isLocal && row.blake3 ? `<div class="meta">blake3: <code>${escapeHtml(row.blake3)}</code></div>` : ""}
      <label>Runner profile
        <select id="cfg-profile">
          <option value="">auto (planned default)</option>
          <option value="native"${overrides.profile === "native" ? " selected" : ""}>Native</option>
          <option value="umu"${overrides.profile === "umu" ? " selected" : ""}>Umu (umu-launcher)</option>
          <option value="wine"${overrides.profile === "wine" ? " selected" : ""}>Wine</option>
        </select>
      </label>
      <label>PROTONPATH (Proton/GE-Proton build dir)
        <span class="path-field">
          <input id="cfg-protonpath" type="text" value="${escapeHtml(overrides.protonpath || "")}" placeholder="(auto)" />
          <button class="btn secondary pick-btn" type="button" data-pick="folder" data-target="cfg-protonpath" title="Browse">…</button>
        </span>
      </label>
      <label>Extra arguments (space-separated) <input id="cfg-args" type="text" value="${escapeHtml((overrides.extra_args || []).join(" "))}" /></label>
      <label>Environment variables (KEY=VAL per line) <textarea id="cfg-env" rows="3">${escapeHtml(envPairs)}</textarea></label>
      <div class="check-grid">
        <label class="check-row"><input type="checkbox" id="cfg-gamescope" ${overrides.gamescope ? "checked" : ""} /><span>gamescope wrapper</span></label>
        <label class="check-row"><input type="checkbox" id="cfg-mangohud" ${overrides.mangohud ? "checked" : ""} /><span>MangoHud overlay</span></label>
        <label class="check-row"><input type="checkbox" id="cfg-wayland" ${overrides.wayland ? "checked" : ""} /><span>Native Wayland</span></label>
        <label class="check-row"><input type="checkbox" id="cfg-hdr" ${overrides.hdr ? "checked" : ""} /><span>HDR hints</span></label>
        <label class="check-row" title="Injects SDL_GAMECONTROLLERCONFIG into this game's launch environment so Steam Input / SDL controller mapping applies (boiler-core runner.rs passes it through verbatim)."><input type="checkbox" id="cfg-sdl-controller" ${sdlMapping ? "checked" : ""} /><span>Enable Steam/SDL Controller Mapping</span></label>
      </div>

      <h3 class="section-title">Library metadata</h3>
      <div class="check-grid">
        <label class="check-row"><input type="checkbox" id="cfg-favorite" ${meta.favorite ? "checked" : ""} /><span>Favorite</span></label>
        <label class="check-row"><input type="checkbox" id="cfg-hidden" ${meta.hidden ? "checked" : ""} /><span>Hidden</span></label>
      </div>
      <label>Tags (comma-separated) <input id="cfg-tags" type="text" value="${escapeHtml((meta.tags || []).join(", "))}" /></label>

      <h3 class="section-title">Disk &amp; maintenance</h3>
      <div class="meta" id="cfg-disk">${disk ? `game dir: ${formatBytes(disk.game_dir_bytes)} · prefix: ${formatBytes(disk.prefix_bytes)} · shader cache: ${formatBytes(disk.shader_cache_bytes)}` : "disk usage unavailable"}</div>
      <div class="row" style="gap:8px;flex-wrap:wrap;">
        ${isLocal ? "" : '<button class="btn secondary" type="button" id="cfg-verify-repair" title="Check the installed executable still exists on disk; reinstall if it is missing or corrupt">&#128295; Verify / Repair Install</button>'}
        <button class="btn secondary" type="button" id="cfg-shader-clear">Clear shader cache</button>
        <button class="btn secondary" type="button" id="cfg-prefix-backup">Backup prefix…</button>
        <button class="btn secondary" type="button" id="cfg-snap-export">Export save snapshot…</button>
        <button class="btn secondary" type="button" id="cfg-snap-import">Import save snapshot…</button>
      </div>

      <h3 class="section-title">Save Backup / Restore (local zips)</h3>
      <div class="meta">Backups are timestamped .zip files under the games root (.saves-backups). Restoring merges a backup back over the game's save folder.</div>
      <div class="row" style="gap:8px;flex-wrap:wrap;">
        <button class="btn secondary" type="button" id="cfg-backup-saves">Backup Saves (.zip)</button>
        <button class="btn secondary" type="button" id="cfg-restore-saves">Restore Saves…</button>
      </div>
      <label class="check-row" style="display:block;margin-top:8px;">Extra save folders (one per line — archived alongside the game's saves)
        <textarea id="cfg-save-paths" rows="3" spellcheck="false" aria-label="Extra save folders">${escapeHtml(savePathsFor(gameId).join("\n") || (allGames().find((x) => x.id === gameId)?.save_paths || []).join("\n"))}</textarea>
      </label>
      <div class="row" style="gap:8px;margin-top:6px;">
        <button class="btn secondary" type="button" id="cfg-save-paths-save">Save folder list</button>
      </div>

      ${state.isWindows && !isLocal ? `
      <h3 class="section-title">Network / Firewall</h3>
      <div class="meta">Hosting a multiplayer/LAN server needs an inbound Windows Firewall rule for this game's executable. Single-player and joining other servers work without it.</div>
      <div class="row" style="gap:8px;flex-wrap:wrap;">
        <button class="btn secondary" type="button" id="cfg-firewall" title="Requests a Windows UAC prompt to add the firewall rule">Allow in Firewall (Admin)</button>
      </div>` : ""}

      <h3 class="section-title">Playtime &amp; shortcuts</h3>
      <div class="meta">${formatPlaytime(meta.play_seconds)}</div>
      <div class="row" style="gap:8px;flex-wrap:wrap;">
        <button class="btn secondary" type="button" id="cfg-play-15">+15 min playtime</button>
        <button class="btn secondary" type="button" id="cfg-desktop-shortcut" title="Writes a native launcher to your Desktop (.lnk on Windows, .desktop on Linux, .command on macOS)">Create Desktop Shortcut</button>
        <button class="btn secondary" type="button" id="cfg-desktop">Generate .desktop shortcut</button>
      </div>

      <div class="row" style="margin-top:16px;gap:8px;">
        <button class="btn" type="submit">Save configuration</button>
        <button class="btn secondary" type="button" id="cfg-reset">Reset overrides</button>
      </div>
    </form>`;

  showOverlay("detail-overlay");
  // Start keyboard/gamepad focus on the first control inside the Configure form.
  $("detail-panel").querySelector("button, input, select, textarea, a[href]")?.focus({ preventScroll: true });
  $("configure-close").addEventListener("click", closeDetail);

  const saveConfig = async () => {
    // Runner overrides (snake_case fields match the Rust struct).
    const env = {};
    for (const line of $("cfg-env").value.split("\n")) {
      const t = line.trim();
      if (!t) continue;
      const eq = t.indexOf("=");
      if (eq > 0) env[t.slice(0, eq).trim()] = t.slice(eq + 1).trim();
    }
    // "Enable Steam/SDL Controller Mapping": seed SDL_GAMECONTROLLERCONFIG with
    // the canonical Xbox 360 (XInput) layout when the user has not typed a
    // custom mapping. runner.rs injects whatever value is stored here verbatim
    // into the launch environment (see sdl_controller_mapping_env in core).
    const sdlBox = $("cfg-sdl-controller");
    if (sdlBox && sdlBox.checked && !env.SDL_GAMECONTROLLERCONFIG) {
      env.SDL_GAMECONTROLLERCONFIG =
        "030000005e040000fd02000000000000,Xbox 360 Controller (XInput STANDARD GAMEPAD)," +
        "a:b0,b:b1,x:b2,y:b3,back:b6,start:b7,leftshoulder:b4,rightshoulder:b5," +
        "leftstick:b8,rightstick:b9,lefttrigger:+a2,righttrigger:+a5," +
        "leftx:a0,lefty:a1,rightx:a3,righty:a4,dpup:h0.1,dpleft:h0.8,dpright:h0.2,dpdown:h0.4";
    }
    const profileVal = $("cfg-profile").value;
    await invoke("set_runner_overrides", { gameId, overrides: {
      profile: profileVal || null,
      protonpath: $("cfg-protonpath").value.trim() || null,
      extra_args: $("cfg-args").value.split(/\s+/).filter(Boolean),
      env,
      gamescope: $("cfg-gamescope").checked,
      mangohud: $("cfg-mangohud").checked,
      wayland: $("cfg-wayland").checked,
      hdr: $("cfg-hdr").checked,
    } });

    // Metadata diff.
    if ($("cfg-favorite").checked !== meta.favorite) await invoke("set_favorite", { gameId, favorite: $("cfg-favorite").checked });
    if ($("cfg-hidden").checked !== meta.hidden) await invoke("set_hidden", { gameId, hidden: $("cfg-hidden").checked });
    const newTags = $("cfg-tags").value.split(",").map((s) => s.trim()).filter(Boolean);
    for (const t of meta.tags || []) if (!newTags.includes(t)) { try { await invoke("remove_tag", { gameId, tag: t }); } catch (_) {} }
    for (const t of newTags) if (!(meta.tags || []).includes(t)) { try { await invoke("add_tag", { gameId, tag: t }); } catch (_) {} }

    // Local exec path edit needs a re-import to take effect.
    if (isLocal && $("cfg-exec").value.trim() !== row.exec_path) {
      toast("Exec path changed — remove and re-import the game to apply a new executable", "error");
    }

    await actions.refreshInstalled();
    actions.renderAll();
    closeDetail();
    toast(`${gameId} configuration saved`, "success");
  };

  $("configure-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    try { await saveConfig(); } catch (err) { toast(String(err), "error"); }
  });
  const fwBtn = $("cfg-firewall");
  if (fwBtn) fwBtn.addEventListener("click", async () => {
    try { toast(await invoke("allow_game_firewall", { gameId }), "success"); }
    catch (err) { toast(String(err), "error"); }
  });
  $("cfg-reset").addEventListener("click", async () => {
    try {
      await invoke("set_runner_overrides", { gameId, overrides: null });
      openConfigure(gameId);
      toast(`${gameId} runner overrides reset`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
  const cfgVerifyRepair = $("cfg-verify-repair");
  if (cfgVerifyRepair) cfgVerifyRepair.addEventListener("click", () => runVerifyRepair(gameId));
  $("cfg-shader-clear").addEventListener("click", async () => {
    try {
      const freed = await invoke("clear_shader_cache", { gameId });
      toast(`Shader cache cleared (${formatBytes(freed)} freed)`, "success");
      openConfigure(gameId);
    } catch (err) { toast(String(err), "error"); }
  });
  $("cfg-prefix-backup").addEventListener("click", async () => {
    let dest = null;
    try { dest = await invoke("pick_path", { mode: "folder", title: `Backup prefix for ${gameId}` }); } catch (_) {}
    if (!dest) return;
    try {
      const out = await invoke("backup_prefix", { gameId, dest });
      toast(`Prefix backup written to ${out}`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
  $("cfg-snap-export").addEventListener("click", async () => {
    let dest = null;
    try { dest = await invoke("pick_path", { mode: "file", title: `Export save snapshot for ${gameId}` }); } catch (_) {}
    if (!dest) return;
    try {
      const files = await invoke("export_save_snapshot", { gameId, destZip: dest });
      toast(`Snapshot exported: ${files.length} save file(s)`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
  $("cfg-snap-import").addEventListener("click", async () => {
    let src = null;
    try { src = await invoke("pick_path", { mode: "file", title: `Import save snapshot for ${gameId}` }); } catch (_) {}
    if (!src) return;
    try {
      const files = await invoke("import_save_snapshot", { gameId, srcZip: src });
      toast(`Snapshot imported: ${files.length} save file(s)`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
  $("cfg-backup-saves").addEventListener("click", () => backupSavesNow(gameId));
  $("cfg-restore-saves").addEventListener("click", () => restoreSavesNow(gameId));
  $("cfg-save-paths-save").addEventListener("click", () => {
    const paths = $("cfg-save-paths").value.split("\n").map((p) => p.trim()).filter(Boolean);
    setSavePathsFor(gameId, paths);
    toast(paths.length ? `Saved ${paths.length} extra save folder(s) for ${gameId}` : "Extra save folders cleared", "success");
  });
  $("cfg-play-15").addEventListener("click", async () => {
    try { await invoke("add_play_seconds", { gameId, seconds: 900 }); await actions.refreshInstalled(); openConfigure(gameId); }
    catch (err) { toast(String(err), "error"); }
  });
  $("cfg-desktop").addEventListener("click", async () => {
    try {
      const info = await invoke("generate_desktop_entry", { gameId, destDir: null });
      toast(`Shortcut written to ${info.path} · deep link ${info.deep_link}`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
  $("cfg-desktop-shortcut").addEventListener("click", async () => {
    try {
      const path = await invoke("create_desktop_shortcut", { gameId });
      toast(`Desktop shortcut created: ${path}`, "success");
    } catch (err) { toast(String(err), "error"); }
  });
}

// ---------- command palette ----------

let paletteIndex = 0;
let paletteItems = [];

export function paletteCommands() {
  return [
    { label: "Go to Catalog", kind: "view", run: () => actions.switchView("catalog") },
    { label: "Go to Library", kind: "view", run: () => actions.switchView("library") },
    { label: "Go to Downloads / Transfers", kind: "view", run: () => actions.switchView("downloads") },
    { label: "Go to Sources", kind: "view", run: () => actions.switchView("sources") },
    { label: "Go to Settings", kind: "view", run: () => actions.switchView("settings") },
    { label: "Refresh catalogs", kind: "action", run: () => actions.refreshCatalogs() },
    { label: state.mode === "shelf" ? "Switch to dense list view" : "Switch to shelf view", kind: "action", run: () => actions.toggleMode() },
  ];
}

export function openPalette() {
  showOverlay("palette-overlay");
  const input = $("palette-input");
  input.value = "";
  paletteIndex = 0;
  renderPalette("");
  input.focus();
}

export function closePalette() {
  const overlay = $("palette-overlay");
  if (overlay.classList.contains("hidden")) return; // nothing open: no focus churn
  overlay.classList.add("hidden");
  restoreOverlayFocus();
}

export function renderPalette(query) {
  const q = query.trim().toLowerCase();
  const cmds = paletteCommands().filter((c) => !q || c.label.toLowerCase().includes(q));
  const games = actions.filteredGames().slice(0, 12).map((g) => ({
    label: `${g.title} (v${g.version})`, kind: "game", run: () => { actions.switchView("catalog"); openDetail(g.id); },
  }));
  paletteItems = [...games, ...cmds];
  paletteIndex = Math.min(paletteIndex, Math.max(0, paletteItems.length - 1));

  $("palette-results").innerHTML = paletteItems.map((item, i) => `
    <li class="${i === paletteIndex ? "selected" : ""}" data-i="${i}">
      ${escapeHtml(item.label)}<span class="kind">${item.kind}</span>
    </li>`).join("");

  $("palette-results").querySelectorAll("li").forEach((li) => {
    li.addEventListener("click", () => runPaletteItem(Number(li.dataset.i)));
  });
}

export function runPaletteItem(i) {
  const item = paletteItems[i];
  if (!item) return;
  closePalette();
  item.run();
}

// The keydown handler in app.js drives the palette selection cursor through
// these helpers (the index/items stay module-private here).
export function resetPaletteCursor(query = "") {
  paletteIndex = 0;
  renderPalette(query);
}

export function paletteStep(delta) {
  paletteIndex = Math.max(0, Math.min(paletteIndex + delta, paletteItems.length - 1));
  renderPalette($("palette-input").value);
}

export function paletteRunSelected() {
  runPaletteItem(paletteIndex);
}

// ---------- palette / detail overlay wiring (split out with the drawers) ----------

$("palette-input").addEventListener("input", (e) => { paletteIndex = 0; renderPalette(e.target.value); });
$("detail-overlay").addEventListener("click", (e) => { if (e.target.id === "detail-overlay") closeDetail(); });
$("palette-overlay").addEventListener("click", (e) => { if (e.target.id === "palette-overlay") closePalette(); });
// Delegated ▶ Watch Trailer / ✕ Show Cover controls: one listener for the whole
// detail overlay, immune to panel re-renders (first click always works).

wireTrailerControls();
