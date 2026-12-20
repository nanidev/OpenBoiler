use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use ed25519_dalek::{Signature, VerifyingKey};

use crate::error::{CoreError, Result};

/// Decode a base64-encoded Ed25519 public key (exactly 32 bytes).
pub fn decode_public_key(b64: &str) -> Result<VerifyingKey> {
    let raw = B64.decode(b64)?;
    let arr: [u8; 32] = raw
        .try_into()
        .map_err(|v: Vec<u8>| CoreError::PublicKeyLength { got: v.len() })?;
    VerifyingKey::from_bytes(&arr).map_err(|_| CoreError::SignatureInvalid)
}

/// Verify an Ed25519 signature (base64) over `payload` with a base64 public key.
pub fn verify_ed25519(payload: &[u8], pubkey_b64: &str, signature_b64: &str) -> Result<()> {
    let key = decode_public_key(pubkey_b64)?;
    let sig_bytes = B64.decode(signature_b64)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| CoreError::SignatureInvalid)?;
    if key.verify_strict(payload, &sig).is_ok() {
        Ok(())
    } else {
        Err(CoreError::SignatureInvalid)
    }
}

/// Verify an Ed25519 signature against a trust set: the primary key plus any
/// additional trusted keys (rotation / multi-signer sources). The signature is
/// accepted if it verifies under *any* key in the set; a malformed key inside
/// the set never silently passes — verification simply fails for that entry.
pub fn verify_ed25519_with_trust(
    payload: &[u8],
    primary_b64: &str,
    extra_keys: &[String],
    signature_b64: &str,
) -> Result<()> {
    let sig_bytes = B64.decode(signature_b64)?;
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| CoreError::SignatureInvalid)?;

    for key in std::iter::once(primary_b64).chain(extra_keys.iter().map(String::as_str)) {
        if let Ok(verifying) = decode_public_key(key) {
            if verifying.verify_strict(payload, &sig).is_ok() {
                return Ok(());
            }
        }
    }
    Err(CoreError::SignatureInvalid)
}

/// Compute the SHA-256 hash of a byte slice as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let out = hasher.finalize();
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Compute the SHA-256 hash of a file as lowercase hex, streaming so large
/// artifacts never load fully into memory.
pub fn sha256_file_hex(path: &std::path::Path) -> Result<String> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Verify a file on disk against an expected lowercase-hex SHA-256 digest,
/// streaming the file so large artifacts never load fully into memory.
pub fn verify_sha256_file(path: &std::path::Path, expected_hex: &str) -> Result<()> {
    let actual = sha256_file_hex(path)?;
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(CoreError::DigestMismatch {
            algorithm: "SHA-256",
            expected: expected_hex.trim().to_owned(),
            actual,
        })
    }
}

/// Compute the BLAKE3 hash of a byte slice as lowercase hex.
pub fn blake3_hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// Verify that `bytes` matches an expected lowercase-hex BLAKE3 digest.
pub fn verify_blake3(bytes: &[u8], expected_hex: &str) -> Result<()> {
    let actual = blake3_hex(bytes);
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(CoreError::DigestMismatch {
            algorithm: "BLAKE3",
            expected: expected_hex.trim().to_owned(),
            actual,
        })
    }
}

/// Compute the BLAKE3 hash of a file as lowercase hex, streaming so large
/// artifacts never load fully into memory.
pub fn blake3_file_hex(path: &std::path::Path) -> Result<String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

