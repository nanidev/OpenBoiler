//! Typed launch planning for installed games across Native, Umu, and Wine
//! runner profiles. Planning is pure (no I/O); callers run [`LaunchPlan::preflight`]
//! before spawning so missing Linux runners/drivers fail with a typed error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::install::InstallRecord;
use crate::CompatMetadata;

/// How an installed game should be launched on the current host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunnerProfile {
    /// Spawn the recorded executable directly (Windows/macOS, or Linux native builds).
    Native,
    /// Launch through umu-launcher (`umu-run`) with an isolated Wine prefix.
    Umu,
    /// Launch through plain `wine` with an isolated Wine prefix.
    Wine,
}

impl std::fmt::Display for RunnerProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            RunnerProfile::Native => "native",
            RunnerProfile::Umu => "umu",
            RunnerProfile::Wine => "wine",
        };
        write!(f, "{name}")
    }
}

/// Per-game launch overrides persisted by the user (library view / CLI).
/// All fields optional; `None`/empty means "use the planned default".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunnerOverrides {
    /// Force a specific runner profile instead of auto-selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<RunnerProfile>,
    /// PROTONPATH override (Proton/GE-Proton build directory).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protonpath: Option<String>,
    /// Extra arguments appended to the planned launch args.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// Extra environment variables merged into (and overriding) the plan env.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Wrap the launch in gamescope (Linux only).
    #[serde(default)]
    pub gamescope: bool,
    /// Enable MangoHud overlay via `MANGOHUD=1`.
    #[serde(default)]
    pub mangohud: bool,
    /// Force native Wayland for the game process (`SDL_VIDEODRIVER=wayland`).
    #[serde(default)]
    pub wayland: bool,
    /// Enable HDR-friendly env hints (gamescope `--hdr-enabled`, DXVK_HDR).
    #[serde(default)]
    pub hdr: bool,
}

/// A fully resolved launch command: program, arguments, and environment.
/// Serializable so the CLI/UI can render `launch --dry-run` plans as JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchPlan {
    pub profile: RunnerProfile,
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Isolated Wine prefix directory (Umu/Wine profiles only).
    pub wine_prefix: Option<PathBuf>,
    /// Working directory for the spawned process. Defaults to the resolved
    /// executable's parent directory so nested archive layouts (e.g.
    /// `SuperTuxKart-1.4-win/stk-code/build-x86_64/bin/supertuxkart.exe`
    /// resolving `../../../data` relative to `bin/`) find their data files;
    /// falls back to the game install root when no parent can be derived.
    /// Optional for backward compatibility with plans serialized before this
    /// field existed.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    /// Name of an external program this plan depends on that must resolve on
    /// PATH (or as a file) at pre-flight time - e.g. `"java"` for `.jar` game
    /// launches. `None` means the planned program is self-contained. Optional
    /// and additive: plans serialized before this field existed still parse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_program: Option<String>,
}

impl LaunchPlan {
    /// Linux runner/driver pre-flight check. Native plans are always ready;
    /// Umu and Wine plans require their launcher binary to be resolvable on
    /// PATH, and any PROTONPATH override must point at an existing directory.
    pub fn preflight(&self) -> Result<()> {
        match self.profile {
            RunnerProfile::Native => {
                // Native plans are normally ready, except Java-backed `.jar`
                // launches which depend on an external `java` runtime.
                if let Some(prog) = &self.runner_program {
                    let resolved =
                        find_on_path(prog).is_some() || Path::new(&self.program).is_file();
                    if !resolved {
                        return Err(CoreError::RunnerMissing {
                            profile: self.profile.to_string(),
                            program: prog.clone(),
                        });
                    }
                }
                Ok(())
            }
            RunnerProfile::Umu | RunnerProfile::Wine => {
                if find_on_path(&self.program).is_none() {
                    return Err(CoreError::RunnerMissing {
                        profile: self.profile.to_string(),
                        program: self.program.clone(),
                    });
                }
                if let Some(proton) = self.env.get("PROTONPATH") {
                    validate_proton_path(proton)?;
                }
                Ok(())
            }
        }
    }

