# Changelog

All notable changes to OpenBoiler are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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

[1.2.3]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.3
[1.2.2]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.2
[1.2.1]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.1
[1.2.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.2.0
[1.1.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.1.0
[1.0.0]: https://github.com/nanidev/OpenBoiler/releases/tag/v1.0.0