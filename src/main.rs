#![windows_subsystem = "windows"]
//! DimmerSound — portable Windows sub-zero dimmer + 200% volume booster.
//!
//! Sprint 7: gamma dimmer + overlay, native/boost volume (VB-Cable or
//! process-loopback routing), tray icon + OSD HUD, persistent
//! `config.toml`, single-instance mutex. Windowed subsystem since
//! Sprint 7: diagnostics go to `dimmersound.log` beside the exe via
//! `logln!` (see below). See `docs/sprint-roadmap.md` and ADR-010+.

/// Append one timestamped line to `dimmersound.log` beside the exe.
/// The windowed subsystem has no console, so this file is the diagnostic
/// channel (hotkey actions, pipeline events, errors).
pub fn log_msg(args: std::fmt::Arguments<'_>) {
    use std::io::Write;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let stamp = format!(
        "[{:02}:{:02}:{:02}]",
        (secs / 3600) % 24,
        (secs / 60) % 60,
        secs % 60
    );
    let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Rotate once per process at startup-of-logging: keep the log bounded.
    static ROTATED: std::sync::Once = std::sync::Once::new();
    ROTATED.call_once(|| {
        let path = log_file_path();
        if let Ok(meta) = std::fs::metadata(path) {
            if meta.len() > 1_000_000 {
                let old = path.with_extension("log.old");
                let _ = std::fs::remove_file(&old);
                let _ = std::fs::rename(path, &old);
            }
        }
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file_path())
    {
        let _ = writeln!(file, "{stamp} {args}");
    }
}

static LOG_PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

pub fn log_file_path() -> &'static std::path::Path {
    LOG_PATH.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("dimmersound.log")))
            .unwrap_or_else(|| std::env::temp_dir().join("dimmersound.log"))
    })
}

#[macro_export]
macro_rules! logln {
    ($($arg:tt)*) => {{
        $crate::log_msg(format_args!($($arg)*))
    }};
}

mod audio;
mod audio_boost;
mod autostart;
mod config;
mod dimmer;
mod osd;
mod overlay;
mod tray;

use std::path::Path;
use std::sync::Arc;

use audio_boost::{BoostMode, SharedAudioState};
use config::{Config, HotkeyBindings, RoutingMode};
use dimmer::{GammaDimmer, BRIGHTNESS_STEP_PCT};
use osd::{OsdKind, OsdWindow};
use tray::TrayIcon;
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

fn help_text() -> String {
    let b = HotkeyBindings::default();
    format!(
        "DimmerSound {} (Sprint 7)\n\
         Sub-zero dimming (15%-100%) + volume 0%-200% (VB-Cable or process-loopback boost; see README).\n\
         Hotkeys (defaults, remappable in config.toml):\n\
         \x20 {} / {}  brightness up/down ({}% steps, floor 15%)\n\
         \x20 {} / {}  volume up/down ({}% steps, to 200% boost)\n\
         \x20 {}         panic reset: 100% brightness + 100% native volume\n\
         \x20 {}            clean exit (restores original gamma, saves config)\n\
         Tray icon: right-click for menu, double-click for status OSD.\n\
         Config: {}\n\
         Log: {}\n\
         See README.md / docs/sprint-roadmap.md",
        env!("CARGO_PKG_VERSION"),
        b.brightness_up,
        b.brightness_down,
        BRIGHTNESS_STEP_PCT,
        b.volume_up,
        b.volume_down,
        audio::VOLUME_STEP_PCT,
        b.panic_reset,
        b.exit,
        config::default_config_path().display(),
        log_file_path().display(),
    )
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
                logln!(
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
        logln!("warning: could not save config {}: {e}", path.display());
    }
}

fn apply_brightness(dimmer: &mut GammaDimmer, next_pct: u32) {
    let ok = dimmer.set_brightness(next_pct);
    if ok {
        logln!("brightness: {}%", dimmer.current_pct());
    } else {
        logln!(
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
            logln!("volume: {next_pct}% (native endpoint)");
            next_pct
        }
        Err(err) => {
            logln!("warning: setting volume {next_pct}% failed: {err} (staying at {current_pct}%)");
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
                logln!("volume: {next_pct}% (native endpoint)");
                next_pct
            }
            Err(err) => {
                state.set_target_volume_pct(current_pct);
                logln!(
                    "warning: setting volume {next_pct}% failed: {err} (staying at {current_pct}%)"
                );
                current_pct
            }
        }
    } else {
        state.set_target_volume_pct(next_pct);
        logln!(
            "volume: {next_pct}% (boost x{:.2}, VB-Cable routing)",
            audio::boost_gain(next_pct)
        );
        next_pct
    }
}

