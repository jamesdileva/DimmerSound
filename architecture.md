# Architecture Blueprint: Unified Windows Screen Dimmer & 200% Volume Booster (Rust)

## 1. Executive Summary
This document defines the architecture for a single, self-contained, zero-installer Windows utility built in **Rust** (`windows-rs`). The goal is to replicate two native Linux desktop features—sub-zero software screen dimming and 200% over-amplified system audio—inside **one lightweight portable executable** (`< 600 KB`, `< 5 MB RAM`, `0% idle CPU`).

### Core Capabilities
1. **Sub-Zero Screen Dimming (`10%` to `100%`):** Lowers brightness below the monitor's hardware backlight minimum using GPU Gamma LUT scaling (`SetDeviceGammaRamp`) with an automatic click-through overlay fallback (`WS_EX_LAYERED | WS_EX_TRANSPARENT`) for HDR or locked displays.
2. **200% System Audio Booster (`0%` to `200%`):** Delegates `0%–100%` to native Windows hardware volume (`IAudioEndpointVolume`) with zero CPU overhead, and engages a real-time **WASAPI PCM Gain + Soft-Clipping Limiter** pipeline above `100%`.
3. **Dual Audio Routing Support (Zero-Driver & VB-Cable Modes):** Supports both zero-installer **Process Loopback** (capturing all processes except the booster itself to prevent feedback loops) and **VB-Audio Virtual Cable** routing if already installed on the system.
4. **Linux-Style UX & Safety Valves:** System tray icon, global hotkeys, fading on-screen OSD HUD, persistent `config.toml`, and an emergency reset shortcut (`Ctrl + Alt + Home`).

---

## 2. High-Level System Architecture

```
+-------------------------------------------------------------------------+
|                        SINGLE PORTABLE BINARY (.EXE)                    |
|                                                                         |
|  +-------------------------------------------------------------------+  |
|  |                     MAIN THREAD (Win32 Message Loop)              |  |
|  |  - System Tray Icon (Shell_NotifyIconW)                           |  |
|  |  - Global Hotkeys (RegisterHotKey / WH_KEYBOARD_LL)               |  |
|  |  - Fading OSD HUD Window (Direct2D / GDI+)                        |  |
|  |  - Config Persistence (config.toml read/write)                    |  |
|  +---------------------------------+---------------------------------+  |
|                                    |                                    |
|                 +------------------+------------------+                 |
|                 |                                     |                 |
|                 v                                     v                 |
|  +------------------------------+   +--------------------------------+  |
|  |    DIMMER ENGINE (Sync)      |   |   AUDIO BOOST WORKER (Thread)  |  |
|  |                              |   |                                |  |
|  |  - Primary: GPU Gamma Ramp   |   |  - 0-100%: Hardware Endpoint   |  |
|  |    (SetDeviceGammaRamp)      |   |    (Worker Thread Sleeps)      |  |
|  |  - Fallback: Click-Through   |   |  - 101-200%: WASAPI Capture -> |  |
|  |    Layered Black Overlay     |   |    Gain (1.0x-2.0x) + tanh()   |  |
|  |  - Hard Floor: 15% Min       |   |    Soft Limiter -> Render      |  |
|  |  - Panic Reset: Ctrl+Alt+Home|   |  - MMCSS Pro Audio Priority    |  |
|  +------------------------------+   +--------------------------------+  |
+-------------------------------------------------------------------------+
```

---

## 3. Subsystem Design

### 3.1 Screen Dimmer Engine
Windows restricts hardware backlight controls (`SetMonitorBrightness` via DDC/CI) to a manufacturer-defined minimum floor. To go darker like Linux (`xrandr --brightness` or GNOME/KDE night dimming), the engine uses a two-tier strategy:

1. **Tier 1 — GPU Gamma LUT Scaling (Primary for SDR):**
   * Retrieves the display device context (`EnumDisplayDevicesW` -> `CreateDCW`) and current 256-entry RGB ramp (`GetDeviceGammaRamp`).
   * Scales each `u16` channel entry linearly by `brightness_factor` (`0.15` to `1.00`).
   * **Pros:** Zero extra windows, zero compositor overhead, works over fullscreen DirectX/Vulkan games, and consumes `0%` CPU once set.
