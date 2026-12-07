//! Provider 集合与共享工具。

pub mod deepl;
pub mod dictionary;
pub mod libretranslate;
pub mod mymemory;
pub mod openai;

use crate::platform::winhttp::{HttpError, HttpResponse};
use crate::translation::provider::{TranslateError, TranslationProvider};

pub fn map_http_error(err: HttpError) -> TranslateError {
    match err {
        HttpError::InvalidUrl(m) => TranslateError::Config(format!("接口地址无效：{}", m)),
        HttpError::Timeout => TranslateError::Timeout,
        HttpError::Cancelled => TranslateError::Cancelled,
        HttpError::TooLarge => TranslateError::TooLarge,
        HttpError::Network(m) => TranslateError::Network(m),
    }
}

/// 把 HTTP 状态码转换为可读错误
pub fn check_status(resp: &HttpResponse) -> Result<(), TranslateError> {
    match resp.status {
        200..=299 => Ok(()),
        401 | 403 => Err(TranslateError::Auth),
        429 => Err(TranslateError::RateLimited),
        400..=499 => Err(TranslateError::Protocol(format!("HTTP {}", resp.status))),
        code => Err(TranslateError::Server(code)),
    }
}

pub fn parse_json(resp: &HttpResponse) -> Result<serde_json::Value, TranslateError> {
    serde_json::from_slice::<serde_json::Value>(&resp.body)
        .map_err(|e| TranslateError::Protocol(format!("JSON 解析失败（{}）", e)))
}

/// 按 id 创建 Provider
pub fn create(
    id: &str,
    base_url: &str,
    model: &str,
) -> Result<Box<dyn TranslationProvider>, TranslateError> {
    let base = base_url.trim().trim_end_matches('/').to_string();
    match id {
        "mymemory" => Ok(Box::new(mymemory::MyMemory)),
        "deepl" => {
            let base = if base.is_empty() {
                "https://api-free.deepl.com".to_string()
            } else {
                base
            };
            Ok(Box::new(deepl::DeepL::new(base)))
        }
        "openai" => {
            if base.is_empty() {
                return Err(TranslateError::Config("请填写 OpenAI 兼容接口的 Base URL".into()));
            }
            let model = if model.trim().is_empty() {
                "gpt-4o-mini".to_string()
            } else {
                model.trim().to_string()
            };
            Ok(Box::new(openai::OpenAiCompatible::new(base, model)))
        }
        "libretranslate" => {
            let base = if base.is_empty() {
                "https://libretranslate.com".to_string()
            } else {
                base
            };
            Ok(Box::new(libretranslate::LibreTranslate::new(base)))
        }
        other => Err(TranslateError::Config(format!("未知的翻译服务：{}", other))),
    }
}

pub fn needs_key(id: &str) -> bool {
    crate::translation::provider::provider_info(id).needs_key
}
