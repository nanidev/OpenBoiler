//! Runner/runtime detection: PATH probes, Proton/GE-Proton discovery, Java and
//! WSL availability checks, AppImage FUSE fallbacks, and capability reports.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{CoreError, Result};

use super::RunnerProfile;

/// A detected runner installation for the diagnostics/auto-detect view.
#[derive(Debug, Clone, Serialize)]
pub struct DetectedRunner {
    pub profile: RunnerProfile,
    /// Human label (e.g. "umu-run", "system wine", "GE-Proton9-xx").
    pub name: String,
    pub path: String,
}

/// Auto-detect installed Linux runners: `umu-run` and system Wine on PATH,
/// plus Proton/GE-Proton builds under the standard Steam compat directories.
/// On non-Linux hosts this returns only what is resolvable (typically empty).
pub fn detect_runners() -> Vec<DetectedRunner> {
    let mut out = Vec::new();

    for program in ["umu-run", "wine"] {
        if let Some(path) = find_on_path(program) {
            out.push(DetectedRunner {
                profile: if program == "umu-run" {
                    RunnerProfile::Umu
                } else {
                    RunnerProfile::Wine
                },
                name: if program == "wine" {
                    "system wine".to_owned()
                } else {
                    program.to_owned()
                },
                path: path.to_string_lossy().into_owned(),
            });
        }
    }

    // Proton/GE-Proton builds under Steam compat dirs (Linux + Windows layouts).
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let home = Path::new(&home);
        roots.push(home.join(".local/share/Steam/steamapps/compatibility"));
        roots.push(home.join(".steam/steam/steamapps/compatibility"));
        roots.push(home.join(".local/share/Steam/compatibilitytools.d"));
    }
    if let Ok(local) = std::env::var("ProgramFiles(x86)") {
        roots.push(Path::new(&local).join("Steam/steamapps/compatibility"));
    }

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_proton = name.starts_with("Proton") || name.starts_with("GE-Proton");
            if !is_proton {
                continue;
            }
            let path = entry.path();
            out.push(DetectedRunner {
                profile: RunnerProfile::Umu,
                name,
                path: path.to_string_lossy().into_owned(),
            });
        }
    }

    out
}

/// Validate a PROTONPATH override: it must be non-empty and an existing directory.
pub(crate) fn validate_proton_path(proton: &str) -> Result<()> {
    if proton.trim().is_empty() {
        return Err(CoreError::ProtonPathInvalid(
            "PROTONPATH is empty; unset the override or point it at a Proton build directory"
                .to_owned(),
        ));
    }
    let path = PathBuf::from(proton);
    if !path.is_dir() {
        return Err(CoreError::ProtonPathInvalid(format!(
            "PROTONPATH '{}' is not an existing directory",
            path.display()
        )));
    }
    Ok(())
}

/// Resolve a program name against `PATH` (testable seam for pre-flight checks).
pub(crate) fn find_on_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// One runner binary's availability result for the diagnostics view.
#[derive(Debug, Clone, Serialize)]
pub struct RunnerCheck {
    pub profile: RunnerProfile,
    pub program: String,
    pub available: bool,
    pub resolved_path: Option<String>,
}

/// Host-wide runner diagnostics used by the Settings pre-flight button and
/// the CLI/UI diagnostics bundle. Checks umu-run/wine resolution on PATH and
/// validates any PROTONPATH override; Native is always considered available.
pub fn runner_diagnostics() -> Vec<RunnerCheck> {
    let mut checks = vec![
        RunnerCheck {
            profile: RunnerProfile::Native,
            program: "(direct exec)".to_owned(),
            available: true,
            resolved_path: None,
        },
        RunnerCheck {
            profile: RunnerProfile::Umu,
            program: "umu-run".to_owned(),
            available: find_on_path("umu-run").is_some(),
            resolved_path: find_on_path("umu-run").map(|p| p.to_string_lossy().into_owned()),
        },
        RunnerCheck {
            profile: RunnerProfile::Wine,
            program: "wine".to_owned(),
            available: find_on_path("wine").is_some(),
            resolved_path: find_on_path("wine").map(|p| p.to_string_lossy().into_owned()),
        },
    ];

    // Surface PROTONPATH validity alongside the checks when set.
    if let Ok(proton) = std::env::var("PROTONPATH") {
        let valid = validate_proton_path(&proton).is_ok();
        checks.push(RunnerCheck {
            profile: RunnerProfile::Umu,
            program: format!("PROTONPATH={proton}"),
            available: valid,
            resolved_path: None,
        });
    }

    checks
}

