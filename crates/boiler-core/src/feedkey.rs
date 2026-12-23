//! Feed authoring helpers (feature `feedkey`): Ed25519 keypair generation,
//! manifest digest computation, and detached-signature emission for
//! repo-v1.json feeds.
//!
//! Signing never replaces verification: a feed is only trusted once its
//! signature checks out against the publisher's public key under the normal
//! [`SignedRepoManifest`](crate::SignedRepoManifest) flow. Private keys are
//! written with owner-only permissions on unix and must never be committed to
//! a repository or baked into distributed packages.

use std::path::Path;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};

use crate::error::{CoreError, Result};
use crate::{crypto, GameEntry, RepoManifest, SignedRepoManifest, TargetArtifact};

/// An Ed25519 signing keypair with its base64 public half.
pub struct FeedKeypair {
    signing: SigningKey,
}

impl FeedKeypair {
    /// Generate a fresh random keypair (OS entropy via `rand_core` through dalek).
    pub fn generate() -> Self {
        let mut secret = [0u8; 32];
        getrandom_bytes(&mut secret);
        Self {
            signing: SigningKey::from_bytes(&secret),
        }
    }

    /// Reconstruct a keypair from a base64-encoded 32-byte private seed.
    pub fn from_private_seed_b64(seed_b64: &str) -> Result<Self> {
        let raw = B64.decode(seed_b64.trim())?;
        let arr: [u8; 32] = raw
            .try_into()
            .map_err(|v: Vec<u8>| CoreError::PublicKeyLength { got: v.len() })?;
        Ok(Self {
            signing: SigningKey::from_bytes(&arr),
        })
    }

    /// Base64 public key (paste into `default-sources.json` / source forms).
    pub fn public_key_b64(&self) -> String {
        B64.encode(self.signing.verifying_key().to_bytes())
    }

    /// Base64 private seed. Handle with care: this *is* the signing identity.
    pub fn private_seed_b64(&self) -> String {
        B64.encode(self.signing.to_bytes())
    }

    /// Sign a manifest, returning the wrapper document (manifest + signature).
    pub fn sign_manifest(&self, manifest: &RepoManifest) -> Result<SignedRepoManifest> {
        let payload = SignedRepoManifest::canonical_payload(manifest)?;
        let sig = B64.encode(self.signing.sign(&payload).to_bytes());
        Ok(SignedRepoManifest {
            manifest: manifest.clone(),
            signature: sig,
        })
    }
}

/// Fill `buf` from the OS CSPRNG without pulling in a new dependency tree.
fn getrandom_bytes(buf: &mut [u8]) {
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .expect("reading /dev/urandom failed");
    }
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        extern "system" {
            // RtlGenRandom's real export name; the MSVC import library only
            // ships `SystemFunction036`, not the `RtlGenRandom` alias.
            fn SystemFunction036(RandomBuffer: *mut u8, Length: u32) -> i32;
        }
        // SAFETY: `buf.as_mut_ptr()` points at `buf.len()` writable bytes and
        // RtlGenRandom fills exactly that many bytes with OS entropy.
        let ok = unsafe { SystemFunction036(buf.as_mut_ptr(), buf.len() as u32) };
        if ok != 1 {
            // Never silently ship zeroed key material.
            panic!("RtlGenRandom failed to fill key material");
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = buf;
        panic!("feed signing is not supported on this platform");
    }
}

/// Compute BLAKE3 + SHA-256 digests and size for a local file (host-ready
/// feed authoring: run this over the exact archive you will publish).
pub fn compute_file_digests(path: &Path) -> Result<FileDigests> {
    Ok(FileDigests {
        size: std::fs::metadata(path)?.len(),
        blake3: crypto::blake3_file_hex(path)?,
        sha256: crypto::sha256_file_hex(path)?,
    })
}

/// Digest triple for one artifact file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDigests {
    pub size: u64,
    pub blake3: String,
    pub sha256: String,
}

/// Human-checkable fingerprint of an Ed25519 public key: SHA-256 over the raw
/// 32 key bytes, rendered as colon-separated hex groups (SSH-style). Used to
/// confirm a publisher key out-of-band without pasting the whole base64 blob.
pub fn public_key_fingerprint_b64(pubkey_b64: &str) -> Result<String> {
    let raw = B64.decode(pubkey_b64.trim())?;
    if raw.len() != 32 {
        return Err(CoreError::PublicKeyLength { got: raw.len() });
    }
    let hex = crypto::sha256_hex(&raw);
    Ok(hex
        .as_bytes()
        .chunks(8)
        .map(|g| String::from_utf8_lossy(g).into_owned())
        .collect::<Vec<_>>()
        .join(":"))
}

