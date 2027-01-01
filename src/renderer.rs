use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreateSolidBrush, DeleteDC,
    DeleteObject, DrawTextW, FillRect, GetStockObject, RoundRect, SelectObject, SetBkMode,
    SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOCLIP, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, HBITMAP, HDC, HFONT, HGDIOBJ, NULL_PEN,
    OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
};

use crate::config::{AppConfig, SpeedUnitStyle};
use crate::metrics::{format_speed, SystemSnapshot};

/// Helper to pack RGB into Win32 COLORREF (0x00BBGGRR).
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Transparent color key matched to the taskbar theme so anti-aliased text edges blend cleanly.
pub const fn transparent_key(light: bool) -> u32 {
    if light {
        rgb(242, 243, 245)
    } else {
        rgb(24, 25, 28)
    }
}

#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    hover_bg: u32,
    label: u32,
    text: u32,
    warn: u32,
    crit: u32,
}

impl Palette {
    /// Native Windows 11 taskbar monochrome palette (unified crisp contrast for both labels & values).
    fn for_theme(light: bool) -> Self {
        if light {
            Self {
                bg: transparent_key(true),
                hover_bg: rgb(228, 232, 238),
                label: rgb(20, 22, 26),
                text: rgb(20, 22, 26),
                warn: rgb(194, 102, 10),
                crit: rgb(208, 38, 38),
            }
        } else {
            Self {
                bg: transparent_key(false),
                hover_bg: rgb(42, 45, 52),
                label: rgb(255, 255, 255),
                text: rgb(255, 255, 255),
                warn: rgb(251, 191, 36),
                crit: rgb(248, 113, 113),
            }
        }
    }

    fn load_color(&self, pct: f32) -> u32 {
        if pct >= 92.0 {
            self.crit
        } else if pct >= 85.0 {
            self.warn
        } else {
            self.text
        }
    }
}

struct BackBuffer {
    dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    width: i32,
    height: i32,
}

impl BackBuffer {
    fn new(target_hdc: HDC, width: i32, height: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(target_hdc);
            if dc.is_null() {
                return None;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down 32-bit DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed()],
            };

            let mut bits: *mut c_void = ptr::null_mut();
            let dib = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            if dib.is_null() {
                DeleteDC(dc);
                return None;
            }

            let old_bmp = SelectObject(dc, dib as _);
            Some(Self {
                dc,
                dib,
                old_bmp,
                width,
                height,
            })
        }
    }
}

impl Drop for BackBuffer {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                if !self.old_bmp.is_null() {
                    SelectObject(self.dc, self.old_bmp);
                }
                if !self.dib.is_null() {
                    DeleteObject(self.dib as _);
                }
                DeleteDC(self.dc);
            }
        }
    }
}

