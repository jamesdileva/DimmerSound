//! Tier 2 click-through dimming overlay (Sprint 6).
//!
//! A borderless, topmost, layered black window per monitor, transparent to
//! mouse/keyboard and invisible to Alt+Tab/taskbar. Alpha darkens whatever
//! is beneath it (perceived luminance × (1 − alpha/255)), which covers the
//! cases gamma cannot: HDR-locked ramps and driver gamma floors (ADR-007).
//!
//! All windows are created/updated/destroyed on the main thread (the same
//! thread that pumps the message loop and owns `GammaDimmer`).

use std::sync::OnceLock;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, EnumDisplayMonitors, FillRect,
    GetMonitorInfoW, HBRUSH, HDC, HGDIOBJ, HMONITOR, MONITORINFOEXW, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, RegisterClassW,
    SetLayeredWindowAttributes, ShowWindow, HCURSOR, HICON, LWA_ALPHA, SW_SHOWNOACTIVATE,
    WM_ERASEBKGND, WM_PAINT, WNDCLASSW, WNDCLASS_STYLES, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

fn err_text(e: &windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0 as u32)
}

fn fill_black(hwnd: HWND, hdc: HDC) {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live out-param for the duration of the call.
    if unsafe { GetClientRect(hwnd, &raw mut rect) }.is_err() {
        return;
    }
    // SAFETY: brush lives until after FillRect; deleted immediately after.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(0x0000_0000));
        if brush.0.is_null() {
            return;
        }
        let _ = FillRect(hdc, &rect, brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => {
            fill_black(hwnd, HDC(wparam.0 as *mut std::ffi::c_void));
            LRESULT(1)
        }
        WM_PAINT => {
            // SAFETY: PAINTSTRUCT outlives BeginPaint/EndPaint pairing here.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &raw mut ps);
                fill_black(hwnd, hdc);
                let _ = EndPaint(hwnd, &raw const ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn ensure_class_registered() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| {
        // SAFETY: null module name queries the current executable's handle;
        // no dereference of the returned handle by us.
        let hinstance = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map(|m| windows::Win32::Foundation::HINSTANCE(m.0))
            .unwrap_or_default();
        let class = WNDCLASSW {
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(overlay_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: windows::core::w!("DimmerSoundOverlay"),
        };
        // SAFETY: pointers above reference statics / the module handle and
        // the wndproc above; the class name literal is 'static.
        let atom = unsafe { RegisterClassW(&raw const class) };
        atom != 0
    })
}

/// One monitor's dimming overlay window.
pub struct OverlayWindow {
    hwnd: HWND,
}

impl OverlayWindow {
    /// Create a click-through layered black window covering `rect` at
    /// `alpha` opacity (0 = invisible, 255 = opaque black).
    pub fn create(device_name: &str, rect: &RECT, alpha: u8) -> Result<Self, String> {
        if !ensure_class_registered() {
            return Err("overlay window class registration failed".to_string());
        }
        let ex_style =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        // SAFETY: class string is a static literal; rect is a live copy of
        // monitor bounds; no parent/menu/param pointers are used.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                windows::core::w!("DimmerSoundOverlay"),
                PCWSTR::null(),
                WS_POPUP,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(|e| format!("overlay create failed: {}", err_text(&e)))?;
        let mut overlay = Self { hwnd };
        // SAFETY: hwnd is a live window we just created on this thread.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        if !overlay.set_alpha(alpha) {
            overlay.destroy();
            return Err(format!(
                "overlay SetLayeredWindowAttributes failed for '{device_name}'"
            ));
        }
        Ok(overlay)
    }

    pub fn set_alpha(&mut self, alpha: u8) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        // SAFETY: hwnd is a live layered window owned by this struct.
        unsafe { SetLayeredWindowAttributes(self.hwnd, COLORREF(0), alpha, LWA_ALPHA).is_ok() }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
        }
    }
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// Enumerate active monitors as (device_name, full-desktop rect) pairs via
/// `EnumDisplayMonitors`/`GetMonitorInfoW`.
pub fn monitor_rects() -> Vec<(String, RECT)> {
    unsafe extern "system" fn enum_proc(
        hmonitor: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        // SAFETY: lparam points at the Vec borrowed for the enumeration
        // call by monitor_rects below; it outlives this callback.
        let monitors = &mut *(lparam.0 as *mut Vec<(String, RECT)>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &raw mut info.monitorInfo).as_bool() {
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..end]);
            monitors.push((name, info.monitorInfo.rcMonitor));
        }
        BOOL(1)
    }

    let mut monitors: Vec<(String, RECT)> = Vec::new();
    // SAFETY: callback above only touches `monitors` through lparam while
    // this call is in flight.
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_proc),
            LPARAM(std::ptr::addr_of_mut!(monitors) as isize),
        );
    }
    monitors
}
