//! DimmerSound — portable Windows sub-zero dimmer + 200% volume booster.
//!
//! Sprint 4: gamma dimmer + native volume + VB-Cable boost to 200%
//! (`audio_boost` worker), persistent `config.toml`, single-instance
//! mutex. See `docs/sprint-roadmap.md` and ADR-010.
//!
//! No `#![windows_subsystem = "windows"]` yet: the console stays visible so
//! hotkey/gamma/volume results are observable during manual testing. The
//! switch to subsystem=windows lands with the tray icon in Sprint 7.

mod audio;
mod audio_boost;
mod config;
mod dimmer;

use std::path::Path;
use std::sync::Arc;

use audio_boost::SharedAudioState;
use config::{Config, HotkeyBindings, RoutingMode};
use dimmer::{GammaDimmer, BRIGHTNESS_STEP_PCT};
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, MSG, WM_HOTKEY,
};

// Hotkey IDs (stable in logs). Sprint 4 adds boost-range volume handling on
// the volume IDs; no new IDs needed there.
const HK_BRIGHT_UP: i32 = 1;
const HK_BRIGHT_DOWN: i32 = 2;
const HK_VOL_UP: i32 = 3;
const HK_VOL_DOWN: i32 = 4;
const HK_PANIC_RESET: i32 = 5;
const HK_EXIT: i32 = 6;

const HOTKEY_IDS: [i32; 6] = [
    HK_BRIGHT_UP,
    HK_BRIGHT_DOWN,
    HK_VOL_UP,
    HK_VOL_DOWN,
    HK_PANIC_RESET,
    HK_EXIT,
];

/// Named mutex guarding against a second competing instance (FR-10).
/// Second launch exits immediately until the Sprint 7 tray can focus the
/// existing instance instead.
const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\DimmerSoundSingleton";

fn print_help() {
    let b = HotkeyBindings::default();
    println!("DimmerSound {} (Sprint 4)", env!("CARGO_PKG_VERSION"));
    println!(
        "Sub-zero dimming (15%-100%) + volume 0%-200% (boost via VB-Audio Cable, not bundled - see README). Hotkeys (defaults, remappable in config.toml):"
    );
    println!(
        "  {} / {}  brightness up/down ({}% steps, floor 15%)",
        b.brightness_up, b.brightness_down, BRIGHTNESS_STEP_PCT
    );
    println!(
        "  {} / {}  volume up/down ({}% steps, to 200% via VB-Cable boost)",
        b.volume_up,
        b.volume_down,
        audio::VOLUME_STEP_PCT
    );
    println!(
        "  {}         panic reset: 100% brightness + 100% native volume",
        b.panic_reset
    );
    println!(
        "  {}            clean exit (restores original gamma, saves config)",
        b.exit
    );
    println!("Config: {}", config::default_config_path().display());
    println!("See docs/sprint-roadmap.md");
}

/// Acquire the single-instance mutex. `Ok(Some(handle))` = we are the instance
/// (keep the handle alive for the process lifetime); `Ok(None)` = another
/// instance already holds it.
fn acquire_single_instance() -> windows::core::Result<Option<HANDLE>> {
    let mut wide: Vec<u16> = SINGLE_INSTANCE_MUTEX_NAME.encode_utf16().collect();
    wide.push(0);
    // SAFETY: `wide` is NUL-terminated and lives until after the call.
    // A null security-attributes pointer inherits defaults; initial owner
    // flag is false (we only need existence signalling, not thread ownership).
    let handle = unsafe { CreateMutexW(None, false, windows::core::PCWSTR(wide.as_ptr())) }?;
    // SAFETY: GetLastError reads thread-local state set by the call directly
    // above; no other Win32 call intervenes, so this still describes it.
    // CreateMutexW succeeds even when the mutex already exists and reports
    // that case solely via ERROR_ALREADY_EXISTS.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        let _ = unsafe { CloseHandle(handle) };
        Ok(None)
    } else {
        Ok(Some(handle))
    }
}

