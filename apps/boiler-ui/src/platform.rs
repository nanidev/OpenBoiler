// Platform/OS integration commands: native pickers, browser/folder launch,
// Big Picture fullscreen toggles, Windows Firewall elevation helper, and the
// native XInput gamepad poller. Extracted from `main.rs`.

use serde::Serialize;
use tauri::Manager;

/// Native OS file/folder picker (Tauri dialog plugin). Returns the chosen path
/// or `None` when the user cancels. Runs on a blocking thread so the async
/// command never stalls the main thread while the modal is open.
#[tauri::command]
pub(crate) async fn pick_path(
    app: tauri::AppHandle,
    mode: String,
    title: Option<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::{DialogExt, FilePath};

    // `Dialog` is Clone (wraps an owned AppHandle), so the blocking task can
    // own it without borrowing from `app`.
    let dialog = app.dialog().clone();

    tauri::async_runtime::spawn_blocking(move || {
        let mut builder = dialog.file();
        if let Some(t) = title {
            builder = builder.set_title(t);
        }
        let picked = if mode == "folder" {
            builder.blocking_pick_folder()
        } else {
            builder.blocking_pick_file()
        };
        Ok(match picked {
            Some(FilePath::Path(p)) => Some(p.to_string_lossy().into_owned()),
            _ => None,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Open a URL in the user's default system browser (Homepage / Source code
/// links). Strictly validates the scheme: only `https://` is accepted, so a
/// compromised or malicious catalog can never smuggle `file:`/`javascript:`/
/// arbitrary executables through this command. Lightweight OS launch via
/// std::process — no extra dependencies.
#[tauri::command]
pub(crate) fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") || url.len() <= "https://".len() {
        return Err(format!("refusing to open non-HTTPS URL: {url}"));
    }
    // Reject control characters/whitespace that could break argument parsing.
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".into());
    }
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", &url])
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(&url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(&url).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("browser launcher exited with {s}")),
        Err(e) => Err(format!("failed to launch browser: {e}")),
    }
}

/// Reveal an installed game's folder in the system file manager. The path is
/// resolved server-side from the sanitized game id (never a raw UI-supplied
/// path), so this can only ever open a directory under the games root.
#[tauri::command]
pub(crate) fn open_install_folder(game_id: String) -> Result<(), String> {
    let safe_id = boiler_core::install::sanitize_component(&game_id).map_err(|e| e.to_string())?;
    let dir = crate::effective_games_root().join(&safe_id);
    if !dir.is_dir() {
        return Err(format!("'{safe_id}' is not installed"));
    }
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("explorer").arg(&dir).status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(&dir).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(&dir).status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("file manager exited with {s}")),
        Err(e) => Err(format!("failed to launch file manager: {e}")),
    }
}

/// Host OS identifier (`std::env::consts::OS`), so the frontend can gate
/// Windows-only affordances without guessing from the user agent.
#[tauri::command]
pub(crate) fn host_platform() -> &'static str {
    std::env::consts::OS
}

/// Toggle native window fullscreen for Big Picture / couch mode. Used by the
/// UI's gamepad toggle button (and mirrored by the `--big-picture` launch
/// flag, which boots handhelds/HTPCs straight into fullscreen). The CSS
/// `.big-picture` layout class is applied separately by the frontend.
#[tauri::command]
pub(crate) fn set_big_picture(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_owned())?;
    window
        .set_fullscreen(enabled)
        .map_err(|e| format!("fullscreen toggle failed: {e}"))
}

/// Whether native fullscreen (Big Picture) is currently active. The frontend
/// uses this at startup to sync its `.big-picture` layout with a launch that
/// passed `--big-picture` on the command line.
#[tauri::command]
pub(crate) fn big_picture_active(app: tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|w| w.is_fullscreen().ok())
        .unwrap_or(false)
}

/// Exit the application from the Big Picture Quick Overlay ("Quit OpenBoiler").
#[tauri::command]
pub(crate) fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