2. **Tier 2 — Click-Through Layered Overlay (Fallback for HDR / Multi-Monitor):**
   * Windows locks `SetDeviceGammaRamp` when HDR is enabled or on certain modern hybrid laptop displays (Intel/NVIDIA Optimus).
   * If `SetDeviceGammaRamp` returns `FALSE`, the engine spawns a borderless topmost window covering the monitor's `RECT` with extended styles:
     * `WS_EX_LAYERED` (enables per-window alpha transparency)
     * `WS_EX_TRANSPARENT` (passes all mouse clicks/scrolls straight through to underlying apps)
     * `WS_EX_NOACTIVATE` (prevents stealing window focus)
     * `WS_EX_TOOLWINDOW` (hides from `Alt+Tab` and taskbar)
   * Alpha is updated via `SetLayeredWindowAttributes(hwnd, 0, alpha_u8, LWA_ALPHA)`.

---

### 3.2 200% Volume Booster Engine
Windows' native `IAudioEndpointVolume` and per-app `ISimpleAudioVolume` strictly clamp scalar volume between `0.0` and `1.0` (`100%`). Exceeding `100%` requires multiplying raw IEEE 754 32-bit float PCM samples (`WAVE_FORMAT_IEEE_FLOAT`) in a real-time audio buffer.

#### State Machine
* **State A: Normal Mode (`0%` to `100%`)**
  * The background audio worker thread is completely suspended (`Condvar` / `Event` wait) consuming **0% CPU**.
  * Volume keys directly adjust the default playback device's `IAudioEndpointVolume::SetMasterVolumeLevelScalar`.
* **State B: Boost Mode (`101%` to `200%`)**
  * Hardware master volume is locked at `1.0` (`100%`).
  * A software gain multiplier `G = volume_percent / 100.0` (ranging from `1.01` to `2.00`) is applied to incoming PCM samples.
  * **Soft-Clipping Limiter (`tanh`):** Multiplying loud audio by `2.0x` pushes samples beyond `[-1.0, +1.0]`, causing harsh digital crackling. Every boosted sample passes through a fast soft-knee limiter:
    ```rust
    // Boosts quiet dialogue cleanly while smoothly compressing peaks near +/- 1.0
    let amplified = sample * gain;
    let limited = amplified.tanh();
    ```

#### Audio Routing Modes (Zero-Driver vs. VB-Audio Cable)
Because standard WASAPI Loopback captures audio *after* it hits the speakers, playing boosted loopback audio back to the same speakers causes an echo unless isolated. The architecture supports two modes:

| Mode | How Isolation Works | Best Use Case |
| :--- | :--- | :--- |
| **Mode 1: Process Loopback (Zero-Driver)** | Uses Windows 10 (2004+) / Windows 11 `ActivateAudioInterfaceAsync` with `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` (`PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`). Captures **all system audio except this `.exe`**, mutes original app sessions on the hardware endpoint, and renders boosted audio cleanly. | **100% portable single `.exe`** with zero external drivers installed. |
| **Mode 2: VB-Audio Cable Bridge** | Since you already have **VB-Audio Virtual Cable** installed: set Windows default output to `CABLE Input (VB-Audio Virtual Cable)`. The Rust app captures from `CABLE Output`, applies `1.0x–2.0x` gain + limiter, and renders directly to your physical Speakers/Headphones. | **Rock-solid compatibility** with zero per-session muting edge cases, even when new apps launch mid-boost. |

---

## 4. Critical Pitfalls to Avoid

1. **The "Pitch-Black Screen" Lockout (Dimmer Pitfall)**
   * **The Trap:** Allowing brightness to reach `0.0` (`0%`) makes the screen completely unreadable, preventing you from finding the tray icon or terminal to revert it. Even worse, Windows persists custom GDI gamma ramps until reboot or explicit reset.
   * **The Fix:** Enforce a hard floor of `15%` (`0.15f32`) in code, register an unconditional global panic hotkey (`Ctrl + Alt + Home`) that resets gamma to `1.0`, and implement a `Drop` guard on the main struct so exiting or panicking automatically restores original monitor gamma ramps.
