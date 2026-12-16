//! 101%..=200% boost worker (Sprint 4, VB-Audio Cable routing, ADR-010).
//!
//! Capture: classic WASAPI **loopback** on the `CABLE Input` render
//! endpoint (apps play to `CABLE Input`; its loopback stream is the same
//! audio the `CABLE Output` capture endpoint carries). The capture
//! endpoint itself is not used: on the dev machine every capture endpoint
//! (incl. the headset mic) returns ACCESS_DENIED at Initialize
//! (microphone-privacy), while render loopback initializes cleanly
//! (Sprint 4 probes; ADR-011).
//! Render: the physical/default (non-virtual) endpoint. Isolation comes
//! from routing — with `CABLE Input` as the Windows default output,
//! originals never reach the physical device, so nothing needs muting.
//!
//! Format strategy: canonical PCM16 stereo 48 kHz on both clients with
//! `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`, so the audio engine resamples
//! cable (e.g. 44.1 kHz) and physical endpoints to a matched format.
//! (Spike-proven on the process-loopback virtual device; the classic
//! endpoint path uses the same client format.)
//!
//! Threading rules (AGENTS.md): worker thread initialises COM MTA itself,
//! elevates via MMCSS "Pro Audio", and the sample loop performs **zero heap
//! allocation** — errors/stats formatting happens only on pipeline
//! entry/exit and at 5 s report intervals, never per sample/packet.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::Win32::System::Variant::VT_LPWSTR;

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const CABLE_INPUT_NAME: &str = "CABLE Input";

/// State shared between the hotkey loop (main thread) and the boost worker.
pub struct SharedAudioState {
    /// Overall target volume 0..=200 (atomics: worker polls per packet).
    pub target_volume_pct: AtomicU32,
    /// True while the worker is inside the boost pipeline.
    pub boost_active: AtomicBool,
    /// False signals the worker to exit (joined on clean shutdown).
    pub running: AtomicBool,
    /// Serialises endpoint pinning (worker, pipeline entry) against
    /// main-thread endpoint changes (≤100% transitions, panic reset).
    pub endpoint_lock: Mutex<()>,
}

impl SharedAudioState {
    pub fn new(target_volume_pct: u32) -> Self {
        Self {
            target_volume_pct: AtomicU32::new(target_volume_pct),
            boost_active: AtomicBool::new(false),
            running: AtomicBool::new(true),
            endpoint_lock: Mutex::new(()),
        }
    }

    pub fn target_volume_pct(&self) -> u32 {
        self.target_volume_pct.load(Ordering::Acquire)
    }

    pub fn set_target_volume_pct(&self, pct: u32) {
        self.target_volume_pct.store(pct, Ordering::Release);
    }
}

struct NamedEndpoint {
    name: String,
    device: IMMDevice,
}

fn err_text(e: &windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0 as u32)
}

/// Friendly name via `PKEY_Device_FriendlyName`; empty string on any failure
/// (enumeration continues — names are for selection/logging, not safety).
fn friendly_name(device: &IMMDevice) -> String {
    let store = match unsafe { device.OpenPropertyStore(STGM_READ) } {
        Ok(s) => s,
        Err(_) => return String::new(),
    };
    let mut prop = match unsafe { store.GetValue(&PKEY_Device_FriendlyName) } {
        Ok(p) => p,
        Err(_) => return String::new(),
    };
    // SAFETY: PROPVARIANT's first field is the inner struct; for a friendly
    // name it must be VT_LPWSTR. Copy the string out, then release the
    // variant with PropVariantClear (the correct per-type free —
    // CoTaskMemFree on the raw pwszVal corrupts the heap here, observed).
    unsafe {
        let inner = &raw const prop as *const PROPVARIANT_0_0;
        if (*inner).vt != VT_LPWSTR {
            let _ = windows::Win32::System::Com::StructuredStorage::PropVariantClear(&raw mut prop);
            return String::new();
        }
        let pwsz = (*inner).Anonymous.pwszVal;
        let text = if pwsz.is_null() {
            String::new()
        } else {
            pwsz.to_string().unwrap_or_default()
        };
        let _ = windows::Win32::System::Com::StructuredStorage::PropVariantClear(&raw mut prop);
        text
    }
}

