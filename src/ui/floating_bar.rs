//! 右下角悬浮控制条。
//!
//! 仅在系统托盘图标注册失败时出现（例如进程被降权、或被安全软件拦截），
//! 保证「右下角一定有一个可见、可点的入口」，功能与托盘菜单一致。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EndPaint,
    SelectObject, HGDIOBJ, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetCapture, ReleaseCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowRect, LoadCursorW,
    RegisterClassW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

use crate::platform::dpi::{dpi_for_point, scale, work_area_for_point};
use crate::platform::raii::GdiBitmap;
use crate::ui::drawing::{
    colorref, draw_text, fill_rect, fill_round_rect, measure_width, memory_dc, rounded_region,
    Fonts, COLOR_ACCENT, COLOR_BG, COLOR_BORDER, COLOR_BUTTON_BG, COLOR_MUTED, COLOR_TEXT,
};
use crate::util::wide;

pub const BAR_CLASS: &str = "HoverTranslateFloatingBar";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarAction {
    Settings,
    TogglePause,
    Quit,
    Drag,
}

pub struct FloatingBar {
    hwnd: HWND,
    dpi: u32,
    paused: bool,
    buttons: Vec<(RECT, BarAction)>,
    title_rect: RECT,
    dragging: bool,
    drag_origin: (i32, i32),
    window_origin: (i32, i32),
    drag_moved: bool,
}

