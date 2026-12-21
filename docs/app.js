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
// file degrades gracefully — same layering as the desktop app.
const LOCAL_COVER_IDS = new Set(SEED_GAMES.map((g) => g.id));

function gameArt(game) {
  const svg = gameArtSvg(game);
  if (!LOCAL_COVER_IDS.has(game.id)) return svg;
  return `<div class="demo-art-slot">${svg}<img src="./assets/covers/${escapeHtml(game.id)}.png" alt="" loading="lazy" onerror="this.remove()"></div>`;
}

// Small dense-row cover thumbnail (real PNG over the deterministic SVG).
function gameThumb(game) {
  return `<span class="demo-thumb">${gameArtSvg(game)}${LOCAL_COVER_IDS.has(game.id) ? `<img src="./assets/covers/${escapeHtml(game.id)}.png" alt="" loading="lazy" onerror="this.remove()">` : ""}</span>`;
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

  function runPhase() {
    const p = phases[phase];
    label.textContent = p.label;
    fill.className = "progress-fill" + (p.cls ? " " + p.cls : "");
    if (p.cls) {
      fill.style.width = "100%"; // pulse in place while verifying/extracting
    } else if (phase === 0) {
      const start = performance.now();
      const tick = () => {
        const t = Math.min(1, (performance.now() - start) / p.duration);
        fill.style.width = (t * 100).toFixed(1) + "%";
        if (t < 1) requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
    } else {
      fill.style.width = "100%";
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
      p.classList.toggle("active", on);
      p.setAttribute("aria-pressed", String(on));
      if (on) active = p;
    }
    moveThumb(active);
    if (scroll && active) {
      const target = document.querySelector(`[data-audience-section="${name}"]`);
      if (target) {
        target.scrollIntoView({ behavior: "smooth", block: "start" });
        active.focus({ preventScroll: true });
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
  initInviteBuilder();
  initQuickstartTabs();
  initCopyButtons();
});