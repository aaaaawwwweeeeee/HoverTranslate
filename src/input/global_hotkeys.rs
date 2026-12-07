//! 全局快捷键（`RegisterHotKey`）与用户自定义组合键。
//!
//! 只监听明确组合键，不记录任何普通键盘输入。
//! 组合键以形如 `Ctrl+Alt+D` 的字符串持久化在设置文件里，启动/保存后重新注册。

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

use crate::messages::{
    HOTKEY_PAUSE, HOTKEY_QUIT, HOTKEY_SCREENSHOT, HOTKEY_SELECTION, HOTKEY_SETTINGS, HOTKEY_TRANSLATE,
};

pub const DEFAULT_TRANSLATE: &str = "Ctrl+Alt+D";
pub const DEFAULT_SELECTION: &str = "Ctrl+Alt+E";
pub const DEFAULT_SCREENSHOT: &str = "Ctrl+Alt+X";
pub const DEFAULT_PAUSE: &str = "Ctrl+Alt+P";
pub const DEFAULT_SETTINGS: &str = "Ctrl+Alt+S";
pub const DEFAULT_QUIT: &str = "Ctrl+Alt+Q";

/// 六个可自定义的全局动作
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    Translate,
    Selection,
    Screenshot,
    Pause,
    Settings,
    Quit,
}

pub const ACTIONS: [HotkeyAction; 6] = [
    HotkeyAction::Translate,
    HotkeyAction::Selection,
    HotkeyAction::Screenshot,
    HotkeyAction::Pause,
    HotkeyAction::Settings,
    HotkeyAction::Quit,
];

impl HotkeyAction {
    /// 设置页与冲突提示里使用的中文名称
    pub fn title(self) -> &'static str {
        match self {
            HotkeyAction::Translate => "翻译光标下的词",
            HotkeyAction::Selection => "翻译选中的文本",
            HotkeyAction::Screenshot => "截图翻译",
            HotkeyAction::Pause => "暂停/恢复取词",
            HotkeyAction::Settings => "打开设置",
            HotkeyAction::Quit => "退出程序",
        }
    }

    pub fn message_id(self) -> i32 {
        match self {
            HotkeyAction::Translate => HOTKEY_TRANSLATE,
            HotkeyAction::Selection => HOTKEY_SELECTION,
            HotkeyAction::Screenshot => HOTKEY_SCREENSHOT,
            HotkeyAction::Pause => HOTKEY_PAUSE,
            HotkeyAction::Settings => HOTKEY_SETTINGS,
            HotkeyAction::Quit => HOTKEY_QUIT,
        }
    }
}

/// 一个全局组合键。`vk` 为 Windows 虚拟键码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

impl Hotkey {
    /// 解析 `Ctrl+Alt+D` 形式的文本；末尾一项是按键，其余是修饰键
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let mut hotkey = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        for modifier in &parts[..parts.len() - 1] {
            match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "meta" | "super" => hotkey.win = true,
                _ => return None,
            }
        }
        hotkey.vk = vk_from_name(parts[parts.len() - 1])?;
        Some(hotkey)
    }

    /// 由键盘捕获结果构造；仅接受可命名的按键，且必须含 Ctrl/Alt/Win 之一。
    pub fn from_capture(ctrl: bool, alt: bool, shift: bool, win: bool, vk: u32) -> Option<Self> {
        if !(ctrl || alt || win) {
            return None;
        }
        key_name(vk)?;
        Some(Self {
            ctrl,
            alt,
            shift,
            win,
            vk,
        })
    }

    /// 规范化的显示文本（解析失败返回 None）
    pub fn label(&self) -> Option<String> {
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(key_name(self.vk)?.to_string());
        Some(parts.join("+"))
    }

    /// 至少含 Ctrl/Alt/Win 之一才适合注册为全局热键（避免吞掉普通输入）
    pub fn is_global(&self) -> bool {
        self.ctrl || self.alt || self.win
    }

    pub fn mods(&self) -> HOT_KEY_MODIFIERS {
        let mut mods = MOD_NOREPEAT;
        if self.ctrl {
            mods |= MOD_CONTROL;
        }
        if self.alt {
            mods |= MOD_ALT;
        }
        if self.shift {
            mods |= MOD_SHIFT;
        }
        if self.win {
            mods |= MOD_WIN;
        }
        mods
    }
}

