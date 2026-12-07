//! 翻译气泡窗口。
//!
//! 关键属性：
//! - 无边框、置顶、不进任务栏、不进 Alt+Tab；
//! - `WS_EX_NOACTIVATE` + `SW_SHOWNOACTIVATE`，显示时不抢焦点；
//! - 圆角窗口区域；
//! - 关闭后销毁窗口，绘制资源随窗口一起释放。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint,
    GetMonitorInfoW, MonitorFromPoint, SelectObject, SetWindowRgn, HGDIOBJ, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, LoadCursorW, RegisterClassW,
    SetCursor, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_MOUSEMOVE, WM_PAINT,
    WM_SETCURSOR, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// WM_MOUSELEAVE
const WM_MOUSELEAVE: u32 = 0x02A3;

use crate::platform::dpi::scale;
use crate::platform::raii::GdiBitmap;
use crate::ui::drawing::{
    colorref, draw_text, fill_rect, fill_round_rect, measure_wrapped_height, measure_width,
    memory_dc, rounded_region, Fonts, COLOR_ACCENT, COLOR_BG, COLOR_BORDER, COLOR_BUTTON_BG,
    COLOR_ERROR, COLOR_MUTED, COLOR_TEXT,
};
use crate::util::wide;

pub const POPUP_CLASS: &str = "HoverTranslatePopupWindow";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAction {
    SpeakUk,
    SpeakUs,
    /// 按识别出的源语言朗读（非英文）
    SpeakPlain,
    Copy,
    TogglePin,
    OpenSettings,
    Close,
}

