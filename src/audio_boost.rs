//! 101%..=200% boost worker (Sprint 4 VB-Cable routing; Sprint 5b
//! process-loopback mode, ADR-010/011/013).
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

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{IUnknown, Interface, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl2,
    IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    DEVICE_STATE_ACTIVE, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0_0};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoUninitialize, BLOB, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
};
use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR};

const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
const CABLE_INPUT_NAME: &str = "CABLE Input";
/// Session ducking factor for process-loopback mode (ADR-013): other apps
/// are ducked to 1%, the gain stage compensates ÷DUCK_FACTOR.
const DUCK_FACTOR: f32 = 0.01;
/// Engagement ramp: compensation gain reaches full ÷DUCK_FACTOR over this
/// window (exponential), avoiding the mid-packet crunch heard in spikes.
const ENGAGEMENT_RAMP: Duration = Duration::from_millis(100);

/// Which capture route the worker uses above 100%.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoostMode {
    VbCable,
    ProcessLoopback,
}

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
    /// Live routing mode (0 = VbCable, 1 = ProcessLoopback); tray toggle
    /// flips it and the worker picks it up on the next pipeline entry.
    mode: AtomicU8,
}

impl SharedAudioState {
    pub fn new(target_volume_pct: u32) -> Self {
        Self {
            target_volume_pct: AtomicU32::new(target_volume_pct),
            boost_active: AtomicBool::new(false),
            running: AtomicBool::new(true),
            endpoint_lock: Mutex::new(()),
            mode: AtomicU8::new(0),
        }
    }

    pub fn set_mode(&self, mode: BoostMode) {
        self.mode.store(
            u8::from(mode == BoostMode::ProcessLoopback),
            Ordering::Release,
        );
    }

