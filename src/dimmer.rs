//! Screen dimmer engine (Sprint 1 Tier 1 gamma + Sprint 6 Tier 2 overlay).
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

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{
    CreateDCW, DeleteDC, EnumDisplayDevicesW, DISPLAY_DEVICEW, HDC,
};
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};

use crate::overlay::{self, OverlayWindow};

/// Hard floor: never dim below this (pitch-black lockout prevention).
pub const MIN_BRIGHTNESS_PCT: u32 = 15;
pub const MAX_BRIGHTNESS_PCT: u32 = 100;
/// Hotkey step size.
pub const BRIGHTNESS_STEP_PCT: u32 = 5;
/// Exponential curve exponent (ADR-006; feels finer at the low end).
pub const BRIGHTNESS_CURVE_EXPONENT: f32 = 1.6;
/// Gamma scale tried when the target ramp is rejected (ADR-007: the dev
/// driver rejects linear ramps below 0.50; other drivers may accept less —
/// the target is always tried first, this is only the fallback gamma).
pub const GAMMA_FLOOR_SCALE: f32 = 0.5;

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

/// Gamma scale to try when the target ramp is rejected: the target itself
/// clamped up to the driver-floor guess (overlay covers the rest).
pub fn fallback_gamma_scale(target_scale: f32) -> f32 {
    if target_scale.is_finite() {
        target_scale.clamp(GAMMA_FLOOR_SCALE, 1.0)
    } else {
        1.0
    }
}

/// Black-overlay alpha (0..=255) so that `gamma_scale` combined with the
/// overlay factor `(1 - alpha/255)` equals `target_scale` perceptually.
pub fn overlay_alpha_for(target_scale: f32, gamma_scale: f32) -> u8 {
    if !gamma_scale.is_finite() || gamma_scale <= 0.0 {
        return 255;
    }
    if !target_scale.is_finite() {
        return 255;
    }
    let factor = (target_scale / gamma_scale).clamp(0.0, 1.0);
    ((1.0 - factor) * 255.0).round() as u8
}

