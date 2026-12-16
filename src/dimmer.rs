//! Screen dimmer engine (Sprint 1: Tier 1 GPU gamma ramp).
//!
//! Pure logic (`clamp_brightness`, `brightness_scale`, `build_gamma_ramp`,
//! `step_brightness`) is unit-tested and touches no Win32 state. The
//! `GammaDimmer` Win32 glue below is the only part that talks to GDI.
//!
//! Safety invariants (AGENTS.md / architecture.md §4):
//! - brightness is clamped to `15%..=100%` in code — there is no path to 0%;
//! - the ramp in effect before this process first modified each monitor is
//!   captured and restored on clean exit and on `Drop`;
//! - panic-reset (`reset_to_full`) forces the identity ramp at 100% and
//!   re-baselines, so it recovers even if a previous run was killed mid-dim.

use std::collections::HashMap;

use windows::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, EnumDisplayDevicesW, DISPLAY_DEVICEW, HDC,
};
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};

/// Hard floor: never dim below this (pitch-black lockout prevention).
pub const MIN_BRIGHTNESS_PCT: u32 = 15;
pub const MAX_BRIGHTNESS_PCT: u32 = 100;
/// Hotkey step size.
pub const BRIGHTNESS_STEP_PCT: u32 = 5;
/// Exponential curve exponent (ADR-006; feels finer at the low end).
pub const BRIGHTNESS_CURVE_EXPONENT: f32 = 1.6;

/// Win32 gamma ramp: 3 channels × 256 `u16` entries, contiguous in memory.
pub type GammaRamp = [[u16; 256]; 3];

/// Clamp a requested brightness into the safe `15..=100` range.
pub fn clamp_brightness(pct: u32) -> u32 {
    pct.clamp(MIN_BRIGHTNESS_PCT, MAX_BRIGHTNESS_PCT)
}

/// Map a brightness percentage to a linear gamma scale via the exponential
/// curve. `brightness_scale(100) == 1.0`; inputs are clamped first.
pub fn brightness_scale(pct: u32) -> f32 {
    let linear = clamp_brightness(pct) as f32 / MAX_BRIGHTNESS_PCT as f32;
    linear.powf(BRIGHTNESS_CURVE_EXPONENT)
}

/// Move brightness by `delta` percentage points, clamped to the safe range.
/// The current value is clamped first, so out-of-range state self-heals.
pub fn step_brightness(current_pct: u32, delta_pct: i32) -> u32 {
    let next = clamp_brightness(current_pct) as i32 + delta_pct;
    next.clamp(MIN_BRIGHTNESS_PCT as i32, MAX_BRIGHTNESS_PCT as i32) as u32
}

