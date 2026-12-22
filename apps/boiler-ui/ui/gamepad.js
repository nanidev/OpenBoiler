// OpenBoiler unified controller support — zero-dependency HTML5 Gamepad API.
// A single requestAnimationFrame loop drives 2D card navigation, activation,
// view cycling and the Big Picture Quick Overlay for any connected pad:
//   Xbox        → A / B / X / Y
//   PlayStation → ✕ / ○ / □ / △
//   Nintendo    → B / A / Y / X (physical face-button order differs)
// Exposes `window.OGLGamepad` so app.js can render vendor-aware glyph bars.

(() => {
  "use strict";

  const DEADZONE = 0.35;          // analog stick deadzone
  const HOLD_DELAY_MS = 400;      // initial hold delay before repeat kicks in
  const REPEAT_INTERVAL_MS = 110; // smooth repeat rate while a direction is held
  const NAV_EDGE_MARGIN = 6;      // px from grid edge before auto-scrolling

  // Standard Gamepad API button indices.
  const BTN = {
    A: 0, B: 1, X: 2, Y: 3,
    LB: 4, RB: 5, LT: 6, RT: 7,
    BACK: 8, START: 9, GUIDE: 12,
  };
  const DPAD = { UP: 12, DOWN: 13, LEFT: 14, RIGHT: 15 };

  let lastNavAt = 0;        // timestamp of the last accepted nav step
  let holdStart = 0;        // when the current direction hold began (0 = fresh)
  let heldDir = null;       // "up" | "down" | "left" | "right" | null
  let prevButtons = [];     // per-pad previous-frame button states
  let loopRunning = false;

  // ---------- vendor detection & glyph mapping ----------

  function vendorOf(id) {
    const s = String(id || "").toLowerCase();
    if (/xbox|xinput|xbox_one|xbox series/.test(s)) return "Xbox";
    if (/playstation|dualsense|dualshock|sony|nacon|ps[45]/.test(s)) return "PlayStation";
    if (/nintendo|switch|joy-con|pro controller|horipad/.test(s)) return "Nintendo";
    return "Generic";
  }

  // Face-button labels keyed by physical position (a/b/x/y = bottom/right/
  // left/top on a standard layout). Nintendo pads swap the A/B and X/Y labels.
  function vendorGlyphs() {
    let vendor = "Xbox";
    try {
      const pads = navigator.getGamepads ? [...navigator.getGamepads()] : [];
      const pad = pads.find((p) => p && p.connected);
      if (pad) vendor = vendorOf(pad.id);
    } catch (_) { /* Gamepad API unavailable */ }
    switch (vendor) {
      case "PlayStation": return { a: "\u2715", b: "\u25cb", x: "\u25a1", y: "\u25b3", vendor };
      case "Nintendo": return { a: "B", b: "A", x: "Y", y: "X", vendor };
      default: return { a: "A", b: "B", x: "X", y: "Y", vendor };
    }
  }

  // ---------- helpers ----------

  function app() { return window; } // app.js shares the global lexical scope

  function detailOverlayOpen() {
    const ov = document.getElementById("detail-overlay");
    return !!ov && !ov.classList.contains("hidden");
  }

  function paletteOpen() {
    const ov = document.getElementById("palette-overlay");
    return !!ov && !ov.classList.contains("hidden");
  }

  // Edge detector bound to one frame: `was` must be the PREVIOUS frame's
  // button states (callers snapshot them into prevButtons after handling).
  function makeEdgeDetector(pad) {
    const was = prevButtons[pad.index] || [];
    return (index) => !!(pad.buttons[index] && pad.buttons[index].pressed && !was[index]);
  }

  function axisValue(v) {
    return Math.abs(v) < DEADZONE ? 0 : v;
  }

  // ---------- 2D spatial navigation ----------

  function moveFocus(dx, dy) {
    const s = app().state;
    if (!s || !s.bigPicture || s.view !== "catalog") return;
    app().moveBpFocus(dx, dy);
  }

  // Direction hold with initial delay + smooth repeat. Returns the active
  // direction ("up"/"down"/"left"/"right") or null when nothing is held.
  function readDirection(pad) {
    const ax = axisValue(pad.axes[0] || 0);
    const ay = axisValue(pad.axes[1] || 0);
    let dx = 0, dy = 0;
    if (ax !== 0) dx = ax > 0 ? 1 : -1;
    if (ay !== 0) dy = ay > 0 ? 1 : -1;
    // D-pad fills in when the sticks are centered.
    if (!dx && pad.buttons[DPAD.LEFT] && pad.buttons[DPAD.LEFT].pressed) dx = -1;
    if (!dx && pad.buttons[DPAD.RIGHT] && pad.buttons[DPAD.RIGHT].pressed) dx = 1;
    if (!dy && pad.buttons[DPAD.UP] && pad.buttons[DPAD.UP].pressed) dy = -1;
    if (!dy && pad.buttons[DPAD.DOWN] && pad.buttons[DPAD.DOWN].pressed) dy = 1;

    const dir = dx < 0 ? "left" : dx > 0 ? "right" : dy < 0 ? "up" : dy > 0 ? "down" : null;
    if (!dir) { heldDir = null; holdStart = 0; return null; }
    const now = performance.now();
    if (dir !== heldDir) { heldDir = dir; holdStart = now; lastNavAt = now; return dir; }
    // Held: first repeat after HOLD_DELAY_MS, then every REPEAT_INTERVAL_MS.
    if (now - lastNavAt >= (now - holdStart < HOLD_DELAY_MS ? HOLD_DELAY_MS : REPEAT_INTERVAL_MS)) {
      lastNavAt = now;
      return dir;
    }
    return null;
  }

  // ---------- Quick Overlay button navigation ----------

  function overlayButtons() {
    return [...document.querySelectorAll("#bp-panel .bp-action")];
  }

  function navigateOverlay(dir) {
    const btns = overlayButtons();
    if (!btns.length) return;
    let i = btns.findIndex((b) => b === document.activeElement);
    if (i < 0) i = dir > 0 ? -1 : 0;
    const next = btns[(i + dir + btns.length) % btns.length];
    next.focus();
  }

  // ---------- per-pad input ----------

  function handlePad(pad) {
    if (!pad || !pad.connected) return;
    const s = app().state;
    if (!s) return;

    // Edge-detect against the previous frame, then snapshot this frame's
    // states for the next tick.
    const jp = makeEdgeDetector(pad);
    prevButtons[pad.index] = pad.buttons.map((b) => b.pressed);

    // --- Quick Overlay open: up/down + A navigate its actions, B closes it.
    if (app().quickOverlayOpen()) {
      if (jp(DPAD.UP)) navigateOverlay(-1);
      if (jp(DPAD.DOWN)) navigateOverlay(1);
      if (jp(BTN.A)) {
        const focused = document.activeElement;
        if (focused && focused.classList && focused.classList.contains("bp-action")) focused.click();
      }
      if (jp(BTN.B) || jp(BTN.START) || jp(BTN.GUIDE)) {
        app().closeQuickOverlay();
      }
      return;
    }

    // --- Detail drawer / palette open: B closes, A confirms focused control.
    if (detailOverlayOpen()) {
      if (jp(BTN.B) || jp(BTN.BACK)) app().closeDetail();
      return;
    }
    if (paletteOpen()) {
      if (jp(BTN.B) || jp(BTN.BACK)) app().closePalette();
      return;
    }

    // --- Big Picture mode controls.
    if (s.bigPicture) {
      // Start / Guide opens the Quick Overlay.
      if (jp(BTN.START) || jp(BTN.GUIDE)) {
        app().openQuickOverlay();
        return;
      }
      // B exits Big Picture Mode when nothing else is focused.
      if (jp(BTN.B)) { app().setBigPicture(false); return; }
      // LB / RB cycle Catalog → Library → Downloads.
      if (jp(BTN.LB)) { app().cycleBpView(-1); return; }
      if (jp(BTN.RB)) { app().cycleBpView(1); return; }
      // Y shows details for the focused game.
      if (jp(BTN.Y)) { app().detailsBpFocus(); return; }
      // A activates the focused card (launch / install / adopt).
      if (jp(BTN.A)) { app().activateBpFocus(); return; }

      // 2D spatial navigation with hold-repeat + edge auto-scroll.
      const dir = readDirection(pad);
      if (dir) {
        const dx = dir === "left" ? -1 : dir === "right" ? 1 : 0;
        const dy = dir === "up" ? -1 : dir === "down" ? 1 : 0;
        moveFocus(dx, dy);
        // Near the bottom of the rendered list: request the next batch early.
        const grid = document.getElementById("catalog-grid");
        if (grid) {
          const cards = [...grid.querySelectorAll("[data-game]")];
          const focused = cards[s.bpFocusIndex];
          if (focused) {
            const rect = focused.getBoundingClientRect();
            if (rect.bottom > window.innerHeight - NAV_EDGE_MARGIN * 4 ||
                rect.top < NAV_EDGE_MARGIN) {
              focused.scrollIntoView({ block: "nearest", behavior: "smooth" });
            }
          }
        }
      }
      return;
    }

    // --- Desktop mode: Start/Guide toggles Big Picture for quick access.
    if (jp(BTN.START) || jp(BTN.GUIDE)) {
      app().toggleBigPicture();
    }
  }

  // ---------- connect / disconnect toasts ----------

  // Sleek slide-in corner toast (top-right), independent of the bottom-center
  // status toasts in app.js so connect/disconnect notices never queue behind them.
  function toastController(message) {
    let host = document.getElementById("gamepad-toasts");
    if (!host) {
      host = document.createElement("div");
      host.id = "gamepad-toasts";
      document.body.appendChild(host);
    }
    const el = document.createElement("div");
    el.className = "toast controller-toast";
    el.textContent = message;
    host.appendChild(el);
    setTimeout(() => {
      el.classList.add("out");
      setTimeout(() => el.remove(), 320);
    }, 3200);
    // Refresh the glyph bar labels for the (possibly new) pad vendor.
    try { if (app().state && app().state.bigPicture) app().renderGlyphBar(); } catch (_) {}
  }

  window.addEventListener("gamepadconnected", (e) => {
    toastController(`Controller connected (${vendorOf(e.gamepad.id)})`);
  });
  window.addEventListener("gamepaddisconnected", (e) => {
    toastController(`Controller disconnected (${vendorOf(e.gamepad.id)})`);
  });

  // ---------- main loop ----------

  function tick() {
    let pads = [];
    try { pads = navigator.getGamepads ? [...navigator.getGamepads()] : []; } catch (_) {}
    for (const pad of pads) handlePad(pad);
    requestAnimationFrame(tick);
  }

  if (!loopRunning) {
    loopRunning = true;
    requestAnimationFrame(tick);
  }

  // Public surface used by app.js (glyph bar rendering).
  window.OGLGamepad = { vendorGlyphs, vendorOf };
})();