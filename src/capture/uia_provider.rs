//! UI Automation 文本提取。
//!
//! 优先从标准控件直接取到真实文字与词框，成功时完全不需要截图与 OCR。
//! UIA 失败是正常路径（浏览器、Electron、自绘界面差异很大），静默降级到 OCR。

use windows::core::Interface;
use windows::Win32::Foundation::POINT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayUnaccessData,
};
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextRange,
    CUIAutomation, TextUnit_Line, TextUnit_Word, UIA_TextPatternId,
};

use crate::model::{CaptureResult, CaptureSource, ScreenRect};

pub(crate) struct Automation {
    pub(crate) uia: IUIAutomation,
}

impl Automation {
    pub(crate) fn create() -> Option<Self> {
        unsafe {
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            Some(Self { uia })
        }
    }

    fn text_pattern_at(&self, x: i32, y: i32) -> Option<IUIAutomationTextPattern> {
        unsafe {
            let element = self.uia.ElementFromPoint(POINT { x, y }).ok()?;
            self.text_pattern_of(&element)
        }
    }

    /// 元素是否支持文本模式，支持则返回该模式
    pub(crate) fn text_pattern_of(
        &self,
        element: &IUIAutomationElement,
    ) -> Option<IUIAutomationTextPattern> {
        unsafe {
            let unknown = element.GetCurrentPattern(UIA_TextPatternId).ok()?;
            unknown.cast::<IUIAutomationTextPattern>().ok()
        }
    }
}

/// 读取文本范围的第一个包围矩形（物理像素）
pub(crate) fn first_bounding_rect(range: &IUIAutomationTextRange) -> Option<ScreenRect> {
    unsafe {
        let array = range.GetBoundingRectangles().ok()?;
        if array.is_null() {
            return None;
        }
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        let access = SafeArrayAccessData(array, &mut data);
        if access.is_err() || data.is_null() {
            let _ = SafeArrayDestroy(array);
            return None;
        }

        let mut result = None;
        let lb = SafeArrayGetLBound(array, 1).unwrap_or(0);
        let ub = SafeArrayGetUBound(array, 1).unwrap_or(-1);
        let count = (ub - lb + 1).max(0) as usize;
        if count >= 4 {
            let values = std::slice::from_raw_parts(data as *const f64, count);
            // 每组 4 个 double：left, top, width, height
            let mut best: Option<ScreenRect> = None;
            let mut idx = 0usize;
            while idx + 3 < values.len() {
                let (l, t, w, h) = (values[idx], values[idx + 1], values[idx + 2], values[idx + 3]);
                if w > 0.0 && h > 0.0 {
                    let rect = ScreenRect::new(
                        l.round() as i32,
                        t.round() as i32,
                        (l + w).round() as i32,
                        (t + h).round() as i32,
                    );
                    if rect.is_sane() {
                        best = Some(rect);
                        break;
                    }
                }
                idx += 4;
            }
            result = best;
        }

        let _ = SafeArrayUnaccessData(array);
        let _ = SafeArrayDestroy(array);
        result
    }
}

pub(crate) fn range_text(range: &IUIAutomationTextRange, max_len: i32) -> Option<String> {
    unsafe {
        let bstr = range.GetText(max_len).ok()?;
        let text = bstr.to_string();
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

/// 在指定物理坐标处尝试用 UIA 取词
pub fn capture_at(x: i32, y: i32, max_word_len: u32) -> Option<CaptureResult> {
    let automation = Automation::create()?;
    let pattern = automation.text_pattern_at(x, y)?;

    let range = unsafe { pattern.RangeFromPoint(POINT { x, y }).ok()? };

    let word_range = range.clone();
    unsafe {
        word_range.ExpandToEnclosingUnit(TextUnit_Word).ok()?;
    }
    let raw_word = range_text(&word_range, 256)?;
    let word = crate::capture::word_selector::clean_word(&raw_word)?;
    if word.chars().count() > max_word_len as usize {
        return None;
    }

    // 句子上下文：以整行作为近似（UIA 没有 Sentence 文本单位）
    let line_range = range.clone();
    let sentence = if unsafe { line_range.ExpandToEnclosingUnit(TextUnit_Line) }.is_ok() {
        range_text(&line_range, 1024).unwrap_or_else(|| word.clone())
    } else {
        word.clone()
    };

    let word_bounds = first_bounding_rect(&word_range)
        .or_else(|| first_bounding_rect(&range))
        .unwrap_or_else(|| ScreenRect::new(x - 12, y - 10, x + 12, y + 10));

    if !word_bounds.is_sane() {
        return None;
    }

    Some(CaptureResult {
        request_id: 0,
        word,
        sentence: sentence.trim().chars().take(300).collect(),
        // 用整行做语言识别：单词太短（如 "chat"）在拉丁语系间无法区分，
        // 整行的高频词/特征字符才有判别力
        source_language: detect_language(&sentence),
        word_bounds,
        confidence: Some(1.0),
        source: CaptureSource::Uia,
    })
}

/// 语言识别统一走本地检测模块（旧实现只会判 en/zh，已移除）
pub use crate::lang_detect::detect_language;
