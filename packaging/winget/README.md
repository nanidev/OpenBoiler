# WinGet Packaging — `nanidev.OpenBoiler`

Submission files for adding OpenBoiler to [Microsoft WinGet](https://github.com/microsoft/winget-pkgs).

The v1.2.2 Windows installer is published on GitHub Releases:

- **URL:** `https://github.com/nanidev/OpenBoiler/releases/download/v1.2.2/OpenBoiler_1.2.2_x64-setup.exe`
- **SHA-256:** `076B64FCBA1D572C97CCE36CB499FA622243A80C34AD769BE271625279F8F349` (from the release's `SHA256SUMS.txt`)

## 1. Install wingetcreate

```powershell
winget install Microsoft.WingetCreate
```

## 2. Generate / refresh the manifest

From an elevated PowerShell window:

```powershell
wingetcreate update nanidev.OpenBoiler -v 1.2.2 -u "https://github.com/nanidev/OpenBoiler/releases/download/v1.2.2/OpenBoiler_1.2.2_x64-setup.exe" --submit
```

When prompted, use:

| Field | Value |
| --- | --- |
| PackageIdentifier | `nanidev.OpenBoiler` |
| Publisher | `nanidev` |
| PackageUrl / Website | `https://openboiler.net` |
| License | `MIT OR Apache-2.0` (matches `LICENSE-MIT` / `LICENSE-APACHE`) |

The checked-in manifests are the reference set for this release, in the current wingetcreate **multi-file** layout:

| File | ManifestType | Contents |
| --- | --- | --- |
| [`nanidev.OpenBoiler.yaml`](nanidev.OpenBoiler.yaml) | `version` | Package id/version + default locale pointer |
| [`nanidev.OpenBoiler.installer.yaml`](nanidev.OpenBoiler.installer.yaml) | `installer` | NSIS installer URL + SHA-256 |
| [`nanidev.OpenBoiler.locale.en-US.yaml`](nanidev.OpenBoiler.locale.en-US.yaml) | `defaultLocale` | Publisher, descriptions, URLs, release notes |

For future versions run `wingetcreate update nanidev.OpenBoiler --version <x.y.z>` (it refreshes URL + SHA-256 automatically).

## 3. Validate and submit

```powershell
# Validate the manifest set locally (winget CLI ships the validator; no extra install needed):
winget validate --manifest .\packaging\winget

# Submit via a fork-based PR to microsoft/winget-pkgs:
wingetcreate submit .\packaging\winget\nanidev.OpenBoiler.yaml --token <YOUR_GITHUB_TOKEN>
```

`winget validate --manifest` passed cleanly for this set (ManifestVersion 1.6.0). `wingetcreate submit` opens the pull request against `microsoft/winget-pkgs` on your behalf; CI there validates the manifest and installer hash. If you are authenticated with `gh`, the token can be supplied non-interactively:

```powershell
wingetcreate submit .\packaging\winget\nanidev.OpenBoiler.yaml --token (gh auth token)
```

## Notes

- The NSIS `-setup.exe` maps to `InstallerType: nullsoft`.
- Keep `PackageIdentifier` (`nanidev.OpenBoiler`) stable across versions so WinGet treats updates as upgrades.
- Update `ReleaseNotes` / `ReleaseNotesUrl` for each new release tag.