    /// Create the isolated Wine prefix directory if this plan uses one.
    pub fn ensure_prefix(&self) -> Result<()> {
        if let Some(prefix) = &self.wine_prefix {
            std::fs::create_dir_all(prefix)?;
        }
        Ok(())
    }

    /// Apply the planned environment to a `std::process::Command`.
    pub fn apply_to_command<'a>(
        &self,
        cmd: &'a mut std::process::Command,
    ) -> &'a mut std::process::Command {
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        cmd
    }
}

/// Directory name (under the games root) holding isolated per-game Wine prefixes.
pub const PREFIXES_DIR: &str = ".prefixes";

/// Pick a runner profile for `record` on the current host.
///
/// - Windows/macOS hosts always use [`RunnerProfile::Native`].
/// - On Linux, a manifest-declared `umu_game_id` selects [`RunnerProfile::Umu`];
///   otherwise Wine builds (any recorded DXVK/VKD3D requirement) fall back to
///   [`RunnerProfile::Wine`], and native Linux binaries launch directly.
pub fn select_profile(record: &InstallRecord, compat: Option<&CompatMetadata>) -> RunnerProfile {
    if !cfg!(target_os = "linux") {
        return RunnerProfile::Native;
    }
    let umu_id = compat.and_then(|c| c.umu_game_id.as_deref()).unwrap_or("");
    if !umu_id.is_empty() {
        return RunnerProfile::Umu;
    }
    let needs_wine = record.target.starts_with("windows")
        || compat
            .map(|c| c.dxvk == Some(true) || c.vkd3d == Some(true))
            .unwrap_or(false);
    if needs_wine {
        RunnerProfile::Wine
    } else {
        RunnerProfile::Native
    }
}

/// Build a launch plan for an installed game. Pure: performs no I/O and does
/// not require the runner binaries to exist (see [`LaunchPlan::preflight`]).
pub fn plan_launch(
    games_root: &Path,
    record: &InstallRecord,
    compat: Option<&CompatMetadata>,
) -> LaunchPlan {
    plan_launch_with_overrides(games_root, record, compat, &RunnerOverrides::default())
}

/// Build a launch plan honoring user overrides (profile force, PROTONPATH,
/// extra args/env, gamescope/MangoHud/Wayland/HDR hints). Pure: no I/O.
pub fn plan_launch_with_overrides(
    games_root: &Path,
    record: &InstallRecord,
    compat: Option<&CompatMetadata>,
    overrides: &RunnerOverrides,
) -> LaunchPlan {
    let profile = overrides
        .profile
        .unwrap_or_else(|| select_profile(record, compat));
    let exec_path = games_root.join(&record.game_id).join(&record.exec);

    match profile {
        RunnerProfile::Native => {
            let mut env = BTreeMap::new();
            let mut args = record.args.clone();
            apply_overrides(&mut env, &mut args, overrides, gamescope_args(overrides));
            // Linux AppImage FUSE resilience: when `/dev/fuse` is unavailable
            // (Ubuntu 24.04+ without libfuse2, containers, minimal installs),
            // force the runtime's built-in extract-and-run fallback so
            // `.AppImage` games launch out of the box. An explicit user/env
            // value for APPIMAGE_EXTRACT_AND_RUN always wins.
            if let Some(appimage_env) =
                appimage_extract_and_run_env(&exec_path, appimage_fuse_available())
            {
                for (key, value) in appimage_env {
                    env.entry(key).or_insert(value);
                }
            }
            // `.jar` artifacts launch through the Java runtime: `java -jar ...`.
            // The resolved interpreter (PATH or JAVA_HOME) becomes the program;
            // when no JDK/JRE is installed we still plan `java` so pre-flight
            // reports a typed RunnerMissing error instead of a spawn failure.
            let is_jar = record.exec.to_ascii_lowercase().ends_with(".jar");
            if is_jar {
                let java = find_java();
                let program = java
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "java".to_owned());
                args.splice(
                    0..0,
                    ["-jar".to_owned(), exec_path.to_string_lossy().into_owned()],
                );
                return LaunchPlan {
                    profile,
                    program,
                    args,
                    env,
                    wine_prefix: None,
                    cwd: exec_path.parent().map(Path::to_path_buf),
                    runner_program: Some("java".to_owned()),
                };
            }
            LaunchPlan {
                profile,
                program: exec_path.to_string_lossy().into_owned(),
                args,
                env,
                wine_prefix: None,
                // Run from the executable's own directory so relative data
                // lookups (e.g. SuperTuxKart's `../../../data`) resolve;
                // fall back to the game install root when there is no parent.
                cwd: exec_path.parent().map(Path::to_path_buf),
                runner_program: None,
            }
        }
        RunnerProfile::Umu => {
            let umu_id = compat
                .and_then(|c| c.umu_game_id.as_deref())
                .unwrap_or_default()
                .to_owned();
            let mut env = BTreeMap::new();
            env.insert("GAMEID".to_owned(), umu_id);
            if let Some(proton) = compat.and_then(|c| c.proton_pref.as_deref()) {
                env.insert("PROTONPATH".to_owned(), proton.to_owned());
            }
            let mut args = vec![record.exec.clone()];
            args.extend(record.args.iter().cloned());
            apply_overrides(&mut env, &mut args, overrides, gamescope_args(overrides));
            LaunchPlan {
                profile,
                program: "umu-run".to_owned(),
                args,
                env,
                wine_prefix: Some(isolated_prefix(games_root, &record.game_id)),
                cwd: Some(games_root.join(&record.game_id)),
                runner_program: None,
            }
        }
        RunnerProfile::Wine => {
            let mut env = BTreeMap::new();
            if let Some(proton) = compat.and_then(|c| c.proton_pref.as_deref()) {
                env.insert("PROTONPATH".to_owned(), proton.to_owned());
            }
            let mut args = vec![record.exec.clone()];
            args.extend(record.args.iter().cloned());
            apply_overrides(&mut env, &mut args, overrides, gamescope_args(overrides));
            LaunchPlan {
                profile,
                program: "wine".to_owned(),
                args,
                env,
                wine_prefix: Some(isolated_prefix(games_root, &record.game_id)),
                cwd: Some(games_root.join(&record.game_id)),
                runner_program: None,
            }
        }
    }
}