fn is_cable_input(name: &str) -> bool {
    // Friendly names come back full: "CABLE Input (VB-Audio Virtual Cable)".
    name == CABLE_INPUT_NAME || name.starts_with(CABLE_INPUT_NAME)
}

fn is_virtual_endpoint(name: &str) -> bool {
    name.starts_with("CABLE")
        || name.starts_with("Voicemeeter")
        || name.contains("(VB-Audio")
        || name.contains("VB-Audio Virtual Cable")
}

fn canonical_format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 1, // WAVE_FORMAT_PCM
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

/// Spawn the boost worker. Owns its COM apartment + MMCSS registration for
/// its whole lifetime; sleeps at ~0% CPU while target ≤100%.
pub fn spawn_boost_worker(
    state: Arc<SharedAudioState>,
    output_device: String,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        // SAFETY (COM): this thread touches COM only between this init and
        // the matching uninitialise at the bottom of the thread body.
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if com_hr.is_err() {
            println!(
                "boost worker: CoInitializeEx failed (0x{:08X}); boost unavailable",
                com_hr.0 as u32
            );
            return;
        }

        let mut task_index: u32 = 0;
        let mmcss_handle: Option<HANDLE> = match unsafe {
            AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &raw mut task_index)
        } {
            Ok(handle) => {
                println!("boost worker: MMCSS 'Pro Audio' registered (task {task_index})");
                Some(handle)
            }
            Err(e) => {
                println!(
                    "boost worker: MMCSS registration failed ({e}); continuing without elevation"
                );
                None
            }
        };

        while state.running.load(Ordering::Acquire) {
            let vol = state.target_volume_pct();
            if vol <= crate::audio::MAX_NATIVE_VOLUME_PCT {
                state.boost_active.store(false, Ordering::Release);
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            state.boost_active.store(true, Ordering::Release);
            let pipeline_started = Instant::now();
            match run_boost_pipeline(&state, &output_device) {
                Ok(()) => {
                    // Normal exit: target dropped to ≤100% or shutdown.
                }
                Err(msg) => {
                    println!("boost pipeline error: {msg}");
                    // Fast failures (e.g. cable unplugged/absent) retry
                    // slower to avoid log spam + hammering enumeration.
                    let backoff = if pipeline_started.elapsed() < Duration::from_secs(2) {
                        Duration::from_millis(1000)
                    } else {
                        Duration::from_millis(250)
                    };
                    thread::sleep(backoff);
                }
            }
        }

        state.boost_active.store(false, Ordering::Release);
        if let Some(handle) = mmcss_handle {
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
        unsafe { CoUninitialize() };
        println!("boost worker: stopped");
    })
}

