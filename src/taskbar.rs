use std::mem::size_of;
use std::ptr;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowRect,
    IsWindow, IsWindowVisible, RegisterWindowMessageW, SetWindowPos, ShowWindow, GW_HWNDPREV,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE,
};

use crate::config::ThemeMode;

/// Screen-space docking rectangle positioned directly over the Windows taskbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub struct TaskbarHost {
    shell_tray_wnd: HWND,
    tray_notify_wnd: HWND,
    taskbar_created_msg: u32,
    last_dock: Option<DockRect>,
    hidden_for_fullscreen: bool,
}

impl TaskbarHost {
    pub fn new() -> Self {
        let msg_name: Vec<u16> = "TaskbarCreated\0".encode_utf16().collect();
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(msg_name.as_ptr()) };

        let mut host = Self {
            shell_tray_wnd: ptr::null_mut(),
            tray_notify_wnd: ptr::null_mut(),
            taskbar_created_msg,
            last_dock: None,
            hidden_for_fullscreen: false,
        };
        host.refresh_handles();
        host
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn refresh_handles(&mut self) -> bool {
        let tray_class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        let notify_class: Vec<u16> = "TrayNotifyWnd\0".encode_utf16().collect();

        let shell = unsafe { FindWindowW(tray_class.as_ptr(), ptr::null()) };
        if shell.is_null() {
            self.shell_tray_wnd = ptr::null_mut();
            self.tray_notify_wnd = ptr::null_mut();
            self.last_dock = None;
            return false;
        }

        let notify =
            unsafe { FindWindowExW(shell, ptr::null_mut(), notify_class.as_ptr(), ptr::null()) };
        self.shell_tray_wnd = shell;
        self.tray_notify_wnd = notify;
        self.last_dock = None;
        true
    }

    pub fn is_valid(&self) -> bool {
        !self.shell_tray_wnd.is_null() && unsafe { IsWindow(self.shell_tray_wnd) != 0 }
    }

    pub fn dpi(&self) -> u32 {
        if !self.shell_tray_wnd.is_null() {
            let d = unsafe { GetDpiForWindow(self.shell_tray_wnd) };
            if d >= 72 {
                return d;
            }
        }
        96
    }

    /// Positions the top-most non-activating overlay directly over the taskbar in screen coordinates,
    /// and hides it automatically while a fullscreen application covers the taskbar.
    pub fn sync_overlay(
        &mut self,
        widget_hwnd: HWND,
        desired_width: i32,
        offset_x: i32,
        force_zorder: bool,
    ) -> Option<DockRect> {
        if !self.is_valid() && !self.refresh_handles() {
            return None;
        }

        if self.tray_notify_wnd.is_null() || unsafe { IsWindow(self.tray_notify_wnd) == 0 } {
            let notify_class: Vec<u16> = "TrayNotifyWnd\0".encode_utf16().collect();
            self.tray_notify_wnd = unsafe {
                FindWindowExW(
                    self.shell_tray_wnd,
                    ptr::null_mut(),
                    notify_class.as_ptr(),
                    ptr::null(),
                )
            };
        }

        let taskbar_visible = unsafe { IsWindowVisible(self.shell_tray_wnd) != 0 };
        if !taskbar_visible || self.is_fullscreen_active(widget_hwnd) {
            if !self.hidden_for_fullscreen {
                unsafe {
                    ShowWindow(widget_hwnd, SW_HIDE);
                }
                self.hidden_for_fullscreen = true;
            }
            return None;
        }

        let dock = self.compute_screen_dock_rect(desired_width, offset_x)?;

        let geom_changed = self.last_dock != Some(dock);
        let was_hidden = self.hidden_for_fullscreen;
        let below_taskbar = !is_above_taskbar(widget_hwnd, self.shell_tray_wnd);

        if geom_changed || was_hidden {
            let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
            if !force_zorder && !below_taskbar && !was_hidden {
                flags |= SWP_NOZORDER;
            }
            unsafe {
                SetWindowPos(
                    widget_hwnd,
                    HWND_TOPMOST,
                    dock.x,
                    dock.y,
                    dock.width,
                    dock.height,
                    flags,
                );
            }
            self.last_dock = Some(dock);
            self.hidden_for_fullscreen = false;
        } else if force_zorder || below_taskbar {
            // Only lift Z-order silently without triggering a redraw flash.
            unsafe {
                SetWindowPos(
                    widget_hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW,
                );
            }
        }

        Some(dock)
    }

    pub fn compute_screen_dock_rect(&self, desired_width: i32, offset_x: i32) -> Option<DockRect> {
        if self.shell_tray_wnd.is_null() {
            return None;
        }

        let mut shell_rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(self.shell_tray_wnd, &mut shell_rect) } == 0 {
            return None;
        }

        let shell_w = (shell_rect.right - shell_rect.left).max(1);
        let shell_h = (shell_rect.bottom - shell_rect.top).max(1);

