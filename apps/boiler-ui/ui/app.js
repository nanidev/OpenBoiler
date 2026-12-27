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
// sources_ui.js. This file keeps catalog rendering + filters, view switching,
// global event wiring, the window.* bridge for gamepad.js, and startup bootstrap.
import {
  state, actions, $, escapeHtml, uiScrollBehavior, toast,
  pushBanner, clearBanners, fallbackCoverSvg, resolveCoverImage, cardArtwork,
} from "./core.js";
import {
  resolveTrailer, trailerBadge, toggleTrailerPlayback,
} from "./trailer.js";
import {
  metaFor, loadCollections, inCollection, renderCollectionFilterOptions,
  syncCollectionSelects, toggleFavoriteGame,
} from "./collections.js";
import {
  renderSettings, applyAppearance, SETTINGS_TABS, activateSettingsTab,
} from "./settings.js";
import { renderDownloads, refreshQueue, renderQueue, updateQueueBadge } from "./downloads_ui.js";
import { launchInstalledGame, renderLibrary } from "./library_ui.js";
import {
  openDetail, closeDetail, openCouchModal, closeCouchModal,
  closeRunningGameNow, openPalette, closePalette,
  paletteStep, paletteRunSelected,
} from "./detail_ui.js";
import {
  setBigPicture, toggleBigPicture, runBpAction, cycleBpView, cycleBpFilter,
  openQuickOverlay, closeQuickOverlay, quickOverlayOpen, renderGlyphBar,
  applyBigPictureFocus, bpFocusedGame, moveBpFocus, syncBpViewSwitcher,
  activateBpFocus, detailsBpFocus, applyRovingTabindex,
  kbMove, kbJump, kbActivate, anyOverlayOpen, trapTabInOverlay,
} from "./bigpicture.js";
import "./sources_ui.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

export function allGames() {
  return state.snapshots.flatMap((snap) =>
    snap.games.map((g) => ({ ...g, source_id: g.source_id ?? snap.source.source_id }))
  );
}

// ---------- catalog playability & filters ----------

export function hostTargetKey() {
  return state.snapshots[0]?.host_target || "";
}

// The artifact the in-app Install button would fetch for this game: the native
// host target, or a detected runner fallback (Wine/Proton on Linux, WSL2 on
// Windows) when the native target is missing/unverified.
export function effectiveTarget(g) {
  const host = hostTargetKey();
  const native = (g.targets || {})[host] || null;
  if (native && g.availability_status === "verified" && native.blake3) {
    return { key: host, artifact: native, viaRunner: false };
  }
  if (g.fallback_target && g.fallback_url) {
    const fb = (g.targets || {})[g.fallback_target] || null;
    return { key: g.fallback_target, artifact: fb, viaRunner: true };
  }
  return null;
}

// True when no digest-verified in-app install exists: the card must offer an
// external "Get Installer" link instead of ever enqueueing a download that
// would fail with `BLAKE3 digest mismatch: expected , got ...`.
function isExternalOnly(g) {
  return effectiveTarget(g) === null;
}