pub struct Renderer {
    cached_dpi: u32,
    cached_font_family: String,
    cached_font_size: i32,
    main_font: HFONT,
    back_buffer: Option<BackBuffer>,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            cached_dpi: 0,
            cached_font_family: String::new(),
            cached_font_size: 0,
            main_font: ptr::null_mut(),
            back_buffer: None,
        }
    }

    fn metric_scale(cfg: &AppConfig, dpi: u32) -> f64 {
        (dpi as f64 / 96.0) * (cfg.font_size.clamp(9, 18) as f64 / 12.0)
    }

    fn net_base_width(style: SpeedUnitStyle) -> i32 {
        match style {
            SpeedUnitStyle::Full => 56,
            SpeedUnitStyle::Short => 46,
            SpeedUnitStyle::None => 38,
        }
    }

    /// Calculates compact required widget width in physical pixels for the active metrics, font size & DPI.
    pub fn preferred_width(&self, cfg: &AppConfig, dpi: u32) -> i32 {
        let s = Self::metric_scale(cfg, dpi);
        let px = |v: i32| ((v as f64) * s).round() as i32;

        let has_net = cfg.show_net;
        let has_core = cfg.show_cpu || cfg.show_mem;
        let has_gpu_weather = cfg.show_gpu || cfg.show_weather;

        let mut cols = 0;
        let mut total = px(8); // subtle left + right outer margin

        if has_net {
            total += px(Self::net_base_width(cfg.speed_unit_style));
            cols += 1;
        }
        if has_core {
            total += px(54);
            cols += 1;
        }
        if has_gpu_weather {
            total += px(58);
            cols += 1;
        }

        if cols > 1 {
            total += (cols - 1) * px(14); // uniform Win11 native tray spacing (14px @ 96 DPI)
        }

        total.max(px(58))
    }

    fn ensure_fonts(&mut self, cfg: &AppConfig, dpi: u32) {
        if self.cached_dpi == dpi
            && self.cached_font_size == cfg.font_size
            && self.cached_font_family == cfg.font_family
            && !self.main_font.is_null()
        {
            return;
        }
        self.destroy_fonts();

        let height_px = -(((cfg.font_size.clamp(9, 18) as f64) * (dpi as f64 / 96.0)).round() as i32);
        self.main_font = create_font(&cfg.font_family, height_px, FW_NORMAL as i32);
        self.cached_dpi = dpi;
        self.cached_font_size = cfg.font_size;
        self.cached_font_family = cfg.font_family.clone();
    }

    fn destroy_fonts(&mut self) {
        unsafe {
            if !self.main_font.is_null() {
                DeleteObject(self.main_font as _);
                self.main_font = ptr::null_mut();
            }
        }
    }

    /// Cached double-buffered offscreen 32-bit DIB render to eliminate flicker and GDI churn.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        target_hdc: HDC,
        width: i32,
        height: i32,
        dpi: u32,
        light_theme: bool,
        hovered: bool,
        cfg: &AppConfig,
        snap: &SystemSnapshot,
    ) {
        if width <= 0 || height <= 0 {
            return;
        }
        self.ensure_fonts(cfg, dpi);

        let needs_alloc = match self.back_buffer {
            Some(ref bb) => bb.width != width || bb.height != height,
            None => true,
        };
        if needs_alloc {
            self.back_buffer = BackBuffer::new(target_hdc, width, height);
        }

        let Some(ref bb) = self.back_buffer else {
            return;
        };

        unsafe {
            self.draw_contents(bb.dc, width, height, dpi, light_theme, hovered, cfg, snap);
            BitBlt(target_hdc, 0, 0, width, height, bb.dc, 0, 0, SRCCOPY);
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_contents(
        &self,
        hdc: HDC,
        width: i32,
        height: i32,
        dpi: u32,
        light_theme: bool,
        hovered: bool,
        cfg: &AppConfig,
        snap: &SystemSnapshot,
    ) {
        let palette = Palette::for_theme(light_theme);
        let s = Self::metric_scale(cfg, dpi);
        let px = |v: i32| ((v as f64) * s).round() as i32;
        let dpi_px = |v: i32| ((v as f64) * (dpi as f64 / 96.0)).round() as i32;

        // Fill base background with theme-matched transparent color key
        let full_rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let bg_brush = CreateSolidBrush(palette.bg);
        FillRect(hdc, &full_rect, bg_brush);
        DeleteObject(bg_brush as _);

        // Subtle Windows 11 taskbar hover pill
        if hovered {
            let hover_brush = CreateSolidBrush(palette.hover_bg);
            let old_brush = SelectObject(hdc, hover_brush as _);
            let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
            let radius = dpi_px(6);
            RoundRect(hdc, 0, 1, width, height - 1, radius, radius);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);
            DeleteObject(hover_brush as _);
        }

        SetBkMode(hdc, TRANSPARENT as i32);
        let old_font = SelectObject(hdc, self.main_font as _);

        let pad_x = px(4);
        let col_gap = px(14);
        // Adaptive vertical inset so 10-16px fonts fit cleanly without vertical clipping.
        let v_inset = if cfg.font_size >= 14 {
            dpi_px(1)
        } else {
            dpi_px(2)
        };
        let inner_h = (height - v_inset * 2).max(16);
        let mid_y = v_inset + inner_h / 2;
        let top_row = (v_inset, mid_y);
        let bot_row = (mid_y, height - v_inset);

        let mut cursor_x = pad_x;
        let mut drawn_cols = 0;

        // Column 1: Network speed (centered arrow slot + right-aligned speed)
        if cfg.show_net {
            let col_w = px(Self::net_base_width(cfg.speed_unit_style));
            let slot_w = px(10);
            let up_str = format_speed(snap.net_up_bps, cfg.speed_unit_style)
                .trim()
                .to_string();
            let down_str = format_speed(snap.net_down_bps, cfg.speed_unit_style)
                .trim()
                .to_string();

            self.draw_slot_value_row(
                hdc,
                cursor_x,
                slot_w,
                col_w,
                top_row,
                "↑",
                &up_str,
                palette.label,
                palette.text,
            );
            self.draw_slot_value_row(
                hdc,
                cursor_x,
                slot_w,
                col_w,
                bot_row,
                "↓",
                &down_str,
                palette.label,
                palette.text,
            );

            cursor_x += col_w;
            drawn_cols += 1;
        }

        // Column 2: CPU & 内存 (clean native typography, centered 26px label slot + right-aligned %)
        if cfg.show_cpu || cfg.show_mem {
            if drawn_cols > 0 {
                cursor_x += col_gap;
            }
            let col_w = px(54);
            let slot_w = px(26);

            if cfg.show_cpu {
                let cpu_text = format!("{:.0}%", snap.cpu_usage.round().clamp(0.0, 100.0));
                self.draw_slot_value_row(
                    hdc,
                    cursor_x,
                    slot_w,
                    col_w,
                    if cfg.show_mem { top_row } else { (v_inset, height - v_inset) },
                    "CPU",
                    &cpu_text,
                    palette.label,
                    palette.load_color(snap.cpu_usage),
                );
            }
            if cfg.show_mem {
                let mem_text = format!("{:.0}%", snap.mem_usage.round().clamp(0.0, 100.0));
                self.draw_slot_value_row(
                    hdc,
                    cursor_x,
                    slot_w,
                    col_w,
                    if cfg.show_cpu { bot_row } else { (v_inset, height - v_inset) },
                    "内存",
                    &mem_text,
                    palette.label,
                    palette.load_color(snap.mem_usage),
                );
            }

            cursor_x += col_w;
            drawn_cols += 1;
        }

        // Column 3: GPU & 天气 (城市 + 当前气温)
        if cfg.show_gpu || cfg.show_weather {
            if drawn_cols > 0 {
                cursor_x += col_gap;
            }
            let col_w = px(58);
            let slot_w = px(28);

            if cfg.show_gpu {
                let (gpu_text, gpu_color) = match snap.gpu_usage {
                    Some(g) => (
                        format!("{:.0}%", g.round().clamp(0.0, 100.0)),
                        palette.load_color(g),
                    ),
                    None => ("--%".to_string(), palette.label),
                };
                self.draw_slot_value_row(
                    hdc,
                    cursor_x,
                    slot_w,
                    col_w,
                    if cfg.show_weather { top_row } else { (v_inset, height - v_inset) },
                    "GPU",
                    &gpu_text,
                    palette.label,
                    gpu_color,
                );
            }
            if cfg.show_weather {
                let city_label = if snap.weather.city.is_empty() {
                    "天气"
                } else {
                    snap.weather.city.as_str()
                };
                let (temp_text, temp_color) = match snap.weather.temp_c {
                    Some(t) => (format!("{t}°C"), palette.text),
                    None => ("--°C".to_string(), palette.label),
                };
                self.draw_slot_value_row(
                    hdc,
                    cursor_x,
                    slot_w,
                    col_w,
                    if cfg.show_gpu { bot_row } else { (v_inset, height - v_inset) },
                    city_label,
                    &temp_text,
                    palette.label,
                    temp_color,
                );
            }
        }

        SelectObject(hdc, old_font);
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_slot_value_row(
        &self,
        hdc: HDC,
        x: i32,
        slot_w: i32,
        total_w: i32,
        (top, bottom): (i32, i32),
        label: &str,
        value: &str,
        label_color: u32,
        val_color: u32,
    ) {
        let mut lbl_rect = RECT {
            left: x,
            top,
            right: x + slot_w,
            bottom,
        };
        SetTextColor(hdc, label_color);
        draw_text_w(
            hdc,
            label,
            &mut lbl_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
        );

        let mut val_rect = RECT {
            left: x + slot_w,
            top,
            right: x + total_w,
            bottom,
        };
        SetTextColor(hdc, val_color);
        draw_text_w(
            hdc,
            value,
            &mut val_rect,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
        );
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.back_buffer = None;
        self.destroy_fonts();
    }
}

unsafe fn draw_text_w(hdc: HDC, text: &str, rect: &mut RECT, flags: u32) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, wide.as_ptr(), wide.len() as i32, rect, flags);
}

