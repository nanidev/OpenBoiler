# Flathub Packaging — `net.openboiler.OpenBoiler`

Packaging files for submitting OpenBoiler to [Flathub](https://flathub.org).

| File | Purpose |
| --- | --- |
| `net.openboiler.OpenBoiler.yml` | `flatpak-builder` manifest (GNOME 48 runtime + Rust SDK extension) |
| `net.openboiler.OpenBoiler.desktop` | XDG desktop entry (`Exec=boiler-ui`, `MimeType=x-scheme-handler/boiler;`) |
| `net.openboiler.OpenBoiler.metainfo.xml` | AppStream metadata (release 1.2.0) |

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

Regenerate this file whenever dependencies change in any `Cargo.toml`.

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
mkdir net.openboiler.OpenBoiler
cp <repo>/packaging/flathub/net.openboiler.OpenBoiler.yml \
   <repo>/packaging/flathub/net.openboiler.OpenBoiler.desktop \
   <repo>/packaging/flathub/net.openboiler.OpenBoiler.metainfo.xml \
   <repo>/packaging/flathub/cargo-sources.json \
   net.openboiler.OpenBoiler/
git add net.openboiler.OpenBoiler
git commit -m "Add net.openboiler.OpenBoiler"
git push origin net.openboiler.OpenBoiler
# Then open the PR against flathub/flathub, branch: new-pr
```

## Notes

- **Screenshots:** `net.openboiler.OpenBoiler.metainfo.xml` currently uses the project logo as a placeholder. Replace it with real application screenshots (raw HTTPS URLs on `nanidev/OpenBoiler` or `openboiler.net`) before opening the PR — Flathub requires at least one screenshot.
- **Tauri runtime:** the GNOME 48 runtime ships WebKitGTK; if the build fails on `webkit2gtk`, bump `runtime-version` or add the needed SDK extension to the manifest.
- Keep the app ID (`net.openboiler.OpenBoiler`) identical across the `.yml`, `.desktop`, and `.metainfo.xml` files.