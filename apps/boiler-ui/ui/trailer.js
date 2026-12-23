// OpenBoiler UI — video trailer module: multi-source resolver (YouTube /
// Vimeo / PeerTube / Internet Archive / direct files), the unified 16:9 cover
// media stage at the top of the Game Detail sheet, and WebView2-safe embed
// mounting with a browser fallback. Nothing third-party loads until the user
// presses play; closing the sheet unloads audio instantly.

import { $, escapeHtml, fallbackCoverSvg, resolveCoverImage } from "./core.js";

// Trailer metadata arrives from the manifest in two forms (see boiler-core's
// `Trailer` enum): a plain https URL string or `{ url, poster?, title? }`.
export function trailerMeta(g) {
  const t = g && g.trailer;
  if (!t) return null;
  if (typeof t === "string") return { url: t, poster: null, title: "" };
  if (typeof t.url === "string" && t.url) {
    return { url: t.url, poster: typeof t.poster === "string" ? t.poster : null, title: typeof t.title === "string" ? t.title : "" };
  }
  return null;
}

// Smart multi-source trailer resolver. Returns null for anything that is not
// https or not a supported source (unknown hosts never get embedded):
//   - direct .mp4/.webm/.ogv/.m3u8        -> native HTML5 <video>
//   - YouTube / youtu.be / nocookie       -> youtube-nocookie.com embed
//   - Vimeo                               -> player.vimeo.com embed
//   - PeerTube (/w/<id>, /videos/watch/)  -> <origin>/videos/embed/<id>
//   - Internet Archive (/details/<id>)    -> archive.org/embed/<id>
export function resolveTrailer(g) {
  const meta = trailerMeta(g);
  if (!meta || !/^https:\/\//i.test(meta.url)) return null;
  let u;
  try { u = new URL(meta.url); } catch (_) { return null; }
  const host = u.hostname.toLowerCase().replace(/^www\./, "");
  const path = u.pathname;
  // WebView2/Tauri origin parameters keep embeds from rejecting the frame.
  let origin = "";
  try { origin = encodeURIComponent(window.location.origin); } catch (_) { /* headless */ }
  // Direct / self-hosted video files.
  if (/\.(mp4|webm|ogv|m3u8)$/i.test(path)) {
    return { kind: "direct", src: meta.url, poster: meta.poster, title: meta.title, pageUrl: meta.url };
  }
  // YouTube (watch / short / embed links).
  if (host === "youtube.com" || host === "m.youtube.com" || host === "youtube-nocookie.com") {
    const id = path.startsWith("/watch") ? u.searchParams.get("v")
      : (path.match(/^\/(?:embed|shorts)\/([\w-]+)/) || [])[1];
    if (id && /^[\w-]{6,}$/.test(id)) {
      return { kind: "iframe", src: `https://www.youtube-nocookie.com/embed/${encodeURIComponent(id)}?rel=0&autoplay=1${origin ? `&origin=${origin}` : ""}`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  if (host === "youtu.be") {
    const id = path.slice(1).split("/")[0];
    if (id && /^[\w-]{6,}$/.test(id)) {
      return { kind: "iframe", src: `https://www.youtube-nocookie.com/embed/${encodeURIComponent(id)}?rel=0&autoplay=1${origin ? `&origin=${origin}` : ""}`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // Vimeo (/123456789).
  if (host === "vimeo.com") {
    const id = (path.match(/^\/(\d+)/) || [])[1];
    if (id) {
      return { kind: "iframe", src: `https://player.vimeo.com/video/${id}?autoplay=1${origin ? `&widget_referrer=${encodeURIComponent(window.location.origin)}` : ""}`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // PeerTube instances (/w/<uuid-or-id>, /videos/watch/<id>, already-embedded).
  if (host !== "youtube.com" && host !== "vimeo.com") {
    const pt = path.match(/^\/(?:w|videos\/watch)\/([\w-]+)/) || path.match(/^\/videos\/embed\/([\w-]+)/);
    if (pt) {
      return { kind: "iframe", src: `${u.origin}/videos/embed/${encodeURIComponent(pt[1])}?autoplay=1`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  // Internet Archive detail pages.
  if (host === "archive.org" || host.endsWith(".archive.org")) {
    const id = (path.match(/^\/details\/([^/]+)/) || [])[1];
    if (id) {
      return { kind: "iframe", src: `https://archive.org/embed/${encodeURIComponent(id)}`, poster: meta.poster, title: meta.title, pageUrl: meta.url };
    }
  }
  return null;
}

// Subtle catalog/library indicator for games with a playable video trailer.
// Only badges when the URL actually resolves to a supported source, so a dead
// or unknown link never promises playback.
export function trailerBadge(g) {
  if (!g || !resolveTrailer(g)) return "";
  const title = trailerMeta(g)?.title;
  return `<span class="pill trailer-badge" title="${title ? escapeHtml(`Trailer: ${title}`) : "Has a video trailer"}">&#127916; Trailer</span>`;
}

// ---------- unified cover media stage ----------
// ONE single 16:9 media stage at the top of the Game Detail sheet: the cover
// banner and the trailer player are the same element. Games with a trailer get
// a sleek "▶ Watch Trailer" badge on the cover; pressing it swaps the cover
// in-place for the active video/iframe player plus a subtle "✕ Show Cover"
// toggle back. Games without a trailer show the plain cover banner.

export function mediaStageHtml(g) {
  const tr = resolveTrailer(g);
  const coverSrc = resolveCoverImage(g);
  // No artwork and no trailer: there is nothing to show — skip the stage.
  if (!coverSrc && !tr) return "";
  const art = coverSrc
    ? `<img class="media-stage-cover" src="${coverSrc}" alt="" loading="eager" decoding="async" onerror="this.remove()" />`
    : fallbackCoverSvg(g);
  return `
    <div class="media-stage" id="media-stage" data-has-trailer="${tr ? "1" : "0"}">
      ${art}
      ${tr ? `<button class="trailer-watch-badge btn" id="trailer-play" data-trailer-action="play" type="button" title="Play the gameplay trailer in-app">&#9654; Watch Trailer</button>` : ""}
    </div>
    <div class="media-stage-fallback hidden" id="media-stage-fallback">
      ${tr ? `<a class="meta ext-link" href="${escapeHtml(tr.pageUrl)}" target="_blank" rel="noreferrer" title="Opens in your system browser">Open Trailer in Browser &#8599;</a>` : ""}
    </div>`;
}

// WebView2-safe player element: proper referrer policy, autoplay/fullscreen/
// picture-in-picture permissions, and a black backdrop so embeds never flash.
function buildPlayerEl(tr) {
  let el;
  if (tr.kind === "direct") {
    el = document.createElement("video");
    el.controls = true;
    el.playsInline = true;
    el.preload = "metadata";
    el.autoplay = true;
    if (tr.poster) el.poster = tr.poster;
    el.src = tr.src;
  } else {
    el = document.createElement("iframe");
    el.src = tr.src;
    el.allow = "autoplay; fullscreen; encrypted-media; picture-in-picture";
    el.referrerPolicy = "strict-origin-when-cross-origin";
    el.title = tr.title || "Game trailer";
  }
  return el;
}

// Instant loading feedback: a sleek centered spinner + "Loading trailer…"
// overlay sits on top of the 16:9 stage while the <iframe>/<video> loads and
// fades out cleanly once media fires `load` / `loadeddata`. A safety timeout
// guarantees the spinner can never get stuck (offline embeds, slow CDNs).
const TRAILER_SPINNER_TIMEOUT_MS = 9000;

function attachTrailerSpinner(stage, media) {
  const spinner = document.createElement("div");
  spinner.className = "trailer-loading";
  spinner.setAttribute("role", "status");
  spinner.innerHTML = `<span class="trailer-spinner" aria-hidden="true"></span><span class="trailer-loading-label">Loading trailer&hellip;</span>`;
  stage.appendChild(spinner);
  let settled = false;
  const dismiss = () => {
    if (settled) return;
    settled = true;
    spinner.classList.add("done"); // CSS fades it out, then it is removed
    setTimeout(() => spinner.remove(), 300);
  };
  media.addEventListener("load", dismiss);       // iframe finished loading
  media.addEventListener("loadeddata", dismiss); // <video> has its first frame
  media.addEventListener("error", dismiss);      // failed load: never stick
  setTimeout(dismiss, TRAILER_SPINNER_TIMEOUT_MS);
}

// Swaps the stage cover in-place for the active player (plus a subtle
// "✕ Show Cover" toggle). Returns false when the game has no trailer.
export function mountTrailer(g) {
  const tr = resolveTrailer(g);
  const stage = $("media-stage");
  if (!tr || !stage) return false;
  stopTrailerPlayback(); // idempotent: never stack two players
  const media = buildPlayerEl(tr);
  attachTrailerSpinner(stage, media);
  stage.appendChild(media);
  stage.classList.add("playing");
  const badge = $("trailer-play");
  if (badge) badge.remove();
  const toggle = document.createElement("button");
  toggle.className = "trailer-show-cover btn";
  toggle.id = "trailer-show-cover";
  toggle.type = "button";
  toggle.title = "Switch back to the cover art";
  toggle.setAttribute("data-trailer-action", "cover");
  toggle.innerHTML = "&#x2715; Show Cover";
  stage.appendChild(toggle);
  const fallback = $("media-stage-fallback");
  if (fallback) fallback.classList.remove("hidden");
  return true;
}

// Switches the stage back to the cover art and stops any playing media.
export function showCoverAgain(g) {
  stopTrailerPlayback();
  const stage = $("media-stage");
  if (!stage) return false;
  stage.classList.remove("playing");
  const toggle = $("trailer-show-cover");
  if (toggle) toggle.remove();
  const badge = document.createElement("button");
  badge.className = "trailer-watch-badge btn";
  badge.id = "trailer-play";
  badge.type = "button";
  badge.title = "Play the gameplay trailer in-app";
  badge.setAttribute("data-trailer-action", "play");
  badge.innerHTML = "&#9654; Watch Trailer";
  stage.appendChild(badge);
  const fallback = $("media-stage-fallback");
  if (fallback) fallback.classList.add("hidden");
  return true;
}

// Closing the detail sheet must kill audio instantly: dropping the <video>/
// <iframe> node unloads whatever was playing. Any in-flight loading spinner
// goes with it so a later open never inherits a stale overlay.
export function stopTrailerPlayback() {
  const stage = $("media-stage");
  if (!stage) return;
  const media = stage.querySelector("video, iframe");
  if (media) {
    if (media.tagName === "VIDEO") { try { media.pause(); } catch (_) { /* already stopped */ } }
    media.remove();
  }
  stage.querySelectorAll(".trailer-loading").forEach((s) => s.remove());
  stage.classList.remove("playing");
}

// Gamepad/keyboard toggle used by gamepad.js [X]/[A]: starts the trailer for
// the open detail sheet when idle, stops playback (back to the cover) when
// something is playing. Returns false when the game has no trailer.
export function toggleTrailerPlayback() {
  const stage = $("media-stage");
  if (!stage || stage.dataset.hasTrailer !== "1") return false;
  if (stage.querySelector("video, iframe")) { showCoverAgain(window.state.selectedGame); return true; }
  return mountTrailer(window.state.selectedGame);
}

// Wires the unified stage's controls via ONE delegated listener on the detail
// overlay, installed once at startup. Per-button listeners attached right after
// a panel re-render are fragile: any later innerHTML swap (favorite toggle,
// collection chips, batched refreshes) destroys the bound node and the next
// click lands on nothing — the classic "first click does nothing" bug. The
// delegated handler survives every re-render and resolves the game from
// `state.selectedGame` at click time, so ▶ Watch Trailer works 100% reliably
// on the very first press of a freshly opened sheet. Idempotent: safe to call
// repeatedly; only the first call attaches anything.
export function wireTrailerControls() {
  const overlay = $("detail-overlay");
  if (!overlay || overlay.dataset.trailerWired === "1") return;
  overlay.dataset.trailerWired = "1";
  overlay.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-trailer-action]");
    if (!btn) return;
    const g = window.state && window.state.selectedGame;
    if (!g) return;
    if (btn.dataset.trailerAction === "play") mountTrailer(g);
    else if (btn.dataset.trailerAction === "cover") showCoverAgain(g);
  });
}