impl PopupAction {
    /// 发音按钮的文案
    fn speak_label(self) -> &'static str {
        match self {
            PopupAction::SpeakUs => "美音",
            PopupAction::SpeakUk => "英音",
            PopupAction::SpeakPlain => "朗读",
            _ => "",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PopupContent {
    pub title: String,
    pub phonetic: String,
    pub body: String,
    pub footer: String,
    pub pinned: bool,
    /// 气泡内提供的发音选项（英文：美音/英音；其他语言：朗读）
    pub speak_buttons: Vec<PopupAction>,
    pub is_error: bool,
}

impl PopupContent {
    pub fn error(message: &str) -> Self {
        Self {
            title: "提示".into(),
            phonetic: String::new(),
            body: message.to_string(),
            footer: "点击“打开设置”检查翻译服务配置".into(),
            pinned: false,
            speak_buttons: Vec::new(),
            is_error: true,
        }
    }
}

pub struct PopupButton {
    pub rect: RECT,
    pub action: PopupAction,
    pub label: String,
    pub primary: bool,
}

pub struct PopupLayout {
    pub width: i32,
    pub height: i32,
    pub title_rect: RECT,
    pub phonetic_rect: RECT,
    pub body_rect: RECT,
    pub footer_rect: RECT,
    pub buttons: Vec<PopupButton>,
    pub dpi: u32,
    pub fonts: Fonts,
    pub radius: i32,
}

/// 计算气泡布局（物理像素）
pub fn build_layout(content: &PopupContent, dpi: u32, max_width: i32) -> PopupLayout {
    let fonts = Fonts::for_dpi(dpi);
    let pad = scale(14, dpi);
    let gap = scale(6, dpi);
    let button_h = scale(26, dpi);
    let button_gap = scale(8, dpi);
    let min_width = scale(240, dpi);
    let max_width = max_width.max(min_width);

    let dc = memory_dc();
    let title_width = dc
        .as_ref()
        .map(|d| measure_width(d.0, &fonts.word, &content.title))
        .unwrap_or(0);
    let phonetic_width = dc
        .as_ref()
        .map(|d| measure_width(d.0, &fonts.phonetic, &content.phonetic))
        .unwrap_or(0);
    let phonetic_extra = if content.phonetic.is_empty() {
        0
    } else {
        phonetic_width + scale(10, dpi)
    };

    // 按钮
    let mut labels: Vec<(PopupAction, String, bool)> = Vec::new();
    if content.is_error {
        labels.push((PopupAction::OpenSettings, "打开设置".into(), true));
        labels.push((PopupAction::Close, "关闭".into(), false));
    } else {
        if !content.speak_buttons.is_empty() {
            for action in &content.speak_buttons {
                labels.push((*action, action.speak_label().into(), false));
            }
        }
        labels.push((PopupAction::Copy, "复制".into(), false));
        labels.push((
            PopupAction::TogglePin,
            if content.pinned { "取消固定".into() } else { "固定".into() },
            content.pinned,
        ));
    }

    let mut buttons_total = 0i32;
    let mut button_widths: Vec<i32> = Vec::new();
    for (_, label, _) in &labels {
        let text_w = dc
            .as_ref()
            .map(|d| measure_width(d.0, &fonts.button, label))
            .unwrap_or(40);
        let w = text_w + scale(22, dpi);
        button_widths.push(w);
        buttons_total += w;
    }
    buttons_total += button_gap * (labels.len() as i32 - 1).max(0);

    let mut width = (title_width + phonetic_extra).max(buttons_total).max(scale(200, dpi));
    width += pad * 2;
    width = width.clamp(min_width, max_width);
    let content_width = width - pad * 2;

    let title_h = scale(24, dpi);
    let body_h = dc
        .as_ref()
        .map(|d| measure_wrapped_height(d.0, &fonts.body, &content.body, content_width))
        .unwrap_or(0)
        .max(scale(18, dpi));
    let footer_h = if content.footer.is_empty() {
        0
    } else {
        scale(16, dpi)
    };
    let footer_gap = if footer_h > 0 { gap } else { 0 };
    let buttons_gap = gap + scale(2, dpi);

    let height = pad
        + title_h
        + gap
        + body_h
        + footer_gap
        + footer_h
        + buttons_gap
        + button_h
        + pad;

    let title_rect = RECT {
        left: pad,
        top: pad,
        right: pad + content_width,
        bottom: pad + title_h,
    };
    let phonetic_rect = RECT {
        left: pad + title_width + scale(8, dpi),
        top: pad + scale(6, dpi),
        right: pad + content_width,
        bottom: pad + title_h,
    };
    let body_top = title_rect.bottom + gap;
    let body_rect = RECT {
        left: pad,
        top: body_top,
        right: pad + content_width,
        bottom: body_top + body_h,
    };
    let footer_rect = RECT {
        left: pad,
        top: body_rect.bottom + footer_gap,
        right: pad + content_width,
        bottom: body_rect.bottom + footer_gap + footer_h,
    };

    let mut buttons = Vec::new();
    let mut x = pad;
    let button_top = height - pad - button_h;
    for (i, (action, label, primary)) in labels.into_iter().enumerate() {
        let w = button_widths[i];
        buttons.push(PopupButton {
            rect: RECT {
                left: x,
                top: button_top,
                right: x + w,
                bottom: button_top + button_h,
            },
            action,
            label,
            primary,
        });
        x += w + button_gap;
    }

    PopupLayout {
        width,
        height,
        title_rect,
        phonetic_rect,
        body_rect,
        footer_rect,
        buttons,
        dpi,
        fonts,
        radius: scale(10, dpi),
    }
}

pub struct Popup {
    hwnd: HWND,
    pub content: PopupContent,
    pub layout: Option<PopupLayout>,
    pub anchor: RECT,
    pub visible: bool,
    pub mouse_inside: bool,
}

impl Popup {
    pub fn new() -> Self {
        Self {
            hwnd: HWND::default(),
            content: PopupContent::error(""),
            layout: None,
            anchor: RECT::default(),
            visible: false,
            mouse_inside: false,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible && !self.hwnd.is_invalid()
    }

    pub fn is_pinned(&self) -> bool {
        self.content.pinned
    }

    pub fn show(&mut self, content: PopupContent, anchor: RECT, max_width: i32) {
        self.content = content;
        self.anchor = anchor;

        let dpi = dpi_for_point(anchor.left, anchor.top);
        let layout = build_layout(&self.content, dpi, max_width);
        let (x, y) = position_for(&layout, &anchor, dpi);
        self.layout = Some(layout);

        let layout = self.layout.as_ref().unwrap();
        let class = wide(POPUP_CLASS);
        let title = wide("HoverTranslate");

        if self.hwnd.is_invalid() {
            let created = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                    PCWSTR(class.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    WS_POPUP,
                    x,
                    y,
                    layout.width,
                    layout.height,
                    None,
                    None,
                    None,
                    None,
                )
            };
            match created {
                Ok(h) => self.hwnd = h,
                Err(_) => return,
            }
        }

        if let Some(region) = rounded_region(layout.width, layout.height, layout.radius) {
            unsafe {
                // SetWindowRgn 返回 0 表示失败；失败时 region 走 Drop 正常释放
                if SetWindowRgn(self.hwnd, region.0, true) != 0 {
                    // 区域所有权移交给窗口，避免重复释放
                    std::mem::forget(region);
                }
            }
        }

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                x,
                y,
                layout.width,
                layout.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.visible = true;
        self.mouse_inside = false;
    }

    pub fn hide(&mut self) {
        self.visible = false;
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
        self.layout = None;
        self.mouse_inside = false;
    }

    pub fn set_pinned(&mut self, pinned: bool) {
        self.content.pinned = pinned;
    }

    /// 屏幕坐标是否落在气泡窗口内（含少量容差）
    pub fn contains_point(&self, screen_x: i32, screen_y: i32) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        let mut rect = RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect);
        }
        screen_x >= rect.left - 4
            && screen_x <= rect.right + 4
            && screen_y >= rect.top - 4
            && screen_y <= rect.bottom + 4
    }

    pub fn hit_test(&self, screen_x: i32, screen_y: i32) -> Option<PopupAction> {
        let layout = self.layout.as_ref()?;
        if !self.hwnd.is_invalid() {
            let mut rect = RECT::default();
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut rect);
            }
            let local_x = screen_x - rect.left;
            let local_y = screen_y - rect.top;
            for b in &layout.buttons {
                if local_x >= b.rect.left
                    && local_x <= b.rect.right
                    && local_y >= b.rect.top
                    && local_y <= b.rect.bottom
                {
                    return Some(b.action);
                }
            }
        }
        None
    }

    /// 绘制到目标 DC（使用双缓冲，避免闪烁）
    pub fn paint(&self, hdc: windows::Win32::Graphics::Gdi::HDC, width: i32, height: i32) {
        let layout = match self.layout.as_ref() {
            Some(l) => l,
            None => return,
        };

        let mem = unsafe { CreateCompatibleDC(hdc) };
        if mem.is_invalid() {
            return;
        }
        let bitmap = unsafe { CreateCompatibleBitmap(hdc, width.max(1), height.max(1)) };
        if bitmap.is_invalid() {
            // 内存 DC 必须用 DeleteDC 释放（DeleteObject 对 DC 无效，会泄漏）
            unsafe {
                let _ = DeleteDC(mem);
            }
            return;
        }
        let bitmap_guard = GdiBitmap(bitmap);
        let old = unsafe { SelectObject(mem, HGDIOBJ(bitmap.0)) };

        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        fill_rect(mem, full, COLOR_BG);

        // 标题
        draw_text(
            mem,
            &layout.fonts.word,
            &self.content.title,
            layout.title_rect,
            if self.content.is_error {
                COLOR_ERROR
            } else {
                COLOR_TEXT
            },
            windows::Win32::Graphics::Gdi::DT_SINGLELINE,
        );

        // 音标
        if !self.content.phonetic.is_empty() {
            draw_text(
                mem,
                &layout.fonts.phonetic,
                &self.content.phonetic,
                layout.phonetic_rect,
                COLOR_MUTED,
                windows::Win32::Graphics::Gdi::DT_SINGLELINE,
            );
        }

        // 译文
        draw_text(
            mem,
            &layout.fonts.body,
            &self.content.body,
            layout.body_rect,
            COLOR_TEXT,
            windows::Win32::Graphics::Gdi::DT_WORDBREAK,
        );

        // 页脚
        if !self.content.footer.is_empty() {
            draw_text(
                mem,
                &layout.fonts.small,
                &self.content.footer,
                layout.footer_rect,
                COLOR_MUTED,
                windows::Win32::Graphics::Gdi::DT_SINGLELINE,
            );
        }

        // 按钮
        for button in &layout.buttons {
            let (bg, fg) = if button.primary {
                (COLOR_ACCENT, (255, 255, 255))
            } else {
                (COLOR_BUTTON_BG, COLOR_TEXT)
            };
            fill_round_rect(mem, button.rect, scale(6, layout.dpi), bg);
            draw_text(
                mem,
                &layout.fonts.button,
                &button.label,
                button.rect,
                fg,
                windows::Win32::Graphics::Gdi::DT_SINGLELINE
                    | windows::Win32::Graphics::Gdi::DT_CENTER
                    | windows::Win32::Graphics::Gdi::DT_VCENTER,
            );
        }

        // 边框
        let border_pen = unsafe {
            windows::Win32::Graphics::Gdi::CreatePen(
                windows::Win32::Graphics::Gdi::PS_SOLID,
                1,
                colorref(COLOR_BORDER),
            )
        };
        if !border_pen.is_invalid() {
            unsafe {
                let old_pen = SelectObject(mem, HGDIOBJ(border_pen.0));
                let null_brush = windows::Win32::Graphics::Gdi::GetStockObject(
                    windows::Win32::Graphics::Gdi::NULL_BRUSH,
                );
                let old_brush = SelectObject(mem, null_brush);
                let _ = windows::Win32::Graphics::Gdi::RoundRect(
                    mem,
                    0,
                    0,
                    width,
                    height,
                    layout.radius * 2,
                    layout.radius * 2,
                );
                SelectObject(mem, old_brush);
                SelectObject(mem, old_pen);
                let _ = DeleteObject(HGDIOBJ(border_pen.0));
            }
        }

        unsafe {
            let _ = BitBlt(hdc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            let _ = DeleteDC(mem);
        }
        drop(bitmap_guard);
    }
}

