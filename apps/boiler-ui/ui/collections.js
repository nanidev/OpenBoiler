// OpenBoiler UI — collections module: per-game library metadata helpers
// (favorites / hidden / tags), custom Collections & Shelves persisted in
// localStorage, and the shared playtime formatting helpers used by the hero
// sheet, Library rows, and the Big Picture banner.

import { state, $, escapeHtml, toast, actions } from "./core.js";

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