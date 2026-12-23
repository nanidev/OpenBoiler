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
  lastBpHeroId: null,     // game id currently shown in the Big Picture hero (drives swap animation)
  gamepadActive: false,   // a controller was detected; drives the focus ring in normal mode too
  gameRunning: false,     // a launched game process is alive; pauses controller input (gamepad.js)
};

// gamepad.js and other modules read this via `window.state`: ES module
// bindings are NOT global properties, so expose it explicitly for anything
// that still reaches through the window object.
window.state = state;

// Late-bound app actions: app.js registers its orchestrator functions here at
// startup so leaf modules (collections, settings) can trigger full refreshes
// without circular imports.
export const actions = {
  refreshInstalled: null, // () => Promise<void> — reload installed/library/rows state
  renderAll: null,        // () => void — re-render the active view
  closeDetail: null,      // () => void — close the Game Detail / drawer overlay
};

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