/// Write a private seed to disk with owner-only permissions on unix (0600).
pub fn write_private_seed(path: &Path, seed_b64: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, format!("{seed_b64}\n"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// One-command release bundles + local "Verify & Test Feed" dry runs
// ---------------------------------------------------------------------------

/// One artifact to include in a generated feed bundle.
#[derive(Debug, Clone)]
pub struct BundleArtifact {
    /// Manifest target key (e.g. `linux-x86_64`).
    pub target_key: String,
    /// Local archive file to digest and reference.
    pub file_path: std::path::PathBuf,
    /// Executable path inside the archive (defaults to the file stem).
    pub exec: Option<String>,
}

/// Inputs for [`build_release_bundle`].
#[derive(Debug, Clone, Default)]
pub struct BundleOptions {
    pub source_id: String,
    pub name: String,
    pub game_id: String,
    pub title: String,
    pub version: String,
    pub artifacts: Vec<BundleArtifact>,
    /// HTTPS base URL the archives will be hosted at; artifact URLs are
    /// `<base_url>/<file_name>`. Remote feeds must stay https-only.
    pub base_url: Option<String>,
    /// Optional BitTorrent transport hints (transport only, never trust).
    pub torrent_url: Option<String>,
    pub magnet_uri: Option<String>,
    pub web_seeds: Vec<String>,
    /// Optional remote cover thumbnail for the game card. Must be an https://
    /// URL when set; purely decorative artwork that is never fetched during
    /// install and never part of the trust chain (clients fall back to local
    /// deterministic art when it is absent or unreachable).
    pub cover_url: Option<String>,
    /// Controller support label surfaced on the game card (`"full"` / `"partial"`).
    pub controller_support: Option<String>,
    /// Optional gameplay video trailer (YouTube/Vimeo/PeerTube/Internet Archive
    /// embed or a self-hosted `.mp4`/`.webm`). Must be an https:// URL when set;
    /// purely decorative media that is never fetched during install and never
    /// part of the trust chain.
    pub trailer_url: Option<String>,
    /// Optional inner archive path inside a wrapped outer artifact (e.g. a
    /// platform zip inside a universal bundle). Unpacked behind the same
    /// path-boundary guards as top-level archives; never bypasses verification.
    pub inner_archive: Option<String>,
    /// Where to write the bundle (defaults to a `./<source_id>-feed` folder).
    pub out_dir: Option<std::path::PathBuf>,
}

/// One check in a verification/bundle report.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FeedCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

/// Result of building + self-verifying a release bundle.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BundleReport {
    pub out_dir: String,
    pub manifest_path: String,
    pub checksums_path: String,
    pub publish_doc_path: String,
    pub public_key_b64: String,
    pub fingerprint: String,
    /// True when the private seed was newly generated (and saved owner-only).
    pub generated_seed: bool,
    pub private_seed_path: Option<String>,
    pub checks: Vec<FeedCheck>,
}

impl BundleReport {
    /// All self-verification checks passed.
    pub fn all_ok(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }
}

/// Infer the archive format tag from a file name (`tar.zst`, `zip`, `7z`, ...).
/// Single-file portable executables and AppImages map to `"binary"`: they are
/// installed as-is (digest-verified copy) instead of being extracted.
fn infer_archive_tag(file: &Path) -> String {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    for tag in [
        "tar.zst", "tar.gz", "tgz", "tar.xz", "txz", "tar.bz2", "tbz2", "7z", "zip", "jar",
        // Platform package containers unpacked by boiler-core's extract module.
        "dmg", "msi", "deb",
    ] {
        if name.ends_with(&format!(".{tag}")) {
            return tag.to_owned();
        }
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".appimage") || lower.ends_with(".exe") {
        return "binary".to_owned();
    }
    name.rsplit('.').next().unwrap_or("bin").to_owned()
}

/// Build a host-ready, signed release bundle from local artifact files:
/// real BLAKE3/SHA-256 digests, Ed25519 signature (generated or reused key),
/// checksums file, publish instructions, and a self-verification report.
///
/// Trust invariants are preserved: the emitted manifest is signed with the
/// same scheme consumers verify, remote URLs must be https, and torrent/magnet
/// fields remain optional transport hints that never carry trust.
pub fn build_release_bundle(opts: &BundleOptions, keypair: &FeedKeypair) -> Result<BundleReport> {
    if opts.artifacts.is_empty() {
        return Err(CoreError::Publish(
            "at least one artifact file is required".to_owned(),
        ));
    }
    // Remote feeds are https-only; reject insecure hosting URLs up front.
    if let Some(base) = &opts.base_url {
        if !base.starts_with("https://") {
            return Err(CoreError::Publish(format!(
                "base-url must be an https:// URL, got '{base}'"
            )));
        }
    }
    // Cover art is decorative but still remote content: keep it https-only so
    // manifests never embed plaintext-http image URLs.
    if let Some(cover) = &opts.cover_url {
        if !cover.starts_with("https://") {
            return Err(CoreError::Publish(format!(
                "cover-url must be an https:// URL, got '{cover}'"
            )));
        }
    }
    // Trailers are decorative remote media too: enforce the same https-only rule.
    if let Some(trailer) = &opts.trailer_url {
        if !trailer.starts_with("https://") {
            return Err(CoreError::Publish(format!(
                "trailer-url must be an https:// URL, got '{trailer}'"
            )));
        }
    }
    let out_dir = opts
        .out_dir
        .clone()
        .unwrap_or_else(|| std::path::PathBuf::from(format!("{}-feed", opts.source_id)));
    std::fs::create_dir_all(&out_dir)?;

    let mut targets = std::collections::BTreeMap::new();
    let mut checksum_lines = Vec::new();
    for art in &opts.artifacts {
        if !art.file_path.is_file() {
            return Err(CoreError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("artifact not found: {}", art.file_path.display()),
            )));
        }
        let d = compute_file_digests(&art.file_path)?;
        let file_name = art
            .file_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "artifact".to_owned());
        let url = match &opts.base_url {
            // Scheme already validated (https-only) at the top of this function.
            Some(base) => format!("{}/{file_name}", base.trim_end_matches('/')),
            // No hosting URL known yet: keep a clearly-local placeholder that
            // publishers must replace; digests are still real.
            None => format!("https://REPLACE-WITH-HOST/{file_name}"),
        };
        let exec = art.exec.clone().unwrap_or_else(|| {
            art.file_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "bin/game".to_owned())
        });
        checksum_lines.push(format!(
            "{file_name}: blake3={} sha256={} size={}",
            d.blake3, d.sha256, d.size
        ));
        targets.insert(
            art.target_key.clone(),
            TargetArtifact {
                url,
                size: d.size,
                blake3: d.blake3,
                sha256: Some(d.sha256),
                archive: infer_archive_tag(&art.file_path),
                exec,
                args: Vec::new(),
                inner_archive: opts.inner_archive.clone(),
                torrent_url: opts.torrent_url.clone(),
                magnet_uri: opts.magnet_uri.clone(),
                infohash_v1: None,
                infohash_v2: None,
                web_seeds: opts.web_seeds.clone(),
                mirrors: Vec::new(),
                availability: None,
            },
        );
    }

    let manifest = RepoManifest {
        version: 1,
        source_id: opts.source_id.clone(),
        name: if opts.name.is_empty() {
            format!("{} feed", opts.source_id)
        } else {
            opts.name.clone()
        },
        games: vec![GameEntry {
            id: opts.game_id.clone(),
            title: opts.title.clone(),
            version: opts.version.clone(),
            tags: Vec::new(),
            compat: None,
            cover_url: opts.cover_url.clone(),
            controller_support: opts.controller_support.clone(),
            trailer: opts.trailer_url.clone().map(crate::Trailer::Url),
            save_paths: None,
            targets,
        }],
    };

    let signed = keypair.sign_manifest(&manifest)?;
    let manifest_path = out_dir.join("repo-v1.json");
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&signed)?)?;

    let checksums_path = out_dir.join("checksums.txt");
    std::fs::write(
        &checksums_path,
        format!(
            "# OpenBoiler release bundle digests for {} v{}\n\
             # Verify with: boiler-cli verify-feed --manifest repo-v1.json\n\
             {}\n",
            opts.game_id,
            opts.version,
            checksum_lines.join("\n")
        ),
    )?;

    let pubkey = keypair.public_key_b64();
    let fingerprint = public_key_fingerprint_b64(&pubkey)?;
    let publish_doc_path = out_dir.join("PUBLISH.md");
    std::fs::write(
        &publish_doc_path,
        render_publish_doc(opts, &pubkey, &fingerprint),
    )?;

    // Self-verification: re-read what we wrote and run the exact consumer path.
    let checks = verify_feed_bundle(&manifest_path, Some(&pubkey))?;

    Ok(BundleReport {
        out_dir: out_dir.to_string_lossy().into_owned(),
        manifest_path: manifest_path.to_string_lossy().into_owned(),
        checksums_path: checksums_path.to_string_lossy().into_owned(),
        publish_doc_path: publish_doc_path.to_string_lossy().into_owned(),
        public_key_b64: pubkey,
        fingerprint,
        generated_seed: false,
        private_seed_path: None,
        checks,
    })
}

