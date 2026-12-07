//! 鼠标选区文本提取（整段翻译用）。
//!
//! 两条路径，都不模拟任何键盘输入（不发送 Ctrl+C）：
//! 1. UIA TextPattern 的选区：浏览器、编辑器等实现了文本模式的程序可直接读到；
//! 2. 剪贴板文本：原生 Win32 编辑框等不暴露文本选区的程序，需要用户先 Ctrl+C。
//!
//! 不发送 Ctrl+C 的原因：会覆盖用户剪贴板，而且在终端里等于发送中断信号。
//!
//! 运行在 Capture Worker 线程（已初始化 MTA）。

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Accessibility::{IUIAutomationElement, IUIAutomationTextPattern};

use crate::model::{CaptureResult, CaptureSource, ScreenRect};

use super::uia_provider::{detect_language, first_bounding_rect, range_text, Automation};

/// 选区文本上限。MyMemory 免费接口单次请求上限为 500 字符，超出部分直接截断。
pub const MAX_SELECTION_CHARS: usize = 500;

/// 读取 UIA 原始选区时的字节上限（防止异常控件返回超长内容）
const MAX_RAW_TEXT: i32 = 4096;

/// 折叠空白：换行、制表符、连续空格统一成单个空格，并去掉首尾空白
fn normalize_selection(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 按字符数截断（不会切在多字节字符中间）
fn clamp_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        (text.to_string(), false)
    } else {
        (text.chars().take(max).collect(), true)
    }
}

/// 从一个元素里取当前选区
fn selection_of(
    automation: &Automation,
    element: &IUIAutomationElement,
) -> Option<(String, Option<ScreenRect>)> {
    let pattern: IUIAutomationTextPattern = automation.text_pattern_of(element)?;
    let array = unsafe { pattern.GetSelection() }.ok()?;
    let len = unsafe { array.Length() }.ok()?.max(0);
    // 多段选区（很少见）只取前几段，避免拼接出无意义的长文本
    for index in 0..len.min(4) {
        let range = match unsafe { array.GetElement(index) } {
            Ok(r) => r,
            Err(_) => continue,
        };
        let raw = match range_text(&range, MAX_RAW_TEXT) {
            Some(t) => t,
            None => continue,
        };
        if let Some(text) = normalize_selection(&raw) {
            return Some((text, first_bounding_rect(&range)));
        }
    }
    None
}

/// 读取剪贴板中的纯文本（CF_UNICODETEXT），失败或为空返回 None
fn read_clipboard_text() -> Option<String> {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(None).is_err() {
            return None;
        }
        let mut text = None;
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT) {
            if !handle.is_invalid() {
                let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
                let ptr = GlobalLock(hglobal) as *const u16;
                if !ptr.is_null() {
                    let mut len = 0usize;
                    // 剪贴板文本以 NUL 结尾，限制扫描长度防止异常数据
                    while len < MAX_RAW_TEXT as usize && *ptr.add(len) != 0 {
                        len += 1;
                    }
                    let units = std::slice::from_raw_parts(ptr, len);
                    text = Some(String::from_utf16_lossy(units));
                    let _ = GlobalUnlock(hglobal);
                }
            }
        }
        let _ = CloseClipboard();
        text
    }
}

/// 读取当前鼠标选中的文本。`cursor_x/y` 只在取不到选区矩形时用于定位气泡。
pub fn capture_selection(cursor_x: i32, cursor_y: i32) -> Option<CaptureResult> {
    let fallback_bounds =
        ScreenRect::new(cursor_x - 12, cursor_y - 10, cursor_x + 12, cursor_y + 10);

    if let Some(automation) = Automation::create() {
        // 优先取焦点元素的选区（用户刚选完，焦点就在那个控件上），
        // 其次取光标所在元素（部分程序焦点在别的控件上，但选区仍可见）
        let mut candidates: Vec<IUIAutomationElement> = Vec::new();
        unsafe {
            if let Ok(focused) = automation.uia.GetFocusedElement() {
                candidates.push(focused);
            }
            if let Ok(at_point) = automation
                .uia
                .ElementFromPoint(POINT { x: cursor_x, y: cursor_y })
            {
                candidates.push(at_point);
            }
        }

        for element in &candidates {
            let (text, bounds) = match selection_of(&automation, element) {
                Some(v) => v,
                None => continue,
            };
            return Some(build_result(
                text,
                bounds.filter(|b| b.is_sane()).unwrap_or(fallback_bounds),
                CaptureSource::Selection,
            ));
        }
    }

    // 目标程序不暴露文本选区：退回剪贴板（用户可先 Ctrl+C 再按热键）
    let clipboard = read_clipboard_text().and_then(|t| normalize_selection(&t))?;
    Some(build_result(clipboard, fallback_bounds, CaptureSource::Clipboard))
}

fn build_result(text: String, word_bounds: ScreenRect, source: CaptureSource) -> CaptureResult {
    let (text, truncated) = clamp_chars(&text, MAX_SELECTION_CHARS);
    if truncated {
        crate::util::log_warn(
            "capture",
            &format!("选区超过 {} 字符，已截断", MAX_SELECTION_CHARS),
        );
    }
    CaptureResult {
        request_id: 0,
        source_language: detect_language(&text),
        word: text,
        // 选区本身就是完整待译文本，不再附带上下文，避免重复翻译
        sentence: String::new(),
        word_bounds,
        confidence: None,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_whitespace() {
        assert_eq!(
            normalize_selection("  hello\n\tworld  ").unwrap(),
            "hello world"
        );
        assert_eq!(normalize_selection("a   b\tc").unwrap(), "a b c");
        assert!(normalize_selection(" \n\t ").is_none());
    }

    #[test]
    fn clamp_keeps_char_boundaries() {
        let (text, truncated) = clamp_chars("你好世界", 2);
        assert_eq!(text, "你好");
        assert!(truncated);
        let (text, truncated) = clamp_chars("abc", 10);
        assert_eq!(text, "abc");
        assert!(!truncated);
    }
}





