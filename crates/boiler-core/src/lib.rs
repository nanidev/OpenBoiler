pub mod bundled;
pub mod catalog;
pub mod crypto;
pub mod desktop;
pub mod error;
pub mod extract;
#[cfg(feature = "feedkey")]
pub mod feedkey;
pub mod fetch;
pub mod install;
pub mod library;
pub mod queue;
pub mod runner;
pub mod saves;
pub mod savesnap;
pub mod scan;
pub mod settings;
pub mod sources;
#[cfg(feature = "torrent")]
pub mod torrent;
pub mod updates;

use crate::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RepoManifest {
    pub version: u32,
    pub source_id: String,
    pub name: String,
    pub games: Vec<GameEntry>,
}

/// A repository manifest plus its detached Ed25519 signature (base64).
/// The signature covers the canonical JSON serialization of `manifest`
/// (field order fixed by struct declaration order), not the wrapper.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SignedRepoManifest {
    #[serde(flatten)]
    pub manifest: RepoManifest,
    pub signature: String,
}

impl SignedRepoManifest {
    /// Canonical bytes that the Ed25519 signature is computed over.
    pub fn canonical_payload(manifest: &RepoManifest) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(manifest)?)
    }

    /// Verify the detached signature against a base64 Ed25519 public key,
    /// then return the inner manifest for catalog use.
    pub fn verify(&self, pubkey_ed25519_b64: &str) -> Result<&RepoManifest> {
        let payload = Self::canonical_payload(&self.manifest)?;
        crypto::verify_ed25519(&payload, pubkey_ed25519_b64, &self.signature)?;
        Ok(&self.manifest)
    }

    /// Verify against a trust set: the primary key plus additional trusted
    /// keys (`extra_pubkey_ed25519`). The signature must verify under at least
    /// one key in the set; revoked or wrong extra keys are rejected.
    pub fn verify_with_trust(
        &self,
        pubkey_ed25519_b64: &str,
        extra_pubkeys: &[String],
    ) -> Result<&RepoManifest> {
        let payload = Self::canonical_payload(&self.manifest)?;
        crypto::verify_ed25519_with_trust(
            &payload,
            pubkey_ed25519_b64,
            extra_pubkeys,
            &self.signature,
        )?;
        Ok(&self.manifest)
    }

    /// Parse a manifest document and verify its signature in one step.
    pub fn parse_and_verify(json: &str, pubkey_ed25519_b64: &str) -> Result<RepoManifest> {
        let signed: SignedRepoManifest = serde_json::from_str(json)?;
        signed.verify(pubkey_ed25519_b64)?;
        Ok(signed.manifest)
    }

    /// Parse and verify against a trust set (primary + extra keys) in one step.
    pub fn parse_and_verify_with_trust(
        json: &str,
        pubkey_ed25519_b64: &str,
        extra_pubkeys: &[String],
    ) -> Result<RepoManifest> {
        let signed: SignedRepoManifest = serde_json::from_str(json)?;
        signed.verify_with_trust(pubkey_ed25519_b64, extra_pubkeys)?;
        Ok(signed.manifest)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GameEntry {
    pub id: String,
    pub title: String,
    pub version: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Optional runner/compatibility hints. Absent in pre-v1 manifests;
    /// defaults to `None` so older documents still deserialize.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat: Option<CompatMetadata>,
    /// Optional remote cover thumbnail (must be an https:// URL). Purely
    /// decorative artwork: never fetched during install and never part of the
    /// trust chain. Clients fall back to deterministic local art when absent,
    /// unreachable, or blocked by CSP — so omitting it is always safe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// Optional gamepad/controller support hint: `"full"` (complete controller
    /// support), `"partial"` (playable with a controller but some menus need a
    /// keyboard/mouse), or `"none"`. Purely informational metadata for the UI's
    /// "Controller Friendly" filter — never part of the trust chain. Optional
    /// and additive: pre-v1 manifests without it parse unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_support: Option<String>,
    /// Optional gameplay video trailer (YouTube / Vimeo / PeerTube / Internet
    /// Archive embed or a self-hosted `.mp4`/`.webm`). Purely decorative media:
    /// never fetched during install and never part of the trust chain. Accepts
    /// either a direct HTTPS URL string or an object with `url` plus optional
    /// `poster`/`title`; both forms must be https-only (enforced at manifest
    /// validation). Optional and additive: pre-v1 manifests parse unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trailer: Option<Trailer>,
    /// Optional save-location hints for the backup/restore feature: relative
    /// paths (inside the game directory) or absolute folders where this game
    /// keeps its save data. Purely informational metadata — never part of the
    /// trust chain and never written to during install. Optional and additive:
    /// pre-v1 manifests without it parse unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_paths: Option<Vec<String>>,
    pub targets: BTreeMap<String, TargetArtifact>,
}

/// A game video trailer declaration. Manifests may write either the compact
/// string form (`"trailer": "https://..."`) or the object form with optional
/// poster art and display title; both deserialize into this type via an
/// untagged enum so older documents stay 100% compatible.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Trailer {
    /// Compact form: just the HTTPS trailer URL.
    Url(String),
    /// Object form: HTTPS trailer URL plus optional poster/title metadata.
    Info {
        /// HTTPS URL of the trailer (YouTube/Vimeo/PeerTube/Archive embed or a
        /// self-hosted `.mp4`/`.webm`).
        url: String,
        /// Optional HTTPS poster image shown before playback starts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        poster: Option<String>,
        /// Optional human-readable trailer title for the player UI.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}

impl Trailer {
    /// The trailer URL regardless of which manifest form was used.
    pub fn url(&self) -> &str {
        match self {
            Trailer::Url(u) => u,
            Trailer::Info { url, .. } => url,
        }
    }

    /// Optional poster image (object form only).
    pub fn poster(&self) -> Option<&str> {
        match self {
            Trailer::Info {
                poster: Some(p), ..
            } => Some(p),
            _ => None,
        }
    }

    /// Optional display title (object form only).
    pub fn title(&self) -> Option<&str> {
        match self {
            Trailer::Info { title: Some(t), .. } => Some(t),
            _ => None,
        }
    }

    /// True when the trailer URL uses the https:// scheme. Manifest validation
    /// rejects trailers that fail this check so feeds never embed plaintext-http
    /// media URLs.
    pub fn is_https(&self) -> bool {
        self.url().starts_with("https://")
    }
}

/// Optional compatibility metadata describing how a game should be run on
/// hosts that need a translation/proton layer. All fields are optional so
/// manifests without them (and older schema versions) remain valid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct CompatMetadata {
    /// umu-launcher AppID (selects the Umu runner profile on Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub umu_game_id: Option<String>,
    /// Storefront the build originated from (e.g. "steam", "gog").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    /// Preferred Proton/Wine compatibility layer hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proton_pref: Option<String>,
    /// Whether the game requires DXVK (Direct3D → Vulkan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dxvk: Option<bool>,
    /// Whether the game requires VKD3D (Direct3D 12 → Vulkan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vkd3d: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TargetArtifact {
    pub url: String,
    pub size: u64,
    /// BLAKE3 digest (lowercase hex) of the archive at `url`.
    pub blake3: String,
    /// Optional SHA-256 digest (lowercase hex); verified in addition to BLAKE3
    /// when present. Absent in older manifests, so it stays optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    /// Archive format tag. One of `zip`, `jar`, `tar`, `tar.gz`/`tgz`,
    /// `tar.zst`, `tar.xz`/`txz`, `tar.bz2`/`tbz2`, `7z`, `nsis` for an NSIS
    /// `.exe` installer container that is unpacked with the external 7-Zip CLI
    /// (never executed), `deb` for a Debian package whose `data.tar.*` payload
    /// is parsed in pure Rust (no root required), `dmg` for a macOS disk image
    /// mounted read-only via `hdiutil`, `msi` for a Windows Installer package
    /// unpacked administratively via `msiexec /a` (never executed), `inno` for
    /// an InnoSetup `.exe` container unpacked with the external `innoextract`
    /// tool (never executed; falls back to `"external installer"` playability
    /// when the tool is absent), or `binary` for a single verified portable
    /// executable / AppImage that is copied into the install directory as-is
    /// (no archive extraction). Every container format extracts behind the
    /// identical path-boundary/symlink guards.
    pub archive: String,
    pub exec: String,
    #[serde(default)]
    pub args: Vec<String>,

    // -- Optional nested-archive support. --
    /// Archive-relative path of an inner archive bundled inside this artifact
    /// (e.g. `unvanquished_0.56.2/windows-amd64.zip`). After the outer archive
    /// extracts into staging, the declared inner archive is unpacked into the
    /// same staging root behind the identical path-boundary/symlink guards as
    /// any other artifact. Optional and backward compatible: manifests without
    /// it parse unchanged and flat archives behave exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_archive: Option<String>,

    // -- Optional BitTorrent transport hints (transport only, never trust). --
    // Trust always comes from the Ed25519-signed manifest plus BLAKE3/SHA-256
    // digest verification; these fields only describe *how* bytes are fetched.
    /// HTTPS URL of a `.torrent` file for this artifact (aria2c/transmission/rqbit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent_url: Option<String>,
    /// Magnet URI carrying the infohash + trackers + web seeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnet_uri: Option<String>,
    /// v1 infohash (lowercase hex, 40 chars) when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infohash_v1: Option<String>,
    /// v2 infohash (lowercase hex, 64 chars) when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infohash_v2: Option<String>,
    /// Web seed URLs (HTTPS) the client may also pull from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub web_seeds: Vec<String>,

    // -- Optional HTTPS mirror fallbacks for the same artifact. --
    /// Additional HTTPS URLs serving byte-identical copies of this artifact.
    /// Downloads try `url` first, then each mirror in order; every failure is
    /// reported per-mirror so one dead link never hides working alternatives.
    /// Optional and backward compatible: pre-existing manifests parse unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,

    // -- Availability metadata (honest reachability, separate from trust). --
    /// When the artifact URL was last probed for reachability/digest match.
    /// Optional so pre-existing manifests parse unchanged; absence means
    /// "never checked" and the UI must not claim the artifact is installable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub availability: Option<ArtifactAvailability>,
}

/// Last-known reachability/digest-check state of one artifact URL. This is
/// deliberately separate from manifest signature trust: a signed manifest can
/// still point at dead links, and the UI shows both facts independently.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ArtifactAvailability {
    /// Unix seconds when the check ran (0 = unknown).
    #[serde(default)]
    pub checked_unix: u64,
    /// One of `verified` (URL live + digests matched a real download),
    /// `unverified` (never confirmed against an actual artifact), or
    /// `dead` (last probe failed). Free-form so future states stay compatible.
    #[serde(default)]
    pub status: String,
    /// Human-readable note explaining the check result and its date.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ArtifactAvailability {
    /// True when the artifact was confirmed live with matching digests.
    pub fn is_verified(&self) -> bool {
        self.status == "verified"
    }
}

