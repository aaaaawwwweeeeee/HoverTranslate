//! 缓存键生成与规范化。
//!
//! 键包含：规范化原文 + 目标语言 + 语境哈希 + Provider + 结果版本，
//! 保证更换翻译服务后不会错误复用另一服务的结果。

use crate::model::RESULT_VERSION;
use crate::util::sha256_hex;

/// 规范化单词/文本：小写、合并空白、去除首尾标点残留
pub fn normalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for ch in text.chars() {
        let c = if ch.is_whitespace() {
            ' '
        } else {
            ch.to_lowercase().next().unwrap_or(ch)
        };
        if c == ' ' {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out.trim().to_string()
}

/// 语境哈希：只取句子前 120 个字符，避免超长上下文影响键稳定性
pub fn context_hash(sentence: &str, word: &str) -> String {
    let normalized = normalize_text(sentence);
    let word_norm = normalize_text(word);
    if normalized.is_empty() || normalized == word_norm {
        return "*".to_string();
    }
    let short: String = normalized.chars().take(120).collect();
    let digest = sha256_hex(short.as_bytes());
    digest[..12].to_string()
}

pub fn translation_key(
    word: &str,
    sentence: &str,
    target_lang: &str,
    provider: &str,
    endpoint: &str,
) -> String {
    // endpoint 为服务端标识（base_url+model 的短哈希）：
    // 同一 provider 换自定义网关或模型后，缓存键不同，不会串用旧结果
    format!(
        "t:{}:{}:{}:{}:{}:{}",
        normalize_text(word),
        target_lang,
        context_hash(sentence, word),
        provider,
        endpoint,
        RESULT_VERSION
    )
}

/// 只按单词生成的键，用于语境缺失时的回退查询
pub fn word_only_key(word: &str, target_lang: &str, provider: &str, endpoint: &str) -> String {
    format!(
        "t:{}:{}:*:{}:{}:{}",
        normalize_text(word),
        target_lang,
        provider,
        endpoint,
        RESULT_VERSION
    )
}

/// 音频缓存文件名（不含扩展名）
pub fn audio_key(text: &str, lang: &str, accent: &str, source: &str) -> String {
    let material = format!(
        "{}|{}|{}|{}|a1",
        normalize_text(text),
        lang,
        accent,
        source
    );
    sha256_hex(material.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_basic() {
        assert_eq!(normalize_text("  Hello   World  "), "hello world");
        assert_eq!(normalize_text("Don't"), "don't");
    }

    #[test]
    fn key_stable_and_distinct() {
        let a = translation_key("hello", "hello there", "zh-CN", "deepl", "ep1");
        let b = translation_key("Hello", "hello there", "zh-CN", "deepl", "ep1");
        assert_eq!(a, b);
        let c = translation_key("hello", "hello there", "zh-CN", "openai", "ep1");
        assert_ne!(a, c);
        // 换自定义网关/模型（endpoint 不同）必须得到不同键
        let d = translation_key("hello", "hello there", "zh-CN", "openai", "ep2");
        assert_ne!(c, d);
        let e = word_only_key("hello", "zh-CN", "openai", "ep2");
        assert_ne!(c, e);
    }

    #[test]
    fn audio_key_is_hex() {
        let k = audio_key("hello", "en", "us", "dictionary");
        assert_eq!(k.len(), 64);
        assert!(k.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
