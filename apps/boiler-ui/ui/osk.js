// OpenBoiler UI — Steam-style On-Screen Virtual Keyboard (OSK) for Big Picture
// Mode. Controller-first text entry: D-Pad / Left Stick walks the QWERTY grid,
// [A] types, [X] backspaces, [Y] space, [B] closes. Every keystroke updates the
// bound input's value live and dispatches a bubbling `input` event so Catalog
// search results refresh in real time behind the keyboard. Mouse clicks on keys
// work too. Exposed as ES-module exports (bigpicture.js / app.js) and through
// the typed `actions` registry for gamepad.js, which drives it from its frame
// handler.
import { state, $, actions } from "./core.js";

const ROWS = [
  ["qwertyuiop"],
  ["asdfghjkl"],
  ["zxcvbnm", "⌫"],
  ["123", "space", "done"],
];
const NUM_ROWS = [
  ["1234567890"],
  ["-:/()", "⌫"],
  ["abc", "space", "done"],
];

let targetInput = null;   // the <input> every key press mutates live
let numericMode = false;  // true after pressing [123] / [abc]
let oskRow = 0;           // highlighted grid row (D-pad up/down)
let oskCol = 0;           // highlighted column within the row

function rows() { return numericMode ? NUM_ROWS : ROWS; }

// Flat list of key descriptors for the current layout. Every character gets its
// own sequential column index (multi-char cells like "qwertyuiop" expand), so
// D-pad left/right walks one key at a time across every row width.
function keyList() {
  const out = [];
  rows().forEach((row, r) => {
    let c = 0;
    for (const cell of row) {
      if (cell === "space") { out.push({ r, c: c++, label: "␣", kind: "space" }); continue; }
      if (cell === "done") { out.push({ r, c: c++, label: "Done", kind: "done" }); continue; }
      if (cell === "\u232b") { out.push({ r, c: c++, label: "\u232b", kind: "back" }); continue; }
      if (cell === "123" || cell === "abc") { out.push({ r, c: c++, label: cell, kind: "mode" }); continue; }
      for (const ch of cell) out.push({ r, c: c++, label: ch.toUpperCase(), kind: "char", ch });
    }
  });
  return out;
}

// Number of grid columns in a row (widest key stop + 1).
function oskRowWidth(r) {
  let w = 0;
  for (const k of keyList()) if (k.r === r && k.c + 1 > w) w = k.c + 1;
  return Math.max(1, w);
}

function renderOsk() {
  const keys = $("osk-keys");
  if (!keys) return;
  const list = keyList();
  keys.innerHTML = "";
  rows().forEach((_, r) => {
    const rowEl = document.createElement("div");
    rowEl.className = "osk-key-row";
    for (const k of list.filter((x) => x.r === r)) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `osk-key osk-${k.kind}${k.r === oskRow && k.c === oskCol ? " bp-focus" : ""}`;
      btn.textContent = k.label;
      btn.dataset.oskKind = k.kind;
      if (k.ch) btn.dataset.oskChar = k.ch;
      btn.addEventListener("click", () => { oskRow = k.r; oskCol = k.c; activateOskKey(k); });
      rowEl.appendChild(btn);
    }
    keys.appendChild(rowEl);
  });
}

function syncPreview() {
  const preview = $("osk-preview");
  if (preview && targetInput) preview.value = targetInput.value;
}

// Push the input's current value out to whatever listens for `input` (the
// Catalog search wiring in app.js), so results update live behind the keyboard.
function emitInput() {
  if (!targetInput) return;
  syncPreview();
  try { targetInput.dispatchEvent(new Event("input", { bubbles: true })); } catch (_) { /* detached */ }
}

export function oskOpen() {
  const ov = $("osk-overlay");
  return !!ov && !ov.classList.contains("hidden");
}

export function openOsk(target, label) {
  if (!target) return;
  targetInput = target;
  numericMode = false;
  oskRow = 0;
  oskCol = 0;
  const lbl = $("osk-target-label");
  if (lbl) lbl.textContent = label || "Search";
  renderOsk();
  syncPreview();
  const ov = $("osk-overlay");
  if (ov) ov.classList.remove("hidden");
}

export function closeOsk() {
  const ov = $("osk-overlay");
  if (!ov || ov.classList.contains("hidden")) return;
  ov.classList.add("hidden");
  // Hand focus back to the bound input so keyboard users can keep typing.
  const prev = targetInput;
  targetInput = null;
  try { if (prev) prev.focus({ preventScroll: true }); } catch (_) { /* detached */ }
}

// 2D grid navigation across the key layout (clamps rows/columns, then snaps to
// the nearest key stop so narrower rows never strand the highlight).
export function moveOsk(dx, dy) {
  if (!oskOpen()) return;
  const list = keyList();
  if (!list.length) return;
  oskRow = Math.max(0, Math.min(oskRow + dy, rows().length - 1));
  oskCol = Math.max(0, Math.min(oskCol + dx, oskRowWidth(oskRow) - 1));
  const candidates = list.filter((k) => k.r === oskRow);
  let best = candidates[0];
  for (const k of candidates) if (Math.abs(k.c - oskCol) < Math.abs(best.c - oskCol)) best = k;
  oskRow = best.r;
  oskCol = best.c;
  renderOsk();
}

// Activate the highlighted key: types characters, toggles 123/abc, backspaces,
// inserts a space, or closes on Done.
export function pressOskKey() {
  if (!oskOpen() || !targetInput) return;
  const list = keyList();
  const k = list.find((x) => x.r === oskRow && x.c === oskCol);
  if (k) activateOskKey(k);
}

function activateOskKey(k) {
  if (!targetInput) return;
  switch (k.kind) {
    case "char":
      targetInput.value += k.ch;
      emitInput();
      break;
    case "back":
      oskBackspace();
      break;
    case "space":
      oskSpace();
      break;
    case "mode":
      numericMode = !numericMode;
      oskRow = 0;
      oskCol = 0;
      renderOsk();
      break;
    case "done":
      closeOsk();
      return;
  }
}

export function oskBackspace() {
  if (!oskOpen() || !targetInput) return;
  targetInput.value = targetInput.value.slice(0, -1);
  emitInput();
}

export function oskSpace() {
  if (!oskOpen() || !targetInput) return;
  targetInput.value += " ";
  emitInput();
}

// ---------- wiring + actions registration (gamepad.js drives the OSK via `actions`) ----------

$("osk-overlay")?.addEventListener("click", (e) => {
  if (e.target.id === "osk-overlay") closeOsk(); // click-outside dismisses
});

// Self-register on the shared typed bus so gamepad.js can drive the OSK from
// its frame handler without reaching through a window global.
Object.assign(actions, { openOsk, closeOsk, oskOpen, moveOsk, pressOskKey, oskBackspace, oskSpace });
