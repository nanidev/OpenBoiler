// OpenBoiler UI — Library view: launch flow, row rendering with lazy disk-size
// fill, "⋯ More" popovers, verify/repair and per-game save backup/restore.
// Split out of app.js; shared state/primitives still come from core.js.
import {
  state, actions, $, escapeHtml, formatBytes, pushBanner, toast,
  resolveCoverImage, fallbackCoverSvg, allGames, effectiveTarget,
} from "./core.js";
import { metaFor, formatPlaytimeShort, formatLastPlayed, inCollection } from "./collections.js";
import { trailerBadge } from "./trailer.js";
// One-way edge only (bigpicture.js never imports this module): the ES-module
// graph stays a strict DAG — cross-view work goes through core.js `actions`.
import { applyRovingTabindex } from "./bigpicture.js";

const { invoke } = window.__TAURI__.core;

// Launch an installed game with the one-time Windows Firewall first-launch
// tip: shown once per catalog install (persisted via mark_first_launched so it
// never repeats), then the launch proceeds normally.
export async function launchInstalledGame(gameId) {
  const entry = state.library.find((l) => l.record && l.record.game_id === gameId);
  if (state.isWindows && entry && !entry.record.first_launched) {
    pushBanner({
      kind: "firewall-tip",
      title: `First launch tip: ${gameId}`,
      body: `Windows Firewall may ask about network access for ${entry.record.exec} (not OpenBoiler). Single-player and joining online servers still work if you cancel or lack admin rights; only hosting a server requires allowing inbound access.`,
    });
    try { await invoke("mark_first_launched", { gameId }); } catch (_) { /* tip may repeat next launch */ }
  }
  // Mark a game as running immediately so controller input pauses at once;
  // gamepad.js's poller clears the flag once the backend process exits.
  state.gameRunning = true;
  try { await invoke("launch_game", { gameId }); toast(`Launching ${gameId}`, "success"); }
  catch (e) { state.gameRunning = false; toast(String(e), "error"); }
}

// Streamlined library action cluster: ▶ Launch · ★ · Configure · ⋯ More.
// The "⋯ More" popover holds the long tail (Verify, Dry run, Snapshot,
// Shortcut, Hide, Uninstall) so rows stay scannable. `moreItems` is a list of
// [dataAttr, label, danger?] triples rendered into the popover; every item
// keeps its original data-* attribute so the existing row wiring applies.
export function libraryActions(gameId, moreItems) {
  const meta = metaFor(gameId);
  return `
      <button class="btn" data-launch="${escapeHtml(gameId)}">&#9654; Launch</button>
      <button class="btn secondary" data-fav="${escapeHtml(gameId)}" title="Toggle favorite">${meta.favorite ? "&#9733;" : "&#9734;"}</button>
      <button class="btn secondary" data-configure="${escapeHtml(gameId)}" title="Details / configure">Configure</button>
      <span class="more-wrap">
        <button class="btn secondary" data-more="${escapeHtml(gameId)}" aria-haspopup="true" aria-expanded="false" title="More actions">&#8943;</button>
        <div class="more-menu hidden" role="menu">
          ${moreItems.map(([attr, label, danger]) =>
            `<button type="button" role="menuitem" class="${danger ? "danger-item" : ""}" data-${attr}="${escapeHtml(gameId)}">${label}</button>`).join("")}
        </div>
      </span>`;
}

// ---------- Library summary ribbon (installed count / disk / playtime) ----------

const libDiskCache = new Map(); // gameId -> total bytes (game dir + prefix + shader cache)
let libDiskToken = 0;           // guards against out-of-order async disk reports

// Install/uninstall changes the disk footprint, so app.js's refreshInstalled()
// drops every cached size through this hook (registered on the actions object).
export function clearLibDiskCache() { libDiskCache.clear(); }
actions.clearLibDiskCache = clearLibDiskCache;

// ---------- Library filters (moved out of app.js to keep the module DAG acyclic) ----------

export function passesFilters(gameId) {
  const meta = metaFor(gameId);
  const f = state.filters;
  if (meta.hidden && !f.showHidden) return false;
  if (f.favoritesOnly && !meta.favorite) return false;
  if (f.tag && !meta.tags.some((t) => t.toLowerCase() === f.tag.toLowerCase())) return false;
  if (f.collection && !inCollection(gameId, f.collection)) return false;
  return true;
}