2. **Windows Wide-Gamut / HDR Gamma Clamping (Dimmer Pitfall)**
   * **The Trap:** Windows 11 "Automatically manage color for apps" (ACM) and HDR modes silently ignore or overwrite `SetDeviceGammaRamp`.
   * **The Fix:** Check the return value of `SetDeviceGammaRamp`. If it fails—or if `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO` reports active HDR—seamlessly switch that monitor to the `WS_EX_LAYERED | WS_EX_TRANSPARENT` black overlay fallback.
3. **Audio Feedback Loops / Echo (Audio Pitfall)**
   * **The Trap:** Capturing standard device loopback and rendering to the same device without excluding your own process creates an instant infinite feedback screech.
   * **The Fix:** Either use `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE` passing `GetCurrentProcessId()`, or bind capture to `VB-Audio Cable` and render strictly to the physical hardware endpoint.
4. **Audio Glitches & Crackling Under Load (Audio Pitfall)**
   * **The Trap:** Running the audio capture/render loop on a standard OS thread causes buffer underruns (clicks/pops) whenever you open a heavy browser tab or game.
   * **The Fix:** Call `AvSetMmThreadCharacteristicsW("Pro Audio")` at the start of the audio worker thread to elevate it to Windows' Multimedia Class Scheduler Service (MMCSS) real-time priority, and avoid heap allocations (`Vec::new`, `String`) inside the audio buffer callback.
5. **Sample Rate Mismatch (Audio Pitfall)**
   * **The Trap:** If `VB-Audio Cable` is configured to `44.1 kHz` in Windows Sound Settings while your headphones are set to `48 kHz`, raw buffer copying will play at the wrong pitch/speed or fail initialization.
   * **The Fix:** Initialize both capture and render `IAudioClient` instances with `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY` so Windows' built-in resampler automatically matches formats and sample rates in hardware-accelerated SIMD.
6. **Hardware Device Disconnect / Sleep-Wake Crash (Lifecycle Pitfall)**
   * **The Trap:** Unplugging headphones or waking the PC from Sleep invalidates active COM `IAudioClient` pointers (`AUDCLNT_E_DEVICE_INVALIDATED`).
   * **The Fix:** Implement `IMMNotificationClient` (or catch `AUDCLNT_E_DEVICE_INVALIDATED` in the render loop) to gracefully drop the stream, sleep 250ms, and rebind to the new default endpoint.

---

## 5. Additional Architectural Recommendations

* **Fading Linux-Style OSD HUD:** Intercept `VK_VOLUME_UP`, `VK_VOLUME_DOWN`, and custom brightness hotkeys (`Alt + Up/Down`). Render a small borderless rounded rectangle at the bottom-center of the primary monitor showing a unified bar (`0%–100%` in white/blue, `101%–200%` in amber/orange to visually warn of over-amplification) that fades out after `1.2 seconds`.
* **Exponential Brightness Curve:** Human eyes perceive brightness logarithmically. Map slider steps using `gamma_scale = slider_pct.powf(1.8)` rather than linear scaling so low-end adjustments (`15%–40%`) feel smooth and granular.
* **Single-Instance Mutex:** Create a named Win32 mutex (`CreateMutexW` with `"Local\\RustDimmerBoosterSingleton"`) at startup so accidentally launching the `.exe` twice focuses/toggles the existing tray instance instead of spawning two competing gamma/audio controllers.
* **Portable Config (`config.toml`):** Store last-used brightness, volume cap, preferred audio routing mode (`ProcessLoopback` vs. `VbCable`), and custom hotkeys in a `config.toml` file right beside the executable.

---

## 6. Starter Rust Implementation

### 6.1 Project Setup (`Cargo.toml`)
Create a new binary project (`cargo new win-dimmer-boost`) and configure `Cargo.toml` for minimal binary size and native Windows bindings:

```toml
[package]
name = "win-dimmer-boost"
version = "0.1.0"
edition = "2021"

[dependencies]
windows = { version = "0.58", features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Media_Audio",
    "Win32_Media_Audio_Endpoints",
    "Win32_Media_Multimedia",
    "Win32_System_Com",
    "Win32_System_Com_StructuredStorage",
    "Win32_System_Threading",
    "Win32_UI_Input_KeyboardAndMouse",
    "Win32_UI_Shell",
    "Win32_UI_WindowsAndMessaging",
] }

[profile.release]
opt-level = "z"     # Optimize for minimal binary size
lto = true          # Enable Link-Time Optimization
codegen-units = 1   # Maximum optimization across crates
panic = "abort"     # Strip unwinding tables for smaller .exe
strip = true        # Strip debug symbols
```