/// Merge override env/args into a plan and apply MangoHud/Wayland/HDR hints.
fn apply_overrides(
    env: &mut BTreeMap<String, String>,
    args: &mut Vec<String>,
    overrides: &RunnerOverrides,
    gamescope_wrap: Option<Vec<String>>,
) {
    if let Some(protonpath) = overrides
        .protonpath
        .as_deref()
        .filter(|p| !p.trim().is_empty())
    {
        env.insert("PROTONPATH".to_owned(), protonpath.to_owned());
    }
    for (k, v) in &overrides.env {
        env.insert(k.clone(), v.clone());
    }
    if overrides.mangohud {
        env.entry("MANGOHUD".to_owned())
            .or_insert_with(|| "1".to_owned());
    }
    if overrides.wayland {
        env.entry("SDL_VIDEODRIVER".to_owned())
            .or_insert_with(|| "wayland".to_owned());
    }
    if overrides.hdr {
        env.entry("DXVK_HDR".to_owned())
            .or_insert_with(|| "1".to_owned());
    }

    // Gamescope wraps the whole launch: prepend its flags + program so the
    // planned command becomes `gamescope <flags> umu-run|wine ...`.
    if let Some(wrap) = gamescope_wrap {
        args.splice(0..0, wrap);
    }

    args.extend(overrides.extra_args.iter().cloned());
}

/// Environment variable SDL reads for per-game controller mappings (the same
/// mechanism Steam Input uses to expose a gamepad layout to a game).
pub const SDL_GAMECONTROLLERCONFIG_ENV: &str = "SDL_GAMECONTROLLERCONFIG";

/// Build the `SDL_GAMECONTROLLERCONFIG` env injection for one game's launch
/// plan from the Library Configure drawer's "Enable Steam/SDL Controller
/// Mapping" toggle. Pure: no I/O.
///
/// - `None` / empty mapping → no injection (the game keeps SDL's built-in
///   default mappings, which already cover most controllers).
/// - A non-empty mapping string is passed through verbatim so users can paste
///   any SDL_GameControllerDB line; it overrides whatever the generic
///   `overrides.env` map declared for this key.
pub fn sdl_controller_mapping_env(mapping: Option<&str>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if let Some(m) = mapping.map(str::trim).filter(|m| !m.is_empty()) {
        env.insert(SDL_GAMECONTROLLERCONFIG_ENV.to_owned(), m.to_owned());
    }
    env
}

