//! Fading on-screen display HUD (Sprint 7).
//!
//! A small layered, click-through, no-activate window at the bottom-centre
//! of the primary work area showing a label + level bar: blue-white up to
//! 100%, amber beyond (volume boost warning). Shown on hotkey/tray
//! changes, holds ~0.8 s, fades over ~0.4 s, then hides. All calls happen
//! on the main (message-loop) thread; state is behind a mutex solely so
//! the wndproc can read it during paint/timer handling.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetStockObject, InvalidateRect,
    SelectObject, SetBkMode, SetTextColor, TextOutW, DEFAULT_GUI_FONT, HBRUSH, HDC, HGDIOBJ,
    PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, KillTimer, RegisterClassW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW, HCURSOR,
    HICON, HWND_TOPMOST, LWA_ALPHA, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_ERASEBKGND, WM_PAINT, WM_TIMER, WNDCLASSW, WNDCLASS_STYLES,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const OSD_WIDTH: i32 = 280;
const OSD_HEIGHT: i32 = 72;
const OSD_TIMER_ID: usize = 1;
const HOLD: Duration = Duration::from_millis(800);
const FADE: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsdKind {
    Brightness,
    Volume,
}

struct OsdState {
    kind: OsdKind,
    pct: u32,
    label: String,
    shown_at: Instant,
}

static OSD_STATE: Mutex<Option<OsdState>> = Mutex::new(None);

fn color_ref(r: u8, g: u8, b: u8) -> COLORREF {
    // COLORREF layout is 0x00BBGGRR.
    COLORREF((u32::from(b) << 16) | (u32::from(g) << 8) | u32::from(r))
}

fn fill_rect_color(hdc: HDC, rect: &RECT, color: COLORREF) {
    // SAFETY: brush created and deleted within this call around FillRect.
    unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.0.is_null() {
            let _ = FillRect(hdc, rect, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }
}

fn work_area() -> RECT {
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes a RECT through pvParam.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&raw mut rect as *mut std::ffi::c_void),
            Default::default(),
        )
    };
    if rect.right <= rect.left || rect.bottom <= rect.top {
        // Fallback: 1920x1080 primary area at origin.
        rect.right = rect.left + 1920;
        rect.bottom = rect.top + 1080;
    }
    rect
}

fn paint_osd(hwnd: HWND, hdc: HDC, kind: OsdKind, pct: u32, label: &str) {
    let bg = color_ref(24, 24, 28);
    let mut full = RECT::default();
    if unsafe { GetClientRect(hwnd, &raw mut full) }.is_err() {
        return;
    }
    fill_rect_color(hdc, &full, bg);

    // Label text.
    unsafe {
        let font = GetStockObject(DEFAULT_GUI_FONT);
        let old_font = SelectObject(hdc, font);
        let _ = SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color_ref(245, 245, 250));
        let wide: Vec<u16> = label.encode_utf16().collect();
        let _ = TextOutW(hdc, 16, 10, &wide);
        let _ = SelectObject(hdc, old_font);
    }

    // Bar: background track, then fill (blue to 100%, amber beyond for volume).
    let bar = RECT {
        left: 16,
        top: 44,
        right: full.right - 16,
        bottom: 56,
    };
    fill_rect_color(hdc, &bar, color_ref(70, 70, 82));
    let bar_w = (bar.right - bar.left) as f32;
    let fill_width = |fraction: f32| -> i32 { (bar_w * fraction.clamp(0.0, 1.0)).round() as i32 };
    match kind {
        OsdKind::Brightness => {
            let w = fill_width(pct as f32 / 100.0);
            if w > 0 {
                fill_rect_color(
                    hdc,
                    &RECT {
                        right: bar.left + w,
                        ..bar
                    },
                    color_ref(90, 190, 255),
                );
            }
        }
        OsdKind::Volume => {
            let blue_w = fill_width((pct.min(100) as f32) / 200.0);
            if blue_w > 0 {
                fill_rect_color(
                    hdc,
                    &RECT {
                        right: bar.left + blue_w,
                        ..bar
                    },
                    color_ref(90, 190, 255),
                );
            }
            if pct > 100 {
                let amber_w = fill_width((pct - 100) as f32 / 200.0);
                if amber_w > 0 {
                    fill_rect_color(
                        hdc,
                        &RECT {
                            left: bar.left + blue_w,
                            right: bar.left + blue_w + amber_w,
                            ..bar
                        },
                        color_ref(255, 170, 40),
                    );
                }
            }
        }
    }
    let _ = kind;
}