impl Drop for Popup {
    fn drop(&mut self) {
        self.hide();
    }
}

/// 目标显示器的工作区
fn work_area_for(x: i32, y: i32) -> RECT {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

fn dpi_for_point(x: i32, y: i32) -> u32 {
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() {
            dpi_x.max(96)
        } else {
            96
        }
    }
}

/// 定位规则：优先词框下方，空间不足则上方，水平方向限制在工作区内
fn position_for(layout: &PopupLayout, anchor: &RECT, dpi: u32) -> (i32, i32) {
    let work = work_area_for(
        (anchor.left + anchor.right) / 2,
        (anchor.top + anchor.bottom) / 2,
    );
    let margin = scale(8, dpi);
    let gap = scale(6, dpi);

    let anchor_width = (anchor.right - anchor.left).max(1);
    let mut x = anchor.left + anchor_width / 2 - layout.width / 2;
    // 先钳右界再钳左界：气泡比工作区还宽时贴左缘显示，
    // 而不是被 min/max 次序反转推到工作区左边界之外
    x = x.min(work.right - layout.width - margin).max(work.left + margin);

    let mut y = anchor.bottom + gap;
    if y + layout.height > work.bottom - margin {
        y = anchor.top - layout.height - gap;
    }
    if y < work.top + margin {
        y = work.top + margin;
    }
    (x, y)
}

