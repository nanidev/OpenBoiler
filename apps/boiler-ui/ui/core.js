// OpenBoiler UI — shared core module: app state, DOM/format helpers, the
// toast center, status banners, overlay focus management, and deterministic
// offline-safe cover artwork. Every other ES module (app.js, trailer.js,
// settings.js, collections.js, gamepad.js) imports from here so there is a
// single source of truth for state and presentation primitives.

export const state = {
  view: "catalog",        // catalog | library | downloads | sources | settings
  mode: "shelf",          // shelf | dense
  query: "",
  sources: [],
  snapshots: [],          // verified CatalogSnapshot[] (+ imported fixtures)
  installed: [],
  library: [],            // LibraryGame[] with health/profile/prefix/compat
  rows: [],               // unified LibraryRow[] (installed + local imports, with meta)
  filters: { showHidden: false, favoritesOnly: false, tag: "", collection: "" },
  collections: [],         // custom Collections / Shelves (localStorage-persisted)
  settings: null,
  selectedGame: null,     // catalog game being viewed in detail
  queue: new Map(),       // gameId -> { bytesDone, bytesTotal } (live progress events)
  jobs: [],               // persistent TransferJob[] from the backend queue
  banners: [],            // dismissible status banners
  seedProvenance: null,   // bundled seed catalog provenance rows
  queueDismissed: false,  // user closed the mini transfer drawer; reopens on new activity
  cancelling: new Set(),  // gameIds with a Cancel in flight (row shows "Cancelling…", clicks ignored)
  pausing: new Set(),     // gameIds with a Pause in flight (row shows "Pausing…", clicks ignored)
  pendingInstalls: new Set(), // gameIds whose install_game call is still starting (pre-queue.json window)
  externalInstalls: [],   // ExternalInstall[] detected in standard OS install locations
  pointerHeld: false,     // true while any mouse/touch button is pressed (see click-clobber guard)
  isWindows: false,       // host OS gate for Windows-only affordances (firewall UX)
  catalogFilter: { playability: "all", genre: "", sort: "featured" },
  runnerCaps: null,       // RunnerCapability[] from the backend (Settings guide + badges)
  bigPicture: false,      // Steam-style 10-foot couch layout (F11 / topbar button / --big-picture)
  bpFocusIndex: 0,        // focused card index while Big Picture mode is active
  bpRibbonFocus: false,   // focus sits on the Big Picture quick filter ribbon (D-Pad Up from top row)
  bpRibbonIndex: 0,       // focused pill index inside the ribbon
  bpSearchFocus: false,   // focus sits on #search in Big Picture Mode (Up from the ribbon; [A] opens the OSK)
  catalogLoading: false,  // refreshCatalogs() is in flight — suppresses duplicate startup grid paints
  lastBpHeroId: null,     // game id currently shown in the Big Picture hero (drives swap animation)
  gamepadActive: false,   // a controller was detected; drives the focus ring in normal mode too
  gameRunning: false,     // a launched game process is alive; pauses controller input (gamepad.js)
  updatesAvailable: {},   // gameId -> latest AvailableUpdate row from `check_updates` (live update badges)
  // Live batched-catalog state ({ games, index, token }): app.js keeps it in
  // sync on every renderCatalog()/batch append; bigpicture.js's focus ring reads
  // it to prefetch the next batch. Shared via core.js so neither module imports
  // the other (strict DAG).
  catalogBatch: { games: [], index: 0, token: 0 },
};

