//! System tray icon (Sprint 7): `Shell_NotifyIconW` with a message-only
//! window. The wndproc never touches app state — right-click posts
//! `WM_TRAY_SHOW_MENU` and double-click posts `WM_TRAY_SHOW_OSD` to the
//! main thread's queue, where the owner loop shows the menu / OSD.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFY_ICON_DATA_FLAGS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    GetCursorPos, PostMessageW, RegisterClassW, SetForegroundWindow, TrackPopupMenu, HICON, HMENU,
    MF_DISABLED, MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_BOTTOMALIGN, TPM_LEFTBUTTON,
    TPM_RETURNCMD, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
    WNDCLASS_STYLES, WS_POPUP,
};

/// Callback message from Explorer (value in wParam = icon ID, loword of
/// lParam = mouse message under notify-icon v4).
pub const WM_TRAY_CALLBACK: u32 = 0x0400 + 1;
/// Internal: main loop should pop the tray menu.
pub const WM_TRAY_SHOW_MENU: u32 = 0x0400 + 101;
/// Internal: main loop should show the OSD with current values.
pub const WM_TRAY_SHOW_OSD: u32 = 0x0400 + 102;

const TRAY_ICON_ID: u32 = 1;

const MENU_BRIGHT_UP: usize = 1001;
const MENU_BRIGHT_DOWN: usize = 1002;
const MENU_VOL_UP: usize = 1003;
const MENU_VOL_DOWN: usize = 1004;
const MENU_PANIC: usize = 1005;
const MENU_TOGGLE_ROUTING: usize = 1006;
const MENU_TOGGLE_AUTOSTART: usize = 1008;
const MENU_EXIT: usize = 1007;

// Re-exported for the main loop's menu handling.
pub const MENU_ID_BRIGHT_UP: usize = MENU_BRIGHT_UP;
pub const MENU_ID_BRIGHT_DOWN: usize = MENU_BRIGHT_DOWN;
pub const MENU_ID_VOL_UP: usize = MENU_VOL_UP;
pub const MENU_ID_VOL_DOWN: usize = MENU_VOL_DOWN;
pub const MENU_ID_PANIC: usize = MENU_PANIC;
pub const MENU_ID_TOGGLE_ROUTING: usize = MENU_TOGGLE_ROUTING;
pub const MENU_ID_TOGGLE_AUTOSTART: usize = MENU_TOGGLE_AUTOSTART;
pub const MENU_ID_EXIT: usize = MENU_EXIT;

fn err_text(e: &windows::core::Error) -> String {
    format!("{} (0x{:08X})", e.message(), e.code().0 as u32)
}

/// Tooltip text (pure, unit-tested). Kept short for the 128-char szTip.
pub fn format_tray_tip(brightness_pct: u32, volume_pct: u32, routing_mode: &str) -> String {
    format!("DimmerSound - brightness {brightness_pct}% / volume {volume_pct}% [{routing_mode}]")
}

unsafe extern "system" fn tray_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    if msg == WM_TRAY_CALLBACK {
        let mouse_msg = (lparam.0 & 0xFFFF) as u32;
        let post = match mouse_msg {
            WM_RBUTTONUP | WM_CONTEXTMENU => Some(WM_TRAY_SHOW_MENU),
            WM_LBUTTONDBLCLK => Some(WM_TRAY_SHOW_OSD),
            _ => None,
        };
        if let Some(internal) = post {
            // SAFETY: posting to our own window queue with null params.
            let _ = unsafe { PostMessageW(Some(hwnd), internal, WPARAM(0), LPARAM(0)) };
        }
        return windows::Win32::Foundation::LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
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
            lpfnWndProc: Some(tray_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: HICON::default(),
            hCursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: windows::core::w!("DimmerSoundTray"),
        };
        // SAFETY: statics/module handle/wndproc above outlive registration.
        let atom = unsafe { RegisterClassW(&raw const class) };
        atom != 0
    })
}

/// Load the first suitable image from an embedded .ico and build an HICON.
fn load_icon_from_ico(bytes: &[u8]) -> Result<HICON, String> {
    if bytes.len() < 6 {
        return Err("embedded icon too small".to_string());
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(usize, usize, usize)> = None; // (width, offset, size)
    for i in 0..count {
        let off = 6 + i * 16;
        if off + 16 > bytes.len() {
            break;
        }
        let width = if bytes[off] == 0 {
            256
        } else {
            bytes[off] as usize
        };
        let size = u32::from_le_bytes([
            bytes[off + 8],
            bytes[off + 9],
            bytes[off + 10],
            bytes[off + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            bytes[off + 12],
            bytes[off + 13],
            bytes[off + 14],
            bytes[off + 15],
        ]) as usize;
        let better = match best {
            None => true,
            Some((bw, _, _)) => {
                (bw > 32 && width <= 32)
                    || (width <= 32 && bw <= 32 && width > bw)
                    || (bw > 32 && width > 32 && width < bw)
            }
        };
        if better {
            best = Some((width, offset, size));
        }
    }
    let Some((_, offset, size)) = best else {
        return Err("embedded icon has no images".to_string());
    };
    let slice = bytes
        .get(offset..offset + size)
        .ok_or_else(|| "embedded icon entry out of bounds".to_string())?;
    // SAFETY: slice is one complete ICO image entry (PNG or BMP/DIB).
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::CreateIconFromResourceEx(
            slice,
            true,
            0x0003_0000,
            32,
            32,
            windows::Win32::UI::WindowsAndMessaging::IMAGE_FLAGS(0),
        )
        .map_err(|e| format!("CreateIconFromResourceEx: {}", err_text(&e)))
    }
}

fn wide_array<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (i, u) in text.encode_utf16().take(N - 1).enumerate() {
        out[i] = u;
    }
    out
}