/// Build a gamma ramp scaling the identity ramp by `scale` (clamped to
/// `0.0..=1.0`; non-finite scales produce a black ramp rather than UB/garbage).
pub fn build_gamma_ramp(scale: f32) -> GammaRamp {
    let scale = if scale.is_finite() {
        scale.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let entries: [u16; 256] = std::array::from_fn(|i| {
        let base = i as f32 / 255.0 * u16::MAX as f32;
        (base * scale).round().clamp(0.0, u16::MAX as f32) as u16
    });
    [entries, entries, entries]
}

/// The 100% identity ramp.
pub fn identity_ramp() -> GammaRamp {
    build_gamma_ramp(1.0)
}

fn device_name(device: &DISPLAY_DEVICEW) -> String {
    let end = device
        .DeviceName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(device.DeviceName.len());
    String::from_utf16_lossy(&device.DeviceName[..end])
}

/// GPU gamma dimmer. Owns no OS resources beyond what it transiently creates
/// per call (device contexts are created and deleted inside each call), so
/// `Drop` only has to restore ramps — there is no handle to leak.
pub struct GammaDimmer {
    current_pct: u32,
    /// Ramps captured before this process first modified each monitor.
    original_ramps: HashMap<String, GammaRamp>,
    /// Active monitors seen on the most recent `apply_ramp` (diagnostics).
    last_monitor_count: usize,
    /// Last Win32 error from a failed DC creation / ramp set (diagnostics).
    last_error: Option<windows::core::Error>,
}

impl Default for GammaDimmer {
    fn default() -> Self {
        Self::new()
    }
}

impl GammaDimmer {
    pub fn new() -> Self {
        Self {
            current_pct: MAX_BRIGHTNESS_PCT,
            original_ramps: HashMap::new(),
            last_monitor_count: 0,
            last_error: None,
        }
    }

    pub fn current_pct(&self) -> u32 {
        self.current_pct
    }

    /// Active monitors seen on the most recent ramp application.
    pub fn last_monitor_count(&self) -> usize {
        self.last_monitor_count
    }

    /// Win32 error from the most recent failed ramp application, if any.
    pub fn last_error(&self) -> Option<&windows::core::Error> {
        self.last_error.as_ref()
    }

    /// Set brightness (clamped to 15..=100). Returns `true` if at least one
    /// active monitor accepted the ramp. On total rejection (gamma locked,
    /// e.g. HDR, or a driver floor — see ADR-007) `current_pct` stays at the
    /// last *applied* value so state never claims dimming that did not
    /// happen; the next hotkey press simply retries from there. The Tier 2
    /// overlay fallback for locked/full-range dimming arrives in Sprint 6.
    pub fn set_brightness(&mut self, pct: u32) -> bool {
        let previous_pct = self.current_pct;
        let clamped = clamp_brightness(pct);
        self.current_pct = clamped;
        let ramp = build_gamma_ramp(brightness_scale(clamped));
        if self.apply_ramp(&ramp, true) {
            true
        } else {
            self.current_pct = previous_pct;
            false
        }
    }

    /// Panic-reset semantics: force 100% identity and re-baseline. Unlike
    /// `restore_originals`, this recovers even when a previous run was
    /// killed mid-dim (in which case the captured "original" would itself
    /// be a dimmed ramp).
    pub fn reset_to_full(&mut self) -> bool {
        let ok = self.set_brightness(MAX_BRIGHTNESS_PCT);
        if ok {
            self.original_ramps.clear();
        }
        ok
    }

    /// Restore the ramps captured before this process first modified each
    /// monitor. No-op (returns `true`) if nothing was ever modified.
    pub fn restore_originals(&mut self) -> bool {
        if self.original_ramps.is_empty() {
            return true;
        }
        let originals: Vec<(String, GammaRamp)> = self
            .original_ramps
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let mut any = false;
        for (name, ramp) in &originals {
            any |= apply_ramp_to_device(name, ramp);
        }
        if any {
            self.current_pct = MAX_BRIGHTNESS_PCT;
        }
        any
    }

    /// Apply `ramp` to every active monitor, optionally capturing each
    /// monitor's current ramp first (only the first time per monitor).
    fn apply_ramp(&mut self, ramp: &GammaRamp, capture_originals: bool) -> bool {
        let mut any_success = false;
        self.last_monitor_count = 0;
        self.last_error = None;
        let mut dev_idx: u32 = 0;
        loop {
            let mut device = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            // SAFETY: `device` is a live, zero-initialised struct with `cb`
            // set; Windows writes the fixed-size name/string arrays in place.
            let found = unsafe {
                EnumDisplayDevicesW(windows::core::PCWSTR::null(), dev_idx, &mut device, 0)
                    .as_bool()
            };
            if !found {
                break;
            }
            dev_idx += 1;

            // Only active desktop monitors (DISPLAY_DEVICE_ACTIVE = 0x1).
            if device.StateFlags.0 & 0x1 == 0 {
                continue;
            }
            let name = device_name(&device);
            self.last_monitor_count += 1;

            // SAFETY: `device.DeviceName` is a NUL-terminated fixed array in
            // `device`, which outlives this call. The DC is created and
            // deleted within this iteration; `ramp` points at a live
            // 3x256 u16 buffer for the duration of the call.
            unsafe {
                let hdc: HDC = CreateDCW(
                    windows::core::PCWSTR(device.DeviceName.as_ptr()),
                    windows::core::PCWSTR::null(),
                    windows::core::PCWSTR::null(),
                    None,
                );
                if hdc.is_invalid() {
                    self.last_error = Some(windows::core::Error::from_thread());
                    continue;
                }
                if capture_originals && !self.original_ramps.contains_key(&name) {
                    let mut original = [[0u16; 256]; 3];
                    let captured =
                        GetDeviceGammaRamp(hdc, original.as_mut_ptr().cast::<std::ffi::c_void>())
                            .as_bool();
                    // If the current ramp cannot be read, identity is the
                    // only sane baseline to restore to.
                    self.original_ramps.insert(
                        name.clone(),
                        if captured { original } else { identity_ramp() },
                    );
                }
                if SetDeviceGammaRamp(hdc, ramp.as_ptr().cast::<std::ffi::c_void>()).as_bool() {
                    any_success = true;
                } else {
                    self.last_error = Some(windows::core::Error::from_thread());
                }
                let _ = DeleteDC(hdc);
            }
        }
        any_success
    }
}

/// Apply `ramp` to one named display device. Returns `false` if the device
/// context could not be created or the ramp was rejected.
fn apply_ramp_to_device(name: &str, ramp: &GammaRamp) -> bool {
    // SAFETY: `wide` is NUL-terminated and lives until after the calls.
    // The DC is created and deleted within this function; `ramp` is a live
    // 3x256 u16 buffer for the duration of the call.
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);
    unsafe {
        let hdc: HDC = CreateDCW(
            windows::core::PCWSTR(wide.as_ptr()),
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            None,
        );
        if hdc.is_invalid() {
            return false;
        }
        let ok = SetDeviceGammaRamp(hdc, ramp.as_ptr().cast::<std::ffi::c_void>()).as_bool();
        let _ = DeleteDC(hdc);
        ok
    }
}