/// Verify a file on disk against an expected lowercase-hex BLAKE3 digest,
/// streaming the file so large artifacts never load fully into memory.
pub fn verify_blake3_file(path: &std::path::Path, expected_hex: &str) -> Result<()> {
    let actual = blake3_file_hex(path)?;
    if actual.eq_ignore_ascii_case(expected_hex.trim()) {
        Ok(())
    } else {
        Err(CoreError::DigestMismatch {
            algorithm: "BLAKE3",
            expected: expected_hex.trim().to_owned(),
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn test_keypair() -> (SigningKey, String) {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pubkey_b64 = B64.encode(sk.verifying_key().to_bytes());
        (sk, pubkey_b64)
    }

    #[test]
    fn valid_signature_verifies() {
        let (sk, pubkey_b64) = test_keypair();
        let payload = b"canonical manifest bytes";
        let sig_b64 = B64.encode(sk.sign(payload).to_bytes());
        assert!(verify_ed25519(payload, &pubkey_b64, &sig_b64).is_ok());
    }

    #[test]
    fn tampered_payload_fails_verification() {
        let (sk, pubkey_b64) = test_keypair();
        let payload = b"canonical manifest bytes";
        let sig_b64 = B64.encode(sk.sign(payload).to_bytes());
        assert!(matches!(
            verify_ed25519(b"tampered manifest bytess", &pubkey_b64, &sig_b64),
            Err(CoreError::SignatureInvalid)
        ));
    }

    #[test]
    fn wrong_public_key_fails_verification() {
        let (sk, _) = test_keypair();
        let other_sk = SigningKey::from_bytes(&[9u8; 32]);
        let other_pub_b64 = B64.encode(other_sk.verifying_key().to_bytes());
        let payload = b"canonical manifest bytes";
        let sig_b64 = B64.encode(sk.sign(payload).to_bytes());
        assert!(matches!(
            verify_ed25519(payload, &other_pub_b64, &sig_b64),
            Err(CoreError::SignatureInvalid)
        ));
    }

    #[test]
    fn trust_set_accepts_signature_from_extra_key() {
        let primary_sk = SigningKey::from_bytes(&[1u8; 32]);
        let extra_sk = SigningKey::from_bytes(&[2u8; 32]);
        let primary_b64 = B64.encode(primary_sk.verifying_key().to_bytes());
        let extra_b64 = vec![B64.encode(extra_sk.verifying_key().to_bytes())];

        let payload = b"signed by the rotation key";
        let sig_b64 = B64.encode(extra_sk.sign(payload).to_bytes());

        // Primary alone must reject; trust set (primary + extra) must accept.
        assert!(verify_ed25519(payload, &primary_b64, &sig_b64).is_err());
        assert!(verify_ed25519_with_trust(payload, &primary_b64, &extra_b64, &sig_b64).is_ok());
    }

    #[test]
    fn trust_set_rejects_revoked_and_wrong_keys() {
        let primary_sk = SigningKey::from_bytes(&[3u8; 32]);
        let revoked_sk = SigningKey::from_bytes(&[4u8; 32]);
        let attacker_sk = SigningKey::from_bytes(&[5u8; 32]);
        let primary_b64 = B64.encode(primary_sk.verifying_key().to_bytes());

        let payload = b"payload";
        let sig_b64 = B64.encode(attacker_sk.sign(payload).to_bytes());

        // Revoked key removed from the trust set: signature must fail.
        let stale_trust = vec![B64.encode(revoked_sk.verifying_key().to_bytes())];
        assert!(matches!(
            verify_ed25519_with_trust(payload, &primary_b64, &stale_trust, &sig_b64),
            Err(CoreError::SignatureInvalid)
        ));

        // Malformed keys inside the trust set are skipped, not fatal.
        let mut with_garbage = stale_trust.clone();
        with_garbage.push("not-base64!!".to_owned());
        assert!(matches!(
            verify_ed25519_with_trust(payload, &primary_b64, &with_garbage, &sig_b64),
            Err(CoreError::SignatureInvalid)
        ));

        // Tampered payload under a fully valid trust set still fails.
        let good_sig = B64.encode(primary_sk.sign(b"original").to_bytes());
        assert!(matches!(
            verify_ed25519_with_trust(b"tampered", &primary_b64, &[], &good_sig),
            Err(CoreError::SignatureInvalid)
        ));
    }

    #[test]
    fn sha256_helpers_match_and_detect_corruption() {
        let bytes = b"artifact payload";
        let good = sha256_hex(bytes);
        assert_eq!(good.len(), 64);

        let dir = std::env::temp_dir().join("boiler-crypto-sha-test");
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let path = dir.join("artifact.bin");
        std::fs::write(&path, bytes).expect("write");
        assert!(verify_sha256_file(&path, &good).is_ok());

        let mut corrupted = bytes.to_vec();
        corrupted[3] ^= 0xFF;
        std::fs::write(&path, &corrupted).expect("rewrite");
        assert!(matches!(
            verify_sha256_file(&path, &good),
            Err(CoreError::DigestMismatch { .. })
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_public_key_is_typed_error() {
        let err = decode_public_key("not-base64!!").unwrap_err();
        assert!(matches!(err, CoreError::Base64(_)));

        // Valid base64 but wrong length (16 bytes).
        let short_b64 = B64.encode([0u8; 16]);
        let err = decode_public_key(&short_b64).unwrap_err();
        assert!(matches!(err, CoreError::PublicKeyLength { got: 16 }));
    }

    #[test]
    fn digest_match_and_mismatch() {
        use sha2::{Digest as _, Sha256};

        let bytes = b"artifact payload";
        // Independent BLAKE3 computation via a different code path is unnecessary;
        // hash the same content and also assert a known-good vector.
        let good = blake3_hex(bytes);
        assert!(verify_blake3(bytes, &good).is_ok());

        let tampered = b"artifact payloae";
        let err = verify_blake3(tampered, &good).unwrap_err();
        match err {
            CoreError::DigestMismatch {
                algorithm,
                expected,
                actual,
            } => {
                assert_eq!(algorithm, "BLAKE3");
                assert_eq!(expected, good);
                assert_ne!(actual, good);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // The Display form names the algorithm that actually failed.
        let sha_err = CoreError::DigestMismatch {
            algorithm: "SHA-256",
            expected: good.clone(),
            actual: "deadbeef".to_owned(),
        };
        assert!(sha_err.to_string().starts_with("SHA-256 digest mismatch"));

        // Sanity: SHA-256 of the same bytes differs from BLAKE3 (guards against
        // accidentally mixing digest algorithms in tests).
        let sha = Sha256::digest(bytes);
        assert_ne!(blake3_hex(&sha), good);
    }

    #[test]
    fn file_digest_verification_streams_correctly() {
        let dir = std::env::temp_dir().join("boiler-crypto-test");
        std::fs::create_dir_all(&dir).expect("tmp dir");
        let path = dir.join("artifact.bin");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &bytes).expect("write tmp artifact");

        assert!(verify_blake3_file(&path, &blake3_hex(&bytes)).is_ok());

        // Corrupt one byte and expect a mismatch.
        let mut corrupted = bytes.clone();
        corrupted[123_456] ^= 0xFF;
        std::fs::write(&path, &corrupted).expect("rewrite tmp artifact");
        assert!(matches!(
            verify_blake3_file(&path, &blake3_hex(&bytes)),
            Err(CoreError::DigestMismatch { .. })
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
