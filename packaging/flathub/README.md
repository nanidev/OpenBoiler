# Flathub Packaging — `net.openboiler.OpenBoiler`

Packaging files for submitting OpenBoiler to [Flathub](https://flathub.org).

| File | Purpose |
| --- | --- |
| `net.openboiler.OpenBoiler.yml` | `flatpak-builder` manifest (GNOME 48 runtime + Rust SDK extension) |
| `net.openboiler.OpenBoiler.desktop` | XDG desktop entry (`Exec=boiler-ui`, `MimeType=x-scheme-handler/boiler;`) |
| `net.openboiler.OpenBoiler.metainfo.xml` | AppStream metadata (release 1.2.5) |
| `cargo-sources.json` | Vendored crate sources for offline builds (generated, committed) |
| `128x128.png`, `256x256.png` | Refreshed app icons installed into `hicolor` |

## Prerequisites

```powershell
# Linux (Debian/Ubuntu example) — flatpak tooling lives on the Linux side:
sudo apt install flatpak flatpak-builder python3-pip
pipx install flatpak-cargo-generator   # or: pip install --user flatpak-cargo-generator
pipx install flatpak-builder-lint      # optional but recommended before submitting
```

## 1. Generate `cargo-sources.json` (offline crate sources)

Run from the repository root so the workspace `Cargo.lock` is picked up:

```bash
flatpak-cargo-generator Cargo.lock -o packaging/flathub/cargo-sources.json
```

The generated `cargo-sources.json` is committed to the repository so Flathub
builds are fully offline and reproducible. Regenerate it whenever dependencies
change in any `Cargo.toml`; the manifest builds with
`CARGO_HOME="$PWD/cargo" cargo build --release --locked --offline`.

## 2. Build and test locally

```bash
cd packaging/flathub
flatpak-builder --user --install --force-clean build-dir net.openboiler.OpenBoiler.yml
flatpak run net.openboiler.OpenBoiler
```

## 3. Lint before submitting

```bash
# Validate the manifest, desktop file, and AppStream metadata:
flatpak-builder-lint manifest net.openboiler.OpenBoiler.yml
flatpak-builder-lint app build-dir          # after a successful flatpak-builder run
appstreamcli validate --strict net.openboiler.OpenBoiler.metainfo.xml
desktop-file-validate net.openboiler.OpenBoiler.desktop
```

## 4. Open the Pull Request against `flathub/flathub` (new-pr branch)

Flathub accepts new applications only via a PR to the **`new-pr`** branch of
[`flathub/flathub`](https://github.com/flathub/flathub):

```bash
git clone --branch new-pr https://github.com/flathub/flathub.git flathub-newpr
cd flathub-newpr
git checkout -b net.openboiler.OpenBoiler
# New-app PRs place every file at the ROOT of the branch:
cp <repo>/packaging/flathub/net.openboiler.OpenBoiler.yml \
   <repo>/packaging/flathub/net.openboiler.OpenBoiler.desktop \
   <repo>/packaging/flathub/net.openboiler.OpenBoiler.metainfo.xml \
   <repo>/packaging/flathub/cargo-sources.json \
   <repo>/packaging/flathub/128x128.png \
   <repo>/packaging/flathub/256x256.png \
   .
git add net.openboiler.OpenBoiler.yml net.openboiler.OpenBoiler.desktop \
        net.openboiler.OpenBoiler.metainfo.xml cargo-sources.json \
        128x128.png 256x256.png
git commit -m "Add net.openboiler.OpenBoiler"
git push origin net.openboiler.OpenBoiler
# Then open the PR against flathub/flathub, branch: new-pr
```

## Notes

- **Screenshots:** `net.openboiler.OpenBoiler.metainfo.xml` references real application screenshots (Catalog + Downloads) served as raw HTTPS URLs from `raw.githubusercontent.com/nanidev/OpenBoiler/main/docs/assets/`. Keep them in sync if the UI changes.
- **Tauri runtime:** the GNOME 48 runtime ships WebKitGTK; if the build fails on `webkit2gtk`, bump `runtime-version` or add the needed SDK extension to the manifest.
- Keep the app ID (`net.openboiler.OpenBoiler`) identical across the `.yml`, `.desktop`, and `.metainfo.xml` files.