/// Copyable publisher instructions + trust snippets for a generated bundle.
fn render_publish_doc(opts: &BundleOptions, pubkey: &str, fingerprint: &str) -> String {
    // Best-effort manifest URL for the share link; publishers may host the
    // manifest somewhere else and adjust accordingly.
    let manifest_url = match &opts.base_url {
        Some(base) => format!("{}/repo-v1.json", base.trim_end_matches('/')),
        None => "https://REPLACE-WITH-HOST/repo-v1.json".to_owned(),
    };
    let share_link = build_share_link(&manifest_url, pubkey, Some(&opts.name));

    format!(
        "# Publishing the `{}` feed\n\n\
         ## What was generated\n\n\
         - `repo-v1.json` - signed manifest (Ed25519). Host this over HTTPS.\n\
         - `checksums.txt` - BLAKE3/SHA-256 digests of every artifact.\n\
         - your artifact archives - upload them next to the manifest or anywhere\n\
           the URLs in the manifest point to.\n\n\
          ## Supported packaging formats (no repackaging needed)\n\n\
          Ship any standard archive and clients extract it safely: `.zip`,\n\
          `.jar`, `.tar`, `.tar.gz`/`.tgz`, `.tar.zst`, `.tar.xz`/`.txz`,\n\
          `.tar.bz2`/`.tbz2`, and `.7z`. A single verified portable executable\n\
          (`.exe`, Linux ELF) or `.AppImage` can be published directly with\n\
          `\"archive\": \"binary\"` - it is digest-verified and copied into the\n\
          install directory as-is. Bundles that wrap an inner archive (e.g.\n\
          a platform zip inside a universal bundle) may declare\n\
          `\"inner_archive\": \"<path/inside/outer.zip>\"`; it unpacks behind the\n\
          same path-boundary guards.\n\n\
         ## Publisher identity\n\n\
         Public key (base64, publish out-of-band so clients can pin it):\n\n\
         \t{pubkey}\n\n\
         Fingerprint (SHA-256, verify out-of-band):\n\n\
         \t{fingerprint}\n\n\
         **NEVER commit or ship the private seed file. If it leaks, rotate the\n\
         key and re-sign; clients pinning the old key will reject the feed.**\n\n\
         ## Add this source (client side)\n\n\
         Shareable one-click invite link (paste into OpenBoiler ? Sources ?\n\
         Add Source; it only pre-fills the form — recipients still confirm\n\
         third-party trust before saving):\n\n\
         \t{share_link}\n\n\
         Or add manually:\n\n\
         \tboiler-cli sources add --source-id {sid} --name \"{name}\" \\\n\
         \t    --manifest-url <https://your-host/repo-v1.json> --pubkey {pubkey}\n\n\
         ## Upload options\n\n\
         - **GitHub Releases**: attach the archives + `repo-v1.json` to a release;\n\
           use the release asset download URLs (https) as `--base-url`.\n\
         - **Static host / object storage**: upload all files to one https folder.\n\n\
         ## Commercial, proprietary & paid games\n\n\
         OpenBoiler is license-agnostic: it works for open-source, freeware, and\n\
         commercial/paid games alike. Because feeds are plain static HTTPS URLs\n\
         (no login cookies, no custom headers), paid games distribute cleanly via\n\
         two patterns:\n\n\
         1. **Public launcher stub feed** - publish a free signed launcher/updater\n\
            through OpenBoiler; the game's own launcher handles buyer login and\n\
            license keys after install.\n\
         2. **Per-buyer tokenized HTTPS feed** - serve each buyer a unique,\n\
            unguessable URL (e.g. `https://example.com/<buyer-token>/repo-v1.json`)\n\
            with the same signed manifest and static HTTPS artifacts. The digest\n\
            and signature checks are unchanged; only the URL is secret.\n\n\
         ## Trust model (unchanged)\n\n\
         Clients verify the Ed25519 signature and every BLAKE3/SHA-256 digest\n\
         before install. Torrent/magnet fields are transport hints only and never\n\
         bypass verification.\n",
        opts.game_id,
        pubkey = pubkey,
        fingerprint = fingerprint,
        share_link = share_link,
        sid = opts.source_id,
        name = opts.name,
    )
}

