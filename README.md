<div align="center">
  <img src="docs/assets/logo.png" alt="OpenBoiler" width="96" />

  # OpenBoiler

  **Verified open game distribution — discover, download, and launch games from cryptographically signed catalogs.**

  [![CI](https://github.com/nanidev/OpenBoiler/actions/workflows/ci.yml/badge.svg)](https://github.com/nanidev/OpenBoiler/actions/workflows/ci.yml)
  ![Latest Release](https://img.shields.io/github/v/release/nanidev/OpenBoiler?label=release&color=2ea44f)
  ![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
  ![Platforms](https://img.shields.io/badge/platforms-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-lightgrey)
  [![Website](https://img.shields.io/badge/website-openboiler.net-8a63d2)](https://openboiler.net)

  [**Website**](https://openboiler.net) · [**Download Latest Release**](https://github.com/nanidev/OpenBoiler/releases/latest) · [**Developer Publishing Guide**](#publishing-your-own-feed-developers) · [**Report an Issue**](https://github.com/nanidev/OpenBoiler/issues/new/choose)
</div>

## Screenshots

| Catalog | Downloads | Couch Mode |
| --- | --- | --- |
| ![OpenBoiler catalog view with the bundled 96-game seed catalog, official cover art, a live console-style bottom activity bar, and Ed25519 verification badges](docs/assets/screenshot-catalog.png) | ![OpenBoiler downloads view showing an active transfer with live speed, ETA, digest-verification status, and the persistent console-style bottom activity bar](docs/assets/screenshot-downloads.png) | ![OpenBoiler Couch Mode 10-foot couch UI with hero banner, controller quick-filter ribbon, [LB]/[RB] view switcher, and controller glyph bar](docs/assets/screenshot-couch.png) |

---

OpenBoiler is a cross-platform desktop client for discovering, verifying, downloading, and launching games from independent HTTPS repositories. Catalogs are signed with Ed25519, every artifact is digest-checked (BLAKE3, plus SHA-256 when declared), archives are extracted with strict path-boundary guards, and installs swap in atomically with rollback support.

## Why OpenBoiler

### For gamers
- **Verified catalogs only** — manifests must pass Ed25519 signature verification against a trusted key set before any game entry appears; tampered or untrusted feeds never show up.
- **Integrity by default** — every download is digest-checked (BLAKE3 + SHA-256) *before* extraction, and installed games can be re-verified or repaired at any time: the Library's **Verify / Repair** action re-checks the install record and executable, lists concrete issues, and offers one-click reinstall from the verified catalog entry.
- **Safe installs** — atomic install swaps with `.revisions` rollback support, save snapshots, and per-game **Backup Saves (.zip) / Restore Saves…** actions that snapshot a game's save files into timestamped local zips (with optional extra save folders); archives are extracted behind strict path-boundary and symlink guards (no zip-slip).
- **In-app setup wizard downloads** — games whose only release artifact is a GUI installer get a **⚙ Download & Run Setup** button: OpenBoiler fetches the upstream HTTPS wizard into a managed cache, runs it in-app (SmartScreen / UAC stay the publisher trust boundary for binaries without digests), and auto-adopts the installed game into your Library when detection finds it — no browser round-trip.
- **Ninety-six games out of the box** — a bundled offline seed catalog works on first launch with zero network access (see table below); unreachable remote feeds fall back to cached snapshots so Catalog and Library keep working offline.
- **Gameplay trailers in-app** — catalog entries can declare an official video trailer (YouTube, Vimeo, PeerTube, Internet Archive, or a self-hosted `.mp4`/`.webm`). Cards get a 🎬 Trailer badge with a "Has Trailer" quick filter, and the detail sheet plays it click-to-play — nothing third-party loads until you press play, and gamepad [X]/[A] toggles playback.
- **Couch Mode & full gamepad support** — press `F11` (or launch with `--couch-mode`) for a console-style 10-foot UI with hero banner, focus rings and a Quick Overlay; navigate the whole app with a controller via native Windows XInput plus the HTML5 Gamepad API, with per-game SDL mapping injected through `SDL_GAMECONTROLLERCONFIG` and an On-Screen Virtual Keyboard (OSK) for controller-driven text entry. A couch **Select + Start** chord summons OpenBoiler to the foreground from any running game with a Quick Return modal (**Resume Game** / **Close Running Game**), and arrow-key navigation with roving tabindex plus modal focus traps keeps everything keyboard-accessible.
- **Console-style Library hub & activity bar** — the detail sheet opens as a two-column Game Hub (telemetry pills, action buttons, digest table, provenance card, clickable genre/tag chips that filter the Catalog), the Library shows horizontal **Recently Played** / **Favorites** quick-launch shelves with one-click ▶ Play, and a persistent bottom activity bar mirrors live download → verify → extract progress console-style.
- **Tabbed Settings, Storage Manager & Portable Mode** — five crisp Settings tabs (General / Storage / Sources / Runners / Controllers) cover the install directory, revision retention with one-click prune, download-cache clearing, feed subscription, runner diagnostics, controller glyph style and analog deadzone; dropping a `portable.flag` next to the executable turns the whole install portable (data, cache and settings anchor beside the binary).
- **Favorites, Collections & playtime** — star favorites, organize games into custom collections, and track playtime with `last played` sorting; all metadata persists locally and survives game upgrades.
- **Native speed, no Electron bloat** — a Tauri v2 shell over a small Rust core (`boiler-core`), plus a headless CLI (`boiler-cli`).
- **Linux gaming built in** — Native / Umu / Wine launch plans with per-game overrides, isolated prefixes, and Gamescope/MangoHud toggles.

### For indie developers & publishers
- **License-agnostic distribution** — open-source, freeware, and commercial/paid games all distribute the same way: plain static HTTPS URLs, no login cookies or session state.
- **Signed feeds in minutes** — `boiler-cli publish-bundle` (or the in-app Publish Feed wizard) generates a signed manifest, checksums, a `PUBLISH.md` guide, and a copyable `boiler://add-source?...` invite link recipients paste into **Sources → Add Source**.
- **Multi-mirror resilience** — catalog entries can declare fallback mirrors; downloads try each mirror in order with per-mirror failure reporting.

## Bundled out-of-the-box catalog

Ninety-six open-source games ship with the app (`spec/bundled-seed.json`), available offline on first launch:

| Game | Genre | License |
| --- | --- | --- |
| [Teeworlds](https://teeworlds.com/) | 2D multiplayer FPS | Zlib |
| [Luanti (formerly Minetest)](https://luanti.org) | Voxel sandbox | LGPL-2.1-or-later |
| [Super Tux Kart](https://supertuxkart.net/) | Arcade racing | GPL-2.0-or-later |
| [Xonotic](https://www.xonotic.org/) | Arena FPS | GPL-2.0-or-later |
| [OpenTTD](https://www.openttd.org/) | Transport simulation | GPL-2.0-or-later |
| [Warzone 2100](https://wz2100.net/) | Sci-fi RTS | GPL-3.0-or-later |
| [Shattered Pixel Dungeon](https://shatteredpixel.com/shatteredpd/) | Roguelike RPG | GPL-3.0-or-later |
| [Endless Sky](https://endless-sky.github.io/) | Open-universe space sim | GPL-3.0-or-later |
| [Unciv](https://yairm210.github.io/Unciv/) | Turn-based 4X strategy (Civilization-inspired) | GPL-3.0-or-later |
| [Cataclysm: Dark Days Ahead](https://cataclysmdda.org/) | Survival roguelike (tiles) | CC-BY-SA-3.0 |
| [Flare](http://flarerpg.org/) | Isometric action RPG (Empyrean campaign) | GPL-3.0-or-later |
| [0 A.D.](https://play0ad.com/) | Historical 3D RTS | GPL-2.0-or-later |
| [Veloren](https://veloren.net/) | Multiplayer voxel action RPG | GPL-3.0-or-later |
| [FreeCiv](https://www.freeciv.org/) | Turn-based 4X strategy (Civilization clone) | GPL-2.0-or-later |
| [Pioneer](https://pioneerspacesim.net/) | Open-world space simulation | GPL-2.0-or-later |
| [Widelands](https://wl.widelands.org/) | Colony & economy RTS | GPL-2.0-or-later |
| [SuperTux](https://supertux.org/) | 2D platformer | GPL-3.0-or-later |
| [OpenRA](https://openra.net/) | Classic RTS remade (Red Alert / Tiberian Dawn / Dune 2000) | GPL-3.0-or-later |
| [OpenRA Modpacks](https://openra.net/) | OpenRA game-content modpacks (RPG, Algeria, The Twisted Dawn) | GPL-3.0-or-later |
| [Dungeon Crawl Stone Soup](https://crawl.develz.org/) | Turn-based roguelike (tiles) | GPL-2.0-or-later |
| [Cube 2: Sauerbraten](https://sauerbraten.org/) | Arena FPS (Cube 2) | Zlib |
| [AssaultCube](https://assault.cuberite.org/) | Tactical arena FPS | Zlib |
| [Red Eclipse](https://redeclipse.net/) | Arena FPS (Xonotic-based) | Zlib |
| [Unvanquished](https://unvanquished.net/) | Sci-fi FPS + RTS hybrid | GPL-2.0-or-later |
| [The Dark Mod](https://www.thedarkmod.com/) | Stealth FPS (Thief-inspired) | GPL-3.0-or-later |
| [LibreQuake (with vkQuake engine)](https://lavenderdotpet.github.io/LibreQuake/) | Quake 1 content mod (with vkQuake engine) | GPL-2.0-or-later |
| [Freedoom (with dsda-doom engine)](https://freedoom.github.io/) | Doom content mod (with dsda-doom engine) | BSD-3-Clause / GPL-2.0-or-later |
| [OpenArena](https://openarena.ws/) | Arena FPS (Quake 3-based) | GPL-2.0-or-later |
| [Warfork](https://warfork.com/) | Arena FPS (Qfusion-based) | GPL-3.0-or-later |
| [Smokin' Guns](https://www.smokin-guns.org/) | Western FPS (Quake 3-based) | GPL-2.0-or-later |
| [MegaGlest](https://megaglest.org/) | Fantasy RTS | GPL-2.0-or-later |
| [Zero-K](https://zero-k.info/) | Sci-fi RTS | GPL-2.0-or-later |
| [Beyond All Reason](https://www.beyondallreason.info/) | Sci-fi RTS (Beyond All Reason) | GPL-2.0-or-later |
| [Wyrmsun](https://andrettin.github.io/blog/wyrmsun/) | Fantasy RTS (Strategy & Civilization-inspired) | GPL-3.0-or-later |
| [Globulation 2](https://globulation2.org/) | Multi-agent RTS | GPL-2.0-or-later |
| [Battle for Wesnoth](https://wesnoth.org/) | Turn-based fantasy strategy | GPL-2.0-or-later |
| [FreeCol](https://www.freecol.org/) | Colonization strategy (Civilization clone) | GPL-3.0-or-later |
| [TripleA](https://triplea-game.org/) | Grand-scale turn-based wargame | GPL-3.0-or-later |
| [Warmux](https://warmux.free.fr/) | Turn-based artillery | GPL-2.0-or-later |
| [Crimson Fields](http://crimson.seul.org/) | Turn-based tactical strategy | GPL-2.0-or-later |
| [UFO: Alien Invasion](https://ufoai.org/) | Tactical sci-fi strategy | GPL-2.0-or-later |
| [Unknown Horizons](https://unknown-horizons.org/) | Colony & economy simulation | GPL-3.0-or-later |
| [Lincity-NG](https://lincity-ng.lincity.org/) | City builder (Lincity-inspired) | GPL-2.0-or-later |
| [Simutrans](https://www.simutrans.com/) | Transport tycoon simulation | GPL-2.0-or-later |
| [FlightGear](https://www.flightgear.org/) | Flight simulator | GPL-2.0-or-later |
| [Rigs of Rods](https://www.rigsofrods.com/) | Soft-body physics vehicle sim | GPL-3.0-or-later |
| [Danger from the Deep](https://dangerdeep.sourceforge.net/) | WWII submarine simulation | GPL-2.0-or-later |
| [Cataclysm: Bright Nights](https://cbbn.github.io/) | Survival roguelike (tiles) | Apache-2.0 / CC-BY-SA-3.0 |
| [Brogue (Community Edition)](https://brogue.org/) | Roguelike RPG (Brogue Community Edition) | CC-BY-SA-3.0 / BSD-2-Clause |
| [Tales of Maj'Eyal](https://te4.org/) | Turn-based fantasy roguelike | CC-BY-SA-3.0 / GPL-3.0-or-later |
| [The Mana World](https://themanaworld.org/) | 2D MMORPG | GPL-2.0-or-later |
| [Stendhal](https://stendhalgame.org/) | 2D MMORPG (Mana World-inspired) | GPL-2.0-or-later |
| [Naev](https://naev.org/) | Space action RPG & trading sim | GPL-3.0-or-later |
| [Oolite](https://www.oolite.space/) | Space trading sim (Elite-inspired) | GPL-3.0-or-later |
| [Vega Strike](https://vegastrike.sourceforge.net/) | Space combat simulator | GPL-2.0-or-later |
| [Speed Dreams](https://speed-dreams.net/) | Racing simulator (TORCS-based) | GPL-2.0-or-later |
| [Trigger Rally](https://triggership.com/trigger-rally.html) | Rally racing arcade | GPL-2.0-or-later |
| [Stunt Rally](https://stuntrally.tuxfamily.org/) | Stunt rally racing (OGRE-based) | GPL-3.0-or-later |
| [Blobby Volley 2](https://blobby.sourceforge.net/) | Arcade volleyball | GPL-2.0-or-later |
| [DDNet (DDraceNetwork)](https://ddnet.org/) | Co-op 2D platformer (DDraceNetwork) | MIT / Zlib |
| [AAAAXY](https://aaaaxy.org/) | Reverse-puzzle platformer | Apache-2.0 / BSD-3-Clause |
| [The Secret Chronicles of Dr. M.](https://www.secretchronicles.org/) | 2D puzzle platformer (Secret Chronicles) | GPL-3.0-or-later |
| [Frogatto & Friends](https://www.frogatto.com/) | 2D action platformer | CC-BY-SA-3.0 / GPL-3.0-or-later |
| [C-Dogs SDL](https://cxong.github.io/cdogs-sdl/) | Top-down run-and-gun (C-Dogs SDL) | GPL-3.0-or-later |
| [Chromium B.S.U.](https://chromium-bsu.sourceforge.net/) | Vertical scrolling shooter | GPL-2.0-or-later |
| [AstroMenace](https://viewizard.com/astromenace/) | 3D space shooter | GPL-3.0-or-later |
| [The Powder Toy](https://powdertoy.org/) | Falling-sand physics sandbox | GPL-3.0-or-later |
| [Pingus](https://pingus.seul.org/) | Clone-and-rescue puzzle (Lemmings-inspired) | GPL-2.0-or-later |
| [Frozen Bubble](https://frozen-bubble.org/) | Bubble shooter puzzle | GPL-2.0-or-later |
| [LBreakoutHD](https://lgames.sourceforge.net/LBreakoutHD/) | Breakout / Arkanoid clone (HD) | GPL-2.0-or-later |
| [StepMania](https://www.stepmania.com/) | Rhythm dance game | MIT |
| [PokerTH](https://www.pokerth.net/) | Texas Hold'em poker | GPL-2.0-or-later |
| [Mindustry](https://mindustrygame.github.io/) | Tower-defense automation RTS | GPL-3.0-or-later |
| [Space Station 14](https://spacestation14.com/) | Sci-fi multiplayer sandbox | GPL-3.0-or-later |
| [osu! (lazer)](https://osu.ppy.sh/) | Rhythm game | MIT / CC-BY-NC-ND-4.0 |
| [shapez](https://tobspr.com/shapez) | Base-building puzzle automation | GPL-3.0-or-later |
| [Hypersomnia](https://hypersomnia.io/) | Boomer shooter | GPL-3.0-or-later |
| [Angband](https://angband.org/) | Fantasy roguelike | BSD-3-Clause |
| [Sil-Q](https://sil-quirk.github.io/) | Sil-inspired roguelike | BSD-2-Clause |
| [Ur-Quan Masters HD (MegaMod)](https://uqm-megamod.github.io/) | Space adventure / platformer | GPL-2.0-or-later |
| [Cytopia](https://cytopia.github.io/) | Pixel-art city builder | GPL-3.0-or-later |
| [OpenGolf](https://github.com/mgerdes/Open-Golf) | Cross-platform minigolf | MIT |
| [Tanks of Freedom II](https://tof.p1x.in/) | Isometric voxel turn-based strategy | Proprietary (source-available) |
| [Cubyz](https://cubyz.net/) | Voxel sandbox | GPL-3.0-or-later |
| [Thrive](https://thrivethegame.com/) | Evolution simulation | GPL-3.0-or-later |
| [FreeOrion](https://freeorion.org/) | Space 4X strategy | GPL-2.0-or-later |
| [OpenHV](https://openhv.github.io/) | Command & Conquer: Tiberian Sun remake RTS | GPL-2.0-or-later |
| [Hedgewars](https://hedgewars.org/) | Turn-based artillery strategy | GPL-2.0-or-later |
| [OpenSoldat](https://opensoldat.com/) | 2D multiplayer shooter | MIT |
| [Star Ruler 2 (source)](https://blindmindstudios.com/) | Space 4X strategy (engine source) | Proprietary (source-available) |
| [OpenDungeons](https://opendungeons.github.io/) | Dungeon-keeper-like RTS | GPL-3.0-or-later |
| [HyperRogue](https://zenorogue.github.io/hyperrogue/) | Non-euclidean roguelike puzzle | GPL-3.0-or-later |
| [Dust Racing 2D](https://juzzlin.github.io/DustRacing2D/) | Top-down racing | GPL-3.0-or-later |
| [Zaz](https://sourceforge.net/projects/zaz/) | Ball-sorting puzzle | GPL-3.0-or-later |
| [Egregoria](https://egregoria.net/) | Metroidvania platformer | GPL-3.0-or-later |
| [Performous](https://performous.org/) | Rhythm party game (dance pads & microphones) | GPL-2.0-or-later |

Every bundled entry carries license, homepage, source URL, and redistribution provenance; artifact digests are verified against the downloaded files.

## Quickstart

### Install a release
Grab the installer for your platform from the [latest release](https://github.com/nanidev/OpenBoiler/releases/latest) (Windows NSIS `.exe`, Linux `.deb`/`.rpm`/AppImage, macOS `.dmg`). Verify any download against the attached `SHA256SUMS.txt`.

### Package Managers (WinGet & Flathub)

- **WinGet (Windows):** submitted and pending review — [`microsoft/winget-pkgs#512621`](https://github.com/microsoft/winget-pkgs/pull/512621); `winget install nanidev.OpenBoiler` becomes available once the PR merges. Manifest lives in [`packaging/winget/`](packaging/winget/).
- **Flathub (Linux):** packaging is ready in [`packaging/flathub/`](packaging/flathub/) (tag-pinned manifest + offline `cargo-sources.json`). The first submission ([`flathub/flathub#11714`](https://github.com/flathub/flathub/pull/11714)) was auto-closed by Flathub's submission checker because the repository does not yet meet the [development-history requirement](https://docs.flathub.org/docs/for-app-authors/requirements#insufficient-development-history) (2+ months of activity). It will be resubmitted through the official template once the project is eligible.

In the meantime, direct `.exe` / `.msi`, `.deb`, `.rpm`, `.AppImage`, and `.dmg` installers are available immediately on the [v1.3.0 Release page](https://github.com/nanidev/OpenBoiler/releases/tag/v1.3.0).

### Run from source
```powershell
cargo test --workspace        # full test suite (core + CLI)
cargo run -p boiler-ui        # launch the Tauri v2 desktop app
cargo run -p boiler-cli       # headless CLI
```

The desktop app lives in `apps/boiler-ui` (Tauri v2); the headless CLI in `apps/boiler-cli`; all domain logic in `crates/boiler-core`. See [ARCHITECTURE.md](ARCHITECTURE.md) for the full design.

## Publishing your own feed (developers)

Sign and publish a game catalog from any static HTTPS host:

```powershell
# 1. Scaffold a signed manifest + Ed25519 key pair
boiler-cli init-feed --source-id my-catalog --name "My Catalog"

# 2. Publish a bundle: computes real BLAKE3/SHA-256 digests, signs the
#    manifest, and writes PUBLISH.md plus a boiler://add-source link
boiler-cli publish-bundle --source-id my-catalog --game my-game `
  --title "My Game" --version 1.0.0 --archive .\my-game-1.0.0.zip

# 3. Verify any manifest before trusting it
boiler-cli verify-feed --manifest repo-v1.json
```

Publishers can attach an official gameplay trailer with `--trailer-url` (on both
`publish-bundle` and `init-feed`): any supported HTTPS video source works —
YouTube, Vimeo, PeerTube, Internet Archive, or a self-hosted `.mp4`/`.webm` —
and it renders click-to-play in the Catalog and game detail sheet.

**Supported packaging formats** — `publish-bundle` auto-detects the archive type from the file extension, so you can ship any of these without repackaging:

| Format | `"archive"` value | Notes |
| --- | --- | --- |
| `.zip` | `zip` | Preserves unix exec bits; safe internal symlinks allowed. |
| `.tar.gz` / `.tgz` | `tar.gz` | Full tar semantics incl. exec bits. |
| `.tar.xz` / `.txz` | `tar.xz` (or `txz`) | Pure-Rust xz decoder. |
| `.tar.bz2` / `.tbz2` | `tar.bz2` (or `tbz2`) | Pure-Rust bzip2 decoder. |
| `.tar.zst` | `tar.zst` | Zstandard-compressed tar. |
| `.7z` | `7z` | Pure-Rust 7-Zip reader. |
| `.deb` | `deb` | Debian package: the outer `ar` container is parsed in pure Rust and its `data.tar.gz`/`.xz`/`.bz2`/`.zst` payload unpacks into user space — no `sudo`, no external tools. |
| `.dmg` (macOS) | `dmg` | Disk image mounted read-only via `hdiutil` into a temp mount point, contents copied behind the same guards, always detached cleanly afterwards. |
| `.msi` (Windows) | `msi` | Windows Installer package unpacked administratively with `msiexec /a` (the installer code is never executed); the redundant copied `.msi` inside the target dir is removed after extraction. |
| InnoSetup `.exe` | `inno` | Unpacked with the external [`innoextract`](https://github.com/dscharrer/innoextract) tool when present (`PATH` or OpenBoiler's tools folder); falls back cleanly to `"external installer"` playability when it is not installed. The installer itself is never run. |
| Single-file portable binary / AppImage | `binary` | A verified `.exe`, Linux ELF, or `.AppImage` installed as-is at its declared `exec` path (made executable automatically on Unix). No wrapping needed. |

Archives may also declare an optional `"inner_archive"` (a path *inside* the outer archive) — OpenBoiler unpacks that nested bundle into the same staging root behind identical path-boundary guards, so upstream per-platform bundles (e.g. `unvanquished_0.56.2/windows-amd64.zip`) work out of the box. Every format enforces the same zip-slip / symlink-escape / absolute-path rejection rules.

Recipients paste the `boiler://add-source?...` link into **Sources → Add Source**; it only pre-fills the form — they still verify the publisher key and confirm third-party trust before saving. See [Commercial, Proprietary & Paid Games](#commercial-proprietary--paid-games) for paid-game distribution patterns.

## Commercial, Proprietary & Paid Games

OpenBoiler is **license-agnostic**: it works equally well for open-source, freeware, and commercial/paid games. Because feeds are plain static HTTPS URLs — no login cookies, no custom headers, no session state — paid games distribute cleanly via two patterns:

1. **Public launcher stub feed** — publish a free signed launcher/updater through OpenBoiler; the game's own launcher handles buyer login and license keys after install.
2. **Per-buyer tokenized HTTPS feed** — serve each buyer a unique, unguessable URL (e.g. `https://example.com/<buyer-token>/repo-v1.json`) with the same signed manifest and static HTTPS artifacts. Signature and digest verification are unchanged; only the URL is secret.

Publishers can run `boiler-cli publish-bundle` (or the in-app **Publish Feed** wizard) to generate a signed manifest, checksums, a `PUBLISH.md` guide, and a copyable `boiler://add-source?...` share link that recipients paste into **Sources → Add Source** — it only pre-fills the form; they still verify the publisher key and confirm third-party trust before saving.

## FAQ / Troubleshooting

### Windows SmartScreen & Firewall Notes

**Why does Windows Firewall ask about my game on first launch?**
Games installed through OpenBoiler are ordinary, unprivileged portable executables — they are not installed system-wide and carry no Microsoft signature or installer-registered firewall exception. The first time such a binary opens a network socket, Windows Firewall shows its standard one-time dialog asking whether the app may accept inbound connections on private/public networks. This prompt is about **the game's executable**, never about OpenBoiler itself.

**Do I need to allow it?**
Usually not:
- **Single-player play** works with or without any firewall approval.
- **Joining online servers / matchmaking** (outbound connections) also works — the dialog only concerns *inbound* access, and cancelling it does not block outbound traffic.
- Only **hosting a server** (listening for other players on your LAN or the internet) requires an inbound allow rule.

If you cancel the prompt or lack admin rights, nothing breaks for playing; Windows simply remembers the denial. To host later, either re-trigger the dialog or use the game's **Configure → Network / Firewall → "Allow in Firewall (Admin)"** action, which requests a single Windows UAC elevation and adds a narrowly scoped rule (`OpenBoiler - <game>`) allowing inbound access for that game's verified executable only.

**What about SmartScreen?**
Because portable game binaries are unsigned by third-party publishers, Microsoft Defender SmartScreen may show a "Windows protected your PC" note the first time you run one. Verify the game against its catalog entry (OpenBoiler enforces Ed25519 signatures and BLAKE3 digests for every download), then choose *More info → Run anyway* if you trust the source.

### macOS Gatekeeper Notes

Downloaded games are not notarized by Apple, so Gatekeeper may block them on first launch ("cannot be opened because the developer cannot be verified"). Verify the game against its catalog entry (OpenBoiler enforces Ed25519 signatures and BLAKE3 digests for every download), then either right-click the app/binary → **Open** → **Open**, or clear the quarantine attribute once:

```bash
xattr -cr "/path/to/Installed/<game>"
```

### Linux Permissions & AppImage Notes

- If a game binary reports "Permission denied" after install, make it executable once: `chmod +x /path/to/Installed/<game>/<binary>`. OpenBoiler preserves the executable bit from `.tar.*` and `.zip` archives when present, sets `0755` on installed binaries/AppImages automatically, and repairs a missing exec bit before launching locally imported games.
- **AppImage** games normally need FUSE (`libfuse2` on Debian/Ubuntu, `fuse2` on Arch). OpenBoiler removes that manual step: when `/dev/fuse` is unavailable (Ubuntu 24.04+ defaults, containers, minimal installs) it automatically sets `APPIMAGE_EXTRACT_AND_RUN=1` in the launch environment, so the AppImage runtime extracts its payload to a temp dir and runs without FUSE. You can still force this yourself by setting `APPIMAGE_EXTRACT_AND_RUN=1`, or disable the fallback by setting it to `0`.

### Externally Installed Games (Auto-Detection)

Games that ship as upstream setup wizards no longer need a browser round-trip: their Catalog card offers **⚙ Download & Run Setup**, which fetches the GUI installer over HTTPS, runs it in-app, and automatically adopts the installed game into your Library once detection finds it. Games you install **outside** OpenBoiler — via a **Get Installer ↗** download, a distro package, or a manual copy — are still adopted automatically:

- On every Library/Catalog refresh OpenBoiler runs a fast, bounded sweep (depth ≤ 3) of the standard OS install locations (`C:\Program Files`, `C:\Program Files (x86)`, `C:\Games`, `%LOCALAPPDATA%` on Windows; `/Applications` on macOS; `/usr/games`, `/usr/local/games`, `/opt`, `~/Games` on Linux) for executable names declared by the bundled seed catalog, plus any `.AppImage` it finds.
- Matching Catalog cards show a **▶ Play (Detected)** button next to *Get Installer ↗*. Clicking it adopts the installation into your Library (no copying — the original path is launched in place) and starts the game immediately.
- Already-installed or already-imported games are flagged as duplicates and never adopted twice. Symlinks are never followed during the sweep.

## Security & Contributing

- Security policy & vulnerability reporting: [SECURITY.md](SECURITY.md)
- Contribution guide (verification gate, feed submissions): [CONTRIBUTING.md](CONTRIBUTING.md)
- License: dual `MIT OR Apache-2.0` — see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)

## Community

Found a bug or have an idea? Open an issue — [bug reports](https://github.com/nanidev/OpenBoiler/issues/new?template=bug_report.md), [feature requests](https://github.com/nanidev/OpenBoiler/issues/new?template=feature_request.md), and [catalog submissions](https://github.com/nanidev/OpenBoiler/issues/new?template=catalog_submission.md) all have dedicated templates.