fn create_font(face: &str, height: i32, weight: i32) -> HFONT {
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
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            ANTIALIASED_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face_buf.as_ptr(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preferred_width_scales_with_columns_font_and_dpi() {
        let renderer = Renderer::new();
        let all_on = AppConfig::default();
        let w_96 = renderer.preferred_width(&all_on, 96);
        let w_144 = renderer.preferred_width(&all_on, 144);
        assert!(w_144 > w_96);

        let larger_font = AppConfig {
            font_size: 15,
            ..Default::default()
        };
        assert!(renderer.preferred_width(&larger_font, 96) > w_96);

        let net_only = AppConfig {
            show_net: true,
            show_cpu: false,
            show_mem: false,
            show_gpu: false,
            show_weather: false,
            ..Default::default()
        };
        assert!(renderer.preferred_width(&net_only, 96) < w_96);

        let short_unit = AppConfig {
            speed_unit_style: SpeedUnitStyle::Short,
            ..Default::default()
        };
        let no_unit = AppConfig {
            speed_unit_style: SpeedUnitStyle::None,
            ..Default::default()
        };
        assert!(renderer.preferred_width(&short_unit, 96) < w_96);
        assert!(renderer.preferred_width(&no_unit, 96) < renderer.preferred_width(&short_unit, 96));
    }
}