/// Re-verify a written bundle: signature under the given public key, https-only
/// remote URLs, and (when artifact files sit beside the manifest) recomputed
/// BLAKE3/SHA-256 digests. This is the local "Verify & Test Feed" dry run -
/// it never installs or downloads anything.
pub fn verify_feed_bundle(
    manifest_path: &Path,
    pubkey_b64: Option<&str>,
) -> Result<Vec<FeedCheck>> {
    let text = std::fs::read_to_string(manifest_path)?;
    let signed: SignedRepoManifest = serde_json::from_str(&text)?;
    let dir = manifest_path.parent().unwrap_or(Path::new("."));

    let mut checks = Vec::new();
    match pubkey_b64 {
        Some(pk) => match signed.verify(pk) {
            Ok(_) => checks.push(FeedCheck {
                name: "ed25519-signature".into(),
                ok: true,
                detail: "signature verifies under the provided public key".into(),
            }),
            Err(e) => checks.push(FeedCheck {
                name: "ed25519-signature".into(),
                ok: false,
                detail: e.to_string(),
            }),
        },
        None => checks.push(FeedCheck {
            name: "ed25519-signature".into(),
            ok: false,
            detail: "no public key provided - signature cannot be verified".into(),
        }),
    }

    for game in &signed.manifest.games {
        // Optional cover art is decorative but still remote content: flag any
        // non-HTTPS thumbnail so publishers never ship plaintext-http images.
        if let Some(cover) = &game.cover_url {
            let scheme_ok = cover.starts_with("https://");
            checks.push(FeedCheck {
                name: format!("cover-url-https/{}", game.id),
                ok: scheme_ok,
                detail: if scheme_ok {
                    cover.clone()
                } else {
                    format!("'{}' uses a non-HTTPS cover URL: {}", game.id, cover)
                },
            });
        }
        // Optional trailers are decorative remote media as well: flag any
        // non-HTTPS trailer URL so publishers never ship plaintext-http video.
        if let Some(trailer) = &game.trailer {
            let scheme_ok = trailer.is_https();
            checks.push(FeedCheck {
                name: format!("trailer-url-https/{}", game.id),
                ok: scheme_ok,
                detail: if scheme_ok {
                    trailer.url().to_owned()
                } else {
                    format!(
                        "'{}' uses a non-HTTPS trailer URL: {}",
                        game.id,
                        trailer.url()
                    )
                },
            });
        }
        for (key, target) in &game.targets {
            let scheme_ok = target.url.starts_with("https://");
            checks.push(FeedCheck {
                name: format!("url-https/{}", game.id),
                ok: scheme_ok,
                detail: if scheme_ok {
                    target.url.clone()
                } else {
                    format!(
                        "target '{key}' of '{}' uses a non-HTTPS URL: {}",
                        game.id, target.url
                    )
                },
            });

            // Single-file binary artifacts are copied into the install root at
            // their declared exec path: catch traversal/absolute escapes here
            // so publishers find them before anything ships.
            if target.is_binary() {
                let exec_ok = target.validate_binary_exec().is_ok();
                checks.push(FeedCheck {
                    name: format!("binary-exec/{}", game.id),
                    ok: exec_ok,
                    detail: if exec_ok {
                        target.exec.clone()
                    } else {
                        format!(
                            "target '{key}' of '{}' declares an unsafe binary exec path: {}",
                            game.id, target.exec
                        )
                    },
                });
            }

            // When the archive sits beside the manifest, re-digest and compare.
            let file_name = target.url.rsplit('/').next().unwrap_or_default().to_owned();
            let local = dir.join(&file_name);
            if local.is_file() {
                match compute_file_digests(&local) {
                    Ok(d) => {
                        let blake_ok = d.blake3 == target.blake3;
                        checks.push(FeedCheck {
                            name: format!("blake3/{file_name}"),
                            ok: blake_ok,
                            detail: if blake_ok {
                                "matches manifest".into()
                            } else {
                                format!("expected {}, got {}", target.blake3, d.blake3)
                            },
                        });
                        if let Some(sha) = &target.sha256 {
                            let sha_ok = d.sha256 == *sha;
                            checks.push(FeedCheck {
                                name: format!("sha256/{file_name}"),
                                ok: sha_ok,
                                detail: if sha_ok {
                                    "matches manifest".into()
                                } else {
                                    format!("expected {sha}, got {}", d.sha256)
                                },
                            });
                        }
                        let size_ok = d.size == target.size;
                        checks.push(FeedCheck {
                            name: format!("size/{file_name}"),
                            ok: size_ok,
                            detail: if size_ok {
                                "matches manifest".into()
                            } else {
                                format!("expected {}, got {}", target.size, d.size)
                            },
                        });
                    }
                    Err(e) => checks.push(FeedCheck {
                        name: format!("digest/{file_name}"),
                        ok: false,
                        detail: e.to_string(),
                    }),
                }
            } else {
                checks.push(FeedCheck {
                    name: format!("local-file/{file_name}"),
                    ok: true,
                    detail: "artifact not present beside manifest - digest check skipped \
                             (remote-only bundle)"
                        .into(),
                });
            }
        }
    }
    Ok(checks)
}

