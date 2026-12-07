//! 英文词典增强：补全音标与真人发音地址。
//!
//! 使用 dictionaryapi.dev 的公开接口（仅对单个英文单词生效）。
//! 该步骤是可选的锦上添花，任何失败都不影响翻译结果显示。

use serde::Deserialize;

use crate::model::TranslationResult;
use crate::platform::winhttp::{request, HttpRequest};
use crate::task::TaskControl;
use crate::util::url_encode;

const MAX_AUDIO_URL_LEN: usize = 400;

#[derive(Deserialize)]
struct Entry {
    phonetic: Option<String>,
    phonetics: Option<Vec<Phonetic>>,
}

#[derive(Deserialize)]
struct Phonetic {
    text: Option<String>,
    audio: Option<String>,
}

/// 是否为可查词典的单个英文单词
pub fn is_single_english_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 32
        && word.chars().all(|c| c.is_ascii_alphabetic() || c == '\'' || c == '-')
}

/// 真人发音备用来源。
///
/// dictionaryapi.dev 的音频 CDN 已失效（实测返回 404/403 的 HTML 页面），
/// 因此改用有道词典发音接口：`type=1` 英音、`type=2` 美音，直接返回 audio/mpeg。
/// 仅对单个英文单词生效，其余情况交给系统语音兜底。
pub fn youdao_audio_url(word: &str, accent: &str) -> Option<String> {
    if !is_single_english_word(word) {
        return None;
    }
    let voice_type = if accent == "uk" { 1 } else { 2 };
    Some(format!(
        "https://dict.youdao.com/dictvoice?audio={}&type={}",
        url_encode(&word.to_ascii_lowercase()),
        voice_type
    ))
}

/// 任意语言的朗读（TTS）地址。
///
/// dictvoice 带 `le=<语言>` 参数时按指定语言朗读，实测
/// zh/ja/ko/ru/fr/de/es/pt/it/en 均返回 audio/mpeg；
/// 不带 le 参数时韩语/俄语会返回 500。支持整句，上限 200 字符。
pub fn tts_url(text: &str, lang: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 200 {
        return None;
    }
    let le = match lang {
        "zh" | "zh-CN" | "zh-TW" => "zh",
        "ja" => "ja",
        "ko" => "ko",
        "ru" => "ru",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "pt" => "pt",
        "it" => "it",
        "en" => "en",
        _ => return None,
    };
    Some(format!(
        "https://dict.youdao.com/dictvoice?audio={}&le={}",
        url_encode(trimmed),
        le
    ))
}

fn valid_audio_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.len() < 12 || trimmed.len() > MAX_AUDIO_URL_LEN {
        return None;
    }
    if !trimmed.starts_with("https://") {
        return None;
    }
    if trimmed.contains(' ') || trimmed.contains('"') || trimmed.contains('<') {
        return None;
    }
    Some(trimmed.to_string())
}

fn normalize_phonetic(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('[') {
        Some(trimmed.chars().take(60).collect())
    } else {
        Some(format!("/{}/", trimmed.chars().take(56).collect::<String>()))
    }
}

