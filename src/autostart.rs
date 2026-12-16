//! Start-on-startup registration (Sprint 8.1): the standard per-user
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key. No admin
//! rights needed. `config.toml`'s `start_on_startup` is the source of
//! truth; `apply_setting` reconciles the registry value to it at startup
//! (self-healing if the exe was moved) and on tray-menu toggles.

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::WIN32_ERROR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

const RUN_SUBKEY: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = windows::core::w!("DimmerSound");
const ERROR_FILE_NOT_FOUND: u32 = 2;

/// Registry command value for an exe path (always quoted: paths with
/// spaces are normal for portable exes).
pub fn command_for_path(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

fn check(error: WIN32_ERROR, what: &str) -> Result<(), String> {
    if error.0 == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (Win32 error {})", error.0))
    }
}

/// Open (creating if needed) the HKCU Run key for writing.
fn open_run_key() -> Result<HKEY, String> {
    let mut hkey = HKEY::default();
    // SAFETY: out-params are live locals for the call; subkey is a static
    // literal; no security attributes (system defaults) are requested.
    let error = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &raw mut hkey,
            None,
        )
    };
    check(error, "RegCreateKeyExW(Run)")?;
    Ok(hkey)
}

/// Reconcile the Run value with `enabled`. When enabling, the value is
/// (re)set to `exe_path` quoted; when disabling, our value is deleted
/// (already-absent is success).
pub fn apply_setting(enabled: bool, exe_path: &Path) -> Result<(), String> {
    let hkey = open_run_key()?;
    let result = if enabled {
        let command = command_for_path(exe_path);
        let wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: wide is NUL-terminated and lives through the call; the
        // byte slice covers exactly the wide buffer.
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        check(
            unsafe { RegSetValueExW(hkey, VALUE_NAME, None, REG_SZ, Some(bytes)) },
            "RegSetValueExW(DimmerSound)",
        )
    } else {
        let error = unsafe { RegDeleteValueW(hkey, VALUE_NAME) };
        if error.0 == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            check(error, "RegDeleteValueW(DimmerSound)")
        }
    };
    let _ = unsafe { RegCloseKey(hkey) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_is_always_quoted() {
        assert_eq!(
            command_for_path(Path::new(r"C:\Tools\DimmerSound.exe")),
            "\"C:\\Tools\\DimmerSound.exe\""
        );
        assert_eq!(
            command_for_path(Path::new(r"C:\Program Files\Dimmer Sound\DimmerSound.exe")),
            "\"C:\\Program Files\\Dimmer Sound\\DimmerSound.exe\""
        );
    }
}
