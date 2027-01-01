use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, HMENU, ICONINFO, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON,
};

use crate::config::is_autostart_enabled;
use crate::metrics::{format_bytes, SystemSnapshot};

pub const TRAY_UID: u32 = 1;

pub const CMD_OPEN_SETTINGS: usize = 1001;
pub const CMD_AUTOSTART: usize = 1002;
pub const CMD_EXIT: usize = 1999;

pub struct TrayIcon {
    hwnd: HWND,
    callback_msg: u32,
    icon: HICON,
    added: bool,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, callback_msg: u32) -> Self {
        let icon = create_minimal_icon();
        let mut tray = Self {
            hwnd,
            callback_msg,
            icon,
            added: false,
        };
        tray.add();
        tray
    }

    pub fn add(&mut self) {
        let mut nid = self.base_nid("Rmonitor");
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = self.callback_msg;
        nid.hIcon = self.icon;

        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) != 0 };
        self.added = ok;
    }

    pub fn update_tooltip(&self, snap: &SystemSnapshot) {
        if !self.added {
            return;
        }
        let gpu_str = snap
            .gpu_usage
            .map_or_else(|| "--%".to_string(), |g| format!("{:.0}%", g.round()));
        let weather_str = match snap.weather.temp_c {
            Some(t) if !snap.weather.city.is_empty() => format!("{} {}°C", snap.weather.city, t),
            _ => "天气 --°C".to_string(),
        };
        let total_today = snap.today_up_bytes.saturating_add(snap.today_down_bytes);
        let mem_used_gb = snap.mem_used_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let mem_total_gb = snap.mem_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

        let tip = format!(
            "Rmonitor | {}\nCPU {:.0}% | GPU {} | 内存 {:.0}% ({:.1}/{:.1}G)\n今日流量 {}",
            weather_str,
            snap.cpu_usage.round(),
            gpu_str,
            snap.mem_usage.round(),
            mem_used_gb,
            mem_total_gb,
            format_bytes(total_today)
        );

        let mut nid = self.base_nid(&tip);
        nid.uFlags = NIF_TIP;
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn base_nid(&self, tip: &str) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_UID;

        let max_len = nid.szTip.len().saturating_sub(1);
        for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(max_len)) {
            *dst = src;
        }
        nid
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if self.added {
            let nid = self.base_nid("");
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.icon.is_null() {
            unsafe {
                DestroyIcon(self.icon);
            }
            self.icon = ptr::null_mut();
        }
    }
}

/// Minimalist right-click context menu: Today's Traffic summary, Settings Panel, Autostart, Exit.
pub fn show_context_menu(hwnd: HWND, snap: &SystemSnapshot) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }

        let total = snap.today_up_bytes.saturating_add(snap.today_down_bytes);
        let traffic_line = format!(
            "今日流量: {} (↑ {} / ↓ {})",
            format_bytes(total),
            format_bytes(snap.today_up_bytes),
            format_bytes(snap.today_down_bytes)
        );
        append_disabled(menu, &traffic_line);

        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());

        append_str(menu, CMD_OPEN_SETTINGS, "设置主界面...");
        append_check(menu, CMD_AUTOSTART, "开机自启动", is_autostart_enabled());

        AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
        append_str(menu, CMD_EXIT, "退出 Rmonitor");

        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);

        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            ptr::null(),
        );
        DestroyMenu(menu);
    }
}

unsafe fn append_str(menu: HMENU, id: usize, label: &str) {
    let wide = to_wide(label);
    AppendMenuW(menu, MF_STRING, id, wide.as_ptr());
}

unsafe fn append_check(menu: HMENU, id: usize, label: &str, checked: bool) {
    let wide = to_wide(label);
    let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
    AppendMenuW(menu, flags, id, wide.as_ptr());
}

unsafe fn append_disabled(menu: HMENU, label: &str) {
    let wide = to_wide(label);
    AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide.as_ptr());
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Programmatically builds a clean 16x16 minimalist pulse/bar icon (no external .ico required).
fn create_minimal_icon() -> HICON {
    const SIZE: i32 = 16;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE,
            biHeight: -SIZE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }],
    };

    unsafe {
        let mut bits: *mut c_void = ptr::null_mut();
        let color_bmp: HBITMAP =
            CreateDIBSection(ptr::null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if color_bmp.is_null() || bits.is_null() {
            return ptr::null_mut();
        }

        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (SIZE * SIZE) as usize);
        pixels.fill(0x0000_0000);

        let bars: [(i32, i32, i32, i32, u32); 3] = [
            (2, 8, 5, 14, 0xFF38_BDF8),
            (7, 5, 10, 14, 0xFF34_D399),
            (12, 2, 15, 14, 0xFFF3_F4F6),
        ];

        for (x0, y0, x1, y1, argb) in bars {
            for y in y0..y1 {
                for x in x0..x1 {
                    pixels[(y * SIZE + x) as usize] = argb;
                }
            }
        }

        let mask_bmp = CreateBitmap(SIZE, SIZE, 1, 1, ptr::null());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };

        let hicon = CreateIconIndirect(&icon_info);
        DeleteObject(color_bmp as _);
        if !mask_bmp.is_null() {
            DeleteObject(mask_bmp as _);
        }
        hicon
    }
}
