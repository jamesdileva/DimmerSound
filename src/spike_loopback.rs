//! Sprint 3 spike: Process Loopback validation harness (branch-only,
//! may be promoted as the Sprint 4 basis or archived — see ADR-010).
//!
//! Usage: `DimmerSound --loopback-spike [--seconds N] [--render] [--mute-others] [--gain F]`
//!
//! Evidence runs:
//! - A: capture-only while an external process plays a tone (RMS must rise).
//! - B: capture + boosted render; after the external tone stops the capture
//!   must go silent (own rendered output excluded => no feedback).
//! - C: capture with other sessions muted; capture level must survive
//!   (loopback tap is pre-mute => session-mute isolation is viable).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{Error as WinError, IUnknown, Interface, PCWSTR};
use windows::Win32::Media::Audio::{
    eConsole, eRender, ActivateAudioInterfaceAsync, IActivateAudioInterfaceCompletionHandler,
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IAudioSessionControl,
    IAudioSessionControl2, IAudioSessionEnumerator, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0_0};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, BLOB, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VT_BLOB;

/// Canonical spike format: the process-loopback virtual device has no mix
/// format, so (like Microsoft's sample) we pick PCM16 stereo and let
/// AUTOCONVERTPCM + SRC_DEFAULT_QUALITY resample the engine into it.
const SPIKE_SAMPLE_RATE: u32 = 48_000;
const SPIKE_CHANNELS: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleKind {
    // Retained for the Sprint 4 float-PCM endpoint path; spike uses Int16.
    #[allow(dead_code)]
    Float32,
    Int16,
}

/// Shared state for the activation completion handler. The callback runs on
/// a system MTA worker thread and extracts the result there (calling
/// GetActivateResult from the activating thread before completion returns
/// RPC_E_WRONG_THREAD — observed in the spike); main thread just waits.
struct ActivationShared {
    completed: AtomicBool,
    result: std::sync::Mutex<ActivationOutcome>,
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
        println!("SPIKE_HANDLER_CALLED");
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
                outcome.hr = Some(0x8000_0057_u32 as i32); // E_INVALIDARG as raw bits, spike-only path
            }
        }
        drop(outcome);
        self.shared.completed.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn err_text(e: &WinError) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0 as u32)
}

struct SessionEntry {
    pid: u32,
    volume: ISimpleAudioVolume,
    was_muted: bool,
    was_volume: f32,
}

#[derive(Debug, Clone, Copy)]
enum SessionAction {
    Mute,
    Duck(f32),
}

struct RenderCtx {
    client: IAudioClient,
    service: IAudioRenderClient,
    buffer_frames: u32,
    kind: SampleKind,
}

#[derive(Default)]
struct Bucket {
    frames: u64,
    total_samples: u64,
    nonzero_samples: u64,
    peak: f32,
    sum_sq: f64,
    dropped_frames: u64,
}

impl Bucket {
    fn report(&self, start: f64, end: f64, effective_gain: f32) {
        let total = self.total_samples.max(1) as f64;
        let rms = (self.sum_sq / total).sqrt();
        let nonzero_pct = self.nonzero_samples as f64 / total * 100.0;
        println!(
            "SPIKE_BUCKET t=[{start:.1}..{end:.1}) frames={} peak={:.4} rms={rms:.5} comp_rms={:.5} eff_gain={effective_gain:.2} nonzero={nonzero_pct:.1}% dropped={}",
            self.frames,
            self.peak,
            rms * f64::from(effective_gain),
            self.dropped_frames
        );
    }
}

/// SAFETY (callers): `base` points at `idx`-addressable samples within a
/// live WASAPI packet buffer owned by the caller for the call duration.
unsafe fn read_sample(base: *const u8, idx: usize, kind: SampleKind) -> f32 {
    unsafe {
        match kind {
            SampleKind::Float32 => *(base.add(idx * 4) as *const f32),
            SampleKind::Int16 => *(base.add(idx * 2) as *const i16) as f32 / 32768.0,
        }
    }
}

/// SAFETY (callers): `base` points at `idx`-addressable samples within a
/// live render buffer obtained via GetBuffer for the call duration.
unsafe fn write_sample(base: *mut u8, idx: usize, value: f32, kind: SampleKind) {
    unsafe {
        match kind {
            SampleKind::Float32 => *(base.add(idx * 4) as *mut f32) = value,
            SampleKind::Int16 => {
                *(base.add(idx * 2) as *mut i16) = (value.clamp(-1.0, 1.0) * 32767.0).round() as i16
            }
        }
    }
}