impl TargetArtifact {
    /// True when the artifact is a single portable executable / AppImage that
    /// must be copied into the install directory instead of archive-extracted.
    pub fn is_binary(&self) -> bool {
        self.archive.eq_ignore_ascii_case("binary")
    }

    /// Validate an `exec` path destined for a `"binary"` artifact: it must be
    /// non-empty, relative, free of `..`/absolute/drive components, and stay
    /// inside the install root (same boundary rules as archive entries).
    pub fn validate_binary_exec(&self) -> crate::Result<std::path::PathBuf> {
        let staging = std::path::Path::new(".");
        extract::sanitize_entry_path(staging, &self.exec)
    }

    /// True when any BitTorrent transport hint is present for this artifact.
    pub fn has_torrent_transport(&self) -> bool {
        self.torrent_url.is_some() || self.magnet_uri.is_some()
    }

    /// All candidate HTTPS URLs for this artifact, primary first, mirrors after.
    /// Duplicates are removed while preserving order.
    pub fn candidate_urls(&self) -> Vec<&str> {
        let mut out: Vec<&str> = vec![self.url.as_str()];
        for m in &self.mirrors {
            if !out.contains(&m.as_str()) {
                out.push(m.as_str());
            }
        }
        out
    }
}

/// Verify a downloaded artifact against its manifest-declared digests:
/// BLAKE3 always, plus SHA-256 when the manifest declares one.
pub fn verify_artifact_digest(path: &std::path::Path, artifact: &TargetArtifact) -> Result<()> {
    crypto::verify_blake3_file(path, &artifact.blake3)?;
    if let Some(sha) = &artifact.sha256 {
        crypto::verify_sha256_file(path, sha)?;
    }
    Ok(())
}