/// Register all configured hotkeys on this thread's message queue
/// (`None` HWND = thread hotkeys, delivered as `WM_HOTKEY` to `GetMessageW`).
fn register_hotkeys(bindings: &HotkeyBindings) -> bool {
    let registrations: [(i32, &config::HotkeyBinding); 6] = [
        (HK_BRIGHT_UP, &bindings.brightness_up),
        (HK_BRIGHT_DOWN, &bindings.brightness_down),
        (HK_VOL_UP, &bindings.volume_up),
        (HK_VOL_DOWN, &bindings.volume_down),
        (HK_PANIC_RESET, &bindings.panic_reset),
        (HK_EXIT, &bindings.exit),
    ];
    let mut all_ok = true;
    for (id, binding) in registrations {
        let modifiers = HOT_KEY_MODIFIERS(binding.modifiers | MOD_NOREPEAT.0);
        // SAFETY: pure registration call; no pointers are dereferenced. A
        // `None` window handle is the documented thread-queue form.
        match unsafe { RegisterHotKey(None, id, modifiers, binding.vk) } {
            Ok(()) => {}
            Err(err) => {
                all_ok = false;
                println!(
                    "warning: RegisterHotKey id={id} ({binding}) failed: {err} \
                     (already in use by another app?)"
                );
            }
        }
    }
    all_ok
}

