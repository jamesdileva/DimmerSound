//! DimmerSound — portable Windows sub-zero dimmer + 200% volume booster.
//!
//! Sprint 1: Tier 1 GPU-gamma dimmer on global hotkeys, with panic reset and
//! clean-exit gamma restoration. See `docs/sprint-roadmap.md`.
//!
//! No `#![windows_subsystem = "windows"]` yet: the console stays visible so
//! hotkey/gamma results are observable during manual testing. The switch to
//! subsystem=windows lands with the tray icon in Sprint 7.

mod audio;
mod dimmer;

use dimmer::{GammaDimmer, BRIGHTNESS_STEP_PCT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_DOWN, VK_HOME, VK_Q,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, MSG, WM_HOTKEY,
};

// Hotkey IDs. Sprint 2 adds volume IDs (10/11 reserved there); keep blocks
// separated so IDs stay stable in logs.
const HK_BRIGHT_UP: i32 = 1;
const HK_BRIGHT_DOWN: i32 = 2;
const HK_PANIC_RESET: i32 = 3;
const HK_EXIT: i32 = 4;

fn print_help() {
    println!("DimmerSound {} (Sprint 1)", env!("CARGO_PKG_VERSION"));
    println!("Sub-zero dimming (15%-100%) via GPU gamma ramp. Hotkeys:");
    println!(
        "  Alt+Up / Alt+Down     brightness up/down ({}% steps, floor 15%)",
        BRIGHTNESS_STEP_PCT
    );
    println!("  Ctrl+Alt+Home         panic reset: 100% brightness + 100% native volume");
    println!("  Ctrl+Alt+Q            clean exit (restores original gamma)");
    println!("See docs/sprint-roadmap.md");
}

/// Register the Sprint 1 hotkeys on this thread's message queue
/// (`None` HWND = thread hotkeys, delivered as `WM_HOTKEY` to `GetMessageW`).
/// Returns `false` if any registration failed (already taken by another app).
fn register_hotkeys() -> bool {
    // SAFETY: pure registration calls; no pointers are dereferenced. A `None`
    // window handle is the documented thread-queue form of RegisterHotKey.
    let registrations = [
        (HK_BRIGHT_UP, MOD_ALT | MOD_NOREPEAT, VK_UP),
        (HK_BRIGHT_DOWN, MOD_ALT | MOD_NOREPEAT, VK_DOWN),
        (
            HK_PANIC_RESET,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_HOME,
        ),
        (HK_EXIT, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_Q),
    ];
    let mut all_ok = true;
    for (id, modifiers, vk) in registrations {
        match unsafe { RegisterHotKey(None, id, modifiers, vk.0 as u32) } {
            Ok(()) => {}
            Err(err) => {
                all_ok = false;
                println!("warning: RegisterHotKey id={id} vk={} failed: {err}", vk.0);
            }
        }
    }
    all_ok
}

fn unregister_hotkeys() {
    // SAFETY: IDs are the ones registered above on this thread; unregistering
    // an unregistered ID simply fails harmlessly, hence `let _`.
    for id in [HK_BRIGHT_UP, HK_BRIGHT_DOWN, HK_PANIC_RESET, HK_EXIT] {
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}

fn apply_brightness(dimmer: &mut GammaDimmer, next_pct: u32) {
    let ok = dimmer.set_brightness(next_pct);
    if ok {
        println!("brightness: {}%", dimmer.current_pct());
    } else {
        println!(
            "brightness: {}% requested but gamma ramp REJECTED on all monitors, still at {}% \
             (monitors_seen={}, last_error={:?}; driver floor/HDR lock? Tier 2 overlay fallback arrives in Sprint 6)",
            next_pct,
            dimmer.current_pct(),
            dimmer.last_monitor_count(),
            dimmer.last_error()
        );
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") | Some("-V") => {
            println!("DimmerSound {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--help") | Some("-h") => {
            print_help();
            return;
        }
        _ => {}
    }

    // COM is needed for the native-volume call on the panic-reset path.
    // Every handler below runs on this thread, so one init covers all of it.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let com_initialized = com_hr.is_ok();
    if !com_initialized {
        println!(
            "warning: CoInitializeEx failed (0x{:08X}); native volume reset may be unavailable",
            com_hr.0 as u32
        );
    }

    let mut dimmer = GammaDimmer::new();
    let hotkeys_ok = register_hotkeys();
    if !hotkeys_ok {
        println!("warning: some hotkeys could not be registered (see above); continuing anyway");
    }
    println!("DimmerSound running. Alt+Up/Down = brightness, Ctrl+Alt+Home = panic reset, Ctrl+Alt+Q = clean exit.");

    let mut msg = MSG::default();
    let mut exit_requested = false;
    while !exit_requested {
        // SAFETY: `msg` is a live stack struct; `None` window means this
        // thread's message queue (where RegisterHotKey posts WM_HOTKEY).
        let have_message = unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() };
        if !have_message {
            break; // WM_QUIT
        }
        if msg.message == WM_HOTKEY {
            match msg.wParam.0 as i32 {
                HK_BRIGHT_UP => {
                    let next =
                        dimmer::step_brightness(dimmer.current_pct(), BRIGHTNESS_STEP_PCT as i32);
                    apply_brightness(&mut dimmer, next);
                }
                HK_BRIGHT_DOWN => {
                    let next = dimmer::step_brightness(
                        dimmer.current_pct(),
                        -(BRIGHTNESS_STEP_PCT as i32),
                    );
                    apply_brightness(&mut dimmer, next);
                }
                HK_PANIC_RESET => {
                    let gamma_ok = dimmer.reset_to_full();
                    let volume_ok = audio::reset_native_volume_to_full().is_ok();
                    println!(
                        "PANIC RESET: brightness 100% (gamma_ok={gamma_ok}), native volume 100% (ok={volume_ok})"
                    );
                }
                HK_EXIT => {
                    println!("exit requested (Ctrl+Alt+Q)");
                    exit_requested = true;
                }
                _ => {}
            }
        }
        // SAFETY: `msg` remains valid for the duration of both calls.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unregister_hotkeys();

    // Deterministic clean-exit order: restore gamma while COM is still up,
    // then explicit drop (Drop would also restore, this just pins the order
    // and the log line).
    let restored = dimmer.restore_originals();
    println!("gamma restored on exit: {restored}");
    drop(dimmer);

    if com_initialized {
        unsafe { CoUninitialize() };
    }
}
