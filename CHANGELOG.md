# Changelog

All notable changes to OpenBoiler are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.3.0] - 2026-12-29

### Added
- **Console-style "Session Complete / Playtime Gained" toast** — when the last launched game exits, Rust emits `boiler://game-exited` (game id + session seconds) after restoring the launcher window; the UI refreshes library state and toasts the session length and updated total playtime (e.g. "Session finished · Xonotic (+12m played · Total 3h 4m)").
- **Library quick-launch shelves** — the Library view now shows horizontal **Recently Played** (up to 6, sorted by last-played) and **Favorites** (up to 6) shelves of compact 16:9 shelf cards with cover art, playtime/last-played subtitles, one-click ▶ Play buttons, and click-to-open detail; hidden while searching or when a tag/collection filter is active.
- **Two-column Game Hub detail layout** — the detail sheet reorganizes below the media stage into a responsive `.hub-grid` (main column: title/favorite, playtime stats, telemetry strip, action buttons, Target & BLAKE3 digest table; sidebar: Official Links & Provenance card with 🌐 Website / 💻 Source Code buttons, clickable Genres & Tags chips that close the sheet and filter the Catalog instantly, and Collections/Shelves chips); collapses to one column under 860px.
- **Lazy bundled-seed provenance fetch** — `openDetail` now fetches and caches `bundled_seed_provenance` on first use and re-renders the sidebar links when it resolves.
- **Console-style bottom activity bar & Game Hub telemetry** — a persistent `#steam-footer-bar` under the main pane mirrors a console-style download strip: live phase (DOWNLOADING → VERIFYING → EXTRACTING), bytes, speed, ETA, and per-job counts while transfers run, a paused summary when suspended, and an idle "Manage Downloads" state otherwise; clicking it jumps to Downloads. The two-column Game Hub gained a compatibility/telemetry pill strip.
- **In-app HTTPS Setup Wizard downloader with auto-adopt** — games whose only release artifact is a GUI installer now offer a **⚙ Download & Run Setup** button on their Catalog card and detail sheet: OpenBoiler downloads the upstream wizard over HTTPS-only into a managed installers cache, runs it in-app (Windows SmartScreen / UAC remain the publisher trust boundary for binaries without digests), streams progress on `boiler://download-progress`, reports completion on `boiler://external-setup-done`, and auto-adopts the freshly installed executable into the Library when detection finds it (`run_external_installer` + `src/setup_installer.rs`).
- **Couch Mode & unified multi-vendor controller support** — `F11`, the topbar button, or `--couch-mode` opens a 10-foot console UI: dynamic hero stage for the focused game, D-pad/trigger-cycled quick filter ribbon, persistent controller glyph bar with Xbox / PlayStation / Nintendo vendor glyphs, LB/RB view switching, and a Start/Guide Quick Overlay. Input runs through dual backends — native Windows XInput polling plus the zero-dependency HTML5 Gamepad API loop (`ui/gamepad.js`) — with an On-Screen Virtual Keyboard (OSK, `ui/osk.js`) for controller-driven text entry, and a couch **Select + Start** chord that foregrounds OpenBoiler from any running game.
- **Local save-game Backup / Restore & couch quick-return chord** — per-game timestamped `.zip` backups of conventional save folders (plus configurable extra paths) with zip-slip-guarded restore (`boiler-core saves.rs`), surfaced on the detail sheet and Configure drawer; the Select + Start chord opens a Quick Return modal with Resume Game / Close Running Game.
- **Tabbed Settings, Storage Manager & Portable Mode** — five-tab Settings UI (General / Storage / Sources / Runners / Controllers) with arrow-key tab navigation, a storage breakdown of active installs vs `.revisions` vs download cache with one-click prune/clear actions, and `portable.flag` detection that anchors all data beside the executable.
- **Custom Collections & keyboard navigation shortcuts** — user-defined collections as checkbox chips on the game detail sheet with Catalog/Library filtering (persisted under `ogl.collections.v1`), plus arrow-key / Home / End roving-tabindex navigation across Catalog cards and Library rows with modal focus traps.
- **Multi-source gameplay trailers** — manifest-declared trailers (YouTube, Vimeo, PeerTube, Internet Archive, or direct `.mp4`/`.webm`) play click-to-play in a unified 16:9 cover/trailer media stage (`ui/trailer.js`) with 🎬 badges and a "Has Trailer" filter; nothing third-party loads until the user presses play.
- **Bundled seed catalog expanded from seventy-two to ninety-six games** — twenty-four new verified open-source titles join the offline first-launch catalog.