---

### 6.2 Starter Code (`src/main.rs`)
This starter blueprint implements:
1. **Safe GPU Gamma Dimmer** with a `15%` safety floor and automatic `Drop` restoration.
2. **Global Hotkeys** (`Alt+Up`/`Alt+Down` for brightness, `Ctrl+Alt+Up`/`Ctrl+Alt+Down` for volume up to `200%`, and `Ctrl+Alt+Home` for emergency reset).
3. **Native `0%–100%` Hardware Volume Control** via `IAudioEndpointVolume` + **WASAPI Audio Boost Worker Skeleton** (ready for VB-Audio Cable or Process Loopback PCM multiplication with `tanh()` soft clipping).

```rust
#![windows_subsystem = "windows"] // Hide console window on launch

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, EnumDisplayDevicesW, GetDeviceGammaRamp, SetDeviceGammaRamp,
    DISPLAY_DEVICEW, HDC,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
};
use windows::Win32::Media::Multimedia::AvSetMmThreadCharacteristicsW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_DOWN, VK_HOME, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, MSG, WM_HOTKEY,
};

// Hotkey IDs
const HK_BRIGHT_UP: i32 = 1;
const HK_BRIGHT_DOWN: i32 = 2;
const HK_VOL_UP: i32 = 3;
const HK_VOL_DOWN: i32 = 4;
const HK_PANIC_RESET: i32 = 5;

// Safety floor: never allow brightness below 15%
const MIN_BRIGHTNESS: u32 = 15;
const MAX_BRIGHTNESS: u32 = 100;
const MAX_VOLUME: u32 = 200;

/// Manages display brightness via GPU Gamma Ramp with automatic restoration on Drop.
struct GammaDimmer {
    current_pct: u32,
}

impl GammaDimmer {
    fn new() -> Self {
        Self { current_pct: 100 }
    }

    fn set_brightness(&mut self, pct: u32) -> bool {
        let clamped = pct.clamp(MIN_BRIGHTNESS, MAX_BRIGHTNESS);
        self.current_pct = clamped;

        // Exponential curve feels much smoother to human vision at low levels
        let scale = (clamped as f32 / 100.0).powf(1.6);

        let mut ramp = [[0u16; 256]; 3];
        for i in 0..256 {
            let base = (i as f32 / 255.0) * 65535.0;
            let val = (base * scale).round().clamp(0.0, 65535.0) as u16;
            ramp[0][i] = val; // Red
            ramp[1][i] = val; // Green
            ramp[2][i] = val; // Blue
        }

        let mut any_success = false;
        unsafe {
            let mut dev_idx = 0;
            let mut device = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };

            while EnumDisplayDevicesW(PCWSTR::null(), dev_idx, &mut device, 0).as_bool() {
                // Only apply to active desktop monitors (DISPLAY_DEVICE_ACTIVE = 0x1)
                if (device.StateFlags & 0x1) != 0 {
                    let hdc: HDC = CreateDCW(
                        PCWSTR(device.DeviceName.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        None,
                    );
                    if !hdc.is_invalid() {
                        if SetDeviceGammaRamp(hdc, ramp.as_ptr() as *const _).as_bool() {
                            any_success = true;
                        }
                        let _ = DeleteDC(hdc);
                    }
                }
                dev_idx += 1;
            }
        }
        // NOTE: If `any_success` is false (e.g., HDR is enabled), trigger WS_EX_LAYERED overlay fallback here.
        any_success
    }

    fn reset(&mut self) {
        self.set_brightness(100);
    }
}

impl Drop for GammaDimmer {
    fn drop(&mut self) {
        self.reset();
    }
}

/// Shared state between the main Win32 hotkey loop and the real-time audio worker thread.
struct SharedAudioState {
    target_volume_pct: AtomicU32, // 0..=200
    boost_active: AtomicBool,
    running: AtomicBool,
}

/// Sets native Windows endpoint volume (0.0 to 1.0).
unsafe fn set_native_endpoint_volume(scalar: f32) -> windows::core::Result<()> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device: IMMDevice = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let endpoint_vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
    endpoint_vol.SetMasterVolumeLevelScalar(scalar.clamp(0.0, 1.0), std::ptr::null())?;
    Ok(())
}

/// Background audio thread: sleeps at 0% CPU when volume <= 100%, wakes up for 101%..=200% PCM gain.
fn spawn_audio_worker(state: Arc<SharedAudioState>) -> thread::JoinHandle<()> {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        // Elevate thread priority via Windows MMCSS ("Pro Audio") to prevent audio crackling
        let mut task_index = 0u32;
        let pro_audio = windows::core::w!("Pro Audio");
        let _mmcss_handle = AvSetMmThreadCharacteristicsW(pro_audio, &mut task_index);

        while state.running.load(Ordering::Relaxed) {
            let vol = state.target_volume_pct.load(Ordering::Acquire);

            if vol <= 100 {
                state.boost_active.store(false, Ordering::Release);
                // Idle completely when not boosting past 100%
                thread::sleep(Duration::from_millis(50));
                continue;
            }

            state.boost_active.store(true, Ordering::Release);

            // Lock hardware volume to 100% while software gain handles 101%..=200%
            let _ = set_native_endpoint_volume(1.0);

            // Run WASAPI capture -> gain -> soft-clipping limiter -> render loop
            // Tip: If using VB-Audio Cable, enumerate the device named "CABLE Output" for capture
            // and render to the default physical hardware endpoint (`eRender, eConsole`).
            if let Err(_e) = run_boost_pipeline(&state) {
                // Device changed or sleep/wake occurred; back off briefly and re-initialize
                thread::sleep(Duration::from_millis(250));
            }
        }

        CoUninitialize();
    })
}

/// Captures float PCM frames, multiplies by gain (1.01x..=2.00x), applies `tanh()` soft limiter,
/// and writes to the output render buffer.
unsafe fn run_boost_pipeline(state: &Arc<SharedAudioState>) -> windows::core::Result<()> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;

    // Capture device (replace with VB-Cable "CABLE Output" device lookup or Process Loopback)
    let capture_device: IMMDevice = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let render_device: IMMDevice = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;

    let capture_client: IAudioClient = capture_device.Activate(CLSCTX_ALL, None)?;
    let render_client: IAudioClient = render_device.Activate(CLSCTX_ALL, None)?;

    let mix_format_ptr = capture_client.GetMixFormat()?;
    let channels = (*mix_format_ptr).nChannels as usize;

    // 20ms buffer duration in 100-nanosecond units
    let buffer_duration = 200_000;

    capture_client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        buffer_duration,
        0,
        mix_format_ptr,
        None,
    )?;

    render_client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        buffer_duration,
        0,
        mix_format_ptr,
        None,
    )?;

    let capture_service: IAudioCaptureClient = capture_client.GetService()?;
    let render_service: IAudioRenderClient = render_client.GetService()?;
    let render_buf_frames = render_client.GetBufferSize()?;

    capture_client.Start()?;
    render_client.Start()?;

    while state.running.load(Ordering::Relaxed) {
        let vol = state.target_volume_pct.load(Ordering::Acquire);
        if vol <= 100 {
            break; // Exit boost loop cleanly and return to 0% CPU sleep
        }

        let gain = vol as f32 / 100.0; // 1.01 to 2.00
        let mut packet_len = capture_service.GetNextPacketSize()?;

        while packet_len > 0 {
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames_available = 0u32;
            let mut flags = 0u32;

            capture_service.GetBuffer(
                &mut data_ptr,
                &mut frames_available,
                &mut flags,
                None,
                None,
            )?;

            let padding = render_client.GetCurrentPadding()?;
            let frames_free = render_buf_frames.saturating_sub(padding);

            if frames_available <= frames_free && frames_available > 0 {
                let out_ptr = render_service.GetBuffer(frames_available)?;
                let sample_count = (frames_available as usize) * channels;

                let in_samples =
                    std::slice::from_raw_parts(data_ptr as *const f32, sample_count);
                let out_samples =
                    std::slice::from_raw_parts_mut(out_ptr as *mut f32, sample_count);

                // Apply gain + tanh() soft-knee anti-clipping limiter
                for (inp, outp) in in_samples.iter().zip(out_samples.iter_mut()) {
                    *outp = (*inp * gain).tanh();
                }

                render_service.ReleaseBuffer(frames_available, 0)?;
            }

            capture_service.ReleaseBuffer(frames_available)?;
            packet_len = capture_service.GetNextPacketSize()?;
        }

        thread::sleep(Duration::from_millis(5));
    }

    let _ = capture_client.Stop();
    let _ = render_client.Stop();
    Ok(())
}

fn main() -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;

        let mut dimmer = GammaDimmer::new();
        let audio_state = Arc::new(SharedAudioState {
            target_volume_pct: AtomicU32::new(100),
            boost_active: AtomicBool::new(false),
            running: AtomicBool::new(true),
        });

        let _audio_thread = spawn_audio_worker(Arc::clone(&audio_state));

        // Register global hotkeys (message-only thread queue)
        let mod_alt = MOD_ALT | MOD_NOREPEAT;
        let mod_ctrl_alt = MOD_CONTROL | MOD_ALT | MOD_NOREPEAT;

        let _ = RegisterHotKey(HWND::default(), HK_BRIGHT_UP, mod_alt, VK_UP.0 as u32);
        let _ = RegisterHotKey(HWND::default(), HK_BRIGHT_DOWN, mod_alt, VK_DOWN.0 as u32);
        let _ = RegisterHotKey(HWND::default(), HK_VOL_UP, mod_ctrl_alt, VK_UP.0 as u32);
        let _ = RegisterHotKey(HWND::default(), HK_VOL_DOWN, mod_ctrl_alt, VK_DOWN.0 as u32);
        let _ = RegisterHotKey(HWND::default(), HK_PANIC_RESET, mod_ctrl_alt, VK_HOME.0 as u32);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            if msg.message == WM_HOTKEY {
                match msg.wParam.0 as i32 {
                    HK_BRIGHT_UP => {
                        let next = (dimmer.current_pct + 10).min(MAX_BRIGHTNESS);
                        dimmer.set_brightness(next);
                    }
                    HK_BRIGHT_DOWN => {
                        let next = dimmer.current_pct.saturating_sub(10).max(MIN_BRIGHTNESS);
                        dimmer.set_brightness(next);
                    }
                    HK_VOL_UP => {
                        let cur = audio_state.target_volume_pct.load(Ordering::Acquire);
                        let next = (cur + 10).min(MAX_VOLUME);
                        audio_state.target_volume_pct.store(next, Ordering::Release);
                        if next <= 100 {
                            let _ = set_native_endpoint_volume(next as f32 / 100.0);
                        }
                    }
                    HK_VOL_DOWN => {
                        let cur = audio_state.target_volume_pct.load(Ordering::Acquire);
                        let next = cur.saturating_sub(10);
                        audio_state.target_volume_pct.store(next, Ordering::Release);
                        if next <= 100 {
                            let _ = set_native_endpoint_volume(next as f32 / 100.0);
                        }
                    }
                    HK_PANIC_RESET => {
                        dimmer.reset();
                        audio_state.target_volume_pct.store(100, Ordering::Release);
                        let _ = set_native_endpoint_volume(1.0);
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Cleanup
        for id in [
            HK_BRIGHT_UP,
            HK_BRIGHT_DOWN,
            HK_VOL_UP,
            HK_VOL_DOWN,
            HK_PANIC_RESET,
        ] {
            let _ = UnregisterHotKey(HWND::default(), id);
        }
        audio_state.running.store(false, Ordering::Release);
        CoUninitialize();
    }

    Ok(())
}
```

---

## 7. Next Steps for Production Polish
1. **Bind Capture Device for VB-Audio Cable:** In `run_boost_pipeline`, enumerate `IMMDeviceEnumerator::EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)`, check `PKEY_Device_FriendlyName` for `"CABLE Input"`, and open its loopback stream while rendering to your physical speakers/headphones—or switch to `ActivateAudioInterfaceAsync` with `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK` for a completely driver-free setup.
2. **Add HDR Overlay Fallback Window:** When `GammaDimmer::set_brightness` returns `false`, create a borderless `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST` black window matching the target monitor's `MONITORINFOEXW` rectangle.
3. **Add Tray Icon & OSD HUD:** Register a tray icon via `Shell_NotifyIconW` so you can adjust sliders with the mouse, inspect active routing mode, and exit cleanly from the system tray.
