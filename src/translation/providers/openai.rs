//! OpenAI 兼容接口（`/chat/completions`），可同时返回音标。

use serde::Deserialize;
use serde_json::json;

use crate::model::{TranslationResult, RESULT_VERSION};
use crate::platform::winhttp::{request, HttpRequest};
use crate::task::TaskControl;
use crate::translation::provider::{
    clamp_text, extract_json_object, language_display_name, TranslateError, TranslateRequest,
    TranslationProvider,
};
use crate::translation::providers::{check_status, map_http_error};

pub struct OpenAiCompatible {
    base_url: String,
    model: String,
}

impl OpenAiCompatible {
    pub fn new(base_url: String, model: String) -> Self {
        Self { base_url, model }
    }
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
}

#[derive(Deserialize)]
struct Payload {
    translation: Option<String>,
    #[serde(alias = "phonetic_uk", alias = "phoneticUK", alias = "uk")]
    phonetic_uk: Option<String>,
    #[serde(alias = "phonetic_us", alias = "phoneticUS", alias = "us")]
    phonetic_us: Option<String>,
}

fn clean_phonetic(value: Option<String>) -> Option<String> {
    let raw = value?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return None;
    }
    let mut text = trimmed.to_string();
    if !text.starts_with('/') && !text.starts_with('[') {
        text = format!("/{}/", text.trim_matches('/'));
    }
    Some(clamp_text(&text, 60))
}

impl TranslationProvider for OpenAiCompatible {
    fn provider_id(&self) -> &'static str {
        "openai"
    }

    fn translate(
        &self,
        req: &TranslateRequest<'_>,
        api_key: &str,
        control: &TaskControl,
    ) -> Result<TranslationResult, TranslateError> {
        if api_key.trim().is_empty() {
            return Err(TranslateError::Config("请先在设置中填写 API Key".into()));
        }

        let target = language_display_name(req.target_language);
        // 单词/短语走词典式提示；整段选区走完整翻译提示，避免译文被压成 40 字以内
        let is_short_entry = req.word.chars().count() <= 40;
        let is_en_source = req.source_language.starts_with("en");
        let system = if is_en_source && is_short_entry {
            format!(
                "你是一名严谨的英汉词典。把用户给出的英文单词或短语翻译成{}，\
                 只输出 JSON，不要任何解释或代码块。格式：\
                 {{\"translation\":\"简明中文释义（不超过40字，多个义项用分号分隔）\",\
                 \"phonetic_uk\":\"英式音标或 null\",\"phonetic_us\":\"美式音标或 null\"}}。\
                 音标使用国际音标并带斜杠，例如 /ˈhɛloʊ/；若不是单个英文单词则填 null。",
                target
            )
        } else {
            // 非英文源语言（源语言由取词层本地识别）或整段文本：
            // 音标与词典式释义只对英文有意义，其余语言返回完整译文
            format!(
                "你是一名严谨的翻译。用户给出的文本语言是{}（若判断有误请按实际语言处理），\
                 把内容完整翻译成{}，保留原文的语气与格式，\
                 只输出 JSON，不要任何解释或代码块。格式：\
                 {{\"translation\":\"完整译文\",\"phonetic_uk\":null,\"phonetic_us\":null}}。",
                language_display_name(req.source_language),
                target
            )
        };
        let user = if req.sentence.is_empty() || req.sentence == req.word {
            req.word.to_string()
        } else {
            format!("单词：{}\n所在句子：{}", req.word, req.sentence)
        };

        let body = json!({
            "model": self.model,
            "temperature": 0.2,
            // 整段文本（选区 / 截图翻译）需要更长的输出预算
            "max_tokens": if is_short_entry { 300 } else { 900 },
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ]
        });

        let http_req = HttpRequest {
            method: "POST",
            url: format!("{}/chat/completions", self.base_url),
            headers: vec![
                ("Authorization".into(), format!("Bearer {}", api_key)),
                ("Content-Type".into(), "application/json".into()),
                ("Accept".into(), "application/json".into()),
            ],
            body: Some(body.to_string().into_bytes()),
            timeout_ms: 15_000,
        };

        let resp = request(&http_req, 512 * 1024, control.flag()).map_err(map_http_error)?;
        check_status(&resp)?;

        let chat: ChatResponse = serde_json::from_slice(&resp.body)
            .map_err(|e| TranslateError::Protocol(format!("JSON 解析失败（{}）", e)))?;
        let content = chat
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .unwrap_or_default();
        if content.trim().is_empty() {
            return Err(TranslateError::Protocol("模型返回空内容".into()));
        }

        // 优先按 JSON 解析；失败时退化为纯文本翻译
        let (translated, uk, us) = match extract_json_object(&content)
            .and_then(|raw| serde_json::from_str::<Payload>(raw).ok())
        {
            Some(payload) => (
                clamp_text(
                    &payload.translation.unwrap_or_default(),
                    if is_short_entry { 600 } else { 1600 },
                ),
                clean_phonetic(payload.phonetic_uk),
                clean_phonetic(payload.phonetic_us),
            ),
            None => (
                clamp_text(&content, if is_short_entry { 600 } else { 1600 }),
                None,
                None,
            ),
        };

        if translated.is_empty() {
            return Err(TranslateError::Protocol("翻译结果为空".into()));
        }

        Ok(TranslationResult {
            source_text: req.word.to_string(),
            translated_text: translated,
            phonetic_uk: uk,
            phonetic_us: us,
            audio_uk_url: None,
            audio_us_url: None,
            provider: self.provider_id().to_string(),
            result_version: RESULT_VERSION.to_string(),
            created_at_unix: crate::util::now_unix(),
        })
    }
}
