//! 设置数据模型与校验。
//!
//! API Key 不属于 `AppSettings`，它单独经 DPAPI 加密保存在 `api-key.dat`。

use serde::{Deserialize, Serialize};

use crate::input::global_hotkeys::HotkeySettings;

pub const TARGET_LANGUAGES: &[(&str, &str)] = &[
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁体中文"),
    ("en", "英语"),
    ("ja", "日语"),
    ("ko", "韩语"),
    ("fr", "法语"),
    ("de", "德语"),
    ("es", "西班牙语"),
    ("ru", "俄语"),
    ("pt", "葡萄牙语"),
    ("it", "意大利语"),
];

/// 源语言："auto" 表示取词后本地自动识别（见 lang_detect），
/// 其余为强制指定的语言（OCR 引擎与翻译都直接使用该值）
pub const SOURCE_LANGUAGES: &[(&str, &str)] = &[
    ("auto", "自动识别"),
    ("en", "英语"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁体中文"),
    ("ja", "日语"),
    ("ko", "韩语"),
    ("fr", "法语"),
    ("de", "德语"),
    ("es", "西班牙语"),
    ("ru", "俄语"),
    ("pt", "葡萄牙语"),
    ("it", "意大利语"),
];

// 口音已不在设置界面提供（译文气泡里直接选美音/英音）。
// `preferred_accent` 字段保留为"自动朗读"的默认口音（uk/us，sanitize 会纠正非法值），
// 旧设置文件里的该字段继续有效，不会报未知字段。

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    // 取词
    pub hover_enabled: bool,
    pub hover_delay_ms: u64,
    pub mouse_polling_ms: u64,
    pub capture_width: u32,
    pub capture_height: u32,
    pub max_word_len: u32,
    pub source_language: String,
    pub excluded_processes: Vec<String>,

    // 翻译
    pub api_provider: String,
    pub api_base_url: String,
    pub api_model: String,
    pub target_language: String,
    pub request_timeout_ms: u64,
    pub dictionary_enrichment: bool,

    // 发音
    pub auto_speak: bool,
    pub preferred_accent: String,
    pub volume: u32,
    pub system_voice_fallback: bool,

    // 数据与隐私
    pub privacy_mode: bool,
    pub cache_enabled: bool,
    pub cache_limit_bytes: u64,

    // 启动
    pub autostart: bool,

    // 界面
    pub popup_max_width: u32,
    /// 托盘不可用时的说明是否已展示过（只提示一次）
    pub tray_notice_shown: bool,

    // 快捷键（全部可自定义）
    pub hotkeys: HotkeySettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hover_enabled: true,
            hover_delay_ms: 250,
            mouse_polling_ms: 80,
            capture_width: 400,
            capture_height: 220,
            max_word_len: 48,
            source_language: "auto".into(),
            excluded_processes: Vec::new(),
            api_provider: "mymemory".into(),
            api_base_url: String::new(),
            api_model: String::new(),
            target_language: "zh-CN".into(),
            request_timeout_ms: 10_000,
            dictionary_enrichment: true,
            auto_speak: false,
            preferred_accent: "us".into(),
            volume: 80,
            system_voice_fallback: true,
            privacy_mode: false,
            cache_enabled: true,
            cache_limit_bytes: 100 * 1024 * 1024,
            autostart: false,
            popup_max_width: 420,
            tray_notice_shown: false,
            hotkeys: HotkeySettings::default(),
        }
    }
}