impl FloatingBar {
    pub fn create(paused: bool) -> Option<Self> {
        unsafe {
            let class = wide(BAR_CLASS);
            let title = wide("HoverTranslate 控制条");
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                200,
                40,
                None,
                None,
                None,
                None,
            )
            .ok()?;

            // 用光标所在显示器取 DPI（新窗口尚未定位时 GetDpiForWindow 可能返回 96）
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let dpi = dpi_for_point(cursor.x, cursor.y);

            let mut bar = Self {
                hwnd,
                dpi,
                paused,
                buttons: Vec::new(),
                title_rect: RECT::default(),
                dragging: false,
                drag_origin: (0, 0),
                window_origin: (0, 0),
                drag_moved: false,
            };
            bar.layout();
            bar.place_bottom_right();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(bar)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            self.layout();
            self.repaint();
        }
    }

    fn s(&self, v: i32) -> i32 {
        scale(v, self.dpi)
    }

    fn layout(&mut self) {
        let pad = self.s(10);
        let title_w = memory_dc()
            .as_ref()
            .map(|dc| {
                let fonts = Fonts::for_dpi(self.dpi);
                measure_width(dc.0, &fonts.small, "HoverTranslate")
            })
            .unwrap_or(self.s(96));

        let labels = [
            (BarAction::Settings, "设置"),
            (BarAction::TogglePause, if self.paused { "继续" } else { "暂停" }),
            (BarAction::Quit, "退出"),
        ];

        let fonts = Fonts::for_dpi(self.dpi);
        let dc = memory_dc();
        let mut widths = Vec::new();
        for (_, label) in labels.iter() {
            let w = dc
                .as_ref()
                .map(|d| measure_width(d.0, &fonts.button, label))
                .unwrap_or(self.s(28))
                + self.s(16);
            widths.push(w);
        }

        let gap = self.s(4);
        let total_buttons: i32 = widths.iter().sum::<i32>() + gap * (labels.len() as i32 - 1);
        let width = pad + title_w + self.s(10) + total_buttons + pad;
        let height = self.s(34);

        self.title_rect = RECT {
            left: pad,
            top: 0,
            right: pad + title_w,
            bottom: height,
        };

        let mut x = width - pad - total_buttons;
        let mut buttons = Vec::new();
        for (i, (action, _)) in labels.iter().enumerate() {
            buttons.push((
                RECT {
                    left: x,
                    top: self.s(6),
                    right: x + widths[i],
                    bottom: height - self.s(6),
                },
                *action,
            ));
            x += widths[i] + gap;
        }
        self.buttons = buttons;

        unsafe {
            // 只改尺寸、保持当前位置：若传 (0,0) 会把控制条跳到屏幕左上角
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOACTIVATE,
            );
            if let Some(region) = rounded_region(width, height, self.s(9)) {
                // SetWindowRgn 返回 0 表示失败；失败时 region 走 Drop 正常释放
                if windows::Win32::Graphics::Gdi::SetWindowRgn(self.hwnd, region.0, true) != 0 {
                    // 区域所有权移交给窗口，避免重复释放
                    std::mem::forget(region);
                }
            }
        }
    }

    /// 贴在工作区右下角（任务栏之上）
    fn place_bottom_right(&self) {
        unsafe {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let (_, _, work_right, work_bottom) = work_area_for_point(pt.x, pt.y);
            let mut rect = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut rect);
            let w = (rect.right - rect.left).max(self.s(120));
            let h = (rect.bottom - rect.top).max(self.s(28));
            let margin = self.s(12);
            let x = work_right - w - margin;
            let y = work_bottom - h - margin;
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
        }
    }

    fn repaint(&self) {
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(self.hwnd, None, true);
        }
    }

    pub fn hit_test(&self, x: i32, y: i32) -> BarAction {
        for (rect, action) in &self.buttons {
            if x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom {
                return *action;
            }
        }
        if x >= self.title_rect.left - self.s(6) && x <= self.title_rect.right {
            return BarAction::Drag;
        }
        BarAction::Drag
    }

    pub fn paint(&self, hdc: windows::Win32::Graphics::Gdi::HDC, width: i32, height: i32) {
        let fonts = Fonts::for_dpi(self.dpi);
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
        let guard = GdiBitmap(bitmap);
        let old = unsafe { SelectObject(mem, HGDIOBJ(bitmap.0)) };

        let full = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        fill_rect(mem, full, COLOR_BG);

        // 状态点
        let dot = RECT {
            left: self.s(10),
            top: height / 2 - self.s(3),
            right: self.s(16),
            bottom: height / 2 + self.s(3),
        };
        fill_round_rect(
            mem,
            dot,
            self.s(3),
            if self.paused { (200, 160, 60) } else { (60, 170, 90) },
        );

        draw_text(
            mem,
            &fonts.small,
            "HoverTranslate",
            RECT {
                left: self.s(22),
                top: 0,
                right: width - self.s(10),
                bottom: height,
            },
            COLOR_MUTED,
            windows::Win32::Graphics::Gdi::DT_SINGLELINE
                | windows::Win32::Graphics::Gdi::DT_VCENTER,
        );

        let labels = [
            (BarAction::Settings, "设置"),
            (BarAction::TogglePause, if self.paused { "继续" } else { "暂停" }),
            (BarAction::Quit, "退出"),
        ];
        for (i, (rect, action)) in self.buttons.iter().enumerate() {
            let label = labels
                .iter()
                .find(|(a, _)| a == action)
                .map(|(_, l)| *l)
                .unwrap_or("");
            let primary = matches!(action, BarAction::TogglePause) && self.paused;
            let bg = if primary { COLOR_ACCENT } else { COLOR_BUTTON_BG };
            let fg = if primary { (255, 255, 255) } else { COLOR_TEXT };
            fill_round_rect(mem, *rect, self.s(6), bg);
            draw_text(
                mem,
                &fonts.button,
                label,
                *rect,
                fg,
                windows::Win32::Graphics::Gdi::DT_SINGLELINE
                    | windows::Win32::Graphics::Gdi::DT_CENTER
                    | windows::Win32::Graphics::Gdi::DT_VCENTER,
            );
            let _ = i;
        }

        // 边框
        let pen = unsafe {
            windows::Win32::Graphics::Gdi::CreatePen(
                windows::Win32::Graphics::Gdi::PS_SOLID,
                1,
                colorref(COLOR_BORDER),
            )
        };
        if !pen.is_invalid() {
            unsafe {
                let old_pen = SelectObject(mem, HGDIOBJ(pen.0));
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
                    self.s(18),
                    self.s(18),
                );
                SelectObject(mem, old_brush);
                SelectObject(mem, old_pen);
                let _ = DeleteObject(HGDIOBJ(pen.0));
            }
        }

        unsafe {
            let _ = BitBlt(hdc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            let _ = DeleteDC(mem);
        }
        drop(guard);
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

pub fn register_class() -> bool {
    unsafe {
        let class = wide(BAR_CLASS);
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
                if let Some(bar) = app.floating_bar() {
                    if bar.hwnd() == hwnd {
                        bar.paint(hdc, rect.right - rect.left, rect.bottom - rect.top);
                    }
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            crate::app::with_app(|app| app.on_bar_mouse_down(x, y));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            crate::app::with_app(|app| app.on_bar_mouse_move());
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            crate::app::with_app(|app| app.on_bar_mouse_up());
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            crate::app::with_app(|app| app.on_bar_right_click());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 供 App 使用的拖拽支持
pub fn begin_drag(bar: &mut FloatingBar) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let mut rect = RECT::default();
        let _ = GetWindowRect(bar.hwnd, &mut rect);
        bar.drag_origin = (pt.x, pt.y);
        bar.window_origin = (rect.left, rect.top);
        bar.dragging = true;
        bar.drag_moved = false;
        let _ = SetCapture(bar.hwnd);
    }
}

pub fn update_drag(bar: &mut FloatingBar) {
    if !bar.dragging {
        return;
    }
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let dx = pt.x - bar.drag_origin.0;
    let dy = pt.y - bar.drag_origin.1;
    if dx.abs() > 3 || dy.abs() > 3 {
        bar.drag_moved = true;
    }
    unsafe {
        let _ = SetWindowPos(
            bar.hwnd,
            HWND_TOPMOST,
            bar.window_origin.0 + dx,
            bar.window_origin.1 + dy,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn end_drag(bar: &mut FloatingBar) -> bool {
    let moved = bar.drag_moved;
    bar.dragging = false;
    unsafe {
        let _ = ReleaseCapture();
    }
    moved
}

/// 按下时捕获鼠标：保证即使光标在按下后滑出控制条，抬起事件仍会回到本窗口。
/// 否则按钮点击会被吞掉，表现为"点了没反应"。
pub fn capture_mouse(bar: &FloatingBar) {
    unsafe {
        let _ = SetCapture(bar.hwnd);
    }
}
