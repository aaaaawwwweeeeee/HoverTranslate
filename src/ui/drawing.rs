//! GDI 绘制辅助：字体、圆角矩形、文本排版。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DrawTextW, FillRect,
    GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    RoundRect, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK, FF_DONTCARE, HDC,
    HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};

use crate::platform::dpi::scale;
use crate::platform::raii::{GdiBrush, GdiDc, GdiFont, GdiPen, GdiRegion};
use crate::util::wide;

pub const COLOR_BG: (u8, u8, u8) = (252, 252, 253);
pub const COLOR_BORDER: (u8, u8, u8) = (206, 212, 220);
pub const COLOR_TEXT: (u8, u8, u8) = (28, 32, 38);
pub const COLOR_MUTED: (u8, u8, u8) = (112, 120, 130);
pub const COLOR_ACCENT: (u8, u8, u8) = (47, 111, 235);
pub const COLOR_BUTTON_BG: (u8, u8, u8) = (240, 244, 250);
pub const COLOR_ERROR: (u8, u8, u8) = (196, 60, 60);

pub fn colorref(rgb: (u8, u8, u8)) -> COLORREF {
    COLORREF((rgb.0 as u32) | ((rgb.1 as u32) << 8) | ((rgb.2 as u32) << 16))
}

const FACE: &str = "Microsoft YaHei UI";

fn make_font(height_px: i32, weight: i32) -> HFONT {
    let face = wide(FACE);
    unsafe {
        CreateFontW(
            -height_px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 as u32) | (FF_DONTCARE.0 as u32),
            PCWSTR(face.as_ptr()),
        )
    }
}

pub struct Fonts {
    pub word: GdiFont,
    pub phonetic: GdiFont,
    pub body: GdiFont,
    pub small: GdiFont,
    pub button: GdiFont,
}

impl Fonts {
    pub fn for_dpi(dpi: u32) -> Self {
        Self {
            word: GdiFont(make_font(scale(19, dpi).max(13), 700)),
            phonetic: GdiFont(make_font(scale(12, dpi).max(10), 400)),
            body: GdiFont(make_font(scale(14, dpi).max(11), 400)),
            small: GdiFont(make_font(scale(11, dpi).max(9), 400)),
            button: GdiFont(make_font(scale(12, dpi).max(10), 500)),
        }
    }
}

/// 用指定字体测量单行文本宽度
pub fn measure_width(hdc: HDC, font: &GdiFont, text: &str) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0 .0));
        let _ = GetTextExtentPoint32W(hdc, &units, &mut size);
        SelectObject(hdc, old);
    }
    size.cx
}

/// 计算换行后的文本高度
pub fn measure_wrapped_height(hdc: HDC, font: &GdiFont, text: &str, width: i32) -> i32 {
    if text.is_empty() || width <= 0 {
        return 0;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: 0,
    };
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0 .0));
        let _ = SetBkMode(hdc, TRANSPARENT);
        DrawTextW(hdc, &mut units, &mut rect, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(hdc, old);
    }
    (rect.bottom - rect.top).max(0)
}

pub fn draw_text(
    hdc: HDC,
    font: &GdiFont,
    text: &str,
    rect: RECT,
    color: (u8, u8, u8),
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    if text.is_empty() {
        return;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut r = rect;
    unsafe {
        let old_font = SelectObject(hdc, HGDIOBJ(font.0 .0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, colorref(color));
        DrawTextW(
            hdc,
            &mut units,
            &mut r,
            windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(flags.0 | DT_NOPREFIX.0),
        );
        SelectObject(hdc, old_font);
    }
}

/// 填充圆角矩形
pub fn fill_round_rect(hdc: HDC, rect: RECT, radius: i32, color: (u8, u8, u8)) {
    let brush = GdiBrush(unsafe { CreateSolidBrush(colorref(color)) });
    let pen = GdiPen(unsafe {
        windows::Win32::Graphics::Gdi::CreatePen(
            windows::Win32::Graphics::Gdi::PS_SOLID,
            1,
            colorref(color),
        )
    });
    unsafe {
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0 .0));
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0 .0));
        let _ = RoundRect(
            hdc,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            radius * 2,
            radius * 2,
        );
        SelectObject(hdc, old_brush);
        SelectObject(hdc, old_pen);
    }
}

/// 填充矩形
pub fn fill_rect(hdc: HDC, rect: RECT, color: (u8, u8, u8)) {
    let brush = GdiBrush(unsafe { CreateSolidBrush(colorref(color)) });
    unsafe {
        FillRect(hdc, &rect, brush.0);
    }
}

/// 圆角窗口区域（用于 SetWindowRgn）
pub fn rounded_region(width: i32, height: i32, radius: i32) -> Option<GdiRegion> {
    let region = unsafe { CreateRoundRectRgn(0, 0, width + 1, height + 1, radius * 2, radius * 2) };
    if region.is_invalid() {
        None
    } else {
        Some(GdiRegion(region))
    }
}

/// 创建一个与屏幕兼容的内存 DC（用于测量与双缓冲绘制）
pub fn memory_dc() -> Option<GdiDc> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = windows::Win32::Graphics::Gdi::CreateCompatibleDC(screen);
        ReleaseDC(None, screen);
        GdiDc::new(mem)
    }
}
