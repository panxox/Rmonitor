#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod metrics;
mod renderer;
mod settings;
mod taskbar;
mod tray;

use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, TranslateMessage, GWLP_USERDATA,
    IDC_ARROW, LWA_COLORKEY, MSG, WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_ERASEBKGND,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use config::{is_autostart_enabled, set_autostart, AppConfig, DailyTraffic};
use metrics::weather::{fetch_weather, WeatherInfo};
use metrics::{MetricsCollector, SystemSnapshot};
use renderer::{transparent_key, Renderer};
use settings::{
    SettingsHost, ACTION_CONFIG_UPDATED, ACTION_RESET_TRAFFIC, ACTION_WEATHER_REFRESH,
};
use taskbar::{is_light_taskbar, TaskbarHost};
use tray::{show_context_menu, TrayIcon, CMD_AUTOSTART, CMD_EXIT, CMD_OPEN_SETTINGS};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_METRICS_UPDATED: u32 = WM_APP + 2;
const WM_APP_SETTINGS_CHANGED: u32 = WM_APP + 3;
const TIMER_LAYOUT_WATCHDOG: usize = 1;

struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    fn acquire() -> Option<Self> {
        let name: Vec<u16> = "Local\\Rmonitor_SingleInstance_Mutex\0"
            .encode_utf16()
            .collect();
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(Self(handle))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

struct AppState {
    config: Arc<Mutex<AppConfig>>,
    snapshot: Arc<Mutex<SystemSnapshot>>,
    traffic: Arc<Mutex<DailyTraffic>>,
    weather: Arc<Mutex<WeatherInfo>>,
    weather_refresh_req: Arc<AtomicBool>,
    refresh_ms: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    taskbar: TaskbarHost,
    renderer: Renderer,
    settings_host: SettingsHost,
    tray: Option<TrayIcon>,
    light_theme: bool,
    hovered: bool,
    tracking_mouse: bool,
}

impl AppState {
    fn current_config(&self) -> AppConfig {
        self.config.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn sync_layout(&mut self, hwnd: HWND, force_zorder: bool) {
        let cfg = self.current_config();
        let dpi = self.taskbar.dpi();
        let width = self.renderer.preferred_width(&cfg, dpi);
        let _ = self
            .taskbar
            .sync_overlay(hwnd, width, cfg.offset_x, force_zorder);
    }

    fn sync_theme(&mut self, hwnd: HWND) -> bool {
        let cfg = self.current_config();
        let light = is_light_taskbar(cfg.theme_mode);
        let changed = light != self.light_theme;
        self.light_theme = light;
        if changed {
            unsafe {
                SetLayeredWindowAttributes(hwnd, transparent_key(light), 0, LWA_COLORKEY);
            }
        }
        changed
    }

    fn apply_config_change(&mut self, hwnd: HWND) {
        let cfg = self.current_config().sanitized();
        if let Ok(mut guard) = self.config.lock() {
            *guard = cfg.clone();
        }
        self.refresh_ms.store(cfg.refresh_ms, Ordering::Relaxed);
        let _ = cfg.save();
        self.sync_theme(hwnd);
        self.sync_layout(hwnd, true);
        unsafe {
            InvalidateRect(hwnd, ptr::null(), 0);
        }
    }

    fn handle_command(&mut self, hwnd: HWND, cmd: usize) {
        match cmd {
            CMD_OPEN_SETTINGS => {
                self.settings_host.open_or_focus(
                    hwnd,
                    WM_APP_SETTINGS_CHANGED,
                    Arc::clone(&self.config),
                    Arc::clone(&self.snapshot),
                );
            }
            CMD_AUTOSTART => {
                let target = !is_autostart_enabled();
                let _ = set_autostart(target);
            }
            CMD_EXIT => {
                self.settings_host.close_if_open();
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
            _ => {}
        }
    }
}

fn spawn_collector_thread(
    hwnd_raw: usize,
    snapshot: Arc<Mutex<SystemSnapshot>>,
    traffic: Arc<Mutex<DailyTraffic>>,
    weather: Arc<Mutex<WeatherInfo>>,
    refresh_ms: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut collector = MetricsCollector::new();
        let mut last_traffic_save = Instant::now();
        thread::sleep(Duration::from_millis(300));

        while !stop_flag.load(Ordering::Relaxed) {
            let cur_weather = weather.lock().map(|g| g.clone()).unwrap_or_default();
            let (base_up, base_down) = traffic
                .lock()
                .map(|g| (g.up_bytes, g.down_bytes))
                .unwrap_or((0, 0));

            let (snap, up_delta, down_delta) =
                collector.sample(cur_weather, base_up, base_down);

            if let Ok(mut t) = traffic.lock() {
                t.add_bytes(up_delta, down_delta);
                if last_traffic_save.elapsed() >= Duration::from_secs(30) {
                    let _ = t.save();
                    last_traffic_save = Instant::now();
                }
            }

            if let Ok(mut guard) = snapshot.lock() {
                *guard = snap;
            }
            unsafe {
                PostMessageW(hwnd_raw as HWND, WM_APP_METRICS_UPDATED, 0, 0);
            }

            let target_ms = refresh_ms.load(Ordering::Relaxed).clamp(500, 5000);
            let mut slept = 0u64;
            while slept < target_ms && !stop_flag.load(Ordering::Relaxed) {
                let step = (target_ms - slept).min(100);
                thread::sleep(Duration::from_millis(step));
                slept += step;
            }
        }

        // Persist final daily traffic totals cleanly on exit.
        if let Ok(t) = traffic.lock() {
            let _ = t.save();
        }
    })
}

fn spawn_weather_thread(
    hwnd_raw: usize,
    config: Arc<Mutex<AppConfig>>,
    weather: Arc<Mutex<WeatherInfo>>,
    refresh_req: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        const WEATHER_REFRESH_SECS: u64 = 15 * 60;
        let mut elapsed_ms: u64 = WEATHER_REFRESH_SECS * 1000;

        while !stop_flag.load(Ordering::Relaxed) {
            let manual = refresh_req.swap(false, Ordering::Relaxed);
            if manual || elapsed_ms >= WEATHER_REFRESH_SECS * 1000 {
                let (prov, city) = config
                    .lock()
                    .map(|g| (g.weather_province.clone(), g.weather_city.clone()))
                    .unwrap_or_default();

                if let Some(info) = fetch_weather(&prov, &city) {
                    if let Ok(mut guard) = weather.lock() {
                        *guard = info;
                    }
                    unsafe {
                        PostMessageW(hwnd_raw as HWND, WM_APP_METRICS_UPDATED, 0, 0);
                    }
                    elapsed_ms = 0;
                } else {
                    elapsed_ms = (WEATHER_REFRESH_SECS.saturating_sub(60)) * 1000;
                }
            }

            thread::sleep(Duration::from_millis(250));
            elapsed_ms = elapsed_ms.saturating_add(250);
        }
    })
}

