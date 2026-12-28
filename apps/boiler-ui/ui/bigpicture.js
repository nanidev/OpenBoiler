// OpenBoiler UI — Big Picture / couch mode: 10-foot layout, quick filter
// ribbon, hero stage, glyph bar, Quick Overlay, [LB/RB] view-switch tracker,
// controller focus movement and the keyboard arrow-navigation roving tabindex.
// Split out of app.js; shared state/primitives still come from core.js.
import {
  state, actions, $, escapeHtml, uiScrollBehavior, resolveCoverImage,
  fallbackCoverSvg, isInstalled, isInLibrary,
} from "./core.js";
import { metaFor, formatPlaytimeShort, toggleFavoriteGame } from "./collections.js";
import { resolveTrailer } from "./trailer.js";
import { openOsk } from "./osk.js";
// No imports from ./app.js / ./library_ui.js / ./detail_ui.js: catalog batch
// state, pill counts and cross-view actions are reached through core.js so the
// ES-module graph stays a strict DAG (zero circular imports).

const { invoke } = window.__TAURI__.core;

// ---------- Big Picture quick filter ribbon (10-foot, controller-first) ----------
// Large high-contrast pills mirroring the desktop playability filters so couch /
// handheld users never need a mouse or keyboard to narrow down games. Reachable
// with D-Pad Up from the top card row; [LT / RT] cycle through them directly.

export const BP_FILTERS = [
  { key: "all", label: "All" },
  { key: "installed", label: "Installed" },
  { key: "favorites", label: "Favorites" },
  { key: "controller", label: "Controller Friendly" },
  { key: "oneclick", label: "1-Click Install" },
  { key: "trailer", label: "Has Trailer" },
];

// The ribbon's active pill derives from the shared catalog filter state, so the
// desktop pills / Library favorites checkbox and the ribbon never disagree.
export function bpFilterKey() {
  const f = state.catalogFilter;
  if (state.filters.favoritesOnly) return "favorites";
  if (f.playability === "installed" || f.playability === "controller" || f.playability === "oneclick" || f.playability === "trailer") {
    return f.playability;
  }
  return "all";
}

export function applyBpFilter(key) {
  state.filters.favoritesOnly = key === "favorites";
  state.catalogFilter.playability = key === "favorites" ? "all" : key;
  state.bpFocusIndex = 0;
  actions.renderCatalog();
}

// [LT / RT] trigger cycling through the ribbon pills (wraps around).
export function cycleBpFilter(dir) {
  const keys = BP_FILTERS.map((f) => f.key);
  const i = Math.max(0, keys.indexOf(bpFilterKey()));
  applyBpFilter(keys[(i + dir + keys.length) % keys.length]);
}