// Late-bound app actions: app.js registers its orchestrator functions here at
// module init so leaf modules (collections, settings, downloads, library,
// detail, big picture, sources) can trigger cross-view work without importing
// ./app.js. This keeps the ES-module graph a strict DAG — no circular imports,
// so Chromium/WebView2 can never hit a TDZ "Cannot access '...' before
// initialization" ReferenceError while evaluating the startup module chain.
export const actions = {
  refreshInstalled: null,    // () => Promise<void> — reload installed/library/rows state
  renderAll: null,           // () => void — re-render the active view
  renderCatalog: null,       // () => void — re-render the Catalog grid + pills
  renderLibrary: null,       // () => void — re-render the Library list
  renderDownloads: null,     // () => void — re-render the Downloads / Transfers view
  renderSources: null,       // () => void — re-render the Sources list
  startInstall: null,        // (gameId) => Promise<void> — queue/verify an install
  runSetupInstaller: null,   // (gameId, url) => Promise<void> — download + run an upstream HTTPS setup wizard in-app
  openDetail: null,          // (gameId) => void — open the Game Detail sheet
  closeDetail: null,         // () => void — close the Game Detail / drawer overlay
  openConfigure: null,       // (gameId) => void — open the Configure drawer
  switchView: null,          // (view) => void — switch the active top-level view
  toggleMode: null,          // () => void — shelf <-> dense list toggle
  refreshCatalogs: null,     // () => Promise<void> — refresh every catalog source
  syncAvailableUpdates: null, // (updates) => void — store check_updates results for badges
  catalogPillCounts: null,   // () => counts — live playability pill counts
  scheduleCatalogBatches: null, // (token) => void — pull the next catalog card batch
  launchInstalledGame: null, // (gameId) => Promise<void> — launch + first-launch firewall tip
  filteredGames: null,       // () => games[] — query/genre/sort-filtered catalog list
  clearLibDiskCache: null,   // () => void — drop cached per-game disk sizes (library_ui.js)
  // Controller / Big Picture / OSK hooks registered by app.js, bigpicture.js
  // and osk.js so gamepad.js can drive the whole app through this one typed
  // registry instead of an ad-hoc window.* function bus.
  applyBigPictureFocus: null, // () => void — re-apply the BP focus ring after a render
  moveBpFocus: null,          // (dx, dy) => void — move D-Pad focus in Big Picture
  bpFocusedGame: null,        // () => game|null — currently BP-focused catalog game
  toggleFavoriteGame: null,   // (gameId) => Promise<void> — [X] favorite toggle
  quickOverlayOpen: null,     // () => bool — Start/Guide quick overlay visibility
  closeQuickOverlay: null,    // () => void — dismiss the quick overlay
  openQuickOverlay: null,     // () => void — show the quick overlay
  toggleTrailerPlayback: null, // () => void — [A]-secondary trailer play/pause in the hero
  closePalette: null,         // () => void — dismiss the command palette
  toggleBigPicture: null,     // () => void — F11 / controller chord BP toggle
  cycleBpView: null,          // (dir) => void — [LB]/[RB] Big Picture view switcher
  cycleBpFilter: null,        // (dir) => void — [LT]/[RT] filter ribbon step
  detailsBpFocus: null,       // () => void — move BP focus into the detail sheet
  activateBpFocus: null,      // () => Promise<void> — [A] on the focused BP card
  renderGlyphBar: null,       // () => void — refresh the bottom controller glyph bar
  openCouchModal: null,       // (gameId) => void — couch quick-return modal
  closeCouchModal: null,      // () => void — dismiss the couch quick-return modal
  activateSettingsTab: null,  // (tabId) => void — Settings tab strip activation
  kbMove: null,               // (dx, dy) => void — arrow-key focus movement in normal mode
  gpStepView: null,           // (dir) => void — gamepad view stepping (gamepad.js registers)
  openOsk: null,              // (inputEl) => void — show the on-screen keyboard for an input
  closeOsk: null,             // () => void — hide the on-screen keyboard
  oskOpen: null,              // () => bool — OSK visibility probe
  oskBackspace: null,         // () => void — OSK backspace key
  oskSpace: null,             // () => void — OSK space key
  pressOskKey: null,          // (ch) => void — type a character into the focused input
  moveOsk: null,              // (dx, dy) => void — move OSK cursor focus
  onCouchChord: null,         // () => Promise<void> — Select + Start chord handler
};

// ---------- pure shared state helpers ----------
// These read `state` only and are imported by every view module. They live in
// core.js (never app.js) so no view module ever imports the orchestrator:
// the dependency graph stays acyclic and first paint can never be blocked by
// a circular-import initialization error.

