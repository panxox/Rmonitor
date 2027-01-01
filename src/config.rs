use std::fs;
use std::path::PathBuf;
use std::ptr;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, SYSTEMTIME};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeedUnitStyle {
    /// Complete unit with "/s", e.g. "1.5 K/s", "2.6 M/s".
    Full,
    /// Unit letter without "/s", e.g. "1.5 K", "2.6 M".
    Short,
    /// Numeric value only, no unit suffix, e.g. "1.5", "2.6".
    None,
}

impl Default for SpeedUnitStyle {
    fn default() -> Self {
        Self::Full
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorStyle {
    /// LiteMonitor-inspired comfortable semantic status colors (emerald/amber/coral values).
    LiteMonitor,
    /// Native Windows 11 monochrome (uniform crisp white/dark text).
    Monochrome,
}

impl Default for ColorStyle {
    fn default() -> Self {
        Self::LiteMonitor
    }
}

pub const DEFAULT_FONT_FAMILY: &str = "Microsoft YaHei UI";
pub const DEFAULT_FONT_SIZE: i32 = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub show_net: bool,
    pub show_cpu: bool,
    pub show_mem: bool,
    pub show_gpu: bool,
    pub show_weather: bool,
    pub weather_province: String,
    pub weather_city: String,
    pub refresh_ms: u64,
    pub theme_mode: ThemeMode,
    pub color_style: ColorStyle,
    pub offset_x: i32,
    pub font_family: String,
    pub font_size: i32,
    pub font_bold: bool,
    pub speed_unit_style: SpeedUnitStyle,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            show_net: true,
            show_cpu: true,
            show_mem: true,
            show_gpu: true,
            show_weather: true,
            weather_province: String::new(),
            weather_city: String::new(),
            refresh_ms: 1000,
            theme_mode: ThemeMode::Auto,
            color_style: ColorStyle::LiteMonitor,
            offset_x: 0,
            font_family: DEFAULT_FONT_FAMILY.to_string(),
            font_size: DEFAULT_FONT_SIZE,
            font_bold: true,
            speed_unit_style: SpeedUnitStyle::Full,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Rmonitor").join("config.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, &json)?;
        let _ = fs::remove_file(&path);
        fs::rename(&tmp_path, &path).or_else(|_| fs::write(&path, &json))
    }

    pub fn sanitized(mut self) -> Self {
        self.refresh_ms = self.refresh_ms.clamp(500, 5000);
        self.font_size = self.font_size.clamp(9, 18);
        if self.font_family.trim().is_empty() {
            self.font_family = DEFAULT_FONT_FAMILY.to_string();
        }
        // Ensure at least one metric group remains visible.
        if !self.show_net && !self.show_cpu && !self.show_mem && !self.show_gpu && !self.show_weather {
            self.show_net = true;
            self.show_cpu = true;
        }
        self
    }
}

/// Persisted daily network traffic record (auto-resets when local date changes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyTraffic {
    pub date: String,
    pub up_bytes: u64,
    pub down_bytes: u64,
}

impl DailyTraffic {
    pub fn today_date() -> String {
        let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
        unsafe {
            GetLocalTime(&mut st);
        }
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    }

    pub fn new_today() -> Self {
        Self {
            date: Self::today_date(),
            up_bytes: 0,
            down_bytes: 0,
        }
    }

    pub fn traffic_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA")
            .map(|dir| PathBuf::from(dir).join("Rmonitor").join("traffic.json"))
    }

    pub fn load_today() -> Self {
        let today = Self::today_date();
        let Some(path) = Self::traffic_path() else {
            return Self::new_today();
        };
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::new_today();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(rec) if rec.date == today => rec,
            _ => Self::new_today(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::traffic_path() else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, &json)?;
        let _ = fs::remove_file(&path);
        fs::rename(&tmp_path, &path).or_else(|_| fs::write(&path, &json))
    }

    pub fn add_bytes(&mut self, up_delta: u64, down_delta: u64) {
        let today = Self::today_date();
        if self.date != today {
            self.date = today;
            self.up_bytes = 0;
            self.down_bytes = 0;
        }
        self.up_bytes = self.up_bytes.saturating_add(up_delta);
        self.down_bytes = self.down_bytes.saturating_add(down_delta);
    }

    pub fn reset(&mut self) {
        self.date = Self::today_date();
        self.up_bytes = 0;
        self.down_bytes = 0;
    }
}

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run\0";
const RUN_VALUE_NAME: &str = "Rmonitor\0";

pub fn is_autostart_enabled() -> bool {
    let subkey: Vec<u16> = RUN_SUBKEY.encode_utf16().collect();
    let value_name: Vec<u16> = RUN_VALUE_NAME.encode_utf16().collect();
    let mut hkey: HKEY = ptr::null_mut();

    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return false;
    }

    let mut data_size: u32 = 0;
    let exists = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut data_size,
        ) == ERROR_SUCCESS
            && data_size > 0
    };

    unsafe {
        RegCloseKey(hkey);
    }
    exists
}

pub fn set_autostart(enable: bool) -> bool {
    let subkey: Vec<u16> = RUN_SUBKEY.encode_utf16().collect();
    let value_name: Vec<u16> = RUN_VALUE_NAME.encode_utf16().collect();
    let mut hkey: HKEY = ptr::null_mut();

    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey.as_ptr(), &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return false;
    }

    let ok = if enable {
        let Some(exe) = std::env::current_exe().ok() else {
            unsafe { RegCloseKey(hkey) };
            return false;
        };
        let cmd = format!("\"{}\"\0", exe.display());
        let wide: Vec<u16> = cmd.encode_utf16().collect();
        let byte_len = (wide.len() * std::mem::size_of::<u16>()) as u32;
        unsafe {
            RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                byte_len,
            ) == ERROR_SUCCESS
        }
    } else {
        let del = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
        del == ERROR_SUCCESS || del == ERROR_FILE_NOT_FOUND
    };

    unsafe {
        RegCloseKey(hkey);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_roundtrip_and_sanitize() {
        let cfg = AppConfig {
            show_net: false,
            show_cpu: false,
            show_mem: false,
            show_gpu: false,
            show_weather: false,
            weather_province: String::new(),
            weather_city: String::new(),
            refresh_ms: 100,
            theme_mode: ThemeMode::Dark,
            color_style: ColorStyle::Monochrome,
            offset_x: -12,
            font_family: "".to_string(),
            font_size: 40,
            font_bold: false,
            speed_unit_style: SpeedUnitStyle::Short,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed = serde_json::from_str::<AppConfig>(&json).unwrap().sanitized();
        assert_eq!(parsed.refresh_ms, 500);
        assert!(parsed.show_net);
        assert!(parsed.show_cpu);
        assert_eq!(parsed.theme_mode, ThemeMode::Dark);
        assert_eq!(parsed.color_style, ColorStyle::Monochrome);
        assert_eq!(parsed.offset_x, -12);
        assert_eq!(parsed.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(parsed.font_size, 18);
        assert!(!parsed.font_bold);
        assert_eq!(parsed.speed_unit_style, SpeedUnitStyle::Short);
    }
}
