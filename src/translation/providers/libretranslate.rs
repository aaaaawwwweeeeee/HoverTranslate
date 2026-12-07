//! LibreTranslate 接口（自建或公共实例）。

use serde::Deserialize;
use serde_json::json;

use crate::model::{TranslationResult, RESULT_VERSION};
use crate::platform::winhttp::{request, HttpRequest};
use crate::task::TaskControl;
use crate::translation::provider::{
    clamp_text, TranslateError, TranslateRequest, TranslationProvider,
};
use crate::translation::providers::{check_status, map_http_error};

pub struct LibreTranslate {
    base_url: String,
}

impl LibreTranslate {
    pub fn new(base_url: String) -> Self {
        Self { base_url }
    }
}

#[derive(Deserialize)]
struct Resp {
    #[serde(rename = "translatedText")]
    translated_text: Option<String>,
}

fn lang_code(code: &str) -> &'static str {
    match code {
        "zh" | "zh-CN" => "zh",
        "zh-TW" => "zt",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" => "pt",
        "it" => "it",
        // 兜底：服务端支持 source=auto 自动检测
        _ => "auto",
    }
}

impl TranslationProvider for LibreTranslate {
    fn provider_id(&self) -> &'static str {
        "libretranslate"
    }

    fn translate(
        &self,
        req: &TranslateRequest<'_>,
        api_key: &str,
        control: &TaskControl,
    ) -> Result<TranslationResult, TranslateError> {
        let mut payload = json!({
            "q": req.word,
            "source": lang_code(req.source_language),
            "target": lang_code(req.target_language),
            "format": "text",
        });
        if !api_key.trim().is_empty() {
            payload["api_key"] = json!(api_key);
        }

        let http_req = HttpRequest {
            method: "POST",
            url: format!("{}/translate", self.base_url),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Accept".into(), "application/json".into()),
            ],
            body: Some(payload.to_string().into_bytes()),
            timeout_ms: 12_000,
        };

        let resp = request(&http_req, 256 * 1024, control.flag()).map_err(map_http_error)?;
        check_status(&resp)?;

        let parsed: Resp = serde_json::from_slice(&resp.body)
            .map_err(|e| TranslateError::Protocol(format!("JSON 解析失败（{}）", e)))?;
        let text = clamp_text(&parsed.translated_text.unwrap_or_default(), 600);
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
            created_at_unix: crate::util::now_unix(),
        })
    }
}
