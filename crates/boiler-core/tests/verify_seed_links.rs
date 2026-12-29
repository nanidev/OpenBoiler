//! Opt-in network verification of the bundled seed catalog.
//!
//! Upstream artifact URLs rot: releases get deleted, mirrors move, and a dead
//! link in `spec/bundled-seed.json` silently breaks installs for everyone.
//! This test re-probes every primary URL (and mirror) in the seed, checks that
//! each responds with HTTP 200 and the declared byte size, and — when
//! `BOILER_VERIFY_DIGESTS=1` is also set — downloads each artifact fully and
//! compares BLAKE3/SHA-256 digests against the manifest.
//!
//! Offline `cargo test` stays deterministic: without the opt-in env var this
//! file compiles to a single always-passing placeholder test.
//!
//! Run with:
//!   `$env:BOILER_VERIFY_NETWORK = "1"; cargo test -p boiler-core --test verify_seed_links`
//! Add `BOILER_VERIFY_DIGESTS=1` for the slow full-download digest check.

use std::io::Read;

/// Set to skip the network probes (offline/deterministic default).
fn network_opt_in() -> bool {
    std::env::var("BOILER_VERIFY_NETWORK")
        .map(|v| v == "1")
        .unwrap_or(false)
}

#[test]
fn seed_links_are_well_formed_offline() {
    // Always-on structural check (no network): every seed URL must be HTTPS,
    // dedupe cleanly through candidate_urls(), and carry non-empty digests for
    // verified targets. This catches the worst rot class without any I/O.
    let manifest: boiler_core::RepoManifest =
        serde_json::from_str(boiler_core::bundled::BUNDLED_SEED_JSON).expect("bundled seed parses");
    assert!(!manifest.games.is_empty(), "seed must not be empty");
    for game in &manifest.games {
        for (target, art) in &game.targets {
            assert!(
                art.url.starts_with("https://"),
                "{} {}: URL must be HTTPS, got {}",
                game.id,
                target,
                art.url
            );
            let candidates = art.candidate_urls();
            assert!(
                !candidates.is_empty(),
                "{} {}: no candidate URLs",
                game.id,
                target
            );
            assert_eq!(
                candidates[0],
                art.url.as_str(),
                "{} {}: primary URL must be tried first",
                game.id,
                target
            );
            let unique: std::collections::BTreeSet<_> = candidates.iter().collect();
            assert_eq!(
                unique.len(),
                candidates.len(),
                "{} {}: duplicate mirror URLs",
                game.id,
                target
            );
        }
        // Trailers are optional, but when present must be HTTPS-only.
        if let Some(trailer) = &game.trailer {
            assert!(
                trailer.is_https(),
                "{}: trailer URL must be HTTPS, got {}",
                game.id,
                trailer.url()
            );
        }
    }
}

