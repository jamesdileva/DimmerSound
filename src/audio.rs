//! Native endpoint volume (0%..=100%).
//!
//! Sprint 1 uses this only for the panic-reset path (restore ≤100% volume).
//! Full volume hotkeys land in Sprint 2; the 101%..=200% boost pipeline is
//! Sprint 4 and will live alongside this in this module.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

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
}
