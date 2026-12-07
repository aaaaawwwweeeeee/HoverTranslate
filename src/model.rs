//! 统一数据模型：贯穿取词、翻译、缓存、气泡与发音。

use serde::{Deserialize, Serialize};

pub type RequestId = u64;

/// 物理屏幕坐标（不使用逻辑 DPI 坐标）
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_sane(&self) -> bool {
        self.right > self.left
            && self.bottom > self.top
            && self.width() <= 4096
            && self.height() <= 4096
            && self.left > -20_000
            && self.top > -20_000
            && self.right < 40_000
            && self.bottom < 40_000
    }

    /// 点到矩形的最短距离（点在内部时为 0）
    pub fn distance_to(&self, x: i32, y: i32) -> f64 {
        let dx = (self.left - x).max(0).max(x - self.right) as f64;
        let dy = (self.top - y).max(0).max(y - self.bottom) as f64;
        (dx * dx + dy * dy).sqrt()
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureSource {
    Uia,
    Ocr,
    /// 鼠标选中的整段文本
    Selection,
    /// 取不到选区时退回剪贴板文本（用户先 Ctrl+C 再按热键）
    Clipboard,
    /// 用户框选屏幕区域后截图 OCR 识别出的整段文字
    Screenshot,
}

#[derive(Debug, Clone)]
pub struct CaptureResult {
    pub request_id: RequestId,
    pub word: String,
    pub sentence: String,
    pub source_language: String,
    pub word_bounds: ScreenRect,
    pub confidence: Option<f32>,
    pub source: CaptureSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TranslationResult {
    pub source_text: String,
    pub translated_text: String,
    pub phonetic_uk: Option<String>,
    pub phonetic_us: Option<String>,
    pub audio_uk_url: Option<String>,
    pub audio_us_url: Option<String>,
    pub provider: String,
    pub result_version: String,
    pub created_at_unix: i64,
}

impl TranslationResult {
    pub fn audio_url_for(&self, accent: &str) -> Option<&str> {
        match accent {
            "uk" => self.audio_uk_url.as_deref().or(self.audio_us_url.as_deref()),
            _ => self.audio_us_url.as_deref().or(self.audio_uk_url.as_deref()),
        }
    }

    pub fn phonetic_for(&self, accent: &str) -> Option<&str> {
        match accent {
            "uk" => self.phonetic_uk.as_deref().or(self.phonetic_us.as_deref()),
            _ => self.phonetic_us.as_deref().or(self.phonetic_uk.as_deref()),
        }
    }
}

/// 翻译结果版本，改变解析逻辑时递增，使旧缓存失效
pub const RESULT_VERSION: &str = "1";

#[derive(Debug, Clone)]
pub struct SpeechRequest {
    pub request_id: RequestId,
    pub text: String,
    pub language: String,
    pub accent: String,
    pub preferred_audio_url: Option<String>,
}

/// 单次取词的设置快照，避免把整份设置跨线程共享
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub capture_width: u32,
    pub capture_height: u32,
    pub max_word_len: u32,
    pub source_language: String,
}