export function renderTagFilterOptions() {
  const sel = $("lib-tag-filter");
  if (!sel) return;
  const tags = [...new Set(state.rows.flatMap((r) => r.meta.tags || []))].sort();
  const current = sel.value;
  sel.innerHTML = '<option value="">All tags</option>' +
    tags.map((t) => `<option value="${escapeHtml(t)}">${escapeHtml(t)}</option>`).join("");
  if (tags.includes(current)) sel.value = current;
}

// ---------- live "Update Available" badges ----------

// Stores the latest `check_updates` rows (gameId -> update) so Library rows and
// detail sheets can render one-click ⬆ Update badges. app.js calls this both
// for the manual "Check All for Updates" sweep and the launch auto-check.
export function syncAvailableUpdates(updates) {
  for (const u of updates || []) {
    if (u && u.game_id) state.updatesAvailable[u.game_id] = u;
  }
}

export function renderLibrarySummary(installedVisible, localRows) {
  const bar = $("library-summary");
  if (!bar) return;
  const total = installedVisible.length + localRows.length;
  bar.classList.toggle("hidden", total === 0);
  if (total === 0) return;
  let playSeconds = 0;
  for (const { record } of installedVisible) playSeconds += metaFor(record.game_id).play_seconds || 0;
  for (const r of localRows) playSeconds += r.meta.play_seconds || 0;
  $("lib-sum-games").textContent = `${total} game${total === 1 ? "" : "s"}`;
  $("lib-sum-playtime").textContent = playSeconds > 0
    ? `⏱ ${formatPlaytimeShort(playSeconds)} played`
    : "⏱ no playtime yet";
  refreshLibraryDiskSummary(installedVisible);
}

export async function refreshLibraryDiskSummary(installedVisible) {
  const pill = $("lib-sum-disk");
  if (!pill) return;
  const token = ++libDiskToken;
  const ids = installedVisible.map(({ record }) => record.game_id);
  let bytes = 0;
  for (const id of ids) {
    if (libDiskCache.has(id)) { bytes += libDiskCache.get(id); continue; }
    try {
      const usage = await invoke("disk_usage", { gameId: id });
      const b = (usage.game_dir_bytes || 0) + (usage.prefix_bytes || 0) + (usage.shader_cache_bytes || 0);
      libDiskCache.set(id, b);
      bytes += b;
    } catch (_) { /* disk usage unavailable for this game; skip */ }
  }
  if (token !== libDiskToken) return; // a newer render superseded this pass
  pill.textContent = ids.length > 0 ? `💾 ${formatBytes(bytes)} on disk` : "💾 measuring…";
}

// ---------- Steam-style "Recently Played" & "Favorites" quick-launch shelves ----------