/// Locate a Java runtime: `java`/`java.exe` on PATH first, then
/// `$JAVA_HOME/bin/java(.exe)`. Used for `.jar`-based game launches and the
/// runner capability report.
pub fn find_java() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["java.exe", "java"]
    } else {
        &["java"]
    };
    for name in names {
        if let Some(path) = find_on_path(name) {
            return Some(path);
        }
    }
    if let Ok(home) = std::env::var("JAVA_HOME") {
        if !home.trim().is_empty() {
            for name in names {
                let candidate = Path::new(&home).join("bin").join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// One runner/runtime capability row for the Settings "Runners & Runtimes"
/// guide and catalog playability badges. `detected` reflects a live probe of
/// this host; `unlocks`/`get_url` are static guidance rendered by the UI.
#[derive(Debug, Clone, Serialize)]
pub struct RunnerCapability {
    /// Stable machine key (e.g. `"wine"`, `"java"`, `"wsl"`).
    pub id: String,
    /// Human label shown in the guide.
    pub name: String,
    /// True when the runtime/runner was found on this host right now.
    pub detected: bool,
    /// Resolved binary path when detected.
    pub resolved_path: Option<String>,
    /// What installing this unlocks (one concise sentence).
    pub unlocks: String,
    /// Official download page (https), opened via the UI's external-link gate.
    pub get_url: &'static str,
}

/// Probe every runner/runtime relevant to the current host OS and return a
/// structured capability report for the Settings guide + catalog playability
/// fallbacks. Pure detection: nothing is installed or executed beyond PATH
/// lookups and `JAVA_HOME`/standard-location checks.
pub fn runner_capabilities() -> Vec<RunnerCapability> {
    // (id, name, candidate programs, unlocks, get_url)
    #[cfg(target_os = "linux")]
    let table: &[(&str, &str, &[&str], &str, &str)] = &[
        (
            "umu",
            "Umu Launcher (umu-run)",
            &["umu-run"],
            "Runs Windows (.exe) games with an isolated Wine/Proton prefix - zero manual config.",
            "https://github.com/Open-Wine-Components/umu-launcher",
        ),
        (
            "wine",
            "Wine",
            &["wine", "wine64"],
            "Runs Windows (.exe) games directly through the system Wine layer.",
            "https://www.winehq.org",
        ),
        (
            "java",
            "Java Runtime (OpenJDK)",
            &[],
            "Launches .jar games (FreeCol, TripleA, ...) via `java -jar` automatically.",
            "https://adoptium.net",
        ),
        (
            "dosbox",
            "DOSBox / DOSBox-X",
            &["dosbox", "dosbox-x"],
            "Runs classic DOS-era game builds.",
            "https://dosbox-x.com",
        ),
        (
            "scummvm",
            "ScummVM",
            &["scummvm"],
            "Runs classic point-and-click adventure engine games.",
            "https://www.scummvm.org",
        ),
        (
            "gamescope",
            "gamescope",
            &["gamescope"],
            "Micro-compositor wrapper for fullscreen/FPS-capped Linux gaming sessions.",
            "https://github.com/ValveSoftware/gamescope",
        ),
        (
            "mangohud",
            "MangoHud",
            &["mangohud"],
            "In-game FPS/performance overlay (enabled per game in Configure).",
            "https://github.com/mangohud/MangoHud",
        ),
    ];
    #[cfg(target_os = "windows")]
    let table: &[(&str, &str, &[&str], &str, &str)] = &[
        ("wsl", "Windows Subsystem for Linux (WSL2)", &["wsl.exe"],
         "Runs verified Linux (.tar.*/AppImage) game builds inside WSL2 when no native Windows build exists.",
         "https://learn.microsoft.com/windows/wsl/install"),
        ("sevenzip", "7-Zip", &[],
         "Unpacks NSIS `.exe` installer containers (AssaultCube, Naev, ...) 1-click without running setup wizards.",
         "https://www.7-zip.org"),
        ("java", "Java Runtime (OpenJDK)", &[],
         "Launches .jar games (FreeCol, TripleA, ...) via `java -jar` automatically.",
         "https://adoptium.net"),
        ("dosbox", "DOSBox / DOSBox-X", &["dosbox", "dosbox-x"],
         "Runs classic DOS-era game builds.",
         "https://dosbox-x.com"),
        ("scummvm", "ScummVM", &["scummvm"],
         "Runs classic point-and-click adventure engine games.",
         "https://www.scummvm.org"),
    ];
    #[cfg(target_os = "macos")]
    let table: &[(&str, &str, &[&str], &str, &str)] = &[
        (
            "wine",
            "Wine / Whisky / CrossOver",
            &["wine64", "wine", "whisky", "crossover"],
            "Runs Windows (.exe) game builds through a Wine-compatible layer.",
            "https://getwhisky.app",
        ),
        (
            "java",
            "Java Runtime (OpenJDK)",
            &[],
            "Launches .jar games (FreeCol, TripleA, ...) via `java -jar` automatically.",
            "https://adoptium.net",
        ),
        (
            "dosbox",
            "DOSBox-X",
            &["dosbox-x", "dosbox"],
            "Runs classic DOS-era game builds.",
            "https://dosbox-x.com",
        ),
        (
            "scummvm",
            "ScummVM",
            &["scummvm"],
            "Runs classic point-and-click adventure engine games.",
            "https://www.scummvm.org",
        ),
    ];
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    let table: &[(&str, &str, &[&str], &str, &str)] = &[];

    table
        .iter()
        .map(|(id, name, programs, unlocks, get_url)| {
            let resolved = resolve_capability(id, programs);
            RunnerCapability {
                id: (*id).to_owned(),
                name: (*name).to_owned(),
                detected: resolved.is_some(),
                resolved_path: resolved.as_ref().map(|p| p.to_string_lossy().into_owned()),
                unlocks: (*unlocks).to_owned(),
                get_url,
            }
        })
        .collect()
}

/// Resolve one capability row's binary: special-cased runtimes first (Java via
/// PATH/JAVA_HOME, 7-Zip via standard locations, WSL via System32), then a
/// plain PATH scan over the candidate program names.
fn resolve_capability(id: &str, programs: &[&str]) -> Option<PathBuf> {
    match id {
        "java" => find_java(),
        "sevenzip" => crate::extract::find_sevenz(),
        "wsl" => {
            if let Some(path) = find_on_path("wsl.exe") {
                return Some(path);
            }
            let system32 = Path::new(r"C:\Windows\System32").join("wsl.exe");
            system32.is_file().then_some(system32)
        }
        _ => programs.iter().find_map(|p| find_on_path(p)),
    }
}

/// True when a Wine/Proton layer (umu-run or wine) is available on this host -
/// the gate for "Playable via Wine/Proton" fallbacks of Windows targets.
pub fn wine_available() -> bool {
    cfg!(target_os = "linux")
        && (find_on_path("umu-run").is_some()
            || find_on_path("wine").is_some()
            || find_on_path("wine64").is_some())
}

/// True when a usable WSL2 environment exists on this Windows host: `wsl.exe`
/// present AND at least one distro actually installed. The bare executable
/// ships with the Windows optional feature even when no distro was ever set
/// up, so its presence alone must never unlock Linux-target fallbacks (that
/// would offer a 1-click install that can only fail).
pub fn wsl_available() -> bool {
    cfg!(target_os = "windows")
        && resolve_capability("wsl", &["wsl.exe"])
            .as_deref()
            .is_some_and(wsl_has_distro)
}

/// Probe `wsl.exe -l -q` for at least one installed distro. The listing is
/// UTF-16LE, so decode both encodings and look for any non-empty line; a
/// missing/failed probe or an empty list means "no distro".
fn wsl_has_distro(wsl: &std::path::Path) -> bool {
    let Ok(out) = std::process::Command::new(wsl).args(["-l", "-q"]).output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let utf16: Vec<u16> = out
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let text = String::from_utf16_lossy(&utf16);
    let utf8 = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .chain(utf8.lines())
        .any(|l| !l.trim().is_empty())
}

/// True when a Java runtime is available (PATH or JAVA_HOME) - the gate for
/// `.jar` game launches and Java-tagged playability.
pub fn java_available() -> bool {
    find_java().is_some()
}

/// True when AppImage FUSE mounts can work on this host: `/dev/fuse` must be
/// present (and, historically, `libfuse2` installed). Ubuntu 24.04+, current
/// Fedora/Arch releases, and most containers ship without it, so a missing
/// device node is the reliable "FUSE will fail" signal. Non-Linux hosts always
/// report `true` (AppImages are a Linux-only concern; no fallback needed).
pub fn appimage_fuse_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::path::Path::new("/dev/fuse").exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Decide the `APPIMAGE_EXTRACT_AND_RUN` launch-environment overlay for an
/// `.AppImage` executable. Pure and cross-platform testable: the caller passes
/// in the host fact ([`appimage_fuse_available`]). When FUSE is unavailable,
/// AppImages cannot self-mount; setting `APPIMAGE_EXTRACT_AND_RUN=1` makes the
/// AppImage runtime extract its payload to a temp dir and run from there, so
/// games launch out of the box with zero manual `libfuse2` setup. Returns
/// `None` for non-AppImage executables or when FUSE works normally.
pub fn appimage_extract_and_run_env(
    exec_path: &Path,
    fuse_available: bool,
) -> Option<BTreeMap<String, String>> {
    if !exec_path
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".appimage")
    {
        return None;
    }
    if fuse_available {
        return None;
    }
    let mut env = BTreeMap::new();
    env.insert("APPIMAGE_EXTRACT_AND_RUN".to_owned(), "1".to_owned());
    Some(env)
}
