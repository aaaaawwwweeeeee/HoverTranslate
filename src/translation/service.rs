//! 翻译编排：Provider 调度 + 词典增强。

use crate::model::{CaptureResult, TranslationResult};
use crate::task::TaskControl;
use crate::translation::provider::{TranslateError, TranslateRequest};

use super::providers;

pub struct TranslateOptions {
    pub provider_id: String,
    pub base_url: String,
    pub model: String,
    pub target_language: String,
    pub dictionary_enrichment: bool,
}

/// 执行一次翻译（阻塞，必须在 Network Worker 中调用）
pub fn translate_capture(
    capture: &CaptureResult,
    options: &TranslateOptions,
    api_key: Option<&str>,
    control: &TaskControl,
) -> Result<TranslationResult, TranslateError> {
    let provider = providers::create(&options.provider_id, &options.base_url, &options.model)?;

    let key = api_key.unwrap_or("");
    if providers::needs_key(&options.provider_id) && key.trim().is_empty() {
        return Err(TranslateError::Config(
            "尚未配置 API Key，请在托盘菜单中打开设置".into(),
        ));
    }

    let sentence = if capture.sentence.chars().count() > 300 {
        capture
            .sentence
            .chars()
            .take(300)
            .collect::<String>()
    } else {
        capture.sentence.clone()
    };

    let request = TranslateRequest {
        request_id: capture.request_id,
        word: &capture.word,
        sentence: &sentence,
        target_language: &options.target_language,
        source_language: &capture.source_language,
    };

    let mut result = provider.translate(&request, key, control)?;

    if options.dictionary_enrichment && capture.source_language.starts_with("en") {
        providers::dictionary::enrich(&capture.word, &mut result, control);
    }

    Ok(result)
}

/// 设置页「连接测试」使用：翻译一个固定单词
pub fn test_connection(
    options: &TranslateOptions,
    api_key: Option<&str>,
    control: &TaskControl,
) -> Result<String, TranslateError> {
    let capture = CaptureResult {
        request_id: 0,
        word: "hello".to_string(),
        sentence: String::new(),
        source_language: "en".to_string(),
        word_bounds: Default::default(),
        confidence: Some(1.0),
        source: crate::model::CaptureSource::Uia,
    };
    let result = translate_capture(&capture, options, api_key, control)?;
    Ok(result.translated_text)
}