fn collect_sessions(device: &IMMDevice) -> windows::core::Result<Vec<SessionEntry>> {
    let manager: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None)? };
    let enumerator: IAudioSessionEnumerator = unsafe { manager.GetSessionEnumerator()? };
    let count = unsafe { enumerator.GetCount()? };
    let mut entries = Vec::new();
    for i in 0..count {
        let control: IAudioSessionControl = match unsafe { enumerator.GetSession(i) } {
            Ok(c) => c,
            Err(e) => {
                println!("SPIKE_SESSION index={i} error={}", err_text(&e));
                continue;
            }
        };
        let pid = control
            .cast::<IAudioSessionControl2>()
            .and_then(|c2| unsafe { c2.GetProcessId() })
            .unwrap_or(0);
        let volume: ISimpleAudioVolume = match control.cast() {
            Ok(v) => v,
            Err(e) => {
                println!(
                    "SPIKE_SESSION index={i} pid={pid} no ISimpleAudioVolume: {}",
                    err_text(&e)
                );
                continue;
            }
        };
        let level = unsafe { volume.GetMasterVolume() }.unwrap_or(-1.0);
        let muted = unsafe { volume.GetMute() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        println!("SPIKE_SESSION index={i} pid={pid} volume={level:.2} muted={muted}");
        entries.push(SessionEntry {
            pid,
            volume,
            was_muted: muted,
            was_volume: if level >= 0.0 { level } else { 1.0 },
        });
    }
    Ok(entries)
}

fn parse_seconds(args: &[String]) -> u64 {
    args.windows(2)
        .find(|w| w[0] == "--seconds")
        .and_then(|w| w[1].parse::<u64>().ok())
        .unwrap_or(8)
        .clamp(1, 30)
}

fn parse_gain(args: &[String]) -> f32 {
    args.windows(2)
        .find(|w| w[0] == "--gain")
        .and_then(|w| w[1].parse::<f32>().ok())
        .filter(|g| g.is_finite())
        .unwrap_or(1.5)
        .clamp(0.0, 2.0)
}

fn parse_mute_delay_ms(args: &[String]) -> u64 {
    args.windows(2)
        .find(|w| w[0] == "--mute-delay-ms")
        .and_then(|w| w[1].parse::<u64>().ok())
        .unwrap_or(0)
}

fn canonical_format(float_format: bool) -> (WAVEFORMATEX, SampleKind) {
    if float_format {
        (
            WAVEFORMATEX {
                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                nChannels: SPIKE_CHANNELS,
                nSamplesPerSec: SPIKE_SAMPLE_RATE,
                nAvgBytesPerSec: SPIKE_SAMPLE_RATE * 8,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            },
            SampleKind::Float32,
        )
    } else {
        (
            WAVEFORMATEX {
                wFormatTag: 1,
                nChannels: SPIKE_CHANNELS,
                nSamplesPerSec: SPIKE_SAMPLE_RATE,
                nAvgBytesPerSec: SPIKE_SAMPLE_RATE * 4,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            },
            SampleKind::Int16,
        )
    }
}

fn parse_duck_factor(args: &[String]) -> Option<f32> {
    args.windows(2)
        .find(|w| w[0] == "--duck-others")
        .and_then(|w| w[1].parse::<f32>().ok())
        .filter(|f| f.is_finite())
        .map(|f| f.clamp(0.0, 1.0))
}

/// Run the spike. Exit codes: 0 = loop completed, 2 = activate/init failed,
/// 3 = runtime stream error.
pub fn run(args: &[String]) -> i32 {
    let seconds = parse_seconds(args);
    let gain = parse_gain(args);
    let want_render = args.iter().any(|a| a == "--render");
    let want_mute = args.iter().any(|a| a == "--mute-others");
    let mute_delay_ms = parse_mute_delay_ms(args);
    let duck = parse_duck_factor(args);
    let float_format = args.iter().any(|a| a == "--float-format");
    println!(
        "SPIKE_START seconds={seconds} render={want_render} mute_others={want_mute} gain={gain} mute_delay_ms={mute_delay_ms} duck={duck:?} float={float_format} pid={}",
        std::process::id()
    );

    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if com_hr.is_err() {
        println!("SPIKE_FAIL step=com_init hr=0x{:08X}", com_hr.0 as u32);
        return 2;
    }
    let code = run_inner(
        seconds,
        gain,
        want_render,
        want_mute,
        mute_delay_ms,
        duck,
        float_format,
    );
    unsafe { CoUninitialize() };
    code
}