// One compact 16:9 shelf card: cover art, title, playtime/last-played subtitle,
// and a one-click ▶ Play button. Card clicks open the game detail sheet.
function shelfCardHtml(id, title, meta, catGame) {
  const coverSrc = resolveCoverImage(catGame || { id, title });
  const bits = [];
  if (meta.play_seconds > 0) bits.push(formatPlaytimeShort(meta.play_seconds));
  if (meta.last_played_unix > 0) {
    const last = formatLastPlayed(meta.last_played_unix);
    if (last) bits.push(`Last played ${escapeHtml(last)}`);
  }
  return `
    <div class="steam-shelf-card" data-shelf-open="${escapeHtml(id)}" title="${escapeHtml(title)}">
      <div class="steam-shelf-art">${fallbackCoverSvg(catGame || { id, title })}${coverSrc ? `<img src="${coverSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}</div>
      <div class="steam-shelf-info">
        <div class="steam-shelf-name">${escapeHtml(title)}</div>
        <div class="meta steam-shelf-sub">${bits.length ? bits.join(" · ") : "Not played yet"}</div>
        <button class="btn shelf-play" type="button" data-shelf-launch="${escapeHtml(id)}">&#9654; Play</button>
      </div>
    </div>`;
}

// Renders (or clears) the shelves strip above #library-list. Only shown on an
// unfiltered Library view: no search query, tag filter, or collection filter.
export function renderLibraryShelves(installedVisible, localRows) {
  const list = $("library-list");
  let box = $("library-shelves");
  if (!box) {
    box = document.createElement("div");
    box.id = "library-shelves";
    list.parentElement.insertBefore(box, list);
  }
  const show = state.query === "" && !state.filters.tag && !state.filters.collection;
  if (!show) { box.innerHTML = ""; box.classList.add("hidden"); return; }

  // Unified owned entries: installed catalog games + local imports.
  const entries = [
    ...installedVisible.map(({ record }) => ({
      id: record.game_id,
      meta: metaFor(record.game_id),
      catGame: allGames().find((x) => x.id === record.game_id) || null,
      title: (allGames().find((x) => x.id === record.game_id) || {}).title || record.game_id,
    })),
    ...localRows.map((r) => ({ id: r.game_id, meta: r.meta, catGame: null, title: r.title || r.game_id })),
  ];

  const recent = entries
    .filter((e) => e.meta.last_played_unix > 0)
    .sort((a, b) => b.meta.last_played_unix - a.meta.last_played_unix)
    .slice(0, 6);
  const favorites = entries.filter((e) => e.meta.favorite === true).slice(0, 6);

  box.innerHTML = [
    recent.length ? `
      <div class="steam-shelf">
        <h3 class="steam-shelf-title">&#128337; Recently Played</h3>
        <div class="steam-shelf-row">${recent.map((e) => shelfCardHtml(e.id, e.title, e.meta, e.catGame)).join("")}</div>
      </div>` : "",
    favorites.length ? `
      <div class="steam-shelf">
        <h3 class="steam-shelf-title">&#9733; Favorites</h3>
        <div class="steam-shelf-row">${favorites.map((e) => shelfCardHtml(e.id, e.title, e.meta, e.catGame)).join("")}</div>
      </div>` : "",
  ].join("");
  box.classList.toggle("hidden", !recent.length && !favorites.length);

  // One-click launch (installed or local — the backend routes both) and card
  // clicks that open the detail sheet. Play clicks must not bubble to the card.
  box.querySelectorAll("[data-shelf-launch]").forEach((b) => b.addEventListener("click", (ev) => {
    ev.stopPropagation();
    launchInstalledGame(b.dataset.shelfLaunch);
  }));
  box.querySelectorAll("[data-shelf-open]").forEach((c) => c.addEventListener("click", () => actions.openDetail(c.dataset.shelfOpen)));
}

export function renderLibrary() {
  const list = $("library-list");
  renderTagFilterOptions();
  const installedVisible = state.library.filter(({ record }) => passesFilters(record.game_id));
  const localRows = state.rows.filter((r) => r.entry_kind === "local" && passesFilters(r.game_id));
  $("library-empty").classList.toggle("hidden", installedVisible.length + localRows.length > 0);
  renderLibrarySummary(installedVisible, localRows);
  renderLibraryShelves(installedVisible, localRows);
  list.innerHTML = [
    ...installedVisible.map(({ record: r, health }) => {
      const meta = metaFor(r.game_id);
      // Trailer / controller badges mirror the catalog entry when it exists.
      const catGame = allGames().find((x) => x.id === r.game_id);
      // Live "Update Available" badge + one-click reinstall of the newest build.
      const upd = state.updatesAvailable[r.game_id];
      const updatePill = upd && upd.latest_version
        ? `<span class="pill" style="background:rgba(47,129,247,0.18);color:#58a6ff;border-color:rgba(47,129,247,0.45)" title="v${escapeHtml(upd.installed_version || r.version)} → v${escapeHtml(upd.latest_version)} available">&#x2B06; Update v${escapeHtml(upd.latest_version)}</span>`
        : "";
      const updateBtn = upd && upd.latest_version
        ? `<button class="btn" data-update-game="${escapeHtml(r.game_id)}" title="Download and verify v${escapeHtml(upd.latest_version)}">&#x2B06; Update</button>`
        : "";
      const coverSrc = resolveCoverImage(catGame || { id: r.game_id, title: r.game_id });
      const playBits = [];
      if (meta.play_seconds > 0) playBits.push(formatPlaytimeShort(meta.play_seconds));
      if (meta.last_played_unix > 0) {
        const last = formatLastPlayed(meta.last_played_unix);
        if (last) playBits.push(`Last played ${escapeHtml(last)}`);
      }
      return `
    <div class="row" data-librow="${escapeHtml(r.game_id)}" tabindex="-1">
      <div class="lib-thumb">${fallbackCoverSvg(catGame || { id: r.game_id, title: r.game_id })}${coverSrc ? `<img src="${coverSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}</div>
      <div class="grow">
        <h3>${escapeHtml(r.game_id)} ${meta.favorite ? "&#9733;" : ""} <span class="pill green">v${escapeHtml(r.version)}</span> ${updatePill}</h3>
        <div class="lib-badges">
          ${health.healthy ? '<span class="pill green">&#x2713; integrity OK</span>' : '<span class="pill red">&#x26a0; repair needed</span>'}
          ${catGame && catGame.controller_support === "full" ? '<span class="pill green" title="Full controller support declared">&#x1F3AE; controller</span>' : ""}
          ${trailerBadge(catGame)}
        </div>
        <div class="meta">${playBits.length ? playBits.join(" · ") : "Not played yet"} · source: ${escapeHtml(r.source_id)} · disk: <span data-disk="${escapeHtml(r.game_id)}">measuring…</span></div>
        ${(health.issues || []).length ? `<div class="meta" style="color:var(--warn,#e0a030)">${health.issues.map(escapeHtml).join("<br/>")}</div>` : ""}
      </div>
      ${updateBtn}
      ${libraryActions(r.game_id, [
        ["verify", "&#x2713; Verify"],
        ["dryrun", "Dry run"],
        ["snapexport", "Snapshot"],
        ["desktop", "Shortcut"],
        [`hide`, meta.hidden ? "Unhide" : "Hide"],
        ["uninstall", "Uninstall", true],
      ])}
    </div>`;
    }),
    ...localRows.map((r) => {
      const coverSrc = resolveCoverImage({ id: r.game_id, title: r.title || r.game_id });
      const playBits = [];
      if (r.meta.play_seconds > 0) playBits.push(formatPlaytimeShort(r.meta.play_seconds));
      if (r.meta.last_played_unix > 0) {
        const last = formatLastPlayed(r.meta.last_played_unix);
        if (last) playBits.push(`Last played ${escapeHtml(last)}`);
      }
      return `
    <div class="row" data-librow="${escapeHtml(r.game_id)}" tabindex="-1">
      <div class="lib-thumb">${fallbackCoverSvg({ id: r.game_id, title: r.title || r.game_id })}${coverSrc ? `<img src="${coverSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}</div>
      <div class="grow">
        <h3>${escapeHtml(r.game_id)} ${r.meta.favorite ? "&#9733;" : ""} <span class="pill amber" title="Locally imported">local · ${escapeHtml(r.kind)}</span></h3>
        <div class="lib-badges">
          <span class="pill" title="${escapeHtml(r.exec_path)}">&#x1F4C1; local import</span>
        </div>
        <div class="meta">${playBits.length ? playBits.join(" · ") : "Not played yet"} · ${escapeHtml(r.title || r.game_id)}</div>
      </div>
      ${libraryActions(r.game_id, [
        ["desktop", "Shortcut"],
        [`hide`, r.meta.hidden ? "Unhide" : "Hide"],
        ["remove-local", "Remove", true],
      ])}
    </div>`;
    }),
  ].join("");

  // Lazy per-row disk size fill (cached; out-of-order responses guarded).
  refreshLibraryRowDisk(list);
  wireMoreMenus(list);

  list.querySelectorAll("[data-verify]").forEach((b) => b.addEventListener("click", async () => {
    try {
      const ok = await invoke("verify_installed", { gameId: b.dataset.verify });
      toast(ok ? `${b.dataset.verify}: integrity OK` : `${b.dataset.verify}: FAILED (exec missing or digest mismatch)`, ok ? "success" : "error");
    } catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-launch]").forEach((b) => b.addEventListener("click", () => launchInstalledGame(b.dataset.launch)));
  // One-click update: re-download + verify the newest catalog build over the
  // installed one (startInstall guards digest-verified targets only).
  list.querySelectorAll("[data-update-game]").forEach((b) => b.addEventListener("click", () => actions.startInstall(b.dataset.updateGame)));
  list.querySelectorAll("[data-uninstall]").forEach((b) => b.addEventListener("click", async () => {
    try { await invoke("uninstall_game", { gameId: b.dataset.uninstall }); toast(`Uninstalled ${b.dataset.uninstall}`, "success"); await actions.refreshInstalled(); actions.renderAll(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-dryrun]").forEach((b) => b.addEventListener("click", async () => {
    try {
      const plan = await invoke("launch_dry_run", { gameId: b.dataset.dryrun });
      toast(`${b.dataset.dryrun} dry-run [${plan.profile}] ${plan.program} ${plan.args.join(" ")} · preflight: ${plan.preflight.status}`, "success");
      console.info("launch plan", plan);
    } catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-fav]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.fav;
    try {      await invoke("set_favorite", { gameId: id, favorite: !metaFor(id).favorite }); await actions.refreshInstalled(); actions.renderAll(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-hide]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.hide;
    try {      await invoke("set_hidden", { gameId: id, hidden: !metaFor(id).hidden }); await actions.refreshInstalled(); actions.renderAll(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-configure]").forEach((b) => b.addEventListener("click", () => actions.openConfigure(b.dataset.configure)));
  list.querySelectorAll("[data-desktop]").forEach((b) => b.addEventListener("click", async () => {
    try {
      const info = await invoke("generate_desktop_entry", { gameId: b.dataset.desktop, destDir: null });
      toast(`Shortcut written to ${info.path} · deep link ${info.deep_link}`, "success");
    } catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-snapexport]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.snapexport;
    // Native save dialog instead of window.prompt.
    let dest = null;
    try { dest = await invoke("pick_path", { mode: "file", title: `Export save snapshot for ${id}` }); }
    catch (_) { dest = null; }
    if (!dest) return;
    try {
      const files = await invoke("export_save_snapshot", { gameId: id, destZip: dest });
      toast(`Snapshot exported: ${files.length} save file(s)`, "success");
    } catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-remove-local]").forEach((b) => b.addEventListener("click", async () => {
    try { await invoke("remove_local_game", { gameId: b.dataset.removeLocal }); await actions.refreshInstalled(); actions.renderAll(); toast("Local entry removed", "success"); }
    catch (e) { toast(String(e), "error"); }
  }));
  applyRovingTabindex(); // one tabbable library row for arrow-key navigation
}

// ---------- Library row helpers (disk fill + "⋯ More" popover) ----------

// Fills each row's `disk:` placeholder from disk_usage (best-effort, cached in
// libDiskCache). A token guards against out-of-order async reports.
let libRowDiskToken = 0;
export async function refreshLibraryRowDisk(list) {
  const token = ++libRowDiskToken;
  for (const el of list.querySelectorAll("[data-disk]")) {
    const id = el.dataset.disk;
    let bytes = libDiskCache.get(id);
    if (bytes == null) {
      try {
        const usage = await invoke("disk_usage", { gameId: id });
        bytes = (usage.game_dir_bytes || 0) + (usage.prefix_bytes || 0) + (usage.shader_cache_bytes || 0);
        libDiskCache.set(id, bytes);
      } catch (_) {
        if (token === libRowDiskToken) el.textContent = "unavailable";
        continue;
      }
    }
    if (token === libRowDiskToken && el.isConnected) el.textContent = formatBytes(bytes);
  }
}

// One open "⋯ More" popover at a time; closes on outside click / Escape and
// after any menu-item activation.
export function wireMoreMenus(scope) {
  for (const btn of scope.querySelectorAll("[data-more]")) {
    if (btn.dataset.wired) continue;
    btn.dataset.wired = "1";
    const menu = btn.parentElement.querySelector(".more-menu");
    if (!menu) continue;
    btn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const open = menu.classList.contains("hidden");
      closeAllMoreMenus();
      if (open) {
        menu.classList.remove("hidden");
        btn.setAttribute("aria-expanded", "true");
      }
    });
    for (const item of menu.querySelectorAll("button")) {
      item.addEventListener("click", (ev) => { ev.stopPropagation(); closeAllMoreMenus(); });
    }
  }
}

export function closeAllMoreMenus() {
  document.querySelectorAll(".more-menu:not(.hidden)").forEach((m) => m.classList.add("hidden"));
  document.querySelectorAll('[data-more][aria-expanded="true"]').forEach((b) => b.setAttribute("aria-expanded", "false"));
}
document.addEventListener("click", () => closeAllMoreMenus());
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeAllMoreMenus(); });