fn refresh_tray_tip(
    tray: &Option<TrayIcon>,
    brightness_pct: u32,
    volume_pct: u32,
    routing_mode: &str,
) {
    if let Some(tray) = tray {
        tray.update_tip(&tray::format_tray_tip(
            brightness_pct,
            volume_pct,
            routing_mode,
        ));
    }
}

fn show_osd_status(osd: &Option<OsdWindow>, kind: OsdKind, pct: u32) {
    if let Some(osd) = osd {
        let label = match kind {
            OsdKind::Brightness => format!("Brightness {pct}%"),
            OsdKind::Volume => {
                if pct > 100 {
                    format!("Volume {pct}% (boost)")
                } else {
                    format!("Volume {pct}%")
                }
            }
        };
        osd.show(kind, pct, label);
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") | Some("-V") => {
            logln!("DimmerSound {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--help") | Some("-h") => {
            let text = help_text();
            logln!("{text}");
            // Windowed subsystem: show the text in a message box as well.
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: wide is NUL-terminated and lives through the call.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    None,
                    windows::core::PCWSTR(wide.as_ptr()),
                    windows::core::w!("DimmerSound"),
                    windows::Win32::UI::WindowsAndMessaging::MB_OK
                        | windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION,
                );
            }
            return;
        }
        _ => {}
    }

    // Single instance first: a second launch must not re-apply config,
    // fight over gamma/volume, or overwrite the config file.
    let instance_mutex: HANDLE = match acquire_single_instance() {
        Ok(Some(handle)) => handle,
        Ok(None) => {
            logln!("DimmerSound is already running; exiting (single-instance mutex '{SINGLE_INSTANCE_MUTEX_NAME}').");
            return;
        }
        Err(err) => {
            logln!(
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
        logln!(
            "warning: CoInitializeEx failed (0x{:08X}); native volume control may be unavailable",
            com_hr.0 as u32
        );
    }

    let config_path = config::default_config_path();
    let (mut cfg, warnings, existed) = config::load_config_file(&config_path);
    for warning in &warnings {
        logln!("config warning: {warning}");
    }
    if existed {
        logln!("config: {}", config_path.display());
    } else {
        match config::save_config_file(&config_path, &cfg) {
            Ok(()) => logln!("config: created default at {}", config_path.display()),
            Err(e) => {
                logln!(
                    "warning: could not create config {}: {e} (continuing with defaults)",
                    config_path.display()
                )
            }
        }
    }

    // Reconcile the HKCU Run value with config (self-heals moved exe paths).
    match std::env::current_exe() {
        Ok(exe_path) => match autostart::apply_setting(cfg.start_on_startup, &exe_path) {
            Ok(()) => logln!(
                "autostart: {} ({})",
                if cfg.start_on_startup {
                    "enabled"
                } else {
                    "disabled"
                },
                exe_path.display()
            ),
            Err(e) => logln!("warning: autostart apply failed: {e}"),
        },
        Err(e) => logln!("warning: could not resolve exe path for autostart: {e}"),
    }

    let mut dimmer = GammaDimmer::new();
    // Apply persisted brightness (if the driver rejects it, current_pct
    // honestly stays at 100% and we sync config back to that).
    if cfg.brightness_pct != dimmer::MAX_BRIGHTNESS_PCT {
        apply_brightness(&mut dimmer, cfg.brightness_pct);
        cfg.brightness_pct = dimmer.current_pct();
    }
    // Both routing modes exceed 100% in Sprint 5b (ADR-013 conditional
    // pass; VB-Cable remains the fallback route if loopback listening
    // acceptance in this sprint's driven test fails).
    let boost_mode = match cfg.routing_mode {
        RoutingMode::VbCable => BoostMode::VbCable,
        RoutingMode::ProcessLoopback => BoostMode::ProcessLoopback,
    };
    let boost_enabled = true;

    // Shared boost state + persisted volume application. Above 100% the
    // endpoint is pinned at 100% and the worker engages the pipeline;
    // at/below 100% the native endpoint is set directly.
    let audio_state = Arc::new(SharedAudioState::new(cfg.volume_pct));
    let mut target_volume_pct = if cfg.volume_pct <= audio::MAX_NATIVE_VOLUME_PCT {
        apply_native_volume(cfg.volume_pct, cfg.volume_pct)
    } else {
        match audio::set_native_endpoint_volume(1.0) {
            Ok(()) => {
                logln!(
                    "volume: {}% (boost x{:.2}, endpoint pinned 100%)",
                    cfg.volume_pct,
                    audio::boost_gain(cfg.volume_pct)
                );
                cfg.volume_pct
            }
            Err(err) => {
                logln!("warning: pinning endpoint for boost failed: {err} (falling back to 100%)");
                audio::MAX_NATIVE_VOLUME_PCT
            }
        }
    };
    audio_state.set_target_volume_pct(target_volume_pct);
    cfg.volume_pct = target_volume_pct;

    let worker_handle = Some(audio_boost::spawn_boost_worker(
        Arc::clone(&audio_state),
        cfg.output_device.clone(),
        boost_mode,
    ));

    let hotkeys_ok = register_hotkeys(&cfg.hotkeys);
    if !hotkeys_ok {
        logln!("warning: some hotkeys could not be registered (see above); continuing anyway");
    }
    let b = &cfg.hotkeys;
    logln!("DimmerSound running (config {}):", config_path.display());
    logln!(
        "  {} / {} brightness | {} / {} volume | {} panic reset | {} exit",
        b.brightness_up,
        b.brightness_down,
        b.volume_up,
        b.volume_down,
        b.panic_reset,
        b.exit
    );
    logln!(
        "  routing_mode={} output_device={:?} volume={}%",
        cfg.routing_mode.as_str(),
        if cfg.output_device.is_empty() {
            "auto"
        } else {
            &cfg.output_device
        },
        target_volume_pct
    );

    let mut tray_icon = match TrayIcon::create(&tray::format_tray_tip(
        dimmer.current_pct(),
        target_volume_pct,
        cfg.routing_mode.as_str(),
    )) {
        Ok(tray) => Some(tray),
        Err(e) => {
            logln!("warning: tray icon unavailable: {e} (hotkeys still active)");
            None
        }
    };
    let mut osd_window = match OsdWindow::create() {
        Ok(osd) => Some(osd),
        Err(e) => {
            logln!("warning: OSD unavailable: {e}");
            None
        }
    };
    let mut last_osd_kind = OsdKind::Brightness;

    let mut msg = MSG::default();
    let mut exit_requested = false;
    while !exit_requested {
        // SAFETY: `msg` is a live stack struct; `None` window means this
        // thread's message queue (where RegisterHotKey posts WM_HOTKEY).
        let have_message = unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() };
        if !have_message {
            break; // WM_QUIT
        }
        if msg.message == tray::WM_TRAY_SHOW_MENU {
            if let Some(tray) = tray_icon.as_ref() {
                let selected = tray::show_tray_menu(
                    tray.hwnd(),
                    dimmer.current_pct(),
                    target_volume_pct,
                    cfg.routing_mode.as_str(),
                    cfg.start_on_startup,
                );
                match selected {
                    tray::MENU_ID_BRIGHT_UP => {
                        let next = dimmer::step_brightness(
                            dimmer.current_pct(),
                            BRIGHTNESS_STEP_PCT as i32,
                        );
                        apply_brightness(&mut dimmer, next);
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        last_osd_kind = OsdKind::Brightness;
                        show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_BRIGHT_DOWN => {
                        let next = dimmer::step_brightness(
                            dimmer.current_pct(),
                            -(BRIGHTNESS_STEP_PCT as i32),
                        );
                        apply_brightness(&mut dimmer, next);
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        last_osd_kind = OsdKind::Brightness;
                        show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_VOL_UP => {
                        let next = step_target_volume(
                            target_volume_pct,
                            audio::VOLUME_STEP_PCT as i32,
                            boost_enabled,
                        );
                        target_volume_pct =
                            apply_volume_transition(&audio_state, target_volume_pct, next);
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        last_osd_kind = OsdKind::Volume;
                        show_osd_status(&osd_window, OsdKind::Volume, target_volume_pct);
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_VOL_DOWN => {
                        let next = step_target_volume(
                            target_volume_pct,
                            -(audio::VOLUME_STEP_PCT as i32),
                            boost_enabled,
                        );
                        target_volume_pct =
                            apply_volume_transition(&audio_state, target_volume_pct, next);
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        last_osd_kind = OsdKind::Volume;
                        show_osd_status(&osd_window, OsdKind::Volume, target_volume_pct);
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_PANIC => {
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
                        logln!(
                            "PANIC RESET: brightness 100% (gamma_ok={gamma_ok}), native volume 100% (ok={volume_ok})"
                        );
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        last_osd_kind = OsdKind::Brightness;
                        show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_TOGGLE_ROUTING => {
                        cfg.routing_mode = match cfg.routing_mode {
                            RoutingMode::VbCable => RoutingMode::ProcessLoopback,
                            RoutingMode::ProcessLoopback => RoutingMode::VbCable,
                        };
                        audio_state.set_mode(match cfg.routing_mode {
                            RoutingMode::VbCable => BoostMode::VbCable,
                            RoutingMode::ProcessLoopback => BoostMode::ProcessLoopback,
                        });
                        logln!(
                            "routing_mode -> {} (takes effect on next boost pipeline entry)",
                            cfg.routing_mode.as_str()
                        );
                        persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                        refresh_tray_tip(
                            &tray_icon,
                            dimmer.current_pct(),
                            target_volume_pct,
                            cfg.routing_mode.as_str(),
                        );
                    }
                    tray::MENU_ID_TOGGLE_AUTOSTART => {
                        let new_value = !cfg.start_on_startup;
                        match std::env::current_exe() {
                            Ok(exe_path) => match autostart::apply_setting(new_value, &exe_path) {
                                Ok(()) => {
                                    cfg.start_on_startup = new_value;
                                    persist_config(
                                        &config_path,
                                        &mut cfg,
                                        &dimmer,
                                        target_volume_pct,
                                    );
                                    logln!(
                                        "start_on_startup -> {} (registry updated)",
                                        cfg.start_on_startup
                                    );
                                }
                                Err(e) => logln!(
                                    "warning: autostart toggle failed: {e} (setting unchanged)"
                                ),
                            },
                            Err(e) => {
                                logln!("warning: could not resolve exe path for autostart: {e}")
                            }
                        }
                    }
                    tray::MENU_ID_EXIT => {
                        logln!("exit requested (tray menu)");
                        exit_requested = true;
                    }
                    _ => {}
                }
            }
        } else if msg.message == tray::WM_TRAY_SHOW_OSD {
            match last_osd_kind {
                OsdKind::Brightness => {
                    show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct())
                }
                OsdKind::Volume => show_osd_status(&osd_window, OsdKind::Volume, target_volume_pct),
            }
        } else if msg.message == WM_HOTKEY {
            match msg.wParam.0 as i32 {
                HK_BRIGHT_UP => {
                    let next =
                        dimmer::step_brightness(dimmer.current_pct(), BRIGHTNESS_STEP_PCT as i32);
                    apply_brightness(&mut dimmer, next);
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                    last_osd_kind = OsdKind::Brightness;
                    show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                    refresh_tray_tip(
                        &tray_icon,
                        dimmer.current_pct(),
                        target_volume_pct,
                        cfg.routing_mode.as_str(),
                    );
                }
                HK_BRIGHT_DOWN => {
                    let next = dimmer::step_brightness(
                        dimmer.current_pct(),
                        -(BRIGHTNESS_STEP_PCT as i32),
                    );
                    apply_brightness(&mut dimmer, next);
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                    last_osd_kind = OsdKind::Brightness;
                    show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                    refresh_tray_tip(
                        &tray_icon,
                        dimmer.current_pct(),
                        target_volume_pct,
                        cfg.routing_mode.as_str(),
                    );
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
                    last_osd_kind = OsdKind::Volume;
                    show_osd_status(&osd_window, OsdKind::Volume, target_volume_pct);
                    refresh_tray_tip(
                        &tray_icon,
                        dimmer.current_pct(),
                        target_volume_pct,
                        cfg.routing_mode.as_str(),
                    );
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
                    last_osd_kind = OsdKind::Volume;
                    show_osd_status(&osd_window, OsdKind::Volume, target_volume_pct);
                    refresh_tray_tip(
                        &tray_icon,
                        dimmer.current_pct(),
                        target_volume_pct,
                        cfg.routing_mode.as_str(),
                    );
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
                    logln!(
                        "PANIC RESET: brightness 100% (gamma_ok={gamma_ok}), native volume 100% (ok={volume_ok})"
                    );
                    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
                    last_osd_kind = OsdKind::Brightness;
                    show_osd_status(&osd_window, OsdKind::Brightness, dimmer.current_pct());
                    refresh_tray_tip(
                        &tray_icon,
                        dimmer.current_pct(),
                        target_volume_pct,
                        cfg.routing_mode.as_str(),
                    );
                }
                HK_EXIT => {
                    logln!("exit requested ({})", cfg.hotkeys.exit);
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
    logln!(
        "saving config to {} (brightness {}%, volume {}%)",
        config_path.display(),
        dimmer.current_pct(),
        target_volume_pct
    );
    persist_config(&config_path, &mut cfg, &dimmer, target_volume_pct);
    unregister_hotkeys();
    if let Some(tray) = tray_icon.as_mut() {
        tray.remove();
    }
    if let Some(osd) = osd_window.as_mut() {
        osd.destroy();
    }

    if let Some(handle) = worker_handle {
        logln!("stopping boost worker...");
        audio_state
            .running
            .store(false, std::sync::atomic::Ordering::Release);
        let _ = handle.join();
    }

    // Deterministic clean-exit order: restore gamma while COM is still up,
    // then explicit drop (Drop would also restore, this just pins the order
    // and the log line).
    let restored = dimmer.restore_originals();
    logln!("gamma restored on exit: {restored}");
    drop(dimmer);

    if !instance_mutex.is_invalid() {
        let _ = unsafe { CloseHandle(instance_mutex) };
    }
    if com_initialized {
        unsafe { CoUninitialize() };
    }
}