impl AppSettings {
    /// 纠正越界与非法取值，保证运行期不会出现荒谬参数
    pub fn sanitize(&mut self) {
        self.hover_delay_ms = self.hover_delay_ms.clamp(80, 3000);
        self.mouse_polling_ms = self.mouse_polling_ms.clamp(40, 500);
        self.capture_width = self.capture_width.clamp(160, 1200);
        self.capture_height = self.capture_height.clamp(80, 800);
        self.max_word_len = self.max_word_len.clamp(8, 120);
        self.request_timeout_ms = self.request_timeout_ms.clamp(3000, 60_000);
        self.cache_limit_bytes = self.cache_limit_bytes.clamp(2 * 1024 * 1024, 2048 * 1024 * 1024);
        self.volume = self.volume.min(100);
        self.popup_max_width = self.popup_max_width.clamp(240, 720);

        // 快捷键：非法值退回默认，重复组合自动改用备用组合
        self.hotkeys.sanitize();

        if self.preferred_accent != "uk" && self.preferred_accent != "us" {
            self.preferred_accent = "us".into();
        }
        if !TARGET_LANGUAGES.iter().any(|(id, _)| *id == self.target_language) {
            self.target_language = "zh-CN".into();
        }
        if !SOURCE_LANGUAGES.iter().any(|(id, _)| *id == self.source_language) {
            self.source_language = "auto".into();
        }
        if self.api_provider.trim().is_empty() {
            self.api_provider = "mymemory".into();
        }

        // 排除名单：小写、去空白、去重、去空项
        let mut list: Vec<String> = Vec::new();
        for item in self.excluded_processes.iter() {
            let name = item.trim().to_ascii_lowercase();
            if name.is_empty() || name.len() > 120 {
                continue;
            }
            // 裸 "*" 会使命名匹配变成"排除所有进程"，视为无效输入丢弃
            if name == "*" {
                continue;
            }
            if !list.contains(&name) {
                list.push(name);
            }
        }
        list.truncate(64);
        self.excluded_processes = list;

        if self.api_base_url.len() > 512 {
            self.api_base_url.truncate(512);
        }
        if self.api_model.len() > 128 {
            self.api_model.truncate(128);
        }
    }

    pub fn is_excluded_process(&self, exe_name: &str) -> bool {
        let name = exe_name.to_ascii_lowercase();
        self.excluded_processes.iter().any(|e| {
            if let Some(prefix) = e.strip_suffix('*') {
                // "bank*" 前缀通配；裸 "*"（空前缀）已在 sanitize 丢弃，这里兜底不匹配
                !prefix.is_empty()
                    && (name.starts_with(prefix) || name.starts_with(&format!("{}.exe", prefix)))
            } else {
                // 容错：输入 "notepad"（不带扩展名）也能匹配进程名 "notepad.exe"
                name == *e || name == format!("{}.exe", e)
            }
        })
    }

    pub fn cache_limit_mb(&self) -> u64 {
        self.cache_limit_bytes / (1024 * 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_sane() {
        let mut s = AppSettings::default();
        s.sanitize();
        assert_eq!(s.hover_delay_ms, 250);
        assert_eq!(s.preferred_accent, "us");
        assert_eq!(s.source_language, "auto");
        assert_eq!(s.target_language, "zh-CN");
    }

    #[test]
    fn unknown_source_language_falls_back() {
        let mut s = AppSettings {
            source_language: "xx".into(),
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.source_language, "auto");
    }

    #[test]
    fn clamps_extremes() {
        let mut s = AppSettings {
            hover_delay_ms: 999_999,
            capture_width: 5,
            volume: 500,
            preferred_accent: "xx".into(),
            target_language: "klingon".into(),
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.hover_delay_ms, 3000);
        assert_eq!(s.capture_width, 160);
        assert_eq!(s.volume, 100);
        assert_eq!(s.preferred_accent, "us");
        assert_eq!(s.target_language, "zh-CN");
    }

    #[test]
    fn excluded_matching() {
        let mut s = AppSettings::default();
        s.excluded_processes = vec!["keepass.exe".into(), "bank*".into()];
        assert!(s.is_excluded_process("KeePass.exe"));
        assert!(s.is_excluded_process("bankclient.exe"));
        assert!(!s.is_excluded_process("chrome.exe"));
    }

    #[test]
    fn excluded_matching_without_extension() {
        let mut s = AppSettings::default();
        s.excluded_processes = vec!["notepad".into(), "keepass.exe".into(), "bank*".into()];
        // 不带 .exe 的条目也能匹配真实进程名
        assert!(s.is_excluded_process("notepad.exe"));
        assert!(s.is_excluded_process("notepad"));
        assert!(s.is_excluded_process("bankclient.exe"));
        // 非精确匹配不受影响
        assert!(!s.is_excluded_process("subnotepad.exe"));
        assert!(!s.is_excluded_process("chrome.exe"));
    }

    #[test]
    fn sanitize_drops_bare_wildcard() {
        let mut s = AppSettings::default();
        s.excluded_processes = vec!["*".into(), "keepass.exe".into()];
        s.sanitize();
        assert_eq!(s.excluded_processes, vec!["keepass.exe".to_string()]);
        // 兜底：即使绕过 sanitize，裸 * 也不应排除一切进程
        s.excluded_processes = vec!["*".into()];
        assert!(!s.is_excluded_process("anything.exe"));
    }
}
