//! Native endpoint volume (0%..=100%) + pure boost math (Sprint 4).
//!
//! The 101%..=200% routing/gain pipeline itself lives in `audio_boost.rs`;
//! this module owns endpoint scalar control and the shared pure helpers
//! (volume clamp/step to 200, boost gain, soft limiter) unit-tested below.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// Native endpoint range for Sprint 2. The 101–200 boost range is clamped
/// in the Sprint 4 gain pipeline, never sent to the endpoint.
pub const MIN_NATIVE_VOLUME_PCT: u32 = 0;
pub const MAX_NATIVE_VOLUME_PCT: u32 = 100;
/// Volume hotkey step size.
pub const VOLUME_STEP_PCT: u32 = 5;
/// Overall volume ceiling including boost. Values >100 are handled by the
/// software gain pipeline (`audio_boost`), never by the endpoint scalar.
pub const MAX_VOLUME_PCT: u32 = 200;

/// Clamp a percentage into the native `0..=100` range.
pub fn clamp_native_volume_pct(pct: u32) -> u32 {
    pct.clamp(MIN_NATIVE_VOLUME_PCT, MAX_NATIVE_VOLUME_PCT)
}

/// Move native volume by `delta` points, clamped to `0..=100`. Current is
/// clamped first, so out-of-range state self-heals.
pub fn step_native_volume_pct(current_pct: u32, delta_pct: i32) -> u32 {
    let next = clamp_native_volume_pct(current_pct) as i32 + delta_pct;
    next.clamp(MIN_NATIVE_VOLUME_PCT as i32, MAX_NATIVE_VOLUME_PCT as i32) as u32
}

/// Percentage (native range) → endpoint scalar `0.0..=1.0`.
pub fn volume_scalar_from_pct(pct: u32) -> f32 {
    clamp_native_volume_pct(pct) as f32 / MAX_NATIVE_VOLUME_PCT as f32
}

/// Clamp a percentage into the overall `0..=200` volume range.
pub fn clamp_volume_pct(pct: u32) -> u32 {
    pct.min(MAX_VOLUME_PCT)
}

/// Move overall volume by `delta` points, clamped to `0..=200`.
pub fn step_volume_pct(current_pct: u32, delta_pct: i32) -> u32 {
    let next = clamp_volume_pct(current_pct) as i32 + delta_pct;
    next.clamp(0, MAX_VOLUME_PCT as i32) as u32
}

/// Software gain for the boost pipeline: 101%→1.01 … 200%→2.00.
/// At or below 100% returns 1.0 (pipeline is off there; this is a guard).
pub fn boost_gain(pct: u32) -> f32 {
    (clamp_volume_pct(pct).max(MAX_NATIVE_VOLUME_PCT) as f32 / 100.0).clamp(1.0, 2.0)
}

/// Soft-clipping limiter for one sample: `tanh(sample * gain)`.
/// Output magnitude is always `< 1.0` for finite input, so boosted peaks
/// compress smoothly instead of clipping. Non-finite gain falls back to 1.0.
/// No upper clamp on gain: the process-loopback duck-compensation path
/// legitimately uses effective gains up to 200 (desired ÷ duck factor),
/// and `tanh` bounds the output regardless.
pub fn apply_limiter(sample: f32, gain: f32) -> f32 {
    let gain = if gain.is_finite() { gain.max(0.0) } else { 1.0 };
    (sample * gain).tanh()
}