// Official download URL for the external-installer flow (native target first,
// then any declared target, so the button always has a real https link).
export function externalUrlFor(g) {
  const host = hostTargetKey();
  const native = (g.targets || {})[host];
  if (native && /^https:\/\//i.test(native.url)) return native.url;
  for (const t of Object.values(g.targets || {})) {
    if (t && /^https:\/\//i.test(t.url)) return t.url;
  }
  return null;
}

// Genre buckets for the catalog genre dropdown: a game matches when any of its
// tags contains one of the bucket keywords.
const GENRE_KEYWORDS = {
  "FPS": ["fps", "shooter", "arena", "deathmatch"],
  "RTS": ["rts", "real-time strategy", "realtime strategy"],
  "Strategy": ["strategy", "turn-based", "tbs", "4x", "wargame", "tower defense"],
  "RPG / Roguelike": ["rpg", "roguelike", "roguelite", "role-playing"],
  "Simulation": ["simulation", "sim", "tycoon", "city", "farming", "vehicle", "flight", "life"],
  "Space": ["space", "sci-fi", "scifi", "astronomy", "orbit", "star"],
  "Racing": ["racing", "race", "rally", "driving", "kart"],
  "Platformer": ["platformer", "platform", "mario"],
  "Sandbox / Puzzle": ["sandbox", "puzzle", "blocks", "physics", "minesweeper", "sokoban"],
};

function gameMatchesGenre(g, genre) {
  if (!genre) return true;
  const keywords = GENRE_KEYWORDS[genre] || [];
  const tags = (g.tags || []).join(" ").toLowerCase();
  return keywords.some((k) => tags.includes(k));
}

// Playability bucket for a game under the current filter semantics:
// "oneclick" | "playable" (native verified incl. runner fallbacks) |
// "external" (official link only). "installed" is orthogonal.
function playabilityBucket(g) {
  if (isInstalled(g.id)) return "installed";
  const host = hostTargetKey();
  const native = (g.targets || {})[host];
  if (native && g.availability_status === "verified" && native.blake3) return "oneclick";
  if (g.fallback_target && g.fallback_url) return "playable";
  return "external";
}

export function filteredGames() {
  const q = state.query.trim().toLowerCase();
  const f = state.catalogFilter;
  let games = allGames().filter((g) => {
    if (q && ![g.title, g.id, g.version, g.source_id, ...(g.tags || [])]
      .join(" ").toLowerCase().includes(q)) return false;
    if (!gameMatchesGenre(g, f.genre)) return false;
    // The catalog "★ Favorites" pill mirrors the Library favorites-only filter.
    if (state.filters.favoritesOnly && !metaFor(g.id).favorite) return false;
    if (state.filters.collection && !inCollection(g.id, state.filters.collection)) return false;
    const bucket = playabilityBucket(g);
    switch (f.playability) {
      case "oneclick": return bucket === "oneclick";
      case "playable": return bucket === "oneclick" || bucket === "playable";
      case "external": return bucket === "external";
      case "installed": return bucket === "installed";
      // "Controller Friendly": games whose manifest declares controller_support
      // (full or partial). Optional field — absent means unknown, not filtered.
      case "controller": return g.controller_support === "full" || g.controller_support === "partial";
      // "Has Trailer": games whose manifest trailer resolves to a supported source.
      case "trailer": return !!resolveTrailer(g);
      default: return true;
    }
  });
  if (f.sort === "az") {
    games = [...games].sort((a, b) => String(a.title).localeCompare(String(b.title)));
  } else if (f.sort === "size") {
    const sizeOf = (g) => {
      const t = effectiveTarget(g);
      return t && t.artifact ? (t.artifact.size || Number.MAX_SAFE_INTEGER) : Number.MAX_SAFE_INTEGER;
    };
    games = [...games].sort((a, b) => sizeOf(a) - sizeOf(b));
  }
  return games;
}

// Live counts for the playability pills AND the Big Picture quick filter ribbon
// (computed over the query+genre-filtered set so pill numbers stay consistent
// with what the user is looking at).
export function catalogPillCounts() {
  const f = state.catalogFilter;
  const q = state.query.trim().toLowerCase();
  const base = allGames().filter((g) => {
    if (q && ![g.title, g.id, g.version, g.source_id, ...(g.tags || [])]
      .join(" ").toLowerCase().includes(q)) return false;
    return gameMatchesGenre(g, f.genre);
  });
  const counts = { all: base.length, oneclick: 0, playable: 0, external: 0, installed: 0, controller: 0, favorites: 0, trailer: 0 };
  for (const g of base) {
    const b = playabilityBucket(g);
    if (b === "oneclick") { counts.oneclick++; counts.playable++; }
    else if (b === "playable") counts.playable++;
    else if (b === "external") counts.external++;
    else if (b === "installed") counts.installed++;
    if (g.controller_support === "full" || g.controller_support === "partial") counts.controller++;
    if (metaFor(g.id).favorite) counts.favorites++;
    if (resolveTrailer(g)) counts.trailer++;
  }
  return counts;
}

function renderPlayabilityPills() {
  const box = $("playability-pills");
  if (!box) return;
  const f = state.catalogFilter;
  const counts = catalogPillCounts();
  const pills = [
    ["all", `All (${counts.all})`],
    ["oneclick", `1-Click Install (${counts.oneclick})`],
    ["playable", `Playable incl. Runners (${counts.playable})`],
    ["external", `External Installer (${counts.external})`],
    ["installed", `Installed (${counts.installed})`],
    ["controller", `Controller Friendly (${counts.controller})`],
    ["trailer", `Has Trailer (${counts.trailer})`],
  ];
  box.innerHTML = pills.map(([key, label]) =>
    `<button class="pill filter-pill${f.playability === key ? " active" : ""}" data-playfilter="${key}">${label}</button>`
  ).join("");
  box.querySelectorAll("[data-playfilter]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.catalogFilter.playability = btn.dataset.playfilter;
      renderCatalog();
    }));
}

