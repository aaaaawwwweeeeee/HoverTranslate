//! 取词协调：优先 UIA，失败则截图 + OCR。
//!
//! 运行在 Capture Worker 线程（已初始化 MTA），不触碰任何窗口。

use crate::model::{CaptureConfig, CaptureResult, CaptureSource, ScreenRect};

use super::ocr_provider;
use super::uia_provider;

pub struct CaptureContext {
    pub ocr_languages: Vec<String>,
}

pub enum CaptureFailure {
    /// 目标位置没有可识别文字
    NoText,
    /// 当前没有选中的文本
    NoSelection,
    /// 系统未安装所需 OCR 语言
    OcrLanguageMissing,
    Cancelled,
}

impl CaptureFailure {
    pub fn user_message(&self) -> &'static str {
        match self {
            CaptureFailure::NoText => "未识别到可翻译的文字",
            CaptureFailure::NoSelection => "未检测到选中的文本",
            CaptureFailure::OcrLanguageMissing => "系统未安装英文 OCR 语言组件",
            CaptureFailure::Cancelled => "",
        }
    }
}

/// 读取当前鼠标选中的整段文本（不截图、不 OCR、不模拟按键）
pub fn capture_selection(
    x: i32,
    y: i32,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<CaptureResult, CaptureFailure> {
    use std::sync::atomic::Ordering;

    if cancelled.load(Ordering::Acquire) {
        return Err(CaptureFailure::Cancelled);
    }
    match super::selection::capture_selection(x, y) {
        Some(mut result) => {
            result.request_id = 0;
            Ok(result)
        }
        None => Err(CaptureFailure::NoSelection),
    }
}

/// 执行一次取词
pub fn capture_at(
    x: i32,
    y: i32,
    config: &CaptureConfig,
    context: &CaptureContext,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<CaptureResult, CaptureFailure> {
    use std::sync::atomic::Ordering;

    if cancelled.load(Ordering::Acquire) {
        return Err(CaptureFailure::Cancelled);
    }

    // 1. UIA（成功时无需截图）
    let uia_result = uia_provider::capture_at(x, y, config.max_word_len);
    crate::util::log_info(
        "capture",
        &format!("UIA 结果：{}", if uia_result.is_some() { "命中" } else { "未命中" }),
    );
    if let Some(mut result) = uia_result {
        if cancelled.load(Ordering::Acquire) {
            return Err(CaptureFailure::Cancelled);
        }
        result.request_id = 0;
        return Ok(result);
    }

    if cancelled.load(Ordering::Acquire) {
        return Err(CaptureFailure::Cancelled);
    }

    // 2. OCR 兜底
    let language = match ocr_provider::pick_language(&config.source_language, &context.ocr_languages) {
        Some(l) => l,
        None => return Err(CaptureFailure::OcrLanguageMissing),
    };

    let ocr_started = crate::util::tick_ms();
    let ocr_result = ocr_provider::capture_at(
        x,
        y,
        config.capture_width,
        config.capture_height,
        &language,
        config.max_word_len,
    );
    crate::util::log_info(
        "capture",
        &format!(
            "OCR 结果：{}，耗时 {}ms",
            if ocr_result.is_some() { "命中" } else { "未命中" },
            crate::util::tick_ms().saturating_sub(ocr_started)
        ),
    );
    match ocr_result {
        Some(mut result) => {
            if cancelled.load(Ordering::Acquire) {
                return Err(CaptureFailure::Cancelled);
            }
            result.request_id = 0;
            Ok(result)
        }
        None => Err(CaptureFailure::NoText),
    }
}

/// 截图翻译：对用户框选的区域做 OCR，整段文字作为待译内容。
pub fn capture_screenshot(
    rect: ScreenRect,
    config: &CaptureConfig,
    context: &CaptureContext,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<CaptureResult, CaptureFailure> {
    use std::sync::atomic::Ordering;

    if cancelled.load(Ordering::Acquire) {
        return Err(CaptureFailure::Cancelled);
    }
    let language = match ocr_provider::pick_language(&config.source_language, &context.ocr_languages) {
        Some(l) => l,
        None => return Err(CaptureFailure::OcrLanguageMissing),
    };

    // 区域选择覆盖层是半透明的：等它真正从屏幕消失后再截图，
    // 否则截图会带上遮罩色，OCR 对比度明显下降。
    std::thread::sleep(std::time::Duration::from_millis(120));
    if cancelled.load(Ordering::Acquire) {
        return Err(CaptureFailure::Cancelled);
    }

    let ocr_started = crate::util::tick_ms();
    let recognized = ocr_provider::recognize_region(
        rect,
        &language,
        super::selection::MAX_SELECTION_CHARS,
    );
    crate::util::log_info(
        "capture",
        &format!(
            "截图 OCR 结果：{}，耗时 {}ms",
            if recognized.is_some() { "命中" } else { "未命中" },
            crate::util::tick_ms().saturating_sub(ocr_started)
        ),
    );

    match recognized {
        Some((text, source_language)) => Ok(CaptureResult {
            request_id: 0,
            word: text,
            // 整段文字本身就是待译内容，不再附带上下文
            sentence: String::new(),
            source_language,
            word_bounds: rect,
            confidence: None,
            source: CaptureSource::Screenshot,
        }),
        None => Err(CaptureFailure::NoText),
    }
}