// "Verify / Repair Install": re-checks install health (record + executable on
// disk), reports concrete issues, and offers one-click reinstall when the game
// is still available in a catalog with verified digests.
export async function runVerifyRepair(gameId) {
  let report;
  try {
    report = await invoke("verify_install_report", { gameId });
  } catch (e) { toast(String(e), "error"); return; }
  if (report.healthy) { toast(`${gameId}: integrity OK`, "success"); return; }
  const issues = (report.issues || []).join("; ") || "install record or executable is missing";
  const g = allGames().find((x) => x.id === gameId);
  const canRepair = !!g && !!effectiveTarget(g);
  if (canRepair && window.confirm(`${gameId} needs repair:\n${issues}\n\nReinstall now?`)) {
    actions.closeDetail();
    actions.startInstall(gameId);
    return;
  }
  toast(canRepair ? `${gameId}: ${issues}` : `${gameId}: ${issues} (no verified catalog target to reinstall from)`, "error");
}

// ---------- per-game save backup / restore (local timestamped zips) ----------
// Backups land in <games_root>/.saves-backups/<game_id>/ as
// saves-<id>-YYYYMMDD-HHMMSS.zip. Optional extra save folders are archived
// alongside the conventional ones; they're configured per game here and also
// hinted by catalog entries via `save_paths`.

