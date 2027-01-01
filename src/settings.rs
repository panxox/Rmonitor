use std::collections::BTreeSet;
use std::mem::size_of;
use std::ptr;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, EnumFontFamiliesExW, GetDC, ReleaseDC, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL,
    HBRUSH, HFONT, LOGFONTW, OUT_DEFAULT_PRECIS, TEXTMETRICW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetDlgItem, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowTextW, IsWindow, LoadCursorW, PostMessageW, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, BM_GETCHECK,
    BM_SETCHECK, BS_AUTOCHECKBOX, BS_GROUPBOX, BS_PUSHBUTTON, CBN_SELCHANGE, CBS_DROPDOWNLIST,
    CBS_HASSTRINGS, CB_ADDSTRING, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_SETCURSEL,
    ES_AUTOHSCROLL, GWLP_USERDATA, IDC_ARROW, SM_CXSCREEN, SM_CYSCREEN, SW_RESTORE, SW_SHOW,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD,
    WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    WS_VSCROLL,
};

use crate::config::{AppConfig, ColorStyle, SpeedUnitStyle, ThemeMode};
use crate::metrics::{format_bytes, SystemSnapshot};

pub const ACTION_CONFIG_UPDATED: usize = 1;
pub const ACTION_WEATHER_REFRESH: usize = 2;
pub const ACTION_RESET_TRAFFIC: usize = 3;

const ID_CHK_NET: i32 = 2001;
const ID_CHK_CPU: i32 = 2002;
const ID_CHK_MEM: i32 = 2003;
const ID_CHK_GPU: i32 = 2004;
const ID_CHK_WEATHER: i32 = 2005;

const ID_CMB_FONT: i32 = 2101;
const ID_CMB_SIZE: i32 = 2102;
const ID_CMB_THEME: i32 = 2103;
const ID_CMB_REFRESH: i32 = 2104;
const ID_CMB_NET_UNIT: i32 = 2105;
const ID_CMB_COLOR_STYLE: i32 = 2106;
const ID_CHK_FONT_BOLD: i32 = 2107;

const ID_BTN_LEFT: i32 = 2201;
const ID_BTN_RESET_POS: i32 = 2202;
const ID_BTN_RIGHT: i32 = 2203;
const ID_LBL_OFFSET: i32 = 2204;

const ID_EDT_PROVINCE: i32 = 2301;
const ID_EDT_CITY: i32 = 2302;
const ID_BTN_APPLY_WEATHER: i32 = 2303;

const ID_LBL_TRAFFIC: i32 = 2401;
const ID_BTN_RESET_TRAFFIC: i32 = 2402;

const FONT_SIZES: [i32; 7] = [10, 11, 12, 13, 14, 15, 16];
const REFRESH_RATES: [u64; 3] = [500, 1000, 2000];

struct SettingsState {
    main_hwnd: HWND,
    notify_msg: u32,
    config: Arc<Mutex<AppConfig>>,
    ui_font: HFONT,
}

impl Drop for SettingsState {
    fn drop(&mut self) {
        if !self.ui_font.is_null() {
            unsafe {
                DeleteObject(self.ui_font as _);
            }
            self.ui_font = ptr::null_mut();
        }
    }
}

pub struct SettingsHost {
    hwnd: HWND,
    class_registered: bool,
}

impl SettingsHost {
    pub fn new() -> Self {
        Self {
            hwnd: ptr::null_mut(),
            class_registered: false,
        }
    }

