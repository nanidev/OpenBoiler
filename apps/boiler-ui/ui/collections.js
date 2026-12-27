// OpenBoiler UI — collections module: per-game library metadata helpers
// (favorites / hidden / tags), custom Collections & Shelves persisted in
// localStorage, and the shared playtime formatting helpers used by the hero
// sheet, Library rows, and the Big Picture banner.

import {
  state, $, escapeHtml, toast, actions,
  allGames, hostTargetKey, effectiveTarget, isInstalled,
} from "./core.js";
import { resolveTrailer } from "./trailer.js";

// ---------- library metadata + playtime formatting ----------

export function metaFor(gameId) {
  const row = state.rows.find((r) => r.game_id === gameId);
  return (row && row.meta) || { favorite: false, hidden: false, tags: [], play_seconds: 0, last_played_unix: 0 };
}

// Human playtime for hero/library surfaces: "12.4 hrs" / "45 mins" / "< 1 min".
export function formatPlaytimeShort(seconds) {
  const s = Number(seconds) || 0;
  if (s <= 0) return "";
  if (s < 3600) return `${Math.max(1, Math.round(s / 60))} mins`;
  return `${(s / 3600).toFixed(1)} hrs`;
}

// Relative "Last Played" label from a unix timestamp; "" when never played.
export function formatLastPlayed(unixSeconds) {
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

export function formatPlaytime(seconds) {
  if (!seconds) return "never played";
  const h = seconds / 3600;
  return h >= 1 ? `${h.toFixed(1)} h played` : `${Math.round(seconds / 60)} min played`;
}

// ---------- custom Collections / Shelves (localStorage-persisted) ----------
// User-defined shelves ("Couch Co-op", "Weekend Roguelikes", …) that group any
// catalog or library game by id. Pure UI-layer state: stored under one versioned
// localStorage key so it survives restarts without touching backend records.

const COLLECTIONS_KEY = "ogl.collections.v1";

export function loadCollections() {
  try {
    const parsed = JSON.parse(localStorage.getItem(COLLECTIONS_KEY) || "null");
    if (!parsed || !Array.isArray(parsed.collections)) return [];
    // Defensive shape repair: only well-formed shelves are kept.
    return parsed.collections
      .filter((c) => c && typeof c.id === "string" && typeof c.name === "string")
      .map((c) => ({ id: c.id, name: c.name, games: Array.isArray(c.games) ? c.games.filter((g) => typeof g === "string") : [] }));
  } catch (_) { return []; }
}

export function saveCollections() {
  try { localStorage.setItem(COLLECTIONS_KEY, JSON.stringify({ version: 1, collections: state.collections })); }
  catch (_) { /* storage blocked/full: shelves stay session-only */ }
}

export function collectionById(id) {
  return state.collections.find((c) => c.id === id) || null;
}

export function inCollection(gameId, colId) {
  const c = collectionById(colId);
  return !!c && c.games.includes(gameId);
}

export function gameCollectionIds(gameId) {
  return state.collections.filter((c) => c.games.includes(gameId)).map((c) => c.id);
}

// Create a shelf (case-insensitive duplicate names are rejected). When gameId
// is given the new shelf starts out holding that game.
export function createCollection(name, gameId = null) {
  const clean = String(name || "").trim();
  if (!clean) return null;
  if (state.collections.some((c) => c.name.toLowerCase() === clean.toLowerCase())) {
    toast(`Collection "${clean}" already exists`, "error");
    return null;
  }
  const col = { id: "col-" + Date.now().toString(36), name: clean, games: gameId ? [gameId] : [] };
  state.collections.push(col);
  saveCollections();
  if (actions.renderAll) actions.renderAll();
  toast(`Created collection "${clean}"`, "success");
  return col;
}

export function toggleGameInCollection(gameId, colId) {
  const col = collectionById(colId);
  if (!col) return;
  const i = col.games.indexOf(gameId);
  if (i >= 0) col.games.splice(i, 1); else col.games.push(gameId);
  saveCollections();
}

// Repopulate both Collection filter selects (Catalog + Library), preserving the
// current selection and dropping ids whose shelf was removed.
export function renderCollectionFilterOptions() {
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

export function syncCollectionSelects() {
  for (const id of ["collection-filter", "lib-collection-filter"]) {
    const sel = $(id);
    if (sel) sel.value = state.filters.collection;
  }
}

// Small read-only shelf badges shown on Library rows.
export function collectionChipsFor(gameId) {
  const cols = state.collections.filter((c) => c.games.includes(gameId));
  if (!cols.length) return "";
  return ` · shelves: ${cols.map((c) => escapeHtml(c.name)).join(", ")}`;
}

// ---------- favorites ----------

// Shared favorite toggle used by the hero [X] pill, the controller X button and
// any other surface: flips the flag, refreshes library state, re-renders.
export async function toggleFavoriteGame(gameId) {
  const meta = metaFor(gameId);
  try {
    await window.__TAURI__.core.invoke("set_favorite", { gameId, favorite: !meta.favorite });
    if (actions.refreshInstalled) await actions.refreshInstalled();
    if (actions.renderAll) actions.renderAll();
    toast(meta.favorite ? `Removed ${gameId} from favorites` : `Added ${gameId} to favorites`, "success");
  } catch (e) {
    // Surface the failure instead of silently dropping the toggle (also covers
    // plain-browser dev where no Tauri bridge exists).
    toast(`Favorite failed for ${gameId}: ${e}`, "error");
  }
}

// ---------- catalog query / genre / playability filtering + pills ----------
// Moved out of app.js so the orchestrator stays lean and every module keeps a
// single responsibility; app.js imports these and registers them on `actions`.

// Genre buckets for the catalog genre dropdown: a game matches when any of its
// tags contains one of the bucket keywords.
export const GENRE_KEYWORDS = {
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

export function renderPlayabilityPills() {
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
      actions.renderCatalog();
    }));
}