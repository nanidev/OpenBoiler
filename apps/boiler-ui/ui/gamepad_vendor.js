// OpenBoiler controller vendor detection & glyph mapping (split out of
// gamepad.js so the input module stays focused and every UI file stays under
// the ~650-line budget). bigpicture.js imports `vendorGlyphs` from here to
// render vendor-aware glyph bars without touching any window.* global.

import { state } from "./core.js";

export function vendorOf(id) {
  const s = String(id || "").toLowerCase();
  if (/xbox|xinput|xbox_one|xbox series/.test(s)) return "Xbox";
  if (/playstation|dualsense|dualshock|sony|nacon|ps[45]/.test(s)) return "PlayStation";
  if (/nintendo|switch|joy-con|pro controller|horipad/.test(s)) return "Nintendo";
  return "Generic";
}

// Face-button labels keyed by physical position (a/b/x/y = bottom/right/
// left/top on a standard layout). Nintendo pads swap the A/B and X/Y labels.
export function vendorGlyphs() {
  let vendor = "Xbox";
  try {
    const pads = navigator.getGamepads ? [...navigator.getGamepads()] : [];
    const pad = pads.find((p) => p && p.connected);
    if (pad) vendor = vendorOf(pad.id);
    // Settings → Controllers glyph style override ("auto" keeps vendor detection).
    const override = state && state.settings && state.settings.glyph_style;
    if (override === "xbox") vendor = "Xbox";
    else if (override === "playstation") vendor = "PlayStation";
    else if (override === "nintendo") vendor = "Nintendo";
  } catch (_) { /* Gamepad API unavailable */ }
  switch (vendor) {
    case "PlayStation": return { a: "\u2715", b: "\u25cb", x: "\u25a1", y: "\u25b3", vendor };
    case "Nintendo": return { a: "B", b: "A", x: "Y", y: "X", vendor };
    default: return { a: "A", b: "B", x: "X", y: "Y", vendor };
  }
}