    pub fn open_or_focus(
        &mut self,
        main_hwnd: HWND,
        notify_msg: u32,
        config: Arc<Mutex<AppConfig>>,
        snapshot: Arc<Mutex<SystemSnapshot>>,
    ) {
        if !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) != 0 } {
            unsafe {
                ShowWindow(self.hwnd, SW_RESTORE);
                SetForegroundWindow(self.hwnd);
            }
            self.refresh_traffic_display(&snapshot);
            return;
        }

        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let class_name = to_wide("RmonitorSettingsWindow");

        if !self.class_registered {
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(settings_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: ptr::null_mut(),
                hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
                hbrBackground: (COLOR_BTNFACE as usize + 1) as HBRUSH,
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            if unsafe { RegisterClassExW(&wc) } != 0 {
                self.class_registered = true;
            }
        }

        let win_w = 430;
        let win_h = 502;
        let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        let x = ((screen_w - win_w) / 2).max(40);
        let y = ((screen_h - win_h) / 2).max(40);

        let title = to_wide("Rmonitor 设置");
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE,
                x,
                y,
                win_w,
                win_h,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return;
        }

        let ui_font = create_ui_font("Microsoft YaHei UI", -14);
        let cfg_copy = config.lock().map(|g| g.clone()).unwrap_or_default();
        let snap_copy = snapshot.lock().map(|g| g.clone()).unwrap_or_default();

        let state = Box::new(SettingsState {
            main_hwnd,
            notify_msg,
            config,
            ui_font,
        });

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            build_controls(hwnd, hinstance, ui_font, &cfg_copy, &snap_copy);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
        }

        self.hwnd = hwnd;
    }

    pub fn refresh_traffic_display(&self, snapshot: &Arc<Mutex<SystemSnapshot>>) {
        if self.hwnd.is_null() || unsafe { IsWindow(self.hwnd) == 0 } {
            return;
        }
        let snap = snapshot.lock().map(|g| g.clone()).unwrap_or_default();
        let lbl = unsafe { GetDlgItem(self.hwnd, ID_LBL_TRAFFIC) };
        if !lbl.is_null() {
            let txt = format_traffic_summary(&snap);
            let wide = to_wide(&txt);
            unsafe {
                SetWindowTextW(lbl, wide.as_ptr());
            }
        }
    }

    pub fn close_if_open(&mut self) {
        if !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) != 0 } {
            unsafe {
                DestroyWindow(self.hwnd);
            }
        }
        self.hwnd = ptr::null_mut();
    }
}

fn format_traffic_summary(snap: &SystemSnapshot) -> String {
    let total = snap.today_up_bytes.saturating_add(snap.today_down_bytes);
    format!(
        "今日总计: {}   (↑ {}  /  ↓ {})",
        format_bytes(total),
        format_bytes(snap.today_up_bytes),
        format_bytes(snap.today_down_bytes)
    )
}

/// Enumerates all installed screen fonts on the user's PC (sorted, deduplicated, excluding @vertical).
pub fn enumerate_installed_fonts() -> Vec<String> {
    let mut set: BTreeSet<String> = BTreeSet::new();
    unsafe {
        let hdc = GetDC(ptr::null_mut());
        if !hdc.is_null() {
            let mut lf: LOGFONTW = std::mem::zeroed();
            lf.lfCharSet = DEFAULT_CHARSET;
            EnumFontFamiliesExW(
                hdc,
                &mut lf,
                Some(enum_font_proc),
                (&mut set as *mut BTreeSet<String>) as LPARAM,
                0,
            );
            ReleaseDC(ptr::null_mut(), hdc);
        }
    }
    set.into_iter().collect()
}

unsafe extern "system" fn enum_font_proc(
    lf: *const LOGFONTW,
    _tm: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    if lf.is_null() || lparam == 0 {
        return 1;
    }
    let set = &mut *(lparam as *mut BTreeSet<String>);
    let face = &(*lf).lfFaceName;
    let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
    let name = String::from_utf16_lossy(&face[..len]).trim().to_string();
    if !name.is_empty() && !name.starts_with('@') {
        set.insert(name);
    }
    1
}