export function isInstalled(gameId) {
  return state.installed.some((r) => r.game_id === gameId);
}

// True when the game was adopted/imported into the local Library (launchable
// even without a digest-verified in-app install).
export function isInLibrary(gameId) {
  return state.rows.some((r) => r.game_id === gameId);
}

// First non-duplicate external installation detected for a catalog game id
// (from detect_external_installs: standard OS install locations sweep).
function detectedInstallFor(gameId) {
  return state.externalInstalls.find((i) => i.game_id === gameId && !i.duplicate) || null;
}

// Placeholder/demo sources (example.org URLs) are labeled, never silently trusted.
function isDemoSource(url) {
  return /example\.(org|com|net)/i.test(String(url || ""));
}

// Bundled offline seed catalog: real FOSS games with provenance, no remote signature yet.
export function isBundledSeedSource(sourceId) {
  return sourceId === "bundled-oss";
}

// Verification badges: signed catalogs vs bundled seed vs unverified fixtures.
function signatureBadge(g) {
  if (g.signature_verified) return '<span class="pill green" title="Ed25519 signature verified">&#x2713; signed</span>';
  if (isBundledSeedSource(g.source_id)) return '<span class="pill amber" title="Bundled offline seed catalog — provenance shown, no remote signature yet">seed &middot; bundled</span>';
  if (isDemoSource(g.source_id)) return '<span class="pill amber" title="Unverified local fixture / demo data">demo &middot; unverified</span>';
  return '<span class="pill red" title="Signature not verified">&#x26a0; unsigned</span>';
}

// Availability badge: deliberately separate from signature trust. A signed
// manifest can still point at dead links, so reachability is reported on its
// own and never implied by the "signed" pill.
function availabilityBadge(g) {
  if (!g.supported_target) return "";
  const status = g.availability_status || "unknown";
  const note = g.availability_note ? ` title="${escapeHtml(g.availability_note)}"` : "";
  if (status === "verified") return `<span class="pill green"${note}>&#x2713; link verified</span>`;
  if (status === "dead") return `<span class="pill red"${note}>&#x26a0; link dead</span>`;
  if (status === "unverified") return `<span class="pill amber"${note}>external installer</span>`;
  return `<span class="pill"${note}>availability unknown</span>`;
}

function gameStatusPill(gameId) {
  if (isInstalled(gameId)) return '<span class="pill green">&#x2713; installed</span>';
  const job = state.jobs.find((j) => j.game_id === gameId && ["active", "queued", "paused"].includes(j.state));
  if (job) {
    const label = job.state === "paused" ? "paused" : job.state === "queued" ? "queued" : "downloading";
    return `<span class="pill amber">&#x21e9; ${label}</span>`;
  }
  if (state.queue.has(gameId)) return '<span class="pill">starting…</span>';
  return "";
}