/// 为英文单词补充音标与发音地址（best-effort）
pub fn enrich(word: &str, result: &mut TranslationResult, control: &TaskControl) {
    if !is_single_english_word(word) {
        return;
    }
    let url = format!(
        "https://api.dictionaryapi.dev/api/v2/entries/en/{}",
        url_encode(&word.to_ascii_lowercase())
    );
    let http_req = HttpRequest {
        method: "GET",
        url,
        headers: vec![("Accept".into(), "application/json".into())],
        body: None,
        timeout_ms: 6000,
    };
    let resp = match request(&http_req, 256 * 1024, control.flag()) {
        Ok(r) => r,
        Err(e) => {
            crate::util::log_warn("dictionary", &format!("词典查询失败：{}", e));
            return;
        }
    };
    if !(200..300).contains(&resp.status) {
        crate::util::log_warn("dictionary", &format!("词典查询失败：HTTP {}", resp.status));
        return;
    }
    let entries: Vec<Entry> = match serde_json::from_slice(&resp.body) {
        Ok(e) => e,
        Err(e) => {
            crate::util::log_warn("dictionary", &format!("词典响应解析失败：{}", e));
            return;
        }
    };

    let mut general_phonetic: Option<String> = None;
    let mut uk: Option<(Option<String>, Option<String>)> = None;
    let mut us: Option<(Option<String>, Option<String>)> = None;

    for entry in entries.iter().take(3) {
        if general_phonetic.is_none() {
            if let Some(p) = entry.phonetic.as_deref().and_then(normalize_phonetic) {
                general_phonetic = Some(p);
            }
        }
        if let Some(list) = &entry.phonetics {
            for ph in list {
                let text = ph.text.as_deref().and_then(normalize_phonetic);
                let audio = ph.audio.as_deref().and_then(valid_audio_url);
                let lower = audio.clone().unwrap_or_default().to_ascii_lowercase();
                if lower.contains("-uk") || lower.contains("_uk") || lower.contains("-gb") {
                    if uk.is_none() && (text.is_some() || audio.is_some()) {
                        uk = Some((text, audio));
                    }
                } else if lower.contains("-us") || lower.contains("_us") {
                    if us.is_none() && (text.is_some() || audio.is_some()) {
                        us = Some((text, audio));
                    }
                } else if us.is_none() && text.is_some() {
                    us = Some((text, audio));
                }
            }
        }
    }

    let (uk_text, uk_audio) = uk.unwrap_or((None, None));
    let (us_text, us_audio) = us.unwrap_or((None, None));

    if result.phonetic_uk.is_none() {
        result.phonetic_uk = uk_text.or_else(|| general_phonetic.clone());
    }
    if result.phonetic_us.is_none() {
        result.phonetic_us = us_text.or_else(|| general_phonetic);
    }
    if result.audio_uk_url.is_none() {
        result.audio_uk_url = uk_audio;
    }
    if result.audio_us_url.is_none() {
        result.audio_us_url = us_audio;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_filter() {
        assert!(is_single_english_word("hello"));
        assert!(is_single_english_word("don't"));
        assert!(!is_single_english_word("hello world"));
        assert!(!is_single_english_word("你好"));
    }

    #[test]
    fn url_filter() {
        assert!(valid_audio_url("https://api.dictionaryapi.dev/media/pronunciations/en/hello-us.mp3").is_some());
        assert!(valid_audio_url("http://example.com/a.mp3").is_none());
        assert!(valid_audio_url("file:///c:/a.mp3").is_none());
    }

    #[test]
    fn youdao_url_shape() {
        let us = youdao_audio_url("Hello", "us").unwrap();
        assert_eq!(us, "https://dict.youdao.com/dictvoice?audio=hello&type=2");
        let uk = youdao_audio_url("don't", "uk").unwrap();
        assert_eq!(uk, "https://dict.youdao.com/dictvoice?audio=don%27t&type=1");
        assert!(youdao_audio_url("hello world", "us").is_none());
        assert!(youdao_audio_url("你好", "us").is_none());
    }

    #[test]
    fn tts_url_shape() {
        assert_eq!(
            tts_url("你好", "zh-CN").unwrap(),
            "https://dict.youdao.com/dictvoice?audio=%E4%BD%A0%E5%A5%BD&le=zh"
        );
        assert_eq!(
            tts_url("bonjour", "fr").unwrap(),
            "https://dict.youdao.com/dictvoice?audio=bonjour&le=fr"
        );
        assert!(tts_url("", "fr").is_none());
        assert!(tts_url("xx", "klingon").is_none());
        let long = "a".repeat(201);
        assert!(tts_url(&long, "fr").is_none());
    }
}
