//! Native endpoint volume (0%..=100%).
//!
//! Sprint 1 used this only for the panic-reset path; Sprint 2 adds the
//! volume hotkeys (0–100% native). The 101%..=200% boost pipeline is
//! Sprint 4 and will live alongside this in this module.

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
    fn volume_scalar_from_pct_maps_range() {
        assert_eq!(volume_scalar_from_pct(0), 0.0);
        assert_eq!(volume_scalar_from_pct(100), 1.0);
        assert!((volume_scalar_from_pct(42) - 0.42).abs() < 1e-6);
        assert_eq!(volume_scalar_from_pct(200), 1.0);
    }
}