fn run_boost_pipeline(state: &SharedAudioState, output_device: &str) -> Result<(), String> {
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("enumerator: {}", err_text(&e)))?
    };

    // Hold the endpoint lock across pin + selection + client init/start so a
    // concurrent main-thread ≤100% transition cannot interleave its
    // endpoint write with our pin-to-100%. Released before the sample loop.
    let endpoint_guard = state
        .endpoint_lock
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if state.target_volume_pct() <= crate::audio::MAX_NATIVE_VOLUME_PCT {
        return Ok(());
    }
    crate::audio::set_native_endpoint_volume(1.0)
        .map_err(|e| format!("pin default endpoint to 100%: {}", err_text(&e)))?;

    let (capture_device, render_device, capture_name, render_name, default_name) =
        select_endpoints(&enumerator, output_device)?;
    if !is_cable_input(&default_name) {
        println!(
            "boost: warning — default output is '{default_name}', not '{CABLE_INPUT_NAME}'. \
             Apps must play to {CABLE_INPUT_NAME} (or be routed there) for boosted capture; \
             direct-to-cable sources are unaffected."
        );
    }
    println!(
        "boost pipeline: capture='{capture_name}' render='{render_name}' default='{default_name}'"
    );

    let format = canonical_format();
    let capture_client: IAudioClient = unsafe { capture_device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("capture activate: {}", err_text(&e)))?;
    let capture_flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    unsafe {
        capture_client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, capture_flags, 0, 0, &format, None)
            .map_err(|e| format!("capture initialize: {}", err_text(&e)))?;
    }
    let render_client: IAudioClient = unsafe { render_device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("render activate: {}", err_text(&e)))?;
    let render_flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    unsafe {
        render_client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, render_flags, 0, 0, &format, None)
            .map_err(|e| format!("render initialize: {}", err_text(&e)))?;
    }
    let capture_service: IAudioCaptureClient = unsafe { capture_client.GetService() }
        .map_err(|e| format!("capture service: {}", err_text(&e)))?;
    let render_service: IAudioRenderClient = unsafe { render_client.GetService() }
        .map_err(|e| format!("render service: {}", err_text(&e)))?;
    let render_buffer_frames = unsafe { render_client.GetBufferSize() }
        .map_err(|e| format!("render buffer size: {}", err_text(&e)))?;

    unsafe {
        capture_client
            .Start()
            .map_err(|e| format!("capture start: {}", err_text(&e)))?;
        render_client
            .Start()
            .map_err(|e| format!("render start: {}", err_text(&e)))?;
    }
    drop(endpoint_guard);
    println!("boost pipeline: started (canonical PCM16 {SAMPLE_RATE} Hz stereo)");

    let result = sample_loop(
        state,
        &capture_client,
        &capture_service,
        &render_client,
        &render_service,
        render_buffer_frames,
    );

    let _ = unsafe { capture_client.Stop() };
    let _ = unsafe { render_client.Stop() };
    result
}

