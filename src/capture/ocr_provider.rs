//! Windows 本地 OCR 取词（`Windows.Media.Ocr`）。
//!
//! - 引擎懒加载：只有真正需要 OCR 时才创建；
//! - 语言能力在启动时只做记录，缺失时给出一次性提示；
//! - 位图、SoftwareBitmap 与 GDI 资源全部在函数内释放；
//! - 不虚构置信度：`OcrWord` 不提供逐词置信度。

use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::{OcrEngine, OcrResult};
use windows::Storage::Streams::DataWriter;

use crate::capture::screen_capturer::{capture_region, CapturedImage};
use crate::capture::word_selector::{select_ocr_word, WordBox};
use crate::model::{CaptureResult, CaptureSource, ScreenRect};

/// 查询系统已安装的 OCR 语言标签
pub fn available_languages() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        if let Ok(size) = list.Size() {
            for i in 0..size {
                if let Ok(lang) = list.GetAt(i) {
                    if let Ok(tag) = lang.LanguageTag() {
                        out.push(tag.to_string());
                    }
                }
            }
        }
    }
    out
}

/// 为源语言挑选可用的 OCR 语言标签
pub fn pick_language(source_language: &str, available: &[String]) -> Option<String> {
    let find = |prefix: &str| {
        available
            .iter()
            .find(|tag| tag.to_ascii_lowercase().starts_with(prefix))
            .cloned()
    };
    // 自动模式：识别前无法知道语言，按 en→zh→ja→ko 优先级选引擎；
    // 识别完成后再由 lang_detect 对识别文本重新判定语言用于翻译。
    if source_language == "auto" {
        for prefix in ["en", "zh", "ja", "ko"] {
            if let Some(tag) = find(prefix) {
                return Some(tag);
            }
        }
        return available.first().cloned();
    }
    // 源语言与 OCR 语言必须匹配，否则识别结果是乱码
    let prefix = if source_language.starts_with("zh") {
        "zh"
    } else if source_language.starts_with("ja") {
        "ja"
    } else if source_language.starts_with("ko") {
        "ko"
    } else {
        "en"
    };
    find(prefix)
}

fn create_engine(language_tag: &str) -> Option<OcrEngine> {
    let tag = HSTRING::from(language_tag);
    let language = Language::CreateLanguage(&tag).ok()?;
    OcrEngine::TryCreateFromLanguage(&language).ok()
}

fn to_software_bitmap(image: &CapturedImage) -> Option<SoftwareBitmap> {
    {
        let writer = match DataWriter::new() {
            Ok(w) => w,
            Err(e) => {
                crate::util::log_warn("ocr", &format!("DataWriter 创建失败：{:?}", e.code()));
                return None;
            }
        };
        if let Err(e) = writer.WriteBytes(&image.bgra) {
            crate::util::log_warn("ocr", &format!("写入像素失败：{:?}", e.code()));
            return None;
        }
        let buffer = match writer.DetachBuffer() {
            Ok(b) => b,
            Err(e) => {
                crate::util::log_warn("ocr", &format!("DetachBuffer 失败：{:?}", e.code()));
                return None;
            }
        };
        match SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            image.width as i32,
            image.height as i32,
        ) {
            Ok(b) => Some(b),
            Err(e) => {
                crate::util::log_warn("ocr", &format!("SoftwareBitmap 创建失败：{:?}", e.code()));
                None
            }
        }
    }
}

struct OcrLineData {
    text: String,
    words: Vec<WordBox>,
}