/// Permit a freshly spawned child process to take foreground focus immediately.
///
/// Windows only allows one window at a time to call `SetForegroundWindow`; when
/// OpenBoiler spawns a game the OS keeps the launcher in front unless it first
/// grants the child permission via `AllowSetForegroundWindow`. Without this the
/// game window can sit behind (or refuse to activate over) the launcher. The
/// DLL is loaded dynamically (`LoadLibraryW` / `GetProcAddress` / `FreeLibrary`)
/// so no external crates are needed. Best effort: failures are silently ignored
/// because the game can still be brought forward by clicking it. No-op on other
/// platforms (the window manager grants focus to newly mapped windows there).
#[cfg(windows)]
pub fn allow_child_foreground(pid: u32) {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(
            module: *mut c_void,
            proc_name: *const u8,
        ) -> Option<unsafe extern "system" fn()>;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    type AllowSetForegroundWindowFn = unsafe extern "system" fn(u32) -> i32;

    let lib: Vec<u16> = "user32.dll"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let module = unsafe { LoadLibraryW(lib.as_ptr()) };
    if module.is_null() {
        return;
    }
    let proc_name: Vec<u8> = b"AllowSetForegroundWindow\0".to_vec();
    let Some(raw) = (unsafe { GetProcAddress(module, proc_name.as_ptr()) }) else {
        unsafe { FreeLibrary(module) };
        return;
    };
    let allow_set_foreground: AllowSetForegroundWindowFn = unsafe { std::mem::transmute(raw) };
    unsafe { allow_set_foreground(pid) };
    unsafe { FreeLibrary(module) };
}

/// Non-Windows hosts: window managers grant focus to newly mapped windows, so
/// there is nothing to unlock. Intentional no-op.
#[cfg(not(windows))]
pub fn allow_child_foreground(_pid: u32) {}

/// Build the gamescope wrapper prefix (program + flags) when enabled on Linux.
fn gamescope_args(overrides: &RunnerOverrides) -> Option<Vec<String>> {
    if !cfg!(target_os = "linux") || !overrides.gamescope {
        return None;
    }
    let mut wrap = vec!["gamescope".to_owned(), "--fullscreen".to_owned()];
    if overrides.hdr {
        wrap.push("--hdr-enabled".to_owned());
    }
    Some(wrap)
}

/// Isolated per-game Wine prefix path under the games root.
pub fn isolated_prefix(games_root: &Path, game_id: &str) -> PathBuf {
    games_root.join(PREFIXES_DIR).join(game_id)
}

/// Per-game shader cache directory inside the isolated Wine prefix
/// (DXVK state cache lives here on Linux).
pub fn shader_cache_dir(games_root: &Path, game_id: &str) -> PathBuf {
    isolated_prefix(games_root, game_id)
        .join("drive_c")
        .join("users")
        .join("steam")
        .join("AppData")
        .join("D3DSCache")
}

/// Recursively copy a directory tree (skipping symlinks) into `dest`.
fn copy_tree(src: &Path, dest: &Path) -> crate::error::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            continue; // never follow links out of the prefix
        }
        let target = dest.join(entry.file_name());
        if ft.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Back up (clone) a game's isolated Wine prefix into `dest`. The destination
/// must not already exist, so backups are never silently overwritten.
pub fn backup_prefix(
    games_root: &Path,
    game_id: &str,
    dest: &Path,
) -> crate::error::Result<PathBuf> {
    let safe_id = crate::install::sanitize_component(game_id)?;
    let prefix = isolated_prefix(games_root, &safe_id);
    if !prefix.is_dir() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("no Wine prefix to back up for '{safe_id}'"),
        )));
    }
    if dest.exists() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("backup destination already exists: {}", dest.display()),
        )));
    }
    copy_tree(&prefix, dest)?;
    Ok(dest.to_path_buf())
}