// ---------- rendering ----------

// Primary card action: digest-verified in-app Install, or an external
// "Get Installer" link for unverified/empty-digest targets (never enqueue a
// download that would trip `BLAKE3 digest mismatch: expected , got ...`).
export function primaryInstallButton(g) {
  if (isInstalled(g.id)) return '<span class="pill green">&#x2713; installed</span>';
  // Adopted external installs are launchable from the Library view.
  if (isInLibrary(g.id)) return '<span class="pill green">&#x2713; in library</span>';
  const eff = effectiveTarget(g);
  if (!eff) {
    const url = externalUrlFor(g);
    const note = g.availability_note ? ` title="${escapeHtml(g.availability_note)}"` : "";
    // Externally installed game detected on this host: offer one-click adoption.
    const detected = detectedInstallFor(g.id);
    const adoptBtn = detected
      ? `<button class="btn" data-adopt="${escapeHtml(detected.exec_path)}" title="Found at ${escapeHtml(detected.exec_path)} — adopt into the Library and play">&#9654; Play (Detected)</button>`
      : "";
    const getLink = url
      ? `<a class="btn secondary ext-link" href="${escapeHtml(url)}"${note}>Get Installer &#8599;</a>`
      : "";
    if (adoptBtn || getLink) return adoptBtn + getLink;
    return '<button class="btn" disabled title="No download link available">Install</button>';
  }
  const via = eff.viaRunner && g.fallback_playability
    ? ` title="${escapeHtml(g.fallback_playability)}: ${escapeHtml(eff.key)} build installed and launched through the detected runner"`
    : "";
  return `<button class="btn" data-install="${escapeHtml(g.id)}"${via}>Install</button>`;
}

// Small badge describing how this game plays on the current host. The plain
// "external installer" state is intentionally NOT rendered here: the amber
// availabilityBadge() next to the signature pill already says it, and a second
// copy below the buttons duplicated the label on every card.
function playabilityPill(g) {
  if (g.playability === "via Java") return '<span class="pill" title="Launches via java -jar (Java runtime required)">via Java</span>';
  if (g.fallback_playability) {
    const label = g.fallback_playability === "via Wine/Proton" ? "Wine/Proton" : "WSL2";
    return `<span class="pill green" title="${escapeHtml(g.fallback_playability)} (${escapeHtml(g.fallback_target || "")})">&#x2713; ${escapeHtml(label)}</span>`;
  }
  if (g.playability === "1-click install") return '<span class="pill green">supported</span>';
  return g.supported_target ? '<span class="pill green">supported</span>' : '<span class="pill amber">no host target</span>';
}

// ---------- batched / progressive catalog rendering ----------
// Building every card in one innerHTML shot stalled first paint on large
// catalogs (the initial "startup hang"). Instead the first CATALOG_BATCH cards
// render synchronously so the viewport appears instantly, and the remaining
// chunks append 16-per-frame via requestAnimationFrame. An IntersectionObserver
// sentinel at the bottom of the grid is a backstop for very tall viewports.
// Every re-render bumps `catalogRenderToken`, so rapid typing / filter changes
// cancel in-flight batches instead of landing stale cards.

const CATALOG_BATCH = 16;
export let catalogRenderToken = 0;
let catalogBatchRaf = 0;
let catalogObserver = null;
export let catalogBatchGames = [];   // filtered list the current batches are appending from
export let catalogBatchIndex = 0;    // next card index to append