/// Bring the main window to the foreground (couch Select+Start quick-return).
#[tauri::command]
pub(crate) fn focus_main_window(app: tauri::AppHandle) -> Result<(), String> {
    match app.get_webview_window("main") {
        Some(w) => {
            // Summoned mid-game while stuck in Big Picture fullscreen (the game
            // launch minimized/exited fullscreen): exit fullscreen first so the
            // couch modal is never trapped behind a fullscreen surface.
            if w.is_fullscreen().unwrap_or(false) {
                let _ = w.set_fullscreen(false);
            }
            let _ = w.unminimize();
            let _ = w.set_focus();
            Ok(())
        }
        None => Err("no main window".to_owned()),
    }
}

/// Step aside for a launched game: exit Big Picture fullscreen (if active) and
/// minimize the launcher so OpenBoiler never blocks or covers the game window.
/// Returns whether the window WAS fullscreen, so [`restore_window_after_game`]
/// can put it back exactly as the user left it when the game exits.
pub(crate) fn yield_window_for_game(app: &tauri::AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    let was_fullscreen = window.is_fullscreen().unwrap_or(false);
    if was_fullscreen {
        let _ = window.set_fullscreen(false);
    }
    let _ = window.minimize();
    was_fullscreen
}

/// Restore the launcher after a game exits: unminimize, re-enter fullscreen when
/// Big Picture Mode was active before launch, and take foreground focus back.
pub(crate) fn restore_window_after_game(app: &tauri::AppHandle, restore_fullscreen: bool) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        if restore_fullscreen {
            let _ = window.set_fullscreen(true);
        }
        let _ = window.set_focus();
    }
}

// Guaranteed foreground activation for launched games lives in `win_focus` (extracted to keep this module focused); re-exported here so call sites stay `platform::bring_pid_to_foreground`.
pub(crate) use crate::win_focus::bring_pid_to_foreground;

/// Escape a value for embedding inside a PowerShell single-quoted string
/// (only `'` needs doubling). Used to build injection-proof netsh arguments.
#[cfg(target_os = "windows")]
fn ps_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Request a Windows Firewall inbound-allow rule for an installed game's
/// verified executable via an elevated (UAC) PowerShell `netsh advfirewall`
/// call. The executable path is resolved strictly from the install record
/// inside the managed games root — arbitrary frontend-supplied paths are never
/// accepted, and traversal or symlink escapes are rejected.
#[cfg(target_os = "windows")]
#[tauri::command]
pub(crate) fn allow_game_firewall(game_id: String) -> Result<String, String> {
    use std::process::Command;

    let root = crate::effective_games_root();
    let safe_id = boiler_core::install::sanitize_component(&game_id).map_err(|e| e.to_string())?;
    let record = boiler_core::install::read_install_record(&root, &safe_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("game '{safe_id}' is not installed"))?;

    // Resolve the executable strictly inside the managed game directory.
    let game_dir = root.join(&safe_id);
    let canon_dir = game_dir
        .canonicalize()
        .map_err(|_| format!("game directory missing for '{safe_id}'"))?;
    let exec_path = game_dir.join(&record.exec);
    let canon_exec = exec_path.canonicalize().map_err(|_| {
        format!(
            "executable '{}' is missing — repair the install before allowing firewall access",
            record.exec
        )
    })?;
    if !canon_exec.is_file() || !canon_exec.starts_with(&canon_dir) {
        return Err(
            "refusing to allow firewall access for a path outside the managed game directory"
                .to_owned(),
        );
    }

    // Rule name and program path are embedded as PowerShell single-quoted
    // strings (only `'` doubled), so no user/record-controlled character can
    // break out into additional commands. The inner script writes a marker on
    // success; the outer elevated shell waits for it, then we inspect the
    // marker to distinguish "rule added" from "UAC canceled".
    let rule_name = format!("OpenBoiler - {}", record.game_id);
    let inner = format!(
		"$ErrorActionPreference='Stop'; netsh advfirewall firewall add rule name={} dir=in action=allow program={} enable=yes profile=private,public; Set-Content -LiteralPath (Join-Path $env:TEMP 'openboiler-fw-marker.txt') 'ok'",
		ps_single_quote(&rule_name),
		ps_single_quote(&canon_exec.to_string_lossy())
	);
    let marker = std::env::temp_dir().join("openboiler-fw-marker.txt");
    let _ = std::fs::remove_file(&marker);

    // Outer shell: raise UAC via Start-Process -Verb RunAs and wait for the
    // elevated child. The inner script is passed as a base64 (-EncodedCommand)
    // argument so no quoting can survive into the elevated process. A canceled
    // UAC prompt (or one blocked by group policy) surfaces as a Win32Exception
    // with ERROR_CANCELLED (1223); catching it here keeps the raw PowerShell
    // exception trace away from the user and maps to a clean status instead.
    let encoded = encode_powershell_base64(&inner);
    let outer = format!(
		"$ErrorActionPreference='Stop'; try {{ Start-Process -FilePath 'powershell.exe' -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand',{}) -Verb RunAs -Wait }} catch [System.ComponentModel.Win32Exception] {{ exit 1223 }} catch {{ exit 1 }}",
		ps_single_quote(&encoded)
	);

    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
        .status()
        .map_err(|e| format!("failed to launch the Windows UAC elevation prompt: {e}"))?;

    // ERROR_CANCELLED (1223): the user declined the UAC prompt or policy
    // blocked elevation. Report it plainly instead of a raw exception trace.
    if status.code() == Some(1223) {
        return Err("The UAC prompt was canceled, so no firewall rule was added. You can retry any time — single-player and joining online servers work without this rule; only hosting requires inbound access.".to_owned());
    }

    // The marker only exists when netsh actually succeeded inside the
    // elevated process; a failed elevation leaves it absent.
    let added = status.success() && marker.exists();
    let _ = std::fs::remove_file(&marker);
    if added {
        Ok(format!(
            "Firewall rule '{rule_name}' added for {}",
            canon_exec.display()
        ))
    } else {
        Err("The Windows Firewall rule was not added — the UAC prompt may have been canceled, or elevation is blocked by policy.".to_owned())
    }
}