export function allGames() {
  return state.snapshots.flatMap((snap) =>
    snap.games.map((g) => ({ ...g, source_id: g.source_id ?? snap.source.source_id }))
  );
}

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
export function isExternalOnly(g) {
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
export function detectedInstallFor(gameId) {
  return state.externalInstalls.find((i) => i.game_id === gameId && !i.duplicate) || null;
}

// Bundled offline seed catalog: real FOSS games with provenance, no remote signature yet.
export function isBundledSeedSource(sourceId) {
  return sourceId === "bundled-oss";
}

// Placeholder/demo sources (example.org URLs) are labeled, never silently trusted.
export function isDemoSource(url) {
  return /example\.(org|com|net)/i.test(String(url || ""));
}

// True when the external URL points at an upstream setup wizard/installer that
// OpenBoiler can download over HTTPS and run in-app: a direct .exe/.msi/
// .AppImage/.dmg link, or a native target whose archive format is a Windows
// installer container (NSIS / Inno Setup / MSI).
export function isSetupInstallerUrl(url, g) {
  const u = String(url || "");
  if (!/^https:\/\//i.test(u)) return false; // TLS-only invariant: never offer http:// wizards
  const native = ((g && g.targets) || {})[hostTargetKey()];
  const archive = String((native && native.archive) || "").toLowerCase();
  if (["nsis", "inno", "msi"].includes(archive)) return true;
  return /\.(exe|msi|appimage|dmg)(\?|$)/i.test(u);
}

// Primary card action: digest-verified in-app Install, an in-app guided setup
// wizard download for external installer URLs, or a plain "Get Installer" link
// (never enqueue a download that would trip `BLAKE3 digest mismatch: ...`).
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
    // Upstream release is an HTTPS setup wizard/installer: offer the in-app
    // guided download + run flow instead of bouncing to an external browser.
    if (url && isSetupInstallerUrl(url, g)) {
      const setupBtn = `<button class="btn" data-run-setup="${escapeHtml(g.id)}" data-setup-url="${escapeHtml(url)}" title="Download setup wizard over HTTPS and run it in-app">&#x2699; Download &amp; Run Setup</button>`;
      const extLink = `<a class="btn secondary ext-link" href="${escapeHtml(url)}" title="Open download link in browser">&#8599;</a>`;
      return adoptBtn + setupBtn + extLink;
    }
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

export const $ = (id) => document.getElementById(id);

export function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

export function formatBytes(n) {
  if (n == null) return "?";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v.toFixed(v >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatSpeed(bps) {
  if (!bps || bps <= 0) return "";
  return `${formatBytes(bps)}/s`;
}

// ETA/speed are only meaningful while a transfer is actively downloading; every
// other state (paused/verifying/extracting/done/error/cancelled) must never show
// stale "0 B · ETA 9662h" leftovers from the last live sample.
export function jobIsDownloading(job) {
  return job.state === "active" || job.state === "downloading";
}

export function formatEta(seconds, downloading = true) {
  if (!downloading || seconds == null || !isFinite(seconds)) return "";
  seconds = Math.max(0, Math.round(seconds));
  if (seconds < 60) return `${seconds}s`;
  const m = Math.floor(seconds / 60);
  if (m < 60) return `${m}m ${String(seconds % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

// Scroll behavior honoring the user's reduced-motion preference: smooth focus
// scrolling for everyone else, instant jumps when `prefers-reduced-motion` is on.
export function uiScrollBehavior() {
  try {
    return window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
  } catch (_) { return "smooth"; }
}

// Columns per rendered row: number of cards sharing the first card's offsetTop.
// Shared by bigpicture.js's focus ring and kb_nav.js so the top-row guard stays
// consistent — walking horizontally across row zero must NEVER trigger vertical
// auto-scroll (the glyph-bar `scroll-margin-bottom` makes block:"nearest" yank a
// top-row card up by ~100px, which is the "page scrolls down on some cards" jolt).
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

// ---------- toasts ----------

// Unified toast center: bottom-right on desktop, top-right above the Big
// Picture glyph bar in BP mode. Identical messages within a short window are
// deduped (counter badge) instead of stacking; toasts auto-dismiss with a
// slide-out animation and can be clicked away early.
const TOAST_DEDUPE_MS = 2500;
let lastToast = { message: "", at: 0, el: null };

export function toast(message, kind = "") {
  const host = $("toasts");
  if (!host) return;
  const now = Date.now();

  // Dedupe: an identical live toast just bumps its counter.
  if (lastToast.el && lastToast.el.isConnected && lastToast.message === message
      && now - lastToast.at < TOAST_DEDUPE_MS) {
    lastToast.at = now;
    let badge = lastToast.el.querySelector(".toast-count");
    if (!badge) {
      // The original toast plus this duplicate already makes two occurrences.
      badge = document.createElement("span");
      badge.className = "toast-count";
      badge.textContent = "\u00d72";
      lastToast.el.appendChild(badge);
      return;
    }
    badge.textContent = `\u00d7${Number(badge.textContent.replace("\u00d7", "")) + 1}`;
    return;
  }

  const el = document.createElement("div");
  el.className = `toast ${kind}`;
  el.textContent = message;
  el.title = "Click to dismiss";
  el.addEventListener("click", () => dismissToast(el));
  host.appendChild(el);
  lastToast = { message, at: now, el };

  const life = kind === "error" ? 6500 : 4200;
  setTimeout(() => dismissToast(el), life);
}

export function dismissToast(el) {
  if (!el || !el.isConnected || el.classList.contains("out")) return;
  el.classList.add("out");
  setTimeout(() => el.remove(), 320);
  if (lastToast.el === el) lastToast = { message: "", at: 0, el: null };
}

// Public for gamepad.js so controller connect/disconnect notices flow through
// the same toast center instead of a separate host.
window.toast = toast;

// ---------- status banners (replace raw error toasts) ----------

let bannerSeq = 0;

export function pushBanner(banner) {
  // Deduplicate identical active banners (same kind + title): a rapid-fire
  // action like launching a game must never stack multiple copies of the same
  // tip/error banner on top of each other.
  if (state.banners.some((b) => b.kind === banner.kind && b.title === banner.title)) return;
  const id = `banner-${++bannerSeq}`;
  state.banners.push({ id, ...banner });
  renderBanners();
}

export function dismissBanner(id) {
  state.banners = state.banners.filter((b) => b.id !== id);
  renderBanners();
}

export function clearBanners(kind) {
  state.banners = kind ? state.banners.filter((b) => b.kind !== kind) : [];
  renderBanners();
}

export function renderBanners() {
  const box = $("banners");
  if (!box) return;
  box.innerHTML = state.banners.map((b) => `
    <div class="banner ${b.kind || ""}" data-banner="${b.id}">
      <div class="grow">
        <strong>${escapeHtml(b.title)}</strong>
        ${b.body ? `<div class="meta">${escapeHtml(b.body)}</div>` : ""}
        ${b.remediation ? `<div class="meta banner-remediation">${escapeHtml(b.remediation)}</div>` : ""}
      </div>
      ${b.action_label ? `<button class="btn secondary" data-banner-action="${b.id}">${escapeHtml(b.action_label)}</button>` : ""}
      <span class="close-x" data-banner-dismiss="${b.id}" title="Dismiss">&#x2715;</span>
    </div>`).join("");

  box.querySelectorAll("[data-banner-dismiss]").forEach((el) =>
    el.addEventListener("click", () => dismissBanner(el.dataset.bannerDismiss)));
  box.querySelectorAll("[data-banner-action]").forEach((el) =>
    el.addEventListener("click", async () => {
      const banner = state.banners.find((b) => b.id === el.dataset.bannerAction);
      if (banner && banner.on_action) {
        try { await banner.on_action(); } catch (e) { toast(String(e), "error"); }
      }
    }));
}

// ---------- overlay focus management ----------

// Big Picture focus transitions: remember what had DOM focus before a modal
// opens so closing it (button, backdrop click, or Escape/B) returns focus to
// the invoking element instead of dropping it on <body>.
let lastFocusedEl = null;

export function showOverlay(id) {
  const overlay = $(id);
  if (overlay.classList.contains("hidden")) {
    lastFocusedEl = document.activeElement;
  }
  overlay.classList.remove("hidden");
}

export function restoreOverlayFocus() {
  const el = lastFocusedEl;
  lastFocusedEl = null;
  if (el && typeof el.focus === "function" && document.contains(el)) {
    try { el.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  }
}

// ---------- deterministic cover art (offline-safe) ----------

// Stable 32-bit hash of the game id so fallback art is deterministic per game
// and never changes between renders/restarts (no network, no canvas needed).
function hashCode(s) {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

// Inline SVG cover: gradient + geometric motif derived from the id hash, with
// the game's initials. Works fully offline and under CSP 'self' (no scripts).
export function fallbackCoverSvg(game) {
  const h = hashCode(`${game.id}@${game.title}`);
  const hue1 = h % 360;
  const hue2 = (hue1 + 40 + (h >> 8) % 60) % 360;
  const variant = (h >> 4) % 4;
  const initials = escapeHtml(
    String(game.title || game.id).split(/\s+/).slice(0, 2).map((w) => w[0] || "").join("").toUpperCase() || "?"
  );
  // All motifs stay inside a padded safe area (x:24..256, y:14..106) so they
  // never clip against the card edges even when the SVG is scaled up.
  const motifs = [
    `<circle cx="196" cy="60" r="38" fill="hsla(${hue2},70%,65%,0.35)"/>`,
    `<rect x="152" y="26" width="68" height="68" rx="14" fill="hsla(${hue2},70%,65%,0.3)" transform="rotate(18 186 60)"/>`,
    `<polygon points="196,22 236,92 156,92" fill="hsla(${hue2},70%,65%,0.32)"/>`,
    `<path d="M150 88 Q196 24 242 88 Z" fill="hsla(${hue2},70%,65%,0.3)"/>`,
  ];
  return `<svg class="art-fallback" viewBox="0 0 280 120" preserveAspectRatio="xMidYMid slice" role="img" aria-label="${escapeHtml(game.title)} cover art">
    <defs><linearGradient id="g${h}" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="hsl(${hue1},55%,26%)"/>
      <stop offset="1" stop-color="hsl(${hue2},60%,14%)"/>
    </linearGradient></defs>
    <rect width="280" height="120" fill="url(#g${h})"/>
    ${motifs[variant]}
    <text x="76" y="74" text-anchor="middle" font-family="Segoe UI,system-ui,sans-serif" font-size="38" font-weight="800" fill="hsla(${hue1},80%,85%,0.9)">${initials}</text>
  </svg>`;
}

// Bundled seed catalog games ship local 640x360 cover artwork in ui/covers/
// (official open-source art, composed offline). CSP is 'self'-only so these
// local files are the reliable path; remote cover_url still works for
// third-party feeds that provide one.
const LOCAL_COVER_IDS = new Set([
  // Original eight seed games.
  "teeworlds", "minetest", "super-tux-kart", "xonotic", "openttd",
  "warzone-2100", "shattered-pixel-dungeon", "endless-sky",
  // v1.2.2 catalog expansion (covers/<id>.png loads when present on disk;
  // the deterministic SVG fallback underneath keeps missing PNGs invisible).
  "unciv", "cataclysm-dda", "flare", "0ad", "veloren", "freeciv",
  "pioneer", "widelands", "supertux", "openra", "openra-modpacks", "dcss",
  // Catalog expansion to 72 games (covers/<id>.png loads when present on disk;
  // the deterministic SVG fallback underneath keeps missing PNGs invisible).
  "sauerbraten", "assaultcube", "red-eclipse", "unvanquished", "thedarkmod",
  "librequake", "freedoom", "openarena", "warfork", "smokinguns",
  "zero-k",
  "megaglest", "beyond-all-reason", "wyrmsun", "globulation2",
  "wesnoth", "freecol", "triplea", "warmux", "crimson-fields", "ufoai",
  "unknown-horizons", "lincity-ng", "simutrans", "flightgear", "rigs-of-rods",
  "danger-from-the-deep", "cataclysm-bright-nights", "brogue-ce", "tome4",
  "the-mana-world", "stendhal", "naev", "oolite", "vega-strike",
  "speed-dreams", "trigger-rally", "stunt-rally", "blobby-volley-2",
  "ddnet", "aaaaxy", "tsc", "frogatto", "cdogs-sdl", "chromium-bsu",
  "astromenace", "the-powder-toy", "pingus", "frozen-bubble", "lbreakouthd",
  "stepmania", "pokerth",
  // Catalog expansion to 96 games (covers/<id>.png loads when present on disk;
  // the deterministic SVG fallback underneath keeps missing PNGs invisible).
  "mindustry", "space-station-14", "osu-lazer", "shapez", "hypersomnia",
  "angband", "sil-q", "ur-quan-masters", "cytopia", "opengolf",
  "tanks-of-freedom-2", "cubyz", "thrive", "freeorion", "openhv",
  "hedgewars", "opensoldat", "star-ruler-2", "opendungeons", "hyperrogue",
  "dust-racing-2d", "zaz", "egregoria", "performous",
]);

// Shared cover resolution used by BOTH the grid cards and the Big Picture hero
// banner: bundled local PNG first (when the id ships artwork in ui/covers/),
// then a real https cover URL when a manifest provides one, else null (callers
// fall back to the deterministic local SVG underneath).
export function resolveCoverImage(g) {
  if (!g) return null;
  if (LOCAL_COVER_IDS.has(g.id)) return `covers/${escapeHtml(g.id)}.png`;
  const coverUrl = g.cover_url || g.image || g.artwork_url || null;
  if (coverUrl && /^https:\/\//i.test(coverUrl)) return escapeHtml(coverUrl);
  return null;
}

// Artwork slot: local bundled cover first, then a real cover URL when a
// manifest provides one, and the deterministic local SVG otherwise.
// `priority` marks the first visible batch: eager decode + high fetch priority;
// every other card stays lazy/async so off-screen covers never block paint.
export function cardArtwork(g, priority = false) {
  const imgAttrs = priority
    ? 'loading="eager" decoding="async" fetchpriority="high"'
    : 'loading="lazy" decoding="async"';
  // Fallback sits underneath (absolute); the img layers on top and removes
  // itself on load error so art degrades gracefully when offline.
  const coverSrc = resolveCoverImage(g);
  if (coverSrc) {
    return `${fallbackCoverSvg(g)}<img src="${coverSrc}" alt="" ${imgAttrs} onerror="this.remove()" />`;
  }
  return fallbackCoverSvg(g);
}