fn collect_lines(result: &OcrResult, origin_x: i32, origin_y: i32) -> Vec<OcrLineData> {
    let mut lines = Vec::new();
    let ocr_lines = match result.Lines() {
        Ok(l) => l,
        Err(_) => return lines,
    };
    let line_count = ocr_lines.Size().unwrap_or(0);

    for line_index in 0..line_count {
        let line = match ocr_lines.GetAt(line_index) {
            Ok(l) => l,
            Err(_) => continue,
        };
        let line_text = line
            .Text()
            .map(|t| t.to_string())
            .unwrap_or_default();

        let mut word_boxes = Vec::new();
        if let Ok(words) = line.Words() {
            let word_count = words.Size().unwrap_or(0);
            for word_index in 0..word_count {
                let word = match words.GetAt(word_index) {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let text = word
                    .Text()
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                let rect = match word.BoundingRect() {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                let screen_rect = ScreenRect::new(
                    origin_x + rect.X.round() as i32,
                    origin_y + rect.Y.round() as i32,
                    origin_x + (rect.X + rect.Width).round() as i32,
                    origin_y + (rect.Y + rect.Height).round() as i32,
                );
                if !screen_rect.is_sane() || text.trim().is_empty() {
                    continue;
                }
                word_boxes.push(WordBox {
                    text: text.trim().to_string(),
                    rect: screen_rect,
                    line_index: line_index as usize,
                });
            }
        }

        lines.push(OcrLineData {
            text: line_text.trim().to_string(),
            words: word_boxes,
        });
    }
    lines
}

/// 截图 + OCR 取词。`language_tag` 由调用方从可用语言中选择。
pub fn capture_at(
    x: i32,
    y: i32,
    capture_width: u32,
    capture_height: u32,
    language_tag: &str,
    max_word_len: u32,
) -> Option<CaptureResult> {
    let engine = match create_engine(language_tag) {
        Some(e) => e,
        None => {
            crate::util::log_warn("ocr", "无法创建 OCR 引擎");
            return None;
        }
    };

    // 以鼠标为中心，向下多留一些空间（字幕通常在下方）
    let width = capture_width as i32;
    let height = capture_height as i32;
    let left = x - width / 2;
    let top = y - height / 3;
    let rect = ScreenRect::new(left, top, left + width, top + height);

    let image = match capture_region(rect) {
        Ok(i) => i,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("截图失败：{}", e));
            return None;
        }
    };
    if image.looks_blank() {
        crate::util::log_info("ocr", "截图为空白画面");
        return None;
    }

    let bitmap = to_software_bitmap(&image)?;
    let operation = match engine.RecognizeAsync(&bitmap) {
        Ok(op) => op,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("RecognizeAsync 失败：{:?}", e.code()));
            return None;
        }
    };
    let result = match operation.get() {
        Ok(r) => r,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("等待识别结果失败：{:?}", e.code()));
            return None;
        }
    };

    let lines = collect_lines(&result, image.origin_x, image.origin_y);
    crate::util::log_info(
        "ocr",
        &format!("识别到 {} 行、{} 个词", lines.len(), lines.iter().map(|l| l.words.len()).sum::<usize>()),
    );
    let line_texts: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
    let all_words: Vec<WordBox> = lines.iter().flat_map(|l| l.words.clone()).collect();
    if all_words.is_empty() {
        return None;
    }

    let (raw_word, sentence, word_bounds) = select_ocr_word(&all_words, x, y, &line_texts)?;
    let word = crate::capture::word_selector::clean_word(&raw_word)?;
    if word.chars().count() > max_word_len as usize {
        return None;
    }

    Some(CaptureResult {
        request_id: 0,
        word,
        sentence: sentence.chars().take(300).collect(),
        source_language: crate::capture::uia_provider::detect_language(&sentence),
        word_bounds,
        // 系统不提供逐词置信度，这里保持 None，不伪造
        confidence: None,
        source: CaptureSource::Ocr,
    })
}

/// 截图翻译：识别整块区域内的全部文字（不挑选光标下的单词）。
///
/// 返回（归一化后的整段文本，检测出的源语言）。文本按字符数截断到 `max_chars`，
/// 与选区翻译一致（免费翻译接口对单次请求长度有限制）。
pub fn recognize_region(
    rect: ScreenRect,
    language_tag: &str,
    max_chars: usize,
) -> Option<(String, String)> {
    let engine = match create_engine(language_tag) {
        Some(e) => e,
        None => {
            crate::util::log_warn("ocr", "无法创建 OCR 引擎");
            return None;
        }
    };
    let image = match capture_region(rect) {
        Ok(i) => i,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("截图失败：{}", e));
            return None;
        }
    };
    if image.looks_blank() {
        crate::util::log_info("ocr", "截图为空白画面");
        return None;
    }

    let bitmap = to_software_bitmap(&image)?;
    let operation = match engine.RecognizeAsync(&bitmap) {
        Ok(op) => op,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("RecognizeAsync 失败：{:?}", e.code()));
            return None;
        }
    };
    let result = match operation.get() {
        Ok(r) => r,
        Err(e) => {
            crate::util::log_warn("ocr", &format!("等待识别结果失败：{:?}", e.code()));
            return None;
        }
    };

    let lines = collect_lines(&result, image.origin_x, image.origin_y);
    crate::util::log_info("ocr", &format!("截图区域识别到 {} 行", lines.len()));
    let mut text = String::new();
    for line in &lines {
        let trimmed = line.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(trimmed);
    }
    if text.chars().count() > max_chars {
        text = text.chars().take(max_chars).collect();
        crate::util::log_warn(
            "ocr",
            &format!("截图文字超过 {} 字符，已截断", max_chars),
        );
    }
    text = text.trim().to_string();
    if text.is_empty() {
        return None;
    }
    let language = crate::capture::uia_provider::detect_language(&text);
    Some((text, language))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_language_prefers_matching_prefix() {
        let available = vec!["zh-Hans-CN".to_string(), "en-US".to_string()];
        assert_eq!(pick_language("en", &available).unwrap(), "en-US");
        assert_eq!(pick_language("zh", &available).unwrap(), "zh-Hans-CN");
        assert!(pick_language("ja", &available).is_none());
    }
}
