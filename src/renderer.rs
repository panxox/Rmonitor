use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GdiFlush, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_NOCLIP, DT_NOPREFIX, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT, HGDIOBJ,
    OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::config::{AppConfig, ColorStyle, SpeedUnitStyle};
use crate::metrics::{format_speed, SystemSnapshot};

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

#[derive(Clone, Copy)]
struct Palette {
    label: Rgb,
    normal_val: Rgb,
    warn_val: Rgb,
    crit_val: Rgb,
    weather_val: Rgb,
    hover_rgb: Rgb,
    hover_alpha: u8,
}

impl Palette {
    fn for_theme(light: bool, style: ColorStyle) -> Self {
        match (light, style) {
            // LiteMonitor-inspired comfortable palette on Dark taskbar
            (false, ColorStyle::LiteMonitor) => Self {
                label: Rgb(242, 244, 248),
                normal_val: Rgb(74, 222, 128),  // soft emerald green
                warn_val: Rgb(251, 191, 36),    // warm amber
                crit_val: Rgb(248, 113, 113),   // soft coral red
                weather_val: Rgb(74, 222, 128), // clean matching emerald
                hover_rgb: Rgb(255, 255, 255),
                hover_alpha: 22,
            },
            // LiteMonitor-inspired comfortable palette on Light taskbar
            (true, ColorStyle::LiteMonitor) => Self {
                label: Rgb(24, 28, 34),
                normal_val: Rgb(15, 123, 67),   // rich forest green
                warn_val: Rgb(180, 83, 9),      // deep amber
                crit_val: Rgb(220, 38, 38),     // crisp crimson
                weather_val: Rgb(15, 123, 67),
                hover_rgb: Rgb(0, 0, 0),
                hover_alpha: 18,
            },
            // Win11 native monochrome on Dark taskbar
            (false, ColorStyle::Monochrome) => Self {
                label: Rgb(255, 255, 255),
                normal_val: Rgb(255, 255, 255),
                warn_val: Rgb(251, 191, 36),
                crit_val: Rgb(248, 113, 113),
                weather_val: Rgb(255, 255, 255),
                hover_rgb: Rgb(255, 255, 255),
                hover_alpha: 22,
            },
            // Win11 native monochrome on Light taskbar
            (true, ColorStyle::Monochrome) => Self {
                label: Rgb(20, 22, 26),
                normal_val: Rgb(20, 22, 26),
                warn_val: Rgb(194, 102, 10),
                crit_val: Rgb(208, 38, 38),
                weather_val: Rgb(20, 22, 26),
                hover_rgb: Rgb(0, 0, 0),
                hover_alpha: 18,
            },
        }
    }

    fn load_color(&self, pct: f32) -> Rgb {
        if pct >= 85.0 {
            self.crit_val
        } else if pct >= 60.0 {
            self.warn_val
        } else {
            self.normal_val
        }
    }

    fn net_color(&self, bps: f64, style: ColorStyle) -> Rgb {
        if style == ColorStyle::Monochrome {
            return self.normal_val;
        }
        if bps >= 10.0 * 1024.0 * 1024.0 {
            self.crit_val
        } else if bps >= 1024.0 * 1024.0 {
            self.warn_val
        } else {
            self.normal_val
        }
    }
}

