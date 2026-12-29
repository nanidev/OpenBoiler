use std::fmt;

/// Typed errors for boiler-core. Library code never panics on untrusted input;
/// every failure path returns one of these variants.
#[derive(Debug)]
pub enum CoreError {
    /// JSON payload could not be parsed into the expected schema.
    Json(serde_json::Error),
    /// A base64 field (public key, signature) was malformed.
    Base64(base64::DecodeError),
    /// An Ed25519 public key was not exactly 32 bytes after decoding.
    PublicKeyLength { got: usize },
    /// The manifest signature did not verify against the source public key.
    SignatureInvalid,
    /// A downloaded artifact's digest did not match the manifest declaration.
    /// `algorithm` names the check that failed ("BLAKE3" or "SHA-256").
    DigestMismatch {
        algorithm: &'static str,
        expected: String,
        actual: String,
    },
    /// An archive entry or install path attempted to escape its root.
    PathTraversal(String),
    /// An archive could not be read or decoded (corrupt or unsupported).
    Archive(String),
    /// The selected runner binary (umu-run/wine) is not resolvable on PATH.
    RunnerMissing { profile: String, program: String },
    /// A PROTONPATH override points at a directory that does not exist.
    ProtonPathInvalid(String),
    /// I/O failure while reading, writing, downloading, or installing.
    Io(std::io::Error),
    /// Feed authoring/publishing input was invalid (bad URL scheme, missing
    /// artifacts, etc.). Distinct from path-traversal so messages stay honest.
    Publish(String),
    /// A caller-supplied identifier or argument did not resolve to anything.
    NotFound(String),
    /// Every configured mirror for one artifact failed. `attempts` carries the
    /// per-mirror reason so a single dead link never hides working alternatives.
    AllMirrorsFailed {
        attempts: Vec<crate::fetch::MirrorAttempt>,
    },
    /// An active transfer was aborted through its [`crate::fetch::TransferControl`]
    /// (user Cancel). Distinct from I/O errors so callers can tell an intentional
    /// abort apart from a genuine failure and skip error bookkeeping.
    TransferCancelled,
    /// An active transfer was suspended through its
    /// [`crate::fetch::TransferControl`] (user Pause): the partial file stays on
    /// disk so a later resume continues via HTTP Range requests.
    TransferPaused,
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoreError::Json(e) => write!(f, "invalid JSON: {e}"),
            CoreError::Base64(e) => write!(f, "invalid base64: {e}"),
            CoreError::PublicKeyLength { got } => {
                write!(f, "Ed25519 public key must be 32 bytes, got {got}")
            }
            CoreError::SignatureInvalid => write!(f, "manifest signature verification failed"),
            CoreError::DigestMismatch {
                algorithm,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "{algorithm} digest mismatch: expected {expected}, got {actual}"
                )
            }
            CoreError::PathTraversal(p) => write!(f, "path escapes destination root: {p}"),
            CoreError::Archive(m) => write!(f, "archive error: {m}"),
            CoreError::RunnerMissing { profile, program } => {
                if program.eq_ignore_ascii_case("java") || program.ends_with("java.exe") {
                    write!(f, "Java runtime not found ({program}): this game is a .jar and needs a JDK/JRE. Install one from https://adoptium.net (or any OpenJDK build), or open OpenBoiler's Runner Setup Guide for direct download links, then launch again.")
                } else {
                    write!(f, "{profile} runner not found on PATH ({program}); install it to launch this game - see OpenBoiler's Runner Setup Guide for direct download links")
                }
            }
            CoreError::ProtonPathInvalid(p) => {
                write!(f, "PROTONPATH does not point to an existing directory: {p}")
            }
            CoreError::Io(e) => write!(f, "I/O error: {e}"),
            CoreError::Publish(m) => write!(f, "feed publishing error: {m}"),
            CoreError::NotFound(m) => write!(f, "not found: {m}"),
            CoreError::AllMirrorsFailed { attempts } => {
                write!(f, "all {} artifact mirrors failed:", attempts.len())?;
                for a in attempts {
                    write!(
                        f,
                        "\n  - {}: {}",
                        a.url,
                        a.error.as_deref().unwrap_or("unknown error")
                    )?;
                }
                Ok(())
            }
            CoreError::TransferCancelled => write!(f, "transfer cancelled"),
            CoreError::TransferPaused => write!(f, "transfer paused"),
        }
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CoreError::Json(e) => Some(e),
            CoreError::Base64(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for CoreError {
    fn from(e: serde_json::Error) -> Self {
        CoreError::Json(e)
    }
}

impl From<base64::DecodeError> for CoreError {
    fn from(e: base64::DecodeError) -> Self {
        CoreError::Base64(e)
    }
}

impl From<std::io::Error> for CoreError {
    fn from(e: std::io::Error) -> Self {
        // Disk-full gets actionable guidance instead of a raw OS error code.
        let disk_full = matches!(e.raw_os_error(), Some(112) | Some(28));
        if disk_full {
            CoreError::Io(std::io::Error::other(format!(
                "insufficient disk space on the games drive ({e}); free up space and retry"
            )))
        } else {
            CoreError::Io(e)
        }
    }
}

impl From<zip::result::ZipError> for CoreError {
    fn from(e: zip::result::ZipError) -> Self {
        CoreError::Archive(e.to_string())
    }
}

impl From<ureq::Error> for CoreError {
    fn from(e: ureq::Error) -> Self {
        // Network-level failures get offline guidance so the UI can point at
        // cached feeds and the bundled seed catalog instead of a raw transport error.
        let offline = match &e {
            ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
            ureq::Error::Io(io) => matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::NotConnected
                    | std::io::ErrorKind::HostUnreachable
                    | std::io::ErrorKind::NetworkDown
                    | std::io::ErrorKind::AddrNotAvailable
            ),
            _ => false,
        };
        if offline {
            CoreError::Io(std::io::Error::other(format!(
                "network unreachable ({e}) - you appear to be offline; cached feeds and the bundled seed catalog still work"
            )))
        } else {
            CoreError::Io(std::io::Error::other(e.to_string()))
        }
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_missing_java_gets_actionable_guidance() {
        let err = CoreError::RunnerMissing {
            profile: "native".to_owned(),
            program: "java".to_owned(),
        };
        let msg = err.to_string();
        assert!(msg.contains("Java runtime not found"));
        assert!(msg.contains("adoptium.net"));
        assert!(msg.contains("Runner Setup Guide"));
    }

    #[test]
    fn runner_missing_generic_mentions_setup_guide() {
        let err = CoreError::RunnerMissing {
            profile: "wine".to_owned(),
            program: "wine".to_owned(),
        };
        let msg = err.to_string();
        assert!(msg.contains("wine"));
        assert!(msg.contains("Runner Setup Guide"));
    }

    #[test]
    fn ureq_offline_errors_surface_guidance() {
        let err: CoreError = ureq::Error::HostNotFound.into();
        let msg = err.to_string();
        assert!(msg.contains("offline"));
        assert!(msg.contains("bundled seed"));
    }
}
