# OpenBoiler

OpenBoiler is a cross-platform desktop client for discovering, verifying, downloading, and launching games from independent HTTPS repositories. Catalogs are signed with Ed25519, every artifact is digest-checked (BLAKE3, plus SHA-256 when declared), archives are extracted with strict path-boundary guards, and installs swap in atomically with rollback support.

- Website: [openboiler.net](https://openboiler.net)
- Repository: [github.com/nanidev/OpenBoiler](https://github.com/nanidev/OpenBoiler)
- Downloads: [latest release](https://github.com/nanidev/OpenBoiler/releases/latest) (Windows, Linux, macOS)

## Highlights
- **Verified catalogs only** — manifests must pass signature verification against a trusted key set before any game entry appears.
- **Integrity by default** — downloads are digest-checked before extraction; installed games can be re-verified or repaired at any time.
- **Native, no Electron** — a Tauri v2 shell over a small Rust core (`boiler-core`), plus a headless CLI (`boiler-cli`).
- **Runner-aware launches** — Native / Umu / Wine launch plans with per-game overrides, isolated prefixes, and pre-flight diagnostics.

## Building
```powershell
cargo build --workspace          # core + CLI + Tauri UI
cargo test --workspace           # full test suite
```

The desktop app lives in `apps/boiler-ui` (Tauri v2); the headless CLI in `apps/boiler-cli`; all domain logic in `crates/boiler-core`. See `ARCHITECTURE.md` for the full design.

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

- If a game binary reports "Permission denied" after install, make it executable once: `chmod +x /path/to/Installed/<game>/<binary>`. OpenBoiler preserves the executable bit from `.tar.*` and `.zip` archives when present.
- **AppImage** games need FUSE. On recent distributions install the runtime package (e.g. `libfuse2` on Debian/Ubuntu, `fuse2` on Arch) or run with `--appimage-extract-and-run`. OpenBoiler detects AppImages and launches them automatically once FUSE is available.
