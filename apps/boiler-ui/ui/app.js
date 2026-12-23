// OpenBoiler UI — vanilla JS over Tauri v2 IPC. All verification and
// install logic lives in boiler-core; this file only renders state.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const state = {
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
  gamepadActive: false,   // a controller was detected; drives the focus ring in normal mode too
  gameRunning: false,     // a launched game process is alive; pauses controller input (gamepad.js)
};

// gamepad.js reads this via `window.state`: top-level const/let bindings live
// in the global lexical scope and are NOT properties of window, so expose it
// explicitly for the controller layer (top-level function declarations need no
// export — they already land on window).
window.state = state;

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

const $ = (id) => document.getElementById(id);

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
  }[c]));
}

function formatBytes(n) {
  if (n == null) return "?";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let v = n, i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v.toFixed(v >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
}

function formatSpeed(bps) {
  if (!bps || bps <= 0) return "";
  return `${formatBytes(bps)}/s`;
}

// ETA/speed are only meaningful while a transfer is actively downloading; every
// other state (paused/verifying/extracting/done/error/cancelled) must never show
// stale "0 B · ETA 9662h" leftovers from the last live sample.
function jobIsDownloading(job) {
  return job.state === "active" || job.state === "downloading";
}

function formatEta(seconds, downloading = true) {
  if (!downloading || seconds == null || !isFinite(seconds)) return "";
  seconds = Math.max(0, Math.round(seconds));
  if (seconds < 60) return `${seconds}s`;
  const m = Math.floor(seconds / 60);
  if (m < 60) return `${m}m ${String(seconds % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}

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

// ---------- status banners (replace raw error toasts) ----------

let bannerSeq = 0;

function pushBanner(banner) {
  // Deduplicate identical active banners (same kind + title): a rapid-fire
  // action like launching a game must never stack multiple copies of the same
  // tip/error banner on top of each other.
  if (state.banners.some((b) => b.kind === banner.kind && b.title === banner.title)) return;
  const id = `banner-${++bannerSeq}`;
  state.banners.push({ id, ...banner });
  renderBanners();
}

function dismissBanner(id) {
  state.banners = state.banners.filter((b) => b.id !== id);
  renderBanners();
}

function clearBanners(kind) {
  state.banners = kind ? state.banners.filter((b) => b.kind !== kind) : [];
  renderBanners();
}

function renderBanners() {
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
function fallbackCoverSvg(game) {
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
function resolveCoverImage(g) {
  if (LOCAL_COVER_IDS.has(g.id)) return `covers/${escapeHtml(g.id)}.png`;
  const coverUrl = g.cover_url || g.image || g.artwork_url || null;
  if (coverUrl && /^https:\/\//i.test(coverUrl)) return escapeHtml(coverUrl);
  return null;
}

// ---------- game video trailers ----------

// Trailer metadata arrives from the manifest in two forms (see boiler-core's
// `Trailer` enum): a plain https URL string or `{ url, poster?, title? }`.
function trailerMeta(g) {
  const t = g && g.trailer;
  if (!t) return null;
  if (typeof t === "string") return { url: t, poster: null, title: "" };
  if (typeof t.url === "string" && t.url) {
    return { url: t.url, poster: typeof t.poster === "string" ? t.poster : null, title: typeof t.title === "string" ? t.title : "" };
  }
  return null;
}

// Smart multi-source trailer resolver. Returns null for anything that is not
// https or not a supported source (unknown hosts never get embedded):
//   - direct .mp4/.webm/.ogv/.m3u8        -> native HTML5 <video>
//   - YouTube / youtu.be / nocookie       -> youtube-nocookie.com embed
//   - Vimeo                               -> player.vimeo.com embed
//   - PeerTube (/w/<id>, /videos/watch/)  -> <origin>/videos/embed/<id>
//   - Internet Archive (/details/<id>)    -> archive.org/embed/<id>
function resolveTrailer(g) {
  const meta = trailerMeta(g);
  if (!meta || !/^https:\/\//i.test(meta.url)) return null;
  let u;
  try { u = new URL(meta.url); } catch (_) { return null; }
  const host = u.hostname.toLowerCase().replace(/^www\./, "");
  const path = u.pathname;
  // Direct / self-hosted video files.
  if (/\.(mp4|webm|ogv|m3u8)$/i.test(path)) {
    return { kind: "direct", src: meta.url, poster: meta.poster, title: meta.title, pageUrl: meta.url };
  }
  // YouTube (watch / short / embed links).
  if (host === "youtube.com" || host === "m.youtube.com" || host === "youtube-nocookie.com") {
    const id = path.startsWith("/watch") ? u.searchParams.get("v")
      : (path.match(/^\/(?:embed|shorts)\/([\w-]+)/) || [])[1];
    if (id && /^[\w-]{6,}$/.test(id)) {
      return { kind: "iframe", src: `https://www.youtube-nocookie.com/embed/${encodeURIComponent(id)}?rel=0&autoplay=1`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  if (host === "youtu.be") {
    const id = path.slice(1).split("/")[0];
    if (id && /^[\w-]{6,}$/.test(id)) {
      return { kind: "iframe", src: `https://www.youtube-nocookie.com/embed/${encodeURIComponent(id)}?rel=0&autoplay=1`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // Vimeo (/123456789).
  if (host === "vimeo.com") {
    const id = (path.match(/^\/(\d+)/) || [])[1];
    if (id) {
      return { kind: "iframe", src: `https://player.vimeo.com/video/${id}?autoplay=1`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // PeerTube instances (/w/<uuid-or-id>, /videos/watch/<id>, already-embedded).
  if (host !== "youtube.com" && host !== "vimeo.com") {
    const pt = path.match(/^\/(?:w|videos\/watch)\/([\w-]+)/) || path.match(/^\/videos\/embed\/([\w-]+)/);
    if (pt) {
      return { kind: "iframe", src: `${u.origin}/videos/embed/${encodeURIComponent(pt[1])}?autoplay=1`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // Internet Archive detail pages.
  if (host === "archive.org" || host.endsWith(".archive.org")) {
    const id = (path.match(/^\/details\/([^/]+)/) || [])[1];
    if (id) {
      return { kind: "iframe", src: `https://archive.org/embed/${encodeURIComponent(id)}`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  return null;
}

// Subtle catalog/library indicator for games with a playable video trailer.
// Only badges when the URL actually resolves to a supported source, so a dead
// or unknown link never promises playback.
function trailerBadge(g) {
  if (!g || !resolveTrailer(g)) return "";
  const title = trailerMeta(g)?.title;
  return `<span class="pill trailer-badge" title="${title ? escapeHtml(`Trailer: ${title}`) : "Has a video trailer"}">&#127916; Trailer</span>`;
}

// Click-to-play stage: nothing third-party loads until the user presses play.
function trailerStageHtml(g) {
  const tr = resolveTrailer(g);
  if (!tr) return "";
  const posterSrc = tr.poster && /^https:\/\//i.test(tr.poster) ? escapeHtml(tr.poster) : resolveCoverImage(g);
  const label = tr.title ? escapeHtml(tr.title) : "Watch Trailer";
  return `
    <div class="trailer-stage" id="trailer-stage">
      ${posterSrc ? `<img class="trailer-poster" src="${posterSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}
      <button class="trailer-play btn" id="trailer-play" type="button" title="Play the gameplay trailer in-app">&#9654; ${label}</button>
    </div>
    <div class="trailer-links">
      <a class="meta ext-link" href="${escapeHtml(tr.pageUrl)}" target="_blank" rel="noreferrer">Open Trailer in Browser &#8599;</a>
    </div>`;
}

// Mounts the resolved trailer into the stage (native <video> for direct files,
// sandboxed-ish iframe for embed providers). Returns false when unsupported.
function mountTrailer(g) {
  const tr = resolveTrailer(g);
  const stage = $("trailer-stage");
  if (!tr || !stage) return false;
  stopTrailerPlayback(); // idempotent: never stack two players
  let el;
  if (tr.kind === "direct") {
    el = document.createElement("video");
    el.controls = true;
    el.playsInline = true;
    el.preload = "metadata";
    el.autoplay = true;
    if (tr.poster) el.poster = tr.poster;
    el.src = tr.src;
  } else {
    el = document.createElement("iframe");
    el.src = tr.src;
    el.allow = "autoplay; fullscreen; picture-in-picture; encrypted-media";
    el.referrerPolicy = "strict-origin-when-cross-origin";
    el.title = tr.title || "Game trailer";
  }
  stage.innerHTML = "";
  stage.appendChild(el);
  return true;
}

// Closing the detail sheet must kill audio instantly: dropping the <video>/
// <iframe> node unloads whatever was playing.
function stopTrailerPlayback() {
  const stage = $("trailer-stage");
  if (!stage) return;
  const media = stage.querySelector("video, iframe");
  if (media) {
    if (media.tagName === "VIDEO") { try { media.pause(); } catch (_) { /* already stopped */ } }
    media.remove();
  }
}

// Gamepad/keyboard toggle used by gamepad.js [X]/[A]: starts the trailer for
// the open detail sheet when idle, stops playback (back to the poster stage)
// when something is playing. Returns false when the game has no trailer.
function toggleTrailerPlayback() {
  const stage = $("trailer-stage");
  if (!stage) return false;
  if (stage.querySelector("video, iframe")) { stopTrailerPlayback(); return true; }
  return mountTrailer(state.selectedGame);
}

// Artwork slot: local bundled cover first, then a real cover URL when a
// manifest provides one, and the deterministic local SVG otherwise.
// `priority` marks the first visible batch: eager decode + high fetch priority;
// every other card stays lazy/async so off-screen covers never block paint.
function cardArtwork(g, priority = false) {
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

function shelfCardHtml(g, priority) {
  return `
      <article class="card" data-game="${escapeHtml(g.id)}">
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

function denseRowHtml(g) {
  return `
      <div class="row" data-game="${escapeHtml(g.id)}">
        <div class="dense-art">${fallbackCoverSvg(g)}</div>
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
  const shelf = state.mode === "shelf";
  const html = [];
  for (let i = catalogBatchIndex; i < end; i++) {
    // The first 8 visible shelf cards get fetchpriority="high"; everything
    // else lazy-decodes. Dense rows use the inline SVG fallback only.
    const priority = shelf && i < 8;
    html.push(shelf ? shelfCardHtml(catalogBatchGames[i], priority) : denseRowHtml(catalogBatchGames[i]));
  }
  grid.insertAdjacentHTML("beforeend", html.join(""));
  wireCatalogCards([...grid.children].slice(catalogBatchIndex, end));
  catalogBatchIndex = end;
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
  grid.classList.toggle("grid", state.mode === "shelf");
  grid.classList.toggle("dense", state.mode !== "shelf");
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
}

function compatSummary(record) {
  const c = record.compat || {};
  const parts = [];
  if (c.umu_game_id) parts.push(`umu:${escapeHtml(c.umu_game_id)}`);
  if (c.store) parts.push(`store:${escapeHtml(c.store)}`);
  if (c.proton_pref) parts.push(`proton:${escapeHtml(c.proton_pref)}`);
  if (c.dxvk != null) parts.push(`dxvk:${c.dxvk ? "on" : "off"}`);
  if (c.vkd3d != null) parts.push(`vkd3d:${c.vkd3d ? "on" : "off"}`);
  return parts.length ? parts.join(" · ") : "none declared";
}

function metaFor(gameId) {
  const row = state.rows.find((r) => r.game_id === gameId);
  return (row && row.meta) || { favorite: false, hidden: false, tags: [], play_seconds: 0, last_played_unix: 0 };
}

// Human playtime for hero/library surfaces: "12.4 hrs" / "45 mins" / "< 1 min".
function formatPlaytimeShort(seconds) {
  const s = Number(seconds) || 0;
  if (s <= 0) return "";
  if (s < 3600) return `${Math.max(1, Math.round(s / 60))} mins`;
  return `${(s / 3600).toFixed(1)} hrs`;
}

// Relative "Last Played" label from a unix timestamp; "" when never played.
function formatLastPlayed(unixSeconds) {
  const ts = Number(unixSeconds) || 0;
  if (ts <= 0) return "";
  const deltaSec = Math.max(0, Math.floor(Date.now() / 1000) - ts);
  if (deltaSec < 90) return "just now";
  if (deltaSec < 5400) return `${Math.round(deltaSec / 60)} mins ago`;
  if (deltaSec < 172800) return `${Math.round(deltaSec / 3600)} hrs ago`;
  const days = Math.round(deltaSec / 86400);
  if (days < 30) return `${days} day${days === 1 ? "" : "s"} ago`;
  try {
    return new Date(ts * 1000).toLocaleDateString();
  } catch (_) {
    return "";
  }
}

function formatPlaytime(seconds) {
  if (!seconds) return "never played";
  const h = seconds / 3600;
  return h >= 1 ? `${h.toFixed(1)} h played` : `${Math.round(seconds / 60)} min played`;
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

// ---------- custom Collections / Shelves (localStorage-persisted) ----------
// User-defined shelves ("Couch Co-op", "Weekend Roguelikes", …) that group any
// catalog or library game by id. Pure UI-layer state: stored under one versioned
// localStorage key so it survives restarts without touching backend records.

const COLLECTIONS_KEY = "ogl.collections.v1";

function loadCollections() {
  try {
    const parsed = JSON.parse(localStorage.getItem(COLLECTIONS_KEY) || "null");
    if (!parsed || !Array.isArray(parsed.collections)) return [];
    // Defensive shape repair: only well-formed shelves are kept.
    return parsed.collections
      .filter((c) => c && typeof c.id === "string" && typeof c.name === "string")
      .map((c) => ({ id: c.id, name: c.name, games: Array.isArray(c.games) ? c.games.filter((g) => typeof g === "string") : [] }));
  } catch (_) { return []; }
}

function saveCollections() {
  try { localStorage.setItem(COLLECTIONS_KEY, JSON.stringify({ version: 1, collections: state.collections })); }
  catch (_) { /* storage blocked/full: shelves stay session-only */ }
}

function collectionById(id) {
  return state.collections.find((c) => c.id === id) || null;
}

function inCollection(gameId, colId) {
  const c = collectionById(colId);
  return !!c && c.games.includes(gameId);
}

function gameCollectionIds(gameId) {
  return state.collections.filter((c) => c.games.includes(gameId)).map((c) => c.id);
}

// Create a shelf (case-insensitive duplicate names are rejected). When gameId
// is given the new shelf starts out holding that game.
function createCollection(name, gameId = null) {
  const clean = String(name || "").trim();
  if (!clean) return null;
  if (state.collections.some((c) => c.name.toLowerCase() === clean.toLowerCase())) {
    toast(`Collection "${clean}" already exists`, "error");
    return null;
  }
  const col = { id: "col-" + Date.now().toString(36), name: clean, games: gameId ? [gameId] : [] };
  state.collections.push(col);
  saveCollections();
  renderAll();
  toast(`Created collection "${clean}"`, "success");
  return col;
}

function toggleGameInCollection(gameId, colId) {
  const col = collectionById(colId);
  if (!col) return;
  const i = col.games.indexOf(gameId);
  if (i >= 0) col.games.splice(i, 1); else col.games.push(gameId);
  saveCollections();
}

// Repopulate both Collection filter selects (Catalog + Library), preserving the
// current selection and dropping ids whose shelf was removed.
function renderCollectionFilterOptions() {
  const current = state.filters.collection;
  if (current && !collectionById(current)) {
    state.filters.collection = "";
    syncCollectionSelects();
  }
  for (const id of ["collection-filter", "lib-collection-filter"]) {
    const sel = $(id);
    if (!sel) continue;
    sel.innerHTML = '<option value="">All Collections</option>' +
      state.collections.map((c) => `<option value="${escapeHtml(c.id)}">${escapeHtml(c.name)}</option>`).join("");
    sel.value = state.filters.collection;
  }
}

function syncCollectionSelects() {
  for (const id of ["collection-filter", "lib-collection-filter"]) {
    const sel = $(id);
    if (sel) sel.value = state.filters.collection;
  }
}

// Small read-only shelf badges shown on Library rows.
function collectionChipsFor(gameId) {
  const cols = state.collections.filter((c) => c.games.includes(gameId));
  if (!cols.length) return "";
  return ` · shelves: ${cols.map((c) => escapeHtml(c.name)).join(", ")}`;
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

function libraryActions(gameId, extraButtons) {
  const meta = metaFor(gameId);
  return `
      <button class="btn secondary" data-fav="${escapeHtml(gameId)}" title="Toggle favorite">${meta.favorite ? "&#9733;" : "&#9734;"}</button>
      <button class="btn secondary" data-hide="${escapeHtml(gameId)}" title="Toggle hidden">${meta.hidden ? "Unhide" : "Hide"}</button>
      ${extraButtons}
      <button class="btn secondary" data-configure="${escapeHtml(gameId)}" title="Details / configure">Configure</button>
      <button class="btn secondary" data-desktop="${escapeHtml(gameId)}" title="Generate .desktop shortcut">Shortcut</button>`;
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
    ...installedVisible.map(({ record: r, health, profile, wine_prefix }) => {
      const meta = metaFor(r.game_id);
      // Trailer badge mirrors the catalog entry when this game exists there.
      const catGame = allGames().find((x) => x.id === r.game_id);
      return `
    <div class="row">
      <div class="grow">
        <h3>${escapeHtml(r.game_id)} ${meta.favorite ? "&#9733;" : ""} <span class="pill green">v${escapeHtml(r.version)}</span>
          <span class="pill" title="Runner profile">runner: ${escapeHtml(profile)}</span>
          ${health.healthy ? '<span class="pill green">&#x2713; integrity OK</span>' : '<span class="pill red">&#x26a0; repair needed</span>'}
          ${trailerBadge(catGame)}
        </h3>
        <div class="meta">source: ${escapeHtml(r.source_id)} · exec: ${escapeHtml(r.exec)} · blake3: ${escapeHtml((r.blake3 || "").slice(0, 16))}… · compat: ${compatSummary(r)}</div>
        <div class="meta">${formatPlaytime(meta.play_seconds)}${meta.last_played_unix > 0 ? ` · Last played ${escapeHtml(formatLastPlayed(meta.last_played_unix))}` : ""}${(meta.tags || []).length ? " · tags: " + meta.tags.map(escapeHtml).join(", ") : ""}${collectionChipsFor(r.game_id)}</div>
        ${wine_prefix ? `<div class="meta">prefix: ${escapeHtml(wine_prefix)}</div>` : ""}
        ${(health.issues || []).length ? `<div class="meta" style="color:var(--warn,#e0a030)">${health.issues.map(escapeHtml).join("<br/>")}</div>` : ""}
      </div>
      <button class="btn secondary" data-verify="${escapeHtml(r.game_id)}">Verify</button>
      <button class="btn secondary" data-dryrun="${escapeHtml(r.game_id)}" title="Show launch plan without spawning">Dry run</button>
      ${libraryActions(r.game_id, `
      <button class="btn secondary" data-snapexport="${escapeHtml(r.game_id)}" title="Export save snapshot zip">Snapshot</button>
      <button class="btn" data-launch="${escapeHtml(r.game_id)}">Launch</button>
      <button class="btn danger" data-uninstall="${escapeHtml(r.game_id)}">Uninstall</button>`)}
    </div>`;
    }),
    ...localRows.map((r) => `
    <div class="row">
      <div class="grow">
        <h3>${escapeHtml(r.game_id)} ${r.meta.favorite ? "&#9733;" : ""} <span class="pill amber" title="Locally imported">local · ${escapeHtml(r.kind)}</span></h3>
        <div class="meta">${escapeHtml(r.title)} · exec: ${escapeHtml(r.exec_path)}</div>
        <div class="meta">${formatPlaytime(r.meta.play_seconds)}${r.meta.last_played_unix > 0 ? ` · Last played ${escapeHtml(formatLastPlayed(r.meta.last_played_unix))}` : ""}${(r.meta.tags || []).length ? " · tags: " + r.meta.tags.map(escapeHtml).join(", ") : ""}${collectionChipsFor(r.game_id)}</div>
      </div>
      ${libraryActions(r.game_id, `
      <button class="btn" data-launch="${escapeHtml(r.game_id)}">Launch</button>
      <button class="btn danger" data-remove-local="${escapeHtml(r.game_id)}">Remove</button>`)}
    </div>`),
  ].join("");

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
}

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

// Big Picture focus transitions: remember what had DOM focus before a modal
// opens so closing it (button, backdrop click, or Escape/B) returns focus to
// the invoking element instead of dropping it on <body>.
let lastFocusedEl = null;

function showOverlay(id) {
  const overlay = $(id);
  if (overlay.classList.contains("hidden")) {
    lastFocusedEl = document.activeElement;
  }
  overlay.classList.remove("hidden");
}

function restoreOverlayFocus() {
  const el = lastFocusedEl;
  lastFocusedEl = null;
  if (el && typeof el.focus === "function" && document.contains(el)) {
    try { el.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  }
}

function openDetail(gameId) {
  const g = allGames().find((x) => x.id === gameId);
  if (!g) return;
  state.selectedGame = g;
  const host = hostTargetKey();
  const targetRows = Object.entries(g.targets || {}).map(([key, t]) => {
    // Never advertise a BLAKE3 digest we do not have: unverified/empty-digest
    // targets show an explicit marker instead of "?" or "Install (0 B)".
    const digestCell = t.blake3
      ? escapeHtml(t.blake3)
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

  // Steam-style hero sheet header: cover art (same resolution as grid cards),
  // favorite toggle, and playtime/last-played stats for installed games.
  const meta = metaFor(g.id);
  const owned = isInstalled(g.id) || isInLibrary(g.id);
  const heroCover = resolveCoverImage(g);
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

  // Click-to-play trailer stage (zero third-party scripts until pressed).
  const trailerHtml = trailerStageHtml(g);

  $("detail-panel").innerHTML = `
    <span class="close-x" id="detail-close">&#x2715;</span>
    ${heroCover ? `<img class="hero-cover" src="${escapeHtml(heroCover)}" alt="" loading="eager" decoding="async" onerror="this.remove()" />` : ""}
    <div class="hero-title-row">
      <h2>${escapeHtml(g.title)}</h2>
      ${owned ? `<button class="btn secondary hero-fav" id="detail-favorite" title="${meta.favorite ? "Remove from favorites" : "Add to favorites"}">${meta.favorite ? "&#9733; Favorited" : "&#9734; Favorite"}</button>` : ""}
    </div>
    ${heroStats}
    ${trailerHtml}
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
    </div>`;

  showOverlay("detail-overlay");
  $("detail-close").addEventListener("click", closeDetail);
  const trailerPlayBtn = $("trailer-play");
  if (trailerPlayBtn) trailerPlayBtn.addEventListener("click", () => mountTrailer(g));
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

// "Runners & Runtimes Quick Setup Guide" modal: live Detected / Not Installed
// badges plus what each runtime unlocks and where to get it (official HTTPS
// links routed through the validated open_external_url gate).
async function openRunnerGuideModal() {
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
  $("guide-close").addEventListener("click", closeDetail);
}

function renderRunnerGuideRows(caps) {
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

// ---------- toasts ----------

// Unified toast center: bottom-right on desktop, top-right above the Big
// Picture glyph bar in BP mode. Identical messages within a short window are
// deduped (counter badge) instead of stacking; toasts auto-dismiss with a
// slide-out animation and can be clicked away early.
const TOAST_DEDUPE_MS = 2500;
let lastToast = { message: "", at: 0, el: null };

function toast(message, kind = "") {
  const host = $("toasts");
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

function dismissToast(el) {
  if (!el || !el.isConnected || el.classList.contains("out")) return;
  el.classList.add("out");
  setTimeout(() => el.remove(), 320);
  if (lastToast.el === el) lastToast = { message: "", at: 0, el: null };
}

// Public for gamepad.js so controller connect/disconnect notices flow through
// the same toast center instead of a separate host.
window.toast = toast;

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

// ---------- settings view ----------

async function renderSettings() {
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
async function renderRunnerGuideSection() {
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

async function renderTorrentSettings() {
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

function applyAppearance() {
  const s = state.settings || {};
  document.body.dataset.theme = s.theme || "dark";
  document.body.dataset.density = s.density || "comfortable";
}

async function saveSettingsForm(patch) {
  try {
    state.settings = { ...(state.settings || {}), ...patch };
    await invoke("save_settings", { settings: state.settings });
    applyAppearance();
    toast("Settings saved", "success");
  } catch (e) { toast(String(e), "error"); }
}

async function runPreflight() {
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

async function exportDiagnostics() {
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
function runSelfCheck() {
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

function renderSelfCheck(rows) {
  $("selfcheck-results").innerHTML = rows.map(([name, ok, detail]) => `
    <div class="row"><div class="grow"><h3>${escapeHtml(name)}</h3><div class="meta">${escapeHtml(detail || "")}</div></div>
    ${ok ? '<span class="pill green">&#x2713; ok</span>' : '<span class="pill amber">&#x26a0; note</span>'}</div>`).join("");
}

function switchView(view) {
  state.view = view;
  // The quick filter ribbon only exists in the catalog: leaving it always drops
  // ribbon focus so card navigation resumes immediately.
  if (view !== "catalog") state.bpRibbonFocus = false;
  renderAll();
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

const BP_VIEWS = ["catalog", "library", "downloads"];

function bpFocusedGame() {
  return catalogBatchGames[state.bpFocusIndex] || null;
}

// Scroll behavior honoring the user's reduced-motion preference: smooth focus
// scrolling for everyone else, instant jumps when `prefers-reduced-motion` is on.
function uiScrollBehavior() {
  try {
    return window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth";
  } catch (_) { return "smooth"; }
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
    focused.scrollIntoView({ block: "nearest", inline: "nearest", behavior: uiScrollBehavior() });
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

// Wide 16:9 hero focus banner for the currently selected (focused) game. Uses
// the SAME cover resolution as the grid cards (`resolveCoverImage`: bundled
// covers/<id>.png first, remote https URL second), layered over a subtle blurred
// backdrop of the focused game's art, with prominent [A] Install/Play and
// [Y] Details buttons right inside the hero card.
function renderBigPictureHero() {
  const hero = $("bp-hero");
  if (!hero) return;
  const g = state.bigPicture ? bpFocusedGame() : null;
  if (!g) { hero.classList.add("hidden"); hero.innerHTML = ""; return; }
  const coverSrc = resolveCoverImage(g);
  // Crisp 16:9 art on top + blurred, scaled backdrop underneath (SVG fallback
  // when no real artwork exists). Both imgs remove themselves on load error.
  const art = coverSrc
    ? `<img class="bp-hero-backdrop" src="${coverSrc}" alt="" aria-hidden="true" loading="eager" decoding="async" onerror="this.remove()" />
       <img class="bp-hero-art" src="${coverSrc}" alt="" loading="eager" decoding="async" onerror="this.remove()" />`
    : fallbackCoverSvg(g);
  const launchable = isInstalled(g.id) || isInLibrary(g.id);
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
  hero.innerHTML = `
    <div class="bp-hero-inner">
      ${art}
      <div class="bp-hero-info">
        <h1>${escapeHtml(g.title)}</h1>
        <div class="bp-hero-pills">
          <span class="pill" title="Catalog version">v${escapeHtml(g.version)}</span>
          <span class="pill" title="Feed source">${escapeHtml(g.source_id)}</span>
          ${licensePill}${controllerPill}${statusPill}${playPill}
        </div>
        <div>${(g.tags || []).slice(0, 4).map((t) => `<span class="tag">${escapeHtml(t)}</span>`).join("")}</div>
        <div class="bp-hero-actions">
          <button type="button" class="btn bp-hero-btn" data-bp-hero="activate"><b class="glyph-key glyph-a">[A]</b> ${launchable ? "Play" : "Install"}</button>
          <button type="button" class="btn secondary bp-hero-btn" data-bp-hero="favorite"><b class="glyph-key glyph-x">[X]</b> ${meta.favorite ? "Unfavorite" : "Favorite"}</button>
          <button type="button" class="btn secondary bp-hero-btn" data-bp-hero="details"><b class="glyph-key glyph-y">[Y]</b> Details</button>
        </div>
      </div>
    </div>`;
  hero.querySelectorAll("[data-bp-hero]").forEach((btn) => btn.addEventListener("click", () => {
    if (btn.dataset.bpHero === "activate") activateBpFocus();
    else if (btn.dataset.bpHero === "favorite") toggleFavoriteGame(g.id);
    else detailsBpFocus();
  }));
  hero.classList.remove("hidden");
}

// Shared favorite toggle used by the hero [X] pill, the controller X button and
// any other surface: flips the flag, refreshes library state, re-renders.
async function toggleFavoriteGame(gameId) {
  const meta = metaFor(gameId);
  try {
    await invoke("set_favorite", { gameId, favorite: !meta.favorite });
    await refreshInstalled();
    renderAll();
    toast(meta.favorite ? `Removed ${gameId} from favorites` : `Added ${gameId} to favorites`, "success");
  } catch (_) { /* backend unavailable (plain browser dev) */ }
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
  $("bp-glyphbar").classList.toggle("hidden", !on);
  if (on) renderGlyphBar();
  if (syncNative) {
    try { await invoke("set_big_picture", { enabled: on }); } catch (_) { /* dev/headless */ }
  }
  closeQuickOverlay();
  // Fresh Big Picture session: park the focus ring on the first visible card so
  // D-Pad / stick input moves visibly from the very first press. Leaving BP mode
  // also drops any ribbon focus so desktop navigation starts clean.
  if (entering) { state.bpFocusIndex = 0; state.bpRibbonFocus = false; state.bpRibbonIndex = 0; }
  if (!on) state.bpRibbonFocus = false;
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

// Cycle Catalog → Library → Downloads (LB / RB on the controller).
function cycleBpView(dir) {
  const i = BP_VIEWS.indexOf(state.view);
  const next = BP_VIEWS[(Math.max(0, i) + dir + BP_VIEWS.length) % BP_VIEWS.length];
  switchView(next);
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

// ---------- settings collapsible sections (persisted) ----------

for (const section of document.querySelectorAll(".settings-section")) {
  const key = `ogl.settings.section.${section.dataset.settingsSection}`;
  try {
    const saved = localStorage.getItem(key);
    if (saved !== null) section.open = saved === "1";
  } catch { /* storage unavailable */ }
  section.addEventListener("toggle", () => {
    try { localStorage.setItem(key, section.open ? "1" : "0"); } catch { /* ignore */ }
  });
}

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

$("paths-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await saveSettingsForm({ games_root: $("set-games-root").value.trim() || null, legacy_ogl_fallback: $("set-legacy-fallback").checked });
});

$("appearance-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  await saveSettingsForm({ theme: $("set-theme").value, density: $("set-density").value });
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

document.addEventListener("keydown", (e) => {
  const typing = ["INPUT", "TEXTAREA"].includes(document.activeElement?.tagName);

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

(async function init() {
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
  try { if (await invoke("big_picture_active")) await setBigPicture(true, false); } catch (_) { /* older backend */ }
  // First paint happens NOW: app shell + first batch of catalog cards from the
  // bundled seed. The heavy work that used to block startup — per-game library
  // verification and the OS install-location sweep behind "▶ Play (Detected)"
  // badges, plus runner capability detection — runs after paint and updates
  // badges smoothly when it lands.
  renderAll();
  refreshInstalled().then(() => renderAll());
  invoke("runner_capabilities").then((caps) => { state.runnerCaps = caps || []; }).catch(() => {});
  refreshQueue(); // non-blocking; keeps the header badge in sync after restarts
  refreshCatalogs(); // non-blocking; bundled seed renders offline, remote sources may fail gracefully
})();