impl Drop for GammaDimmer {
    /// Best-effort restore of pre-session ramps. Runs on clean exit and on
    /// unwind-from-panic (which is why ADR-005 keeps `panic = unwind`).
    /// A hard kill (TerminateProcess / closing the console) cannot run
    /// `Drop`; recover that case with `Ctrl+Alt+Home` after relaunch.
    fn drop(&mut self) {
        let _ = self.restore_originals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_enforces_floor_and_ceiling() {
        assert_eq!(clamp_brightness(0), MIN_BRIGHTNESS_PCT);
        assert_eq!(clamp_brightness(14), MIN_BRIGHTNESS_PCT);
        assert_eq!(clamp_brightness(15), 15);
        assert_eq!(clamp_brightness(50), 50);
        assert_eq!(clamp_brightness(100), 100);
        assert_eq!(clamp_brightness(101), MAX_BRIGHTNESS_PCT);
        assert_eq!(clamp_brightness(u32::MAX), MAX_BRIGHTNESS_PCT);
    }

    #[test]
    fn scale_is_full_at_100_and_clamped_below_floor() {
        assert!((brightness_scale(100) - 1.0).abs() < 1e-6);
        assert!((brightness_scale(0) - brightness_scale(MIN_BRIGHTNESS_PCT)).abs() < 1e-6);
        let expected = 0.5f32.powf(BRIGHTNESS_CURVE_EXPONENT);
        assert!((brightness_scale(50) - expected).abs() < 1e-6);
    }

    #[test]
    fn scale_is_monotonic_in_percentage() {
        let points = [15u32, 25, 40, 60, 80, 100];
        for pair in points.windows(2) {
            assert!(
                brightness_scale(pair[0]) < brightness_scale(pair[1]),
                "scale({}) must be < scale({})",
                pair[0],
                pair[1]
            );
        }
        // Exponential curve: the low end moves less per point than the top.
        assert!(
            brightness_scale(20) - brightness_scale(15)
                < brightness_scale(100) - brightness_scale(95)
        );
    }

    #[test]
    fn ramp_at_full_scale_is_identity() {
        let ramp = build_gamma_ramp(1.0);
        assert_eq!(ramp[0][0], 0);
        assert_eq!(ramp[0][255], u16::MAX);
        assert_eq!(
            ramp[0][128],
            (128.0 / 255.0 * u16::MAX as f32).round() as u16
        );
        for channel in ramp.iter() {
            assert!(
                channel.windows(2).all(|w| w[0] <= w[1]),
                "ramp must be non-decreasing"
            );
            assert_eq!(channel, &ramp[0], "all channels identical");
        }
    }

    #[test]
    fn ramp_scales_clamps_and_guards_non_finite() {
        assert!(build_gamma_ramp(0.0).iter().flatten().all(|&v| v == 0));
        assert_eq!(
            build_gamma_ramp(2.0),
            identity_ramp(),
            "scale > 1 clamps to identity"
        );
        assert_eq!(build_gamma_ramp(-1.0), build_gamma_ramp(0.0));
        assert!(build_gamma_ramp(f32::NAN).iter().flatten().all(|&v| v == 0));
        let half = build_gamma_ramp(0.5);
        assert!((half[0][255] as i32 - 32768).abs() <= 1);
        assert!(half[0][255] < u16::MAX);
    }

    #[test]
    fn ramp_at_floor_scale_stays_in_range() {
        let ramp = build_gamma_ramp(brightness_scale(MIN_BRIGHTNESS_PCT));
        let expected_top = (u16::MAX as f32 * brightness_scale(MIN_BRIGHTNESS_PCT)).round() as u16;
        assert!((ramp[0][255] as i32 - expected_top as i32).abs() <= 1);
        assert!(ramp[0].windows(2).all(|w| w[0] <= w[1]));
        assert!(ramp[0][255] > 0, "floor must not be pitch black");
    }

    #[test]
    fn step_moves_and_clamps() {
        assert_eq!(step_brightness(50, -(BRIGHTNESS_STEP_PCT as i32)), 45);
        assert_eq!(step_brightness(50, BRIGHTNESS_STEP_PCT as i32), 55);
        assert_eq!(step_brightness(MIN_BRIGHTNESS_PCT, -5), MIN_BRIGHTNESS_PCT);
        assert_eq!(step_brightness(MAX_BRIGHTNESS_PCT, 5), MAX_BRIGHTNESS_PCT);
        assert_eq!(
            step_brightness(0, 0),
            MIN_BRIGHTNESS_PCT,
            "out-of-range state self-heals to floor"
        );
        assert_eq!(
            step_brightness(1000, -5),
            95,
            "current clamped to 100 before stepping"
        );
    }
}
