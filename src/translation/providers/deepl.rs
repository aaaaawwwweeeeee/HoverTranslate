//! DeepL 官方接口适配。

use serde::Deserialize;

use crate::model::{TranslationResult, RESULT_VERSION};
use crate::platform::winhttp::{request, HttpRequest};
use crate::task::TaskControl;
use crate::translation::provider::{
    clamp_text, TranslateError, TranslateRequest, TranslationProvider,
};
use crate::translation::providers::{check_status, map_http_error};
use crate::util::{now_unix, url_encode};

pub struct DeepL {
    base_url: String,
}

impl DeepL {
    pub fn new(base_url: String) -> Self {
        Self { base_url }
    }
}

#[derive(Deserialize)]
struct Resp {
    translations: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    text: Option<String>,
}

fn target_code(lang: &str) -> &'static str {
    match lang {
        "zh" | "zh-CN" => "ZH",
        "zh-TW" => "ZH-HANT",
        "en" => "EN-US",
        "ja" => "JA",
        "ko" => "KO",
        "fr" => "FR",
        "de" => "DE",
        "es" => "ES",
        "ru" => "RU",
        "pt" => "PT",
        "it" => "IT",
        _ => "ZH",
    }
}

fn source_code(lang: &str) -> Option<&'static str> {
    match lang {
        "en" => Some("EN"),
        "ja" => Some("JA"),
        "ko" => Some("KO"),
        "zh" | "zh-CN" | "zh-TW" => Some("ZH"),
        "fr" => Some("FR"),
        "de" => Some("DE"),
        "es" => Some("ES"),
        "ru" => Some("RU"),
        "pt" => Some("PT"),
        "it" => Some("IT"),
        // "auto" 或未知值：不传 source_lang，由 DeepL 服务端自动检测
        _ => None,
    }
}

impl TranslationProvider for DeepL {
    fn provider_id(&self) -> &'static str {
        "deepl"
    }

    fn translate(
        &self,
        req: &TranslateRequest<'_>,
        api_key: &str,
        control: &TaskControl,
    ) -> Result<TranslationResult, TranslateError> {
        if api_key.trim().is_empty() {
            return Err(TranslateError::Config("请先在设置中填写 DeepL API Key".into()));
        }

        let mut body = format!(
            "text={}&target_lang={}",
            url_encode(req.word),
            target_code(req.target_language)
        );
        if let Some(src) = source_code(req.source_language) {
            body.push_str(&format!("&source_lang={}", src));
        }

        let http_req = HttpRequest {
            method: "POST",
            url: format!("{}/v2/translate", self.base_url),
            headers: vec![
                ("Authorization".into(), format!("DeepL-Auth-Key {}", api_key)),
                (
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                ),
                ("Accept".into(), "application/json".into()),
            ],
            body: Some(body.into_bytes()),
            timeout_ms: 10_000,
        };

        let resp = request(&http_req, 256 * 1024, control.flag()).map_err(map_http_error)?;
        check_status(&resp)?;

        let parsed: Resp = serde_json::from_slice(&resp.body)
            .map_err(|e| TranslateError::Protocol(format!("JSON 解析失败（{}）", e)))?;
        let item = parsed
            .translations
            .into_iter()
            .next()
            .ok_or_else(|| TranslateError::Protocol("翻译结果为空".into()))?;
        let text = clamp_text(&item.text.unwrap_or_default(), 600);
        if text.is_empty() {
            return Err(TranslateError::Protocol("翻译结果为空".into()));
        }

        Ok(TranslationResult {
            source_text: req.word.to_string(),
            translated_text: text,
            phonetic_uk: None,
            phonetic_us: None,
            audio_uk_url: None,
            audio_us_url: None,
            provider: self.provider_id().to_string(),
            result_version: RESULT_VERSION.to_string(),
            created_at_unix: now_unix(),
        })
    }
}
