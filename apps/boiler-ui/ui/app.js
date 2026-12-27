// OpenBoiler UI — vanilla JS over Tauri v2 IPC. All verification and
// install logic lives in boiler-core; this file only renders state.
//
// ES-module orchestrator: shared primitives live in core.js, the unified
// cover/trailer media stage in trailer.js, collections/favorites helpers in
// collections.js, and the Settings view in settings.js. This file keeps the
// catalog/library/downloads/sources rendering, drawers, Big Picture mode and
// all event wiring.
import {
  state, actions, $, escapeHtml, formatBytes, formatSpeed, jobIsDownloading,
  formatEta, uiScrollBehavior, toast, pushBanner, clearBanners,
  showOverlay, restoreOverlayFocus, fallbackCoverSvg, resolveCoverImage, cardArtwork,
} from "./core.js";
import {
  resolveTrailer, trailerBadge, mediaStageHtml, stopTrailerPlayback,
  toggleTrailerPlayback, wireTrailerControls,
} from "./trailer.js";
import {
  metaFor, formatPlaytimeShort, formatLastPlayed, formatPlaytime,
  loadCollections, inCollection, gameCollectionIds, createCollection,
  toggleGameInCollection, renderCollectionFilterOptions, syncCollectionSelects,
  collectionChipsFor, toggleFavoriteGame,
} from "./collections.js";
import {
  renderSettings, applyAppearance, saveSettingsForm, runPreflight,
  exportDiagnostics, openRunnerGuideModal, renderStorageReport,
  updateControllerStatus,
} from "./settings.js";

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

function allGames() {
  return state.snapshots.flatMap((snap) =>
    snap.games.map((g) => ({ ...g, source_id: g.source_id ?? snap.source.source_id }))
  );
}

// ---------- catalog playability & filters ----------

function hostTargetKey() {
  return state.snapshots[0]?.host_target || "";
}

