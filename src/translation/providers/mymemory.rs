//! MyMemory 公共免费接口（无需 Key），用于开箱即用的试用体验。

use serde::Deserialize;

use crate::model::{TranslationResult, RESULT_VERSION};
use crate::platform::winhttp::{request, HttpRequest};
use crate::task::TaskControl;
use crate::translation::provider::{
    clamp_text, TranslateError, TranslateRequest, TranslationProvider,
};
use crate::translation::providers::{check_status, map_http_error, parse_json};
use crate::util::{now_unix, url_encode};

pub struct MyMemory;

#[derive(Deserialize)]
struct Resp {
    #[serde(rename = "responseData")]
    response_data: Option<Data>,
    #[serde(rename = "responseStatus")]
    response_status: Option<serde_json::Value>,
    #[serde(rename = "responseDetails")]
    response_details: Option<String>,
    #[serde(rename = "quotaFinished")]
    quota_finished: Option<bool>,
}

#[derive(Deserialize)]
struct Data {
    #[serde(rename = "translatedText")]
    translated_text: Option<String>,
}

/// MyMemory 的 langpair 语言码。源语言由取词层本地检测，永远是具体语言码；
/// 旧设置里可能残留 "auto"，兜底为英语（与历史行为一致）。
fn lang_code(code: &str) -> &'static str {
    match code {
        "zh" | "zh-CN" => "zh-CN",
        "zh-TW" => "zh-TW",
        "ja" => "ja",
        "ko" => "ko",
        "fr" => "fr",
        "de" => "de",
        "es" => "es",
        "ru" => "ru",
        "pt" => "pt",
        "it" => "it",
        "en" => "en",
        // 兜底：旧设置残留的 "auto" 与未知值按英语处理
        _ => "en",
    }
}

impl TranslationProvider for MyMemory {
    fn provider_id(&self) -> &'static str {
        "mymemory"
    }

    fn translate(
        &self,
        req: &TranslateRequest<'_>,
        _api_key: &str,
        control: &TaskControl,
    ) -> Result<TranslationResult, TranslateError> {
        let url = format!(
            "https://api.mymemory.translated.net/get?q={}&langpair={}|{}",
            url_encode(req.word),
            lang_code(req.source_language),
            lang_code(req.target_language)
        );

        let http_req = HttpRequest {
            method: "GET",
            url,
            headers: vec![("Accept".into(), "application/json".into())],
            body: None,
            timeout_ms: 10_000,
        };
        let resp = request(&http_req, 256 * 1024, control.flag()).map_err(map_http_error)?;
        check_status(&resp)?;

        let value = parse_json(&resp)?;
        let parsed: Resp = serde_json::from_value(value)
            .map_err(|e| TranslateError::Protocol(format!("字段缺失（{}）", e)))?;

        if parsed.quota_finished.unwrap_or(false) {
            return Err(TranslateError::RateLimited);
        }
        if let Some(status) = parsed.response_status {
            let code = status
                .as_u64()
                .or_else(|| status.as_str().and_then(|s| s.parse::<u64>().ok()))
                .unwrap_or(200);
            if code != 200 {
                let detail = parsed
                    .response_details
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                // 免费额度用尽 / 请求过快时，服务端会在 responseDetails 里给出原因
                if code == 403 || code == 429 || detail.to_ascii_lowercase().contains("quota") {
                    let hint = if detail.is_empty() {
                        "免费接口额度已用完或请求过快，请在设置中改用 DeepL / OpenAI 兼容接口".to_string()
                    } else {
                        format!("{}（可在设置中更换翻译服务）", detail)
                    };
                    return Err(TranslateError::RateLimited2(hint));
                }
                return Err(TranslateError::Protocol(format!(
                    "服务返回状态 {}{}",
                    code,
                    if detail.is_empty() {
                        String::new()
                    } else {
                        format!("：{}", detail)
                    }
                )));
            }
        }

        let text = parsed
            .response_data
            .and_then(|d| d.translated_text)
            .unwrap_or_default();
        let text = clamp_text(&text, 600);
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