    pub fn mode(&self) -> BoostMode {
        if self.mode.load(Ordering::Acquire) == 1 {
            BoostMode::ProcessLoopback
        } else {
            BoostMode::VbCable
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
    mode: BoostMode,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        // SAFETY (COM): this thread touches COM only between this init and
        // the matching uninitialise at the bottom of the thread body.
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if com_hr.is_err() {
            logln!(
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
                logln!("boost worker: MMCSS 'Pro Audio' registered (task {task_index})");
                Some(handle)
            }
            Err(e) => {
                logln!(
                    "boost worker: MMCSS registration failed ({e}); continuing without elevation"
                );
                None
            }
        };

        state.set_mode(mode);
        while state.running.load(Ordering::Acquire) {
            let vol = state.target_volume_pct();
            if vol <= crate::audio::MAX_NATIVE_VOLUME_PCT {
                state.boost_active.store(false, Ordering::Release);
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            state.boost_active.store(true, Ordering::Release);
            let pipeline_started = Instant::now();
            let pipeline_result = match state.mode() {
                BoostMode::VbCable => run_boost_pipeline(&state, &output_device),
                BoostMode::ProcessLoopback => run_loopback_pipeline(&state, &output_device),
            };
            match pipeline_result {
                Ok(()) => {
                    // Normal exit: target dropped to ≤100% or shutdown.
                }
                Err(msg) => {
                    if msg.contains("88890004") {
                        // AUDCLNT_E_DEVICE_INVALIDATED: endpoint went away
                        // (unplug/default switch/sleep). Drop + rebind next loop.
                        logln!("boost pipeline: device invalidated - rebinding on retry");
                    }
                    logln!("boost pipeline error: {msg}");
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
        logln!("boost worker: stopped");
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
        logln!(
            "boost: warning — default output is '{default_name}', not '{CABLE_INPUT_NAME}'. \
             Apps must play to {CABLE_INPUT_NAME} (or be routed there) for boosted capture; \
             direct-to-cable sources are unaffected."
        );
    }
    logln!(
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
    logln!("boost pipeline: started (canonical PCM16 {SAMPLE_RATE} Hz stereo)");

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

fn enumerate_render_endpoints(
    enumerator: &IMMDeviceEnumerator,
) -> Result<Vec<NamedEndpoint>, String> {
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
    Ok(endpoints)
}

/// Pick the physical render endpoint: explicit `output_device` pin wins,
/// else the default endpoint unless it is virtual, else the first
/// non-virtual active endpoint. Returns (endpoint, default_name).
fn pick_render_endpoint(
    enumerator: &IMMDeviceEnumerator,
    endpoints: &mut Vec<NamedEndpoint>,
    output_device: &str,
) -> Result<(NamedEndpoint, String), String> {
    let default_device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("default endpoint: {}", err_text(&e)))?;
    let default_name = friendly_name(&default_device);
    if !output_device.is_empty() {
        let index = endpoints
            .iter()
            .position(|e| e.name == output_device)
            .ok_or_else(|| {
                format!(
                    "output_device '{output_device}' (from config.toml) not found among active endpoints"
                )
            })?;
        return Ok((endpoints.swap_remove(index), default_name));
    }
    if !is_virtual_endpoint(&default_name) {
        return Ok((
            NamedEndpoint {
                name: default_name.clone(),
                device: default_device,
            },
            default_name,
        ));
    }
    let index = endpoints
        .iter()
        .position(|e| !is_virtual_endpoint(&e.name))
        .ok_or_else(|| {
            "no physical (non-virtual) render endpoint available for boosted output".to_string()
        })?;
    Ok((endpoints.swap_remove(index), default_name))
}

fn select_endpoints(
    enumerator: &IMMDeviceEnumerator,
    output_device: &str,
) -> Result<(IMMDevice, IMMDevice, String, String, String), String> {
    let mut endpoints = enumerate_render_endpoints(enumerator)?;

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
    let (render, default_name) = pick_render_endpoint(enumerator, &mut endpoints, output_device)?;

    Ok((
        capture.device,
        render.device,
        capture.name,
        render.name,
        default_name,
    ))
}

// ---------------------------------------------------------------------------
// Process-loopback mode (Sprint 5b, ADR-010/012/013): capture everything
// except our own process tree, duck other sessions to DUCK_FACTOR (the tap
// is post-session-gain, so capture scales too), compensate ÷DUCK_FACTOR in
// the gain stage with an engagement ramp. Sessions are restored exactly
// once, after clients stop. VB mode above remains the fallback route.
// ---------------------------------------------------------------------------

fn float_format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: CHANNELS,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// Shared state for the activation completion handler. The callback runs on
/// a system MTA worker thread and extracts the result there (calling
/// GetActivateResult from the activating thread before completion returns
/// RPC_E_WRONG_THREAD — observed in the Sprint 3 spike).
struct ActivationShared {
    completed: AtomicBool,
    result: Mutex<ActivationOutcome>,
}

#[derive(Default)]
struct ActivationOutcome {
    hr: Option<i32>,
    interface: Option<SendIUnknown>,
}

/// `IUnknown` is not `Send`/`Sync` in windows-core 0.101 (raw NonNull), but
/// the activated audio client is a system MTA object handed between MTA
/// threads. This wrapper is only ever touched under the outcome mutex.
struct SendIUnknown(Option<IUnknown>);
unsafe impl Send for SendIUnknown {}
unsafe impl Sync for SendIUnknown {}

#[windows::core::implement(IActivateAudioInterfaceCompletionHandler)]
struct CompletionHandlerState {
    shared: Arc<ActivationShared>,
}

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl
    for CompletionHandlerState_Impl
{
    fn ActivateCompleted(
        &self,
        operation: windows::core::Ref<
            windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation,
        >,
    ) -> windows::core::Result<()> {
        let mut outcome = self
            .shared
            .result
            .lock()
            .expect("activation mutex poisoned");
        match operation.as_ref() {
            Some(operation) => {
                let mut result_hr = windows::core::HRESULT::default();
                let mut unknown: Option<IUnknown> = None;
                match unsafe {
                    operation.GetActivateResult(
                        std::ptr::addr_of_mut!(result_hr),
                        std::ptr::addr_of_mut!(unknown),
                    )
                } {
                    Ok(()) => {
                        outcome.hr = Some(result_hr.0);
                        outcome.interface = unknown.map(|u| SendIUnknown(Some(u)));
                    }
                    Err(e) => {
                        outcome.hr = Some(e.code().0);
                    }
                }
            }
            None => {
                outcome.hr = Some(0x8000_0057_u32 as i32); // E_INVALIDARG bits (null operation)
            }
        }
        drop(outcome);
        self.shared.completed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// Activate a process-loopback capture client excluding our own PID tree.
/// Spike-proven sequence (ADR-010): handler required (null → E_INVALIDARG),
/// `VAD\Process_Loopback` interface path, VT_BLOB params in CoTaskMem memory
/// that the caller must **not** free (API takes ownership; freeing corrupts).
fn activate_process_loopback_client() -> Result<IAudioClient, String> {
    let own_pid = std::process::id();
    let mut wide: Vec<u16> = "VAD\\Process_Loopback".encode_utf16().collect();
    wide.push(0);

    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: windows::Win32::Media::Audio::AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: own_pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob_size = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32;
    let blob_ptr = unsafe { CoTaskMemAlloc(blob_size as usize) as *mut u8 };
    if blob_ptr.is_null() {
        return Err("loopback activation blob allocation failed".to_string());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(&raw const params as *const u8, blob_ptr, blob_size as usize);
    }
    let mut prop = PROPVARIANT::default();
    unsafe {
        let inner = &raw mut prop as *mut PROPVARIANT_0_0;
        (*inner).vt = VT_BLOB;
        (*inner).Anonymous.blob = BLOB {
            cbSize: blob_size,
            pBlobData: blob_ptr,
        };
    }

    let shared = Arc::new(ActivationShared {
        completed: AtomicBool::new(false),
        result: Mutex::new(ActivationOutcome::default()),
    });
    let handler_object = windows::core::ComObject::new(CompletionHandlerState {
        shared: Arc::clone(&shared),
    });
    let completion_handler: IActivateAudioInterfaceCompletionHandler =
        handler_object.to_interface();

    let _operation = unsafe {
        ActivateAudioInterfaceAsync(
            PCWSTR(wide.as_ptr()),
            &<IAudioClient as Interface>::IID,
            Some(&prop),
            &completion_handler,
        )
        .map_err(|e| format!("loopback activation: {}", err_text(&e)))?
    };
    // NOTE: blob_ptr intentionally not freed (ownership transferred, ADR-010).

    for _ in 0..500 {
        if shared.completed.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !shared.completed.load(Ordering::SeqCst) {
        return Err("loopback activation timed out after 5s (handler never called)".to_string());
    }
    let mut outcome = shared.result.lock().expect("activation mutex poisoned");
    if !outcome
        .hr
        .is_some_and(|h| windows::core::HRESULT(h).is_ok())
    {
        return Err(format!(
            "loopback activation result hr={:?}",
            outcome.hr.map(|h| format!("0x{h:08X}"))
        ));
    }
    let Some(SendIUnknown(Some(activated))) = outcome.interface.take() else {
        return Err("loopback activation returned no interface".to_string());
    };
    drop(outcome);
    activated
        .cast::<IAudioClient>()
        .map_err(|e| format!("loopback cast to IAudioClient: {}", err_text(&e)))
}

struct TrackedSession {
    pid: u32,
    volume: ISimpleAudioVolume,
    was_volume: f32,
    was_muted: bool,
}

/// Enumerate sessions on `device` with their current volume/mute. Entries
/// are snapshots: `was_*` must be recorded before any ducking of that pid
/// (restore correctness, ADR-013) — callers must not re-add a pid that is
/// already tracked.
fn collect_sessions(device: &IMMDevice) -> Result<Vec<TrackedSession>, String> {
    let manager: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("session manager: {}", err_text(&e)))?;
    let enumerator = unsafe { manager.GetSessionEnumerator() }
        .map_err(|e| format!("session enumerator: {}", err_text(&e)))?;
    let count =
        unsafe { enumerator.GetCount() }.map_err(|e| format!("session count: {}", err_text(&e)))?;
    let mut entries = Vec::new();
    for i in 0..count {
        let control = match unsafe { enumerator.GetSession(i) } {
            Ok(c) => c,
            Err(_) => continue,
        };
        let pid = control
            .cast::<IAudioSessionControl2>()
            .and_then(|c2| unsafe { c2.GetProcessId() })
            .unwrap_or(0);
        let volume: ISimpleAudioVolume = match control.cast() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let level = unsafe { volume.GetMasterVolume() }.unwrap_or(1.0);
        let muted = unsafe { volume.GetMute() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        entries.push(TrackedSession {
            pid,
            volume,
            was_volume: if level >= 0.0 { level } else { 1.0 },
            was_muted: muted,
        });
    }
    Ok(entries)
}

/// Ramp a session's volume exponentially (constant dB/s) over ~30 ms.
/// Instant volume steps on playing audio click/crunch (heard in spikes);
/// a short ramp makes engage/disengage transitions clean.
fn ramp_session_volume(session: &TrackedSession, from: f32, to: f32) {
    const STEPS: u32 = 10;
    for i in 1..=STEPS {
        let p = i as f32 / STEPS as f32;
        let vol = if from > 0.0 && to > 0.0 {
            from * (to / from).powf(p)
        } else {
            from + (to - from) * p
        }
        .clamp(0.0, 1.0);
        if let Err(e) = unsafe { session.volume.SetMasterVolume(vol, std::ptr::null()) } {
            logln!(
                "loopback: volume ramp pid={} failed: {}",
                session.pid,
                err_text(&e)
            );
            return;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
}

fn duck_one(session: &TrackedSession) {
    let target = (session.was_volume * DUCK_FACTOR).clamp(0.0, 1.0);
    ramp_session_volume(session, session.was_volume, target);
}

/// Duck every tracked session except our own PID. Returns ducked count.
fn duck_tracked(sessions: &[TrackedSession], own_pid: u32) -> usize {
    let mut count = 0;
    for s in sessions {
        if s.pid != own_pid {
            duck_one(s);
            count += 1;
        }
    }
    count
}

/// Collect sessions again and duck only pids not yet tracked (mid-run
/// launches). Returns how many new sessions were ducked.
fn duck_new_sessions(device: &IMMDevice, tracked: &mut Vec<TrackedSession>, own_pid: u32) -> usize {
    let fresh = match collect_sessions(device) {
        Ok(f) => f,
        Err(e) => {
            logln!("loopback: re-duck collect failed: {e}");
            return 0;
        }
    };
    let mut added = 0;
    for entry in fresh {
        if entry.pid != own_pid && !tracked.iter().any(|s| s.pid == entry.pid) {
            duck_one(&entry);
            tracked.push(entry);
            added += 1;
        }
    }
    if added > 0 {
        logln!("loopback: ducked {added} new session(s) launched mid-boost");
    }
    added
}

/// Restore every tracked session to its recorded original volume/mute.
fn restore_tracked(sessions: &[TrackedSession], own_pid: u32) -> usize {
    let mut count = 0;
    for s in sessions {
        if s.pid != own_pid {
            ramp_session_volume(s, s.was_volume * DUCK_FACTOR, s.was_volume);
            let _ = unsafe { s.volume.SetMute(s.was_muted, std::ptr::null()) };
            count += 1;
        }
    }
    count
}

fn run_loopback_pipeline(state: &SharedAudioState, output_device: &str) -> Result<(), String> {
    let own_pid = std::process::id();
    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|e| format!("enumerator: {}", err_text(&e)))?
    };
    let default_device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| format!("default endpoint: {}", err_text(&e)))?;

    // Duck first (ADR-013 engagement ordering): direct audio drops before
    // any boosted audio starts, so there is no double-onset overlap.
    let mut tracked = collect_sessions(&default_device)?;
    let ducked = duck_tracked(&tracked, own_pid);
    logln!(
        "loopback pipeline: ducked {ducked} session(s) to {:.0}%",
        DUCK_FACTOR * 100.0
    );

    let result = (|| -> Result<(), String> {
        let capture_client = activate_process_loopback_client()?;
        let mut endpoints = enumerate_render_endpoints(&enumerator)?;
        let (render_endpoint, _default_name) =
            pick_render_endpoint(&enumerator, &mut endpoints, output_device)?;
        logln!(
            "loopback pipeline: capture='process-loopback (exclude own pid {own_pid})' render='{}'",
            render_endpoint.name
        );

        let format = float_format();
        let capture_flags = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            capture_client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, capture_flags, 0, 0, &format, None)
                .map_err(|e| format!("loopback capture initialize: {}", err_text(&e)))?;
        }
        let render_client: IAudioClient =
            unsafe { render_endpoint.device.Activate(CLSCTX_ALL, None) }
                .map_err(|e| format!("loopback render activate: {}", err_text(&e)))?;
        let render_flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            render_client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, render_flags, 0, 0, &format, None)
                .map_err(|e| format!("loopback render initialize: {}", err_text(&e)))?;
        }
        let capture_service: IAudioCaptureClient = unsafe { capture_client.GetService() }
            .map_err(|e| format!("loopback capture service: {}", err_text(&e)))?;
        let render_service: IAudioRenderClient = unsafe { render_client.GetService() }
            .map_err(|e| format!("loopback render service: {}", err_text(&e)))?;
        let render_buffer_frames = unsafe { render_client.GetBufferSize() }
            .map_err(|e| format!("loopback render buffer size: {}", err_text(&e)))?;
        unsafe {
            capture_client
                .Start()
                .map_err(|e| format!("loopback capture start: {}", err_text(&e)))?;
            render_client
                .Start()
                .map_err(|e| format!("loopback render start: {}", err_text(&e)))?;
        }
        logln!("loopback pipeline: started (float32 {SAMPLE_RATE} Hz stereo, engagement ramp {ENGAGEMENT_RAMP:?})");

        let loop_result = loopback_sample_loop(
            state,
            &capture_client,
            &capture_service,
            &render_client,
            &render_service,
            render_buffer_frames,
            &default_device,
            &mut tracked,
            own_pid,
            &enumerator,
            &render_endpoint.name,
            !output_device.is_empty(),
        );
        let _ = unsafe { capture_client.Stop() };
        let _ = unsafe { render_client.Stop() };
        loop_result
    })();

    let restored = restore_tracked(&tracked, own_pid);
    logln!("loopback pipeline: sessions restored ({restored})");
    result
}

#[allow(clippy::too_many_arguments)]
fn loopback_sample_loop(
    state: &SharedAudioState,
    capture_client: &IAudioClient,
    capture_service: &IAudioCaptureClient,
    render_client: &IAudioClient,
    render_service: &IAudioRenderClient,
    render_buffer_frames: u32,
    default_device: &IMMDevice,
    tracked: &mut Vec<TrackedSession>,
    own_pid: u32,
    enumerator: &IMMDeviceEnumerator,
    render_name: &str,
    output_pinned: bool,
) -> Result<(), String> {
    let channels = CHANNELS as usize;
    let loop_started = Instant::now();
    let mut last_reduck = Instant::now();
    let mut frames_captured: u64 = 0;
    let mut dropped_frames: u64 = 0;
    let mut recent_peak_comp: f32 = 0.0;
    let mut last_report = Instant::now();
    let mut current_desired = crate::audio::boost_gain(state.target_volume_pct());

    while state.running.load(Ordering::Acquire)
        && state.target_volume_pct() > crate::audio::MAX_NATIVE_VOLUME_PCT
    {
        let desired_gain = crate::audio::boost_gain(state.target_volume_pct());
        if desired_gain != current_desired {
            logln!(
                "loopback: gain {current_desired:.2}x -> {desired_gain:.2}x (target {}%)",
                state.target_volume_pct()
            );
            current_desired = desired_gain;
        }
        // Engagement ramp: compensation grows exponentially (constant dB/s)
        // from x1 to x(1/DUCK_FACTOR) over ENGAGEMENT_RAMP (ADR-013).
        let progress =
            (loop_started.elapsed().as_secs_f32() / ENGAGEMENT_RAMP.as_secs_f32()).clamp(0.0, 1.0);
        let effective_gain = desired_gain * (1.0 / DUCK_FACTOR).powf(progress);

        let mut packet_frames = unsafe { capture_service.GetNextPacketSize() }
            .map_err(|e| format!("loopback capture packet size: {}", err_text(&e)))?;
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
                    .map_err(|e| format!("loopback capture get buffer: {}", err_text(&e)))?;
            }
            if frames > 0 && !data_ptr.is_null() {
                let padding = unsafe { render_client.GetCurrentPadding() }.unwrap_or(0);
                let free = render_buffer_frames.saturating_sub(padding);
                let to_write = frames.min(free);
                if frames > to_write {
                    dropped_frames += (frames - to_write) as u64;
                }
                if to_write > 0 {
                    let out_ptr = unsafe { render_service.GetBuffer(to_write) }
                        .map_err(|e| format!("loopback render get buffer: {}", err_text(&e)))?;
                    // Hot path: fixed float format, no allocation.
                    for s in 0..to_write as usize * channels {
                        // SAFETY: both buffers hold at least to_write x
                        // channels float samples for this packet.
                        let x = unsafe { *(data_ptr.add(s * 4) as *const f32) };
                        recent_peak_comp = recent_peak_comp.max((x * effective_gain).abs());
                        let y = crate::audio::apply_limiter(x, effective_gain);
                        unsafe {
                            *(out_ptr.add(s * 4) as *mut f32) = y;
                        }
                    }
                    unsafe {
                        render_service
                            .ReleaseBuffer(to_write, 0)
                            .map_err(|e| format!("loopback render release: {}", err_text(&e)))?;
                    }
                }
                frames_captured += frames as u64;
            }
            unsafe {
                capture_service
                    .ReleaseBuffer(frames)
                    .map_err(|e| format!("loopback capture release: {}", err_text(&e)))?;
            }
            packet_frames = unsafe { capture_service.GetNextPacketSize() }
                .map_err(|e| format!("loopback capture packet size: {}", err_text(&e)))?;
        }

        if last_report.elapsed() >= Duration::from_secs(5) {
            logln!(
                "boost(loopback) stats: gain={current_desired:.2}x eff_gain={effective_gain:.1}x peak_recent_comp={recent_peak_comp:.3} frames_captured={frames_captured} dropped={dropped_frames}"
            );
            recent_peak_comp = 0.0;
            last_report = Instant::now();
            // Follow default-output changes (Sprint 8 hardening, found by
            // unplug test): if the user replugged/switched devices, rebind
            // so boosted audio lands on the current default again instead
            // of staying on a stale endpoint. Pinned output_device opts out.
            if !output_pinned {
                if let Ok(default_dev) =
                    unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                {
                    let default_name = friendly_name(&default_dev);
                    if default_name != render_name && !is_virtual_endpoint(&default_name) {
                        return Err(format!(
                            "default output changed '{render_name}' -> '{default_name}'; rebinding"
                        ));
                    }
                }
            }
        }
        if packet_frames == 0 {
            if last_reduck.elapsed() >= Duration::from_secs(1) {
                duck_new_sessions(default_device, tracked, own_pid);
                last_reduck = Instant::now();
            }
            thread::sleep(Duration::from_millis(3));
        }
    }

    logln!(
        "boost(loopback) pipeline: stopped (frames_captured={frames_captured} dropped={dropped_frames})"
    );
    let _ = capture_client;
    Ok(())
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
            logln!(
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
            logln!(
                "boost stats: gain={current_gain:.2}x peak_recent={recent_peak:.3} frames_captured={frames_captured} dropped={dropped_frames}"
            );
            recent_peak = 0.0;
            last_report = Instant::now();
        }
        if packet_frames == 0 {
            thread::sleep(Duration::from_millis(3));
        }
    }

    logln!("boost pipeline: stopped (frames_captured={frames_captured} dropped={dropped_frames})");
    let _ = capture_client;
    Ok(())
}