/// Perceived luminance scale from gamma scale × overlay factor.
pub fn achieved_scale(gamma_scale: f32, overlay_alpha: u8) -> f32 {
    gamma_scale * (1.0 - f32::from(overlay_alpha) / 255.0)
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

/// Per-monitor applied state (Sprint 6): last successful gamma scale and
/// overlay window/alpha. Snapshot-able for rollback on partial failure.
struct MonitorState {
    gamma_scale: f32,
    overlay: Option<OverlayWindow>,
    overlay_alpha: Option<u8>,
}

impl MonitorState {
    fn new() -> Self {
        Self {
            gamma_scale: 1.0,
            overlay: None,
            overlay_alpha: None,
        }
    }
}

/// GPU gamma dimmer with Tier 2 overlay fallback. Device contexts are
/// transient per call; overlay windows are owned in `monitors` and are
/// destroyed on restore (`Drop` goes through `restore_originals`).
pub struct GammaDimmer {
    current_pct: u32,
    /// Ramps captured before this process first modified each monitor.
    original_ramps: HashMap<String, GammaRamp>,
    /// Applied per-monitor state, keyed by device name.
    monitors: HashMap<String, MonitorState>,
    /// Active monitors seen on the most recent application (diagnostics).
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
            monitors: HashMap::new(),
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

    /// Set brightness (clamped to 15..=100) on every active monitor.
    ///
    /// Per monitor: try the exact target gamma ramp; if rejected (driver
    /// floor ADR-007 / HDR lock), try the floor gamma scale and cover the
    /// remainder with the Tier 2 overlay; if gamma fails entirely, keep the
    /// monitor's previous gamma scale and cover with overlay alone.
    /// Returns `true` only if every active monitor *achieves* the target
    /// (perceptually, within tolerance). On any failure the previous
    /// applied state is rolled back, so `current_pct` never claims
    /// dimming that did not happen (Sprint 1 semantics preserved).
    pub fn set_brightness(&mut self, pct: u32) -> bool {
        let previous_pct = self.current_pct;
        let clamped = clamp_brightness(pct);
        let target_scale = brightness_scale(clamped);
        let target_ramp = build_gamma_ramp(target_scale);
        let fallback_scale = fallback_gamma_scale(target_scale);
        let fallback_ramp = build_gamma_ramp(fallback_scale);

        // Snapshot for rollback: (gamma_scale, overlay_alpha) per monitor.
        let snapshot: HashMap<String, (f32, Option<u8>)> = self
            .monitors
            .iter()
            .map(|(name, s)| (name.clone(), (s.gamma_scale, s.overlay_alpha)))
            .collect();
        let rects: HashMap<String, RECT> = overlay::monitor_rects().into_iter().collect();
        // Stale-monitor cleanup (Sprint 8): destroy overlays for monitors
        // no longer present so removed displays don't keep hidden windows.
        if !rects.is_empty() {
            let stale: Vec<String> = self
                .monitors
                .keys()
                .filter(|name| !rects.contains_key(name.as_str()))
                .cloned()
                .collect();
            for name in stale {
                if let Some(mut state) = self.monitors.remove(&name) {
                    if let Some(mut overlay) = state.overlay.take() {
                        overlay.destroy();
                    }
                }
            }
        }

        self.last_monitor_count = 0;
        self.last_error = None;
        let mut any_active = false;
        let mut all_achieved = true;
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
            if device.StateFlags.0 & 0x1 == 0 {
                continue;
            }
            any_active = true;
            self.last_monitor_count += 1;
            let name = device_name(&device);
            let rect = rects.get(&name).copied();
            let prev_gamma = snapshot.get(&name).map(|s| s.0).unwrap_or(1.0);

            // Gamma attempts for this monitor (target, then floor).
            let mut gamma_scale = prev_gamma;
            // SAFETY: `device.DeviceName` is a NUL-terminated fixed array in
            // `device`, which outlives this iteration; the DC is created
            // and deleted within it; ramps are live buffers during calls.
            unsafe {
                let hdc: HDC = CreateDCW(
                    windows::core::PCWSTR(device.DeviceName.as_ptr()),
                    windows::core::PCWSTR::null(),
                    windows::core::PCWSTR::null(),
                    None,
                );
                if hdc.is_invalid() {
                    self.last_error = Some(windows::core::Error::from_thread());
                } else {
                    if !self.original_ramps.contains_key(&name) {
                        let mut original = [[0u16; 256]; 3];
                        let captured = GetDeviceGammaRamp(
                            hdc,
                            original.as_mut_ptr().cast::<std::ffi::c_void>(),
                        )
                        .as_bool();
                        self.original_ramps.insert(
                            name.clone(),
                            if captured { original } else { identity_ramp() },
                        );
                    }
                    if SetDeviceGammaRamp(hdc, target_ramp.as_ptr().cast::<std::ffi::c_void>())
                        .as_bool()
                    {
                        gamma_scale = target_scale;
                    } else {
                        self.last_error = Some(windows::core::Error::from_thread());
                        if SetDeviceGammaRamp(
                            hdc,
                            fallback_ramp.as_ptr().cast::<std::ffi::c_void>(),
                        )
                        .as_bool()
                        {
                            gamma_scale = fallback_scale;
                        } else {
                            self.last_error = Some(windows::core::Error::from_thread());
                        }
                    }
                    let _ = DeleteDC(hdc);
                }
            }

            let desired_alpha = overlay_alpha_for(target_scale, gamma_scale);
            let overlay_ok = self.apply_overlay(&name, rect, desired_alpha);
            let effective_alpha = if overlay_ok { desired_alpha } else { 0 };
            let achieved = achieved_scale(gamma_scale, effective_alpha);
            if !overlay_ok && desired_alpha > 0 {
                all_achieved = false;
            }
            if (achieved - target_scale).abs() > 0.02 {
                all_achieved = false;
            }
            let state = self
                .monitors
                .entry(name.clone())
                .or_insert_with(MonitorState::new);
            state.gamma_scale = gamma_scale;
            if overlay_ok {
                if desired_alpha == 0 {
                    state.overlay_alpha = None;
                } else {
                    state.overlay_alpha = Some(desired_alpha);
                }
            }
        }

        if any_active && all_achieved {
            self.current_pct = clamped;
            true
        } else {
            self.rollback(&snapshot, &rects);
            self.current_pct = previous_pct;
            false
        }
    }

    /// Make one monitor's overlay match `alpha` (0 destroys/hides it).
    fn apply_overlay(&mut self, name: &str, rect: Option<RECT>, alpha: u8) -> bool {
        if alpha == 0 {
            if let Some(state) = self.monitors.get_mut(name) {
                if let Some(mut overlay) = state.overlay.take() {
                    overlay.destroy();
                }
                state.overlay_alpha = None;
            }
            return true;
        }
        let Some(rect) = rect else {
            return false;
        };
        let state = self
            .monitors
            .entry(name.to_string())
            .or_insert_with(MonitorState::new);
        if let Some(overlay) = state.overlay.as_mut() {
            return overlay.set_alpha(alpha);
        }
        match OverlayWindow::create(name, &rect, alpha) {
            Ok(window) => {
                state.overlay = Some(window);
                true
            }
            Err(e) => {
                logln!("overlay: create failed for '{name}': {e}");
                false
            }
        }
    }

    /// Best-effort restore of the snapshot taken at `set_brightness` entry.
    fn rollback(
        &mut self,
        snapshot: &HashMap<String, (f32, Option<u8>)>,
        rects: &HashMap<String, RECT>,
    ) {
        // Phase 1: tear down every overlay created/updated by the attempt.
        for state in self.monitors.values_mut() {
            if let Some(mut overlay) = state.overlay.take() {
                overlay.destroy();
            }
            state.overlay_alpha = None;
        }
        // Phase 2: gamma back to snapshot scales (identity for new monitors).
        for (name, state) in self.monitors.iter_mut() {
            let scale = snapshot.get(name).map(|s| s.0).unwrap_or(1.0);
            let ramp = build_gamma_ramp(scale);
            let _ = apply_ramp_to_device(name, &ramp);
            state.gamma_scale = scale;
        }
        // Phase 3: recreate snapshot overlays.
        let overlays: Vec<(String, u8)> = snapshot
            .iter()
            .filter_map(|(name, (_, alpha))| alpha.map(|a| (name.clone(), a)))
            .filter(|(_, a)| *a > 0)
            .collect();
        for (name, alpha) in overlays {
            let _ = self.apply_overlay(&name, rects.get(&name).copied(), alpha);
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
        // Overlays come down first (they are not part of the ramp restore).
        for state in self.monitors.values_mut() {
            if let Some(mut overlay) = state.overlay.take() {
                overlay.destroy();
            }
            state.overlay_alpha = None;
            state.gamma_scale = 1.0;
        }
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
    fn fallback_gamma_scale_floors_at_driver_floor() {
        assert_eq!(fallback_gamma_scale(0.048), GAMMA_FLOOR_SCALE);
        assert_eq!(fallback_gamma_scale(0.8), 0.8);
        assert_eq!(fallback_gamma_scale(1.0), 1.0);
        assert_eq!(fallback_gamma_scale(f32::NAN), 1.0);
    }

    #[test]
    fn overlay_alpha_combines_to_target() {
        // At the 15% slider floor: gamma floor 0.5 + overlay -> ~0.048.
        let target = brightness_scale(MIN_BRIGHTNESS_PCT);
        let alpha = overlay_alpha_for(target, GAMMA_FLOOR_SCALE);
        assert!((achieved_scale(GAMMA_FLOOR_SCALE, alpha) - target).abs() < 0.01);
        assert_eq!(overlay_alpha_for(1.0, 1.0), 0);
        assert_eq!(overlay_alpha_for(0.5, 0.5), 0);
        assert_eq!(overlay_alpha_for(0.0, 1.0), 255);
        assert_eq!(overlay_alpha_for(0.25, 1.0), 191);
        assert_eq!(
            overlay_alpha_for(0.5, 0.0),
            255,
            "no gamma -> full black overlay"
        );
    }

    #[test]
    fn achieved_scale_multiplies_factors() {
        assert!((achieved_scale(1.0, 0) - 1.0).abs() < 1e-6);
        assert!((achieved_scale(0.5, 255) - 0.0).abs() < 1e-6);
        assert!((achieved_scale(0.5, 128) - 0.249).abs() < 0.002);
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