        let dpi = self.dpi() as i32;
        // Match native Windows 11 tray icon spacing (14px @ 96 DPI).
        let gap = (14 * dpi) / 96;

        let notify_left_rel = if !self.tray_notify_wnd.is_null() {
            let mut notify_rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if unsafe { GetWindowRect(self.tray_notify_wnd, &mut notify_rect) } != 0 {
                notify_rect.left - shell_rect.left
            } else {
                shell_w - gap
            }
        } else {
            shell_w - gap
        };

        let rel = calculate_dock_geometry(
            shell_w,
            shell_h,
            notify_left_rel,
            desired_width,
            gap,
            offset_x,
        );

        Some(DockRect {
            x: shell_rect.left + rel.x,
            y: shell_rect.top + rel.y,
            width: rel.width,
            height: rel.height,
        })
    }

    fn is_fullscreen_active(&self, self_hwnd: HWND) -> bool {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() || fg == self_hwnd || fg == self.shell_tray_wnd {
            return false;
        }

        // Ignore desktop shell windows (Progman / WorkerW / Shell_TrayWnd).
        let mut cls_buf = [0u16; 64];
        let len = unsafe { GetClassNameW(fg, cls_buf.as_mut_ptr(), cls_buf.len() as i32) };
        if len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..len as usize]);
            if cls == "Progman" || cls == "WorkerW" || cls == "Shell_TrayWnd" {
                return false;
            }
        }

        let mut fg_rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(fg, &mut fg_rect) } == 0 {
            return false;
        }

        let monitor = unsafe { MonitorFromWindow(self.shell_tray_wnd, MONITOR_DEFAULTTOPRIMARY) };
        if monitor.is_null() {
            return false;
        }

        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut mi) } == 0 {
            return false;
        }

        let mr = mi.rcMonitor;
        fg_rect.left <= mr.left
            && fg_rect.top <= mr.top
            && fg_rect.right >= mr.right
            && fg_rect.bottom >= mr.bottom
    }
}

fn is_above_taskbar(widget_hwnd: HWND, shell_tray_wnd: HWND) -> bool {
    if widget_hwnd.is_null() || shell_tray_wnd.is_null() {
        return false;
    }
    let mut cur = unsafe { GetWindow(shell_tray_wnd, GW_HWNDPREV) };
    let mut steps = 0;
    while !cur.is_null() && steps < 256 {
        if cur == widget_hwnd {
            return true;
        }
        cur = unsafe { GetWindow(cur, GW_HWNDPREV) };
        steps += 1;
    }
    false
}

pub(crate) fn calculate_dock_geometry(
    shell_w: i32,
    shell_h: i32,
    notify_left_rel: i32,
    desired_width: i32,
    gap: i32,
    offset_x: i32,
) -> DockRect {
    let width = desired_width.clamp(60, (shell_w - gap * 2).max(60));
    let raw_x = notify_left_rel - width - gap + offset_x;
    let max_x = (shell_w - width).max(0);
    let x = raw_x.clamp(0, max_x);

    // Leave a minimal vertical margin so larger font sizes (14-16px) never clip inside a 48px taskbar.
    let v_pad = if shell_h >= 40 { 2 } else { 1 };
    let height = (shell_h - v_pad * 2).max(24);
    let y = (shell_h - height) / 2;

    DockRect {
        x,
        y,
        width,
        height,
    }
}

/// Returns true if the taskbar should render in Light theme, false for Dark theme.
pub fn is_light_taskbar(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => true,
        ThemeMode::Dark => false,
        ThemeMode::Auto => query_system_uses_light_theme().unwrap_or(false),
    }
}

fn query_system_uses_light_theme() -> Option<bool> {
    let subkey: Vec<u16> =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16()
            .collect();
    let value_name: Vec<u16> = "SystemUsesLightTheme\0".encode_utf16().collect();

    let mut hkey: HKEY = ptr::null_mut();
    let status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS || hkey.is_null() {
        return None;
    }

    let mut val: u32 = 0;
    let mut val_type: u32 = 0;
    let mut val_size: u32 = std::mem::size_of::<u32>() as u32;

    let ok = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            ptr::null_mut(),
            &mut val_type,
            (&mut val as *mut u32) as *mut u8,
            &mut val_size,
        ) == ERROR_SUCCESS
            && val_type == REG_DWORD
    };

    unsafe {
        RegCloseKey(hkey);
    }

    if ok {
        Some(val != 0)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_dock_geometry() {
        let dock = calculate_dock_geometry(1920, 48, 1680, 240, 8, 0);
        assert_eq!(dock.x, 1680 - 240 - 8);
        assert_eq!(dock.y, 2);
        assert_eq!(dock.width, 240);
        assert_eq!(dock.height, 44);

        let clamped = calculate_dock_geometry(400, 48, 100, 240, 8, -500);
        assert_eq!(clamped.x, 0);
    }
}