unsafe fn build_controls(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    cfg: &AppConfig,
    snap: &SystemSnapshot,
) {
    // Section 1: 显示项目
    add_group(parent, hinst, font, "显示项目", 14, 10, 386, 76);
    add_checkbox(parent, hinst, font, ID_CHK_NET, "网速", 28, 34, 70, 22, cfg.show_net);
    add_checkbox(parent, hinst, font, ID_CHK_CPU, "CPU", 104, 34, 65, 22, cfg.show_cpu);
    add_checkbox(parent, hinst, font, ID_CHK_MEM, "内存", 178, 34, 65, 22, cfg.show_mem);
    add_checkbox(parent, hinst, font, ID_CHK_GPU, "GPU", 252, 34, 65, 22, cfg.show_gpu);
    add_checkbox(parent, hinst, font, ID_CHK_WEATHER, "天气", 324, 34, 66, 22, cfg.show_weather);
    add_label(parent, hinst, font, 0, "提示：勾选或取消后将立即在任务栏生效", 28, 60, 340, 18);

    // Section 2: 字体与外观
    add_group(parent, hinst, font, "字体与外观", 14, 96, 386, 162);
    add_label(parent, hinst, font, 0, "本机字体:", 28, 122, 68, 22);
    let cmb_font = add_combobox(parent, hinst, font, ID_CMB_FONT, 98, 118, 286, 240);
    let fonts = enumerate_installed_fonts();
    let mut selected_font_idx: isize = -1;
    for (idx, name) in fonts.iter().enumerate() {
        let wide = to_wide(name);
        SendMessageW(cmb_font, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
        if *name == cfg.font_family {
            selected_font_idx = idx as isize;
        }
    }
    if selected_font_idx >= 0 {
        SendMessageW(cmb_font, CB_SETCURSEL, selected_font_idx as WPARAM, 0);
    }

    add_label(parent, hinst, font, 0, "字体大小:", 28, 156, 68, 22);
    let cmb_size = add_combobox(parent, hinst, font, ID_CMB_SIZE, 98, 152, 110, 180);
    for (idx, &sz) in FONT_SIZES.iter().enumerate() {
        let label = to_wide(&format!("{sz} px"));
        SendMessageW(cmb_size, CB_ADDSTRING, 0, label.as_ptr() as LPARAM);
        if sz == cfg.font_size {
            SendMessageW(cmb_size, CB_SETCURSEL, idx, 0);
        }
    }

    add_label(parent, hinst, font, 0, "主题:", 224, 156, 40, 22);
    let cmb_theme = add_combobox(parent, hinst, font, ID_CMB_THEME, 266, 152, 118, 120);
    for label in ["跟随系统", "深色模式", "浅色模式"] {
        let wide = to_wide(label);
        SendMessageW(cmb_theme, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
    }
    let theme_idx = match cfg.theme_mode {
        ThemeMode::Auto => 0,
        ThemeMode::Dark => 1,
        ThemeMode::Light => 2,
    };
    SendMessageW(cmb_theme, CB_SETCURSEL, theme_idx, 0);

    add_label(parent, hinst, font, 0, "刷新频率:", 28, 190, 68, 22);
    let cmb_refresh = add_combobox(parent, hinst, font, ID_CMB_REFRESH, 98, 186, 110, 120);
    for (idx, (&ms, label)) in REFRESH_RATES
        .iter()
        .zip(["0.5 秒 (高频)", "1.0 秒 (推荐)", "2.0 秒 (省电)"])
        .enumerate()
    {
        let wide = to_wide(label);
        SendMessageW(cmb_refresh, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
        if cfg.refresh_ms == ms {
            SendMessageW(cmb_refresh, CB_SETCURSEL, idx, 0);
        }
    }

    add_label(parent, hinst, font, 0, "单位:", 224, 190, 40, 22);
    let cmb_unit = add_combobox(parent, hinst, font, ID_CMB_NET_UNIT, 266, 186, 118, 120);
    for label in ["完整显示 (K/s)", "不显示 /s (K)", "不显示单位"] {
        let wide = to_wide(label);
        SendMessageW(cmb_unit, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
    }
    let unit_idx = match cfg.speed_unit_style {
        SpeedUnitStyle::Full => 0,
        SpeedUnitStyle::Short => 1,
        SpeedUnitStyle::None => 2,
    };
    SendMessageW(cmb_unit, CB_SETCURSEL, unit_idx, 0);

    add_label(parent, hinst, font, 0, "配色风格:", 28, 224, 68, 22);
    let cmb_color = add_combobox(parent, hinst, font, ID_CMB_COLOR_STYLE, 98, 220, 146, 100);
    for label in ["LiteMonitor 彩字", "Win11 纯净单色"] {
        let wide = to_wide(label);
        SendMessageW(cmb_color, CB_ADDSTRING, 0, wide.as_ptr() as LPARAM);
    }
    let color_idx = match cfg.color_style {
        ColorStyle::LiteMonitor => 0,
        ColorStyle::Monochrome => 1,
    };
    SendMessageW(cmb_color, CB_SETCURSEL, color_idx, 0);

    add_checkbox(
        parent,
        hinst,
        font,
        ID_CHK_FONT_BOLD,
        "中等加粗 (SemiBold)",
        256,
        222,
        134,
        22,
        cfg.font_bold,
    );

    // Section 3: 任务栏位置微调
    add_group(parent, hinst, font, "任务栏位置微调", 14, 268, 386, 58);
    add_button(parent, hinst, font, ID_BTN_LEFT, "← 左移 12px", 28, 290, 86, 26);
    add_button(parent, hinst, font, ID_BTN_RESET_POS, "重置位置", 122, 290, 74, 26);
    add_button(parent, hinst, font, ID_BTN_RIGHT, "右移 12px →", 204, 290, 86, 26);
    add_label(
        parent,
        hinst,
        font,
        ID_LBL_OFFSET,
        &format!("偏移: {} px", cfg.offset_x),
        302,
        294,
        88,
        20,
    );

    // Section 4: 天气城市（留空自动定位）
    add_group(parent, hinst, font, "天气城市（留空则按 IP 自动定位）", 14, 334, 386, 58);
    add_label(parent, hinst, font, 0, "省:", 28, 358, 24, 22);
    add_edit(parent, hinst, font, ID_EDT_PROVINCE, &cfg.weather_province, 52, 355, 96, 24);
    add_label(parent, hinst, font, 0, "市:", 158, 358, 24, 22);
    add_edit(parent, hinst, font, ID_EDT_CITY, &cfg.weather_city, 182, 355, 96, 24);
    add_button(parent, hinst, font, ID_BTN_APPLY_WEATHER, "应用并刷新", 288, 354, 98, 26);

    // Section 5: 今日流量记录
    add_group(parent, hinst, font, "今日流量记录", 14, 400, 386, 56);
    add_label(
        parent,
        hinst,
        font,
        ID_LBL_TRAFFIC,
        &format_traffic_summary(snap),
        28,
        424,
        274,
        20,
    );
    add_button(parent, hinst, font, ID_BTN_RESET_TRAFFIC, "清零记录", 308, 420, 78, 25);
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;

    match msg {
        WM_COMMAND if !state_ptr.is_null() => {
            let state = &*state_ptr;
            let ctrl_id = (wparam & 0xFFFF) as i32;
            let notif = ((wparam >> 16) & 0xFFFF) as u32;

            let mut updated_config = false;
            let mut action: Option<usize> = None;

            match ctrl_id {
                ID_CHK_NET | ID_CHK_CPU | ID_CHK_MEM | ID_CHK_GPU | ID_CHK_WEATHER => {
                    let checked = SendMessageW(
                        GetDlgItem(hwnd, ctrl_id),
                        BM_GETCHECK,
                        0,
                        0,
                    ) == BST_CHECKED as isize;
                    if let Ok(mut cfg) = state.config.lock() {
                        match ctrl_id {
                            ID_CHK_NET => cfg.show_net = checked,
                            ID_CHK_CPU => cfg.show_cpu = checked,
                            ID_CHK_MEM => cfg.show_mem = checked,
                            ID_CHK_GPU => cfg.show_gpu = checked,
                            ID_CHK_WEATHER => cfg.show_weather = checked,
                            _ => {}
                        }
                        *cfg = cfg.clone().sanitized();
                        sync_checkboxes(hwnd, &cfg);
                        updated_config = true;
                    }
                }
                ID_CMB_FONT if notif == CBN_SELCHANGE => {
                    let cmb = GetDlgItem(hwnd, ID_CMB_FONT);
                    let idx = SendMessageW(cmb, CB_GETCURSEL, 0, 0);
                    if idx >= 0 {
                        let len = SendMessageW(cmb, CB_GETLBTEXTLEN, idx as WPARAM, 0);
                        if len > 0 {
                            let mut buf = vec![0u16; len as usize + 1];
                            SendMessageW(cmb, CB_GETLBTEXT, idx as WPARAM, buf.as_mut_ptr() as LPARAM);
                            let name = String::from_utf16_lossy(&buf[..len as usize]);
                            if let Ok(mut cfg) = state.config.lock() {
                                cfg.font_family = name;
                                updated_config = true;
                            }
                        }
                    }
                }
                ID_CMB_SIZE if notif == CBN_SELCHANGE => {
                    let idx = SendMessageW(GetDlgItem(hwnd, ID_CMB_SIZE), CB_GETCURSEL, 0, 0);
                    if let Some(&sz) = FONT_SIZES.get(idx as usize) {
                        if let Ok(mut cfg) = state.config.lock() {
                            cfg.font_size = sz;
                            updated_config = true;
                        }
                    }
                }
                ID_CMB_THEME if notif == CBN_SELCHANGE => {
                    let idx = SendMessageW(GetDlgItem(hwnd, ID_CMB_THEME), CB_GETCURSEL, 0, 0);
                    let mode = match idx {
                        1 => ThemeMode::Dark,
                        2 => ThemeMode::Light,
                        _ => ThemeMode::Auto,
                    };
                    if let Ok(mut cfg) = state.config.lock() {
                        cfg.theme_mode = mode;
                        updated_config = true;
                    }
                }
                ID_CMB_REFRESH if notif == CBN_SELCHANGE => {
                    let idx = SendMessageW(GetDlgItem(hwnd, ID_CMB_REFRESH), CB_GETCURSEL, 0, 0);
                    if let Some(&ms) = REFRESH_RATES.get(idx as usize) {
                        if let Ok(mut cfg) = state.config.lock() {
                            cfg.refresh_ms = ms;
                            updated_config = true;
                        }
                    }
                }
                ID_CMB_NET_UNIT if notif == CBN_SELCHANGE => {
                    let idx = SendMessageW(GetDlgItem(hwnd, ID_CMB_NET_UNIT), CB_GETCURSEL, 0, 0);
                    let style = match idx {
                        1 => SpeedUnitStyle::Short,
                        2 => SpeedUnitStyle::None,
                        _ => SpeedUnitStyle::Full,
                    };
                    if let Ok(mut cfg) = state.config.lock() {
                        cfg.speed_unit_style = style;
                        updated_config = true;
                    }
                }
                ID_CMB_COLOR_STYLE if notif == CBN_SELCHANGE => {
                    let idx = SendMessageW(GetDlgItem(hwnd, ID_CMB_COLOR_STYLE), CB_GETCURSEL, 0, 0);
                    let style = match idx {
                        1 => ColorStyle::Monochrome,
                        _ => ColorStyle::LiteMonitor,
                    };
                    if let Ok(mut cfg) = state.config.lock() {
                        cfg.color_style = style;
                        updated_config = true;
                    }
                }
                ID_CHK_FONT_BOLD => {
                    let checked = SendMessageW(
                        GetDlgItem(hwnd, ID_CHK_FONT_BOLD),
                        BM_GETCHECK,
                        0,
                        0,
                    ) == BST_CHECKED as isize;
                    if let Ok(mut cfg) = state.config.lock() {
                        cfg.font_bold = checked;
                        updated_config = true;
                    }
                }
                ID_BTN_LEFT | ID_BTN_RIGHT | ID_BTN_RESET_POS => {
                    if let Ok(mut cfg) = state.config.lock() {
                        match ctrl_id {
                            ID_BTN_LEFT => cfg.offset_x = cfg.offset_x.saturating_sub(12),
                            ID_BTN_RIGHT => cfg.offset_x = cfg.offset_x.saturating_add(12),
                            ID_BTN_RESET_POS => cfg.offset_x = 0,
                            _ => {}
                        }
                        let txt = to_wide(&format!("偏移: {} px", cfg.offset_x));
                        SetWindowTextW(GetDlgItem(hwnd, ID_LBL_OFFSET), txt.as_ptr());
                        updated_config = true;
                    }
                }
                ID_BTN_APPLY_WEATHER => {
                    let prov = read_edit_text(GetDlgItem(hwnd, ID_EDT_PROVINCE));
                    let city = read_edit_text(GetDlgItem(hwnd, ID_EDT_CITY));
                    if let Ok(mut cfg) = state.config.lock() {
                        cfg.weather_province = prov;
                        cfg.weather_city = city;
                        updated_config = true;
                    }
                    action = Some(ACTION_WEATHER_REFRESH);
                }
                ID_BTN_RESET_TRAFFIC => {
                    let txt = to_wide("今日总计: 0 B   (↑ 0 B  /  ↓ 0 B)");
                    SetWindowTextW(GetDlgItem(hwnd, ID_LBL_TRAFFIC), txt.as_ptr());
                    action = Some(ACTION_RESET_TRAFFIC);
                }
                _ => {}
            }

            if updated_config {
                PostMessageW(state.main_hwnd, state.notify_msg, ACTION_CONFIG_UPDATED, 0);
            }
            if let Some(act) = action {
                PostMessageW(state.main_hwnd, state.notify_msg, act, 0);
            }
            return 0;
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            if !state_ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(state_ptr));
            }
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn sync_checkboxes(hwnd: HWND, cfg: &AppConfig) {
    let pairs = [
        (ID_CHK_NET, cfg.show_net),
        (ID_CHK_CPU, cfg.show_cpu),
        (ID_CHK_MEM, cfg.show_mem),
        (ID_CHK_GPU, cfg.show_gpu),
        (ID_CHK_WEATHER, cfg.show_weather),
    ];
    for (id, on) in pairs {
        let state = if on { BST_CHECKED } else { BST_UNCHECKED } as WPARAM;
        SendMessageW(GetDlgItem(hwnd, id), BM_SETCHECK, state, 0);
    }
}

unsafe fn read_edit_text(ctrl: HWND) -> String {
    if ctrl.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 64];
    let len = GetWindowTextW(ctrl, buf.as_mut_ptr(), buf.len() as i32);
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize]).trim().to_string()
}

unsafe fn add_group(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    title: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let cls = to_wide("BUTTON");
    let txt = to_wide(title);
    let ctrl = CreateWindowExW(
        0,
        cls.as_ptr(),
        txt.as_ptr(),
        WS_CHILD | WS_VISIBLE | BS_GROUPBOX as u32,
        x,
        y,
        w,
        h,
        parent,
        ptr::null_mut(),
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_label(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    id: i32,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let cls = to_wide("STATIC");
    let txt = to_wide(text);
    let ctrl = CreateWindowExW(
        0,
        cls.as_ptr(),
        txt.as_ptr(),
        WS_CHILD | WS_VISIBLE,
        x,
        y,
        w,
        h,
        parent,
        id as isize as _,
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_checkbox(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    id: i32,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    checked: bool,
) {
    let cls = to_wide("BUTTON");
    let txt = to_wide(text);
    let ctrl = CreateWindowExW(
        0,
        cls.as_ptr(),
        txt.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
        x,
        y,
        w,
        h,
        parent,
        id as isize as _,
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
    let state = if checked { BST_CHECKED } else { BST_UNCHECKED } as WPARAM;
    SendMessageW(ctrl, BM_SETCHECK, state, 0);
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_button(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    id: i32,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let cls = to_wide("BUTTON");
    let txt = to_wide(text);
    let ctrl = CreateWindowExW(
        0,
        cls.as_ptr(),
        txt.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        x,
        y,
        w,
        h,
        parent,
        id as isize as _,
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_combobox(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    id: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) -> HWND {
    let cls = to_wide("COMBOBOX");
    let ctrl = CreateWindowExW(
        0,
        cls.as_ptr(),
        ptr::null(),
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WS_VSCROLL
            | CBS_DROPDOWNLIST as u32
            | CBS_HASSTRINGS as u32,
        x,
        y,
        w,
        h,
        parent,
        id as isize as _,
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
    ctrl
}

#[allow(clippy::too_many_arguments)]
unsafe fn add_edit(
    parent: HWND,
    hinst: HINSTANCE,
    font: HFONT,
    id: i32,
    initial: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    let cls = to_wide("EDIT");
    let txt = to_wide(initial);
    let ctrl = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        cls.as_ptr(),
        txt.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
        x,
        y,
        w,
        h,
        parent,
        id as isize as _,
        hinst,
        ptr::null(),
    );
    SendMessageW(ctrl, WM_SETFONT, font as WPARAM, 1);
}

fn create_ui_font(face: &str, height: i32) -> HFONT {
    let mut face_buf = [0u16; 32];
    for (dst, src) in face_buf.iter_mut().zip(face.encode_utf16().take(31)) {
        *dst = src;
    }
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face_buf.as_ptr(),
        )
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enumerate_installed_fonts_non_empty() {
        let fonts = enumerate_installed_fonts();
        assert!(!fonts.is_empty());
        assert!(fonts.iter().all(|f| !f.starts_with('@')));
    }
}
