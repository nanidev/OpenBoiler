# Security Policy

## Scope

OpenBoiler is a game distribution client whose security model centers on **verifying everything before it touches disk**:

- **Ed25519-signed catalogs** — every repository manifest (`repo-v1.json`) must pass Ed25519 signature verification against a trusted key set (primary + explicitly confirmed extra keys) before any game entry appears. Unsigned, tampered, or untrusted manifests are rejected outright.
- **Digest checks before extraction** — every downloaded artifact is verified with BLAKE3 (and SHA-256 when declared in the manifest) *before* it is extracted. A digest mismatch aborts the install.
- **HTTPS-only remote feeds** — third-party feed URLs must be HTTPS; plain-HTTP remote sources are rejected.
- **Archive sandboxing** — zip/tar extraction enforces strict path-boundary checks (no zip-slip / absolute paths / parent traversal) and symlink guards, so a malicious archive cannot write outside the install directory.
- **Atomic installs with rollback** — installs swap in atomically and retain `.revisions`, so a failed or corrupted update can be rolled back without data loss.
- **In-app setup wizards are HTTPS-only and explicitly unverified** — games whose only artifact is a GUI installer can be downloaded and run inside OpenBoiler, but the URL must be HTTPS, the game id is sanitized against path traversal, and because upstream binaries carry no digest, Windows SmartScreen / UAC remain the publisher trust boundary; the UI states this before any wizard runs.

## Reporting a Vulnerability

Please report security vulnerabilities **privately**, not via public issues:

1. Preferred: use [GitHub Security Advisories](https://github.com/nanidev/OpenBoiler/security/advisories/new) to submit a private report.
2. Alternative: open a minimal public issue asking for a private contact channel, and share details only after maintainers respond.

Include where possible:

- Affected version(s) or commit SHA.
- A clear description of the vulnerability and its impact (e.g. signature bypass, digest bypass, path traversal escape).
- Reproduction steps or a proof-of-concept manifest/archive if available.

We aim to acknowledge reports within a few days and will coordinate a fix and disclosure timeline with the reporter.

## Supported Versions

| Version | Supported |
| ------- | --------- |
| 1.2.x   | ✅        |
| < 1.2   | ❌        |