fn run_inner(
    seconds: u64,
    gain: f32,
    want_render: bool,
    want_mute: bool,
    mute_delay_ms: u64,
    duck: Option<f32>,
    float_format: bool,
) -> i32 {
    let own_pid = std::process::id();

    // --- Default render device + its interface path ---
    let device: IMMDevice = (|| -> windows::core::Result<IMMDevice> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
        }
    })()
    .unwrap_or_else(|e| {
        println!("SPIKE_FAIL step=default_device err={}", err_text(&e));
        std::process::exit(2);
    });
    let device_id_pwstr = match unsafe { device.GetId() } {
        Ok(p) => p,
        Err(e) => {
            println!("SPIKE_FAIL step=device_id err={}", err_text(&e));
            return 2;
        }
    };
    let device_id = match unsafe { device_id_pwstr.to_string() } {
        Ok(s) => s,
        Err(e) => {
            println!("SPIKE_FAIL step=device_id_to_string err={e}");
            return 2;
        }
    };
    unsafe { CoTaskMemFree(Some(device_id_pwstr.0.cast::<std::ffi::c_void>())) };
    println!("SPIKE_DEVICE id={device_id}");
    // Process loopback activates against the VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK
    // interface path, not the endpoint id (Microsoft ApplicationLoopback sample).
    let device_id_wide: Vec<u16> = {
        let mut v: Vec<u16> = "VAD\\Process_Loopback".encode_utf16().collect();
        v.push(0);
        v
    };

    // --- Process-loopback activation params (VT_BLOB) ---
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: windows::Win32::Media::Audio::AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: own_pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    // Canonical sample pattern: blob data in CoTaskMem memory (freed by us
    // right after the synchronous Activate call returns).
    let blob_size = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32;
    let blob_ptr =
        unsafe { windows::Win32::System::Com::CoTaskMemAlloc(blob_size as usize) as *mut u8 };
    if blob_ptr.is_null() {
        println!("SPIKE_FAIL step=blob_alloc");
        return 2;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(&raw const params as *const u8, blob_ptr, blob_size as usize);
    }
    let mut prop = PROPVARIANT::default();
    unsafe {
        // PROPVARIANT's first field is the inner struct; write through it.
        let inner = &raw mut prop as *mut PROPVARIANT_0_0;
        (*inner).vt = VT_BLOB;
        (*inner).Anonymous.blob = BLOB {
            cbSize: blob_size,
            pBlobData: blob_ptr,
        };
        let prop_bytes = std::slice::from_raw_parts(&raw const prop as *const u8, 24);
        let params_bytes = std::slice::from_raw_parts(blob_ptr, blob_size as usize);
        println!(
            "SPIKE_PROP_DUMP vt={} cbSize={blob_size} blob_ptr={blob_ptr:p} prop_hex={} params_hex={}",
            (*inner).vt.0,
            prop_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            params_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
    }

    let activation_shared = Arc::new(ActivationShared {
        completed: AtomicBool::new(false),
        result: std::sync::Mutex::new(ActivationOutcome::default()),
    });
    let handler_object = windows::core::ComObject::new(CompletionHandlerState {
        shared: Arc::clone(&activation_shared),
    });
    let completion_handler: IActivateAudioInterfaceCompletionHandler =
        handler_object.to_interface();

    let _operation = match unsafe {
        ActivateAudioInterfaceAsync(
            PCWSTR(device_id_wide.as_ptr()),
            &<IAudioClient as Interface>::IID,
            Some(&prop),
            &completion_handler,
        )
    } {
        Ok(op) => op,
        Err(e) => {
            println!("SPIKE_FAIL step=activate_async err={}", err_text(&e));
            // NOTE: no free here — hypothesis: the API takes ownership of the
            // VT_BLOB data and clears it (our earlier free double-freed).
            return 2;
        }
    };
    std::hint::black_box(&params);
    println!("SPIKE_ACTIVATE_ASYNC ok (handler registered; polling GetActivateResult)");

    // `_operation` stays alive in this scope until the callback has fired.
    for _attempt in 0..500 {
        if activation_shared.completed.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !activation_shared.completed.load(Ordering::SeqCst) {
        println!("SPIKE_FAIL step=activate_result timeout after 5s (handler never called?)");
        return 2;
    }
    let mut outcome = activation_shared
        .result
        .lock()
        .expect("activation mutex poisoned");
    if !outcome
        .hr
        .is_some_and(|h| windows::core::HRESULT(h).is_ok())
    {
        println!(
            "SPIKE_FAIL step=activate_result hr={:?}",
            outcome.hr.map(|h| format!("0x{h:08X}"))
        );
        return 2;
    }
    let Some(SendIUnknown(Some(activated))) = outcome.interface.take() else {
        println!("SPIKE_FAIL step=activate_result no interface returned");
        return 2;
    };
    drop(outcome);
    let capture_client: IAudioClient = match activated.cast() {
        Ok(c) => c,
        Err(e) => {
            println!("SPIKE_FAIL step=cast_iaudioclient err={}", err_text(&e));
            return 2;
        }
    };
    println!("SPIKE_ACTIVATE ok (IAudioClient obtained)");

    // --- Capture format + init (explicit format; virtual device has no mix format) ---
    let (capture_format, capture_kind) = canonical_format(float_format);
    let channels = SPIKE_CHANNELS as usize;
    let (cap_tag, cap_bits) = (capture_format.wFormatTag, capture_format.wBitsPerSample);
    println!(
        "SPIKE_CAPTURE_FORMAT tag={cap_tag} channels={channels} rate={SPIKE_SAMPLE_RATE} bits={cap_bits} kind={capture_kind:?}"
    );
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if let Err(e) = unsafe {
        capture_client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &capture_format, None)
    } {
        println!("SPIKE_FAIL step=capture_initialize err={}", err_text(&e));
        return 2;
    }

    let capture_service: IAudioCaptureClient = match unsafe { capture_client.GetService() } {
        Ok(s) => s,
        Err(e) => {
            println!("SPIKE_FAIL step=capture_service err={}", err_text(&e));
            return 2;
        }
    };
    let capture_frames = unsafe { capture_client.GetBufferSize() }.unwrap_or(0);
    println!("SPIKE_CAPTURE_INIT ok buffer_frames={capture_frames}");

    // --- Optional session isolation (mute or duck; immediate or delayed) ---
    let mut sessions: Vec<SessionEntry> = Vec::new();
    let mut pending_action: Option<(Duration, SessionAction)> = None;
    if want_mute || duck.is_some() {
        match collect_sessions(&device) {
            Ok(entries) => sessions = entries,
            Err(e) => println!("SPIKE_WARN step=collect_sessions err={}", err_text(&e)),
        }
        let action = match duck {
            Some(factor) => SessionAction::Duck(factor),
            None => SessionAction::Mute,
        };
        if mute_delay_ms == 0 {
            apply_session_action(action, &sessions, own_pid);
        } else {
            pending_action = Some((Duration::from_millis(mute_delay_ms), action));
        }
    }

    // --- Optional boosted render to the same default endpoint ---
    let mut render_ctx: Option<RenderCtx> = None;
    if want_render {
        match init_render(&device, float_format) {
            Ok(ctx) => {
                if let Err(e) = unsafe { ctx.client.Start() } {
                    println!("SPIKE_WARN step=render_start err={}", err_text(&e));
                } else {
                    println!("SPIKE_RENDER_INIT ok buffer_frames={}", ctx.buffer_frames);
                    render_ctx = Some(ctx);
                }
            }
            Err(msg) => println!("SPIKE_WARN step=render_init {msg} (continuing capture-only)"),
        }
    }

    if let Err(e) = unsafe { capture_client.Start() } {
        println!("SPIKE_FAIL step=capture_start err={}", err_text(&e));
        restore_sessions(&sessions, own_pid);
        return 2;
    }
    println!("SPIKE_CAPTURE_STARTED");

    let initial_duck = if mute_delay_ms == 0 { duck } else { None };
    let code = capture_loop(
        &capture_client,
        &capture_service,
        &mut render_ctx,
        capture_kind,
        channels,
        Duration::from_secs(seconds),
        gain,
        &mut sessions,
        own_pid,
        &mut pending_action,
        &device,
        initial_duck,
    );

    let _ = unsafe { capture_client.Stop() };
    if let Some(ctx) = &render_ctx {
        let _ = unsafe { ctx.client.Stop() };
    }
    restore_sessions(&sessions, own_pid);
    println!("SPIKE_DONE code={code}");
    code
}

