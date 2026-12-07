//! 截图翻译的区域选择覆盖层。
//!
//! 全屏置顶半透明窗口，用户拖拽出矩形后返回物理屏幕坐标；
//! Esc / 右键取消。只在显示期间存在，选择完成立即销毁。

use std::cell::RefCell;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, DeleteObject, DrawTextW, EndPaint, InvalidateRect, SelectObject,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_TOP, FF_DONTCARE, FONT_WEIGHT, HDC,
    HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetSystemMetrics, KillTimer, LoadCursorW, MSG, PostQuitMessage, RegisterClassW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    IDC_CROSS, LWA_ALPHA, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_SHOW, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::model::ScreenRect;
use crate::platform::dpi::{dpi_for_point, scale};
use crate::ui::drawing::{colorref, fill_rect};
use crate::util::wide;

pub const REGION_CLASS: &str = "HoverTranslateRegionOverlay";

#[derive(Clone, Copy)]
struct State {
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    start: Option<(i32, i32)>,
    current: (i32, i32),
    dragging: bool,
    result: Option<ScreenRect>,
    cancelled: bool,
    font: HFONT,
}

impl State {
    fn reset() -> Self {
        Self {
            origin_x: 0,
            origin_y: 0,
            width: 0,
            height: 0,
            start: None,
            current: (0, 0),
            dragging: false,
            result: None,
            cancelled: false,
            font: HFONT::default(),
        }
    }

    fn local(&self, x: i32, y: i32) -> (i32, i32) {
        (x - self.origin_x, y - self.origin_y)
    }

    fn selection_rect(&self) -> Option<RECT> {
        let (sx, sy) = self.start?;
        let left = sx.min(self.current.0);
        let top = sy.min(self.current.1);
        let right = sx.max(self.current.0);
        let bottom = sy.max(self.current.1);
        if right - left < 6 || bottom - top < 6 {
            return None;
        }
        let (lx, ly) = self.local(left, top);
        let (rx, ry) = self.local(right, bottom);
        Some(RECT {
            left: lx,
            top: ly,
            right: rx,
            bottom: ry,
        })
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::reset());
}

/// 显示区域选择覆盖层，返回选中的物理屏幕区域；取消返回 None。
pub fn select_region() -> Option<ScreenRect> {
    let x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if width < 16 || height < 16 {
        return None;
    }

    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let dpi = dpi_for_point(cursor.x, cursor.y);

    let face = wide("Microsoft YaHei UI");
    let font = unsafe {
        CreateFontW(
            -scale(15, dpi).max(11),
            0,
            0,
            0,
            FONT_WEIGHT(500).0 as i32,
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
    };

    STATE.with(|s| {
        let mut st = s.borrow_mut();
        *st = State::reset();
        st.origin_x = x;
        st.origin_y = y;
        st.width = width;
        st.height = height;
        st.font = font;
    });

    let class = wide(REGION_CLASS);
    let title = wide("HoverTranslate 截图翻译");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            None,
            None,
        )
    };
    let Ok(hwnd) = hwnd else {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        return None;
    };

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 110, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOW);
        // 快捷键刚在本进程触发，此时抢前台是合法的
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        SetTimer(hwnd, 1, 100, None);
    }

    // 局部消息循环：选择期间独占输入，结束后恢复主循环
    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 == -1 {
            break;
        }
        if ret.0 == 0 {
            // 嵌套循环吃掉了 WM_QUIT：重新投递，让主消息循环也能收到并正常退出
            unsafe { PostQuitMessage(0) };
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let finished = STATE.with(|s| {
            let st = s.borrow();
            st.result.is_some() || st.cancelled
        });
        if finished {
            break;
        }
    }

    unsafe {
        let _ = KillTimer(hwnd, 1);
        let _ = DestroyWindow(hwnd);
    }

    let result = STATE.with(|s| s.borrow().result);
    unsafe {
        let _ = DeleteObject(HGDIOBJ(font.0));
    }
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        *st = State::reset();
    });
    result
}