/// Clamp a scalar volume into `0.0..=1.0`. Non-finite input maps to `1.0`
/// (full) so a corrupt value can never silently mute the panic-reset path.
pub fn clamp_volume_scalar(scalar: f32) -> f32 {
    if scalar.is_finite() {
        scalar.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Set the default render endpoint's master volume to `scalar` (0.0..=1.0,
/// clamped).
///
/// SAFETY / preconditions: the calling thread must have initialised COM
/// (`CoInitializeEx(MULTITHREADED)`) — `main` does this before the hotkey
/// loop, and every handler runs on that same thread. All COM objects created
/// here are released by `windows-rs` wrappers before returning, so no raw
/// pointers escape this function.
pub fn set_native_endpoint_volume(scalar: f32) -> windows::core::Result<()> {
    let scalar = clamp_volume_scalar(scalar);
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device: IMMDevice = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let endpoint: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        endpoint.SetMasterVolumeLevelScalar(scalar, std::ptr::null())?;
        Ok(())
    }
}

/// Panic-reset volume half: restore the native endpoint to 100%.
pub fn reset_native_volume_to_full() -> windows::core::Result<()> {
    set_native_endpoint_volume(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scalar_is_clamped() {
        assert_eq!(clamp_volume_scalar(-0.5), 0.0);
        assert_eq!(clamp_volume_scalar(0.0), 0.0);
        assert_eq!(clamp_volume_scalar(0.5), 0.5);
        assert_eq!(clamp_volume_scalar(1.0), 1.0);
        assert_eq!(
            clamp_volume_scalar(2.0),
            1.0,
            "200% must never reach the endpoint"
        );
        assert_eq!(clamp_volume_scalar(f32::NAN), 1.0);
        assert_eq!(clamp_volume_scalar(f32::INFINITY), 1.0);
    }

    #[test]
    fn native_volume_pct_clamps_to_endpoint_range() {
        assert_eq!(clamp_native_volume_pct(0), 0);
        assert_eq!(clamp_native_volume_pct(100), 100);
        assert_eq!(
            clamp_native_volume_pct(200),
            100,
            "boost range must not reach endpoint"
        );
        assert_eq!(clamp_native_volume_pct(u32::MAX), 100);
    }

    #[test]
    fn native_volume_step_moves_and_clamps() {
        assert_eq!(step_native_volume_pct(50, VOLUME_STEP_PCT as i32), 55);
        assert_eq!(step_native_volume_pct(50, -(VOLUME_STEP_PCT as i32)), 45);
        assert_eq!(step_native_volume_pct(0, -5), 0);
        assert_eq!(step_native_volume_pct(100, 5), 100);
        assert_eq!(
            step_native_volume_pct(999, 5),
            100,
            "current clamped before stepping"
        );
        assert_eq!(step_native_volume_pct(200, -5), 95);
    }

    #[test]
    fn volume_pct_clamps_and_steps_to_200() {
        assert_eq!(clamp_volume_pct(0), 0);
        assert_eq!(clamp_volume_pct(200), 200);
        assert_eq!(clamp_volume_pct(u32::MAX), 200);
        assert_eq!(step_volume_pct(100, 5), 105);
        assert_eq!(step_volume_pct(200, 5), 200);
        assert_eq!(step_volume_pct(105, -5), 100);
        assert_eq!(step_volume_pct(0, -5), 0);
        assert_eq!(
            step_volume_pct(999, -5),
            195,
            "current clamped to 200 before stepping"
        );
    }

    #[test]
    fn boost_gain_maps_101_to_200() {
        assert_eq!(boost_gain(0), 1.0);
        assert_eq!(boost_gain(100), 1.0);
        assert!((boost_gain(101) - 1.01).abs() < 1e-6);
        assert!((boost_gain(150) - 1.5).abs() < 1e-6);
        assert_eq!(boost_gain(200), 2.0);
        assert_eq!(boost_gain(999), 2.0);
    }

    #[test]
    fn limiter_bounds_and_preserves_quiet_samples() {
        for gain in [1.0f32, 1.5, 2.0] {
            for sample in [-2.0f32, -1.0, -0.5, 0.0, 0.25, 1.0, 2.0] {
                let out = apply_limiter(sample, gain);
                assert!(out.abs() < 1.0, "gain={gain} sample={sample} out={out}");
                assert_eq!(out.signum(), sample.signum(), "sign preserved");
            }
        }
        // Quiet dialogue at unity-ish gain stays close to the input.
        assert!((apply_limiter(0.01, 2.0) - 0.02).abs() < 0.001);
        // Non-finite gain falls back to unity instead of poisoning output.
        assert!((apply_limiter(0.5, f32::NAN) - 0.5f32.tanh()).abs() < 1e-6);
        // Compensation gains >2 (loopback duck path) still bound via tanh.
        assert!(apply_limiter(0.003, 150.0).abs() < 1.0);
        assert!((apply_limiter(0.003, 150.0) - 0.45f32.tanh()).abs() < 1e-6);
        assert_eq!(apply_limiter(0.5, -1.0), 0.0, "negative gain clamps to 0");
    }

    #[test]
    fn volume_scalar_from_pct_maps_range() {
        assert_eq!(volume_scalar_from_pct(0), 0.0);
        assert_eq!(volume_scalar_from_pct(100), 1.0);
        assert!((volume_scalar_from_pct(42) - 0.42).abs() < 1e-6);
        assert_eq!(volume_scalar_from_pct(200), 1.0);
    }
}
