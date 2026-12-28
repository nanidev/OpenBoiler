// OpenBoiler Catalog view — card/row rendering, trust & availability badges,
// and the batched / progressive grid pipeline (split out of app.js so every UI
// module stays under the ~650-line budget). Registers `renderCatalog` and
// `scheduleCatalogBatches` on core.js's `actions` registry at module init.

import {
  state, actions, $, escapeHtml, toast, fallbackCoverSvg, resolveCoverImage, cardArtwork,
  allGames, isInstalled, primaryInstallButton, isBundledSeedSource, isDemoSource,
} from "./core.js";
import { trailerBadge } from "./trailer.js";
import { filteredGames, renderPlayabilityPills } from "./collections.js";
import { openDetail } from "./detail_ui.js";
import { startInstall } from "./downloads_ui.js";
import { launchInstalledGame } from "./library_ui.js";
import { applyBigPictureFocus } from "./bigpicture.js";
import { applyRovingTabindex } from "./kb_nav.js";

const { invoke } = window.__TAURI__.core;

// ---------- catalog playability & filters ----------
// (Pure shared state helpers — allGames, hostTargetKey, effectiveTarget,
// externalUrlFor, isInstalled, isInLibrary, detectedInstallFor,
// isBundledSeedSource, isDemoSource — live in core.js, and the query/genre/
// playability filtering + pill rendering (GENRE_KEYWORDS, filteredGames,
// catalogPillCounts, renderPlayabilityPills) live in collections.js, so the
// module graph stays a strict DAG with zero circular imports.)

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
// (primaryInstallButton lives in core.js next to the state helpers it reads.)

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
// Every re-render bumps `state.catalogBatch.token`, so rapid typing / filter
// changes cancel in-flight batches instead of landing stale cards.

const CATALOG_BATCH = 16;
let catalogBatchRaf = 0;
let catalogObserver = null;
// The batched-catalog state (games / index / token) lives on core.js `state`
// (`state.catalogBatch`) so bigpicture.js's focus ring can prefetch the next
// batch without importing this module — the dependency graph stays a DAG.

function shelfCardHtml(g, priority, stagger = -1) {
  // `stagger` drives the cascaded entrance animation (capped at the first 16
  // visible cards so scrolling stays instant).
  return `
      <article class="card" data-game="${escapeHtml(g.id)}" tabindex="-1"${stagger >= 0 ? ` style="--stagger:${stagger}"` : ""}>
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

function denseRowHtml(g, stagger = -1) {
  // Real 16:9 cover thumbnail (bundled covers/<id>.png when available); the
  // deterministic monogram SVG sits underneath and removes itself cleanly on
  // load error. `stagger` drives the cascaded entrance animation (capped at
  // the first 16 visible cards so scrolling stays instant).
  const coverSrc = resolveCoverImage(g);
  return `
      <div class="row" data-game="${escapeHtml(g.id)}" tabindex="-1"${stagger >= 0 ? ` style="--stagger:${stagger}"` : ""}>
        <div class="dense-art">${fallbackCoverSvg(g)}${coverSrc ? `<img src="${coverSrc}" alt="" loading="lazy" decoding="async" onerror="this.remove()" />` : ""}</div>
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
  // [data-run-setup] buttons are handled by ONE delegated document listener
  // (installed near the bottom of app.js) covering every render surface.
  // Adopt a detected external installation into the Library and launch it.
  for (const btn of grid.querySelectorAll("[data-adopt]")) {
    if (btn.dataset.wired) continue;
    btn.dataset.wired = "1";
    btn.addEventListener("click", async () => {
      try {
        const entry = await invoke("adopt_external_install", { execPath: btn.dataset.adopt });
        toast(`Adopted ${entry.game_id} into the Library`, "success");
        await actions.refreshInstalled();
        actions.renderAll();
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
  const batch = state.catalogBatch;
  if (token !== batch.token) return false;
  const grid = $("catalog-grid");
  const end = Math.min(batch.index + CATALOG_BATCH, batch.games.length);
  if (batch.index >= end) return false;
  // Big Picture Mode always appends shelf cover cards (see effectiveMode).
  const shelf = effectiveMode() === "shelf";
  const html = [];
  for (let i = batch.index; i < end; i++) {
    // The first 8 visible shelf cards get fetchpriority="high"; everything
    // else lazy-decodes. Dense rows use real covers when available.
    const priority = shelf && i < 8;
    // Cascaded entrance stagger, capped at the first 16 visible cards.
    const stagger = i < 16 ? i : -1;
    html.push(shelf
      ? shelfCardHtml(batch.games[i], priority, stagger)
      : denseRowHtml(batch.games[i], stagger));
  }
  grid.insertAdjacentHTML("beforeend", html.join(""));
  wireCatalogCards([...grid.children].slice(batch.index, end));
  batch.index = end;
  applyRovingTabindex(); // keep exactly one tabbable card as batches append
  return batch.index < batch.games.length;
}

export function scheduleCatalogBatches(token) {
  cancelAnimationFrame(catalogBatchRaf);
  const step = () => {
    if (token !== state.catalogBatch.token) return; // cancelled by a newer render
    if (!appendCatalogBatch(token)) return;         // done or stale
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
      if (entry.isIntersecting) scheduleCatalogBatches(state.catalogBatch.token);
    }
  }, { rootMargin: "600px 0px" });
  catalogObserver.observe(sentinel);
}

// Big Picture Mode always renders the 16:9 cover-card shelf grid, even when
// the desktop preference is the dense list view: horizontal `.row` cards get
// squished inside BP's 4-column grid and clip their Install buttons off-screen.
// `state.mode` itself is never mutated here, so exiting Big Picture restores
// the user's chosen desktop grid/list layout cleanly.
function effectiveMode() { return state.bigPicture ? "shelf" : state.mode; }

export function renderCatalog() {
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
  // Class toggles follow the effective mode so BP never renders `.dense` rows
  // inside its 4-column grid while the desktop preference stays untouched.
  grid.classList.toggle("grid", effectiveMode() === "shelf");
  grid.classList.toggle("dense", effectiveMode() !== "shelf");
  // No inline column overrides: the responsive auto-fill grid in styles.css
  // owns the layout. A fixed `repeat(N, minmax(230px, 300px))` track set here
  // overflowed narrow panes and pushed cards under #sidebar.

  // Cancel any in-flight batched appends from a previous filter/search state.
  const batch = state.catalogBatch;
  batch.token++;
  cancelAnimationFrame(catalogBatchRaf);
  grid.innerHTML = "";
  batch.games = games;
  batch.index = 0;

  // First batch renders synchronously so the viewport is never empty.
  appendCatalogBatch(batch.token);
  if (batch.index < batch.games.length) {
    scheduleCatalogBatches(batch.token);
    ensureCatalogSentinel();
  }
  // Keep the Big Picture focus ring valid when filters shrink the list; with an
  // empty result set the hero banner hides so no stale game art lingers.
  state.bpFocusIndex = Math.min(state.bpFocusIndex, Math.max(0, games.length - 1));
  applyBigPictureFocus();
  applyRovingTabindex();
}

// Catalog Favorites pill: mirrors the Library "Favorites only" filter so both
// surfaces stay in sync and favorites are one click away from the catalog.
export function syncFavoritePills() {
  const on = !!state.filters.favoritesOnly;
  $("catalog-favorites-pill").classList.toggle("active", on);
  $("lib-favorites-only").checked = on;
}

// Late-bound orchestrator actions for app.js / bigpicture.js / collections.js.
Object.assign(actions, { renderCatalog, scheduleCatalogBatches });