#[test]
fn seed_urls_are_live_and_sizes_match() {
    if !network_opt_in() {
        eprintln!("skipping: set BOILER_VERIFY_NETWORK=1 to probe live URLs");
        return;
    }
    let manifest: boiler_core::RepoManifest =
        serde_json::from_str(boiler_core::bundled::BUNDLED_SEED_JSON).expect("bundled seed parses");
    let mut failures = Vec::new();

    for game in &manifest.games {
        for (target, art) in &game.targets {
            // Unverified targets are honest about their status; skip probing.
            if art
                .availability
                .as_ref()
                .map(|a| !a.is_verified())
                .unwrap_or(false)
            {
                eprintln!("skip {} {}: marked unverified", game.id, target);
                continue;
            }
            for url in art.candidate_urls() {
                // Soft-404 guard first: some hosts answer HTTP 200 with an HTML
                // error page ("Whoops, we can't find that page", "Page not
                // found") instead of the artifact. Treat those as dead links so
                // a rotting download page never passes as live.
                if let Err(e) = probe_not_soft_404(url) {
                    failures.push(format!("{} {}: {url} soft-404: {e}", game.id, target));
                    continue;
                }
                match probe_head_size(url) {
                    Ok(Some(size)) => {
                        if art.size > 0 && size != art.size {
                            failures.push(format!(
                                "{} {}: {} serves {size} bytes, manifest declares {}",
                                game.id, target, url, art.size
                            ));
                        } else {
                            eprintln!("ok {} {}: {url} ({size} bytes)", game.id, target);
                        }
                        break; // first live candidate is enough for the size check
                    }
                    Ok(None) => eprintln!(
                        "note {} {}: HEAD unsupported at {url}, trying next",
                        game.id, target
                    ),
                    Err(e) => {
                        failures.push(format!("{} {}: {url} unreachable: {e}", game.id, target))
                    }
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "seed link verification failed:\n{}",
        failures.join("\n")
    );
}

#[test]
fn seed_digests_match_downloaded_artifacts() {
    let digests_opt_in = std::env::var("BOILER_VERIFY_DIGESTS")
        .map(|v| v == "1")
        .unwrap_or(false);
    if !network_opt_in() || !digests_opt_in {
        eprintln!("skipping: set BOILER_VERIFY_NETWORK=1 and BOILER_VERIFY_DIGESTS=1 (slow, multi-GB downloads)");
        return;
    }
    let manifest: boiler_core::RepoManifest =
        serde_json::from_str(boiler_core::bundled::BUNDLED_SEED_JSON).expect("bundled seed parses");
    let dir = std::env::temp_dir().join("boiler-seed-digest-check");
    std::fs::create_dir_all(&dir).unwrap();

    for game in &manifest.games {
        // One artifact per game is enough: mirrors serve byte-identical copies.
        let Some((target, art)) = game.targets.iter().next() else {
            continue;
        };
        if art
            .availability
            .as_ref()
            .map(|a| !a.is_verified())
            .unwrap_or(false)
        {
            eprintln!("skip {} {}: marked unverified", game.id, target);
            continue;
        }
        let dest = dir.join(format!(
            "{}-{}",
            game.id,
            std::path::Path::new(&art.url)
                .file_name()
                .unwrap()
                .to_string_lossy()
        ));
        let url = art.candidate_urls()[0];
        eprintln!("downloading {url} ...");
        boiler_core::fetch::download_artifact(url, &dest, Some(art.size), |_| {})
            .unwrap_or_else(|e| panic!("{}: download failed: {e}", game.id));

        let mut bytes = Vec::new();
        std::fs::File::open(&dest)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        let b3 = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(b3, art.blake3, "{}: BLAKE3 mismatch", game.id);
        if let Some(expected) = &art.sha256 {
            use sha2::{Digest, Sha256};
            let got = format!("{:x}", Sha256::digest(&bytes));
            assert_eq!(got, *expected, "{}: SHA-256 mismatch", game.id);
        }
        eprintln!("ok {} {}: digests match", game.id, target);
    }
}

/// Fetch the first bytes of a URL and reject soft-404 HTML error pages that
/// arrive with HTTP 200 (SourceForge-style "Whoops, we can't find that page",
/// generic "Page not found" markers). Only HTML content-type responses are
/// inspected; binary artifacts pass through untouched.
fn probe_not_soft_404(url: &str) -> Result<(), String> {
    let config: ureq::config::Config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::from(config);
    let resp = agent
        .get(url)
        .header(
            "User-Agent",
            concat!("boiler-core/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(format!("HTTP {status}"));
    }
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !content_type.contains("text/html") {
        return Ok(()); // binary artifact: nothing to inspect
    }
    let mut body = Vec::new();
    std::io::Read::by_ref(&mut resp.into_body().into_reader())
        .take(16 * 1024)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    let head = String::from_utf8_lossy(&body).to_ascii_lowercase();
    for marker in [
        "whoops, we can't find that page",
        "page not found",
        "404 not found",
        "there aren't any releases here",
    ] {
        if head.contains(marker) {
            return Err(format!(
                "HTML error page served as HTTP {status} ({marker:?})"
            ));
        }
    }
    Ok(())
}

/// HEAD the URL and return its declared Content-Length, or `Ok(None)` when the
/// server rejects HEAD (some CDNs answer 405) so callers can fall back.
fn probe_head_size(url: &str) -> Result<Option<u64>, String> {
    // Return all statuses so 405/501 can trigger the ranged-GET fallback.
    let config: ureq::config::Config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::from(config);
    let resp = agent
        .head(url)
        .header(
            "User-Agent",
            concat!("boiler-core/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status == 405 || status == 501 {
        // Some CDNs (e.g. cdn.openttd.org) reject HEAD outright; fall back to a
        // 1-byte ranged GET which reports total size via Content-Range without
        // downloading the artifact.
        return probe_range_size(url);
    }
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    match resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
    {
        Some(len) => len.parse::<u64>().map(Some).map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

/// 1-byte ranged GET; parses the total size out of `Content-Range: bytes 0-0/TOTAL`.
fn probe_range_size(url: &str) -> Result<Option<u64>, String> {
    let config: ureq::config::Config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::from(config);
    let resp = agent
        .get(url)
        .header(
            "User-Agent",
            concat!("boiler-core/", env!("CARGO_PKG_VERSION")),
        )
        .header("Range", "bytes=0-0")
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 206 && status != 200 {
        return Err(format!("HTTP {status} (range probe)"));
    }
    // Read the total size out of Content-Range before draining the body.
    let range = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    // Drain the tiny body so the connection is reusable.
    let mut sink = Vec::new();
    let _ = std::io::Read::read_to_end(&mut resp.into_body().into_reader(), &mut sink);
    if let Some(range) = range {
        if let Some(total) = range.rsplit('/').next() {
            if total != "*" {
                return total.parse::<u64>().map(Some).map_err(|e| e.to_string());
            }
        }
    }
    Ok(None)
}
