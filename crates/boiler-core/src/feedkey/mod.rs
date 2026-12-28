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

mod verify;
pub use verify::{build_share_link, verify_feed_bundle};

#[cfg(test)]
mod tests;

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

/// Best-effort warning text shown before enabling/adding any third-party or
/// custom feed. Returned (not printed) so CLI and UI render it consistently.
pub const THIRD_PARTY_FEED_WARNING: &str = "\
Third-party feeds are UNTRUSTED until verified. Before enabling one:
  - Check the publisher's Ed25519 public key out-of-band (website/repo/docs).
  - Confirm every game's license and redistribution rights yourself.
  - Digests (BLAKE3/SHA-256) prove integrity, not legitimacy or safety.
  - Torrent/magnet downloads expose your IP to peers and cannot replace vetting.";