const SAVE_PATHS_KEY = "ogl.savepaths.v1";

export function savePathsFor(gameId) {
  try {
    const map = JSON.parse(localStorage.getItem(SAVE_PATHS_KEY) || "{}");
    return Array.isArray(map[gameId]) ? map[gameId] : [];
  } catch (_) { return []; }
}

export function setSavePathsFor(gameId, paths) {
  let map = {};
  try { map = JSON.parse(localStorage.getItem(SAVE_PATHS_KEY) || "{}"); } catch (_) {}
  const clean = (paths || []).map((p) => String(p).trim()).filter(Boolean);
  if (clean.length) map[gameId] = clean; else delete map[gameId];
  localStorage.setItem(SAVE_PATHS_KEY, JSON.stringify(map));
}

export async function backupSavesNow(gameId) {
  try {
    const info = await invoke("backup_game_saves", { gameId, extraPaths: savePathsFor(gameId) });
    toast(`Save backup created: ${info.file_count} file(s), ${formatBytes(info.total_bytes)} → ${info.zip_path}`, "success");
  } catch (e) { toast(String(e), "error"); }
}

export async function restoreSavesNow(gameId) {
  try {
    const list = await invoke("list_save_backups", { gameId });
    if (!list.length) {
      toast("No save backups yet for this game — create one with “Backup Saves (.zip)” first.", "error");
      return;
    }
    const newest = list[0];
    if (!window.confirm(`Restore the newest save backup?\n\n${newest.zip_path}\n(${newest.file_count} file(s), ${formatBytes(newest.total_bytes)})`)) return;
    const files = await invoke("restore_game_saves", { gameId, zipPath: newest.zip_path });
    toast(`Restored ${files.length} save file(s)`, "success");
  } catch (e) { toast(String(e), "error"); }
}
// ---------- library add/scan drawer ----------