fn vk_from_name(name: &str) -> Option<u32> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.is_empty() {
        return None;
    }
    let chars: Vec<char> = upper.chars().collect();
    if chars.len() == 1 {
        let ch = chars[0];
        if ch.is_ascii_alphanumeric() {
            return Some(ch as u32);
        }
        return None;
    }
    if let Some(rest) = upper.strip_prefix('F') {
        if rest.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(number) = rest.parse::<u32>() {
                if (1..=24).contains(&number) {
                    return Some(0x70 + number - 1); // VK_F1 = 0x70
                }
            }
        }
        return None;
    }
    let vk = match upper.as_str() {
        "SPACE" => 0x20,
        "TAB" => 0x09,
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "BACKSPACE" => 0x08,
        "DELETE" | "DEL" => 0x2E,
        "INSERT" | "INS" => 0x2D,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "UP" => 0x26,
        "DOWN" => 0x28,
        "LEFT" => 0x25,
        "RIGHT" => 0x27,
        _ => return None,
    };
    Some(vk)
}

fn key_name(vk: u32) -> Option<&'static str> {
    const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    const LETTERS: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
        "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    const FUNCTION_KEYS: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
        "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    match vk {
        0x30..=0x39 => Some(DIGITS[(vk - 0x30) as usize]),
        0x41..=0x5A => Some(LETTERS[(vk - 0x41) as usize]),
        0x70..=0x87 => Some(FUNCTION_KEYS[(vk - 0x70) as usize]),
        0x20 => Some("Space"),
        0x09 => Some("Tab"),
        0x0D => Some("Enter"),
        0x1B => Some("Esc"),
        0x08 => Some("Backspace"),
        0x2E => Some("Delete"),
        0x2D => Some("Insert"),
        0x24 => Some("Home"),
        0x23 => Some("End"),
        0x21 => Some("PageUp"),
        0x22 => Some("PageDown"),
        0x26 => Some("Up"),
        0x28 => Some("Down"),
        0x25 => Some("Left"),
        0x27 => Some("Right"),
        _ => None,
    }
}

/// 持久化的六个组合键（设置文件中保存为规范文本）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HotkeySettings {
    pub translate: String,
    pub selection: String,
    pub screenshot: String,
    pub pause: String,
    pub settings: String,
    pub quit: String,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self {
            translate: DEFAULT_TRANSLATE.into(),
            selection: DEFAULT_SELECTION.into(),
            screenshot: DEFAULT_SCREENSHOT.into(),
            pause: DEFAULT_PAUSE.into(),
            settings: DEFAULT_SETTINGS.into(),
            quit: DEFAULT_QUIT.into(),
        }
    }
}

impl HotkeySettings {
    pub fn field(&self, action: HotkeyAction) -> &str {
        match action {
            HotkeyAction::Translate => &self.translate,
            HotkeyAction::Selection => &self.selection,
            HotkeyAction::Screenshot => &self.screenshot,
            HotkeyAction::Pause => &self.pause,
            HotkeyAction::Settings => &self.settings,
            HotkeyAction::Quit => &self.quit,
        }
    }

    pub fn set_field(&mut self, action: HotkeyAction, value: String) {
        match action {
            HotkeyAction::Translate => self.translate = value,
            HotkeyAction::Selection => self.selection = value,
            HotkeyAction::Screenshot => self.screenshot = value,
            HotkeyAction::Pause => self.pause = value,
            HotkeyAction::Settings => self.settings = value,
            HotkeyAction::Quit => self.quit = value,
        }
    }

