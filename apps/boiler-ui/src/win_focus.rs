//! Guaranteed Windows foreground activation for launched games.
//!
//! Extracted from `platform.rs` to keep both modules focused: a short-lived
//! watcher thread grabs a game's first visible top-level window and restores,
//! raises, and focuses it via user32.dll loaded dynamically through kernel32 —
//! zero new Cargo dependencies.

/// Force a launched game's first visible top-level window to the foreground as
/// soon as it appears: polls every 80ms for up to ~2.4s (30 iterations), then
/// restores/raises/focuses the window and exits the watcher immediately.
pub(crate) fn bring_pid_to_foreground(pid: u32) {
    #[cfg(target_os = "windows")]
    std::thread::spawn(move || unsafe {
        use std::ffi::{c_int, c_void};

        type BoolFn = Option<unsafe extern "system" fn(*mut c_void) -> i32>;
        type PidFn = Option<unsafe extern "system" fn(*mut c_void, *mut u32) -> u32>;
        type EnumProc = unsafe extern "system" fn(*mut c_void, isize) -> i32;
        // BOOL EnumWindows(WNDENUMPROC lpEnumFunc, LPARAM lParam)
        type EnumFn = Option<unsafe extern "system" fn(EnumProc, isize) -> i32>;
        type ShowFn = Option<unsafe extern "system" fn(*mut c_void, c_int) -> i32>;

        // State handed to the EnumWindows callback through `lparam`.
        struct ProbeCtx {
            pid: u32,
            window_pid: PidFn,
            is_visible: BoolFn,
            found: *mut c_void,
        }

        // Signatures mirror platform.rs's XInput loader extern block (identical
        // declarations are required to avoid clashing_extern_declarations).
        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
            fn GetProcAddress(
                module: *mut c_void,
                proc_name: *const u8,
            ) -> Option<unsafe extern "system" fn()>;
        }

        // EnumWindows callback: stop at the first visible window owned by `pid`.
        unsafe extern "system" fn probe(hwnd: *mut c_void, lparam: isize) -> i32 {
            let ctx = &mut *(lparam as *mut ProbeCtx);
            let mut owner = 0u32;
            if let Some(f) = ctx.window_pid {
                f(hwnd, &mut owner);
            }
            let visible = ctx.is_visible.map(|f| f(hwnd)).unwrap_or(0);
            if owner == ctx.pid && visible != 0 {
                ctx.found = hwnd;
                return 0; // false → stop enumerating
            }
            1
        }

        let wide: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        let user32 = LoadLibraryW(wide.as_ptr());
        if user32.is_null() {
            return;
        }
        // Resolve the Win32 entry points by name (no link-time deps). SAFETY: each
        // address comes from GetProcAddress on a live user32 module; 0 transmutes
        // to `None`, so unresolved entries are never called.
        let get_proc = |name: &str| -> usize {
            GetProcAddress(user32, name.as_ptr())
                .map(|f| f as usize)
                .unwrap_or(0)
        };
        let enum_windows: EnumFn = std::mem::transmute(get_proc("EnumWindows"));
        let Some(enum_windows) = enum_windows else {
            return; // user32 always exports it; belt & braces
        };
        let window_pid: PidFn = std::mem::transmute(get_proc("GetWindowThreadProcessId"));
        let is_visible: BoolFn = std::mem::transmute(get_proc("IsWindowVisible"));
        let show_window: ShowFn = std::mem::transmute(get_proc("ShowWindow"));
        let bring_to_top: BoolFn = std::mem::transmute(get_proc("BringWindowToTop"));
        let set_foreground: BoolFn = std::mem::transmute(get_proc("SetForegroundWindow"));

        // Poll until the game creates its first visible window (~2.4s budget).
        for i in 0..30 {
            if i > 0 {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            let mut ctx = ProbeCtx {
                pid,
                window_pid,
                is_visible,
                found: std::ptr::null_mut(),
            };
            enum_windows(probe, &mut ctx as *mut ProbeCtx as isize);
            if !ctx.found.is_null() {
                // SW_RESTORE (9) un-minimizes, then raise + take foreground focus.
                if let Some(f) = show_window {
                    f(ctx.found, 9);
                }
                if let Some(f) = bring_to_top {
                    f(ctx.found);
                }
                if let Some(f) = set_foreground {
                    f(ctx.found);
                }
                return; // window activated — the watcher's job is done
            }
        }
    });
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
    }
}