export function renderBpFilterRibbon() {
  const ribbon = $("bp-filter-ribbon");
  if (!ribbon) return;
  // Ribbon lives only in Big Picture Mode's catalog view.
  if (!state.bigPicture || state.view !== "catalog") {
    ribbon.classList.add("hidden");
    ribbon.innerHTML = "";
    return;
  }
  const counts = actions.catalogPillCounts();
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

// ---------- Big Picture / couch mode (F11 · topbar button · --big-picture) ----------
// Steam-style 10-foot layout for handhelds and living-room PCs: oversized
// typography, a 16:9 hero banner for the focused game, a high-contrast focus
// ring on the active card, a persistent controller glyph bar, and a Quick
// Overlay (Start / Guide or Esc) with resume / exit / view-switch / quit.

// Full Big Picture view-switcher bar (top pill row). All five tabs belong to
// the [LB] / [RB] controller cycle — Sources and Settings used to be click-only,
// which made the shoulder buttons skip them entirely.
export const BP_VIEWS_BAR = [
  { key: "catalog", label: "Catalog" },
  { key: "library", label: "Library" },
  { key: "downloads", label: "Downloads" },
  { key: "sources", label: "Sources" },
  { key: "settings", label: "Settings" },
];

// The LB/RB cycle order, derived from the pill bar so controller cycling and
// the visible switcher can never drift apart.
export const BP_VIEWS = BP_VIEWS_BAR.map((v) => v.key);

export function bpFocusedGame() {
  // Live batched-catalog list: app.js keeps `state.catalogBatch` in sync with
  // every renderCatalog()/batch append.
  return (state.catalogBatch && state.catalogBatch.games[state.bpFocusIndex]) || null;
}

// High-contrast focus ring on the active card + hero banner refresh. Called
// after every catalog render and whenever controller/keyboard focus moves.
export function applyBigPictureFocus() {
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
    const batch = state.catalogBatch;
    if (batch && batch.index < batch.games.length && state.bpFocusIndex >= cards.length - 4) {
      actions.scheduleCatalogBatches(batch.token);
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
export function renderBigPictureHero() {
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
export function renderGlyphBar() {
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

export async function setBigPicture(on, syncNative = true) {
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
  if (entering) { state.bpFocusIndex = 0; resetKbFocusIndex(); state.bpRibbonFocus = false; state.bpRibbonIndex = 0; }
  // Search-box focus only exists inside Big Picture's catalog: always drop it
  // on mode changes so no stale ring lingers on #search.
  if (!on || entering) { state.bpSearchFocus = false; $("search")?.classList.remove("bp-focus"); }
  if (!on) state.bpRibbonFocus = false;
  // Re-render so the catalog switches between the forced Big Picture shelf grid
  // and the user's preserved desktop grid/list preference (see effectiveMode).
  if (state.view !== "catalog") actions.switchView("catalog"); else actions.renderCatalog();
}

export function toggleBigPicture() { setBigPicture(!state.bigPicture); }

// ---------- Big Picture Quick Overlay (Start / Guide or Esc) ----------

export function openQuickOverlay() {
  // Dynamic label: the overlay opens from BOTH modes, so the toggle action
  // must say what it will actually do right now.
  const exitBtn = document.querySelector('#bp-panel [data-bp-action="exit-big-picture"]');
  if (exitBtn) exitBtn.textContent = state.bigPicture ? "Exit Big Picture Mode" : "Enter Big Picture Mode";
  $("bp-overlay").classList.remove("hidden");
  // Park the glowing selection ring on Resume immediately so stick / D-Pad
  // navigation is visibly tracked from the very first frame.
  const btns = [...document.querySelectorAll("#bp-panel .bp-action")];
  btns.forEach((b) => b.classList.remove("bp-focus"));
  if (btns.length) {
    btns[0].classList.add("bp-focus");
    try { btns[0].focus({ preventScroll: true }); } catch (_) {}
  }
}

export function closeQuickOverlay() {
  const ov = $("bp-overlay");
  if (ov) ov.classList.add("hidden");
  document.querySelectorAll("#bp-panel .bp-action.bp-focus").forEach((b) => b.classList.remove("bp-focus")); // no stale ring
}

export function quickOverlayOpen() {
  const ov = $("bp-overlay");
  return !!ov && !ov.classList.contains("hidden");
}

export async function runBpAction(action) {
  closeQuickOverlay();
  switch (action) {
    case "resume": break; // dismissing the overlay is the resume
    case "exit-big-picture": await toggleBigPicture(); break; // enters/exits depending on current mode
    case "view-catalog": actions.switchView("catalog"); break;
    case "view-library": actions.switchView("library"); break;
    case "view-downloads": actions.switchView("downloads"); break;
    case "quit":
      try { await invoke("quit_app"); } catch (_) { /* dev/headless */ }
      break;
  }
}

// Cycle through all five Big Picture tabs one at a time with [LB] / [RB],
// wrapping cleanly at both ends (Catalog <-> Settings).
export function cycleBpView(dir) {
  const i = BP_VIEWS.indexOf(state.view);
  const next = BP_VIEWS[(Math.max(0, i) + dir + BP_VIEWS.length) % BP_VIEWS.length];
  actions.switchView(next);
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
export function focusBpViewStart() {
  if (state.view === "catalog") {
    state.bpFocusIndex = 0;
    resetKbFocusIndex();
    applyRovingTabindex();
    applyBigPictureFocus();
    scrollCatalogToTop();
    return;
  }
  const cards = kbNavCards(state.view);
  if (cards.length) {
    resetKbFocusIndex();
    applyRovingTabindex(); // also parks the glowing library ring on cards[0]
    try { cards[0].focus({ preventScroll: true }); } catch (_) {}
    return;
  }
  // Downloads / Sources / Settings: park the ring on the first control.
  if (typeof window.gpStepView === "function") {
    try { window.gpStepView(0); return; } catch (_) { /* gamepad.js not loaded */ }
  }
}
// ---------- Big Picture [LB / RB] view-switch tracker ----------
// Steam-style pill bar at the top of Big Picture Mode: [LB] · Catalog ·
// Library · Downloads · Settings · [RB] with an animated sliding active
// highlight. Rendered once; `updateBpViewSwitcher` only moves the highlight
// and toggles active classes so the slide transition stays GPU-composited.

export function renderBpViewSwitcher() {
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
export function updateBpViewSwitcher() {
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
export function bpSwitcherHudPop(dir) {
  const bar = $("bp-view-switcher");
  if (!bar || !state.bigPicture) return;
  bar.classList.remove("hud-pop-left", "hud-pop-right");
  void bar.offsetWidth; // restart the animation even on rapid repeats
  bar.classList.add(dir < 0 ? "hud-pop-left" : "hud-pop-right");
}

// Show/hide the tracker with Big Picture Mode and keep it in sync on every
// view change (controller cycle, sidebar clicks, palette jumps).
export function syncBpViewSwitcher() {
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
// filter ribbon; Left/Right then walk the pills, another Up climbs onto #search
// ([A] opens the On-Screen Keyboard), and Down drops back through both.
export function moveBpFocus(dx, dy) {
  if (state.view !== "catalog") return;

  // --- Search box holds focus: any Down press drops back onto the ribbon.
  if (state.bpSearchFocus) {
    if (dy > 0 || (dx === 0 && dy === 0)) { dropBpSearch(); return; }
    return; // horizontal moves do nothing while #search is focused
  }

  // --- Quick filter ribbon holds focus: horizontal pill walking + drop down.
  if (state.bpRibbonFocus) {
    const count = BP_FILTERS.length;
    if (dy > 0 || (dx === 0 && dy === 0)) {
      state.bpRibbonFocus = false;
      state.bpFocusIndex = 0;
      applyBigPictureFocus();
      return;
    }
    if (dy < 0) {
      // Another Up from the ribbon climbs onto #search so couch users can
      // reach the search box ([A] then opens the On-Screen Keyboard).
      if (state.bigPicture) enterBpSearch();
      return;
    }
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
  const batchLen = (state.catalogBatch && state.catalogBatch.games.length) || cards.length;
  next = Math.max(0, Math.min(next, batchLen - 1));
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
export function enterBpRibbon() {
  state.bpRibbonFocus = true;
  // Park the ring on the currently active pill so it never lands on a random one.
  const keys = BP_FILTERS.map((f) => f.key);
  const i = keys.indexOf(bpFilterKey());
  state.bpRibbonIndex = Math.max(0, i);
  applyBigPictureFocus();
  scrollCatalogToTop();
}

// Move focus from the quick filter ribbon onto #search (Up while on the ribbon).
export function enterBpSearch() {
  state.bpRibbonFocus = false;
  state.bpSearchFocus = true;
  const search = $("search");
  if (search) {
    search.classList.add("bp-focus");
    try { search.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  }
}

// Drop focus from #search back onto the quick filter ribbon (Down while on it).
export function dropBpSearch() {
  state.bpSearchFocus = false;
  $("search")?.classList.remove("bp-focus");
  if (state.bigPicture && state.view === "catalog") enterBpRibbon();
}

// Scroll the catalog view container to the absolute top. Used when controller
// focus returns to the first row of cards or climbs onto the filter ribbon.
export function scrollCatalogToTop() {
  const scrollEl = $("catalog-view");
  if (scrollEl) scrollEl.scrollTo({ top: 0, behavior: uiScrollBehavior() });
}

// Activate the focused card: installed → launch, in-library → launch,
// otherwise the primary install/adopt action. Works in both normal desktop
// mode and Big Picture Mode ([A] on any detected controller).
export function activateBpFocus() {
  const g = bpFocusedGame();
  if (!g) return;
  if (isInstalled(g.id)) { actions.launchInstalledGame(g.id); return; }
  if (isInLibrary(g.id)) { actions.launchInstalledGame(g.id); return; }
  const btn = $("catalog-grid").querySelector(`[data-game="${CSS.escape(g.id)}"] [data-install], [data-game="${CSS.escape(g.id)}"] [data-adopt]`);
  if (btn) { btn.click(); return; }
  actions.openDetail(g.id);
}

// Y / triangle: details for the focused game.
export function detailsBpFocus() {
  const g = bpFocusedGame();
  if (g) actions.openDetail(g.id);
}

// ---------- keyboard arrow navigation & roving tabindex ----------
// Arrow keys drive the Catalog grid and Library list with real DOM focus and a
// roving tabindex (exactly one card/row is tabbable at a time), so keyboard,
// screen-reader and controller users all track the same focused item. Enter
// activates; Home / End jump to the first / last item.

let kbFocusIndex = 0; // roving-tabindex position within the current view's grid

export function resetKbFocusIndex() { kbFocusIndex = 0; }

export function kbNavCards(view) {
  if (view === "catalog") return [...$("catalog-grid").querySelectorAll("[data-game]")];
  // Library walks the Steam-style shelf cards first, then the game rows below.
  if (view === "library") {
    const shelves = $("library-shelves")
      ? [...document.querySelectorAll("#library-shelves .steam-shelf-card")]
      : [];
    return [...shelves, ...$("library-list").querySelectorAll("[data-librow]")];
  }
  return [];
}

// Exclusive glowing controller ring across the Library's shelf cards and rows
// (Big Picture Mode or any detected gamepad only — mouse users never see it).
function toggleLibraryBpFocus(el) {
  const show = state.bigPicture || state.gamepadActive;
  document.querySelectorAll("#library-shelves .steam-shelf-card.bp-focus, #library-list [data-librow].bp-focus")
    .forEach((c) => c.classList.remove("bp-focus"));
  if (el && show) el.classList.add("bp-focus");
}

// Columns per rendered row: number of cards sharing the first card's offsetTop.
// Every focus-scroll path uses this so the top-row guard stays consistent —
// walking horizontally across row zero must NEVER trigger vertical auto-scroll
// (the glyph-bar `scroll-margin-bottom` makes block:"nearest" yank a top-row
// card up by ~100px, which is the "page scrolls down on some cards" jolt).
export function catalogColsPerRow(cards) {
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
export function applyRovingTabindex() {
  const cards = kbNavCards(state.view);
  if (!cards.length) { kbFocusIndex = 0; return; }
  if (kbFocusIndex >= cards.length) kbFocusIndex = cards.length - 1;
  cards.forEach((c, i) => c.setAttribute("tabindex", i === kbFocusIndex ? "0" : "-1"));
  // Keep the glowing controller ring glued to the roving stop in Library.
  if (state.view === "library") toggleLibraryBpFocus(cards[kbFocusIndex]);
}

export function kbMove(dx, dy) {
  const cards = kbNavCards(state.view);
  if (!cards.length) return;
  // Estimate columns from the rendered layout so Up/Down move a real row.
  const cols = state.view === "catalog" ? catalogColsPerRow(cards) : 1;
  // Library: Left/Right step one item at a time across shelf cards and rows.
  if (state.view === "library" && dx !== 0 && dy === 0) {
    kbFocusIndex = Math.max(0, Math.min(kbFocusIndex + dx, cards.length - 1));
    applyRovingTabindex();
    const el = cards[kbFocusIndex];
    try { el.focus({ preventScroll: true }); } catch (_) {}
    try { el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() }); } catch (_) {}
    return;
  }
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

export function kbJump(toEnd) {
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

// Enter on a focused card/row: catalog opens the detail sheet; library shelf
// cards fire their ▶ Play button (fallback: detail sheet); rows launch.
export function kbActivate() {
  const cards = kbNavCards(state.view);
  const el = cards[kbFocusIndex];
  if (!el) return;
  if (state.view === "library" && el.classList.contains("steam-shelf-card")) {
    const id = el.dataset.shelfOpen;
    if (!id) return;
    const launchBtn = el.querySelector("[data-shelf-launch]");
    if (launchBtn) { launchBtn.click(); return; }
    actions.openDetail(id);
    return;
  }
  const id = el.dataset.game || el.dataset.librow;
  if (!id) return;
  if (state.view === "catalog") { actions.openDetail(id); return; }
  const launchBtn = el.querySelector("[data-launch]");
  if (launchBtn) launchBtn.click();
}

// True while a modal overlay owns the keyboard (focus trap takes over). The
// list covers EVERY overlay in top-to-bottom z-order so no surface can leak
// focus or arrow keys back to the page behind it.
export function anyOverlayOpen() {
  return ["couch-overlay", "osk-overlay", "bp-overlay", "palette-overlay", "detail-overlay"].some((id) => {
    const ov = $(id);
    return !!ov && !ov.classList.contains("hidden");
  });
}

// Focus trap: Tab cycles within the topmost open overlay instead of escaping to
// the page behind it. Returns true when the event was consumed.
export function trapTabInOverlay(e) {
  const ids = ["osk-overlay", "couch-overlay", "bp-overlay", "palette-overlay", "detail-overlay"]; // topmost first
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

// ---------- Big Picture chrome wiring (split out with Big Picture mode) ----------

$("bp-overlay").addEventListener("click", (e) => { if (e.target.id === "bp-overlay") closeQuickOverlay(); });

// Big Picture + controller: clicking #search opens the On-Screen Virtual
// Keyboard instead of demanding a physical keyboard ([A] on a focused #search
// routes through gamepad.js, which calls openOsk for the same surface).
$("search").addEventListener("click", () => {
  if (state.bigPicture && state.gamepadActive) openOsk($("search"), "Search Catalog");
});

// Keep the Big Picture view-switcher highlight glued to its pill on resizes.
window.addEventListener("resize", () => { if (state.bigPicture) updateBpViewSwitcher(); });