fn select_endpoints(
    enumerator: &IMMDeviceEnumerator,
    output_device: &str,
) -> Result<(IMMDevice, IMMDevice, String, String, String), String> {
    let collection = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }
        .map_err(|e| format!("enumerate render endpoints: {}", err_text(&e)))?;
    let count = unsafe { collection.GetCount() }
        .map_err(|e| format!("endpoint count: {}", err_text(&e)))?;
    let mut endpoints: Vec<NamedEndpoint> = Vec::with_capacity(count as usize);
    for i in 0..count {
        let device =
            unsafe { collection.Item(i) }.map_err(|e| format!("endpoint {i}: {}", err_text(&e)))?;
        let name = friendly_name(&device);
        endpoints.push(NamedEndpoint { name, device });
    }

    let default_device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("default endpoint: {}", err_text(&e)))?;
    let default_name = friendly_name(&default_device);

    // Capture source: loopback on the `CABLE Input` *render* endpoint
    // (ADR-011: the `CABLE Output` capture endpoint returns ACCESS_DENIED
    // under microphone privacy on the dev machine; render loopback works).
    let capture_index = endpoints
        .iter()
        .position(|e| is_cable_input(&e.name))
        .ok_or_else(|| {
            format!(
                "VB-Audio Cable render endpoint '{CABLE_INPUT_NAME}' not found. Install VB-Cable \
                 (it is not bundled with DimmerSound) - see README. Render endpoints seen: {}",
                endpoints
                    .iter()
                    .map(|e| e.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
    let capture = endpoints.swap_remove(capture_index);

    let render = if !output_device.is_empty() {
        let index = endpoints
            .iter()
            .position(|e| e.name == output_device)
            .ok_or_else(|| {
                format!(
                    "output_device '{output_device}' (from config.toml) not found among active endpoints"
                )
            })?;
        endpoints.swap_remove(index)
    } else if !is_virtual_endpoint(&default_name) {
        NamedEndpoint {
            name: default_name.clone(),
            device: default_device,
        }
    } else {
        let index = endpoints
            .iter()
            .position(|e| !is_virtual_endpoint(&e.name))
            .ok_or_else(|| {
                "no physical (non-virtual) render endpoint available for boosted output".to_string()
            })?;
        endpoints.swap_remove(index)
    };

    Ok((
        capture.device,
        render.device,
        capture.name,
        render.name,
        default_name,
    ))
}

fn sample_loop(
    state: &SharedAudioState,
    capture_client: &IAudioClient,
    capture_service: &IAudioCaptureClient,
    render_client: &IAudioClient,
    render_service: &IAudioRenderClient,
    render_buffer_frames: u32,
) -> Result<(), String> {
    let channels = CHANNELS as usize;
    let mut frames_captured: u64 = 0;
    let mut dropped_frames: u64 = 0;
    let mut recent_peak: f32 = 0.0;
    let mut last_report = Instant::now();
    let mut current_gain = crate::audio::boost_gain(state.target_volume_pct());

    while state.running.load(Ordering::Acquire)
        && state.target_volume_pct() > crate::audio::MAX_NATIVE_VOLUME_PCT
    {
        let gain = crate::audio::boost_gain(state.target_volume_pct());
        if gain != current_gain {
            println!(
                "boost: gain {current_gain:.2}x -> {gain:.2}x (target {}%)",
                state.target_volume_pct()
            );
            current_gain = gain;
        }

        let mut packet_frames = unsafe { capture_service.GetNextPacketSize() }
            .map_err(|e| format!("capture packet size: {}", err_text(&e)))?;
        while packet_frames > 0 {
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            unsafe {
                capture_service
                    .GetBuffer(
                        std::ptr::addr_of_mut!(data_ptr),
                        std::ptr::addr_of_mut!(frames),
                        std::ptr::addr_of_mut!(flags),
                        None,
                        None,
                    )
                    .map_err(|e| format!("capture get buffer: {}", err_text(&e)))?;
            }
            let frame_count = frames as usize;
            if frame_count > 0 && !data_ptr.is_null() {
                let padding = unsafe { render_client.GetCurrentPadding() }.unwrap_or(0);
                let free = render_buffer_frames.saturating_sub(padding);
                // Write as much of the packet as fits; drop only the rest.
                let to_write = frames.min(free);
                if frames > to_write {
                    dropped_frames += (frames - to_write) as u64;
                }
                if to_write > 0 {
                    let out_ptr = unsafe { render_service.GetBuffer(to_write) }
                        .map_err(|e| format!("render get buffer: {}", err_text(&e)))?;
                    // Hot path: fixed canonical format, no allocation.
                    for s in 0..to_write as usize * channels {
                        // SAFETY: in/out buffers hold at least to_write x
                        // channels samples for the duration of this packet.
                        let x = unsafe { *(data_ptr.add(s * 2) as *const i16) as f32 / 32768.0 };
                        recent_peak = recent_peak.max(x.abs());
                        let y = crate::audio::apply_limiter(x, gain);
                        unsafe {
                            *(out_ptr.add(s * 2) as *mut i16) =
                                (y.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                        }
                    }
                    unsafe {
                        render_service
                            .ReleaseBuffer(to_write, 0)
                            .map_err(|e| format!("render release: {}", err_text(&e)))?;
                    }
                }
                frames_captured += frames as u64;
            }
            unsafe {
                capture_service
                    .ReleaseBuffer(frames)
                    .map_err(|e| format!("capture release: {}", err_text(&e)))?;
            }
            packet_frames = unsafe { capture_service.GetNextPacketSize() }
                .map_err(|e| format!("capture packet size: {}", err_text(&e)))?;
        }

        if last_report.elapsed() >= Duration::from_secs(5) {
            println!(
                "boost stats: gain={current_gain:.2}x peak_recent={recent_peak:.3} frames_captured={frames_captured} dropped={dropped_frames}"
            );
            recent_peak = 0.0;
            last_report = Instant::now();
        }
        if packet_frames == 0 {
            thread::sleep(Duration::from_millis(3));
        }
    }

    println!(
        "boost pipeline: stopped (frames_captured={frames_captured} dropped={dropped_frames})"
    );
    let _ = capture_client;
    Ok(())
}
