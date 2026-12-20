# Contributing to OpenBoiler

Thanks for your interest! OpenBoiler is a Rust workspace with three members: `crates/boiler-core` (all protocol, crypto, extraction, and install logic), `apps/boiler-cli` (headless CLI), and `apps/boiler-ui` (Tauri v2 desktop app). Both apps are thin adapters over the core — keep domain logic in `boiler-core`.

## Local verification gate

Run these before opening a pull request; CI enforces all of them:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --no-default-features
node --check apps/boiler-ui/ui/app.js   # UI frontend syntax
node --check docs/app.js                # website script syntax
```

Notes:

- `--no-default-features` compatibility in `crates/boiler-core` is a hard invariant — do not break it.
- Never bypass Ed25519 signature checks, BLAKE3 digest checks, or archive path-boundary/symlink guards, even for tests or convenience paths.
- Keep individual source files focused (target ≤ ~700 lines) with public types near the top.

## Submitting a new verified open-source game feed

To propose adding an open-source game to the bundled catalog (`spec/bundled-seed.json`) or publishing your own feed:

1. **Verify redistribution rights.** The upstream project must publish redistributable binaries (or you must be its author). Record license, homepage, source URL, and a short redistribution note — see existing entries for the format.
2. **Pin real digests.** Download each artifact once and compute BLAKE3/SHA-256 from the actual bytes; never hand-write digests. Note the verification date in the entry's `availability` block.
3. **Sign your manifest** with `boiler-cli init-feed` / `sign-feed`, or use `publish-bundle` to generate a signed bundle plus a `PUBLISH.md` guide and a `boiler://add-source?...` share link.
4. **Open a catalog submission issue** using the [catalog submission template](https://github.com/nanidev/OpenBoiler/issues/new?template=catalog_submission.md) with your feed URL (or a PR against `spec/bundled-seed.json`). Recipients always verify the publisher key and confirm trust explicitly — feeds are never auto-trusted.

## Pull requests

- One focused change per PR; keep unrelated refactors out.
- Update `CHANGELOG.md` under an `[Unreleased]` heading for user-visible changes.
- New public types or entrypoints should be reflected in the Quick File & Symbol Map at the top of `ARCHITECTURE.md`.