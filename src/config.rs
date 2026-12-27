use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
};

const RUN_KEY_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APP_REG_NAME: &str = "TimeReminder";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    pub interval_minutes: u32,
    pub display_duration_secs: u32,
    pub time_format: String, // "12h" or "24h"
    pub position: String,    // "top-right", "top-center", "top-left"
    pub hotkey: String,      // "Alt+T"
    #[serde(default)]
    pub run_on_startup: bool,
    #[serde(default)]
    pub ignored_processes: Vec<String>,
    #[serde(default)]
    pub custom_games: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            interval_minutes: 30,
            display_duration_secs: 4,
            time_format: "12h".to_string(),
            position: "top-center".to_string(),
            hotkey: "Alt+T".to_string(),
            run_on_startup: false,
            ignored_processes: Vec::new(),
            custom_games: Vec::new(),
        }
    }
}

pub fn set_run_on_startup_at(
    subkey: &str,
    value_name: &str,
    exe_path: &Path,
    enable: bool,
) -> Result<(), String> {
    let wide_subkey = to_wide_null(subkey);
    let wide_name = to_wide_null(value_name);

    // SAFETY: Modifies the specified HKCU registry key for the current user. Does not require UAC elevation.
    // All wide strings are null-terminated and handles are closed with RegCloseKey in all execution branches.
    unsafe {
        let mut hkey = HKEY::default();
        let res = RegCreateKeyW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_subkey.as_ptr()),
            &mut hkey,
        );
        if res.is_err() {
            return Err("Failed to open or create HKCU Run registry key for writing".to_string());
        }

        if enable {
            let formatted_path = format!("\"{}\"", exe_path.display());
            let wide_val = to_wide_null(&formatted_path);
            // SAFETY: wide_val is a valid null-terminated UTF-16 vector with length wide_val.len() * 2 bytes.
            let slice =
                std::slice::from_raw_parts(wide_val.as_ptr() as *const u8, wide_val.len() * 2);
            let set_res =
                RegSetValueExW(hkey, PCWSTR(wide_name.as_ptr()), 0, REG_SZ, Some(slice));
            let _ = RegCloseKey(hkey);
            if set_res.is_err() {
                return Err("Failed to write to Run registry key".to_string());
            }
        } else {
            let del_res = RegDeleteValueW(hkey, PCWSTR(wide_name.as_ptr()));
            let _ = RegCloseKey(hkey);
            if del_res != ERROR_SUCCESS && del_res != ERROR_FILE_NOT_FOUND {
                return Err(format!(
                    "Failed to delete Run registry value: {:?}",
                    del_res
                ));
            }
        }
        Ok(())
    }
}

pub fn set_run_on_startup(enable: bool) -> Result<(), String> {
    if enable {
        let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
        set_run_on_startup_at(RUN_KEY_SUBKEY, APP_REG_NAME, &exe_path, true)
    } else {
        set_run_on_startup_at(RUN_KEY_SUBKEY, APP_REG_NAME, Path::new(""), false)
    }
}

pub fn check_run_on_startup_at(subkey: &str, value_name: &str) -> bool {
    let wide_subkey = to_wide_null(subkey);
    let wide_name = to_wide_null(value_name);

    // SAFETY: Reads value from the specified HKCU key. All wide strings are null-terminated
    // and the key handle is closed before returning.
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(wide_subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }

        let mut val_type = windows::Win32::System::Registry::REG_VALUE_TYPE(0);
        let mut data_len = 0u32;
        let query_res = RegQueryValueExW(
            hkey,
            PCWSTR(wide_name.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut data_len),
        );
        let _ = RegCloseKey(hkey);
        query_res.is_ok() && data_len > 0
    }
}

pub fn check_run_on_startup() -> bool {
    check_run_on_startup_at(RUN_KEY_SUBKEY, APP_REG_NAME)
}

fn backup_config_file(path: &Path) {
    let mut bak_os = path.as_os_str().to_os_string();
    bak_os.push(".bak");
    let bak_path = std::path::PathBuf::from(bak_os);
    let _ = fs::copy(path, &bak_path);
}

pub fn load_config<P: AsRef<Path>>(path: P) -> Config {
    let p = path.as_ref();
    match fs::read_to_string(p) {
        Ok(content) => {
            let trimmed = content.strip_prefix('\u{FEFF}').unwrap_or(&content);
            if let Ok(cfg) = serde_json::from_str::<Config>(trimmed) {
                return cfg;
            }
            backup_config_file(p);
            Config::default()
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let default = Config::default();
            let _ = save_config(p, &default);
            default
        }
        Err(_) => {
            if p.exists() {
                backup_config_file(p);
            }
            Config::default()
        }
    }
}

pub fn save_config<P: AsRef<Path>>(path: P, cfg: &Config) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(cfg)?;
    let p = path.as_ref();
    let parent = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = p
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let pid = std::process::id();

    let (tmp_path, mut file) = loop {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!("{}.{}.{}.tmp", file_name, pid, seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => break (candidate, f),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };

    let write_res = (|| -> std::io::Result<()> {
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if let Err(e) = fs::rename(&tmp_path, p) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    Ok(())
}

/// Parses hotkey strings like "Alt+T", "Ctrl+Shift+T" into (modifiers, vk_code).
/// Fallbacks to (MOD_ALT, 0x54 for 'T') if unparseable.
pub fn parse_hotkey(hotkey: &str) -> (u32, u32) {
    let mut modifiers = 0u32;
    let mut vk = 0x54u32; // Default 'T'
    for part in hotkey.split('+') {
        let part = part.trim();
        if part.eq_ignore_ascii_case("alt") {
            modifiers |= 0x0001; // MOD_ALT
        } else if part.eq_ignore_ascii_case("ctrl") || part.eq_ignore_ascii_case("control") {
            modifiers |= 0x0002; // MOD_CONTROL
        } else if part.eq_ignore_ascii_case("shift") {
            modifiers |= 0x0004; // MOD_SHIFT
        } else if part.eq_ignore_ascii_case("win") {
            modifiers |= 0x0008; // MOD_WIN
        } else if part.len() == 1 {
            if let Some(c) = part.chars().next() {
                vk = c.to_ascii_uppercase() as u32;
            }
        }
    }
    if modifiers == 0 {
        modifiers = 0x0001; // Default to MOD_ALT
    }
    (modifiers, vk)
}
