// OpenBoiler unified controller support — zero-dependency, dual backend.
//
//   1. Native Windows XInput poller (main.rs): a ~60 Hz background thread that
//      dynamically loads xinput1_4.dll / xinput9_1_0.dll and emits
//      `boiler://gamepad-input` Tauri events on every state change. WebView2
//      frequently ignores pre-connected controllers or drops
//      `gamepadconnected` events, so this backend makes Xbox pads work even
//      when they were plugged in before OpenBoiler launched.
//   2. HTML5 Gamepad API: polled continuously via requestAnimationFrame —
//      never waiting for `gamepadconnected` — so PlayStation / Switch / generic
//      pads (and Windows pads when the native poller is unavailable, e.g. on
//      Linux/macOS) work immediately out of the box too.
//
// Both feeds are normalized into one virtual pad and drive 2D card navigation,
// activation, view cycling and Big Picture toggling in BOTH normal desktop mode
// and Big Picture Mode:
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

  // Standard Gamepad API button indices. Guide lives at 16 for XInput-style
  // pads surfaced through the native poller; index 12 is strictly DPAD.UP in
  // the standard mapping, so it must never double as a Guide binding.
  const BTN = {
    A: 0, B: 1, X: 2, Y: 3,
    LB: 4, RB: 5, LT: 6, RT: 7,
    BACK: 8, START: 9, GUIDE: 16,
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
      // Settings → Controllers glyph style override ("auto" keeps vendor detection).
      const override = app().state && app().state.settings && app().state.settings.glyph_style;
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

  // Deadzone honors the Settings → Controllers slider (0.15–0.60); falls back
  // to the compiled-in default when no setting is loaded yet.
  function activeDeadzone() {
    try {
      const v = Number(app().state && app().state.settings && app().state.settings.stick_deadzone);
      if (Number.isFinite(v) && v >= 0.15 && v <= 0.6) return v;
    } catch (_) { /* app.js not ready yet */ }
    return DEADZONE;
  }

  function axisValue(v) {
    return Math.abs(v) < activeDeadzone() ? 0 : v;
  }

  // Controller input is paused while OpenBoiler's window is unfocused OR a
  // launched game is currently running, so playing a game with the same pad
  // never sends ghost D-Pad/A clicks to OpenBoiler in the background. The
  // native XInput poller (main.rs) applies the same pause on its side; this
  // guard covers the HTML5 Gamepad API feed and any stale native events.
  function controllerInputPaused() {
    try { if (!document.hasFocus()) return true; } catch (_) { /* headless */ }
    const s = app().state;
    return !!(s && s.gameRunning);
  }

  // ---------- controller-presence bookkeeping ----------

  // Marks that a pad is alive: flips the desktop focus ring on and parks the
  // initial card focus on index 0 so D-Pad Down/Right moves visibly right away.
  function markControllerActive() {
    const s = app().state;
    if (!s) return;
    if (s.gamepadActive) return;
    s.gamepadActive = true;
    try {
      if (s.view === "catalog" && !s.bigPicture) s.bpFocusIndex = 0;
      if (typeof window.applyBigPictureFocus === "function") window.applyBigPictureFocus();
    } catch (_) { /* app.js not ready yet */ }
  }

  // ---------- 2D spatial navigation ----------

  function moveFocus(dx, dy) {
    const s = app().state;
    if (!s || s.view !== "catalog") return;
    app().moveBpFocus(dx, dy);
  }

  // Direction hold with initial delay + smooth repeat. Returns the active
  // direction ("up"/"down"/"left"/"right") or null when nothing is held.
  function readDirection(dxIn, dyIn) {
    const dir = dxIn < 0 ? "left" : dxIn > 0 ? "right" : dyIn < 0 ? "up" : dyIn > 0 ? "down" : null;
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

  // Shared post-navigation housekeeping: keep the focused card in view and,
  // near the bottom of the rendered list, pull the next catalog batch early.
  function stepDirection(dir) {
    const dx = dir === "left" ? -1 : dir === "right" ? 1 : 0;
    const dy = dir === "up" ? -1 : dir === "down" ? 1 : 0;
    moveFocus(dx, dy);
    const s = app().state;
    if (!s) return;
    const grid = document.getElementById("catalog-grid");
    if (!grid) return;
    const cards = [...grid.querySelectorAll("[data-game]")];
    const focused = cards[s.bpFocusIndex];
    if (focused) {
      // Top-row guard: horizontal movement across the first card row must never
      // trigger vertical auto-scroll. The glyph-bar `scroll-margin-bottom` makes
      // block:"nearest" yank a top-row card up by ~100px whenever the edge check
      // trips (hero banner height changes make it trip intermittently per card),
      // which is exactly the "page scrolls down on some cards" jolt. app.js's
      // moveBpFocus already parks the container at scrollTop = 0 for row-0 focus.
      const firstTop = cards[0].offsetTop;
      let cols = 1;
      for (let i = 1; i < cards.length; i++) {
        if (cards[i].offsetTop > firstTop) break;
        cols++;
      }
      if (s.bpFocusIndex < cols) return;
      const rect = focused.getBoundingClientRect();
      if (rect.bottom > window.innerHeight - NAV_EDGE_MARGIN * 4 ||
          rect.top < NAV_EDGE_MARGIN) {
        // Honor prefers-reduced-motion via app.js's shared helper.
        let behavior = "smooth";
        try { if (typeof window.uiScrollBehavior === "function") behavior = window.uiScrollBehavior(); } catch (_) {}
        focused.scrollIntoView({ block: "nearest", inline: "nearest", behavior });
      }
    }
  }

  // X-button favorite toggle for the focused catalog card. Delegates to app.js's
  // shared `toggleFavoriteGame` so the hero [X] pill and controller X button can
  // never drift apart; works in both desktop and Big Picture modes.
  async function toggleFavoriteBpFocus() {
    const s = app().state;
    if (!s || s.view !== "catalog") return;
    // bpFocusedGame() is the app's own accessor for the focused catalog card.
    const g = window.bpFocusedGame ? window.bpFocusedGame() : null;
    if (!g) return;
    if (typeof window.toggleFavoriteGame === "function") { await window.toggleFavoriteGame(g.id); return; }
    try {
      const meta = window.metaFor(g.id);
      await window.__TAURI__.core.invoke("set_favorite", { gameId: g.id, favorite: !meta.favorite });
      await window.refreshInstalled();
      window.renderAll();
      window.toast(meta.favorite ? `Removed ${g.title} from favorites` : `Added ${g.title} to favorites`, "success");
    } catch (_) { /* backend unavailable (plain browser dev) */ }
  }

  // ---------- per-view control navigation (Library / Downloads / Sources / Settings) ----------

  // The active view's container element, or null when the view uses its own
  // dedicated navigation (catalog grid, library rows).
  function stepableView() {
    const s = app().state;
    if (!s || !["downloads", "sources", "settings"].includes(s.view)) return null;
    return document.getElementById(`${s.view}-view`);
  }

  // Visible focusable controls inside a container, in DOM order.
  function viewFocusables(container) {
    return [...container.querySelectorAll(
      'button:not([disabled]), input:not([disabled]), select:not([disabled]), a[href]'
    )].filter((el) => {
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0; // skip hidden/collapsed controls
    });
  }

  // Step DOM focus through the visible controls of Downloads / Sources /
  // Settings. `dir` is -1 (up/left), +1 (down/right) or 0 (park on the first
  // control, used when entering a view). The glowing controller ring (.bp-focus)
  // tracks the focused control exclusively so couch users always see where they
  // are. Shared with app.js's arrow-key chrome-focus guard via window.gpStepView.
  function stepViewControls(dir) {
    const container = stepableView();
    if (!container) return;
    const items = viewFocusables(container);
    if (!items.length) return;
    let next;
    if (dir === 0) {
      next = items[0];
    } else {
      let i = items.findIndex((el) => el.classList.contains("bp-focus"));
      if (i < 0) i = items.findIndex((el) => el === document.activeElement);
      if (i < 0) i = dir > 0 ? -1 : 0;
      next = items[(i + dir + items.length) % items.length];
    }
    container.querySelectorAll(".bp-focus").forEach((el) => el.classList.remove("bp-focus"));
    next.classList.add("bp-focus");
    try { next.focus({ preventScroll: true }); } catch (_) { /* detached */ }
    try { next.scrollIntoView({ block: "nearest", inline: "nearest" }); } catch (_) { /* detached */ }
  }

  // ---------- Quick Overlay button navigation ----------

  function overlayButtons() {
    return [...document.querySelectorAll("#bp-panel .bp-action")];
  }

  function navigateOverlay(dir) {
    const btns = overlayButtons();
    if (!btns.length) return;
    let i = btns.findIndex((b) => b.classList.contains("bp-focus"));
    if (i < 0) i = btns.findIndex((b) => b === document.activeElement);
    if (i < 0) i = dir > 0 ? -1 : 0;
    const next = btns[(i + dir + btns.length) % btns.length];
    // Exclusive glowing ring on the focused action so couch users always see
    // where they are; preventScroll keeps the overlay from being yanked around.
    btns.forEach((b) => b.classList.remove("bp-focus"));
    next.classList.add("bp-focus");
    try { next.focus({ preventScroll: true }); } catch (_) { /* detached */ }
  }

  // ---------- Game Detail sheet button navigation ----------

  function detailButtons() {
    const ov = document.getElementById("detail-overlay");
    if (!ov) return [];
    // Buttons, links AND inputs (the new-collection field must be reachable by
    // D-pad so [A] can open the On-Screen Keyboard for it). #detail-close is a
    // non-focusable span and stays out of the walk: B/Back/Y closes the sheet.
    const all = [...ov.querySelectorAll("button:not([disabled]), a[href], input:not([disabled])")]
      .filter((el) => el.id !== "detail-close")
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && r.height > 0; // skip hidden/collapsed controls
      });
    // Intuitive D-pad order: primary actions in .hub-main first, then the
    // .hub-aside links/tags/collections, then anything else (media-stage
    // controls). Walking Down from Launch flows through the sheet instead of
    // jumping to ✕ at the top.
    const inMain = all.filter((el) => el.closest(".hub-main"));
    const inAside = all.filter((el) => el.closest(".hub-aside"));
    const rest = all.filter((el) => !el.closest(".hub-main") && !el.closest(".hub-aside"));
    return [...inMain, ...inAside, ...rest];
  }

  function navigateDetail(dir) {
    const btns = detailButtons();
    if (!btns.length) return;
    // Clear any stale controller focus ring inside the sheet first.
    const ov = document.getElementById("detail-overlay");
    if (ov) ov.querySelectorAll(".bp-focus").forEach((el) => el.classList.remove("bp-focus"));
    // No control currently carries the ring: start at index 0; otherwise step
    // from the focused/ring-marked stop with wraparound in both directions.
    let i = btns.findIndex((b) => b.classList.contains("bp-focus"));
    if (i < 0) i = btns.findIndex((b) => b === document.activeElement);
    const next = i < 0 ? btns[0] : btns[(i + dir + btns.length) % btns.length];
    // Mark the new stop exclusively and keep it visible: preventScroll stops the
    // browser from yanking the overlay, then scrollIntoView({ block/inline:
    // "nearest" }) guarantees the focused control is never outside the scrollport.
    next.classList.add("bp-focus");
    try { next.focus({ preventScroll: true }); } catch (_) { /* detached */ }
    try { next.scrollIntoView({ block: "nearest", inline: "nearest" }); } catch (_) { /* detached */ }
  }

  // ---------- unified action handling (both backends feed this) ----------

  // `pressed(name)` is an edge detector bound to one frame; `dirX`/`dirY` are
  // the raw direction inputs for that frame. Runs identically for the HTML5
  // Gamepad API and the native XInput event stream, so every binding works in
  // BOTH normal desktop mode and Big Picture Mode.
  function handleFrame(pressed, dirX, dirY) {
    const s = app().state;
    if (!s) return;

    // Couch quick-return modal: B / Start / Guide dismisses it (Resume Game).
    // Checked BEFORE the pause gate because the modal is summoned while a game
    // is running — i.e. exactly when input would otherwise be dropped.
    const couchOv = document.getElementById("couch-overlay");
    if (couchOv && !couchOv.classList.contains("hidden")) {
      if (pressed("b") || pressed("start") || pressed("guide")) {
        if (typeof app().closeCouchModal === "function") app().closeCouchModal();
      }
      return;
    }

    // Unfocused window or a running game: drop the frame entirely. Callers
    // keep snapshotting button/axis state while paused, so no stale edges fire
    // when input resumes.
    if (controllerInputPaused()) return;

    // --- Quick Overlay open: Left Stick AND D-Pad up/down walk its actions
    //     with hold-repeat, [A] clicks the focused action, B/Start/Guide close.
    if (app().quickOverlayOpen()) {
      const dir = readDirection(dirX, dirY);
      if (dir === "up") navigateOverlay(-1);
      if (dir === "down") navigateOverlay(1);
      if (pressed("a")) {
        const focused = document.activeElement;
        if (focused && focused.classList && focused.classList.contains("bp-action")) focused.click();
      }
      if (pressed("b") || pressed("start") || pressed("guide")) {
        app().closeQuickOverlay();
      }
      return;
    }

    // --- On-Screen Virtual Keyboard open: D-pad / Left Stick walks the key
    //     grid, [A] types the highlighted key, [X] backspaces, [Y] inserts a
    //     space, and B/Start closes it cleanly. Checked ABOVE every other modal
    //     branch so no input can ever fall through to the Catalog behind it.
    if (window.oskOpen && window.oskOpen()) {
      const dir = readDirection(dirX, dirY);
      if (dir) window.moveOsk(dir === "left" ? -1 : dir === "right" ? 1 : 0, dir === "up" ? -1 : dir === "down" ? 1 : 0);
      if (pressed("a")) window.pressOskKey();
      if (pressed("x")) window.oskBackspace();
      if (pressed("y")) window.oskSpace();
      if (pressed("b") || pressed("start")) window.closeOsk();
      return;
    }

    // --- Detail drawer open: full controller navigation inside the sheet. This
    //     branch also covers the Runners & Runtimes Quick Setup Guide modal,
    //     which renders inside #detail-overlay: D-Pad moves focus across its
    //     buttons/links/inputs, [A] activates the focused control, and B/Back/Y
    //     close it via closeDetail (which also stops trailer audio cleanly).
    //     Every input is consumed here — nothing leaks to the Catalog grid.
    if (detailOverlayOpen()) {
      if (pressed("b") || pressed("back") || pressed("y")) { app().closeDetail(); return; }
      const dir = readDirection(dirX, dirY);
      if (dir) navigateDetail(dir === "up" || dir === "left" ? -1 : 1);
      if (pressed("x")) { try { app().toggleTrailerPlayback(); } catch (_) { /* no trailer */ } }
      if (pressed("a")) {
        const focused = document.activeElement;
        const ov = document.getElementById("detail-overlay");
        // Big Picture + controller on the new-collection field: open the
        // On-Screen Keyboard directly instead of relying on a synthetic click.
        if (focused && focused.id === "detail-new-collection" && app().state && app().state.bigPicture) {
          try { window.openOsk(focused, "New Collection Name"); } catch (_) { /* osk.js not loaded */ }
        } else if (focused && ov && ov.contains(focused) && typeof focused.click === "function") {
          focused.click(); // inputs dispatch click → detail_ui.js opens the OSK
        } else {
          try { app().toggleTrailerPlayback(); } catch (_) { /* no trailer */ }
        }
      }
      return;
    }
    if (paletteOpen()) {
      if (pressed("b") || pressed("back")) app().closePalette();
      return;
    }

    // --- Guide / Back-Select toggles Big Picture ON/OFF from the controller in
    // BOTH modes (the modal branches above already consumed B/Back while a
    // drawer or overlay is open, so this only fires with no modal up).
    if (pressed("guide") || pressed("back")) {
      app().toggleBigPicture();
      return;
    }

    // --- Start / Menu opens the Quick Overlay in both modes.
    if (pressed("start")) {
      app().openQuickOverlay();
      return;
    }

    // --- LB / RB cycle all five Big Picture tabs one at a time in both modes:
    //     Catalog → Library → Downloads → Sources → Settings, wrapping cleanly
    //     at both ends (Catalog <-> Settings). app.js `cycleBpView` also parks
    //     focus on the new view's first interactive card/control.
    if (pressed("lb")) { app().cycleBpView(-1); return; }
    if (pressed("rb")) { app().cycleBpView(1); return; }

    // --- LT / RT: Big Picture quick filter ribbon in the Catalog; Settings tab
    //     cycling (General → Storage → Sources → Runners → Controllers) in the
    //     Settings view, so couch users never need the mouse for either.
    if (s.view === "catalog" && typeof app().cycleBpFilter === "function") {
      if (pressed("lt")) { app().cycleBpFilter(-1); return; }
      if (pressed("rt")) { app().cycleBpFilter(1); return; }
    }
    if (s.view === "settings" && typeof app().activateSettingsTab === "function") {
      const lt = pressed("lt");
      const rt = pressed("rt");
      if (lt || rt) {
        const tabs = ["general", "storage", "sources", "runners", "controllers"];
        let cur = 0;
        for (const t of document.querySelectorAll("#settings-tablist [role=tab]")) {
          if (t.getAttribute("aria-selected") === "true") cur = Math.max(0, tabs.indexOf(t.dataset.settingsTab));
        }
        const next = tabs[(cur + (rt ? 1 : -1) + tabs.length) % tabs.length];
        app().activateSettingsTab(next, true);
        return;
      }
    }

    // --- Library view: D-pad Up/Down walks the shelf cards and [data-librow]
    //     rows through the shared roving-tabindex stepper (same focus ring as
    //     arrow keys), Left/Right steps one item at a time across shelves, [A]
    //     launches the focused game or shelf card, [Y] opens its Configure
    //     drawer, and [X] toggles favorite.
    if (s.view === "library") {
      const dir = readDirection(dirX, dirY);
      if (dir && (dir === "up" || dir === "down")) {
        try { window.kbMove(0, dir === "down" ? 1 : -1); } catch (_) { /* app.js not ready */ }
        return;
      }
      if (dir && (dir === "left" || dir === "right")) {
        try { window.kbMove(dir === "right" ? 1 : -1, 0); } catch (_) { /* app.js not ready */ }
        return;
      }
      // The focused row or shelf card, falling back to the roving-tabindex stop
      // so [A]/[Y]/[X] work before the first D-pad press.
      const row = () => document.querySelector('#library-list [data-librow]:focus')
        || document.querySelector('#library-list [data-librow][tabindex="0"]');
      if (pressed("a")) {
        // A shelf card holds focus: launch its ▶ Play button.
        const card = document.querySelector("#library-shelves .steam-shelf-card:focus")
          || document.querySelector("#library-shelves .steam-shelf-card[tabindex='0']");
        if (card) {
          const launch = card.querySelector("[data-shelf-launch]");
          if (launch) { launch.click(); return; }
        }
        const btn = row()?.querySelector("[data-launch]");
        if (btn) { btn.click(); return; }
      }
      if (pressed("y")) {
        const btn = row()?.querySelector("[data-configure]");
        if (btn) { btn.click(); return; }
      }
      if (pressed("x")) {
        const btn = row()?.querySelector("[data-fav]");
        if (btn) { btn.click(); return; }
      }
      return; // Library has no horizontal grid navigation.
    }

    // --- Downloads / Sources / Settings: D-pad Up/Down steps through the
    //     visible focusable controls inside the view (glowing ring tracks the
    //     focused control), [A] activates it (buttons keep native click behavior).
    if (stepableView()) {
      const dir = readDirection(dirX, dirY);
      if (dir && (dir === "up" || dir === "down")) {
        stepViewControls(dir === "down" ? 1 : -1);
        return;
      }
      if (pressed("a")) {
        const el = document.activeElement;
        if (el && el.closest && el.closest(`#${s.view}-view`) && typeof el.click === "function") {
          el.click();
        }
        return;
      }
      return;
    }

    // --- X toggles favorite on the focused catalog card (both modes), with a
    //     toast confirming the new state.
    if (pressed("x")) { toggleFavoriteBpFocus(); return; }

    // --- Y shows details for the focused game (both modes).
    if (pressed("y")) { app().detailsBpFocus(); return; }

    // --- A activates the focused card: launch / install / adopt (both modes).
    if (pressed("a")) { app().activateBpFocus(); return; }

    // --- 2D spatial navigation with hold-repeat + edge auto-scroll (both modes).
    const dir = readDirection(dirX, dirY);
    if (dir) stepDirection(dir);
  }

  // Cross-backend edge dedupe (see the arbitration note below): records and
  // returns a rising edge for `name` unless the SAME button already fired from
  // the other backend within DEDUPE_WINDOW_MS. Directional holds never rely on
  // repeated edges, so swallowing a duplicate cannot stall navigation.
  function takeEdge(name) {
    const now = performance.now();
    const last = lastEdgeAt[name] || 0;
    if (now - last < DEDUPE_WINDOW_MS) return false;
    lastEdgeAt[name] = now;
    return true;
  }

  // ---------- HTML5 Gamepad API backend ----------

  // Dual-backend arbitration: on Windows an Xbox pad surfaces through BOTH the
  // native XInput stream and the Gamepad API, so a single press would fire
  // twice. The native poller only emits on state CHANGES, so at idle its event
  // stream is silent — a plain "native was live N ms ago" window cannot tell
  // whether the HTML5 frame or the pending native event will see a given press
  // first, and whichever wins still leaves the other free to fire the same edge
  // (the [LB]/[RB] tab cycle used to jump two tabs per press this way). The fix
  // is a per-button dedupe window shared by BOTH backends: once any backend has
  // delivered a rising edge for a button, the other backend's identical edge
  // within DEDUPE_WINDOW_MS is swallowed. Genuine rapid repeats (hold-repeat,
  // double-taps) stay far above the window and are never affected.
  const DEDUPE_WINDOW_MS = 150;
  const lastEdgeAt = Object.create(null); // button name -> performance.now() of last delivered edge

  function handleHtml5Pad(pad) {
    if (!pad || !pad.connected) return;
    markControllerActive();

    // Edge-detect against the previous frame, then snapshot this frame's
    // states for the next tick (snapshots stay fresh even while deferred so no
    // spurious edges appear when the native stream goes quiet).
    const was = prevButtons[pad.index] || [];
    const jpRaw = (index) => !!(pad.buttons[index] && pad.buttons[index].pressed && !was[index]);
    prevButtons[pad.index] = pad.buttons.map((b) => b.pressed);

    // Couch Select + Start quick-return chord: rising edge of Back+Start held
    // together, checked BEFORE the pause/deferral gates so it works even while
    // a game is running. app.js decides whether the setting enables it; when
    // the native XInput stream is live it emits the same event from Rust and
    // openCouchModal() de-duplicates.
    const backNow = !!(pad.buttons[BTN.BACK] && pad.buttons[BTN.BACK].pressed);
    const startNow = !!(pad.buttons[BTN.START] && pad.buttons[BTN.START].pressed);
    if (backNow && startNow && !(was[BTN.BACK] && was[BTN.START])) {
      try { if (typeof window.onCouchChord === "function") window.onCouchChord(); } catch (_) {}
    }

    // Left stick first; D-pad fills in when the sticks are centered.
    let dx = axisValue(pad.axes[0] || 0);
    let dy = axisValue(pad.axes[1] || 0);
    if (dx === 0) {
      if (pad.buttons[DPAD.LEFT] && pad.buttons[DPAD.LEFT].pressed) dx = -1;
      else if (pad.buttons[DPAD.RIGHT] && pad.buttons[DPAD.RIGHT].pressed) dx = 1;
    }
    if (dy === 0) {
      if (pad.buttons[DPAD.UP] && pad.buttons[DPAD.UP].pressed) dy = -1;
      else if (pad.buttons[DPAD.DOWN] && pad.buttons[DPAD.DOWN].pressed) dy = 1;
    }

    handleFrame(
      (name) => {
        const raw = {
          up: jpRaw(DPAD.UP), down: jpRaw(DPAD.DOWN), left: jpRaw(DPAD.LEFT), right: jpRaw(DPAD.RIGHT),
          a: jpRaw(BTN.A), b: jpRaw(BTN.B), x: jpRaw(BTN.X), y: jpRaw(BTN.Y),
          lb: jpRaw(BTN.LB), rb: jpRaw(BTN.RB), lt: jpRaw(BTN.LT), rt: jpRaw(BTN.RT),
          back: jpRaw(BTN.BACK), start: jpRaw(BTN.START),
          guide: jpRaw(BTN.GUIDE),
        }[name];
        return raw ? takeEdge(name) : false;
      },
      dx, dy,
    );
  }

  // ---------- native Windows XInput backend (boiler://gamepad-input) ----------

  let prevNative = null; // previous frame's normalized button states

  function handleNativeGamepad(payload) {
    const p = payload || {};
    markControllerActive();
    if (!p.connected) { prevNative = null; return; }

    const was = prevNative || {};
    const jpRaw = (name) => !!p[name] && !was[name];
    prevNative = {
      up: !!p.up, down: !!p.down, left: !!p.left, right: !!p.right,
      a: !!p.a, b: !!p.b, x: !!p.x, y: !!p.y,
      lb: !!p.lb, rb: !!p.rb, lt: !!p.lt, rt: !!p.rt,
      back: !!p.back, start: !!p.start, guide: !!p.guide,
    };

    let dx = 0, dy = 0;
    if (p.left) dx = -1; else if (p.right) dx = 1;
    if (p.up) dy = -1; else if (p.down) dy = 1;

    handleFrame((name) => (jpRaw(name) ? takeEdge(name) : false), dx, dy);
  }

  // Subscribe to the native poller's event stream. The canonical channel is
  // `boiler://gamepad-input`; guarded so a missing Tauri bridge (plain browser
  // dev) simply leaves the HTML5 backend in charge.
  try {
    const tauri = window.__TAURI__;
    if (tauri && tauri.event && typeof tauri.event.listen === "function") {
      tauri.event.listen("boiler://gamepad-input", (event) => handleNativeGamepad(event.payload));
    }
  } catch (_) { /* no Tauri bridge */ }

  // ---------- connect / disconnect toasts ----------

  // Controller notices flow through the unified toast center in app.js so they
  // share dedupe/auto-dismiss behavior and reposition for Big Picture Mode.
  function toastController(message) {
    try { window.toast(message); } catch (_) { /* app.js not ready yet */ }
    // Refresh the glyph bar labels for the (possibly new) pad vendor.
    try { if (app().state && app().state.bigPicture) app().renderGlyphBar(); } catch (_) {}
  }

  window.addEventListener("gamepadconnected", (e) => {
    markControllerActive();
    toastController(`Controller connected (${vendorOf(e.gamepad.id)})`);
  });
  window.addEventListener("gamepaddisconnected", (e) => {
    toastController(`Controller disconnected (${vendorOf(e.gamepad.id)})`);
  });

  // ---------- main loop ----------

  // Poll the backend's live game-process count (~2 Hz) so `state.gameRunning`
  // is fresh even when a game was launched from another surface. Failures are
  // silent: without the Tauri bridge (plain browser dev) nothing is running.
  let lastRunPollAt = 0;
  function pollGameRunning(now) {
    if (now - lastRunPollAt < 500) return;
    lastRunPollAt = now;
    const s = app().state;
    if (!s) return;
    try {
      const tauri = window.__TAURI__;
      if (tauri && tauri.core && typeof tauri.core.invoke === "function") {
        tauri.core.invoke("game_running_count").then((n) => { s.gameRunning = Number(n) > 0; }).catch(() => {});
      }
    } catch (_) { /* no Tauri bridge */ }
  }

  // Continuous polling: never waits for `gamepadconnected`, so a pad plugged in
  // before OpenBoiler launched is picked up on the very first frame.
  function tick() {
    const now = performance.now();
    pollGameRunning(now);
    let pads = [];
    try { pads = navigator.getGamepads ? [...navigator.getGamepads()] : []; } catch (_) {}
    for (const pad of pads) handleHtml5Pad(pad);
    requestAnimationFrame(tick);
  }

  if (!loopRunning) {
    loopRunning = true;
    requestAnimationFrame(tick);
  }

  // Public surface used by app.js (glyph bar rendering) and the arrow-key
  // chrome-focus guard (Downloads/Sources control stepping).
  window.OGLGamepad = { vendorGlyphs, vendorOf };
  window.gpStepView = stepViewControls;
})();