### Fixed
- **Setup installer URL validation extracted & unit-tested** — `validate_setup_url` (HTTPS-only, no whitespace/control characters) and `setup_filename` sanitization now have dedicated `#[cfg(test)]` coverage for scheme rejection, empty hosts, traversal segments, and query/fragment stripping.
- **Footer activity bar goes live immediately on UI-initiated installs** — `startInstall` / `startSetupInstaller` now optimistically seed an active queue row into `state.jobs` (kept in sync across polls until the backend reports the job), so `#steam-footer-bar` and the header badge transition to their live "DOWNLOADING 1 OF N" state on the very first frame of a fresh install instead of waiting for the next `queue_list` round-trip; completion, failure, and `boiler://external-setup-done` cleanup drop the synthetic row once backend truth arrives.

### Changed
- **Modular architecture cleanup across all crates** — behavior-preserving source organization only; no CLI flags, exit codes, or output formatting changed:
  - `boiler-core`: the oversized monolith modules were split into focused submodules — `extract` (mod + archive format handlers + installers + tests), `runner` (mod + detection + tests), `sources` (mod + invite parsing + tests), `install`, and `feedkey` — with identical public APIs.
  - `boiler-cli`: `src/main.rs` was split into three focused modules — `main.rs` (arg parsing, shared helpers, core manifest/install/verify/queue/launch/uninstall/updates/rollback/disk-usage/runners commands), `library_cmds.rs` (library listing/import/metadata/snapshot/desktop-entry commands), and `feed_cmds.rs` (sources list/add, catalog building, feed authoring/signing/publishing/verification, torrent limits).
  - `boiler-ui`: stylesheets were modularized (`styles.css`, `bigpicture.css`, `hub_views.css`), the monolithic `app.js` was split into focused ES modules (`core.js`, `library_ui.js`, `detail_ui.js`, `catalog_ui.js`, `downloads_ui.js`, `bigpicture.js`, `kb_nav.js`, `osk.js`, `gamepad_vendor.js`) wired through a typed `actions` registry that replaces the old `window.*` function bus, and the empty stub crate was removed.

## [1.2.5] - 2026-12-22

### Fixed
- **Repaired external download URLs** for Warfork, Frogatto, Stunt Rally, and Warmux — the "Get Installer" links now resolve to live upstream release assets instead of dead pages.
- **`openboiler.net` interaction fixes** — cover hover overlay layering no longer clips artwork, audience pill highlight state persists correctly after filtering, and `#top` anchor navigation scrolls smoothly again.

### Changed
- **Linux SuperTux AppImage and Linux PokerTH promoted to verified 1-click installs** — both targets now carry real digests and pass the full download/verify pipeline instead of being labeled external installers.

### Security
- **Hardened `verify_seed_links` against empty GitHub `/releases` pages** — transient API responses with zero assets are treated as soft failures for re-checking rather than silently passing or falsely dead-linking entries.

## [1.2.4] - 2026-12-22

