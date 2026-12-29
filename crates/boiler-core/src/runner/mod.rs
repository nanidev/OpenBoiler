//! Typed launch planning for installed games across Native, Umu, and Wine
//! runner profiles. Planning is pure (no I/O); callers run [`LaunchPlan::preflight`]
//! before spawning so missing Linux runners/drivers fail with a typed error.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::install::InstallRecord;
use crate::CompatMetadata;

mod detect;
pub use detect::*;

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

#[cfg(test)]
mod tests;