function shelfCardHtml(g, priority, stagger = -1) {
  // `stagger` drives the cascaded entrance animation (capped at the first 16
  // visible cards so scrolling stays instant).
  return `
      <article class="card" data-game="${escapeHtml(g.id)}" tabindex="-1"${stagger >= 0 ? ` style="--stagger:${stagger}"` : ""}>
        <div class="card-art">
          ${cardArtwork(g, priority)}
          <div class="card-status">${gameStatusPill(g.id)}</div>
        </div>
        <div class="card-body">
          <h3>${escapeHtml(g.title)}</h3>
          <div class="meta">v${escapeHtml(g.version)} · ${escapeHtml(g.source_id)}</div>
          <div class="card-badges">${signatureBadge(g)}${availabilityBadge(g)}${trailerBadge(g)}</div>
          <div>${(g.tags || []).slice(0, 3).map((t) => `<span class="tag">${escapeHtml(t)}</span>`).join("")}</div>
          <div class="card-actions">
            ${primaryInstallButton(g)}
            <button class="btn secondary" data-details="${escapeHtml(g.id)}">Details</button>
            ${playabilityPill(g)}
          </div>
        </div>
      </article>`;
}

function denseRowHtml(g, stagger = -1) {
  // Real 16:9 cover thumbnail (bundled covers/<id>.png when available); the
  // deterministic monogram SVG sits underneath and removes itself cleanly on
  // load error. `stagger` drives the cascaded entrance animation (capped at
  // the first 16 visible cards so scrolling stays instant).
  const coverSrc = resolveCoverImage(g);
  return `
      <div class="row" data-game="${escapeHtml(g.id)}" tabindex="-1"${stagger >= 0 ? ` style="--stagger:${stagger}"` : ""}>
        <div class="dense-art">${fallbackCoverSvg(g)}${coverSrc ? `<img src="${coverSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}</div>
        <div class="grow">
          <h3>${escapeHtml(g.title)}</h3>
          <div class="meta">v${escapeHtml(g.version)} · ${escapeHtml(g.source_id)} · ${(g.tags || []).join(", ")}</div>
        </div>
        ${gameStatusPill(g.id)}
        ${playabilityPill(g)}
        ${signatureBadge(g)}
        ${availabilityBadge(g)}
        ${trailerBadge(g)}
        ${primaryInstallButton(g)}
      </div>`;
}

// Wire the interactive elements of freshly appended cards (delegation-free to
// match the existing per-card listener style).
function wireCatalogCards(nodes) {
  const grid = $("catalog-grid");
  for (const el of nodes) {
    el.addEventListener("click", (ev) => {
      // Buttons and external links inside the card handle themselves.
      if (ev.target.closest("button, a")) return;
      openDetail(el.dataset.game);
    });
  }
  for (const btn of grid.querySelectorAll("[data-install]")) {
    if (btn.dataset.wired) continue;
    btn.dataset.wired = "1";
    btn.addEventListener("click", () => startInstall(btn.dataset.install));
  }
  // Adopt a detected external installation into the Library and launch it.
  for (const btn of grid.querySelectorAll("[data-adopt]")) {
    if (btn.dataset.wired) continue;
    btn.dataset.wired = "1";
    btn.addEventListener("click", async () => {
      try {
        const entry = await invoke("adopt_external_install", { execPath: btn.dataset.adopt });
        toast(`Adopted ${entry.game_id} into the Library`, "success");
        await refreshInstalled();
        renderAll();
        await launchInstalledGame(entry.game_id);
      } catch (e) { toast(String(e), "error"); }
    });
  }
  // The card click handler skips buttons, so wire the Details button explicitly.
  for (const btn of grid.querySelectorAll("[data-details]")) {
    if (btn.dataset.wired) continue;
    btn.dataset.wired = "1";
    btn.addEventListener("click", () => openDetail(btn.dataset.details));
  }
}

// Append the next chunk of cards. Returns false when the list is exhausted or
// this batch was cancelled by a newer renderCatalog() call.
function appendCatalogBatch(token) {
  if (token !== catalogRenderToken) return false;
  const grid = $("catalog-grid");
  const end = Math.min(catalogBatchIndex + CATALOG_BATCH, catalogBatchGames.length);
  if (catalogBatchIndex >= end) return false;
  // Big Picture Mode always appends shelf cover cards (see effectiveMode).
  const shelf = effectiveMode() === "shelf";
  const html = [];
  for (let i = catalogBatchIndex; i < end; i++) {
    // The first 8 visible shelf cards get fetchpriority="high"; everything
    // else lazy-decodes. Dense rows use real covers when available.
    const priority = shelf && i < 8;
    // Cascaded entrance stagger, capped at the first 16 visible cards.
    const stagger = i < 16 ? i : -1;
    html.push(shelf
      ? shelfCardHtml(catalogBatchGames[i], priority, stagger)
      : denseRowHtml(catalogBatchGames[i], stagger));
  }
  grid.insertAdjacentHTML("beforeend", html.join(""));
  wireCatalogCards([...grid.children].slice(catalogBatchIndex, end));
  catalogBatchIndex = end;
  applyRovingTabindex(); // keep exactly one tabbable card as batches append
  return catalogBatchIndex < catalogBatchGames.length;
}

export function scheduleCatalogBatches(token) {
  cancelAnimationFrame(catalogBatchRaf);
  const step = () => {
    if (token !== catalogRenderToken) return; // cancelled by a newer render
    if (!appendCatalogBatch(token)) return;   // done or stale
    catalogBatchRaf = requestAnimationFrame(step);
  };
  catalogBatchRaf = requestAnimationFrame(step);
}

function ensureCatalogSentinel() {
  if (catalogObserver || typeof IntersectionObserver === "undefined") return;
  const sentinel = $("catalog-sentinel");
  if (!sentinel) return;
  catalogObserver = new IntersectionObserver((entries) => {
    for (const entry of entries) {
      // Sentinel scrolled into view: pull the next chunk in immediately.
      if (entry.isIntersecting) scheduleCatalogBatches(catalogRenderToken);
    }
  }, { rootMargin: "600px 0px" });
  catalogObserver.observe(sentinel);
}

// Big Picture Mode always renders the 16:9 cover-card shelf grid, even when
// the desktop preference is the dense list view: horizontal `.row` cards get
// squished inside BP's 4-column grid and clip their Install buttons off-screen.
// `state.mode` itself is never mutated here, so exiting Big Picture restores
// the user's chosen desktop grid/list layout cleanly.
function effectiveMode() { return state.bigPicture ? "shelf" : state.mode; }

export function renderCatalog() {
  const games = filteredGames();
  renderPlayabilityPills();
  const total = allGames().length;
  const countEl = $("filter-count");
  if (countEl) {
    countEl.textContent = `Showing ${games.length} of ${total} games`;
    countEl.classList.toggle("hidden", total === 0);
  }
  syncFavoritePills();
  const grid = $("catalog-grid");
  $("empty-state").classList.toggle("hidden", games.length > 0);
  // Class toggles follow the effective mode so BP never renders `.dense` rows
  // inside its 4-column grid while the desktop preference stays untouched.
  grid.classList.toggle("grid", effectiveMode() === "shelf");
  grid.classList.toggle("dense", effectiveMode() !== "shelf");
  // No inline column overrides: the responsive auto-fill grid in styles.css
  // owns the layout. A fixed `repeat(N, minmax(230px, 300px))` track set here
  // overflowed narrow panes and pushed cards under #sidebar.

  // Cancel any in-flight batched appends from a previous filter/search state.
  catalogRenderToken++;
  cancelAnimationFrame(catalogBatchRaf);
  grid.innerHTML = "";
  catalogBatchGames = games;
  catalogBatchIndex = 0;

  // First batch renders synchronously so the viewport is never empty.
  appendCatalogBatch(catalogRenderToken);
  if (catalogBatchIndex < catalogBatchGames.length) {
    scheduleCatalogBatches(catalogRenderToken);
    ensureCatalogSentinel();
  }
  // Keep the Big Picture focus ring valid when filters shrink the list; with an
  // empty result set the hero banner hides so no stale game art lingers.
  state.bpFocusIndex = Math.min(state.bpFocusIndex, Math.max(0, games.length - 1));
  applyBigPictureFocus();
  applyRovingTabindex();
}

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

// ---------- Sources view ----------

export function renderSources() {
  $("sources-list").innerHTML = state.sources.map((s) => `
    <div class="row">
      <div class="grow">
        <h3>${escapeHtml(s.name)} ${s.enabled ? '<span class="pill green">enabled</span>' : '<span class="pill amber">disabled</span>'} ${s.is_default ? '<span class="pill">default</span>' : ""} ${isBundledSeedSource(s.source_id) ? '<span class="pill amber" title="Bundled offline seed catalog — no network required">bundled seed</span>' : isDemoSource(s.manifest_url) ? '<span class="pill amber" title="Placeholder URL — demo/fixture data only">demo</span>' : ""}</h3>
        <div class="meta">${escapeHtml(s.source_id)} · ${escapeHtml(s.manifest_url)}</div>
        ${(s.extra_pubkey_ed25519 || []).length ? `<div class="meta">extra trusted keys: ${s.extra_pubkey_ed25519.length}</div>` : ""}
        ${s.license ? `<div class="meta">license: ${escapeHtml(s.license)}${s.redistribution ? ` · redistribution: ${escapeHtml(s.redistribution)}` : ""}</div>` : ""}
      </div>
      <button class="btn secondary" data-toggle-source="${escapeHtml(s.source_id)}" data-enable="${!s.enabled}">${s.enabled ? "Disable" : "Enable"}</button>
      ${s.is_default ? "" : `<button class="btn danger" data-delete-source="${escapeHtml(s.source_id)}">Delete</button>`}
    </div>`).join("");

  $("sources-list").querySelectorAll("[data-toggle-source]").forEach((b) => b.addEventListener("click", async () => {
    try { state.sources = await invoke("set_source_enabled", { sourceId: b.dataset.toggleSource, enabled: b.dataset.enable === "true" }); renderSources(); }
    catch (e) { toast(String(e), "error"); }
  }));
  $("sources-list").querySelectorAll("[data-delete-source]").forEach((b) => b.addEventListener("click", async () => {
    try { state.sources = await invoke("delete_source", { sourceId: b.dataset.deleteSource }); renderSources(); toast(`Deleted ${b.dataset.deleteSource}`, "success"); }
    catch (e) { toast(String(e), "error"); }
  }));
}

export function renderAll() {
  renderCollectionFilterOptions();
  document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
  $(`${state.view}-view`).classList.add("active");
  document.querySelectorAll(".nav-btn").forEach((b) => b.classList.toggle("active", b.dataset.view === state.view));
  if (state.view === "catalog") renderCatalog();
  if (state.view === "library") renderLibrary();
  if (state.view === "downloads") { renderDownloads(); refreshQueue(); }
  if (state.view === "sources") renderSources();
  if (state.view === "settings") renderSettings();
}

// Bridge for gamepad.js's HTML5 Select+Start chord detection.
window.onCouchChord = async () => {
  try { await invoke("focus_main_window"); } catch (_) {}
  openCouchModal();
};

// ---------- state loading ----------

export async function refreshCatalogs() {
  toast("Refreshing catalogs…");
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
    renderAll();
    const n = allGames().length;
    if (n > 0) toast(`Catalog refreshed: ${n} verified games`, "success");
  } catch (e) {
    pushBanner({ kind: "source-error", title: "Catalog refresh failed", body: String(e), remediation: "Check your connection, then retry." });
  }
}

export async function refreshInstalled() {
  // Install/uninstall changes disk footprint, so the summary cache is stale.
  libDiskCache.clear();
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
  // The quick filter ribbon only exists in the catalog: leaving it always drops
  // ribbon focus so card navigation resumes immediately.
  if (view !== "catalog") state.bpRibbonFocus = false;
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
function syncFavoritePills() {
  const on = !!state.filters.favoritesOnly;
  $("catalog-favorites-pill").classList.toggle("active", on);
  $("lib-favorites-only").checked = on;
}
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
    // Esc closes the Big Picture Quick Overlay first, then palettes/drawers.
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
    if (state.view === "settings" && typeof window.activateSettingsTab === "function") {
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
      if (next) window.activateSettingsTab(next, true);
    } else if (state.view === "catalog" || state.view === "library") {
      switch (e.key) {
        case "ArrowUp": kbMove(0, -1); break;
        case "ArrowDown": kbMove(0, 1); break;
        case "ArrowLeft": kbMove(-1, 0); break;
        case "ArrowRight": kbMove(1, 0); break;
        case "Home": kbJump(false); break;
        case "End": kbJump(true); break;
      }
    } else if (["downloads", "sources"].includes(state.view) && typeof window.gpStepView === "function") {
      // Hand off to the shared controller focus stepper so keyboard and gamepad
      // users move through the same control list.
      const dy = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1
        : e.key === "ArrowUp" || e.key === "ArrowLeft" ? -1 : 0;
      if (dy) window.gpStepView(dy);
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
  if (state.view === "downloads") renderDownloads();
});

// gamepad.js (a classic script) reaches app functions through `window.*`:
// ES-module top-level declarations are NOT global properties, so bridge every
// surface the controller layer drives explicitly.
Object.assign(window, {
  state, toast,
  applyBigPictureFocus, moveBpFocus, uiScrollBehavior, bpFocusedGame,
  toggleFavoriteGame, metaFor, refreshInstalled, renderAll,
  quickOverlayOpen, closeQuickOverlay, openQuickOverlay,
  closeDetail, toggleTrailerPlayback, closePalette,
  toggleBigPicture, cycleBpView, cycleBpFilter, detailsBpFocus, activateBpFocus,
  renderGlyphBar, openCouchModal, closeCouchModal,
  // Settings tab activation + roving-tabindex row stepper: gamepad.js drives
  // both ([LT]/[RT] tab cycling and Library D-pad row navigation).
  activateSettingsTab, kbMove,
});

(async function init() {
  // Late-bound orchestrator actions for the leaf modules (collections.js and
  // settings.js trigger full refreshes through these without circular imports).
  actions.refreshInstalled = refreshInstalled;
  actions.renderAll = renderAll;
  actions.closeDetail = closeDetail;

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
  refreshInstalled().then(() => renderAll()).catch((e) => toast(String(e), "error"));
  invoke("runner_capabilities").then((caps) => { state.runnerCaps = caps || []; }).catch(() => {});
  refreshQueue(); // non-blocking; keeps the header badge in sync after restarts
  refreshCatalogs(); // non-blocking; bundled seed renders offline, remote sources may fail gracefully
  // Auto-check updates on launch (Settings → General). Non-blocking and silent:
  // results surface through the normal update badges when the sweep lands.
  if (!state.settings || state.settings.auto_check_updates !== false) {
    invoke("check_updates").catch(() => {});
  }

  // Couch quick-return modal wiring: native Select+Start chord events arrive
  // from Rust (works even while a game is running and input is paused); the
  // HTML5 backend calls window.onCouchChord() directly. B/Start/Guide closes.
  $("couch-resume").addEventListener("click", closeCouchModal);
  $("couch-close-game").addEventListener("click", () => closeRunningGameNow());
  listen("boiler://couch-chord", () => {
    invoke("focus_main_window").catch(() => {});
    openCouchModal();
  });
})();
