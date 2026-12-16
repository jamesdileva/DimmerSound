//! Portable `config.toml` persistence (Sprint 2).
//!
//! Deliberately dependency-free (ADR-008): the schema is a flat list of
//! `key = value` lines, so a small tolerant parser (documented below) is
//! sufficient and keeps the binary small. Unsupported TOML features
//! (sections, arrays, dotted keys) are not used by this schema.
//!
//! Location (NFR-6): beside the exe for portability when that directory is
//! writable; otherwise `%APPDATA%\DimmerSound\config.toml`. Writability is
//! probed, never assumed. Invalid values fall back to defaults with a
//! warning each — a hand-edited config must never brick startup.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::audio::{MAX_NATIVE_VOLUME_PCT, MAX_VOLUME_PCT};
use crate::dimmer::{clamp_brightness, MAX_BRIGHTNESS_PCT};

pub const CONFIG_FILENAME: &str = "config.toml";
const APPDATA_DIR_NAME: &str = "DimmerSound";
const WRITE_PROBE_FILENAME: &str = ".dimmersound-write-probe";

/// Win32 HOT_KEY_MODIFIERS bits (MOD_NOREPEAT is added at registration time).
pub const MODIFIER_ALT: u32 = 0x0001;
pub const MODIFIER_CONTROL: u32 = 0x0002;
pub const MODIFIER_SHIFT: u32 = 0x0004;
pub const MODIFIER_WIN: u32 = 0x0008;

/// Audio routing mode. `VbCable` (Sprint 4) and `ProcessLoopback`
/// duck-and-compensate (Sprint 5b, ADR-013/014) both exceed 100%.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoutingMode {
    /// Zero-driver process loopback, duck-and-compensate (Sprint 5b).
    ProcessLoopback,
    /// VB-Audio Virtual Cable bridge (primary boost route, Sprint 4).
    #[default]
    VbCable,
}

impl RoutingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProcessLoopback => "process_loopback",
            Self::VbCable => "vb_cable",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "process_loopback" | "loopback" => Some(Self::ProcessLoopback),
            "vb_cable" | "vbcable" | "cable" => Some(Self::VbCable),
            _ => None,
        }
    }
}

/// One remappable hotkey: modifier bitmask + virtual-key code + canonical
/// key label (used for serialisation, e.g. `Up`, `F5`, `Q`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBinding {
    pub modifiers: u32,
    pub vk: u32,
    pub key_label: String,
}

impl HotkeyBinding {
    pub fn new(modifiers: u32, vk: u32, key_label: &str) -> Self {
        Self {
            modifiers,
            vk,
            key_label: key_label.to_string(),
        }
    }

    /// Parse `"ctrl+alt+Up"` style text. Requires at least one modifier.
    /// Returns `None` on anything unrecognised (caller falls back to default).
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text
            .split('+')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() < 2 {
            return None;
        }
        let mut modifiers = 0u32;
        for part in &parts[..parts.len() - 1] {
            modifiers |= match part.to_ascii_lowercase().as_str() {
                "alt" => MODIFIER_ALT,
                "ctrl" | "control" => MODIFIER_CONTROL,
                "shift" => MODIFIER_SHIFT,
                "win" | "windows" | "meta" | "super" => MODIFIER_WIN,
                _ => return None,
            };
        }
        let (vk, key_label) = parse_key_name(parts[parts.len() - 1])?;
        Some(Self::new(modifiers, vk, &key_label))
    }
}

impl fmt::Display for HotkeyBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut labels: Vec<&str> = Vec::new();
        if self.modifiers & MODIFIER_CONTROL != 0 {
            labels.push("Ctrl");
        }
        if self.modifiers & MODIFIER_ALT != 0 {
            labels.push("Alt");
        }
        if self.modifiers & MODIFIER_SHIFT != 0 {
            labels.push("Shift");
        }
        if self.modifiers & MODIFIER_WIN != 0 {
            labels.push("Win");
        }
        labels.push(&self.key_label);
        write!(f, "{}", labels.join("+"))
    }
}