struct DibSurface {
    dc: HDC,
    dib: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl DibSurface {
    fn new(width: i32, height: i32) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            if dc.is_null() {
                return None;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down 32-bit BGRA DIB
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
            if dib.is_null() || bits.is_null() {
                DeleteDC(dc);
                return None;
            }

            let old_bmp = SelectObject(dc, dib as _);
            Some(Self {
                dc,
                dib,
                old_bmp,
                bits: bits as *mut u32,
                width,
                height,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize).saturating_mul(self.height as usize);
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    fn pixels(&self) -> &[u32] {
        let len = (self.width as usize).saturating_mul(self.height as usize);
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }
}

impl Drop for DibSurface {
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
    cached_font_bold: bool,
    main_font: HFONT,
    canvas: Option<DibSurface>,
    mask: Option<DibSurface>,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            cached_dpi: 0,
            cached_font_family: String::new(),
            cached_font_size: 0,
            cached_font_bold: true,
            main_font: ptr::null_mut(),
            canvas: None,
            mask: None,
        }
    }

    fn metric_scale(cfg: &AppConfig, dpi: u32) -> f64 {
        (dpi as f64 / 96.0) * (cfg.font_size.clamp(9, 18) as f64 / 12.0)
    }

    fn net_base_width(style: SpeedUnitStyle) -> i32 {
        match style {
            SpeedUnitStyle::Full => 58,
            SpeedUnitStyle::Short => 48,
            SpeedUnitStyle::None => 40,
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
        let mut total = px(8);

        if has_net {
            total += px(Self::net_base_width(cfg.speed_unit_style));
            cols += 1;
        }
        if has_core {
            total += px(56);
            cols += 1;
        }
        if has_gpu_weather {
            total += px(60);
            cols += 1;
        }

        if cols > 1 {
            total += (cols - 1) * px(14);
        }

        total.max(px(60))
    }

    fn ensure_fonts(&mut self, cfg: &AppConfig, dpi: u32) {
        if self.cached_dpi == dpi
            && self.cached_font_size == cfg.font_size
            && self.cached_font_bold == cfg.font_bold
            && self.cached_font_family == cfg.font_family
            && !self.main_font.is_null()
        {
            return;
        }
        self.destroy_fonts();

        let height_px =
            -(((cfg.font_size.clamp(9, 18) as f64) * (dpi as f64 / 96.0)).round() as i32);
        let weight = if cfg.font_bold {
            FW_SEMIBOLD as i32
        } else {
            FW_NORMAL as i32
        };
        self.main_font = create_font(&cfg.font_family, height_px, weight);
        self.cached_dpi = dpi;
        self.cached_font_size = cfg.font_size;
        self.cached_font_bold = cfg.font_bold;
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

    fn ensure_surfaces(&mut self, width: i32, height: i32) -> bool {
        let needs_alloc = match self.canvas {
            Some(ref c) => c.width != width || c.height != height,
            None => true,
        };
        if needs_alloc {
            self.canvas = DibSurface::new(width, height);
            self.mask = DibSurface::new(width, height);
        }
        self.canvas.is_some() && self.mask.is_some()
    }

    /// Renders smooth 32-bit premultiplied ARGB text and commits atomically via UpdateLayeredWindow.
    #[allow(clippy::too_many_arguments)]
    pub fn present_layered(
        &mut self,
        hwnd: HWND,
        width: i32,
        height: i32,
        dpi: u32,
        light_theme: bool,
        hovered: bool,
        cfg: &AppConfig,
        snap: &SystemSnapshot,
    ) {
        if width <= 0 || height <= 0 || hwnd.is_null() {
            return;
        }
        self.ensure_fonts(cfg, dpi);
        if !self.ensure_surfaces(width, height) {
            return;
        }

        let palette = Palette::for_theme(light_theme, cfg.color_style);
        let s = Self::metric_scale(cfg, dpi);
        let px = |v: i32| ((v as f64) * s).round() as i32;
        let dpi_px = |v: i32| ((v as f64) * (dpi as f64 / 96.0)).round() as i32;

        let font = self.main_font;
        let canvas = self.canvas.as_mut().unwrap();
        let mask = self.mask.as_mut().unwrap();

        // Fill base with alpha=1/255 (invisible to the eye, yet catches mouse hover & right-click).
        canvas.pixels_mut().fill(0x01_00_00_00);

        if hovered {
            fill_rounded_hover_pill(
                canvas.pixels_mut(),
                width,
                height,
                dpi_px(5),
                palette.hover_rgb,
                palette.hover_alpha,
            );
        }

        unsafe {
            SetBkMode(mask.dc, TRANSPARENT as i32);
            SetTextColor(mask.dc, 0x00FF_FFFF);
        }
        let old_font = unsafe { SelectObject(mask.dc, font as _) };

        let pad_x = px(4);
        let col_gap = px(14);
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

        // Column 1: Network speed
        if cfg.show_net {
            let col_w = px(Self::net_base_width(cfg.speed_unit_style));
            let slot_w = px(10);
            let up_str = format_speed(snap.net_up_bps, cfg.speed_unit_style)
                .trim()
                .to_string();
            let down_str = format_speed(snap.net_down_bps, cfg.speed_unit_style)
                .trim()
                .to_string();

            draw_slot_value_alpha(
                canvas,
                mask,
                cursor_x,
                slot_w,
                col_w,
                top_row,
                "↑",
                &up_str,
                palette.label,
                palette.net_color(snap.net_up_bps, cfg.color_style),
            );
            draw_slot_value_alpha(
                canvas,
                mask,
                cursor_x,
                slot_w,
                col_w,
                bot_row,
                "↓",
                &down_str,
                palette.label,
                palette.net_color(snap.net_down_bps, cfg.color_style),
            );

            cursor_x += col_w;
            drawn_cols += 1;
        }

        // Column 2: CPU & 内存
        if cfg.show_cpu || cfg.show_mem {
            if drawn_cols > 0 {
                cursor_x += col_gap;
            }
            let col_w = px(56);
            let slot_w = px(26);

            if cfg.show_cpu {
                let cpu_text = format!("{:.0}%", snap.cpu_usage.round().clamp(0.0, 100.0));
                draw_slot_value_alpha(
                    canvas,
                    mask,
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
                draw_slot_value_alpha(
                    canvas,
                    mask,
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

        // Column 3: GPU & 天气
        if cfg.show_gpu || cfg.show_weather {
            if drawn_cols > 0 {
                cursor_x += col_gap;
            }
            let col_w = px(60);
            let slot_w = px(28);

            if cfg.show_gpu {
                let (gpu_text, gpu_color) = match snap.gpu_usage {
                    Some(g) => (
                        format!("{:.0}%", g.round().clamp(0.0, 100.0)),
                        palette.load_color(g),
                    ),
                    None => ("--%".to_string(), palette.label),
                };
                draw_slot_value_alpha(
                    canvas,
                    mask,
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
                    Some(t) => (format!("{t}°C"), palette.weather_val),
                    None => ("--°C".to_string(), palette.label),
                };
                draw_slot_value_alpha(
                    canvas,
                    mask,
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

        unsafe {
            SelectObject(mask.dc, old_font);

            let pt_src = POINT { x: 0, y: 0 };
            let size = SIZE {
                cx: width,
                cy: height,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            UpdateLayeredWindow(
                hwnd,
                ptr::null_mut(),
                ptr::null(),
                &size,
                canvas.dc,
                &pt_src,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        self.canvas = None;
        self.mask = None;
        self.destroy_fonts();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_slot_value_alpha(
    canvas: &mut DibSurface,
    mask: &mut DibSurface,
    x: i32,
    slot_w: i32,
    total_w: i32,
    (top, bottom): (i32, i32),
    label: &str,
    value: &str,
    label_color: Rgb,
    val_color: Rgb,
) {
    draw_text_alpha(
        canvas,
        mask,
        label,
        RECT {
            left: x,
            top,
            right: x + slot_w,
            bottom,
        },
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
        label_color,
    );

    draw_text_alpha(
        canvas,
        mask,
        value,
        RECT {
            left: x + slot_w,
            top,
            right: x + total_w,
            bottom,
        },
        DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP,
        val_color,
    );
}

/// Renders anti-aliased white text onto the black mask DIB, extracts exact coverage alpha (0..=255),
/// and composites premultiplied ARGB onto `canvas` for silky-smooth, halo-free Win11 taskbar text.
fn draw_text_alpha(
    canvas: &mut DibSurface,
    mask: &mut DibSurface,
    text: &str,
    mut rect: RECT,
    flags: u32,
    color: Rgb,
) {
    let w = canvas.width;
    let h = canvas.height;
    let x0 = (rect.left - 4).clamp(0, w);
    let x1 = (rect.right + 4).clamp(0, w);
    let y0 = (rect.top - 4).clamp(0, h);
    let y1 = (rect.bottom + 4).clamp(0, h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    // Clear only the local mask region to black.
    let mask_pixels = mask.pixels_mut();
    for y in y0..y1 {
        let row = (y * w) as usize;
        mask_pixels[row + x0 as usize..row + x1 as usize].fill(0);
    }

    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        DrawTextW(mask.dc, wide.as_ptr(), wide.len() as i32, &mut rect, flags);
        GdiFlush();
    }

    let mask_ro = mask.pixels();
    let dst = canvas.pixels_mut();
    let (cr, cg, cb) = (color.0 as u32, color.1 as u32, color.2 as u32);

    for y in y0..y1 {
        let row = (y * w) as usize;
        for x in x0..x1 {
            let idx = row + x as usize;
            let cov = (mask_ro[idx] >> 8) & 0xFF;
            if cov == 0 {
                continue;
            }
            let sr = (cr * cov + 127) / 255;
            let sg = (cg * cov + 127) / 255;
            let sb = (cb * cov + 127) / 255;

            let d = dst[idx];
            let da = (d >> 24) & 0xFF;
            let dr = (d >> 16) & 0xFF;
            let dg = (d >> 8) & 0xFF;
            let db = d & 0xFF;

            let inv = 255 - cov;
            let oa = (cov + (da * inv + 127) / 255).min(255);
            let or = (sr + (dr * inv + 127) / 255).min(255);
            let og = (sg + (dg * inv + 127) / 255).min(255);
            let ob = (sb + (db * inv + 127) / 255).min(255);

            dst[idx] = (oa << 24) | (or << 16) | (og << 8) | ob;
        }
    }
}

fn fill_rounded_hover_pill(
    pixels: &mut [u32],
    width: i32,
    height: i32,
    radius: i32,
    rgb: Rgb,
    alpha: u8,
) {
    let a = alpha as u32;
    let pr = (rgb.0 as u32 * a + 127) / 255;
    let pg = (rgb.1 as u32 * a + 127) / 255;
    let pb = (rgb.2 as u32 * a + 127) / 255;
    let val = (a << 24) | (pr << 16) | (pg << 8) | pb;

    let r = radius.clamp(1, (height / 2).max(1));
    let r2 = r * r;

    for y in 1..(height - 1) {
        let row = (y * width) as usize;
        for x in 0..width {
            let dx = if x < r {
                r - 1 - x
            } else if x >= width - r {
                x - (width - r)
            } else {
                0
            };
            let dy = if y - 1 < r {
                r - 1 - (y - 1)
            } else if y >= height - 1 - r {
                y - (height - 1 - r)
            } else {
                0
            };
            if dx * dx + dy * dy <= r2 {
                pixels[row + x as usize] = val;
            }
        }
    }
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