fn unregister_hotkeys() {
    // SAFETY: IDs are the ones registered above on this thread; unregistering
    // an unregistered ID simply fails harmlessly, hence `let _`.
    for id in HOTKEY_IDS {
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}

/// Persist brightness (last applied) + volume into `config`, writing the file.
fn persist_config(path: &Path, config: &mut Config, dimmer: &GammaDimmer, volume_pct: u32) {
    config.brightness_pct = dimmer.current_pct();
    config.volume_pct = volume_pct;
    if let Err(e) = config::save_config_file(path, config) {
        println!("warning: could not save config {}: {e}", path.display());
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

/// Set native endpoint volume; returns the effective percentage (unchanged
/// on failure, so internal state tracks the endpoint, not the request).
fn apply_native_volume(current_pct: u32, next_pct: u32) -> u32 {
    let next_pct = audio::clamp_native_volume_pct(next_pct);
    match audio::set_native_endpoint_volume(audio::volume_scalar_from_pct(next_pct)) {
        Ok(()) => {
            println!("volume: {next_pct}% (native endpoint)");
            next_pct
        }
        Err(err) => {
            println!(
                "warning: setting volume {next_pct}% failed: {err} (staying at {current_pct}%)"
            );
            current_pct
        }
    }
}

/// Step the overall target: full 0–200 range with boost enabled, native
/// 0–100 range when the routing mode caps volume (ADR-010 gate).
fn step_target_volume(current_pct: u32, delta_pct: i32, boost_enabled: bool) -> u32 {
    if boost_enabled {
        audio::step_volume_pct(current_pct, delta_pct)
    } else {
        audio::step_native_volume_pct(current_pct, delta_pct)
    }
}

/// Apply a volume transition, keeping main-thread state, the worker's
/// shared target, and the endpoint consistent. ≤100% writes the endpoint
/// under the endpoint lock (serialised against the worker's pin-to-100% on
/// pipeline entry); >100% only moves the shared target (endpoint stays
/// pinned at 100% by the worker) so the transition itself never flashes
/// the endpoint. Returns the effective target percentage.
fn apply_volume_transition(state: &SharedAudioState, current_pct: u32, next_pct: u32) -> u32 {
    let next_pct = audio::clamp_volume_pct(next_pct);
    if next_pct <= audio::MAX_NATIVE_VOLUME_PCT {
        let _guard = state
            .endpoint_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.set_target_volume_pct(next_pct);
        match audio::set_native_endpoint_volume(audio::volume_scalar_from_pct(next_pct)) {
            Ok(()) => {
                println!("volume: {next_pct}% (native endpoint)");
                next_pct
            }
            Err(err) => {
                state.set_target_volume_pct(current_pct);
                println!(
                    "warning: setting volume {next_pct}% failed: {err} (staying at {current_pct}%)"
                );
                current_pct
            }
        }
    } else {
        state.set_target_volume_pct(next_pct);
        println!(
            "volume: {next_pct}% (boost x{:.2}, VB-Cable routing)",
            audio::boost_gain(next_pct)
        );
        next_pct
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

    // Single instance first: a second launch must not re-apply config,
    // fight over gamma/volume, or overwrite the config file.
    let instance_mutex: HANDLE = match acquire_single_instance() {
        Ok(Some(handle)) => handle,
        Ok(None) => {
            println!("DimmerSound is already running; exiting (single-instance mutex '{SINGLE_INSTANCE_MUTEX_NAME}').");
            return;
        }
        Err(err) => {
            println!(
                "warning: could not create single-instance mutex ({err}); continuing without it"
            );
            HANDLE::default()
        }
    };

    // COM is needed for native endpoint volume. Every handler below runs on
    // this thread, so one init covers all of it.
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let com_initialized = com_hr.is_ok();
    if !com_initialized {
        println!(
            "warning: CoInitializeEx failed (0x{:08X}); native volume control may be unavailable",
            com_hr.0 as u32
        );
    }

    let config_path = config::default_config_path();
    let (mut cfg, warnings, existed) = config::load_config_file(&config_path);
    for warning in &warnings {
        println!("config warning: {warning}");
    }
    if existed {
        println!("config: {}", config_path.display());
    } else {
        match config::save_config_file(&config_path, &cfg) {
            Ok(()) => println!("config: created default at {}", config_path.display()),
            Err(e) => {
                println!(
                    "warning: could not create config {}: {e} (continuing with defaults)",
                    config_path.display()
                )
            }
        }
    }

    let mut dimmer = GammaDimmer::new();
    // Apply persisted brightness (if the driver rejects it, current_pct
    // honestly stays at 100% and we sync config back to that).
    if cfg.brightness_pct != dimmer::MAX_BRIGHTNESS_PCT {
        apply_brightness(&mut dimmer, cfg.brightness_pct);
        cfg.brightness_pct = dimmer.current_pct();
    }
    // Routing gate (ADR-010): only vb_cable can exceed 100% in Sprint 4.
    let boost_enabled = cfg.routing_mode == RoutingMode::VbCable;
    if !boost_enabled && cfg.volume_pct > audio::MAX_NATIVE_VOLUME_PCT {
        println!(
            "warning: routing_mode={} is deferred (ADR-010); volume capped at 100% \
             (set routing_mode = \"vb_cable\" for 101-200% boost)",
            cfg.routing_mode.as_str()
        );
        cfg.volume_pct = audio::MAX_NATIVE_VOLUME_PCT;
    }

    // Shared boost state + persisted volume application. Above 100% the
    // endpoint is pinned at 100% and the worker engages the pipeline;
    // at/below 100% the native endpoint is set directly.
    let audio_state = Arc::new(SharedAudioState::new(cfg.volume_pct));
    let mut target_volume_pct = if cfg.volume_pct <= audio::MAX_NATIVE_VOLUME_PCT {
        apply_native_volume(cfg.volume_pct, cfg.volume_pct)
    } else {
        match audio::set_native_endpoint_volume(1.0) {
            Ok(()) => {
                println!(
                    "volume: {}% (boost x{:.2}, VB-Cable routing, endpoint pinned 100%)",
                    cfg.volume_pct,
                    audio::boost_gain(cfg.volume_pct)
                );
                cfg.volume_pct
            }
            Err(err) => {
                println!(
                    "warning: pinning endpoint for boost failed: {err} (falling back to 100%)"
                );
                audio::MAX_NATIVE_VOLUME_PCT
            }
        }
    };
    audio_state.set_target_volume_pct(target_volume_pct);
    cfg.volume_pct = target_volume_pct;

    let worker_handle = if boost_enabled {
        Some(audio_boost::spawn_boost_worker(
            Arc::clone(&audio_state),
            cfg.output_device.clone(),
        ))
    } else {
        None
    };

    let hotkeys_ok = register_hotkeys(&cfg.hotkeys);
    if !hotkeys_ok {
        println!("warning: some hotkeys could not be registered (see above); continuing anyway");
    }
    let b = &cfg.hotkeys;
    println!("DimmerSound running (config {}):", config_path.display());
    println!(
        "  {} / {} brightness | {} / {} volume | {} panic reset | {} exit",
        b.brightness_up, b.brightness_down, b.volume_up, b.volume_down, b.panic_reset, b.exit
    );
    println!(
        "  routing_mode={} output_device={:?} volume={}%",
        cfg.routing_mode.as_str(),
        if cfg.output_device.is_empty() {
            "auto"
        } else {
            &cfg.output_device
        },
        target_volume_pct
    );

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
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                }
                HK_BRIGHT_DOWN => {
                    let next = dimmer::step_brightness(
                        dimmer.current_pct(),
                        -(BRIGHTNESS_STEP_PCT as i32),
                    );
                    apply_brightness(&mut dimmer, next);
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                }
                HK_VOL_UP => {
                    let next = step_target_volume(
                        target_volume_pct,
                        audio::VOLUME_STEP_PCT as i32,
                        boost_enabled,
                    );
                    target_volume_pct =
                        apply_volume_transition(&audio_state, target_volume_pct, next);
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                }
                HK_VOL_DOWN => {
                    let next = step_target_volume(
                        target_volume_pct,
                        -(audio::VOLUME_STEP_PCT as i32),
                        boost_enabled,
                    );
                    target_volume_pct =
                        apply_volume_transition(&audio_state, target_volume_pct, next);
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                }
                HK_PANIC_RESET => {
                    let gamma_ok = dimmer.reset_to_full();
                    let (volume_ok, effective_pct) = {
                        let _guard = audio_state
                            .endpoint_lock
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        audio_state.set_target_volume_pct(audio::MAX_NATIVE_VOLUME_PCT);
                        match audio::reset_native_volume_to_full() {
                            Ok(()) => (true, audio::MAX_NATIVE_VOLUME_PCT),
                            Err(_) => {
                                audio_state.set_target_volume_pct(target_volume_pct);
                                (false, target_volume_pct)
                            }
                        }
                    };
                    target_volume_pct = effective_pct;
                    println!(
                        "PANIC RESET: brightness 100% (gamma_ok={gamma_ok}), native volume 100% (ok={volume_ok})"
                    );
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                }
                HK_EXIT => {
                    println!("exit requested ({})", cfg.hotkeys.exit);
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

    // Persist final state (brightness = currently applied dim level; gamma
    // itself is restored below, and re-applied from config on next launch).
    println!(
        "saving config to {} (brightness {}%, volume {}%)",
        config_path.display(),
        dimmer.current_pct(),
        target_volume_pct
    );
    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
    unregister_hotkeys();

    if let Some(handle) = worker_handle {
        println!("stopping boost worker...");
        audio_state
            .running
            .store(false, std::sync::atomic::Ordering::Release);
        let _ = handle.join();
    }

    // Deterministic clean-exit order: restore gamma while COM is still up,
    // then explicit drop (Drop would also restore, this just pins the order
    // and the log line).
    let restored = dimmer.restore_originals();
    println!("gamma restored on exit: {restored}");
    drop(dimmer);

    if !instance_mutex.is_invalid() {
        let _ = unsafe { CloseHandle(instance_mutex) };
    }
    if com_initialized {
        unsafe { CoUninitialize() };
    }
}