$("add-scan-toggle").addEventListener("click", () => {
  const drawer = $("add-scan-drawer");
  const open = drawer.classList.toggle("hidden");
  $("add-scan-toggle").setAttribute("aria-expanded", String(!open));
});

// Library summary ribbon: "Check All for Updates" sweeps every enabled source.
$("lib-check-updates")?.addEventListener("click", async (ev) => {
  const btn = ev.currentTarget;
  btn.disabled = true;
  try {
    const results = await invoke("check_updates") || [];
    const updates = results.filter((r) => r.game_id);
    const errors = results.filter((r) => r.error);
    // Store the sweep so every installed row can show its live ⬆ Update badge.
    syncAvailableUpdates(updates);
    renderLibrary();
    if (updates.length === 0 && errors.length === 0) toast("All installed games are up to date", "success");
    else if (updates.length > 0) {
      pushBanner({
        kind: "source-error",
        title: `${updates.length} update${updates.length === 1 ? "" : "s"} available`,
        body: updates.map((u) => `${u.game_id}: v${u.installed_version} → v${u.latest_version}`).join("\n"),
        remediation: "Reinstall the game from the Catalog to update it.",
      });
    }
    for (const e of errors.slice(0, 3)) toast(`Update check failed for ${e.source_id}: ${e.error}`, "error");
  } catch (err) { toast(String(err), "error"); }
  finally { btn.disabled = false; }
});