pub fn host_target() -> String {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64".to_owned(),
        ("linux", "aarch64") => "linux-aarch64".to_owned(),
        ("windows", "x86_64") => "windows-x86_64".to_owned(),
        ("macos", "aarch64") => "macos-aarch64".to_owned(),
        ("macos", "x86_64") => "macos-x86_64".to_owned(),
        (os, arch) => format!("{os}-{arch}"),
    }
}

/// How a catalog artifact can be played on the current host. Drives the
/// catalog filter pills and the Install vs "Get Installer" button decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playability {
    /// Native verified target for the host OS: one-click digest-verified install.
    OneClick,
    /// Windows target on a Linux host with Wine/Umu detected ("via Wine/Proton").
    ViaWine,
    /// Linux target surfaced on a Windows host with WSL2 available.
    ViaWsl,
    /// Verified `.jar` artifact that launches through the Java runtime.
    Java,
    /// Official download link never confirmed against a real artifact digest:
    /// external installer only — in-app install/digest checks must never run.
    External,
}

impl Playability {
    /// True when an in-app digest-verified install is meaningful for this
    /// playability (everything except [`Playability::External`]).
    pub fn installable_in_app(&self) -> bool {
        !matches!(self, Playability::External)
    }

    /// Short label rendered next to catalog badges ("via Wine/Proton", …).
    pub fn label(&self) -> &'static str {
        match self {
            Playability::OneClick => "1-click install",
            Playability::ViaWine => "via Wine/Proton",
            Playability::ViaWsl => "Playable via WSL2",
            Playability::Java => "via Java",
            Playability::External => "external installer",
        }
    }
}