    pub fn default_field(action: HotkeyAction) -> &'static str {
        match action {
            HotkeyAction::Translate => DEFAULT_TRANSLATE,
            HotkeyAction::Selection => DEFAULT_SELECTION,
            HotkeyAction::Screenshot => DEFAULT_SCREENSHOT,
            HotkeyAction::Pause => DEFAULT_PAUSE,
            HotkeyAction::Settings => DEFAULT_SETTINGS,
            HotkeyAction::Quit => DEFAULT_QUIT,
        }
    }

    pub fn hotkey(&self, action: HotkeyAction) -> Option<Hotkey> {
        Hotkey::parse(self.field(action))
    }

    /// 当前设置的显示文本；已损坏时退回默认值
    pub fn label(&self, action: HotkeyAction) -> String {
        self.hotkey(action)
            .and_then(|h| h.label())
            .unwrap_or_else(|| Self::default_field(action).to_string())
    }

    /// 校验 + 规范化 + 去重。
    /// 非法或冲突的项优先退回该项默认值，默认值也被占用时使用备用组合。
    pub fn sanitize(&mut self) {
        const FALLBACKS: [&str; 21] = [
            "Ctrl+Shift+F1",
            "Ctrl+Shift+F2",
            "Ctrl+Shift+F3",
            "Ctrl+Shift+F4",
            "Ctrl+Shift+F5",
            "Ctrl+Shift+F6",
            "Ctrl+Shift+F7",
            "Ctrl+Shift+F8",
            "Ctrl+Shift+F9",
            "Ctrl+Shift+F10",
            "Ctrl+Shift+F11",
            "Ctrl+Shift+F12",
            "Ctrl+Alt+1",
            "Ctrl+Alt+2",
            "Ctrl+Alt+3",
            "Ctrl+Alt+4",
            "Ctrl+Alt+5",
            "Ctrl+Alt+6",
            "Ctrl+Alt+7",
            "Ctrl+Alt+8",
            "Ctrl+Alt+9",
        ];

        let mut used: Vec<Hotkey> = Vec::with_capacity(6);
        let mut labels: [String; 6] = std::array::from_fn(|_| String::new());
        for (index, action) in ACTIONS.iter().enumerate() {
            let default = Self::default_field(*action);
            let parsed = self
                .hotkey(*action)
                .filter(|hotkey| hotkey.is_global())
                .or_else(|| Hotkey::parse(default));
            let Some(mut hotkey) = parsed else {
                continue;
            };
            if used.contains(&hotkey) {
                if let Some(fallback) = Hotkey::parse(default) {
                    hotkey = fallback;
                }
                if used.contains(&hotkey) {
                    if let Some(free) = FALLBACKS
                        .iter()
                        .filter_map(|text| Hotkey::parse(text))
                        .find(|candidate| !used.contains(candidate))
                    {
                        hotkey = free;
                    }
                }
            }
            used.push(hotkey);
            labels[index] = hotkey.label().unwrap_or_else(|| default.to_string());
        }
        for (index, action) in ACTIONS.iter().enumerate() {
            self.set_field(*action, labels[index].clone());
        }
    }
}

/// 注册全部热键；返回注册失败的项（组合已被其他程序占用等情况）
pub fn register_all(hwnd: HWND, settings: &HotkeySettings) -> Vec<(HotkeyAction, String)> {
    unregister_all(hwnd);
    let mut failed = Vec::new();
    for action in ACTIONS {
        let Some(hotkey) = settings.hotkey(action) else {
            continue;
        };
        let registered = unsafe {
            RegisterHotKey(
                hwnd,
                action.message_id(),
                hotkey.mods(),
                hotkey.vk,
            )
        };
        if registered.is_err() {
            failed.push((action, hotkey.label().unwrap_or_default()));
        }
    }
    failed
}

pub fn unregister_all(hwnd: HWND) {
    unsafe {
        for action in ACTIONS {
            let _ = UnregisterHotKey(hwnd, action.message_id());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        let hotkey = Hotkey::parse("ctrl+alt+d").unwrap();
        assert!(hotkey.ctrl && hotkey.alt && !hotkey.shift && !hotkey.win);
        assert_eq!(hotkey.vk, 'D' as u32);
        assert_eq!(hotkey.label().unwrap(), "Ctrl+Alt+D");

        assert_eq!(
            Hotkey::parse("Shift+Ctrl+F12").unwrap().label().unwrap(),
            "Ctrl+Shift+F12"
        );
        assert_eq!(Hotkey::parse("PageDown").unwrap().vk, 0x22);
        assert!(Hotkey::parse("Ctrl+Alt+").is_none());
        assert!(Hotkey::parse("Ctrl+Alt+中").is_none());
    }

    #[test]
    fn capture_requires_modifier_and_known_key() {
        assert!(Hotkey::from_capture(true, false, false, false, 'K' as u32).is_some());
        assert!(Hotkey::from_capture(false, true, true, false, 0x70).is_some());
        assert!(Hotkey::from_capture(false, false, false, false, 'K' as u32).is_none());
        assert!(Hotkey::from_capture(true, false, false, false, 0xE8).is_none());
    }

    #[test]
    fn sanitize_repairs_invalid_and_duplicates() {
        let mut settings = HotkeySettings {
            translate: "Ctrl+Alt+S".into(),
            selection: "bad".into(),
            screenshot: "Ctrl+Alt+S".into(),
            ..Default::default()
        };
        settings.sanitize();
        assert_eq!(settings.translate, "Ctrl+Alt+S");
        assert_eq!(settings.selection, DEFAULT_SELECTION);
        assert_ne!(settings.screenshot, settings.translate);
        assert!(Hotkey::parse(&settings.screenshot).is_some());

        let parsed: Vec<Hotkey> = ACTIONS
            .iter()
            .filter_map(|a| settings.hotkey(*a))
            .collect();
        let mut unique = parsed.clone();
        unique.sort_by_key(|h| (h.vk, h.ctrl, h.alt, h.shift, h.win));
        unique.dedup();
        assert_eq!(unique.len(), parsed.len());
    }
}