### Added
- **Universal cross-platform package extraction** — the install engine now understands `.deb` (pure-Rust `ar` + `data.tar.*`, no root), macOS `.dmg` (read-only `hdiutil` mount with guaranteed detach), Windows `.msi` (administrative `msiexec /a` unpack, installer code never executed), InnoSetup `.exe` (via external `innoextract`), plus `.7z`, `.tar.xz`, `.tar.bz2`, single-binary/`.AppImage` artifacts, and nested `inner_archive` bundles — all behind the identical path-boundary/symlink guards and atomic install pipeline.
- **Automatic Linux AppImage FUSE resilience** — when `/dev/fuse` is unavailable, Native launch plans automatically carry `APPIMAGE_EXTRACT_AND_RUN=1` so AppImages extract-and-run without manual `libfuse2` setup; a missing executable bit is repaired before spawn.
- **Automatic external-install adoption** — a fast bounded sweep of standard OS install locations (`C:\Program Files*`, `%LOCALAPPDATA%`, `/Applications`, `/usr/games`, `/opt`, …) surfaces externally installed games as **▶ Play (Detected)** with one-click adopt actions in the Library.
- **Third-party runner/runtime auto-detection & quick setup guide** — structured `RunnerCapability` reporting (Wine/Umu/WSL2/7-Zip/Java/DOSBox/ScummVM/gamescope/MangoHud per OS) rendered as a live Detected vs Not Installed guide with official HTTPS download links.
- **Catalog playability, genre & sort filters** — playability pills with live counts (1-Click Install / Playable incl. Runners / External Installer / Installed), a genre dropdown, Featured/A→Z/size sorting, and a "Showing X of Y games" badge; unverified targets offer an honest **"Get Installer ↗"** external link through the validated URL gate instead of a broken in-app download.
- **All 72 custom 16:9 game covers** ship in both the desktop app and the website, with deterministic SVG fallbacks for anything missing.
- **`openboiler.net` SEO & sitemap foundations** — robots.txt, `sitemap.xml`, canonical URL, OpenGraph/Twitter cards, and SoftwareApplication JSON-LD structured data.

## [1.2.3] - 2026-12-21