/// Clear a game's shader cache (DXVK state cache inside the prefix). Returns
/// the number of bytes freed. Missing caches are a no-op returning 0.
pub fn clear_shader_cache(games_root: &Path, game_id: &str) -> crate::error::Result<u64> {
    let safe_id = crate::install::sanitize_component(game_id)?;
    let cache = shader_cache_dir(games_root, &safe_id);
    if !cache.is_dir() {
        return Ok(0);
    }
    let freed = dir_size(&cache);
    std::fs::remove_dir_all(&cache)?;
    Ok(freed)
}

/// Recursively sum file sizes under `dir` (0 when absent; symlinks skipped).
pub fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return total;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() {
            total += dir_size(&path);
        } else if let Ok(meta) = std::fs::metadata(&path) {
            total += meta.len();
        }
    }
    total
}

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
fn validate_proton_path(proton: &str) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(target: &str) -> InstallRecord {
        InstallRecord {
            game_id: "game-a".into(),
            version: "1.0.0".into(),
            source_id: "s".into(),
            target: target.into(),
            exec: "Game.exe".into(),
            args: vec!["--fullscreen".into()],
            blake3: "ab".repeat(32),
            installed_at_unix: 0,
            compat: None,
            first_launched: false,
        }
    }

    #[cfg(target_os = "linux")]
    fn compat_with_umu(id: &str) -> CompatMetadata {
        CompatMetadata {
            umu_game_id: Some(id.into()),
            ..CompatMetadata::default()
        }
    }

    #[test]
    fn native_plan_spawns_exec_directly() {
        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let plan = plan_launch(root, &rec, None);
        if cfg!(target_os = "linux") {
            assert_eq!(plan.profile, RunnerProfile::Wine);
            assert_eq!(plan.program, "wine");
            assert_eq!(plan.args, vec!["Game.exe", "--fullscreen"]);
            assert_eq!(
                plan.wine_prefix.as_deref(),
                Some(Path::new("/games/.prefixes/game-a"))
            );
        } else {
            assert_eq!(plan.profile, RunnerProfile::Native);
            let expected = root.join("game-a").join("Game.exe");
            assert_eq!(Path::new(&plan.program), expected);
            assert_eq!(plan.args, vec!["--fullscreen"]);
            assert!(plan.wine_prefix.is_none());
            assert!(plan.env.is_empty());
        }
        // Wine/Umu preflight requires the runner binary on PATH, which CI hosts
        // may not have; only Native plans must always pass preflight.
        if plan.profile == RunnerProfile::Native {
            assert!(plan.preflight().is_ok());
        }
    }

    /// Nested archive layouts (e.g. SuperTuxKart's `bin/supertuxkart.exe`
    /// resolving `../../../data`) must run with the executable's parent as
    /// working directory, not the games root or OpenBoiler's own cwd.
    #[test]
    fn native_plan_cwd_is_exec_parent_for_nested_layouts() {
        let root = Path::new("/games");
        let mut rec = record("linux-x86_64");
        rec.exec = "SuperTuxKart-1.4-win/stk-code/build-x86_64/bin/supertuxkart.exe".into();

        // Force the native profile so the assertion holds on every host OS.
        let overrides = RunnerOverrides {
            profile: Some(RunnerProfile::Native),
            ..RunnerOverrides::default()
        };
        let plan = plan_launch_with_overrides(root, &rec, None, &overrides);
        assert_eq!(plan.profile, RunnerProfile::Native);
        assert_eq!(
            plan.cwd.as_deref(),
            Some(Path::new(
                "/games/game-a/SuperTuxKart-1.4-win/stk-code/build-x86_64/bin"
            )),
            "cwd must be the executable's parent directory"
        );

        // Wine/Umu plans run from the game install root (the runner program is
        // resolved on PATH, so an exe-parent cwd would not apply).
        let wine = RunnerOverrides {
            profile: Some(RunnerProfile::Wine),
            ..RunnerOverrides::default()
        };
        let plan = plan_launch_with_overrides(root, &rec, None, &wine);
        assert_eq!(plan.cwd.as_deref(), Some(Path::new("/games/game-a")));

        // Plans serialized before `cwd` existed still deserialize (None).
        let legacy_json = serde_json::json!({
            "profile": "native",
            "program": "/games/game-a/Game.exe",
            "args": [],
            "env": {},
            "wine_prefix": null,
        });
        let back: LaunchPlan = serde_json::from_value(legacy_json).expect("legacy plan parses");
        assert!(back.cwd.is_none());
    }

    /// The pure AppImage fallback decision: `APPIMAGE_EXTRACT_AND_RUN=1` only
    /// for `.AppImage` executables when FUSE is unavailable (case-insensitive
    /// suffix; non-AppImage execs never get the overlay).
    #[test]
    fn appimage_extract_and_run_env_only_without_fuse() {
        let exec = Path::new("/games/tool/Tool.AppImage");
        let env = appimage_extract_and_run_env(exec, false).expect("fallback env when no FUSE");
        assert_eq!(
            env.get("APPIMAGE_EXTRACT_AND_RUN").map(String::as_str),
            Some("1")
        );

        // Working FUSE: normal self-mount launch, no overlay.
        assert!(appimage_extract_and_run_env(exec, true).is_none());

        // Non-AppImage executables are untouched even without FUSE.
        assert!(appimage_extract_and_run_env(Path::new("/games/tool/Tool.exe"), false).is_none());
        assert!(appimage_extract_and_run_env(Path::new("/games/tool/tool"), false).is_none());

        // Suffix matching is case-insensitive (.APPIMAGE / .AppImage).
        assert!(
            appimage_extract_and_run_env(Path::new("/games/tool/TOOL.APPIMAGE"), false).is_some()
        );
    }

    /// Plan-level wiring: a forced-Native `.AppImage` plan carries the
    /// extract-and-run overlay exactly when this host lacks `/dev/fuse`.
    #[test]
    fn native_appimage_plan_carries_extract_and_run_when_fuse_missing() {
        let root = Path::new("/games");
        let mut rec = record("linux-x86_64");
        rec.exec = "Tool.AppImage".into();
        let overrides = RunnerOverrides {
            profile: Some(RunnerProfile::Native),
            ..RunnerOverrides::default()
        };
        let plan = plan_launch_with_overrides(root, &rec, None, &overrides);
        assert_eq!(plan.profile, RunnerProfile::Native);
        if appimage_fuse_available() {
            assert!(!plan.env.contains_key("APPIMAGE_EXTRACT_AND_RUN"));
        } else {
            assert_eq!(
                plan.env.get("APPIMAGE_EXTRACT_AND_RUN").map(String::as_str),
                Some("1")
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn umu_plan_sets_gameid_and_isolated_prefix() {
        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let compat = compat_with_umu("123450");
        let plan = plan_launch(root, &rec, Some(&compat));
        assert_eq!(plan.profile, RunnerProfile::Umu);
        assert_eq!(plan.program, "umu-run");
        assert_eq!(plan.args, vec!["Game.exe", "--fullscreen"]);
        assert_eq!(plan.env.get("GAMEID").map(String::as_str), Some("123450"));
        assert_eq!(
            plan.wine_prefix.as_deref(),
            Some(Path::new("/games/.prefixes/game-a"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proton_pref_flows_into_env() {
        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let mut compat = compat_with_umu("123450");
        compat.proton_pref = Some("experimental".into());
        let plan = plan_launch(root, &rec, Some(&compat));
        assert_eq!(
            plan.env.get("PROTONPATH").map(String::as_str),
            Some("experimental")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wine_selected_for_windows_targets_without_umu() {
        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let plan = plan_launch(root, &rec, None);
        assert_eq!(plan.profile, RunnerProfile::Wine);
        assert_eq!(plan.program, "wine");

        let dxvk_only = CompatMetadata {
            dxvk: Some(true),
            ..CompatMetadata::default()
        };
        let native_rec = record("linux-x86_64");
        let plan2 = plan_launch(root, &native_rec, Some(&dxvk_only));
        assert_eq!(plan2.profile, RunnerProfile::Wine);

        let native_linux = plan_launch(root, &record("linux-x86_64"), None);
        assert_eq!(native_linux.profile, RunnerProfile::Native);
    }

    /// Serializes tests that mutate process-global env (PATH) so parallel
    /// tests in the same binary never observe each other's mutations.
    #[cfg(target_os = "linux")]
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(target_os = "linux")]
    #[test]
    fn preflight_fails_when_runner_missing_from_path() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Save, mutate, and always restore PATH so other tests are unaffected.
        let saved_path = std::env::var_os("PATH");
        std::env::set_var("PATH", "");

        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let plan = plan_launch(root, &rec, None);
        // An empty PATH guarantees the wine runner cannot be found.
        let result = plan.preflight();

        match saved_path {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }

        let err = result.expect_err("preflight should fail with empty PATH");
        match &err {
            CoreError::RunnerMissing { profile, program } => {
                assert_eq!(profile, "wine");
                assert_eq!(program, "wine");
            }
            other => panic!("expected RunnerMissing, got {other:?}"),
        }
        assert!(err.to_string().contains("wine"));
    }

    #[test]
    fn proton_path_validation_is_typed() {
        // Empty override is rejected.
        let err = validate_proton_path("   ").expect_err("empty PROTONPATH must fail");
        assert!(matches!(err, CoreError::ProtonPathInvalid(_)));

        // Non-existent directory is rejected.
        let err = validate_proton_path("Z:\\definitely\\not\\proton")
            .or_else(|_| validate_proton_path("/definitely/not/proton"))
            .expect_err("missing PROTONPATH dir must fail");
        assert!(matches!(err, CoreError::ProtonPathInvalid(_)));

        // An existing directory passes.
        let tmp = std::env::temp_dir();
        validate_proton_path(&tmp.to_string_lossy()).expect("existing dir must pass");
    }

    #[test]
    fn launch_plan_serializes_for_dry_run() {
        let root = Path::new("/games");
        let rec = record("linux-x86_64");
        let plan = plan_launch(root, &rec, None);
        let json = serde_json::to_value(&plan).expect("serialize plan");
        // A linux-x86_64 record plans Native on every host OS (select_profile
        // only routes windows-* targets through Wine/Umu on Linux hosts).
        assert_eq!(json["profile"], serde_json::json!("native"));
        assert!(json["args"].is_array());
        // Round-trips back into an equivalent plan.
        let back: LaunchPlan = serde_json::from_value(json).expect("deserialize plan");
        assert_eq!(back.program, plan.program);
        assert_eq!(back.args, plan.args);
    }

    #[test]
    fn isolated_prefix_is_per_game() {
        let root = Path::new("/games");
        assert_eq!(
            isolated_prefix(root, "a"),
            PathBuf::from("/games/.prefixes/a")
        );
        assert_ne!(isolated_prefix(root, "a"), isolated_prefix(root, "b"));
    }

    #[test]
    fn profile_serializes_lowercase_for_wire() {
        let json = serde_json::to_string(&RunnerProfile::Umu).expect("serialize");
        assert_eq!(json, "\"umu\"");
        let back: RunnerProfile = serde_json::from_str("\"wine\"").expect("deserialize");
        assert_eq!(back, RunnerProfile::Wine);
    }

    #[test]
    fn overrides_force_profile_protonpath_and_env() {
        let root = Path::new("/games");
        let rec = record("linux-x86_64"); // would plan Native by default
        let overrides = RunnerOverrides {
            profile: Some(RunnerProfile::Wine),
            protonpath: Some("/opt/proton".to_owned()),
            extra_args: vec!["--skip-intro".to_owned()],
            env: [("CUSTOM_VAR".to_owned(), "1".to_owned())].into(),
            mangohud: true,
            wayland: true,
            hdr: true,
            ..RunnerOverrides::default()
        };
        let plan = plan_launch_with_overrides(root, &rec, None, &overrides);
        assert_eq!(plan.profile, RunnerProfile::Wine);
        assert_eq!(plan.program, "wine");
        assert_eq!(
            plan.env.get("PROTONPATH").map(String::as_str),
            Some("/opt/proton")
        );
        assert_eq!(plan.env.get("CUSTOM_VAR").map(String::as_str), Some("1"));
        assert_eq!(plan.env.get("MANGOHUD").map(String::as_str), Some("1"));
        assert_eq!(
            plan.env.get("SDL_VIDEODRIVER").map(String::as_str),
            Some("wayland")
        );
        assert_eq!(plan.env.get("DXVK_HDR").map(String::as_str), Some("1"));
        assert!(plan.args.contains(&"--skip-intro".to_owned()));
    }

    #[test]
    fn sdl_controller_mapping_env_injection() {
        // Disabled / empty mapping never injects the variable.
        assert!(sdl_controller_mapping_env(None).is_empty());
        assert!(sdl_controller_mapping_env(Some("   ")).is_empty());
        // A real mapping passes through verbatim under the SDL key.
        let env = sdl_controller_mapping_env(Some("030000005e040000fd0200000000000000,Xbox,A,b1"));
        assert_eq!(
            env.get(SDL_GAMECONTROLLERCONFIG_ENV).map(String::as_str),
            Some("030000005e040000fd0200000000000000,Xbox,A,b1")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gamescope_wraps_umu_launch() {
        let root = Path::new("/games");
        let rec = record("windows-x86_64");
        let compat = CompatMetadata {
            umu_game_id: Some("123".into()),
            ..CompatMetadata::default()
        };
        let overrides = RunnerOverrides {
            gamescope: true,
            hdr: true,
            ..RunnerOverrides::default()
        };
        let plan = plan_launch_with_overrides(root, &rec, Some(&compat), &overrides);
        assert_eq!(plan.program, "umu-run");
        // gamescope prefix + flags are prepended to the runner args.
        assert_eq!(plan.args[0], "gamescope");
        assert!(plan.args.contains(&"--hdr-enabled".to_owned()));
    }

    #[test]
    fn overrides_round_trip_through_json() {
        let overrides = RunnerOverrides {
            profile: Some(RunnerProfile::Umu),
            protonpath: Some("/opt/ge-proton".to_owned()),
            extra_args: vec!["-dx12".to_owned()],
            env: [("K".to_owned(), "V".to_owned())].into(),
            gamescope: true,
            ..RunnerOverrides::default()
        };
        let json = serde_json::to_string(&overrides).expect("serialize");
        let back: RunnerOverrides = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, overrides);

        // Defaults serialize compactly (optional fields skipped).
        let default_json = serde_json::to_string(&RunnerOverrides::default()).expect("serialize");
        assert!(!default_json.contains("protonpath"));
    }

    #[test]
    fn shader_cache_dir_is_inside_prefix() {
        let root = Path::new("/games");
        let cache = shader_cache_dir(root, "game-a");
        assert!(cache.starts_with(isolated_prefix(root, "game-a")));
        assert!(cache.to_string_lossy().ends_with("D3DSCache"));
    }

    #[test]
    fn detect_runners_returns_vec_without_panicking() {
        // Detection is best-effort; the contract is only that it never fails.
        let _detected = detect_runners();
    }

    #[test]
    fn backup_prefix_clones_and_clear_shader_cache_frees_bytes() {
        let root = std::env::temp_dir().join("boiler-runner-prefix-test");
        let _ = std::fs::remove_dir_all(&root);

        // Build a fake prefix with a shader cache inside it.
        let cache = shader_cache_dir(&root, "game-a");
        std::fs::create_dir_all(&cache).expect("cache dir");
        std::fs::write(cache.join("state.cache"), vec![7u8; 1024]).expect("cache file");
        std::fs::create_dir_all(isolated_prefix(&root, "game-a").join("drive_c")).expect("prefix");

        // Backup clones the prefix without overwriting an existing dest.
        let dest = root.join("backup");
        backup_prefix(&root, "game-a", &dest).expect("backup");
        assert!(dest.join("drive_c").is_dir());
        assert!(matches!(
            backup_prefix(&root, "game-a", &dest),
            Err(CoreError::Io(_)) // AlreadyExists
        ));

        // Clearing the shader cache frees its bytes and is idempotent.
        let freed = clear_shader_cache(&root, "game-a").expect("clear");
        assert_eq!(freed, 1024);
        assert!(!cache.exists());
        assert_eq!(clear_shader_cache(&root, "game-a").expect("clear again"), 0);

        // Traversal ids are rejected.
        assert!(matches!(
            clear_shader_cache(&root, "../evil"),
            Err(CoreError::PathTraversal(_))
        ));

        let _ = std::fs::remove_dir_all(&root);
    }
}