/// The tray icon + its message-only window.
pub struct TrayIcon {
    hwnd: HWND,
}

impl TrayIcon {
    pub fn create(initial_tip: &str) -> Result<Self, String> {
        if !ensure_class_registered() {
            return Err("tray window class registration failed".to_string());
        }
        // Hidden (never shown) popup window rather than HWND_MESSAGE:
        // message-only windows cannot reliably become the foreground
        // window TrackPopupMenu needs for item selection to register.
        // SAFETY: no parent/menu/param pointers; class registered above.
        let hwnd = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                windows::core::w!("DimmerSoundTray"),
                windows::core::w!("DimmerSoundTrayWindow"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(|e| format!("tray window create: {}", err_text(&e)))?;

        let icon_bytes = include_bytes!("../assets/dimmersound.ico");
        let icon = load_icon_from_ico(icon_bytes).unwrap_or_else(|e| {
            logln!("tray: embedded icon failed ({e}); falling back to stock icon");
            // SAFETY: IDI_APPLICATION (32512) is a system-provided stock icon.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::LoadIconW(
                    None,
                    windows::core::PCWSTR(32512 as *const u16),
                )
                .unwrap_or_default()
            }
        });

        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: icon,
            szTip: wide_array::<128>(initial_tip),
            ..Default::default()
        };
        // SAFETY: data is a live struct for the duration of the call.
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &raw const data) };
        if !added.as_bool() {
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err("Shell_NotifyIconW(NIM_ADD) returned false".to_string());
        }
        // Notify-icon v4: mouse event in loword of lParam.
        unsafe {
            data.Anonymous.uVersion = 4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &raw const data);
        }
        Ok(Self { hwnd })
    }

    pub fn update_tip(&self, tip: &str) {
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NOTIFY_ICON_DATA_FLAGS(NIF_TIP.0 | NIF_SHOWTIP.0),
            szTip: wide_array::<128>(tip),
            ..Default::default()
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const data) };
    }

    pub fn remove(&mut self) {
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
        if !self.hwnd.is_invalid() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
            self.hwnd = HWND::default();
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

/// Build and show the tray popup menu on the calling (main) thread.
/// Returns the selected menu ID, or 0 if dismissed.
pub fn show_tray_menu(
    owner_hwnd: HWND,
    brightness_pct: u32,
    volume_pct: u32,
    routing_mode: &str,
    start_on_startup: bool,
) -> usize {
    // SAFETY: menu handle owned locally; destroyed before return.
    let menu: HMENU = match unsafe { CreatePopupMenu() } {
        Ok(m) => m,
        Err(_) => return 0,
    };
    let append =
        |flags: windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS, id: usize, text: &str| {
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: wide is NUL-terminated and lives through the call; the
            // system copies the string.
            let _ = unsafe { AppendMenuW(menu, flags, id, PCWSTR(wide.as_ptr())) };
        };
    append(
        MF_STRING | MF_DISABLED | MF_GRAYED,
        0,
        &format!("Brightness {brightness_pct}%"),
    );
    append(
        MF_STRING | MF_DISABLED | MF_GRAYED,
        0,
        &format!("Volume {volume_pct}%"),
    );
    append(MF_SEPARATOR, 0, "");
    append(MF_STRING, MENU_BRIGHT_UP, "Brightness +");
    append(MF_STRING, MENU_BRIGHT_DOWN, "Brightness -");
    append(MF_STRING, MENU_VOL_UP, "Volume +");
    append(MF_STRING, MENU_VOL_DOWN, "Volume -");
    append(MF_SEPARATOR, 0, "");
    append(
        MF_STRING,
        MENU_TOGGLE_ROUTING,
        &format!("Routing: {routing_mode} (toggle)"),
    );
    append(
        MF_STRING
            | if start_on_startup {
                windows::Win32::UI::WindowsAndMessaging::MF_CHECKED
            } else {
                MF_STRING
            },
        MENU_TOGGLE_AUTOSTART,
        &format!(
            "Start on startup: {}",
            if start_on_startup { "On" } else { "Off" }
        ),
    );
    append(MF_STRING, MENU_PANIC, "Panic reset (Ctrl+Alt+Home)");
    append(MF_SEPARATOR, 0, "");
    append(MF_STRING, MENU_EXIT, "Exit");

    // Standard popup idiom so the menu dismisses correctly.
    // SAFETY: owner_hwnd is our live message-only tray window.
    let _ = unsafe { SetForegroundWindow(owner_hwnd) };
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&raw mut pt) };
    let flags = TPM_BOTTOMALIGN | TPM_LEFTBUTTON | TPM_RETURNCMD;
    // SAFETY: posting WM_NULL to our own window (standard popup idiom).
    let _ = unsafe { PostMessageW(Some(owner_hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    let selected = unsafe {
        TrackPopupMenu(
            menu,
            flags,
            pt.x,
            pt.y,
            None,
            owner_hwnd,
            None::<*const RECT>,
        )
        .0 as usize
    };
    let _ = unsafe { DestroyMenu(menu) };
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_tip_formats_values() {
        assert_eq!(
            format_tray_tip(85, 150, "vb_cable"),
            "DimmerSound - brightness 85% / volume 150% [vb_cable]"
        );
    }

    #[test]
    fn ico_has_a_32px_entry() {
        let bytes = include_bytes!("../assets/dimmersound.ico");
        assert!(bytes.len() > 6);
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        assert!(count >= 1);
        let widths: Vec<usize> = (0..count)
            .map(|i| {
                let b = bytes[6 + i * 16];
                if b == 0 {
                    256
                } else {
                    b as usize
                }
            })
            .collect();
        assert!(widths.contains(&32), "widths={widths:?}");
    }
}