/// Map a key name to its virtual-key code and canonical label.
/// Supported: arrows, Home/End/PgUp/PgDn, Space, Esc, Tab, Enter,
/// Backspace, Delete, Insert, F1–F12, A–Z, 0–9 (case-insensitive).
fn parse_key_name(text: &str) -> Option<(u32, String)> {
    let upper = text.trim().to_ascii_uppercase();
    let named = match upper.as_str() {
        "UP" => Some((0x26, "Up")),
        "DOWN" => Some((0x28, "Down")),
        "LEFT" => Some((0x25, "Left")),
        "RIGHT" => Some((0x27, "Right")),
        "HOME" => Some((0x24, "Home")),
        "END" => Some((0x23, "End")),
        "PAGEUP" => Some((0x21, "PageUp")),
        "PAGEDOWN" => Some((0x22, "PageDown")),
        "SPACE" => Some((0x20, "Space")),
        "ESC" | "ESCAPE" => Some((0x1B, "Escape")),
        "TAB" => Some((0x09, "Tab")),
        "ENTER" | "RETURN" => Some((0x0D, "Enter")),
        "BACKSPACE" => Some((0x08, "Backspace")),
        "DELETE" => Some((0x2E, "Delete")),
        "INSERT" => Some((0x2D, "Insert")),
        _ => None,
    };
    if let Some((vk, label)) = named {
        return Some((vk, label.to_string()));
    }
    if let Some(f_num) = upper.strip_prefix('F') {
        if let Ok(n) = f_num.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some((0x6F + n, format!("F{n}")));
            }
        }
        return None;
    }
    let mut chars = upper.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() || c.is_ascii_digit() => {
            Some((c as u32, c.to_string()))
        }
        _ => None,
    }
}

/// Sprint 2 hotkey set (volume/brightness/panic/exit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyBindings {
    pub brightness_up: HotkeyBinding,
    pub brightness_down: HotkeyBinding,
    pub volume_up: HotkeyBinding,
    pub volume_down: HotkeyBinding,
    pub panic_reset: HotkeyBinding,
    pub exit: HotkeyBinding,
}

impl Default for HotkeyBindings {
    fn default() -> Self {
        Self {
            brightness_up: HotkeyBinding::new(MODIFIER_ALT, 0x26, "Up"),
            brightness_down: HotkeyBinding::new(MODIFIER_ALT, 0x28, "Down"),
            volume_up: HotkeyBinding::new(MODIFIER_CONTROL | MODIFIER_ALT, 0x26, "Up"),
            volume_down: HotkeyBinding::new(MODIFIER_CONTROL | MODIFIER_ALT, 0x28, "Down"),
            panic_reset: HotkeyBinding::new(MODIFIER_CONTROL | MODIFIER_ALT, 0x24, "Home"),
            exit: HotkeyBinding::new(MODIFIER_CONTROL | MODIFIER_ALT, b'Q' as u32, "Q"),
        }
    }
}

/// Persisted application config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub brightness_pct: u32,
    pub volume_pct: u32,
    pub routing_mode: RoutingMode,
    /// Physical render endpoint friendly name for boost output.
    /// Empty = auto-detect (default endpoint unless it is a virtual cable).
    pub output_device: String,
    /// Register in HKCU Run key at startup (Sprint 8.1 autostart setting).
    pub start_on_startup: bool,
    pub hotkeys: HotkeyBindings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            brightness_pct: MAX_BRIGHTNESS_PCT,
            volume_pct: MAX_NATIVE_VOLUME_PCT,
            routing_mode: RoutingMode::default(),
            output_device: String::new(),
            start_on_startup: false,
            hotkeys: HotkeyBindings::default(),
        }
    }
}

fn parse_bool_setting(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Parse the flat `key = value` schema. Invalid entries keep the current
/// (default or previously parsed) value and produce one warning each.
pub fn parse_config_text(text: &str) -> (Config, Vec<String>) {
    let mut config = Config::default();
    let mut warnings = Vec::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx + 1;
        let without_comment = raw_line.split('#').next().unwrap_or("").trim();
        if without_comment.is_empty() {
            continue;
        }
        let Some((raw_key, raw_value)) = without_comment.split_once('=') else {
            warnings.push(format!("line {line_no}: not a key=value line, ignored"));
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase().replace('-', "_");
        let value = raw_value.trim();
        let value = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            &value[1..value.len() - 1]
        } else {
            value
        };

        match key.as_str() {
            "brightness_pct" | "volume_pct" => match value.parse::<u32>() {
                Ok(n) => {
                    if key == "brightness_pct" {
                        config.brightness_pct = clamp_brightness(n);
                    } else {
                        config.volume_pct = n.min(MAX_VOLUME_PCT);
                    }
                }
                Err(_) => warnings.push(format!(
                    "line {line_no}: invalid integer for {key}: {value:?} (keeping default)"
                )),
            },
            "routing_mode" => match RoutingMode::parse(value) {
                Some(mode) => config.routing_mode = mode,
                None => warnings.push(format!(
                    "line {line_no}: unknown routing_mode {value:?} (keeping default)"
                )),
            },
            "output_device" => {
                config.output_device = value.to_string();
            }
            "start_on_startup" => match parse_bool_setting(value) {
                Some(enabled) => config.start_on_startup = enabled,
                None => warnings.push(format!(
                    "line {line_no}: invalid boolean for start_on_startup: {value:?} (keeping default)"
                )),
            },
            _ => {
                let target: Option<&mut HotkeyBinding> = match key.as_str() {
                    "hotkey_brightness_up" => Some(&mut config.hotkeys.brightness_up),
                    "hotkey_brightness_down" => Some(&mut config.hotkeys.brightness_down),
                    "hotkey_volume_up" => Some(&mut config.hotkeys.volume_up),
                    "hotkey_volume_down" => Some(&mut config.hotkeys.volume_down),
                    "hotkey_panic_reset" => Some(&mut config.hotkeys.panic_reset),
                    "hotkey_exit" => Some(&mut config.hotkeys.exit),
                    _ => None,
                };
                match target {
                    Some(binding) => match HotkeyBinding::parse(value) {
                        Some(parsed) => *binding = parsed,
                        None => warnings.push(format!(
                            "line {line_no}: invalid hotkey for {key}: {value:?} (keeping default)"
                        )),
                    },
                    None => warnings.push(format!("line {line_no}: unknown key {key:?}, ignored")),
                }
            }
        }
    }
    (config, warnings)
}