pub fn register_class() -> bool {
    unsafe {
        let class = wide(REGION_CLASS);
        let cursor = LoadCursorW(None, IDC_CROSS).unwrap_or_default();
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

fn draw_hint(hdc: HDC, font: HFONT, text: &str, rect: RECT) {
    if font.is_invalid() {
        return;
    }
    let mut units: Vec<u16> = text.encode_utf16().collect();
    let mut area = rect;
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, colorref((245, 247, 250)));
        DrawTextW(
            hdc,
            &mut units,
            &mut area,
            DT_CENTER | DT_TOP | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(hdc, old);
    }
}

fn frame(hdc: HDC, rect: RECT, thickness: i32) {
    let color = (255, 86, 86);
    let top = RECT {
        left: rect.left - thickness,
        top: rect.top - thickness,
        right: rect.right + thickness,
        bottom: rect.top,
    };
    let bottom = RECT {
        left: rect.left - thickness,
        top: rect.bottom,
        right: rect.right + thickness,
        bottom: rect.bottom + thickness,
    };
    let left = RECT {
        left: rect.left - thickness,
        top: rect.top,
        right: rect.left,
        bottom: rect.bottom,
    };
    let right = RECT {
        left: rect.right,
        top: rect.top,
        right: rect.right + thickness,
        bottom: rect.bottom,
    };
    fill_rect(hdc, top, color);
    fill_rect(hdc, bottom, color);
    fill_rect(hdc, left, color);
    fill_rect(hdc, right, color);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let st = STATE.with(|s| *s.borrow());
                let full = RECT {
                    left: 0,
                    top: 0,
                    right: st.width,
                    bottom: st.height,
                };
                // 整体半透明由分层窗口的 alpha 统一控制
                fill_rect(hdc, full, (12, 14, 20));
                draw_hint(
                    hdc,
                    st.font,
                    "拖拽选择要翻译的区域 · 右键 / Esc 取消",
                    RECT {
                        left: 0,
                        top: 22,
                        right: st.width,
                        bottom: 58,
                    },
                );
                if st.dragging {
                    if let Some(rect) = st.selection_rect() {
                        frame(hdc, rect, 2);
                        let label = format!("{} × {}", rect.right - rect.left, rect.bottom - rect.top);
                        let label_top = if rect.top > 34 { rect.top - 30 } else { rect.bottom + 8 };
                        draw_hint(
                            hdc,
                            st.font,
                            &label,
                            RECT {
                                left: rect.left,
                                top: label_top,
                                right: rect.right.max(rect.left + 120),
                                bottom: label_top + 26,
                            },
                        );
                    }
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if let Ok(cursor) = unsafe { LoadCursorW(None, IDC_CROSS) } {
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetCursor(cursor);
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                SetCapture(hwnd);
            }
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.start = Some((pt.x, pt.y));
                st.current = (pt.x, pt.y);
                st.dragging = true;
            });
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let dragging = STATE.with(|s| s.borrow().dragging);
            if dragging {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                STATE.with(|s| s.borrow_mut().current = (pt.x, pt.y));
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
                let _ = ReleaseCapture();
            }
            STATE.with(|s| {
                let mut st = s.borrow_mut();
                st.current = (pt.x, pt.y);
                st.dragging = false;
                if let Some((sx, sy)) = st.start {
                    let left = sx.min(pt.x);
                    let top = sy.min(pt.y);
                    let right = sx.max(pt.x);
                    let bottom = sy.max(pt.y);
                    if right - left >= 6 && bottom - top >= 6 {
                        st.result = Some(ScreenRect::new(left, top, right, bottom));
                    } else {
                        st.cancelled = true;
                    }
                } else {
                    st.cancelled = true;
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            unsafe {
                let _ = ReleaseCapture();
            }
            STATE.with(|s| s.borrow_mut().cancelled = true);
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if wparam.0 & 0xFFFF == VK_ESCAPE.0 as usize {
                STATE.with(|s| s.borrow_mut().cancelled = true);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            // 覆盖层不一定总能取得焦点，额外轮询 Esc 保证可以取消
            let esc = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16;
            if (esc & 0x8000) != 0 {
                STATE.with(|s| s.borrow_mut().cancelled = true);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