/// UTF-16LE base64 encoding expected by `powershell.exe -EncodedCommand`,
/// implemented locally so no extra dependency or helper process is needed.
#[cfg(target_os = "windows")]
fn encode_powershell_base64(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity((bytes.len() / 3 + 1) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Non-Windows stub: firewall rules are a Windows-only concept.
#[cfg(not(target_os = "windows"))]
#[tauri::command]
pub(crate) fn allow_game_firewall(_game_id: String) -> Result<String, String> {
    Err("Windows Firewall management is only available on Windows; this action is unsupported on this platform.".to_owned())
}

// ---------- native Windows gamepad input (XInput) ----------
// WebView2 frequently ignores controllers that were connected before launch and
// drops `gamepadconnected` events, so on Windows we poll XInput directly from a
// background thread at ~60 Hz. The DLL is loaded dynamically via LoadLibraryW +
// GetProcAddress — zero new Cargo dependencies. State changes (and connect /
// disconnect transitions) are emitted as `boiler://gamepad-input` Tauri events,
// which ui/gamepad.js merges with the HTML5 Gamepad API feed so Xbox pads work
// immediately even when plugged in before OpenBoiler launched.

/// XINPUT_GAMEPAD button flags — official Win32 XInput bitmasks (xinput.h).
/// Module-level so the unit test below can assert they never overlap; `BTN_BACK`
/// used to be mis-set to 0x0008 (`XINPUT_GAMEPAD_DPAD_RIGHT`), which made every
/// D-Pad Right press also emit `back: true` and toggle Big Picture Mode.
#[cfg(target_os = "windows")]
const BTN_DPAD_UP: u16 = 0x0001; // XINPUT_GAMEPAD_DPAD_UP
#[cfg(target_os = "windows")]
const BTN_DPAD_DOWN: u16 = 0x0002; // XINPUT_GAMEPAD_DPAD_DOWN
#[cfg(target_os = "windows")]
const BTN_DPAD_LEFT: u16 = 0x0004; // XINPUT_GAMEPAD_DPAD_LEFT
#[cfg(target_os = "windows")]
const BTN_DPAD_RIGHT: u16 = 0x0008; // XINPUT_GAMEPAD_DPAD_RIGHT
#[cfg(target_os = "windows")]
const BTN_START: u16 = 0x0010; // XINPUT_GAMEPAD_START
#[cfg(target_os = "windows")]
const BTN_BACK: u16 = 0x0020; // XINPUT_GAMEPAD_BACK
#[cfg(target_os = "windows")]
const BTN_LB: u16 = 0x0100; // XINPUT_GAMEPAD_LEFT_SHOULDER
#[cfg(target_os = "windows")]
const BTN_RB: u16 = 0x0200; // XINPUT_GAMEPAD_RIGHT_SHOULDER
#[cfg(target_os = "windows")]
const BTN_GUIDE: u16 = 0x0400; // surfaced by some wrappers / Game Bar mappings
#[cfg(target_os = "windows")]
const BTN_A: u16 = 0x1000; // XINPUT_GAMEPAD_A
#[cfg(target_os = "windows")]
const BTN_B: u16 = 0x2000; // XINPUT_GAMEPAD_B
#[cfg(target_os = "windows")]
const BTN_X: u16 = 0x4000; // XINPUT_GAMEPAD_X
#[cfg(target_os = "windows")]
const BTN_Y: u16 = 0x8000; // XINPUT_GAMEPAD_Y

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    /// Regression guard for the D-Pad Right / Back bitmask collision: every
    /// XInput button flag must match its official Win32 value and no two flags
    /// may share a bit — `BTN_BACK` was once set to 0x0008 (DPAD_RIGHT), so
    /// pressing D-Pad Right also fired `back: true` and toggled Big Picture.
    #[test]
    fn xinput_button_bitmasks_match_win32_and_never_overlap() {
        assert_eq!(BTN_DPAD_UP, 0x0001);
        assert_eq!(BTN_DPAD_DOWN, 0x0002);
        assert_eq!(BTN_DPAD_LEFT, 0x0004);
        assert_eq!(BTN_DPAD_RIGHT, 0x0008);
        assert_eq!(BTN_START, 0x0010);
        assert_eq!(BTN_BACK, 0x0020);
        assert_eq!(BTN_LB, 0x0100);
        assert_eq!(BTN_RB, 0x0200);
        assert_eq!(BTN_GUIDE, 0x0400);
        assert_eq!(BTN_A, 0x1000);
        assert_eq!(BTN_B, 0x2000);
        assert_eq!(BTN_X, 0x4000);
        assert_eq!(BTN_Y, 0x8000);

        // D-Pad Right must never alias Back or Start (the exact shipped bug).
        assert_eq!(BTN_DPAD_RIGHT & BTN_BACK, 0);
        assert_eq!(BTN_DPAD_RIGHT & BTN_START, 0);

        // No two distinct flags may share any bit.
        const ALL: [u16; 13] = [
            BTN_DPAD_UP,
            BTN_DPAD_DOWN,
            BTN_DPAD_LEFT,
            BTN_DPAD_RIGHT,
            BTN_START,
            BTN_BACK,
            BTN_LB,
            BTN_RB,
            BTN_GUIDE,
            BTN_A,
            BTN_B,
            BTN_X,
            BTN_Y,
        ];
        for (i, a) in ALL.iter().enumerate() {
            for b in ALL.iter().skip(i + 1) {
                assert_eq!(a & b, 0, "XInput flags {:#06x} and {:#06x} overlap", a, b);
            }
        }
    }
}

/// Serialized snapshot of one controller slot, sent to the UI on every change.
#[cfg(target_os = "windows")]
#[derive(Clone, Serialize)]
struct GamepadInputState {
    connected: bool,
    name: String,
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    a: bool,
    b: bool,
    x: bool,
    y: bool,
    lb: bool,
    rb: bool,
    lt: bool,
    rt: bool,
    back: bool,
    start: bool,
    guide: bool,
}

/// Spawn the native XInput polling thread (Windows only). A no-op elsewhere —
/// on Linux/macOS the HTML5 Gamepad API backend in gamepad.js covers every pad.
/// The main window handle lets the poller pause input while OpenBoiler is
/// unfocused (e.g. a launched game has focus).
#[cfg(target_os = "windows")]
pub(crate) fn spawn_native_gamepad_poller(
    app: tauri::AppHandle,
    window: Option<tauri::WebviewWindow>,
) {
    std::thread::spawn(move || unsafe { native_gamepad_loop(app, window) });
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn spawn_native_gamepad_poller(
    _app: tauri::AppHandle,
    _window: Option<tauri::WebviewWindow>,
) {
}

/// ~60 Hz XInput poll loop. Emits `boiler://gamepad-input` whenever any of the
/// four slots changes state (buttons, sticks past deadzone, connect/disconnect).
#[cfg(target_os = "windows")]
unsafe fn native_gamepad_loop(app: tauri::AppHandle, poll_window: Option<tauri::WebviewWindow>) {
    use std::ffi::c_void;
    use tauri::Emitter;

    type XInputGetStateFn = unsafe extern "system" fn(u32, *mut c_void) -> u32;

    // XINPUT_STATE (16 bytes): packet number, face/shoulder buttons, triggers,
    // and the two thumbsticks.
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct XInputState {
        dw_packet_number: u32,
        w_buttons: u16,
        b_left_trigger: u8,
        b_right_trigger: u8,
        s_thumb_lx: i16,
        s_thumb_ly: i16,
        s_thumb_rx: i16,
        s_thumb_ry: i16,
    }

    // XINPUT_GAMEPAD button flags live at module scope (see BTN_* above) so the
    // bitmask regression test can assert they match the official Win32 values.

    // Thumbstick deadzone matching the HTML5 backend in gamepad.js.
    const DEADZONE: i16 = (0.35 * i16::MAX as f32) as i16;

    // Analog trigger press threshold (XInput triggers are 0..=255). Past this
    // the trigger counts as pressed for the [LT / RT] Big Picture filter cycle.
    const TRIGGER_PRESSED: u8 = 30;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn GetProcAddress(
            module: *mut c_void,
            proc_name: *const u8,
        ) -> Option<unsafe extern "system" fn()>;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    // Prefer xinput1_4.dll (Windows 8+), fall back to the Vista-era xinput9_1_0.
    let mut module: *mut c_void = std::ptr::null_mut();
    for dll in ["xinput1_4.dll", "xinput9_1_0.dll"] {
        let name = wide(dll);
        module = LoadLibraryW(name.as_ptr());
        if !module.is_null() {
            break;
        }
    }
    if module.is_null() {
        return; // XInput unavailable: the HTML5 Gamepad API backend still works.
    }
    let mut get_state_proc: Option<unsafe extern "system" fn()> = None;
    for proc in ["XInputGetState", "XInputGetState@12"] {
        let name: Vec<u8> = proc.bytes().chain(std::iter::once(0)).collect();
        if let Some(f) = GetProcAddress(module, name.as_ptr()) {
            get_state_proc = Some(f);
            break;
        }
    }
    let Some(get_state_raw) = get_state_proc else {
        FreeLibrary(module);
        return;
    };
    let xinput_get_state: XInputGetStateFn = std::mem::transmute(get_state_raw);

    #[derive(Default, Clone, Copy, PartialEq)]
    struct SlotSnapshot {
        connected: bool,
        buttons: u16,
        dx: bool,
        dy: bool,
        lt: bool,
        rt: bool,
    }

    let mut prev = [SlotSnapshot::default(); 4];
    loop {
        for slot in 0..4u32 {
            let mut state = XInputState::default();
            let connected =
                xinput_get_state(slot, &mut state as *mut XInputState as *mut c_void) == 0;

            // Directional inputs: D-pad buttons plus the left stick past deadzone.
            // XInput's thumbstick Y axis is positive UP (sThumbLY > 0 = pushed up),
            // matching screen-up focus movement — the opposite sign of most HTML5
            // Gamepad API pads, so the comparisons must NOT be mirrored here.
            let (up, down, left, right) = if connected {
                (
                    state.w_buttons & BTN_DPAD_UP != 0 || state.s_thumb_ly > DEADZONE,
                    state.w_buttons & BTN_DPAD_DOWN != 0 || state.s_thumb_ly < -DEADZONE,
                    state.w_buttons & BTN_DPAD_LEFT != 0 || state.s_thumb_lx < -DEADZONE,
                    state.w_buttons & BTN_DPAD_RIGHT != 0 || state.s_thumb_lx > DEADZONE,
                )
            } else {
                (false, false, false, false)
            };

            // Pause controller input while a launched game is running or the
            // OpenBoiler window is unfocused: playing a game with the same pad
            // must never send ghost D-Pad/A clicks to OpenBoiler in the background.
            // The snapshot still tracks live state so inputs held across the
            // pause do not re-fire as fresh edges when focus returns.
            let paused =
                crate::game_commands::GAME_RUNNING.load(std::sync::atomic::Ordering::Relaxed) > 0
                    || poll_window
                        .as_ref()
                        .map(|w| !w.is_focused().unwrap_or(true))
                        .unwrap_or(false);
            // Analog triggers past the press threshold ([LT / RT] filter cycle).
            let (lt, rt) = if connected {
                (
                    state.b_left_trigger >= TRIGGER_PRESSED,
                    state.b_right_trigger >= TRIGGER_PRESSED,
                )
            } else {
                (false, false)
            };

            if paused {
                // Couch Select + Start quick-return chord: fires on the rising
                // edge of Back+Start held together EVEN WHILE input is paused
                // (a game is running or the window is unfocused), so the couch
                // player can always summon OpenBoiler back to the foreground.
                let both_now =
                    connected && state.w_buttons & (BTN_BACK | BTN_START) == (BTN_BACK | BTN_START);
                let prev_snap = prev[slot as usize];
                let both_before =
                    prev_snap.buttons & (BTN_BACK | BTN_START) == (BTN_BACK | BTN_START);
                if both_now && !both_before {
                    let _ = app.emit("boiler://couch-chord", serde_json::json!({ "slot": slot }));
                }
                prev[slot as usize] = SlotSnapshot {
                    connected,
                    buttons: if connected { state.w_buttons } else { 0 },
                    dx: left || right,
                    dy: up || down,
                    lt,
                    rt,
                };
                continue;
            }

            let snap = SlotSnapshot {
                connected,
                buttons: if connected { state.w_buttons } else { 0 },
                dx: left || right,
                dy: up || down,
                lt,
                rt,
            };
            if snap == prev[slot as usize] {
                continue; // no change in this slot: stay quiet until something moves.
            }
            prev[slot as usize] = snap;

            let payload = GamepadInputState {
                connected,
                name: format!("Xbox Controller ({})", slot + 1),
                up,
                down,
                left,
                right,
                a: connected && state.w_buttons & BTN_A != 0,
                b: connected && state.w_buttons & BTN_B != 0,
                x: connected && state.w_buttons & BTN_X != 0,
                y: connected && state.w_buttons & BTN_Y != 0,
                lb: connected && state.w_buttons & BTN_LB != 0,
                rb: connected && state.w_buttons & BTN_RB != 0,
                lt,
                rt,
                back: connected && state.w_buttons & BTN_BACK != 0,
                start: connected && state.w_buttons & BTN_START != 0,
                guide: connected && state.w_buttons & BTN_GUIDE != 0,
            };
            let _ = app.emit("boiler://gamepad-input", &payload);
        }
        std::thread::sleep(std::time::Duration::from_millis(16)); // ~60 Hz
    }
}
