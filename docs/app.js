/* OpenBoiler GitHub Pages site — zero dependencies, runs fully offline. */
"use strict";

// ============================================================================
// CONFIG — single source of truth for every repository link on this site.
// ============================================================================
const REPO_URL = "https://github.com/nanidev/OpenBoiler";
const RELEASES_URL = `${REPO_URL}/releases/latest`;

// ============================================================================
// Real data from spec/bundled-seed.json (bundled offline FOSS seed catalog).
// ============================================================================
const SEED_GAMES = [
  { id: "teeworlds", title: "Teeworlds", version: "0.7.5", tags: ["fps", "multiplayer", "2d"], license: "Zlib", sizeBytes: 10255484 },
  { id: "minetest", title: "Luanti (formerly Minetest)", version: "5.18.1", tags: ["sandbox", "voxel", "multiplayer"], license: "LGPL-2.1-or-later", sizeBytes: 17822232 },
  { id: "super-tux-kart", title: "Super Tux Kart", version: "1.5", tags: ["racing", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 922430727 },
  { id: "xonotic", title: "Xonotic", version: "0.8.6", tags: ["fps", "multiplayer", "arena"], license: "GPL-2.0-or-later", sizeBytes: 1238439495 },
  { id: "openttd", title: "OpenTTD", version: "16.0", tags: ["simulation", "strategy", "management"], license: "GPL-2.0-or-later", sizeBytes: 11807788 },
  { id: "warzone-2100", title: "Warzone 2100", version: "4.7.0", tags: ["rts", "strategy", "sci-fi"], license: "GPL-3.0-or-later", sizeBytes: 392936210 },
  { id: "shattered-pixel-dungeon", title: "Shattered Pixel Dungeon", version: "4.0.4", tags: ["roguelike", "dungeon-crawler", "rpg"], license: "GPL-3.0-or-later", sizeBytes: 108805052 },
  { id: "endless-sky", title: "Endless Sky", version: "0.11.4", tags: ["space-sim", "rpg", "open-universe"], license: "GPL-3.0-or-later", sizeBytes: 370965835 },
  { id: "unciv", title: "Unciv", version: "5.0.8", tags: ["strategy", "4x", "turn-based"], license: "GPL-3.0-or-later", sizeBytes: 105202601 },
  { id: "cataclysm-dda", title: "Cataclysm: Dark Days Ahead", version: "0.I-1", tags: ["roguelike", "survival", "tiles"], license: "CC-BY-SA-3.0 / GPL-2.0-or-later", sizeBytes: 197868233 },
  { id: "flare", title: "Flare (Empyrean Campaign)", version: "1.15", tags: ["rpg", "action", "isometric"], license: "GPL-3.0-or-later", sizeBytes: 643027649 },
  { id: "0ad", title: "0 A.D.", version: "0.28.0", tags: ["rts", "strategy", "historical"], license: "GPL-2.0-or-later", sizeBytes: 1820944888 },
  { id: "veloren", title: "Veloren", version: "0.18.0", tags: ["rpg", "voxel", "multiplayer"], license: "GPL-3.0-or-later", sizeBytes: 464592174 },
  { id: "freeciv", title: "FreeCiv", version: "3.2.7", tags: ["strategy", "4x", "turn-based"], license: "GPL-2.0-or-later", sizeBytes: 80992760 },
  { id: "pioneer", title: "Pioneer", version: "20260907", tags: ["space-sim", "exploration", "open-universe"], license: "GPL-2.0-or-later", sizeBytes: 779336260 },
  { id: "widelands", title: "Widelands", version: "1.3.1", tags: ["rts", "strategy", "colony-sim"], license: "GPL-2.0-or-later", sizeBytes: 475978232 },
  { id: "supertux", title: "SuperTux", version: "0.7.0.1", tags: ["platformer", "2d", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 317316958 },
  { id: "openra", title: "OpenRA", version: "release-20250330", tags: ["rts", "strategy", "remake"], license: "GPL-3.0-or-later", sizeBytes: 73079233 },
  { id: "openra-modpacks", title: "OpenRA Modpacks", version: "release-20250330", tags: ["rts", "strategy", "modpack"], license: "GPL-3.0-or-later", sizeBytes: 55323128 },
  { id: "dcss", title: "Dungeon Crawl Stone Soup (Tiles)", version: "0.35.0", tags: ["roguelike", "dungeon-crawler", "tiles"], license: "GPL-2.0-or-later", sizeBytes: 27388378 },
  { id: "sauerbraten", title: "Cube 2: Sauerbraten", version: "20210228", tags: ["fps", "multiplayer", "arena"], license: "Zlib", sizeBytes: 0 },
  { id: "assaultcube", title: "AssaultCube", version: "1.3.0.2", tags: ["fps", "multiplayer", "arena"], license: "Zlib", sizeBytes: 52071427 },
  { id: "red-eclipse", title: "Red Eclipse", version: "2.0.0", tags: ["fps", "multiplayer", "arena"], license: "Zlib", sizeBytes: 967974793 },
  { id: "unvanquished", title: "Unvanquished", version: "0.56.2", tags: ["fps", "multiplayer", "sci-fi"], license: "GPL-2.0-or-later", sizeBytes: 626828717 },
  { id: "thedarkmod", title: "The Dark Mod", version: "2.13", tags: ["fps", "stealth", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "librequake", title: "LibreQuake (with vkQuake engine)", version: "0.09-beta", tags: ["fps", "retro", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 7745822 },
  { id: "freedoom", title: "Freedoom (with dsda-doom engine)", version: "0.13.0", tags: ["fps", "retro", "single-player"], license: "BSD-3-Clause / GPL-2.0-or-later", sizeBytes: 19765752 },
  { id: "openarena", title: "OpenArena", version: "0.8.8", tags: ["fps", "multiplayer", "arena"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "warfork", title: "Warfork", version: "2.16.0", tags: ["fps", "multiplayer", "arena"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "smokinguns", title: "Smokin' Guns", version: "1.1", tags: ["fps", "multiplayer", "western"], license: "GPL-2.0-or-later", sizeBytes: 417984025 },
  { id: "megaglest", title: "MegaGlest", version: "3.13.0", tags: ["rts", "strategy", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 366454181 },
  { id: "zero-k", title: "Zero-K", version: "113.0", tags: ["rts", "strategy", "sci-fi"], license: "GPL-2.0-or-later", sizeBytes: 7611904 },
  { id: "beyond-all-reason", title: "Beyond All Reason", version: "1.2988.0", tags: ["rts", "strategy", "sci-fi"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "wyrmsun", title: "Wyrmsun", version: "5.3.6", tags: ["rts", "strategy", "fantasy"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "globulation2", title: "Globulation 2", version: "0.9.4.4", tags: ["rts", "strategy", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 14079010 },
  { id: "wesnoth", title: "Battle for Wesnoth", version: "1.18.1", tags: ["strategy", "turn-based", "fantasy"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "freecol", title: "FreeCol", version: "1.2.0", tags: ["strategy", "turn-based", "colonization"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "triplea", title: "TripleA", version: "2026-12.16.15931", tags: ["strategy", "turn-based", "wargame"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "warmux", title: "Warmux", version: "12.02", tags: ["strategy", "turn-based", "artillery"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "crimson-fields", title: "Crimson Fields", version: "0.4.9", tags: ["strategy", "turn-based", "tactical"], license: "GPL-2.0-or-later", sizeBytes: 1501491 },
  { id: "ufoai", title: "UFO: Alien Invasion", version: "2.5.2", tags: ["strategy", "tactical", "sci-fi"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "unknown-horizons", title: "Unknown Horizons", version: "2019.1", tags: ["strategy", "city-builder", "simulation"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "lincity-ng", title: "Lincity-NG", version: "2.15.0", tags: ["city-builder", "simulation", "strategy"], license: "GPL-2.0-or-later", sizeBytes: 51501019 },
  { id: "simutrans", title: "Simutrans", version: "124.4", tags: ["simulation", "management", "transport"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "flightgear", title: "FlightGear", version: "2024.1.8", tags: ["simulation", "flight", "open-universe"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "rigs-of-rods", title: "Rigs of Rods", version: "2026.01", tags: ["simulation", "racing", "physics"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "danger-from-the-deep", title: "Danger from the Deep", version: "0.3.0", tags: ["simulation", "submarine", "wwii"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "cataclysm-bright-nights", title: "Cataclysm: Bright Nights", version: "0.14.0", tags: ["roguelike", "rpg", "survival"], license: "Apache-2.0 / CC-BY-SA-3.0", sizeBytes: 354104435 },
  { id: "brogue-ce", title: "Brogue (Community Edition)", version: "1.16", tags: ["roguelike", "rpg", "single-player"], license: "CC-BY-SA-3.0 / BSD-2-Clause", sizeBytes: 8505190 },
  { id: "tome4", title: "Tales of Maj'Eyal", version: "1.7.6", tags: ["roguelike", "rpg", "fantasy"], license: "CC-BY-SA-3.0 / GPL-3.0-or-later", sizeBytes: 553505532 },
  { id: "the-mana-world", title: "The Mana World", version: "0.8.0", tags: ["rpg", "mmorpg", "2d"], license: "GPL-2.0-or-later", sizeBytes: 30845432 },
  { id: "stendhal", title: "Stendhal", version: "1.0", tags: ["rpg", "mmorpg", "2d"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "naev", title: "Naev", version: "0.12.6", tags: ["space-sim", "rpg", "trading"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "oolite", title: "Oolite", version: "1.92.1", tags: ["space-sim", "trading", "sci-fi"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "vega-strike", title: "Vega Strike", version: "0.9.1", tags: ["space-sim", "trading", "sci-fi"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "speed-dreams", title: "Speed Dreams", version: "2.3.0", tags: ["racing", "simulation", "motorsport"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "trigger-rally", title: "Trigger Rally", version: "0.6.6", tags: ["racing", "arcade", "rally"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "stunt-rally", title: "Stunt Rally", version: "2.7", tags: ["racing", "arcade", "rally"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "blobby-volley-2", title: "Blobby Volley 2", version: "1.0.3", tags: ["sports", "arcade", "2d"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "ddnet", title: "DDNet (DDraceNetwork)", version: "20.2.1", tags: ["platformer", "co-op", "multiplayer"], license: "MIT / Zlib", sizeBytes: 63834411 },
  { id: "aaaaxy", title: "AAAAXY", version: "1.8.34", tags: ["puzzle", "platformer", "single-player"], license: "Apache-2.0 / BSD-3-Clause", sizeBytes: 43609635 },
  { id: "tsc", title: "The Secret Chronicles of Dr. M.", version: "2.2.0", tags: ["platformer", "co-op", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "frogatto", title: "Frogatto & Friends", version: "1.3.2", tags: ["platformer", "action", "single-player"], license: "CC-BY-SA-3.0 / GPL-3.0-or-later", sizeBytes: 0 },
  { id: "cdogs-sdl", title: "C-Dogs SDL", version: "2.5.0", tags: ["top-down", "action", "co-op"], license: "GPL-3.0-or-later", sizeBytes: 34071179 },
  { id: "chromium-bsu", title: "Chromium B.S.U.", version: "0.9.15.1", tags: ["arcade", "shmup", "single-player"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "astromenace", title: "AstroMenace", version: "1.4.2", tags: ["shmup", "arcade", "space-sim"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "the-powder-toy", title: "The Powder Toy", version: "98.1", tags: ["sandbox", "simulation", "physics"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "pingus", title: "Pingus", version: "0.7.7", tags: ["puzzle", "strategy", "lemmings-like"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "frozen-bubble", title: "Frozen Bubble", version: "2.2.1", tags: ["puzzle", "arcade", "sports"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "lbreakouthd", title: "LBreakoutHD", version: "1.1.9", tags: ["arcade", "breakout", "single-player"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "stepmania", title: "StepMania", version: "5.1.0-alpha2", tags: ["rhythm", "arcade", "music"], license: "MIT", sizeBytes: 72749379 },
  { id: "pokerth", title: "PokerTH", version: "2.1.12", tags: ["board", "cards", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 294512679 },
  { id: "mindustry", title: "Mindustry", version: "160.9", tags: ["tower-defense", "automation", "rts"], license: "GPL-3.0-or-later", sizeBytes: 88584607 },
  { id: "space-station-14", title: "Space Station 14", version: "0.41.1", tags: ["sandbox", "multiplayer", "sci-fi"], license: "GPL-3.0-or-later", sizeBytes: 85785285 },
  { id: "osu-lazer", title: "osu! (lazer)", version: "2026.1215.0", tags: ["rhythm", "arcade", "multiplayer"], license: "MIT / CC-BY-NC-ND-4.0", sizeBytes: 191388152 },
  { id: "shapez", title: "shapez", version: "1.5.1", tags: ["puzzle", "automation", "sandbox"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "hypersomnia", title: "Hypersomnia", version: "4.5.0", tags: ["fps", "retro", "boomer-shooter"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "angband", title: "Angband", version: "4.2.6", tags: ["roguelike", "dungeon-crawler", "fantasy"], license: "BSD-3-Clause", sizeBytes: 24575817 },
  { id: "sil-q", title: "Sil-Q", version: "1.5.0", tags: ["roguelike", "dungeon-crawler", "single-player"], license: "BSD-2-Clause", sizeBytes: 6690047 },
  { id: "ur-quan-masters", title: "Ur-Quan Masters HD (MegaMod)", version: "0.8.5", tags: ["adventure", "space-sim", "platformer"], license: "GPL-2.0-or-later", sizeBytes: 47341276 },
  { id: "cytopia", title: "Cytopia", version: "0.2.1", tags: ["city-builder", "strategy", "pixel-graphics"], license: "GPL-3.0-or-later", sizeBytes: 46129546 },
  { id: "opengolf", title: "OpenGolf", version: "20240318", tags: ["golf", "sports", "minigolf"], license: "MIT", sizeBytes: 0 },
  { id: "tanks-of-freedom-2", title: "Tanks of Freedom II", version: "1.0.8", tags: ["turn-based", "strategy", "tactical"], license: "Proprietary (source-available)", sizeBytes: 0 },
  { id: "cubyz", title: "Cubyz", version: "0.5.0", tags: ["sandbox", "voxel", "multiplayer"], license: "GPL-3.0-or-later", sizeBytes: 121227545 },
  { id: "thrive", title: "Thrive", version: "2.0.0", tags: ["simulation", "evolution", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 621876258 },
  { id: "freeorion", title: "FreeOrion", version: "0.5.1.2", tags: ["4x", "strategy", "space-sim"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "openhv", title: "OpenHV", version: "20250725", tags: ["rts", "strategy", "remake"], license: "GPL-2.0-or-later", sizeBytes: 151927007 },
  { id: "hedgewars", title: "Hedgewars", version: "1.0.3", tags: ["strategy", "artillery", "multiplayer"], license: "GPL-2.0-or-later", sizeBytes: 0 },
  { id: "opensoldat", title: "OpenSoldat", version: "1.8.0", tags: ["fps", "2d", "multiplayer"], license: "MIT", sizeBytes: 215646650 },
  { id: "star-ruler-2", title: "Star Ruler 2 (source)", version: "20231118", tags: ["4x", "strategy", "space-sim"], license: "Proprietary (source-available)", sizeBytes: 0 },
  { id: "opendungeons", title: "OpenDungeons", version: "0.7.1", tags: ["rts", "dungeon-keeper-like", "strategy"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "hyperrogue", title: "HyperRogue", version: "13.1q", tags: ["roguelike", "puzzle", "non-euclidean"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "dust-racing-2d", title: "Dust Racing 2D", version: "2.2.0", tags: ["racing", "top-down", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 5662544 },
  { id: "zaz", title: "Zaz", version: "1.0.1", tags: ["puzzle", "ball-sorting", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 0 },
  { id: "egregoria", title: "Egregoria", version: "0.6.2", tags: ["platformer", "metroidvania", "single-player"], license: "GPL-3.0-or-later", sizeBytes: 25332155 },
  { id: "performous", title: "Performous", version: "1.3.1", tags: ["rhythm", "music", "party"], license: "GPL-2.0-or-later", sizeBytes: 81982556 },
];

// Real schema shape from spec/repo-v1.json (placeholders kept as-is).
const REPO_V1_SCHEMA = `{
  "version": 1,
  "source_id": "community-oss",
  "name": "Community Open-Source Mirror",
  "pubkey_ed25519": "<base64-32-byte-pubkey>",
  "signature": "<base64-ed25519-signature-over-canonical-manifest-json-excluding-this-field>",
  "games": [
    {
      "id": "open-arena-x",
      "title": "OpenArena X",
      "version": "1.4.2",
      "tags": ["fps", "multiplayer"],
      "save_paths": ["saves"],
      "targets": {
        "windows-x86_64": {
          "url": "https://mirror.example.org/open-arena-x-1.4.2-win64.zip",
          "size": 540000000,
          "blake3": "<lowercase-hex-blake3-of-archive>",
          "archive": "zip",
          "exec": "OpenArenaX.exe",
          "args": []
        }
      }
    }
  ]
}`;

// ============================================================================
// Helpers
// ============================================================================
const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

function formatSize(bytes) {
  if (!bytes) return "—";
  const mb = bytes / (1024 * 1024);
  return mb >= 1000 ? (mb / 1024).toFixed(1) + " GB" : Math.max(1, Math.round(mb)) + " MB";
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// Deterministic per-game SVG cover art (same spirit as the app's offline fallback art).
function gameArtSvg(game) {
  let h = 0;
  for (const ch of game.id) h = (h * 31 + ch.charCodeAt(0)) >>> 0;
  const hueA = h % 360;
  const hueB = (hueA + 70) % 360;
  const cx = 40 + (h % 80);
  return `<svg class="demo-art art-fallback" viewBox="0 0 160 90" role="img" aria-label="" preserveAspectRatio="xMidYMid slice">` +
    `<defs><linearGradient id="g-${game.id}" x1="0" y1="0" x2="1" y2="1">` +
    `<stop offset="0" stop-color="hsl(${hueA},45%,26%)"/><stop offset="1" stop-color="hsl(${hueB},55%,14%)"/>` +
    `</linearGradient></defs>` +
    `<rect width="160" height="90" fill="url(#g-${game.id})"/>` +
    `<circle cx="${cx}" cy="38" r="26" fill="hsl(${hueA},70%,55%)" opacity="0.28"/>` +
    `<circle cx="${160 - cx}" cy="70" r="34" fill="hsl(${hueB},70%,60%)" opacity="0.18"/>` +
    `<text x="12" y="58" font-family="Segoe UI,system-ui,sans-serif" font-size="30" font-weight="800" fill="#e9eef6" opacity="0.9">${escapeHtml(game.title.charAt(0))}</text>` +
    `</svg>`;
}

// Bundled seed games ship official 16:9 cover PNGs in docs/assets/covers/
// (same files as apps/boiler-ui/ui/covers/). The SVG fallback sits underneath
// and the real cover layers on top, removing itself on load error so a missing
// file degrades gracefully — same layering as the desktop app. All 96 bundled
// games now ship local cover artwork.
const GAMES_WITHOUT_BUNDLED_COVERS = new Set();
const LOCAL_COVER_IDS = new Set(SEED_GAMES.filter((g) => !GAMES_WITHOUT_BUNDLED_COVERS.has(g.id)).map((g) => g.id));

// One persistent capture-phase listener degrades failed cover PNGs (the SVG
// fallback underneath shows through). Unlike inline onerror attributes, this
// survives every catalog re-render and never races hover/layer-promotion
// repaints — a loaded 16:9 cover can never be "reset" to the letter art.
document.addEventListener(
  "error",
  (e) => {
    const t = e.target;
    if (t && t.tagName === "IMG" && t.closest(".demo-art-slot, .demo-thumb")) t.remove();
  },
  true
);

function gameArt(game) {
  const svg = gameArtSvg(game);
  if (!LOCAL_COVER_IDS.has(game.id)) return svg;
  return `<div class="demo-art-slot">${svg}<img src="./assets/covers/${escapeHtml(game.id)}.png" alt="" loading="lazy"></div>`;
}

// Small dense-row cover thumbnail (real PNG over the deterministic SVG).
function gameThumb(game) {
  return `<span class="demo-thumb">${gameArtSvg(game)}${LOCAL_COVER_IDS.has(game.id) ? `<img src="./assets/covers/${escapeHtml(game.id)}.png" alt="" loading="lazy">` : ""}</span>`;
}

// ============================================================================
// Config wiring (everything derives from the single REPO_URL constant above)
// ============================================================================
function detectOS() {
  const ua = navigator.userAgent || "";
  if (/Windows/i.test(ua)) return "Windows";
  if (/Macintosh|Mac OS X/i.test(ua)) return "macOS";
  if (/Linux|X11/i.test(ua)) return "Linux";
  return null;
}

function wireConfig() {
  const download = document.getElementById("cta-download-hero");
  if (download) {
    download.href = RELEASES_URL;
    const os = detectOS();
    if (os) download.textContent = `Download for ${os}`;
  }
  const footerLinks = { "cta-repo": REPO_URL, "foot-repo": REPO_URL, "foot-releases": `${REPO_URL}/releases/latest`, "foot-issues": `${REPO_URL}/issues` };
  for (const [id, href] of Object.entries(footerLinks)) {
    const el = document.getElementById(id);
    if (el) el.href = href;
  }
}

// ============================================================================
// Interactive app showcase: catalog / library / downloads + Add Source modal
// ============================================================================
function renderCatalog() {
  const host = $("#demo-catalog");
  if (!host) return;
  host.innerHTML = SEED_GAMES.map((g) => `
    <article class="demo-card">
      ${gameArt(g)}
      <div class="demo-card-body">
        <h4>${escapeHtml(g.title)}</h4>
        <span class="meta">v${escapeHtml(g.version)} · ${formatSize(g.sizeBytes)} · ${escapeHtml(g.license)}</span>
        <div class="demo-tags">${g.tags.map((t) => `<span class="tag">${escapeHtml(t)}</span>`).join("")}</div>
      </div>
    </article>`).join("");
}

function renderLibrary() {
  const host = $("#demo-library");
  if (!host) return;
  const installed = [SEED_GAMES[0], SEED_GAMES[4]]; // Teeworlds, OpenTTD
  host.innerHTML = installed.map((g) => `
    <div class="demo-row">
      ${gameThumb(g)}
      <div class="grow"><h4>${escapeHtml(g.title)}</h4><span class="meta">v${escapeHtml(g.version)} · verified ✓</span></div>
      <span class="pill green frosted">&#x2713; Installed</span>
      <span class="btn secondary" aria-hidden="true">Play</span>
    </div>`).join("") + `
    <div class="demo-row">
      ${gameThumb(SEED_GAMES[3])}
      <div class="grow"><h4>${escapeHtml(SEED_GAMES[3].title)}</h4><span class="meta">v${escapeHtml(SEED_GAMES[3].version)} · ${formatSize(SEED_GAMES[3].sizeBytes)}</span></div>
      <span class="pill amber frosted">&#x21e9; Downloading</span>
    </div>`;
}

// One-shot pop on the Downloads badge (sleek at rest; animates only on click/Install).
function popBadge() {
  const badge = $("#demo-badge");
  if (!badge) return;
  badge.classList.remove("pop");
  void badge.offsetWidth; // restart the animation even if it just ran
  badge.classList.add("pop");
}

// Console-style bottom activity bar (mirrors the desktop app's persistent
// footer bar): live phase + speed while downloading, indeterminate pulse
// while verifying / extracting. Clicking it jumps straight to the Downloads tab.
function initDemoFooterBar(selectView) {
  const bar = $("#demo-footer-bar");
  if (!bar) return;
  bar.addEventListener("click", () => selectView("downloads"));
}

// Downloads queue simulation: Downloading → Verifying integrity… → Extracting files… → Installed.
function startDownloadSimulation() {
  const host = $("#demo-queue");
  if (!host) return;
  const game = SEED_GAMES[3]; // Xonotic — the big one, mirrors the real seed catalog
  const phases = [
    { label: "Downloading…", cls: "", duration: 4200 },
    { label: "Verifying integrity… (BLAKE3 + SHA-256)", cls: "indeterminate", duration: 2200 },
    { label: "Extracting files… (path-boundary guarded)", cls: "indeterminate", duration: 2200 },
    { label: "Installed ✓ — atomic swap complete, revision retained in .revisions", cls: "", duration: 3600, pop: true },
  ];
  let phase = 0;
  host.innerHTML = `
    <div class="queue-item">
      <div class="label"><span>${escapeHtml(game.title)} v${escapeHtml(game.version)}</span><span class="phase" id="dl-phase"></span></div>
      <div class="progress-track"><div class="progress-fill" id="dl-fill"></div></div>
    </div>`;
  const fill = $("#dl-fill");
  const label = $("#dl-phase");

  // Mirror every phase on the console-style footer bar so both surfaces agree.
  const footBar = $("#demo-footer-bar");
  const footFill = $("#demo-footer-fill");
  const footStatus = $("#demo-footer-status");
  const footDetail = $("#demo-footer-detail");
  const footPct = $("#demo-footer-pct");
  function setFooter(status, detail, pct) {
    if (footBar) footBar.classList.toggle("is-active", status !== "INSTALLED ✓");
    if (footStatus) footStatus.textContent = status;
    if (footDetail) footDetail.textContent = detail;
    if (footPct) footPct.textContent = pct;
  }

  function runPhase() {
    const p = phases[phase];
    label.textContent = p.label;
    fill.className = "progress-fill" + (p.cls ? " " + p.cls : "");
    if (p.cls) {
      fill.style.width = "100%"; // pulse in place while verifying/extracting
      footFill.className = "dfb-fill indeterminate";
      setFooter(phase === 1 ? "VERIFYING 1 OF 1" : "EXTRACTING 1 OF 1", `${game.title} · digest-checked`, "");
    } else if (phase === 0) {
      footFill.className = "dfb-fill";
      const start = performance.now();
      const tick = () => {
        const t = Math.min(1, (performance.now() - start) / p.duration);
        fill.style.width = (t * 100).toFixed(1) + "%";
        footFill.style.width = (t * 100).toFixed(1) + "%";
        if (footPct) footPct.textContent = Math.round(t * 100) + "%";
        if (t < 1) requestAnimationFrame(tick);
      };
      setFooter("DOWNLOADING 1 OF 1", `${game.title} · 48.2 MB/s`, "0%");
      requestAnimationFrame(tick);
    } else {
      fill.style.width = "100%";
      footFill.style.width = "100%";
      setFooter("INSTALLED ✓", `${game.title} · atomic swap complete`, "");
    }
    if (p.pop) popBadge();
    setTimeout(() => {
      phase = (phase + 1) % phases.length; // loop so the demo keeps showing all states
      runPhase();
    }, p.duration);
  }
  runPhase();
}

function initDemoWindow() {
  const tabs = $$(".win-nav");
  const views = { catalog: $("#view-catalog"), library: $("#view-library"), downloads: $("#view-downloads") };
  function select(name) {
    for (const t of tabs) {
      const on = t.dataset.view === name;
      t.classList.toggle("active", on);
      t.setAttribute("aria-selected", String(on));
    }
    for (const [k, v] of Object.entries(views)) if (v) v.classList.toggle("active", k === name);
    if (name === "downloads") popBadge();
  }
  tabs.forEach((t, i) => {
    t.addEventListener("click", () => select(t.dataset.view));
    t.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
      e.preventDefault();
      const next = tabs[(i + (e.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length];
      next.focus();
      select(next.dataset.view);
    });
  });

  // Add Source modal (focus-trapped enough for a demo; Esc closes).
  const modal = $("#demo-modal");
  const openBtn = $("#demo-open-modal");
  const closeBtn = $("#demo-close-modal");
  if (modal && openBtn && closeBtn) {
    openBtn.addEventListener("click", () => { modal.classList.remove("hidden"); closeBtn.focus(); });
    closeBtn.addEventListener("click", () => { modal.classList.add("hidden"); openBtn.focus(); });
    modal.addEventListener("keydown", (e) => { if (e.key === "Escape") { modal.classList.add("hidden"); openBtn.focus(); } });
  }

  // Couch Mode preview: mirrors the desktop app's F11 / --couch-mode
  // mode — hero banner for the focused game, focus ring, controller glyph bar.
  const bp = $("#demo-bigpicture");
  const bpBtn = $("#demo-big-picture");
  if (bp && bpBtn) {
    const hero = $("#bp-hero");
    if (hero) {
      const g = SEED_GAMES[3]; // Xonotic — same showcase pick as the downloads demo
      hero.innerHTML = `
        <div class="bp-art">${gameArt(g)}</div>
        <div class="bp-info">
          <h4>${escapeHtml(g.title)}</h4>
          <span class="meta">v${escapeHtml(g.version)} · ${formatSize(g.sizeBytes)} · ${escapeHtml(g.license)}</span>
          <div class="demo-tags">${g.tags.map((t) => `<span class="tag">${escapeHtml(t)}</span>`).join("")}</div>
        </div>`;
    }
    // Focus the overlay itself so Esc/Backspace keydowns land on it (mirrors
    // the desktop app's global controller-Esc handling). The console-style
    // bottom activity bar hides cleanly while Couch Mode is open, exactly like
    // the 10-foot desktop layout.
    const footBar = $("#demo-footer-bar");
    const showBp = () => {
      bp.classList.remove("hidden");
      if (footBar) footBar.classList.add("hidden");
      bpBtn.setAttribute("aria-pressed", "true");
      bp.tabIndex = -1;
      bp.focus();
    };
    const hideBp = () => {
      bp.classList.add("hidden");
      if (footBar) footBar.classList.remove("hidden");
      bpBtn.setAttribute("aria-pressed", "false");
      bpBtn.focus();
    };
    bpBtn.addEventListener("click", () => (bp.classList.contains("hidden") ? showBp() : hideBp()));
    bp.addEventListener("keydown", (e) => { if (e.key === "Escape" || e.key === "Backspace") hideBp(); });
  }

  initDemoFooterBar(select);
  renderCatalog();
  renderLibrary();
  startDownloadSimulation();
}

// ============================================================================
// Audience switcher (highlights a track; both sections stay fully visible)
// ============================================================================
function initAudienceSwitcher() {
  const toggle = $(".pill-toggle");
  const thumb = toggle ? toggle.querySelector(".toggle-thumb") : null;
  const pills = $$(".toggle-pill");

  // Apple-style sliding highlight: move the thumb under the active pill.
  function moveThumb(activePill) {
    if (!thumb || !activePill) return;
    thumb.style.width = activePill.offsetWidth + "px";
    thumb.style.transform = `translateX(${activePill.offsetLeft}px)`;
  }

  function setAudience(name, scroll) {
    document.body.dataset.audience = name;
    let active = null;
    for (const p of pills) {
      const on = p.dataset.audience === name;
      // Toggle both the highlight class and aria-pressed so exactly one pill
      // is ever active, no matter which button was clicked.
      p.classList.toggle("active", on);
      p.setAttribute("aria-pressed", String(on));
      if (on) active = p;
    }
    moveThumb(active);
    if (scroll && active) {
      const target = document.querySelector(`[data-audience-section="${name}"]`);
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "start" });
        // Defer focus by a frame so it can never interrupt the smooth scroll
        // animation in Firefox/older engines.
        requestAnimationFrame(() => active.focus({ preventScroll: true }));
      }
    }
  }
  pills.forEach((p) => p.addEventListener("click", () => setAudience(p.dataset.audience, true)));
  window.addEventListener("resize", () => moveThumb($(".toggle-pill.active")));
  // Position the thumb without a transition on first paint.
  if (thumb) {
    thumb.style.transition = "none";
    requestAnimationFrame(() => {
      moveThumb($(".toggle-pill.active"));
      requestAnimationFrame(() => { thumb.style.transition = ""; });
    });
  }
  setAudience("gamers", false);
}

// ============================================================================
// Invite link builder (mirrors boiler-core parse_feed_invite validation)
// ============================================================================
function initInviteBuilder() {
  const nameEl = $("#inv-name");
  const urlEl = $("#inv-url");
  const keyEl = $("#inv-key");
  const statusEl = $("#inv-status");
  const outUri = $("#out-uri");
  const outJson = $("#out-json");
  if (!nameEl || !urlEl || !keyEl) return;

  function slugify(name) {
    return name.trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "my-feed";
  }

  // Returns { ok, message } — same rules as parse_feed_invite: https-only URL,
  // non-empty key that is base64 of exactly 32 raw Ed25519 bytes.
  function validate(url, key) {
    if (!url.startsWith("https://")) return { ok: false, message: "URL must start with https://" };
    const trimmed = key.trim();
    if (!trimmed) return { ok: false, message: "missing Ed25519 public key — ask the publisher for their base64 key" };
    let raw;
    try { raw = atob(trimmed); } catch { return { ok: false, message: "Ed25519 public key is malformed — expected base64 of 32 raw key bytes" }; }
    if (raw.length !== 32) return { ok: false, message: `key decodes to ${raw.length} bytes — Ed25519 keys are exactly 32 raw bytes` };
    return { ok: true, message: "✓ valid invite — https-only URL + 32-byte Ed25519 key" };
  }

  function update() {
    const url = urlEl.value.trim();
    const key = keyEl.value.trim();
    const name = nameEl.value.trim();
    const check = validate(url, key);
    statusEl.textContent = check.message;
    statusEl.style.color = check.ok ? "var(--green)" : "var(--amber)";

    if (!check.ok && !url && !key) {
      outUri.textContent = "—";
      outJson.textContent = "{}";
      return;
    }
    const params = new URLSearchParams();
    params.set("url", url);
    params.set("key", key);
    if (name) params.set("name", name);
    params.set("id", slugify(name));
    outUri.textContent = `boiler://add-source?${params.toString()}`;

    const snippet = { manifest_url: url, pubkey_ed25519: key };
    if (name) snippet.name = name;
    snippet.source_id = slugify(name);
    outJson.textContent = JSON.stringify(snippet, null, 2);
  }

  for (const el of [nameEl, urlEl, keyEl]) el.addEventListener("input", update);

  const exampleBtn = $("#inv-example");
  if (exampleBtn) {
    exampleBtn.addEventListener("click", () => {
      nameEl.value = "Community Open-Source Mirror";
      urlEl.value = "https://mirror.example.org/community-oss/repo-v1.json";
      // A real 32-byte key rendered as base64 (placeholder demo value).
      keyEl.value = btoa("OpenBoiler-Example-Key-000000000"); // exactly 32 ASCII bytes
      update();
    });
  }

  const schemaEl = $("#schema-json");
  if (schemaEl) schemaEl.textContent = REPO_V1_SCHEMA;
  update();
}

// ============================================================================
// Quickstart tabs (keyboard-accessible, arrow-key navigation)
// ============================================================================
function initQuickstartTabs() {
  const tabs = $$(".tab[data-tab]");
  if (!tabs.length) return;
  function select(name) {
    for (const t of tabs) {
      const on = t.dataset.tab === name;
      t.classList.toggle("active", on);
      t.setAttribute("aria-selected", String(on));
    }
    for (const t of tabs) {
      const panel = document.getElementById(`qt-panel-${t.dataset.tab}`);
      if (panel) panel.classList.toggle("active", t.dataset.tab === name);
    }
  }
  tabs.forEach((t, i) => {
    t.addEventListener("click", () => select(t.dataset.tab));
    t.addEventListener("keydown", (e) => {
      if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
      e.preventDefault();
      const next = tabs[(i + (e.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length];
      next.focus();
      select(next.dataset.tab);
    });
  });
}

// ============================================================================
// Copy buttons (clipboard with execCommand fallback for file:// contexts)
// ============================================================================
function initCopyButtons() {
  $$(".copy-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const targetId = btn.dataset.copyTarget;
      const text = targetId ? (document.getElementById(targetId)?.textContent ?? "") : "";
      if (!text) return;
      let ok = false;
      try {
        await navigator.clipboard.writeText(text);
        ok = true;
      } catch {
        // file:// or insecure context fallback
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        try { ok = document.execCommand("copy"); } catch { ok = false; }
        ta.remove();
      }
      const prev = btn.textContent;
      btn.textContent = ok ? "Copied ✓" : "Copy failed";
      btn.classList.toggle("copied", ok);
      setTimeout(() => { btn.textContent = prev; btn.classList.remove("copied"); }, 1600);
    });
  });
}

// ============================================================================
document.addEventListener("DOMContentLoaded", () => {
  wireConfig();
  initDemoWindow();
  initAudienceSwitcher();
  initNavSectionHighlight();
  initInviteBuilder();
  initQuickstartTabs();
  initCopyButtons();
  initBackToTop();
});

// ============================================================================
// Sticky nav section highlight: the "For Players" / "For Developers" links
// mirror the audience switcher. Clicking either link (or scrolling into its
// section) toggles .is-active + aria-current="page" so exactly one of the two
// is highlighted; scrolling elsewhere clears both back to muted.
// ============================================================================
function initNavSectionHighlight() {
  const links = $$('.nav-links a[href="#for-players"], .nav-links a[href="#for-developers"]');
  if (!links.length) return;

  function sectionFor(link) {
    return document.querySelector(link.getAttribute("href"));
  }

  function setActive(name) {
    for (const link of links) {
      const on = name !== null && link.getAttribute("href") === "#" + name;
      link.classList.toggle("is-active", on);
      if (on) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
  }

  // Clicking a nav link switches the highlight immediately and keeps the
  // audience switcher in sync with the section we are heading to.
  for (const link of links) {
    link.addEventListener("click", () => {
      const name = link.getAttribute("href") === "#for-players" ? "gamers" : "devs";
      setActive(name);
      document.body.dataset.audience = name;
      for (const p of $$(".toggle-pill")) {
        const on = p.dataset.audience === name;
        p.classList.toggle("active", on);
        p.setAttribute("aria-pressed", String(on));
      }
    });
  }

  // Scroll-driven sync: whichever audience section is currently under the
  // sticky header owns the highlight; none visible clears both links.
  const sections = [sectionFor(links[0]), sectionFor(links[1])].filter(Boolean);
  if (!sections.length || !("IntersectionObserver" in window)) return;

  function syncFromScroll() {
    let current = null;
    for (const link of links) {
      const section = sectionFor(link);
      if (!section) continue;
      const rect = section.getBoundingClientRect();
      // A section counts as "current" while it overlaps the viewport below
      // the sticky header.
      if (rect.bottom > 80 && rect.top < window.innerHeight - 80) {
        current = link.getAttribute("href").slice(1);
        break;
      }
    }
    setActive(current);
  }

  let ticking = false;
  window.addEventListener(
    "scroll",
    () => {
      if (ticking) return;
      ticking = true;
      requestAnimationFrame(() => { syncFromScroll(); ticking = false; });
    },
    { passive: true }
  );
  syncFromScroll();
}

// ============================================================================
// Back to top: #top lives on <body> (the sticky header's id would make the
// browser scroll to the header's *stuck* position instead of the document
// top), and every a[href="#top"] gets an explicit smooth-scroll handler.
// ============================================================================
function initBackToTop() {
  $$('a[href="#top"]').forEach((link) => {
    link.addEventListener("click", (e) => {
      e.preventDefault();
      window.scrollTo({ top: 0, behavior: "smooth" });
      // Keep the URL clean without re-triggering fragment navigation.
      if (history.replaceState) history.replaceState(null, "", location.pathname + location.search);
    });
  });
}