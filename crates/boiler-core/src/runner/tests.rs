//! Unit tests for launch planning, overrides, and runner detection.

use std::path::{Path, PathBuf};

use crate::error::CoreError;
use crate::install::InstallRecord;

#[cfg(target_os = "linux")]
use crate::CompatMetadata;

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
    assert!(appimage_extract_and_run_env(Path::new("/games/tool/TOOL.APPIMAGE"), false).is_some());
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
