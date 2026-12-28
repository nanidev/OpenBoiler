use std::path::Path;

use super::{compute_file_digests, FeedCheck};
use crate::error::Result;
use crate::SignedRepoManifest;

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