/// Serialise to the flat schema, with a self-documenting header so users can
/// edit the generated file safely.
pub fn serialize_config(config: &Config) -> String {
    format!(
        "# DimmerSound configuration. Edit values and restart the app.\n\
         # Hotkeys: modifiers joined with '+', e.g. \"Ctrl+Alt+Up\".\n\
         # Keys: Up Down Left Right Home End PageUp PageDown Space Escape Tab\n\
         #       Enter Backspace Delete Insert F1-F12 A-Z 0-9\n\
         brightness_pct = {}\n\
         volume_pct = {}\n\
         routing_mode = \"{}\"\n\
         # output_device: physical endpoint friendly name for boosted audio.\n\
         # Empty = auto-detect (see README).\n\
         output_device = \"{}\"\n\
         start_on_startup = {}\n\
         hotkey_brightness_up = \"{}\"\n\
         hotkey_brightness_down = \"{}\"\n\
         hotkey_volume_up = \"{}\"\n\
         hotkey_volume_down = \"{}\"\n\
         hotkey_panic_reset = \"{}\"\n\
         hotkey_exit = \"{}\"\n",
        config.brightness_pct,
        config.volume_pct,
        config.routing_mode.as_str(),
        config.output_device,
        config.start_on_startup,
        config.hotkeys.brightness_up,
        config.hotkeys.brightness_down,
        config.hotkeys.volume_up,
        config.hotkeys.volume_down,
        config.hotkeys.panic_reset,
        config.hotkeys.exit,
    )
}

/// Load config from `path`. Returns `(config, warnings, file_existed)`.
/// Missing/unreadable file yields defaults, never an error path that can
/// prevent startup.
pub fn load_config_file(path: &Path) -> (Config, Vec<String>, bool) {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let (config, warnings) = parse_config_text(&text);
            (config, warnings, true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            (Config::default(), Vec::new(), false)
        }
        Err(e) => (
            Config::default(),
            vec![format!(
                "could not read {}: {e} (using defaults)",
                path.display()
            )],
            false,
        ),
    }
}

/// Save config, creating parent directories. Plain write (ADR-008): the file
/// is tiny, loads fall back to defaults on corruption, and atomic replace
/// (MoveFileEx) is deferred until there is a reason to pay for it.
pub fn save_config_file(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, serialize_config(config))
}

/// Choose the config path (NFR-6): exe dir if writable, else the
/// `%APPDATA%\DimmerSound\` fallback, else (last resort) the exe dir so the
/// caller surfaces a save error instead of silently writing elsewhere.
pub fn resolve_config_path(
    exe_dir: Option<&Path>,
    appdata_dir: Option<&Path>,
    is_writable: &dyn Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(exe_dir) = exe_dir {
        if is_writable(exe_dir) {
            return exe_dir.join(CONFIG_FILENAME);
        }
    }
    if let Some(appdata_dir) = appdata_dir {
        return appdata_dir.join(APPDATA_DIR_NAME).join(CONFIG_FILENAME);
    }
    match exe_dir {
        Some(exe_dir) => exe_dir.join(CONFIG_FILENAME),
        None => PathBuf::from(CONFIG_FILENAME),
    }
}