unsafe extern "system" fn osd_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            fill_rect_color(hwnd_hdc(wparam), &client_rect(hwnd), color_ref(24, 24, 28));
            LRESULT(1)
        }
        WM_PAINT => {
            // SAFETY: PAINTSTRUCT outlives the BeginPaint/EndPaint pairing.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &raw mut ps);
                let snapshot = OSD_STATE.lock().expect("osd state poisoned");
                if let Some(state) = snapshot.as_ref() {
                    paint_osd(hwnd, hdc, state.kind, state.pct, &state.label.clone());
                }
                drop(snapshot);
                let _ = EndPaint(hwnd, &raw const ps);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let elapsed = OSD_STATE
                .lock()
                .expect("osd state poisoned")
                .as_ref()
                .map(|s| s.shown_at.elapsed());
            if let Some(elapsed) = elapsed {
                if elapsed >= HOLD + FADE {
                    let _ = KillTimer(Some(hwnd), OSD_TIMER_ID);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    *OSD_STATE.lock().expect("osd state poisoned") = None;
                } else if elapsed > HOLD {
                    let remaining = 1.0 - (elapsed - HOLD).as_secs_f32() / FADE.as_secs_f32();
                    let alpha = (255.0 * remaining.clamp(0.0, 1.0)).round() as u8;
                    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn hwnd_hdc(wparam: WPARAM) -> HDC {
    HDC(wparam.0 as *mut std::ffi::c_void)
}

fn client_rect(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &raw mut rect) };
    rect
}

fn ensure_class_registered() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| {
        // SAFETY: null module name = current executable handle.
        let hinstance = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map(|m| windows::Win32::Foundation::HINSTANCE(m.0))
            .unwrap_or_default();
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(osd_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: windows::core::w!("DimmerSoundOsd"),
        };
        // SAFETY: statics/module handle/wndproc above outlive registration.
        let atom = unsafe { RegisterClassW(&raw const class) };
        atom != 0
    })
}

/// The OSD HUD window (created hidden, shown on demand).
pub struct OsdWindow {
    hwnd: HWND,
}

impl OsdWindow {
    pub fn create() -> Result<Self, String> {
        if !ensure_class_registered() {
            return Err("OSD window class registration failed".to_string());
        }
        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        // SAFETY: static class literal; positioned by show() before use.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                windows::core::w!("DimmerSoundOsd"),
                windows::core::w!("DimmerSoundOsdWindow"),
                WS_POPUP,
                0,
                0,
                OSD_WIDTH,
                OSD_HEIGHT,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(|e| {
            format!(
                "OSD create failed: {} (0x{:08X})",
                e.message(),
                e.code().0 as u32
            )
        })?;
        Ok(Self { hwnd })
    }

    /// Show (or refresh) the HUD with a new label/value. Restarts fade timer.
    pub fn show(&self, kind: OsdKind, pct: u32, label: String) {
        *OSD_STATE.lock().expect("osd state poisoned") = Some(OsdState {
            kind,
            pct,
            label,
            shown_at: Instant::now(),
        });
        let area = work_area();
        let x = area.left + (area.right - area.left - OSD_WIDTH) / 2;
        let y = area.bottom - OSD_HEIGHT - 16;
        // SAFETY: hwnd is our live OSD window on this thread.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                OSD_WIDTH,
                OSD_HEIGHT,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 255, LWA_ALPHA);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
            let _ = SetTimer(Some(self.hwnd), OSD_TIMER_ID, 50, None);
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            let _ = unsafe { KillTimer(Some(self.hwnd), OSD_TIMER_ID) };
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
        }
        *OSD_STATE.lock().expect("osd state poisoned") = None;
    }
}

impl Drop for OsdWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_ref_is_bgr() {
        assert_eq!(color_ref(1, 2, 3).0, 0x0003_0201);
    }
}