/// Percent-encode a value for use inside a `boiler://add-source` query string.
fn url_component_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Build the copyable `boiler://add-source?...` share link for a published
/// feed. Pasting this into OpenBoiler (Sources ? Add Source) only pre-fills
/// the form — the recipient still confirms third-party trust before saving.
pub fn build_share_link(manifest_url: &str, pubkey_b64: &str, name: Option<&str>) -> String {
    let mut link = format!(
        "boiler://add-source?url={}&key={}",
        url_component_encode(manifest_url),
        url_component_encode(pubkey_b64)
    );
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        link.push_str(&format!("&name={}", url_component_encode(name)));
    }
    link
}

/// Best-effort warning text shown before enabling/adding any third-party or
/// custom feed. Returned (not printed) so CLI and UI render it consistently.
pub const THIRD_PARTY_FEED_WARNING: &str = "\
Third-party feeds are UNTRUSTED until verified. Before enabling one:
  - Check the publisher's Ed25519 public key out-of-band (website/repo/docs).
  - Confirm every game's license and redistribution rights yourself.
  - Digests (BLAKE3/SHA-256) prove integrity, not legitimacy or safety.
  - Torrent/magnet downloads expose your IP to peers and cannot replace vetting.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GameEntry;
    use std::collections::BTreeMap;

    /// publish-bundle/verify-feed auto-detect: platform package containers
    /// (.dmg/.msi/.deb) get their own archive tags; portable executables and
    /// AppImages stay `"binary"`; unknown extensions fall through to the suffix.
    #[test]
    fn infers_archive_tags_for_platform_packages() {
        assert_eq!(infer_archive_tag(Path::new("Game-1.0.dmg")), "dmg");
        assert_eq!(infer_archive_tag(Path::new("Game-1.0.msi")), "msi");
        assert_eq!(infer_archive_tag(Path::new("game_1.0_amd64.deb")), "deb");
        // Existing behavior preserved:
        assert_eq!(infer_archive_tag(Path::new("g.tar.zst")), "tar.zst");
        assert_eq!(infer_archive_tag(Path::new("Tool.AppImage")), "binary");
        assert_eq!(infer_archive_tag(Path::new("Setup.exe")), "binary");
        assert_eq!(infer_archive_tag(Path::new("thing.rar")), "rar");
    }

    fn sample_manifest() -> RepoManifest {
        RepoManifest {
            version: 1,
            source_id: "test-feed".to_owned(),
            name: "Test Feed".to_owned(),
            games: vec![GameEntry {
                id: "g".to_owned(),
                title: "G".to_owned(),
                version: "1.0.0".to_owned(),
                tags: vec![],
                compat: None,
                cover_url: None,
                controller_support: None,
                trailer: None,
                save_paths: None,
                targets: BTreeMap::from([(
                    "linux-x86_64".to_owned(),
                    crate::TargetArtifact {
                        url: "https://mirror.example.org/g.tar.zst".to_owned(),
                        size: 1024,
                        blake3: "ab".to_owned(),
                        sha256: None,
                        archive: "tar.zst".to_owned(),
                        exec: "bin/g".to_owned(),
                        args: vec![],
                        inner_archive: None,
                        torrent_url: None,
                        magnet_uri: None,
                        infohash_v1: None,
                        infohash_v2: None,
                        web_seeds: vec![],
                        mirrors: Vec::new(),
                        availability: None,
                    },
                )]),
            }],
        }
    }

    #[test]
    fn generated_keypair_signs_and_verifies() {
        let kp = FeedKeypair::generate();
        let manifest = sample_manifest();
        let signed = kp.sign_manifest(&manifest).expect("sign");

        // The wrapper round-trips through JSON and verifies under the public key.
        let json = serde_json::to_string(&signed).expect("serialize");
        let verified =
            SignedRepoManifest::parse_and_verify(&json, &kp.public_key_b64()).expect("verify");
        assert_eq!(verified.games.len(), 1);

        // A different key must reject the signature.
        let other = FeedKeypair::generate();
        assert!(SignedRepoManifest::parse_and_verify(&json, &other.public_key_b64()).is_err());
    }

    #[test]
    fn private_seed_round_trips() {
        let kp = FeedKeypair::generate();
        let restored = FeedKeypair::from_private_seed_b64(&kp.private_seed_b64()).expect("restore");
        assert_eq!(restored.public_key_b64(), kp.public_key_b64());

        // Malformed seeds are rejected, never silently accepted.
        assert!(FeedKeypair::from_private_seed_b64("not-base64!!").is_err());
        let short = B64.encode([1u8; 16]);
        assert!(FeedKeypair::from_private_seed_b64(&short).is_err());
    }

    #[test]
    fn file_digests_match_crypto_helpers() {
        let dir = std::env::temp_dir().join("boiler-feedkey-digest-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp");
        let file = dir.join("artifact.bin");
        std::fs::write(&file, b"feed authoring payload").expect("write");

        let digests = compute_file_digests(&file).expect("digests");
        assert_eq!(digests.size, b"feed authoring payload".len() as u64);
        assert_eq!(
            digests.blake3,
            crypto::blake3_hex(b"feed authoring payload")
        );
        assert_eq!(
            digests.sha256,
            crypto::sha256_hex(b"feed authoring payload")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn warning_text_mentions_key_license_and_ip() {
        for needle in ["Ed25519", "license", "IP"] {
            assert!(THIRD_PARTY_FEED_WARNING.contains(needle));
        }
    }

    #[test]
    fn share_link_round_trips_through_the_invite_parser() {
        let kp = FeedKeypair::generate();
        let link = build_share_link(
            "https://feeds.example.org/repo-v1.json",
            &kp.public_key_b64(),
            Some("My Dev Feed"),
        );
        assert!(link.starts_with("boiler://add-source?"));

        // The generated link must parse back to the exact same values.
        let invite = crate::sources::parse_feed_invite(&link).expect("share link parses");
        assert_eq!(
            invite.manifest_url,
            "https://feeds.example.org/repo-v1.json"
        );
        assert_eq!(invite.pubkey_ed25519, kp.public_key_b64());
        assert_eq!(invite.name.as_deref(), Some("My Dev Feed"));

        // Names with spaces/specials survive percent-encoding.
        let link = build_share_link(
            "https://x.org/m.json",
            &kp.public_key_b64(),
            Some("A B+C/D=1"),
        );
        let invite = crate::sources::parse_feed_invite(&link).expect("encoded name parses");
        assert_eq!(invite.name.as_deref(), Some("A B+C/D=1"));
    }

    #[test]
    fn publish_doc_contains_share_link_and_commercial_guidance() {
        let dir = tmp_bundle_dir("publish-doc");
        let artifact = dir.join("game.tar.zst");
        std::fs::write(&artifact, b"payload").expect("write");
        let kp = FeedKeypair::generate();
        let opts = BundleOptions {
            source_id: "doc-feed".into(),
            name: "Doc Feed".into(),
            game_id: "g".into(),
            title: "G".into(),
            version: "1.0.0".into(),
            artifacts: vec![BundleArtifact {
                target_key: "linux-x86_64".into(),
                file_path: artifact,
                exec: None,
            }],
            base_url: Some("https://host.dev/dl".into()),
            out_dir: Some(dir.join("bundle")),
            ..Default::default()
        };
        let report = build_release_bundle(&opts, &kp).expect("bundle");
        let doc = std::fs::read_to_string(&report.publish_doc_path).expect("read PUBLISH.md");
        assert!(doc.contains("boiler://add-source?url=https%3A%2F%2Fhost.dev%2Fdl%2Frepo-v1.json"));
        assert!(doc.contains("Commercial, proprietary & paid games"));
        assert!(doc.contains("Per-buyer tokenized HTTPS feed"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_is_stable_and_key_specific() {
        let kp = FeedKeypair::generate();
        let fp = public_key_fingerprint_b64(&kp.public_key_b64()).expect("fingerprint");
        // 8 colon-separated groups of 8 hex chars (full SHA-256, 64 nibbles).
        assert_eq!(fp.split(':').count(), 8);
        assert!(fp.split(':').all(|g| g.len() == 8));
        // Same key -> same fingerprint; different key -> different fingerprint.
        let restored = FeedKeypair::from_private_seed_b64(&kp.private_seed_b64()).expect("restore");
        assert_eq!(
            public_key_fingerprint_b64(&restored.public_key_b64()).expect("fp2"),
            fp
        );
        let other = FeedKeypair::generate();
        assert_ne!(
            public_key_fingerprint_b64(&other.public_key_b64()).expect("fp3"),
            fp
        );
        // Malformed keys are rejected, never silently fingerprinted.
        assert!(public_key_fingerprint_b64("!!!not-base64").is_err());
    }

    fn tmp_bundle_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("boiler-publish-test-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    #[test]
    fn release_bundle_builds_signs_and_self_verifies() {
        let dir = tmp_bundle_dir("build");
        let artifact = dir.join("game-1.0.0.tar.zst");
        std::fs::write(&artifact, b"fake game archive payload").expect("write artifact");

        let kp = FeedKeypair::generate();
        let opts = BundleOptions {
            source_id: "dev-feed".into(),
            name: "Dev Feed".into(),
            game_id: "my-game".into(),
            title: "My Game".into(),
            version: "1.0.0".into(),
            artifacts: vec![BundleArtifact {
                target_key: "linux-x86_64".into(),
                file_path: artifact.clone(),
                exec: Some("bin/my-game".into()),
            }],
            base_url: Some("https://example-host.dev/downloads".into()),
            out_dir: Some(dir.join("bundle")),
            ..Default::default()
        };

        let report = build_release_bundle(&opts, &kp).expect("bundle");
        assert!(report.all_ok(), "checks failed: {:?}", report.checks);
        assert!(report.manifest_path.ends_with("repo-v1.json"));
        assert!(std::path::Path::new(&report.publish_doc_path).is_file());
        assert!(std::path::Path::new(&report.checksums_path).is_file());

        // The written manifest verifies under the publisher key via the exact
        // consumer path, and carries real digests + https URL.
        let json = std::fs::read_to_string(&report.manifest_path).expect("read manifest");
        let verified =
            SignedRepoManifest::parse_and_verify_with_trust(&json, &kp.public_key_b64(), &[])
                .expect("consumer verify");
        let target = &verified.games[0].targets["linux-x86_64"];
        assert!(target.url.starts_with("https://example-host.dev/"));
        assert_eq!(
            target.blake3,
            crypto::blake3_hex(b"fake game archive payload")
        );
        assert_eq!(
            target.sha256.as_deref(),
            Some(crypto::sha256_hex(b"fake game archive payload").as_str())
        );

        // A wrong key must reject the bundle signature (tamper rejection).
        let other = FeedKeypair::generate();
        assert!(SignedRepoManifest::parse_and_verify(&json, &other.public_key_b64()).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_feed_bundle_rejects_tampered_digest_and_bad_url() {
        let dir = tmp_bundle_dir("tamper");
        let artifact = dir.join("game.tar.zst");
        std::fs::write(&artifact, b"original payload").expect("write");

        let kp = FeedKeypair::generate();
        let opts = BundleOptions {
            source_id: "t-feed".into(),
            name: String::new(),
            game_id: "g".into(),
            title: "G".into(),
            version: "0.1.0".into(),
            artifacts: vec![BundleArtifact {
                target_key: "linux-x86_64".into(),
                file_path: artifact.clone(),
                exec: None,
            }],
            base_url: Some("https://host.dev/x".into()),
            out_dir: Some(dir.join("bundle")),
            ..Default::default()
        };
        let report = build_release_bundle(&opts, &kp).expect("bundle");
        assert!(report.all_ok());

        // Simulate a co-located bundle (artifact beside the manifest) and then
        // tamper with it: digest checks must now fail.
        let colocated = dir.join("bundle").join("game.tar.zst");
        std::fs::copy(&artifact, &colocated).expect("co-locate artifact");
        std::fs::write(&colocated, b"tampered payload!!").expect("tamper");
        let checks =
            verify_feed_bundle(Path::new(&report.manifest_path), Some(&kp.public_key_b64()))
                .expect("verify runs");
        assert!(checks
            .iter()
            .any(|c| !c.ok && c.name.starts_with("blake3/")));

        // No public key -> signature check fails loudly, never silently passes.
        let checks =
            verify_feed_bundle(Path::new(&report.manifest_path), None).expect("verify runs");
        assert!(checks
            .iter()
            .any(|c| !c.ok && c.name == "ed25519-signature"));

        // Non-https base URLs are rejected at build time.
        let bad = BundleOptions {
            source_id: "t-feed-bad".into(),
            base_url: Some("http://insecure.dev/x".into()),
            artifacts: opts.artifacts.clone(),
            ..Default::default()
        };
        assert!(build_release_bundle(&bad, &kp).is_err());

        // Non-https trailer URLs are rejected at build time too.
        let bad_trailer = BundleOptions {
            source_id: "t-feed-bad-trailer".into(),
            base_url: Some("https://host.dev/x".into()),
            trailer_url: Some("http://insecure.dev/t.mp4".into()),
            artifacts: opts.artifacts.clone(),
            ..Default::default()
        };
        assert!(build_release_bundle(&bad_trailer, &kp).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_with_https_trailer_round_trips_and_verifies() {
        let dir = tmp_bundle_dir("trailer");
        let artifact = dir.join("game.tar.zst");
        std::fs::write(&artifact, b"trailer payload").expect("write");

        let kp = FeedKeypair::generate();
        let opts = BundleOptions {
            source_id: "tr-feed".into(),
            name: String::new(),
            game_id: "g".into(),
            title: "G".into(),
            version: "1.0.0".into(),
            artifacts: vec![BundleArtifact {
                target_key: "linux-x86_64".into(),
                file_path: artifact,
                exec: None,
            }],
            base_url: Some("https://host.dev/x".into()),
            trailer_url: Some("https://www.youtube.com/watch?v=abc12345678".into()),
            out_dir: Some(dir.join("bundle")),
            ..Default::default()
        };
        let report = build_release_bundle(&opts, &kp).expect("bundle");
        assert!(report.all_ok(), "checks failed: {:?}", report.checks);

        // The written manifest carries the trailer and re-verifies cleanly.
        let json = std::fs::read_to_string(&report.manifest_path).expect("read manifest");
        let verified =
            SignedRepoManifest::parse_and_verify_with_trust(&json, &kp.public_key_b64(), &[])
                .expect("consumer verify");
        assert_eq!(
            verified.games[0].trailer,
            Some(crate::Trailer::Url(
                "https://www.youtube.com/watch?v=abc12345678".into()
            ))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