fn init_render(device: &IMMDevice, float_format: bool) -> Result<RenderCtx, String> {
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("activate err={}", err_text(&e)))?;
    // Same canonical format as capture; AUTOCONVERTPCM makes the engine
    // convert to/from the endpoint mix format as needed.
    let (format, kind) = canonical_format(float_format);
    let (ren_tag, ren_bits) = (format.wFormatTag, format.wBitsPerSample);
    println!(
        "SPIKE_RENDER_FORMAT tag={ren_tag} channels={} rate={SPIKE_SAMPLE_RATE} bits={ren_bits} kind={kind:?}",
        SPIKE_CHANNELS
    );
    let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    let init =
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &format, None) };
    init.map_err(|e| format!("initialize err={}", err_text(&e)))?;
    let service: IAudioRenderClient =
        unsafe { client.GetService() }.map_err(|e| format!("service err={}", err_text(&e)))?;
    let buffer_frames = unsafe { client.GetBufferSize() }.unwrap_or(0);
    Ok(RenderCtx {
        client,
        service,
        buffer_frames,
        kind,
    })
}

fn apply_session_action(action: SessionAction, sessions: &[SessionEntry], own_pid: u32) {
    for s in sessions {
        if s.pid == own_pid {
            continue;
        }
        match action {
            SessionAction::Mute => match unsafe { s.volume.SetMute(true, std::ptr::null()) } {
                Ok(()) => println!("SPIKE_SESSION_MUTED pid={}", s.pid),
                Err(e) => println!("SPIKE_WARN step=mute pid={} err={}", s.pid, err_text(&e)),
            },
            SessionAction::Duck(factor) => {
                let target = (s.was_volume * factor).clamp(0.0, 1.0);
                match unsafe { s.volume.SetMasterVolume(target, std::ptr::null()) } {
                    Ok(()) => println!("SPIKE_SESSION_DUCKED pid={} volume={target:.3}", s.pid),
                    Err(e) => {
                        println!("SPIKE_WARN step=duck pid={} err={}", s.pid, err_text(&e))
                    }
                }
            }
        }
    }
}