// The artifact the in-app Install button would fetch for this game: the native
// host target, or a detected runner fallback (Wine/Proton on Linux, WSL2 on
// Windows) when the native target is missing/unverified.
function effectiveTarget(g) {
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
function externalUrlFor(g) {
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

function filteredGames() {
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
function catalogPillCounts() {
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

// ---------- Big Picture quick filter ribbon (10-foot, controller-first) ----------
// Large high-contrast pills mirroring the desktop playability filters so couch /
// handheld users never need a mouse or keyboard to narrow down games. Reachable
// with D-Pad Up from the top card row; [LT / RT] cycle through them directly.

const BP_FILTERS = [
  { key: "all", label: "All" },
  { key: "installed", label: "Installed" },
  { key: "favorites", label: "Favorites" },
  { key: "controller", label: "Controller Friendly" },
  { key: "oneclick", label: "1-Click Install" },
  { key: "trailer", label: "Has Trailer" },
];

// The ribbon's active pill derives from the shared catalog filter state, so the
// desktop pills / Library favorites checkbox and the ribbon never disagree.
function bpFilterKey() {
  const f = state.catalogFilter;
  if (state.filters.favoritesOnly) return "favorites";
  if (f.playability === "installed" || f.playability === "controller" || f.playability === "oneclick" || f.playability === "trailer") {
    return f.playability;
  }
  return "all";
}

function applyBpFilter(key) {
  state.filters.favoritesOnly = key === "favorites";
  state.catalogFilter.playability = key === "favorites" ? "all" : key;
  state.bpFocusIndex = 0;
  renderCatalog();
}

// [LT / RT] trigger cycling through the ribbon pills (wraps around).
function cycleBpFilter(dir) {
  const keys = BP_FILTERS.map((f) => f.key);
  const i = Math.max(0, keys.indexOf(bpFilterKey()));
  applyBpFilter(keys[(i + dir + keys.length) % keys.length]);
}

function renderBpFilterRibbon() {
  const ribbon = $("bp-filter-ribbon");
  if (!ribbon) return;
  // Ribbon lives only in Big Picture Mode's catalog view.
  if (!state.bigPicture || state.view !== "catalog") {
    ribbon.classList.add("hidden");
    ribbon.innerHTML = "";
    return;
  }
  const counts = catalogPillCounts();
  const activeKey = bpFilterKey();
  ribbon.innerHTML = BP_FILTERS.map((f, i) => {
    const count = f.key === "all" ? counts.all : counts[f.key] ?? 0;
    const cls = [
      "pill", "bp-filter-pill",
      activeKey === f.key ? "active" : "",
      state.bpRibbonFocus && state.bpRibbonIndex === i ? "bp-focus" : "",
    ].filter(Boolean).join(" ");
    return `<button type="button" class="${cls}" data-bp-filter="${f.key}">${escapeHtml(f.label)} (${count})</button>`;
  }).join("");
  ribbon.querySelectorAll("[data-bp-filter]").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.bpRibbonFocus = false;
      applyBpFilter(btn.dataset.bpFilter);
    }));
  ribbon.classList.remove("hidden");
}

function isInstalled(gameId) {
  return state.installed.some((r) => r.game_id === gameId);
}

// True when the game was adopted/imported into the local Library (launchable
// even without a digest-verified in-app install).
function isInLibrary(gameId) {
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
function isBundledSeedSource(sourceId) {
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
function primaryInstallButton(g) {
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
let catalogRenderToken = 0;
let catalogBatchRaf = 0;
let catalogObserver = null;
let catalogBatchGames = [];   // filtered list the current batches are appending from
let catalogBatchIndex = 0;    // next card index to append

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

function scheduleCatalogBatches(token) {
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

function renderCatalog() {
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

function passesFilters(gameId) {
  const meta = metaFor(gameId);
  const f = state.filters;
  if (meta.hidden && !f.showHidden) return false;
  if (f.favoritesOnly && !meta.favorite) return false;
  if (f.tag && !meta.tags.some((t) => t.toLowerCase() === f.tag.toLowerCase())) return false;
  if (f.collection && !inCollection(gameId, f.collection)) return false;
  return true;
}

function renderTagFilterOptions() {
  const sel = $("lib-tag-filter");
  if (!sel) return;
  const tags = [...new Set(state.rows.flatMap((r) => r.meta.tags || []))].sort();
  const current = sel.value;
  sel.innerHTML = '<option value="">All tags</option>' +
    tags.map((t) => `<option value="${escapeHtml(t)}">${escapeHtml(t)}</option>`).join("");
  if (tags.includes(current)) sel.value = current;
}

// Launch an installed game with the one-time Windows Firewall first-launch
// tip: shown once per catalog install (persisted via mark_first_launched so it
// never repeats), then the launch proceeds normally.
async function launchInstalledGame(gameId) {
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
function libraryActions(gameId, moreItems) {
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

function renderLibrarySummary(installedVisible, localRows) {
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

async function refreshLibraryDiskSummary(installedVisible) {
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

function renderLibrary() {
  const list = $("library-list");
  renderTagFilterOptions();
  const installedVisible = state.library.filter(({ record }) => passesFilters(record.game_id));
  const localRows = state.rows.filter((r) => r.entry_kind === "local" && passesFilters(r.game_id));
  $("library-empty").classList.toggle("hidden", installedVisible.length + localRows.length > 0);
  renderLibrarySummary(installedVisible, localRows);
  list.innerHTML = [
    ...installedVisible.map(({ record: r, health }) => {
      const meta = metaFor(r.game_id);
      // Trailer / controller badges mirror the catalog entry when it exists.
      const catGame = allGames().find((x) => x.id === r.game_id);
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
        <h3>${escapeHtml(r.game_id)} ${meta.favorite ? "&#9733;" : ""} <span class="pill green">v${escapeHtml(r.version)}</span></h3>
        <div class="lib-badges">
          ${health.healthy ? '<span class="pill green">&#x2713; integrity OK</span>' : '<span class="pill red">&#x26a0; repair needed</span>'}
          ${catGame && catGame.controller_support === "full" ? '<span class="pill green" title="Full controller support declared">&#x1F3AE; controller</span>' : ""}
          ${trailerBadge(catGame)}
        </div>
        <div class="meta">${playBits.length ? playBits.join(" · ") : "Not played yet"} · source: ${escapeHtml(r.source_id)} · disk: <span data-disk="${escapeHtml(r.game_id)}">measuring…</span></div>
        ${(health.issues || []).length ? `<div class="meta" style="color:var(--warn,#e0a030)">${health.issues.map(escapeHtml).join("<br/>")}</div>` : ""}
      </div>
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
  list.querySelectorAll("[data-uninstall]").forEach((b) => b.addEventListener("click", async () => {
    try { await invoke("uninstall_game", { gameId: b.dataset.uninstall }); toast(`Uninstalled ${b.dataset.uninstall}`, "success"); await refreshInstalled(); renderAll(); }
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
    try { await invoke("set_favorite", { gameId: id, favorite: !metaFor(id).favorite }); await refreshInstalled(); renderAll(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-hide]").forEach((b) => b.addEventListener("click", async () => {
    const id = b.dataset.hide;
    try { await invoke("set_hidden", { gameId: id, hidden: !metaFor(id).hidden }); await refreshInstalled(); renderAll(); }
    catch (e) { toast(String(e), "error"); }
  }));
  list.querySelectorAll("[data-configure]").forEach((b) => b.addEventListener("click", () => openConfigure(b.dataset.configure)));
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
    try { await invoke("remove_local_game", { gameId: b.dataset.removeLocal }); await refreshInstalled(); renderAll(); toast("Local entry removed", "success"); }
    catch (e) { toast(String(e), "error"); }
  }));
  applyRovingTabindex(); // one tabbable library row for arrow-key navigation
}

// ---------- Library row helpers (disk fill + "⋯ More" popover) ----------

// Fills each row's `disk:` placeholder from disk_usage (best-effort, cached in
// libDiskCache). A token guards against out-of-order async reports.
let libRowDiskToken = 0;
async function refreshLibraryRowDisk(list) {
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
function wireMoreMenus(scope) {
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

function closeAllMoreMenus() {
  document.querySelectorAll(".more-menu:not(.hidden)").forEach((m) => m.classList.add("hidden"));
  document.querySelectorAll('[data-more][aria-expanded="true"]').forEach((b) => b.setAttribute("aria-expanded", "false"));
}
document.addEventListener("click", () => closeAllMoreMenus());
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeAllMoreMenus(); });

// ---------- Downloads / Transfers view ----------

function jobStateBadge(job) {
  switch (job.state) {
    case "active": return '<span class="pill green">active</span>';
    case "queued": return '<span class="pill">queued</span>';
    case "paused": return '<span class="pill amber">paused</span>';
    case "done": return `<span class="pill green">&#x2713; done${job.digest_verified ? " · digest verified" : ""}</span>`;
    case "error": return '<span class="pill red">&#x26a0; error</span>';
    default: return '<span class="pill">cancelled</span>';
  }
}

function jobEtaSeconds(job) {
  if (!job.bytes_per_sec || job.bytes_per_sec <= 0 || !job.total_bytes) return null;
  const remaining = Math.max(0, job.total_bytes - job.done_bytes);
  return remaining / job.bytes_per_sec;
}

function renderDownloads() {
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

function updateQueueBadge() {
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
}

let queuePollTimer = null;

// Drop drawer entries whose job has left the active set (done/cancelled/paused
// confirmed by the backend), so the mini drawer never outlives its transfer.
function syncDrawerWithJobs() {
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
function refreshQueueUi() {
  updateQueueBadge();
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

async function refreshQueue() {
  try { state.jobs = await invoke("queue_list") || []; }
  catch { state.jobs = []; }
  syncDrawerWithJobs();
  refreshQueueUi();
}

// ---------- Sources view ----------

function renderSources() {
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

function renderAll() {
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

// ---------- detail drawer (catalog) ----------

function openDetail(gameId) {
  const g = allGames().find((x) => x.id === gameId);
  if (!g) return;
  state.selectedGame = g;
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

  // Bundled seed provenance (license/homepage/redistribution) when available.
  const prov = state.seedProvenance && state.seedProvenance.find((p) => p.id === g.id);
  const provRows = prov ? `
    <table class="detail-table">
      <tr><th>License</th><td>${escapeHtml(prov.license)}</td></tr>
      <tr><th>Homepage</th><td><a href="${escapeHtml(prov.homepage)}" target="_blank" rel="noreferrer">${escapeHtml(prov.homepage)}</a></td></tr>
      <tr><th>Source code</th><td><a href="${escapeHtml(prov.source_url)}" target="_blank" rel="noreferrer">${escapeHtml(prov.source_url)}</a></td></tr>
      <tr><th>Redistribution</th><td>${escapeHtml(prov.redistribution)}</td></tr>
    </table>` : "";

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

  $("detail-panel").innerHTML = `
    <span class="close-x" id="detail-close">&#x2715;</span>
    ${stageHtml}
    <div class="hero-title-row">
      <h2>${escapeHtml(g.title)}</h2>
      ${owned ? `<button class="btn secondary hero-fav" id="detail-favorite" title="${meta.favorite ? "Remove from favorites" : "Add to favorites"}">${meta.favorite ? "&#9733; Favorited" : "&#9734; Favorite"}</button>` : ""}
    </div>
    ${heroStats}
    <div class="meta" style="color:var(--muted)">v${escapeHtml(g.version)} · source badge: <span class="pill">${escapeHtml(g.source_id)}</span></div>
    <div style="margin:10px 0">${(g.tags || []).map((t) => `<span class="tag">${escapeHtml(t)}</span>`).join("")}</div>
    <div class="collections-row" id="detail-collections">
      <span class="meta collections-label">Collections:</span>
      ${state.collections.length
        ? state.collections.map((c) => `<label class="check-row collection-chip"><input type="checkbox" data-col-toggle="${escapeHtml(c.id)}"${gameCollectionIds(g.id).includes(c.id) ? " checked" : ""} /><span>${escapeHtml(c.name)}</span></label>`).join("")
        : '<span class="meta">none yet — create your first shelf below</span>'}
      <span class="collections-create">
        <input id="detail-new-collection" type="text" placeholder="New collection name…" maxlength="40" aria-label="New collection name" />
        <button class="btn secondary" id="detail-create-collection" type="button" title="Create a collection and add this game to it">+ Create</button>
      </span>
    </div>
    <div style="display:flex;gap:8px;margin-bottom:6px">
      ${g.signature_verified ? '<span class="pill green">&#x2713; Ed25519 signature verified</span>' : ""}
      ${isBundledSeedSource(g.source_id) ? '<span class="pill amber" title="Bundled offline seed catalog — provenance shown, no remote signature yet">seed · bundled</span>' : ""}
      <span class="pill" title="BLAKE3 digests enforced before extraction">BLAKE3 enforced</span>
    </div>
    ${provRows}
    <table class="detail-table">
      <tr><th>Target</th><th>Size</th><th>BLAKE3 digest</th></tr>
      ${targetRows}
    </table>
    <div style="margin-top:16px;display:flex;gap:8px;flex-wrap:wrap">
      ${isInstalled(g.id)
        ? '<button class="btn secondary" id="detail-launch">Launch</button>'
        : primaryInstallButton(g)}
      ${isInstalled(g.id) ? '<button class="btn secondary" id="detail-verify-repair" title="Check the installed executable still exists on disk; reinstall if it is missing or corrupt">&#128295; Verify / Repair Install</button>' : ""}
      <button class="btn secondary" id="detail-runner-guide">Runner Setup Guide</button>
      ${isInstalled(g.id) ? '<button class="btn secondary" id="detail-backup-saves" title="Zip this game\'s save files into .saves-backups under the games root">Backup Saves (.zip)</button><button class="btn secondary" id="detail-restore-saves" title="Restore the newest local save backup">Restore Saves…</button>' : ""}
    </div>`;

  showOverlay("detail-overlay");
  // Move DOM focus inside the sheet immediately so keyboard Tab and gamepad
  // D-pad navigation start within the modal instead of behind it.
  $("detail-panel").querySelector("button, input, select, textarea, a[href]")?.focus({ preventScroll: true });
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
      await refreshInstalled();
      openDetail(g.id); // re-render the sheet with the new star state
    } catch (err) { toast(`Favorite failed: ${err}`, "error"); }
  });
  const installBtn = $("detail-install");
  if (installBtn) installBtn.addEventListener("click", () => { closeDetail(); startInstall(g.id); });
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
      renderAll();
      openDetail(g.id); // re-render the sheet so chips reflect the new state
    }));
  const newColInput = $("detail-new-collection");
  const createFromSheet = () => {
    const col = createCollection(newColInput.value, g.id);
    if (col) openDetail(g.id);
  };
  $("detail-create-collection").addEventListener("click", createFromSheet);
  newColInput.addEventListener("keydown", (e) => {
    if (e.key === "Enter") { e.preventDefault(); createFromSheet(); }
  });
}

function closeDetail() {
  const overlay = $("detail-overlay");
  if (overlay.classList.contains("hidden")) return; // nothing open: no focus churn
  stopTrailerPlayback(); // audio must never keep playing behind the app
  overlay.classList.add("hidden");
  state.selectedGame = null;
  restoreOverlayFocus();
}

// "Verify / Repair Install": re-checks install health (record + executable on
// disk), reports concrete issues, and offers one-click reinstall when the game
// is still available in a catalog with verified digests.
async function runVerifyRepair(gameId) {
  let report;
  try {
    report = await invoke("verify_install_report", { gameId });
  } catch (e) { toast(String(e), "error"); return; }
  if (report.healthy) { toast(`${gameId}: integrity OK`, "success"); return; }
  const issues = (report.issues || []).join("; ") || "install record or executable is missing";
  const g = allGames().find((x) => x.id === gameId);
  const canRepair = !!g && !!effectiveTarget(g);
  if (canRepair && window.confirm(`${gameId} needs repair:\n${issues}\n\nReinstall now?`)) {
    closeDetail();
    startInstall(gameId);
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

function savePathsFor(gameId) {
  try {
    const map = JSON.parse(localStorage.getItem(SAVE_PATHS_KEY) || "{}");
    return Array.isArray(map[gameId]) ? map[gameId] : [];
  } catch (_) { return []; }
}

function setSavePathsFor(gameId, paths) {
  let map = {};
  try { map = JSON.parse(localStorage.getItem(SAVE_PATHS_KEY) || "{}"); } catch (_) {}
  const clean = (paths || []).map((p) => String(p).trim()).filter(Boolean);
  if (clean.length) map[gameId] = clean; else delete map[gameId];
  localStorage.setItem(SAVE_PATHS_KEY, JSON.stringify(map));
}

async function backupSavesNow(gameId) {
  try {
    const info = await invoke("backup_game_saves", { gameId, extraPaths: savePathsFor(gameId) });
    toast(`Save backup created: ${info.file_count} file(s), ${formatBytes(info.total_bytes)} → ${info.zip_path}`, "success");
  } catch (e) { toast(String(e), "error"); }
}

async function restoreSavesNow(gameId) {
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

// ---------- couch quick-return modal (Select + Start chord) ----------

function openCouchModal() {
  const s = state.settings || {};
  if (s.couch_chord_enabled === false) return; // user disabled the chord
  const overlay = $("couch-overlay");
  if (!overlay || !overlay.classList.contains("hidden")) return; // already open
  showOverlay("couch-overlay");
}

function closeCouchModal() {
  const overlay = $("couch-overlay");
  if (overlay && !overlay.classList.contains("hidden")) {
    overlay.classList.add("hidden");
    restoreOverlayFocus();
  }
}

async function closeRunningGameNow() {
  try {
    const killed = await invoke("close_running_games");
    toast(killed ? `Closed ${killed} running game process(es)` : "No running games found", killed ? "success" : "error");
  } catch (e) { toast(String(e), "error"); }
  closeCouchModal();
}

// Bridge for gamepad.js's HTML5 Select+Start chord detection.
window.onCouchChord = async () => {
  try { await invoke("focus_main_window"); } catch (_) {}
  openCouchModal();
};

// ---------- configure drawer (installed + local games) ----------

async function openConfigure(gameId) {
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

    await refreshInstalled();
    renderAll();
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
    try { await invoke("add_play_seconds", { gameId, seconds: 900 }); await refreshInstalled(); openConfigure(gameId); }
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

// ---------- install + live progress drawer ----------

async function startInstall(gameId) {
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
  state.queue.set(gameId, { bytesDone: 0, bytesTotal: null, phase: "downloading" });
  state.queueDismissed = false; // new activity re-opens the drawer
  renderQueue();
  refreshQueueUi(); // show the pending row in Downloads / Transfers right away
  toast(`Download queued: ${g.title}`);
  try {
    // Runner-fallback installs (e.g. a verified Windows build on Linux via
    // Wine/Proton) pass the fallback target key explicitly; native installs
    // leave it null so the backend resolves the host target itself.
    await invoke("install_game", { sourceId: g.source_id, gameId, target: eff.viaRunner ? eff.key : null });
    toast(`${gameId} installed and verified`, "success");
    setTimeout(() => { state.queue.delete(gameId); renderQueue(); }, 1500);
    await refreshInstalled();
    refreshQueue();
    renderAll();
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

function renderQueue() {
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
}

// ---------- command palette ----------

let paletteIndex = 0;
let paletteItems = [];

function paletteCommands() {
  return [
    { label: "Go to Catalog", kind: "view", run: () => switchView("catalog") },
    { label: "Go to Library", kind: "view", run: () => switchView("library") },
    { label: "Go to Downloads / Transfers", kind: "view", run: () => switchView("downloads") },
    { label: "Go to Sources", kind: "view", run: () => switchView("sources") },
    { label: "Go to Settings", kind: "view", run: () => switchView("settings") },
    { label: "Refresh catalogs", kind: "action", run: refreshCatalogs },
    { label: state.mode === "shelf" ? "Switch to dense list view" : "Switch to shelf view", kind: "action", run: toggleMode },
  ];
}

function openPalette() {
  showOverlay("palette-overlay");
  const input = $("palette-input");
  input.value = "";
  paletteIndex = 0;
  renderPalette("");
  input.focus();
}

function closePalette() {
  const overlay = $("palette-overlay");
  if (overlay.classList.contains("hidden")) return; // nothing open: no focus churn
  overlay.classList.add("hidden");
  restoreOverlayFocus();
}

function renderPalette(query) {
  const q = query.trim().toLowerCase();
  const cmds = paletteCommands().filter((c) => !q || c.label.toLowerCase().includes(q));
  const games = filteredGames().slice(0, 12).map((g) => ({
    label: `${g.title} (v${g.version})`, kind: "game", run: () => { switchView("catalog"); openDetail(g.id); },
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

function runPaletteItem(i) {
  const item = paletteItems[i];
  if (!item) return;
  closePalette();
  item.run();
}

// ---------- state loading ----------

async function refreshCatalogs() {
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

async function refreshInstalled() {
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

function switchView(view) {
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

function toggleMode() {
  state.mode = state.mode === "shelf" ? "dense" : "shelf";
  $("view-shelf").classList.toggle("active", state.mode === "shelf");
  $("view-dense").classList.toggle("active", state.mode !== "shelf");
  renderAll();
}

// ---------- Big Picture / couch mode (F11 · topbar button · --big-picture) ----------
// Steam-style 10-foot layout for handhelds and living-room PCs: oversized
// typography, a 16:9 hero banner for the focused game, a high-contrast focus
// ring on the active card, a persistent controller glyph bar, and a Quick
// Overlay (Start / Guide or Esc) with resume / exit / view-switch / quit.

// Full Big Picture view-switcher bar (top pill row). All five tabs belong to
// the [LB] / [RB] controller cycle — Sources and Settings used to be click-only,
// which made the shoulder buttons skip them entirely.
const BP_VIEWS_BAR = [
  { key: "catalog", label: "Catalog" },
  { key: "library", label: "Library" },
  { key: "downloads", label: "Downloads" },
  { key: "sources", label: "Sources" },
  { key: "settings", label: "Settings" },
];

// The LB/RB cycle order, derived from the pill bar so controller cycling and
// the visible switcher can never drift apart.
const BP_VIEWS = BP_VIEWS_BAR.map((v) => v.key);

function bpFocusedGame() {
  return catalogBatchGames[state.bpFocusIndex] || null;
}

// High-contrast focus ring on the active card + hero banner refresh. Called
// after every catalog render and whenever controller/keyboard focus moves.
function applyBigPictureFocus() {
  const grid = $("catalog-grid");
  if (!grid) return;
  const cards = [...grid.querySelectorAll("[data-game]")];
  // The glowing focus ring shows in Big Picture Mode always, and in normal
  // desktop mode as soon as a controller is detected so D-Pad navigation is
  // visibly tracked on the grid. While the quick filter ribbon holds focus the
  // card ring steps aside so exactly one surface is ever highlighted.
  const showRing = (state.bigPicture || state.gamepadActive) && !state.bpRibbonFocus;
  cards.forEach((el, i) => el.classList.toggle("bp-focus", showRing && i === state.bpFocusIndex));
  const focused = cards[state.bpFocusIndex];
  if (focused && showRing) {
    // Top-row guard: walking horizontally across the first row (index < cols)
    // must NEVER scrollIntoView — that jolts the hero banner off-screen on every
    // card step. Instead take DOM focus without scrolling and keep the catalog
    // container locked at scrollTop = 0 so rows 1→2→3→4 stay rock-steady.
    if (state.bpFocusIndex < catalogColsPerRow(cards)) {
      try { focused.focus({ preventScroll: true }); } catch (_) { /* detached */ }
      scrollCatalogToTop();
    } else {
      focused.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() });
    }
    // Nearing the bottom of the rendered list: pull the next batch in early so
    // controller navigation never hits an unrendered gap.
    if (catalogBatchIndex < catalogBatchGames.length && state.bpFocusIndex >= cards.length - 4) {
      scheduleCatalogBatches(catalogRenderToken);
    }
  }
  renderBpFilterRibbon();
  if (state.bpRibbonFocus) {
    const pill = $("bp-filter-ribbon")?.querySelectorAll("[data-bp-filter]")[state.bpRibbonIndex];
    if (pill) pill.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() });
  }
  renderBigPictureHero();
}

// Pinned widescreen hero stage for the currently selected (focused) game. Uses
// the SAME cover resolution as the grid cards (`resolveCoverImage`: bundled
// covers/<id>.png first, remote https URL second). Layout: crisp uncropped 16:9
// cover card on the left + info/action column on the right, floating over a
// low-opacity blurred ambient glow of the same art behind a dark glass gradient
// (theme-matched), so text stays fully legible on every game's artwork.
function renderBigPictureHero() {
  const hero = $("bp-hero");
  if (!hero) return;
  const g = state.bigPicture ? bpFocusedGame() : null;
  if (!g) { hero.classList.add("hidden"); hero.innerHTML = ""; return; }
  const coverSrc = resolveCoverImage(g);
  // Ambient backdrop: heavily blurred, low-opacity copy of the cover art behind
  // the glass gradient (removes itself on load error). The left column always
  // shows a crisp 16:9 card — real cover PNG when available, deterministic SVG
  // fallback otherwise.
  const backdrop = coverSrc
    ? `<img class="bp-hero-backdrop" src="${coverSrc}" alt="" aria-hidden="true" loading="eager" decoding="async" onerror="this.remove()" />`
    : "";
  const coverCard = `<div class="bp-hero-cover">${
    coverSrc
      ? `<img class="bp-hero-art" src="${coverSrc}" alt="" loading="eager" decoding="async" onerror="this.remove()" />`
      : fallbackCoverSvg(g)
  }</div>`;
  const launchable = isInstalled(g.id) || isInLibrary(g.id);
  // Concise 1-2 line tagline: first tags joined into a readable summary line
  // (games rarely ship a prose description in the manifest schema).
  const tagline = (g.tags || []).length
    ? escapeHtml((g.tags || []).slice(0, 4).join(" · "))
    : "";
  // Subtle ▶ Watch Trailer pill: only when this game has a playable trailer.
  const watchTrailerPill = resolveTrailer(g)
    ? '<button type="button" class="bp-hero-watch" data-bp-hero="trailer">&#9654; Watch Trailer</button>'
    : "";
  // License pill from the owning source's provenance metadata (optional field).
  const src = state.sources.find((s) => s.source_id === g.source_id);
  const licensePill = src && src.license ? `<span class="pill" title="License declared by the feed">&#x2696; ${escapeHtml(src.license)}</span>` : "";
  // Controller-support pill: full / partial / none metadata from the manifest.
  const controllerPill = g.controller_support === "full"
    ? '<span class="pill green" title="Full controller support declared">&#x1F3AE; controller friendly</span>'
    : g.controller_support === "partial"
      ? '<span class="pill amber" title="Playable with a controller; some menus may need keyboard/mouse">&#x1F3AE; partial controller</span>'
      : "";
  // Playtime / status badge: installed state plus recorded play history.
  const meta = metaFor(g.id);
  const playtime = formatPlaytimeShort(meta.play_seconds);
  const statusPill = isInstalled(g.id)
    ? '<span class="pill green" title="Installed and ready to play">&#x2713; installed</span>'
    : isInLibrary(g.id)
      ? '<span class="pill green" title="In your local library">&#x2713; in library</span>'
      : '<span class="pill" title="Not installed yet">not installed</span>';
  const playPill = playtime
    ? `<span class="pill amber" title="Recorded playtime">&#x23F1; ${escapeHtml(playtime)}</span>`
    : "";
  // Fluent swap: re-animate the hero card only when the focused game actually
  // changes (not on unrelated re-renders), so D-Pad steps feel GPU-smooth.
  const swapped = state.lastBpHeroId !== g.id;
  state.lastBpHeroId = g.id;
  hero.innerHTML = `
    <div class="bp-hero-inner${swapped ? " bp-swap-in" : ""}">
      ${backdrop}
      <div class="bp-hero-glass" aria-hidden="true"></div>
      <div class="bp-hero-layout">
        ${coverCard}
        <div class="bp-hero-info">
          <h1>${escapeHtml(g.title)}</h1>
          ${tagline ? `<p class="bp-hero-tagline">${tagline}</p>` : ""}
          <div class="bp-hero-pills">
            <span class="pill" title="Catalog version">v${escapeHtml(g.version)}</span>
            <span class="pill" title="Feed source">${escapeHtml(g.source_id)}</span>
            ${licensePill}${controllerPill}${statusPill}${playPill}
          </div>
          <div class="bp-hero-actions">
            <button type="button" class="btn bp-hero-btn" data-bp-hero="activate"><b class="glyph-key glyph-a">[A]</b> ${launchable ? "Play" : "Install"}</button>
            <button type="button" class="btn secondary bp-hero-btn" data-bp-hero="favorite"><b class="glyph-key glyph-x">[X]</b> ${meta.favorite ? "Unfavorite" : "Favorite"}</button>
            <button type="button" class="btn secondary bp-hero-btn" data-bp-hero="details"><b class="glyph-key glyph-y">[Y]</b> Details</button>
            ${watchTrailerPill}
          </div>
        </div>
      </div>
    </div>`;
  hero.querySelectorAll("[data-bp-hero]").forEach((btn) => btn.addEventListener("click", () => {
    if (btn.dataset.bpHero === "activate") activateBpFocus();
    else if (btn.dataset.bpHero === "favorite") toggleFavoriteGame(g.id);
    // ▶ Watch Trailer opens the Game Detail sheet where playback lives.
    else detailsBpFocus();
  }));
  hero.classList.remove("hidden");
}

// Persistent bottom controller glyph bar. Glyphs adapt to the connected pad
// vendor (see gamepad.js `window.OGLGamepad.vendorGlyphs`); falls back to the
// generic Xbox-style layout when no pad is connected yet.
function renderGlyphBar() {
  const bar = $("bp-glyphbar");
  if (!bar) return;
  let glyphs = null;
  try { glyphs = window.OGLGamepad && window.OGLGamepad.vendorGlyphs(); } catch (_) { /* gamepad.js not loaded */ }
  const g = glyphs || { a: "A", b: "B", x: "X", y: "Y", vendor: "" };
  bar.innerHTML = `
    <span class="glyph"><b class="glyph-key glyph-a">[${escapeHtml(g.a)}]</b> Play / Install</span>
    <span class="glyph"><b class="glyph-key glyph-b">[${escapeHtml(g.b)}]</b> Back</span>
    <span class="glyph"><b class="glyph-key glyph-y">[${escapeHtml(g.y)}]</b> Details</span>
    <span class="glyph"><b class="glyph-key">[LB / RB]</b> Switch View</span>
    <span class="glyph"><b class="glyph-key">[LT / RT]</b> Filter Games</span>
    <span class="glyph"><b class="glyph-key">[Select / Guide]</b> Toggle Big Picture</span>
    <span class="glyph"><b class="glyph-key">[Start]</b> Menu</span>
    ${g.vendor ? `<span class="glyph vendor" title="${escapeHtml(g.vendor)}">${escapeHtml(g.vendor)}</span>` : ""}`;
}

async function setBigPicture(on, syncNative = true) {
  const entering = on && !state.bigPicture;
  state.bigPicture = on;
  // The 10-foot CSS hooks key off `.big-picture` on the app root (#app) and
  // also mirror it on <body> so either selector matches.
  document.body.classList.toggle("big-picture", on);
  const appEl = $("app");
  if (appEl) appEl.classList.toggle("big-picture", on);
  $("bigpicture-btn").classList.toggle("active", on);
  // Never leave lingering keyboard/spatial focus on the toggle button: a stale
  // focus ring there lets an arrow key or focus shift re-trigger Big Picture.
  $("bigpicture-btn")?.blur();
  $("bp-glyphbar").classList.toggle("hidden", !on);
  syncBpViewSwitcher(); // show/hide + position the [LB / RB] view-switch tracker
  if (on) renderGlyphBar();
  if (syncNative) {
    try { await invoke("set_big_picture", { enabled: on }); } catch (_) { /* dev/headless */ }
  }
  closeQuickOverlay();
  // Fresh Big Picture session: park the focus ring on the first visible card so
  // D-Pad / stick input moves visibly from the very first press. Leaving BP mode
  // also drops any ribbon focus so desktop navigation starts clean.
  // Reset both focus trackers so the ring and roving tabindex start on card zero.
  if (entering) { state.bpFocusIndex = 0; kbFocusIndex = 0; state.bpRibbonFocus = false; state.bpRibbonIndex = 0; }
  if (!on) state.bpRibbonFocus = false;
  // Re-render so the catalog switches between the forced Big Picture shelf grid
  // and the user's preserved desktop grid/list preference (see effectiveMode).
  if (state.view !== "catalog") switchView("catalog"); else renderCatalog();
}

function toggleBigPicture() { setBigPicture(!state.bigPicture); }

// ---------- Big Picture Quick Overlay (Start / Guide or Esc) ----------

function openQuickOverlay() {
  $("bp-overlay").classList.remove("hidden");
}

function closeQuickOverlay() {
  const ov = $("bp-overlay");
  if (ov) ov.classList.add("hidden");
}

function quickOverlayOpen() {
  const ov = $("bp-overlay");
  return !!ov && !ov.classList.contains("hidden");
}

async function runBpAction(action) {
  closeQuickOverlay();
  switch (action) {
    case "resume": break; // dismissing the overlay is the resume
    case "exit-big-picture": await setBigPicture(false); break;
    case "view-catalog": switchView("catalog"); break;
    case "view-library": switchView("library"); break;
    case "view-downloads": switchView("downloads"); break;
    case "quit":
      try { await invoke("quit_app"); } catch (_) { /* dev/headless */ }
      break;
  }
}

// Cycle through all five Big Picture tabs one at a time with [LB] / [RB],
// wrapping cleanly at both ends (Catalog <-> Settings).
function cycleBpView(dir) {
  const i = BP_VIEWS.indexOf(state.view);
  const next = BP_VIEWS[(Math.max(0, i) + dir + BP_VIEWS.length) % BP_VIEWS.length];
  switchView(next);
  // Land gamepad/keyboard focus on the first interactive card/control of the
  // newly selected view so D-Pad / arrow input moves visibly right away.
  focusBpViewStart();
  // Crisp transient HUD pop on the view-switcher pill bar so controller users
  // get instant visual confirmation of which view LB/RB just landed on.
  if (state.bigPicture) bpSwitcherHudPop(dir);
}

// Park focus on the first interactive element of the current view after an
// [LB] / [RB] tab switch: the catalog resets its controller focus ring onto
// card zero, while Library / Downloads / Sources / Settings take real DOM
// focus on their first button or row (roving tabindex stays in sync).
function focusBpViewStart() {
  if (state.view === "catalog") {
    state.bpFocusIndex = 0;
    kbFocusIndex = 0;
    applyRovingTabindex();
    applyBigPictureFocus();
    scrollCatalogToTop();
    return;
  }
  const cards = kbNavCards(state.view);
  if (cards.length) {
    kbFocusIndex = 0;
    applyRovingTabindex();
    try { cards[0].focus({ preventScroll: true }); } catch (_) { /* detached */ }
    return;
  }
  const viewEl = $(`${state.view}-view`);
  if (!viewEl) return;
  const first = viewEl.querySelector("button:not([disabled]), [tabindex='0'], a[href]");
  if (first) { try { first.focus({ preventScroll: true }); } catch (_) { /* detached */ } }
}

// ---------- Big Picture [LB / RB] view-switch tracker ----------
// Steam-style pill bar at the top of Big Picture Mode: [LB] · Catalog ·
// Library · Downloads · Settings · [RB] with an animated sliding active
// highlight. Rendered once; `updateBpViewSwitcher` only moves the highlight
// and toggles active classes so the slide transition stays GPU-composited.

function renderBpViewSwitcher() {
  const bar = $("bp-view-switcher");
  if (!bar) return;
  if (bar.dataset.wired === "1") { updateBpViewSwitcher(); return; }
  bar.dataset.wired = "1";
  bar.innerHTML = `
    <span class="bpv-shoulder" aria-hidden="true">[LB]</span>
    <span class="bpv-track">
      ${BP_VIEWS_BAR.map((v) => `<button type="button" class="bpv-pill" data-bp-view="${v.key}">${escapeHtml(v.label)}</button>`).join("")}
      <span class="bpv-highlight" aria-hidden="true"></span>
    </span>
    <span class="bpv-shoulder" aria-hidden="true">[RB]</span>`;
  bar.querySelectorAll("[data-bp-view]").forEach((btn) =>
    btn.addEventListener("click", () => {
      switchView(btn.dataset.bpView);
      if (state.bigPicture) bpSwitcherHudPop(0);
    }));
  updateBpViewSwitcher();
}

// Moves the sliding highlight under the active view pill and refreshes the
// active classes. Views outside the LB/RB cycle (Sources / Settings) still get
// a highlight so couch users always know where they are.
function updateBpViewSwitcher() {
  const bar = $("bp-view-switcher");
  if (!bar || bar.dataset.wired !== "1") return;
  const pills = [...bar.querySelectorAll("[data-bp-view]")];
  const activeIdx = Math.max(0, pills.findIndex((b) => b.dataset.bpView === state.view));
  pills.forEach((b, i) => {
    b.classList.toggle("active", i === activeIdx);
    b.setAttribute("aria-pressed", i === activeIdx ? "true" : "false");
  });
  const track = bar.querySelector(".bpv-track");
  const highlight = bar.querySelector(".bpv-highlight");
  const pill = pills[activeIdx];
  if (!track || !highlight || !pill) return;
  // Position the highlight from live layout so it slides (CSS transition) to
  // wherever the active pill sits, at any viewport width.
  highlight.style.width = `${pill.offsetWidth}px`;
  highlight.style.transform = `translateX(${pill.offsetLeft - track.clientLeft}px)`;
}

// Transient HUD pop: a quick scale/glow pulse on the whole bar when LB/RB (or
// a click) switches views, giving couch users crisp orientation feedback.
function bpSwitcherHudPop(dir) {
  const bar = $("bp-view-switcher");
  if (!bar || !state.bigPicture) return;
  bar.classList.remove("hud-pop-left", "hud-pop-right");
  void bar.offsetWidth; // restart the animation even on rapid repeats
  bar.classList.add(dir < 0 ? "hud-pop-left" : "hud-pop-right");
}

// Show/hide the tracker with Big Picture Mode and keep it in sync on every
// view change (controller cycle, sidebar clicks, palette jumps).
function syncBpViewSwitcher() {
  const bar = $("bp-view-switcher");
  if (!bar) return;
  bar.classList.toggle("hidden", !state.bigPicture);
  // renderBpViewSwitcher is idempotent: wires the bar once, then just moves
  // the sliding highlight to the active pill.
  if (state.bigPicture) renderBpViewSwitcher();
}

// Keyboard/controller focus movement inside the catalog grid (2D spatial nav).
// Works in BOTH normal desktop mode and Big Picture Mode: any detected
// controller can drive card navigation without entering Big Picture first.
// In Big Picture Mode, Up from the top card row moves focus onto the quick
// filter ribbon; Left/Right then walk the pills and Down drops back to cards.
function moveBpFocus(dx, dy) {
  if (state.view !== "catalog") return;

  // --- Quick filter ribbon holds focus: horizontal pill walking + drop down.
  if (state.bpRibbonFocus) {
    const count = BP_FILTERS.length;
    if (dy > 0 || (dx === 0 && dy === 0)) {
      state.bpRibbonFocus = false;
      state.bpFocusIndex = 0;
      applyBigPictureFocus();
      return;
    }
    if (dy < 0) return; // already at the top of the UI
    state.bpRibbonIndex = (state.bpRibbonIndex + dx + count) % count;
    applyBigPictureFocus();
    return;
  }

  const grid = $("catalog-grid");
  const cards = [...grid.querySelectorAll("[data-game]")];
  if (!cards.length) return;
  // Estimate columns from the rendered layout so up/down moves a real row.
  const firstTop = cards[0].offsetTop;
  let cols = 1;
  for (let i = 1; i < cards.length; i++) {
    if (cards[i].offsetTop > firstTop) break;
    cols++;
  }
  let next = state.bpFocusIndex + dx + dy * cols;
  next = Math.max(0, Math.min(next, catalogBatchGames.length - 1));
  // Landing back on the top row (index < columns): scroll the main container
  // cleanly to the very top so the Big Picture hero banner / filter ribbon comes
  // fully back into view instead of stopping short. Also fires when Up is
  // pressed while already parked on the top row.
  const reachedTopRow = next < cols;
  if (next === state.bpFocusIndex && (dx || dy)) {
    // Big Picture: another Up press from the top row climbs onto the quick
    // filter ribbon so couch users can reach it without a mouse.
    if (reachedTopRow) {
      if (state.bigPicture) enterBpRibbon();
      else scrollCatalogToTop();
    }
    return;
  }
  state.bpFocusIndex = next;
  applyBigPictureFocus();
  if (reachedTopRow) scrollCatalogToTop();
}

// Move focus from the top card row onto the Big Picture quick filter ribbon.
function enterBpRibbon() {
  state.bpRibbonFocus = true;
  // Park the ring on the currently active pill so it never lands on a random one.
  const keys = BP_FILTERS.map((f) => f.key);
  const i = keys.indexOf(bpFilterKey());
  state.bpRibbonIndex = Math.max(0, i);
  applyBigPictureFocus();
  scrollCatalogToTop();
}

// Scroll the catalog view container to the absolute top. Used when controller
// focus returns to the first row of cards or climbs onto the filter ribbon.
function scrollCatalogToTop() {
  const scrollEl = $("catalog-view");
  if (scrollEl) scrollEl.scrollTo({ top: 0, behavior: uiScrollBehavior() });
}

// Activate the focused card: installed → launch, in-library → launch,
// otherwise the primary install/adopt action. Works in both normal desktop
// mode and Big Picture Mode ([A] on any detected controller).
function activateBpFocus() {
  const g = bpFocusedGame();
  if (!g) return;
  if (isInstalled(g.id)) { launchInstalledGame(g.id); return; }
  if (isInLibrary(g.id)) { launchInstalledGame(g.id); return; }
  const btn = $("catalog-grid").querySelector(`[data-game="${CSS.escape(g.id)}"] [data-install], [data-game="${CSS.escape(g.id)}"] [data-adopt]`);
  if (btn) { btn.click(); return; }
  openDetail(g.id);
}

// Y / triangle: details for the focused game.
function detailsBpFocus() {
  const g = bpFocusedGame();
  if (g) openDetail(g.id);
}

// ---------- keyboard arrow navigation & roving tabindex ----------
// Arrow keys drive the Catalog grid and Library list with real DOM focus and a
// roving tabindex (exactly one card/row is tabbable at a time), so keyboard,
// screen-reader and controller users all track the same focused item. Enter
// activates; Home / End jump to the first / last item.

let kbFocusIndex = 0; // roving-tabindex position within the current view's grid

function kbNavCards(view) {
  if (view === "catalog") return [...$("catalog-grid").querySelectorAll("[data-game]")];
  if (view === "library") return [...$("library-list").querySelectorAll("[data-librow]")];
  return [];
}

// Columns per rendered row: number of cards sharing the first card's offsetTop.
// Every focus-scroll path uses this so the top-row guard stays consistent —
// walking horizontally across row zero must NEVER trigger vertical auto-scroll
// (the glyph-bar `scroll-margin-bottom` makes block:"nearest" yank a top-row
// card up by ~100px, which is the "page scrolls down on some cards" jolt).
function catalogColsPerRow(cards) {
  if (!cards.length) return 1;
  const firstTop = cards[0].offsetTop;
  let cols = 1;
  for (let i = 1; i < cards.length; i++) {
    if (cards[i].offsetTop > firstTop) break;
    cols++;
  }
  return cols;
}

// Exactly one card/row keeps tabindex="0" (the roving stop); the rest are -1.
function applyRovingTabindex() {
  const cards = kbNavCards(state.view);
  if (!cards.length) { kbFocusIndex = 0; return; }
  if (kbFocusIndex >= cards.length) kbFocusIndex = cards.length - 1;
  cards.forEach((c, i) => c.setAttribute("tabindex", i === kbFocusIndex ? "0" : "-1"));
}

function kbMove(dx, dy) {
  const cards = kbNavCards(state.view);
  if (!cards.length) return;
  // Estimate columns from the rendered layout so Up/Down move a real row.
  const cols = state.view === "catalog" ? catalogColsPerRow(cards) : 1;
  let next = kbFocusIndex + dx + dy * cols;
  next = Math.max(0, Math.min(next, cards.length - 1));
  kbFocusIndex = next;
  applyRovingTabindex();
  const el = cards[next];
  try { el.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  // Top-row guard (catalog): never vertically auto-scroll a first-row card —
  // the glyph-bar scroll-margin would yank it up; focus stays rock-steady.
  if (!(state.view === "catalog" && next < cols)) {
    el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() });
  }
  // Keep the controller focus ring in sync when navigating the catalog.
  if (state.view === "catalog") {
    state.bpFocusIndex = next;
    applyBigPictureFocus();
  }
}

function kbJump(toEnd) {
  const cards = kbNavCards(state.view);
  if (!cards.length) return;
  kbFocusIndex = toEnd ? cards.length - 1 : 0;
  applyRovingTabindex();
  const el = cards[kbFocusIndex];
  try { el.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  // Top-row guard (catalog): Home lands on row zero, which must stay pinned.
  if (!(state.view === "catalog" && kbFocusIndex < catalogColsPerRow(cards))) {
    el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() });
  }
  if (state.view === "catalog") {
    state.bpFocusIndex = kbFocusIndex;
    applyBigPictureFocus();
  }
}

// Enter on a focused card/row: catalog opens the detail sheet, library launches.
function kbActivate() {
  const cards = kbNavCards(state.view);
  const el = cards[kbFocusIndex];
  if (!el) return;
  const id = el.dataset.game || el.dataset.librow;
  if (!id) return;
  if (state.view === "catalog") { openDetail(id); return; }
  const launchBtn = el.querySelector("[data-launch]");
  if (launchBtn) launchBtn.click();
}

// True while a modal overlay owns the keyboard (focus trap takes over). The
// list covers EVERY overlay in top-to-bottom z-order so no surface can leak
// focus or arrow keys back to the page behind it.
function anyOverlayOpen() {
  return ["couch-overlay", "bp-overlay", "palette-overlay", "detail-overlay"].some((id) => {
    const ov = $(id);
    return !!ov && !ov.classList.contains("hidden");
  });
}

// Focus trap: Tab cycles within the topmost open overlay instead of escaping to
// the page behind it. Returns true when the event was consumed.
function trapTabInOverlay(e) {
  const ids = ["couch-overlay", "bp-overlay", "palette-overlay", "detail-overlay"]; // topmost first
  const ovId = ids.find((id) => {
    const ov = $(id);
    return !!ov && !ov.classList.contains("hidden");
  });
  if (!ovId) return false;
  const ov = $(ovId);
  const focusables = [...ov.querySelectorAll(
    'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])'
  )].filter((el) => el.offsetParent !== null || el === document.activeElement);
  if (!focusables.length) return true; // swallow Tab inside an empty overlay
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  const active = document.activeElement;
  if (e.shiftKey && (active === first || !ov.contains(active))) {
    e.preventDefault();
    last.focus();
    return true;
  }
  if (!e.shiftKey && (active === last || !ov.contains(active))) {
    e.preventDefault();
    first.focus();
    return true;
  }
  return false;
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
$("bp-overlay").addEventListener("click", (e) => { if (e.target.id === "bp-overlay") closeQuickOverlay(); });
$("refresh-btn").addEventListener("click", refreshCatalogs);
$("search").addEventListener("input", (e) => { state.query = e.target.value; renderCatalog(); });
$("queue-pill").addEventListener("click", () => switchView("downloads"));
$("queue-clear-btn").addEventListener("click", async () => {
  try { state.jobs = await invoke("queue_clear") || []; renderDownloads(); updateQueueBadge(); }
  catch (e) { toast(String(e), "error"); }
});

$("source-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  // Third-party feed trust gate: show the warning and require explicit confirmation.
  let warning = "Third-party feeds are UNTRUSTED until verified.";
  try { warning = await invoke("third_party_feed_warning"); } catch (_) { /* keep default */ }
  if (!window.confirm(warning + "\n\nAdd this untrusted source anyway?")) return;
  const extra = $("src-extra-keys").value.split(",").map((s) => s.trim()).filter(Boolean);
  try {
    state.sources = await invoke("upsert_source", { source: {
      sourceId: $("src-id").value.trim(),
      name: $("src-name").value.trim(),
      manifestUrl: $("src-url").value.trim(),
      pubkeyEd25519: $("src-pubkey").value.trim(),
      extraPubkeyEd25519: extra,
    } });
    e.target.reset();
    $("src-preview-result").hidden = true;
    renderSources();
    toast("Source saved", "success");
  } catch (err) { toast(String(err), "error"); }
});

// Paste a boiler://add-source invite link or JSON/key-value snippet. This only
// pre-fills the form fields — saving still requires review + trust confirmation.
$("src-invite-btn").addEventListener("click", async () => {
  const status = $("src-invite-status");
  const input = $("src-invite").value.trim();
  if (!input) { status.textContent = "Paste a boiler://add-source link or snippet first."; return; }
  try {
    const invite = await invoke("parse_feed_invite_command", { input });
    if (invite.source_id) $("src-id").value = invite.source_id;
    if (invite.name) $("src-name").value = invite.name;
    $("src-url").value = invite.manifest_url || "";
    $("src-pubkey").value = invite.pubkey_ed25519 || "";
    status.textContent = "Fields filled — review them, then use Test & Preview before saving.";
  } catch (err) {
    status.textContent = String(err);
  }
});

// Preflight check: fetch + Ed25519-verify the manifest without saving anything.
$("src-preview-btn").addEventListener("click", async () => {
  const status = $("src-preview-status");
  const out = $("src-preview-result");
  const url = $("src-url").value.trim();
  const key = $("src-pubkey").value.trim();
  if (!url || !key) { status.textContent = "Enter the manifest URL and public key first."; return; }
  status.textContent = "Testing…";
  out.hidden = true;
  try {
    const p = await invoke("preview_feed", { manifestUrl: url, pubkeyEd25519: key });
    const lines = [
      `\u2713 Signature verified (Ed25519)`,
      `Feed: ${p.name || "(unnamed)"}${p.source_id ? `  [id: ${p.source_id}]` : ""}`,
      `Games: ${p.total_games} total · ${p.games_for_host_os} support your OS (${p.host_os})`,
    ];
    if (p.games_for_host_os === 0) lines.push("\u26a0 No games target this OS — install will find nothing here.");
    for (const w of p.trust_warnings || []) lines.push(`\u26a0 ${w}`);
    out.textContent = lines.join("\n");
    out.hidden = false;
    status.textContent = "Preview OK";
  } catch (err) {
    status.textContent = "\u2717 Preview failed";
    out.textContent = String(err);
    out.hidden = false;
  }
});

// Developer workflow: pick a local repo-v1.json and preview it without saving.
// Unsigned scaffolds preview with an explicit warning instead of failing.
$("src-local-feed-btn").addEventListener("click", async () => {
  const status = $("src-preview-status");
  const out = $("src-preview-result");
  let path = "";
  try {
    path = await invoke("pick_path", { title: "Select repo-v1.json", mode: "file" });
  } catch (err) { toast(String(err), "error"); return; }
  if (!path) return; // dialog cancelled
  status.textContent = "Testing local file…";
  out.hidden = true;
  try {
    const p = await invoke("preview_local_feed", { manifestPath: path, pubkeyEd25519: "" });
    const lines = [
      `Feed: ${p.name || "(unnamed)"}${p.source_id ? `  [id: ${p.source_id}]` : ""}`,
      `Games: ${p.total_games} total · ${p.games_for_host_os} support your OS (${p.host_os})`,
    ];
    if (p.games_for_host_os === 0) lines.push("\u26a0 No games target this OS — install will find nothing here.");
    for (const w of p.trust_warnings || []) lines.push(`\u26a0 ${w}`);
    out.textContent = lines.join("\n");
    out.hidden = false;
    status.textContent = "Local preview OK";
  } catch (err) {
    status.textContent = "\u2717 Local preview failed";
    out.textContent = String(err);
    out.hidden = false;
  }
});

$("import-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const pubkey = $("import-pubkey").value.trim();
  try {
    const snap = await invoke("import_catalog_file", { path: $("import-path").value.trim(), pubkeyB64: pubkey || null });
    state.snapshots.push(snap);
    switchView("catalog");
    toast(snap.source.games.length + (snap.source.games.length === 1 ? " game" : " games") + (snap.games[0]?.signature_verified ? " imported & verified" : " imported as UNVERIFIED demo data"), snap.games[0]?.signature_verified ? "success" : "error");
  } catch (err) { toast(String(err), "error"); }
});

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
        await refreshInstalled();
        renderAll();
      } catch (err) { toast(String(err), "error"); }
    }));
  } catch (err) { box.innerHTML = `<div class="meta" style="color:red">${escapeHtml(String(err))}</div>`; }
});

// ---------- feed authoring wizard ----------

$("feed-wizard-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    const sourceId = $("fw-source-id").value.trim();
    const name = $("fw-name").value.trim() || null;
    const info = await invoke("scaffold_feed", { destDir: dir, sourceId, name });
    status.textContent = `Scaffolded ${info.manifest_path} + README.md in ${dir}. Next: generate a key, then sign.`;
  } catch (err) { toast(String(err), "error"); }
});

$("fw-keygen").addEventListener("click", async () => {
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    const seedPath = dir ? `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64` : null;
    const info = await invoke("generate_feed_key", { savePrivateTo: seedPath });
    $("fw-pubkey").value = info.public_key_b64 || "";
    status.textContent = `Ed25519 keypair generated. Public key shown above — publish it with your feed.${info.private_seed_path ? ` Private seed saved to ${info.private_seed_path} (never commit this file).` : ""}`;
  } catch (err) { toast(String(err), "error"); }
});

$("fw-sign").addEventListener("click", async () => {
  const status = $("fw-status");
  try {
    const dir = $("fw-dir").value.trim();
    if (!dir) throw new Error("Scaffold the feed folder first.");
    const manifestPath = `${dir.replace(/[\\/]+$/, "")}/repo-v1.json`;
    const seedPath = `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64`;
    const info = await invoke("sign_feed_manifest", { manifestPath, privateKeyB64: null, privateSeedFile: seedPath });
    status.textContent = `Signed and self-verified: ${info.signed_path}. Publish repo-v1.signed.json + your public key; consumers verify the Ed25519 signature before trusting any entry.`;
  } catch (err) { toast(String(err), "error"); }
});

// ---------- one-command release bundle + feed verification ----------

function renderCheckList(el, checks) {
  el.classList.remove("hidden");
  el.textContent = "";
  for (const c of checks || []) {
    const line = document.createElement("div");
    line.className = c.ok ? "check ok" : "check fail";
    line.textContent = `${c.ok ? "\u2713" : "\u2717"} ${c.name}: ${c.detail}`;
    el.appendChild(line);
  }
}

$("fw-bundle-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const report = $("fw-report");
  try {
    const dir = $("fw-dir").value.trim();
    const sourceId = $("fw-source-id").value.trim() || "my-feed";
    const files = $("fwb-artifacts").value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
    if (!files.length) throw new Error("Add at least one release file path.");
    const baseUrl = $("fwb-base-url").value.trim();
    const magnet = $("fwb-magnet").value.trim();
    // Optional cover thumbnail: remote art must be https:// (matches the
    // backend validation); empty falls back to deterministic SVG artwork.
    const coverUrl = $("fwb-cover-url") ? $("fwb-cover-url").value.trim() : "";
    if (coverUrl && !/^https:\/\//i.test(coverUrl)) {
      throw new Error("Cover Thumbnail URL must start with https://");
    }
    const options = {
      source_id: sourceId,
      game_id: $("fwb-game-id").value.trim(),
      title: $("fwb-title").value.trim(),
      version: $("fwb-version").value.trim(),
      name: $("fw-name").value.trim() || null,
      artifacts: files.map((f) => ({ file_path: f })),
      base_url: baseUrl || null,
      cover_url: coverUrl || null,
      magnet_uri: magnet || null,
      out_dir: dir || null,
    };
    // Reuse the wizard key when step 2 already saved a seed beside the manifest.
    if (dir) {
      const seedPath = `${dir.replace(/[\\/]+$/, "")}/feed-private-seed.b64`;
      options.private_seed_file = seedPath;
    }
    const info = await invoke("publish_feed_bundle", { options });
    report.classList.remove("hidden");
    renderCheckList(report, info.checks);
    // Copyable one-click invite link (recipients paste it into Add Source;
    // it only pre-fills the form — they still confirm third-party trust).
    const manifestUrl = baseUrl ? `${baseUrl.replace(/\/+$/, "")}/repo-v1.json` : "https://REPLACE-WITH-HOST/repo-v1.json";
    let shareLink = "";
    try {
      const q = new URLSearchParams({ url: manifestUrl, key: info.public_key_b64 });
      if (options.name) q.set("name", options.name);
      shareLink = `boiler://add-source?${q.toString()}`;
    } catch (_) { /* non-fatal */ }
    const summary = document.createElement("div");
    summary.className = "meta";
    summary.textContent =
      `Bundle ready in ${info.out_dir} — publish manifest_path + checksums. ` +
      (shareLink ? `\nShare link: ${shareLink}` : "") +
      `\nPublic key (share this): ${info.public_key_b64}\nFingerprint: ${info.fingerprint}` +
      (info.private_seed_path ? `\nPrivate seed saved to ${info.private_seed_path} — NEVER commit or share this file.` : "");
    report.prepend(summary);
    toast(info.all_ok !== false ? "Release bundle built and self-verified" : "Bundle built with warnings", info.all_ok !== false ? "success" : "error");
  } catch (err) { toast(String(err), "error"); }
});

$("vf-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const out = $("vf-results");
  try {
    const checks = await invoke("verify_feed_bundle", {
      manifestPath: $("vf-path").value.trim(),
      pubkeyB64: $("vf-pubkey").value.trim() || null,
    });
    renderCheckList(out, checks);
    const allOk = (checks || []).every((c) => c.ok);
    toast(allOk ? "Feed verified — safe to publish" : "Feed has failing checks", allOk ? "success" : "error");
  } catch (err) {
    out.classList.remove("hidden");
    out.textContent = `\u2717 verify failed: ${err}`;
    toast(String(err), "error");
  }
});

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
$("library-empty-browse")?.addEventListener("click", () => switchView("catalog"));
$("library-empty-scan")?.addEventListener("click", () => {
  $("add-scan-drawer").classList.remove("hidden");
  $("add-scan-toggle").setAttribute("aria-expanded", "true");
});

// ---------- settings tabs (role=tablist, arrow-key switching, persisted) ----------

const SETTINGS_TABS = ["general", "storage", "sources", "runners", "controllers"];

function activateSettingsTab(name, focusTab = false) {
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

// ---------- queue mini-drawer dismissal ----------

$("queue-drawer-close").addEventListener("click", () => {
  state.queueDismissed = true;
  renderQueue();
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

$("lib-show-hidden").addEventListener("change", (e) => { state.filters.showHidden = e.target.checked; renderLibrary(); });
$("lib-favorites-only").addEventListener("change", (e) => { state.filters.favoritesOnly = e.target.checked; renderLibrary(); });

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
$("lib-tag-filter").addEventListener("change", (e) => { state.filters.tag = e.target.value; renderLibrary(); });

// Collection filter selects (Catalog + Library) share one filter value so both
// surfaces always browse the same shelf.
for (const id of ["collection-filter", "lib-collection-filter"]) {
  $(id).addEventListener("change", (e) => {
    state.filters.collection = e.target.value;
    syncCollectionSelects();
    renderAll();
  });
}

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
    await refreshInstalled();
    renderAll();
    toast("Local game imported", "success");
  } catch (err) { toast(String(err), "error"); }
});

$("palette-input").addEventListener("input", (e) => { paletteIndex = 0; renderPalette(e.target.value); });
$("detail-overlay").addEventListener("click", (e) => { if (e.target.id === "detail-overlay") closeDetail(); });
$("palette-overlay").addEventListener("click", (e) => { if (e.target.id === "palette-overlay") closePalette(); });
// Delegated ▶ Watch Trailer / ✕ Show Cover controls: one listener for the whole
// detail overlay, immune to panel re-renders (first click always works).
wireTrailerControls();
// Keep the Big Picture view-switcher highlight glued to its pill on resizes.
window.addEventListener("resize", () => { if (state.bigPicture) updateBpViewSwitcher(); });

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
    if (e.key === "ArrowDown") { e.preventDefault(); paletteIndex = Math.min(paletteIndex + 1, paletteItems.length - 1); renderPalette($("palette-input").value); }
    if (e.key === "ArrowUp") { e.preventDefault(); paletteIndex = Math.max(paletteIndex - 1, 0); renderPalette($("palette-input").value); }
    if (e.key === "Enter") { e.preventDefault(); runPaletteItem(paletteIndex); }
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