### Added
- **Bundled seed catalog expanded from twenty to seventy-two verified open-source games** — fifty-two new titles join the offline first-launch catalog (Sauerbraten, Unvanquished, MegaGlest, Beyond All Reason, Battle for Wesnoth, Tales of Maj'Eyal, DDNet, StepMania, and many more), each with real digests or honestly labeled `unverified` reference entries.
- **Custom 16:9 cover artwork** — official open-source cover PNGs ship in both the desktop app (`ui/covers/`) and the website (`docs/assets/covers/`), layered over a deterministic SVG fallback so missing art degrades gracefully (Zero-K uses the SVG fallback; no redistributable official art).
- **Website SEO & Google indexing foundations** — `robots.txt`, `sitemap.xml`, canonical URL, OpenGraph/Twitter card metadata, `schema.org/SoftwareApplication` JSON-LD, and a crawlable static "growing verified catalog" directory listing every bundled game on openboiler.net.

### Changed
- **Unobstructed metadata badges** — trust/status pills moved off the cover artwork so titles and art stay readable in the catalog grid.
- **"External installer" labeling** — targets that are not self-contained portable archives are now labeled honestly as external installers instead of implying one-click portable installs.

## [1.2.2] - 2026-12-21

### Added
- **Bundled seed catalog expanded from eight to twenty verified games** — twelve new self-contained open-source titles join the offline first-launch catalog, each with real BLAKE3 + SHA-256 digests and exact byte sizes computed from freshly downloaded upstream artifacts: Unciv 5.0.8 (4X strategy), Cataclysm: Dark Days Ahead 0.I-1 tiles (survival roguelike), Flare v1.15 with the Empyrean campaign (isometric action RPG), 0 A.D. 0.28.0 (historical RTS, Linux AppImage), Veloren 0.18.0 (multiplayer voxel action RPG), FreeCiv 3.2.7 (turn-based 4X, Linux AppImage), Pioneer 20260907 (open-world space sim), Widelands 1.3.1 (colony & economy RTS, Linux AppImage), SuperTux 0.7.0.1 portable (2D platformer), OpenRA release-20250330 portable zip (classic RTS remake with Red Alert / Tiberian Dawn / Dune 2000), OpenRA Modpacks (per-mod Linux AppImage), and Dungeon Crawl Stone Soup (Tiles) 0.35.0 (roguelike). Targets without a standalone portable archive are listed honestly as `unverified` reference entries with install notes.

### Changed
- **Minetest entry refreshed to Luanti 5.18.1** — the bundled `"minetest"` id is kept for backward compatibility with existing installs, but the entry now presents as *Luanti (formerly Minetest)* with the official `https://luanti.org` homepage, updated Windows/macOS portable assets (`bin/luanti.exe`, universal `.app` bundles), and fresh digests.
- **SuperTuxKart 1.4 → 1.5** — refreshed release URLs, sizes, and digests (note: the Linux archive is now `.tar.gz`).
- **OpenTTD 14.1 → 16.0** — refreshed CDN URLs, sizes, and digests.
- Existing entries re-audited against upstream: Teeworlds 0.7.5, Xonotic 0.8.6, Warzone 2100 4.7.0, Shattered Pixel Dungeon 4.0.4, and Endless Sky 0.11.4 are all still the latest stable portable releases — no changes needed.

## [1.2.1] - 2026-12-21

### Fixed
- **No more blank console window on Windows** — release builds of `boiler-ui.exe` now compile with the native Windows GUI subsystem (`#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`), so launching the app (including from the NSIS installer's finish-launch step) no longer flashes an empty CMD / Windows Terminal window. Debug builds keep console output for `cargo run`.
- **Dynamic viewport shell with pinned sidebar & topbar** — the desktop shell is locked to the window height (`html, body { height: 100%; overflow: hidden; }` with a flex layout) so it adapts smoothly on resize/maximize. The sidebar nav list scrolls independently while the `↻ Refresh` button and `Ctrl+K` command-palette hint stay pinned at the bottom-left, the topbar stays pinned at the top, and only the active view's content area scrolls.

## [1.2.0] - 2026-12-20

### Added
- **Bundled offline seed catalog** — eight real open-source games ship with the app and are available on first launch with zero network access: Teeworlds, Minetest (VoxeLibre), Super Tux Kart, Xonotic, OpenTTD, Warzone 2100, Shattered Pixel Dungeon, and Endless Sky. Each entry carries license, homepage, source URL, and redistribution provenance.
- **Multi-mirror downloads** — catalog entries can declare fallback mirrors; downloads try each mirror in order with per-mirror failure reporting and one-click retry from the Downloads view or `boiler-cli queue retry`.
- **Persistent transfer queue** — queued/active/paused/done/error states with live speed, ETA, pause/resume/cancel, and digest-verification badges.
- **Folder scanning & local imports** — recursively scan a folder for launchable games (`.exe`, AppImage, native binaries) and import them into the library with duplicate detection (`scan-folder`, `import-local`).
- **Native OS file pickers** for every path field in the desktop app.
- **Per-game Configure drawer** — runner profile (Native/Umu/Wine), PROTONPATH, extra arguments, environment variables, gamescope/MangoHud/Wayland/HDR toggles, save snapshots, prefix backups, shader-cache clearing, disk usage, and `.desktop` shortcut generation.
- **Feed authoring & publishing tools** — in-app wizard plus `boiler-cli init-feed` / `sign-feed` / `publish-bundle` / `verify-feed`: Ed25519 key generation, real BLAKE3/SHA-256 digests, self-verifying signed manifests, and copyable `boiler://add-source?...` share links.
- **BitTorrent transport (optional)** — torrent/magnet artifact hints with aria2c/transmission-remote/rqbit adapters, user-tunable speed caps and seed-ratio limits, always falling back to verified HTTPS mirrors. Torrents are a transport only: every download still passes signature and digest verification.

### Security
- Ed25519 manifest signatures remain mandatory; catalogs with untrusted or tampered manifests never appear.
- Every artifact is digest-checked (BLAKE3, plus SHA-256 when declared) before extraction; archives are extracted with strict path-boundary and symlink guards; installs swap in atomically with rollback support.
- Third-party feeds require HTTPS URLs, a pinned publisher key, and explicit trust confirmation.

### Platforms
- Windows, Linux, and macOS (x86_64 and Apple Silicon where upstream provides builds). Native Tauri v2 shell — no Electron.

## [1.1.0]

- Verified catalog store with Ed25519 trust badges and multi-key rotation.
- Local game library: imports, favorites, hidden games, tags/collections, playtime tracking.
- Runner-aware launches (Native/Umu/Wine) with per-game overrides and isolated prefixes.
- Update checks, revision retention, rollback, and local save snapshots.

## [1.0.0] — first stable release

- Cross-platform desktop client and headless CLI for discovering, verifying, downloading, and launching games from independent HTTPS repositories.
- Signed `repo-v1.json` catalogs, digest-checked downloads, atomic installs, and launch dry-run plans.

[1.3.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.3.0
[1.2.5]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.5
[1.2.4]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.4
[1.2.3]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.3
[1.2.2]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.2
[1.2.1]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.1
[1.2.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.0
[1.1.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.1.0
[1.0.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.0.0