/// Probe directory writability with a create-and-delete sentinel file.
fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(WRITE_PROBE_FILENAME);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The real config path for this process (exe dir probed, `%APPDATA%` fallback).
pub fn default_config_path() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let appdata_dir = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    resolve_config_path(exe_dir.as_deref(), appdata_dir.as_deref(), &is_dir_writable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_defaults() {
        let (config, warnings) = parse_config_text("");
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn parses_scalars_with_clamps() {
        let (config, warnings) = parse_config_text(
            "brightness_pct = 3\nvolume_pct = 999\nrouting_mode = \"vb_cable\" # comment\n",
        );
        assert_eq!(config.brightness_pct, 15, "brightness clamps to floor");
        assert_eq!(config.volume_pct, MAX_VOLUME_PCT);
        assert_eq!(config.routing_mode, RoutingMode::VbCable);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn invalid_values_warn_and_keep_defaults() {
        let (config, warnings) = parse_config_text(
            "brightness_pct = loud\nrouting_mode = carrier_pigeon\nhotkey_exit = Alt+Banana\nwat = 1\nno equals here\n",
        );
        assert_eq!(config.brightness_pct, MAX_BRIGHTNESS_PCT);
        assert_eq!(config.routing_mode, RoutingMode::VbCable);
        assert_eq!(config.hotkeys.exit, HotkeyBindings::default().exit);
        assert_eq!(warnings.len(), 5, "{warnings:?}");
    }

    #[test]
    fn parses_hotkey_bindings() {
        let (config, warnings) =
            parse_config_text("hotkey_volume_up = Control+Down\nhotkey_exit = win+f5\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        let up = &config.hotkeys.volume_up;
        assert_eq!(up.modifiers, MODIFIER_CONTROL);
        assert_eq!(up.vk, 0x28);
        assert_eq!(up.to_string(), "Ctrl+Down");
        let exit = &config.hotkeys.exit;
        assert_eq!(exit.modifiers, MODIFIER_WIN);
        assert_eq!(exit.vk, 0x74, "F5");
        assert_eq!(exit.key_label, "F5");
    }

    #[test]
    fn hotkey_requires_modifier_and_known_key() {
        assert!(HotkeyBinding::parse("Up").is_none());
        assert!(HotkeyBinding::parse("Alt+").is_none());
        assert!(HotkeyBinding::parse("Alt+Banana").is_none());
        assert!(HotkeyBinding::parse("Hyper+Up").is_none());
        let letter = HotkeyBinding::parse("ctrl+alt+q").expect("letter key");
        assert_eq!(letter.vk, b'Q' as u32);
        assert_eq!(letter.to_string(), "Ctrl+Alt+Q");
    }

    #[test]
    fn serialize_round_trips() {
        let custom = Config {
            brightness_pct: 42,
            volume_pct: 37,
            routing_mode: RoutingMode::VbCable,
            output_device: "Headphones (LIT)".to_string(),
            start_on_startup: true,
            hotkeys: HotkeyBindings {
                volume_down: HotkeyBinding::parse("Shift+Left").expect("binding"),
                ..Default::default()
            },
        };
        let text = serialize_config(&custom);
        let (parsed, warnings) = parse_config_text(&text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(parsed, custom);
    }

    #[test]
    fn default_bindings_match_documented_hotkeys() {
        let b = HotkeyBindings::default();
        assert_eq!(b.brightness_up.to_string(), "Alt+Up");
        assert_eq!(b.brightness_down.to_string(), "Alt+Down");
        assert_eq!(b.volume_up.to_string(), "Ctrl+Alt+Up");
        assert_eq!(b.volume_down.to_string(), "Ctrl+Alt+Down");
        assert_eq!(b.panic_reset.to_string(), "Ctrl+Alt+Home");
        assert_eq!(b.exit.to_string(), "Ctrl+Alt+Q");
    }

    #[test]
    fn routing_mode_spellings() {
        assert_eq!(
            RoutingMode::parse("process_loopback"),
            Some(RoutingMode::ProcessLoopback)
        );
        assert_eq!(RoutingMode::parse("VB-Cable"), Some(RoutingMode::VbCable));
        assert_eq!(
            RoutingMode::parse("  vb_cable  "),
            Some(RoutingMode::VbCable)
        );
        assert_eq!(RoutingMode::parse("carrier_pigeon"), None);
    }

    #[test]
    fn path_resolution_prefers_writable_exe_dir() {
        let exe = Path::new(r"C:\app");
        let appdata = Path::new(r"C:\Users\x\AppData\Roaming");
        let writable = resolve_config_path(Some(exe), Some(appdata), &|_| true);
        assert_eq!(writable, exe.join(CONFIG_FILENAME));
        let fallback = resolve_config_path(Some(exe), Some(appdata), &|_| false);
        assert_eq!(
            fallback,
            appdata.join(APPDATA_DIR_NAME).join(CONFIG_FILENAME)
        );
        let last_resort = resolve_config_path(Some(exe), None, &|_| false);
        assert_eq!(last_resort, exe.join(CONFIG_FILENAME));
    }

    #[test]
    fn quoted_values_and_whitespace() {
        let (config, warnings) = parse_config_text("  brightness_pct=  \"80\"  \nvolume_pct=55\n");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(config.brightness_pct, 80);
        assert_eq!(config.volume_pct, 55);
    }
}
