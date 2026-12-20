---
name: Submit an Open-Source Game / Feed
about: Propose a game for the bundled catalog or share your signed feed
title: "[Catalog] "
labels: catalog-submission
assignees: ""
---

## Game / Feed Details

- **Game title & version:**
- **Upstream homepage:**
- **Source repository:**
- **License (and redistribution terms):**
- **Platforms covered by your targets:** (Windows x86_64 / Linux x86_64 / macOS aarch64)

## Feed URL

The HTTPS URL of your signed `repo-v1.json` manifest (or the PR link if you are submitting against `spec/bundled-seed.json`).

## Verification Checklist

- [ ] Upstream publishes redistributable binaries (or I am the upstream author).
- [ ] BLAKE3/SHA-256 digests were computed from the actual downloaded artifacts.
- [ ] The manifest is signed with Ed25519 (`boiler-cli verify-feed` passes).
- [ ] All artifact URLs are HTTPS and reachable.

## Notes

Anything else maintainers should know (mirrors, expected install size, known caveats).