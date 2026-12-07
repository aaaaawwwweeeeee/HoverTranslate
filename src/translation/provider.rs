//! Provider 抽象与错误分类。
//!
//! 错误类型刻意不携带 API Key、请求头或完整响应体，便于日志脱敏。

use crate::model::TranslationResult;
use crate::task::TaskControl;

pub struct TranslateRequest<'a> {
    pub request_id: u64,
    pub word: &'a str,
    pub sentence: &'a str,
    pub target_language: &'a str,
    pub source_language: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslateError {
    /// 配置缺失或不合法（未填 Key、未填 Base URL 等）
    Config(String),
    /// 认证失败（401/403）
    Auth,
    /// 限流（429）
    RateLimited,
    /// 限流，但带自定义说明
    RateLimited2(String),
    /// 超时
    Timeout,
    /// 已取消
    Cancelled,
    /// 网络不可用
    Network(String),
    /// 响应过大
    TooLarge,
    /// 协议/解析失败
    Protocol(String),
    /// 服务端错误（5xx）
    Server(u16),
}

impl TranslateError {
    pub fn user_message(&self) -> String {
        match self {
            TranslateError::Config(m) => m.clone(),
            TranslateError::Auth => "翻译服务认证失败，请检查 API Key".into(),
            TranslateError::RateLimited => "翻译服务请求过于频繁，请稍后再试".into(),
            TranslateError::RateLimited2(m) => m.clone(),
            TranslateError::Timeout => "翻译请求超时，请检查网络".into(),
            TranslateError::Cancelled => "已取消".into(),
            TranslateError::Network(m) => format!("网络错误：{}", m),
            TranslateError::TooLarge => "翻译服务返回内容过大".into(),
            TranslateError::Protocol(m) => format!("翻译服务返回格式异常：{}", m),
            TranslateError::Server(code) => format!("翻译服务暂时不可用（HTTP {}）", code),
        }
    }
}

impl std::fmt::Display for TranslateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message())
    }
}

pub trait TranslationProvider: Send + Sync {
    fn provider_id(&self) -> &'static str;

    fn translate(
        &self,
        request: &TranslateRequest<'_>,
        api_key: &str,
        control: &TaskControl,
    ) -> Result<TranslationResult, TranslateError>;
}

pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub needs_key: bool,
    pub needs_base_url: bool,
    pub default_base_url: &'static str,
    pub note: &'static str,
}

pub const PROVIDERS: &[ProviderInfo] = &[
    ProviderInfo {
        id: "mymemory",
        name: "MyMemory（免费，无需 Key）",
        needs_key: false,
        needs_base_url: false,
        default_base_url: "",
        note: "公共免费接口，有每日额度限制，适合试用",
    },
    ProviderInfo {
        id: "deepl",
        name: "DeepL（需 Key）",
        needs_key: true,
        needs_base_url: true,
        default_base_url: "https://api-free.deepl.com",
        note: "翻译质量高，无音标；免费版地址为 api-free.deepl.com",
    },
    ProviderInfo {
        id: "openai",
        name: "OpenAI 兼容接口（需 Key）",
        needs_key: true,
        needs_base_url: true,
        default_base_url: "https://api.openai.com/v1",
        note: "兼容 /chat/completions 的服务，可返回音标",
    },
    ProviderInfo {
        id: "libretranslate",
        name: "LibreTranslate（自建或公共）",
        needs_key: false,
        needs_base_url: true,
        default_base_url: "https://libretranslate.com",
        note: "开源翻译服务，公共实例通常需要 Key",
    },
];

pub fn provider_info(id: &str) -> &'static ProviderInfo {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .unwrap_or(&PROVIDERS[0])
}

pub fn language_display_name(code: &str) -> &'static str {
    match code {
        "zh-CN" => "简体中文",
        "zh-TW" => "繁体中文",
        "zh" => "中文",
        "en" => "英语",
        "ja" => "日语",
        "ko" => "韩语",
        "fr" => "法语",
        "de" => "德语",
        "es" => "西班牙语",
        "ru" => "俄语",
        "pt" => "葡萄牙语",
        "it" => "意大利语",
        _ => "中文",
    }
}

/// 截断 API 返回的文本，避免超长内容进入缓存与界面
pub fn clamp_text(text: &str, max: usize) -> String {
    let cleaned = text.trim().replace('\u{feff}', "");
    let mut out: String = cleaned.chars().take(max).collect();
    if cleaned.chars().count() > max {
        out.push('…');
    }
    out
}

/// 从可能包含 Markdown 代码块的文本中提取第一个 JSON 对象
pub fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(&text[start..=end])
}