// Empty-library state shortcuts: jump to the Catalog, or open the scan drawer.
$("library-empty-browse")?.addEventListener("click", () => actions.switchView("catalog"));
$("library-empty-scan")?.addEventListener("click", () => {
  $("add-scan-drawer").classList.remove("hidden");
  $("add-scan-toggle").setAttribute("aria-expanded", "true");
});

$("lib-show-hidden").addEventListener("change", (e) => { state.filters.showHidden = e.target.checked; renderLibrary(); });
$("lib-favorites-only").addEventListener("change", (e) => { state.filters.favoritesOnly = e.target.checked; renderLibrary(); });

$("lib-tag-filter").addEventListener("change", (e) => { state.filters.tag = e.target.value; renderLibrary(); });
// ---------- library add/scan + local import forms (inside #library-view) ----------

// ---------- folder scan form ----------

$("scan-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const box = $("scan-results");
  box.innerHTML = '<div class="meta">Scanning…</div>';
  try {
    const dryRun = $("scan-dry-run").checked;
    const candidates = await invoke("scan_folder", { path: $("scan-path").value.trim(), dryRun });
    if (candidates.length === 0) {
      box.innerHTML = '<div class="meta">No game executables found in that folder.</div>';
      return;
    }
    box.innerHTML = candidates.map((c, i) => `
      <div class="row">
        <div class="grow">
          <h3>${escapeHtml(c.derived_title)} ${c.duplicate ? `<span class="pill amber" title="${escapeHtml(c.duplicate_reason || "")}">duplicate</span>` : `<span class="pill">${escapeHtml(c.kind)}</span>`}</h3>
          <div class="meta">id: ${escapeHtml(c.derived_id)} · ${escapeHtml(c.exec_path)}</div>
        </div>
        ${c.duplicate ? "" : `<button class="btn" data-scan-import="${i}" ${dryRun ? 'disabled title="Preview mode — uncheck to import"' : ""}>Import</button>`}
      </div>`).join("");
    box.querySelectorAll("[data-scan-import]").forEach((b) => b.addEventListener("click", async () => {
      const c = candidates[Number(b.dataset.scanImport)];
      try {
        await invoke("import_scan_candidate", { execPath: c.exec_path });
        toast(`Imported ${c.derived_id}`, "success");
        await actions.refreshInstalled();
        actions.renderAll();
      } catch (err) { toast(String(err), "error"); }
    }));
  } catch (err) { box.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(err))}</div>`; }
});

$("local-import-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  try {
    await invoke("import_local_game", { input: {
      gameId: $("li-id").value.trim(),
      title: $("li-title").value.trim(),
      execPath: $("li-exec").value.trim(),
      kind: $("li-kind").value,
      iconPath: $("li-icon").value.trim() || null,
    } });
    e.target.reset();
    // reset() restores the first option; keep the host-appropriate default.
    const kindSel = $("li-kind");
    if (kindSel) kindSel.value = state.isWindows ? "native-exe" : "binary";
    await actions.refreshInstalled();
    actions.renderAll();
    toast("Local game imported", "success");
  } catch (err) { toast(String(err), "error"); }
});
