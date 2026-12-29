// OpenBoiler UI — keyboard arrow navigation & roving tabindex (split out of
// bigpicture.js so every UI module stays under the ~650-line budget). Arrow
// keys drive the Catalog grid and Library list with real DOM focus and a
// roving tabindex (exactly one card/row is tabbable at a time), so keyboard,
// screen-reader and controller users all track the same focused item. Enter
// activates; Home / End jump to the first / last item. The Big Picture focus
// ring stays in sync through core.js's `actions` registry (no import of
// bigpicture.js — the ES-module graph stays a strict DAG).

import { state, actions, $, uiScrollBehavior, catalogColsPerRow } from "./core.js";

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
    actions.applyBigPictureFocus();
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
    actions.applyBigPictureFocus();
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