fn main() {
    let _instance_guard = match SingleInstanceGuard::acquire() {
        Some(g) => g,
        None => return,
    };

    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let loaded_config = AppConfig::load();
    let light_theme = is_light_taskbar(loaded_config.theme_mode);
    let initial_refresh = loaded_config.refresh_ms;
    let config = Arc::new(Mutex::new(loaded_config));
    let taskbar = TaskbarHost::new();
    let loaded_traffic = DailyTraffic::load_today();
    let mut initial_snap = SystemSnapshot::default();
    initial_snap.today_up_bytes = loaded_traffic.up_bytes;
    initial_snap.today_down_bytes = loaded_traffic.down_bytes;

    let snapshot = Arc::new(Mutex::new(initial_snap));
    let traffic = Arc::new(Mutex::new(loaded_traffic));
    let weather = Arc::new(Mutex::new(WeatherInfo::default()));
    let weather_refresh_req = Arc::new(AtomicBool::new(false));
    let refresh_ms = Arc::new(AtomicU64::new(initial_refresh));
    let stop_flag = Arc::new(AtomicBool::new(false));

    let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
    let class_name: Vec<u16> = "RmonitorTaskbarWidget\0".encode_utf16().collect();

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
        hbrBackground: ptr::null_mut(),
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: ptr::null_mut(),
    };

    if unsafe { RegisterClassExW(&wc) } == 0 {
        return;
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_LAYERED,
            class_name.as_ptr(),
            ptr::null(),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            240,
            44,
            ptr::null_mut(),
            ptr::null_mut(),
            hinstance,
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return;
    }

    unsafe {
        SetLayeredWindowAttributes(hwnd, transparent_key(light_theme), 0, LWA_COLORKEY);
    }

    let mut state = Box::new(AppState {
        config: Arc::clone(&config),
        snapshot: Arc::clone(&snapshot),
        traffic: Arc::clone(&traffic),
        weather: Arc::clone(&weather),
        weather_refresh_req: Arc::clone(&weather_refresh_req),
        refresh_ms: Arc::clone(&refresh_ms),
        stop_flag: Arc::clone(&stop_flag),
        taskbar,
        renderer: Renderer::new(),
        settings_host: SettingsHost::new(),
        tray: None,
        light_theme,
        hovered: false,
        tracking_mouse: false,
    });

    state.sync_layout(hwnd, true);
    state.tray = Some(TrayIcon::new(hwnd, WM_APP_TRAY));

    let state_ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        SetTimer(hwnd, TIMER_LAYOUT_WATCHDOG, 250, None);
    }

    let collector_thread = spawn_collector_thread(
        hwnd as usize,
        snapshot,
        traffic,
        Arc::clone(&weather),
        refresh_ms,
        Arc::clone(&stop_flag),
    );
    let weather_thread = spawn_weather_thread(
        hwnd as usize,
        config,
        weather,
        weather_refresh_req,
        stop_flag,
    );

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        let ptr_val = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
        if !ptr_val.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr_val));
        }
    }

    let _ = collector_thread.join();
    let _ = weather_thread.join();
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;

    if !state_ptr.is_null() {
        let state = &mut *state_ptr;

        if msg == state.taskbar.taskbar_created_msg() && msg != 0 {
            state.taskbar.refresh_handles();
            state.sync_layout(hwnd, true);
            if let Some(ref mut tray) = state.tray {
                tray.add();
            }
            InvalidateRect(hwnd, ptr::null(), 0);
            return 0;
        }

        match msg {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let width = rc.right - rc.left;
                let height = rc.bottom - rc.top;
                let dpi = state.taskbar.dpi();
                let cfg = state.current_config();
                let mut snap = state
                    .snapshot
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if snap.weather.city.is_empty() {
                    if let Ok(w) = state.weather.lock() {
                        snap.weather = w.clone();
                    }
                }

                state.renderer.paint(
                    hdc,
                    width,
                    height,
                    dpi,
                    state.light_theme,
                    state.hovered,
                    &cfg,
                    &snap,
                );
                EndPaint(hwnd, &ps);
                return 0;
            }
            WM_APP_METRICS_UPDATED => {
                let mut snap = state
                    .snapshot
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if let Ok(w) = state.weather.lock() {
                    snap.weather = w.clone();
                }
                if let Some(ref tray) = state.tray {
                    tray.update_tooltip(&snap);
                }
                state.settings_host.refresh_traffic_display(&state.snapshot);
                InvalidateRect(hwnd, ptr::null(), 0);
                return 0;
            }
            WM_APP_SETTINGS_CHANGED => {
                match wparam {
                    ACTION_CONFIG_UPDATED => state.apply_config_change(hwnd),
                    ACTION_WEATHER_REFRESH => {
                        state.weather_refresh_req.store(true, Ordering::Relaxed);
                    }
                    ACTION_RESET_TRAFFIC => {
                        if let Ok(mut t) = state.traffic.lock() {
                            t.reset();
                            let _ = t.save();
                        }
                        if let Ok(mut s) = state.snapshot.lock() {
                            s.today_up_bytes = 0;
                            s.today_down_bytes = 0;
                        }
                    }
                    _ => {}
                }
                return 0;
            }
            WM_TIMER if wparam == TIMER_LAYOUT_WATCHDOG => {
                state.sync_layout(hwnd, false);
                if state.sync_theme(hwnd) {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                return 0;
            }
            WM_SETTINGCHANGE => {
                if state.sync_theme(hwnd) {
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                return 0;
            }
            WM_MOUSEMOVE => {
                if !state.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    state.tracking_mouse = true;
                }
                if !state.hovered {
                    state.hovered = true;
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                return 0;
            }
            WM_MOUSELEAVE => {
                state.tracking_mouse = false;
                if state.hovered {
                    state.hovered = false;
                    InvalidateRect(hwnd, ptr::null(), 0);
                }
                return 0;
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let snap = state
                    .snapshot
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                show_context_menu(hwnd, &snap);
                return 0;
            }
            WM_APP_TRAY => {
                let ev = (lparam as u32) & 0xFFFF;
                if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    let snap = state
                        .snapshot
                        .lock()
                        .map(|g| g.clone())
                        .unwrap_or_default();
                    show_context_menu(hwnd, &snap);
                }
                return 0;
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                state.handle_command(hwnd, cmd);
                return 0;
            }
            WM_DESTROY => {
                KillTimer(hwnd, TIMER_LAYOUT_WATCHDOG);
                state.stop_flag.store(true, Ordering::Relaxed);
                state.settings_host.close_if_open();
                state.tray = None;
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