// ---------------------------------------------------------------------------
// 窗口过程
// ---------------------------------------------------------------------------

pub fn register_class() -> bool {
    unsafe {
        let class = wide(POPUP_CLASS);
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hCursor: cursor,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut rect = RECT::default();
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rect);
            }
            crate::app::with_app(|app| {
                if let Some(popup) = app.popup_ref() {
                    if popup.hwnd() == hwnd {
                        popup.paint(hdc, rect.right - rect.left, rect.bottom - rect.top);
                    }
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            crate::app::with_app(|app| {
                if let Some(popup) = app.popup_mut() {
                    popup.mouse_inside = true;
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            crate::app::with_app(|app| {
                if let Some(popup) = app.popup_mut() {
                    popup.mouse_inside = false;
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let over_button = crate::app::with_app(|app| {
                app.popup_ref()
                    .map(|p| p.hit_test(pt.x, pt.y).is_some())
                    .unwrap_or(false)
            })
            .unwrap_or(false);
            if over_button {
                if let Ok(hand) = unsafe { LoadCursorW(None, IDC_HAND) } {
                    unsafe {
                        SetCursor(hand);
                    }
                    return LRESULT(1);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            crate::app::with_app(|app| app.on_popup_click(pt.x, pt.y));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(dead_code)]
fn _keep_userdata(h: HWND) -> isize {
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(h, GWLP_USERDATA) }
}