/// True when the artifact was confirmed live with matching digests and carries
/// a real BLAKE3 digest (an empty digest can never pass verification).
pub fn artifact_is_verified(artifact: &TargetArtifact) -> bool {
    !artifact.blake3.is_empty()
        && artifact
            .availability
            .as_ref()
            .is_some_and(|a| a.status == "verified")
}

/// Resolve how `artifact` (declared for manifest target `target_key`) can be
/// played on the host OS `host`. Unverified/empty-digest artifacts are always
/// [`Playability::External`]; otherwise Wine/WSL fallbacks and Java `.jar`
/// launches are detected live on this host.
pub fn resolve_playability(artifact: &TargetArtifact, target_key: &str, host: &str) -> Playability {
    if !artifact_is_verified(artifact) {
        return Playability::External;
    }
    if host.starts_with("linux") && target_key.starts_with("windows") && runner::wine_available() {
        return Playability::ViaWine;
    }
    if host.starts_with("windows") && target_key.starts_with("linux") && runner::wsl_available() {
        return Playability::ViaWsl;
    }
    if artifact.exec.to_ascii_lowercase().ends_with(".jar") {
        return Playability::Java;
    }
    // InnoSetup containers need the external `innoextract` tool to unpack;
    // without it the target degrades cleanly to "external installer" instead
    // of offering a one-click install that could only fail.
    if artifact.archive == "inno" && !crate::extract::innoextract_available() {
        return Playability::External;
    }
    Playability::OneClick
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEGACY_MANIFEST: &str = r#"{
        "version": 1,
        "source_id": "community-oss",
        "name": "Legacy Mirror",
        "games": [{
            "id": "old-game",
            "title": "Old Game",
            "version": "0.9.0",
            "tags": ["fps"],
            "targets": {
                "linux-x86_64": {
                    "url": "https://mirror.example.org/old.tar.zst",
                    "size": 1024,
                    "blake3": "cd",
                    "archive": "tar.zst",
                    "exec": "bin/old",
                    "args": []
                }
            }
        }]
    }"#;

    #[test]
    fn legacy_manifest_without_compat_deserializes() {
        let manifest: RepoManifest = serde_json::from_str(LEGACY_MANIFEST).expect("parse");
        assert_eq!(manifest.games.len(), 1);
        assert!(manifest.games[0].compat.is_none());
        assert_eq!(manifest.games[0].tags, vec!["fps".to_string()]);
    }

    #[test]
    fn manifest_with_compat_metadata_round_trips() {
        let mut manifest: RepoManifest = serde_json::from_str(LEGACY_MANIFEST).expect("parse");
        manifest.games[0].compat = Some(CompatMetadata {
            umu_game_id: Some("235320".into()),
            store: Some("steam".into()),
            proton_pref: Some("experimental".into()),
            dxvk: Some(true),
            vkd3d: None,
        });

        let json = serde_json::to_string(&manifest).expect("serialize");
        assert!(json.contains("\"umu_game_id\":\"235320\""));
        // Optional fields that are None must not appear on the wire.
        assert!(!json.contains("vkd3d"));

        let back: RepoManifest = serde_json::from_str(&json).expect("deserialize");
        let compat = back.games[0].compat.as_ref().expect("compat present");
        assert_eq!(compat.umu_game_id.as_deref(), Some("235320"));
        assert_eq!(compat.store.as_deref(), Some("steam"));
        assert_eq!(compat.proton_pref.as_deref(), Some("experimental"));
        assert_eq!(compat.dxvk, Some(true));
        assert_eq!(compat.vkd3d, None);
    }

    #[test]
    fn compat_defaults_to_empty_when_omitted() {
        let compat: CompatMetadata = serde_json::from_str("{}").expect("parse");
        assert!(compat.umu_game_id.is_none());
        assert!(compat.dxvk.is_none());
        assert_eq!(compat, CompatMetadata::default());
    }

    #[test]
    fn torrent_transport_fields_are_optional_and_backward_compatible() {
        // Pre-1.2 artifacts without any torrent hints still deserialize.
        let artifact: TargetArtifact = serde_json::from_str(
            r#"{
                "url": "https://mirror.example.org/game.tar.zst",
                "size": 1024,
                "blake3": "ab",
                "archive": "tar.zst",
                "exec": "bin/game",
                "args": []
            }"#,
        )
        .expect("parse legacy artifact");
        assert!(!artifact.has_torrent_transport());
        // Absent optional fields must not be re-emitted on the wire.
        let json = serde_json::to_string(&artifact).expect("serialize");
        assert!(!json.contains("torrent_url"));
        assert!(!json.contains("magnet_uri"));
        assert!(!json.contains("infohash"));
        assert!(!json.contains("web_seeds"));

        // Full torrent hints round-trip.
        let artifact: TargetArtifact = serde_json::from_str(
            r#"{
                "url": "https://mirror.example.org/game.tar.zst",
                "size": 1024,
                "blake3": "ab",
                "archive": "tar.zst",
                "exec": "bin/game",
                "args": [],
                "torrent_url": "https://mirror.example.org/game.torrent",
                "magnet_uri": "magnet:?xt=urn:btih:aa",
                "infohash_v1": "aa",
                "infohash_v2": "bb",
                "web_seeds": ["https://seed.example.org/game.tar.zst"]
            }"#,
        )
        .expect("parse torrent artifact");
        assert!(artifact.has_torrent_transport());
        let json = serde_json::to_string(&artifact).expect("serialize");
        assert!(json.contains("\"torrent_url\""));
        assert!(json.contains("\"web_seeds\""));
    }

    #[test]
    fn mirror_fallback_urls_are_optional_and_ordered() {
        // Pre-1.3 artifacts without mirrors still deserialize and are not re-emitted.
        let artifact: TargetArtifact = serde_json::from_str(
            r#"{
                "url": "https://mirror.example.org/game.tar.zst",
                "size": 1024,
                "blake3": "ab",
                "archive": "tar.zst",
                "exec": "bin/game",
                "args": []
            }"#,
        )
        .expect("parse legacy artifact");
        assert!(artifact.mirrors.is_empty());
        let json = serde_json::to_string(&artifact).expect("serialize");
        assert!(!json.contains("mirrors"));
        assert_eq!(
            artifact.candidate_urls(),
            vec!["https://mirror.example.org/game.tar.zst"]
        );

        // Mirrors round-trip; the primary URL stays first and duplicates drop out.
        let artifact: TargetArtifact = serde_json::from_str(
            r#"{
                "url": "https://primary.example.org/game.zip",
                "size": 1024,
                "blake3": "ab",
                "archive": "zip",
                "exec": "game.exe",
                "args": [],
                "mirrors": [
                    "https://mirror-a.example.org/game.zip",
                    "https://primary.example.org/game.zip",
                    "https://mirror-b.example.org/game.zip"
                ]
            }"#,
        )
        .expect("parse mirror artifact");
        assert_eq!(
            artifact.candidate_urls(),
            vec![
                "https://primary.example.org/game.zip",
                "https://mirror-a.example.org/game.zip",
                "https://mirror-b.example.org/game.zip",
            ]
        );
        let json = serde_json::to_string(&artifact).expect("serialize");
        assert!(json.contains("\"mirrors\""));
    }

    #[test]
    fn trailer_accepts_string_and_object_forms() {
        // Compact string form.
        let game: GameEntry = serde_json::from_str(
            r#"{
                "id": "g", "title": "G", "version": "1.0.0",
                "trailer": "https://www.youtube.com/watch?v=abc12345678",
                "targets": {}
            }"#,
        )
        .expect("parse string trailer");
        let trailer = game.trailer.as_ref().expect("trailer present");
        assert_eq!(trailer.url(), "https://www.youtube.com/watch?v=abc12345678");
        assert!(trailer.is_https());
        assert!(trailer.poster().is_none());

        // Object form with poster + title.
        let game: GameEntry = serde_json::from_str(
            r#"{
                "id": "g", "title": "G", "version": "1.0.0",
                "trailer": {
                    "url": "https://player.vimeo.com/video/76979871",
                    "poster": "https://cdn.example.org/poster.jpg",
                    "title": "Official Trailer"
                },
                "targets": {}
            }"#,
        )
        .expect("parse object trailer");
        let trailer = game.trailer.as_ref().expect("trailer present");
        assert_eq!(trailer.url(), "https://player.vimeo.com/video/76979871");
        assert_eq!(trailer.poster(), Some("https://cdn.example.org/poster.jpg"));
        assert_eq!(trailer.title(), Some("Official Trailer"));

        // Object form with only the required url still parses.
        let game: GameEntry = serde_json::from_str(
            r#"{
                "id": "g", "title": "G", "version": "1.0.0",
                "trailer": { "url": "https://archive.org/details/some-game" },
                "targets": {}
            }"#,
        )
        .expect("parse minimal object trailer");
        assert!(game.trailer.as_ref().unwrap().is_https());
    }

    #[test]
    fn trailer_is_optional_and_not_re_emitted_when_absent() {
        // Pre-v1 manifests without a trailer still deserialize ...
        let mut manifest: RepoManifest = serde_json::from_str(LEGACY_MANIFEST).expect("parse");
        assert!(manifest.games[0].trailer.is_none());
        // ... and the field never appears on the wire when unset.
        let json = serde_json::to_string(&manifest).expect("serialize");
        assert!(!json.contains("trailer"));

        // Set trailers round-trip through JSON unchanged.
        manifest.games[0].trailer = Some(Trailer::Url("https://x.dev/t.mp4".into()));
        let json = serde_json::to_string(&manifest).expect("serialize");
        assert!(json.contains("\"trailer\":\"https://x.dev/t.mp4\""));
        let back: RepoManifest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(
            back.games[0].trailer,
            Some(Trailer::Url("https://x.dev/t.mp4".into()))
        );
    }

    #[test]
    fn trailer_validation_rejects_non_https_urls() {
        // The shared validation helper flags plaintext-http and scheme-less URLs.
        assert!(Trailer::Url("https://ok.dev/t.webm".into()).is_https());
        assert!(!Trailer::Url("http://insecure.dev/t.mp4".into()).is_https());
        assert!(!Trailer::Url("ftp://files.dev/t.mp4".into()).is_https());
        assert!(!Trailer::Info {
            url: "//protocol-relative.dev/t.mp4".into(),
            poster: None,
            title: None,
        }
        .is_https());

        // verify_feed_bundle-style manifest validation rejects non-HTTPS trailers.
        let mut manifest: RepoManifest = serde_json::from_str(LEGACY_MANIFEST).expect("parse");
        manifest.games[0].trailer = Some(Trailer::Url("http://insecure.dev/t.mp4".into()));
        assert!(!manifest
            .games
            .iter()
            .filter_map(|g| g.trailer.as_ref())
            .all(|t| t.is_https()));
    }
}