fn restore_sessions(sessions: &[SessionEntry], own_pid: u32) {
    for s in sessions {
        if s.pid != own_pid {
            let _ = unsafe { s.volume.SetMasterVolume(s.was_volume, std::ptr::null()) };
            let _ = unsafe { s.volume.SetMute(s.was_muted, std::ptr::null()) };
            println!(
                "SPIKE_SESSION_RESTORED pid={} muted={} volume={:.3}",
                s.pid, s.was_muted, s.was_volume
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn capture_loop(
    capture_client: &IAudioClient,
    capture_service: &IAudioCaptureClient,
    render_ctx: &mut Option<RenderCtx>,
    kind: SampleKind,
    channels: usize,
    duration: Duration,
    gain: f32,
    sessions: &mut Vec<SessionEntry>,
    own_pid: u32,
    pending_action: &mut Option<(Duration, SessionAction)>,
    device: &IMMDevice,
    initial_duck: Option<f32>,
) -> i32 {
    let start = Instant::now();
    let mut bucket = Bucket::default();
    let mut bucket_start = 0.0f64;
    let mut code = 0;
    let mut duck_factor: Option<f32> = initial_duck;
    let mut last_reduck = Instant::now();

    'outer: while start.elapsed() < duration {
        if let Some((delay, action)) = *pending_action {
            if start.elapsed() >= delay {
                println!(
                    "SPIKE_SESSION_ACTION_APPLIED at={:.2}s action={action:?}",
                    start.elapsed().as_secs_f64()
                );
                apply_session_action(action, sessions, own_pid);
                if let SessionAction::Duck(f) = action {
                    duck_factor = Some(f);
                }
                *pending_action = None;
            }
        }
        // Re-duck sessions launched mid-run (new pids only; tracked entries
        // keep their original was_volume for restore and are not re-ducked).
        if let Some(f) = duck_factor {
            if last_reduck.elapsed() >= Duration::from_secs(1) {
                last_reduck = Instant::now();
                match collect_sessions(device) {
                    Ok(fresh) => {
                        let mut added = 0usize;
                        let mut new_entries = Vec::new();
                        for entry in fresh {
                            if entry.pid != own_pid && !sessions.iter().any(|s| s.pid == entry.pid)
                            {
                                apply_session_action(
                                    SessionAction::Duck(f),
                                    std::slice::from_ref(&entry),
                                    own_pid,
                                );
                                new_entries.push(entry);
                                added += 1;
                            }
                        }
                        if added > 0 {
                            println!("SPIKE_SESSION_DUCKED_NEW count={added}");
                        }
                        sessions.extend(new_entries);
                    }
                    Err(e) => println!("SPIKE_WARN step=reduck_collect err={}", err_text(&e)),
                }
            }
        }
        let effective_gain = match duck_factor {
            Some(f) if f > 0.0 => gain / f,
            _ => gain,
        };
        let mut packet = match unsafe { capture_service.GetNextPacketSize() } {
            Ok(n) => n,
            Err(e) => {
                println!("SPIKE_ERROR step=get_next_packet err={}", err_text(&e));
                code = 3;
                break;
            }
        };
        while packet > 0 {
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            if let Err(e) = unsafe {
                capture_service.GetBuffer(
                    std::ptr::addr_of_mut!(data_ptr),
                    std::ptr::addr_of_mut!(frames),
                    std::ptr::addr_of_mut!(flags),
                    None,
                    None,
                )
            } {
                println!("SPIKE_ERROR step=capture_get_buffer err={}", err_text(&e));
                code = 3;
                break 'outer;
            }
            let frames_us = frames as usize;
            let sample_count = frames_us * channels;

            if frames > 0 && !data_ptr.is_null() {
                let mut rendered = false;
                if let Some(ctx) = render_ctx.as_ref() {
                    let padding = unsafe { ctx.client.GetCurrentPadding() }.unwrap_or(0);
                    let free = ctx.buffer_frames.saturating_sub(padding);
                    if frames <= free {
                        match unsafe { ctx.service.GetBuffer(frames) } {
                            Ok(out_ptr) => {
                                for s in 0..sample_count {
                                    // SAFETY: in/out buffers hold `frames` x
                                    // channels samples; offsets stay in range.
                                    let x = unsafe { read_sample(data_ptr, s, kind) };
                                    let y = (x * effective_gain).tanh();
                                    unsafe { write_sample(out_ptr, s, y, ctx.kind) };
                                }
                                let _ = unsafe { ctx.service.ReleaseBuffer(frames, 0) };
                                rendered = true;
                            }
                            Err(e) => {
                                println!("SPIKE_WARN step=render_get_buffer err={}", err_text(&e))
                            }
                        }
                    }
                }
                if render_ctx.is_some() && !rendered {
                    bucket.dropped_frames += frames as u64;
                }
                for s in 0..sample_count {
                    // SAFETY: packet buffer holds `frames` x channels samples.
                    let x = unsafe { read_sample(data_ptr, s, kind) };
                    bucket.peak = bucket.peak.max(x.abs());
                    bucket.sum_sq += f64::from(x) * f64::from(x);
                    if x.abs() > 1e-4 {
                        bucket.nonzero_samples += 1;
                    }
                }
                bucket.frames += frames as u64;
                bucket.total_samples += sample_count as u64;
            }
            if let Err(e) = unsafe { capture_service.ReleaseBuffer(frames) } {
                println!("SPIKE_ERROR step=capture_release err={}", err_text(&e));
                code = 3;
                break 'outer;
            }
            packet = match unsafe { capture_service.GetNextPacketSize() } {
                Ok(n) => n,
                Err(e) => {
                    println!("SPIKE_ERROR step=get_next_packet err={}", err_text(&e));
                    code = 3;
                    break 'outer;
                }
            };
        }

        let elapsed = start.elapsed().as_secs_f64();
        if elapsed >= bucket_start + 0.5 {
            bucket.report(bucket_start, elapsed, effective_gain);
            bucket = Bucket::default();
            bucket_start = elapsed;
        }
        if packet == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let end = start.elapsed().as_secs_f64();
    if bucket.frames > 0 || bucket.dropped_frames > 0 {
        let final_gain = match duck_factor {
            Some(f) if f > 0.0 => gain / f,
            _ => gain,
        };
        bucket.report(bucket_start, end, final_gain);
    }
    let _ = capture_client;
    code
}
