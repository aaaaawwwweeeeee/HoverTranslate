//! 设置窗口（Win32 原生控件，不依赖浏览器或第三方 UI 库）。

use std::collections::HashMap;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT, HGDIOBJ};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, SetFocus, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
    GetClientRect, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowTextW, ShowWindow, CS_HREDRAW, CS_VREDRAW, HMENU,
    SW_HIDE, SW_SHOW, WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
};

use crate::input::global_hotkeys::{Hotkey, HotkeyAction, ACTIONS};
use crate::platform::dpi::{scale, scale_for_dpi};
use crate::settings::model::{AppSettings, SOURCE_LANGUAGES, TARGET_LANGUAGES};
use crate::translation::provider::PROVIDERS;
use crate::util::{from_wide_fixed, wide};

pub const SETTINGS_CLASS: &str = "HoverTranslateSettingsWindow";

// 控件 ID
const IDC_CHK_HOVER: u16 = 101;
const IDC_EDIT_DELAY: u16 = 102;
const IDC_EDIT_CAPW: u16 = 103;
const IDC_EDIT_CAPH: u16 = 104;
const IDC_EDIT_EXCLUDE: u16 = 105;
const IDC_COMBO_PROVIDER: u16 = 201;
const IDC_EDIT_BASEURL: u16 = 202;
const IDC_EDIT_KEY: u16 = 203;
const IDC_EDIT_MODEL: u16 = 204;
const IDC_COMBO_TARGET: u16 = 205;
const IDC_COMBO_SOURCE: u16 = 210;
const IDC_EDIT_TIMEOUT: u16 = 206;
const IDC_CHK_DICT: u16 = 207;
const IDC_BTN_TEST: u16 = 208;
const IDC_LABEL_STATUS: u16 = 209;
const IDC_CHK_AUTOSPEAK: u16 = 301;
const IDC_EDIT_VOLUME: u16 = 303;
const IDC_CHK_VOICE: u16 = 304;
const IDC_CHK_PRIVACY: u16 = 401;
const IDC_CHK_CACHE: u16 = 402;
const IDC_EDIT_CACHEMB: u16 = 403;
const IDC_BTN_OPENDIR: u16 = 404;
const IDC_BTN_CLEARCACHE: u16 = 405;
const IDC_LABEL_CACHE_HINT: u16 = 406;

/// 「隐私模式」勾选框的两种文案：正常 / 因已启用缓存而被置灰
const PRIVACY_TEXT: &str = "隐私模式（不写入新缓存）";
const PRIVACY_TEXT_LOCKED: &str = "隐私模式（需先取消「启用缓存」）";
const IDC_CHK_AUTOSTART: u16 = 501;
const IDC_LABEL_HK_STATUS: u16 = 502;
/// 快捷键输入框（601 + ACTIONS 索引）
const IDC_HK_EDIT_BASE: u16 = 601;
/// 快捷键「设置…」按钮（611 + ACTIONS 索引）
const IDC_HK_BTN_BASE: u16 = 611;
const IDC_BTN_SAVE: u16 = 901;
const IDC_BTN_CANCEL: u16 = 902;
const IDC_BTN_CLEARALL: u16 = 903;
const IDC_BTN_PRIVACY: u16 = 904;

const BS_GROUPBOX: u32 = 0x0000_0007;
const BS_AUTOCHECKBOX: u32 = 0x0000_0003;
const BS_PUSHBUTTON: u32 = 0x0000_0000;
const ES_AUTOHSCROLL: u32 = 0x0000_0080;
const ES_PASSWORD: u32 = 0x0000_0020;
const ES_NUMBER: u32 = 0x0000_2000;
const ES_READONLY: u32 = 0x0000_0800;
const WS_BORDER: u32 = 0x0080_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const CBS_DROPDOWNLIST: u32 = 0x0000_0003;
const SS_LEFT: u32 = 0x0000_0000;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const CB_ADDSTRING: u32 = 0x0143;
const CB_SETCURSEL: u32 = 0x014E;
const CB_GETCURSEL: u32 = 0x0147;
const BST_CHECKED: isize = 1;
const WM_SETFONT: u32 = 0x0030;
const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_ACTIVATE: u32 = 0x0006;
const CBN_SELCHANGE: u16 = 1;
const BN_CLICKED: u16 = 0;
const WA_INACTIVE: usize = 0;

fn hk_edit_id(action: HotkeyAction) -> u16 {
    IDC_HK_EDIT_BASE + action_index(action) as u16
}

fn hk_button_id(action: HotkeyAction) -> u16 {
    IDC_HK_BTN_BASE + action_index(action) as u16
}

fn action_index(action: HotkeyAction) -> usize {
    ACTIONS.iter().position(|a| *a == action).unwrap_or(0)
}

fn action_for_hotkey_button(id: u16) -> Option<HotkeyAction> {
    if (IDC_HK_BTN_BASE..IDC_HK_BTN_BASE + ACTIONS.len() as u16).contains(&id) {
        ACTIONS.get((id - IDC_HK_BTN_BASE) as usize).copied()
    } else {
        None
    }
}

/// 修饰键本身不能作为组合键的主键
fn is_modifier_key(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn key_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(key.0 as i32) < 0 }
}

pub enum SettingsEvent {
    Save(Box<AppSettings>, String),
    Cancel,
    TestConnection(Box<AppSettings>, String),
    OpenDataDir,
    ClearCache,
    ClearAll,
    ShowPrivacy,
    None,
}

pub struct SettingsForm {
    hwnd: HWND,
    controls: HashMap<u16, HWND>,
    original: AppSettings,
    dpi: u32,
    font: HFONT,
    ocr_note: String,
    /// 正在录制组合键的快捷键项
    capturing: Option<HotkeyAction>,
}

fn get_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    from_wide_fixed(&buf[..copied.max(0) as usize])
}

fn set_text(hwnd: HWND, text: &str) {
    let w = wide(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}

fn get_u64(hwnd: HWND, default: u64) -> u64 {
    get_text(hwnd).trim().parse::<u64>().unwrap_or(default)
}

fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 == BST_CHECKED }
}

fn set_checked(hwnd: HWND, value: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            WPARAM(if value { BST_CHECKED as usize } else { 0 }),
            LPARAM(0),
        );
    }
}

impl SettingsForm {
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn create(
        parent: HWND,
        settings: &AppSettings,
        api_key: &str,
        ocr_note: &str,
    ) -> Result<Box<Self>, String> {
        unsafe {
            let class = wide(SETTINGS_CLASS);
            let title = wide("HoverTranslate 设置");

            // 先按系统 DPI 缩放客户区，避免高 DPI 下控件溢出
            let sys_dpi = {
                let d = GetDpiForSystem();
                if d == 0 {
                    96
                } else {
                    d
                }
            };
            let factor = scale_for_dpi(sys_dpi);
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: (600.0 * factor) as i32,
                bottom: (868.0 * factor) as i32,
            };
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let _ = AdjustWindowRectEx(&mut rect, style, false, windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0));

            let hwnd = CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                style,
                0,
                0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                parent,
                None,
                None,
                None,
            )
            .map_err(|e| format!("创建设置窗口失败：0x{:08X}", e.code().0 as u32))?;

            let dpi = {
                let d = GetDpiForWindow(hwnd);
                if d == 0 {
                    96
                } else {
                    d
                }
            };

            let mut form = Box::new(Self {
                hwnd,
                controls: HashMap::new(),
                original: settings.clone(),
                dpi,
                font: HFONT::default(),
                ocr_note: ocr_note.to_string(),
                capturing: None,
            });

            form.font = form.create_ui_font();
            form.build_controls(settings, api_key);
            form.center_on_screen();

            // 用 GWLP_USERDATA 之外的路径访问：由 App 持有 Box
            Ok(form)
        }
    }

    fn create_ui_font(&self) -> HFONT {
        let face = wide("Microsoft YaHei UI");
        let height = -scale(13, self.dpi).max(11);
        unsafe {
            CreateFontW(
                height,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                PCWSTR(face.as_ptr()),
            )
        }
    }

    fn s(&self, v: i32) -> i32 {
        scale(v, self.dpi)
    }

    fn add(&mut self, id: u16, class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32) -> HWND {
        let class_w = wide(class);
        let text_w = wide(text);
        let hwnd = unsafe {
            CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
                PCWSTR(class_w.as_ptr()),
                PCWSTR(text_w.as_ptr()),
                windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WS_CHILD | WS_VISIBLE | style),
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                self.hwnd,
                HMENU(id as isize as *mut core::ffi::c_void),
                None,
                None,
            )
        }
        .unwrap_or_default();

        if !hwnd.is_invalid() {
            self.controls.insert(id, hwnd);
            if !self.font.is_invalid() {
                unsafe {
                    SendMessageW(
                        hwnd,
                        WM_SETFONT,
                        WPARAM(self.font.0 as usize),
                        LPARAM(1),
                    );
                }
            }
        }
        hwnd
    }

    fn label(&mut self, text: &str, x: i32, y: i32, w: i32, h: i32) {
        // 纯标签不需要 ID，但为了统一仍分配一个不冲突的编号
        // （AtomicU16 替代 static mut：static mut 的读写本身就是 UB 风险）
        let id = {
            use std::sync::atomic::{AtomicU16, Ordering};
            static NEXT_LABEL_ID: AtomicU16 = AtomicU16::new(5000);
            NEXT_LABEL_ID.fetch_add(1, Ordering::Relaxed) + 1
        };
        self.add(id, "STATIC", text, SS_LEFT, x, y, w, h);
    }

    fn group(&mut self, text: &str, x: i32, y: i32, w: i32, h: i32) {
        let id = {
            use std::sync::atomic::{AtomicU16, Ordering};
            static NEXT_GROUP_ID: AtomicU16 = AtomicU16::new(6000);
            NEXT_GROUP_ID.fetch_add(1, Ordering::Relaxed) + 1
        };
        self.add(id, "BUTTON", text, BS_GROUPBOX, x, y, w, h);
    }

    fn build_controls(&mut self, settings: &AppSettings, api_key: &str) {
        // ---- 取词 ----
        self.group("取词", 12, 8, 566, 152);
        self.add(
            IDC_CHK_HOVER,
            "BUTTON",
            "启用悬停取词（鼠标停留即翻译）",
            BS_AUTOCHECKBOX | WS_TABSTOP,
            26,
            30,
            470,
            20,
        );
        self.label("停留时间(ms)", 26, 60, 100, 18);
        self.add(IDC_EDIT_DELAY, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 130, 57, 70, 22);
        self.label("截图区域 宽×高", 216, 60, 110, 18);
        self.add(IDC_EDIT_CAPW, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 330, 57, 60, 22);
        self.label("×", 396, 60, 14, 18);
        self.add(IDC_EDIT_CAPH, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 412, 57, 60, 22);
        self.label("排除应用（进程名，逗号分隔，支持 * 通配）", 26, 88, 340, 18);
        self.add(IDC_EDIT_EXCLUDE, "EDIT", "", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, 26, 108, 530, 22);
        self.label(&self.ocr_note.clone(), 26, 134, 530, 18);

        // ---- 快捷键 ----
        self.group("快捷键（点「改键」后按新组合，Esc 取消）", 12, 168, 566, 118);
        for (index, action) in ACTIONS.iter().enumerate() {
            let column = (index / 3) as i32;
            let row = (index % 3) as i32;
            let top = 191 + row * 26;
            let x = column * 276;
            self.label(action.title(), 26 + x, top + 3, 110, 18);
            self.add(
                hk_edit_id(*action),
                "EDIT",
                &settings.hotkeys.label(*action),
                WS_BORDER | ES_AUTOHSCROLL | ES_READONLY | WS_TABSTOP,
                140 + x,
                top,
                92,
                22,
            );
            self.add(
                hk_button_id(*action),
                "BUTTON",
                "改键",
                BS_PUSHBUTTON | WS_TABSTOP,
                236 + x,
                top - 1,
                60,
                24,
            );
        }
        self.add(
            IDC_LABEL_HK_STATUS,
            "STATIC",
            "组合键须包含 Ctrl / Alt / Win，且不能与其他项重复",
            SS_LEFT,
            26,
            266,
            530,
            18,
        );

        // ---- 翻译 ----
        self.group("翻译", 12, 294, 566, 214);
        self.label("服务", 26, 318, 60, 18);
        self.add(IDC_COMBO_PROVIDER, "COMBOBOX", "", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 100, 315, 320, 220);
        self.label("Base URL", 26, 348, 70, 18);
        self.add(IDC_EDIT_BASEURL, "EDIT", "", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, 100, 345, 456, 22);
        self.label("API Key", 26, 378, 70, 18);
        self.add(IDC_EDIT_KEY, "EDIT", "", WS_BORDER | ES_AUTOHSCROLL | ES_PASSWORD | WS_TABSTOP, 100, 375, 300, 22);
        self.label("模型", 26, 408, 70, 18);
        self.add(IDC_EDIT_MODEL, "EDIT", "", WS_BORDER | ES_AUTOHSCROLL | WS_TABSTOP, 100, 405, 180, 22);
        self.label("目标语言", 300, 408, 70, 18);
        self.add(IDC_COMBO_TARGET, "COMBOBOX", "", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 372, 405, 140, 200);
        self.label("超时(ms)", 26, 438, 70, 18);
        self.add(IDC_EDIT_TIMEOUT, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 100, 435, 90, 22);
        self.label("源语言", 210, 438, 50, 18);
        self.add(IDC_COMBO_SOURCE, "COMBOBOX", "", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 262, 435, 150, 200);
        self.add(IDC_CHK_DICT, "BUTTON", "英文单词补充音标与真人发音", BS_AUTOCHECKBOX | WS_TABSTOP, 26, 466, 300, 20);
        self.add(IDC_BTN_TEST, "BUTTON", "测试连接", BS_PUSHBUTTON | WS_TABSTOP, 26, 492, 96, 26);
        self.add(IDC_LABEL_STATUS, "STATIC", "", SS_LEFT, 132, 497, 420, 20);

        // ---- 发音 ----
        self.group("发音", 12, 516, 566, 112);
        self.add(IDC_CHK_AUTOSPEAK, "BUTTON", "取词后自动朗读（有冷却时间）", BS_AUTOCHECKBOX | WS_TABSTOP, 26, 538, 300, 20);
        // 口音不再在设置里选择：英文的美音/英音直接在译文气泡里点按钮切换
        self.label("音量", 26, 568, 40, 18);
        self.add(IDC_EDIT_VOLUME, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 70, 565, 60, 22);
        self.add(IDC_CHK_VOICE, "BUTTON", "在线发音不可用时使用 Windows 系统语音", BS_AUTOCHECKBOX | WS_TABSTOP, 26, 594, 380, 20);

        // ---- 数据与隐私 ----
        self.group("数据与隐私", 12, 636, 566, 112);
        self.add(IDC_CHK_PRIVACY, "BUTTON", PRIVACY_TEXT, BS_AUTOCHECKBOX | WS_TABSTOP, 26, 658, 258, 20);
        self.add(IDC_CHK_CACHE, "BUTTON", "启用缓存", BS_AUTOCHECKBOX | WS_TABSTOP, 290, 658, 120, 20);
        // 仅在勾选隐私模式时显示，说明「启用缓存」为何被置灰
        self.add(
            IDC_LABEL_CACHE_HINT,
            "STATIC",
            "隐私模式下不生效",
            SS_LEFT,
            418,
            660,
            150,
            18,
        );
        self.label("缓存上限(MB)", 26, 688, 90, 18);
        self.add(IDC_EDIT_CACHEMB, "EDIT", "", WS_BORDER | ES_NUMBER | WS_TABSTOP, 122, 685, 70, 22);
        self.add(IDC_BTN_OPENDIR, "BUTTON", "打开数据目录", BS_PUSHBUTTON | WS_TABSTOP, 220, 683, 110, 26);
        self.add(IDC_BTN_CLEARCACHE, "BUTTON", "清除缓存", BS_PUSHBUTTON | WS_TABSTOP, 340, 683, 100, 26);
        self.add(IDC_BTN_PRIVACY, "BUTTON", "隐私说明", BS_PUSHBUTTON | WS_TABSTOP, 460, 683, 90, 26);

        // ---- 启动 ----
        self.group("启动", 12, 756, 566, 60);
        self.add(IDC_CHK_AUTOSTART, "BUTTON", "开机自动启动（在启动文件夹创建快捷方式，不写注册表）", BS_AUTOCHECKBOX | WS_TABSTOP, 26, 778, 520, 20);

        // ---- 底部按钮 ----
        self.add(IDC_BTN_CLEARALL, "BUTTON", "清除全部数据…", BS_PUSHBUTTON | WS_TABSTOP, 12, 826, 130, 28);
        self.add(IDC_BTN_SAVE, "BUTTON", "保存", BS_PUSHBUTTON | WS_TABSTOP, 386, 826, 90, 28);
        self.add(IDC_BTN_CANCEL, "BUTTON", "取消", BS_PUSHBUTTON | WS_TABSTOP, 486, 826, 90, 28);

        // ---- 填值 ----
        set_checked(self.c(IDC_CHK_HOVER), settings.hover_enabled);
        set_text(self.c(IDC_EDIT_DELAY), &settings.hover_delay_ms.to_string());
        set_text(self.c(IDC_EDIT_CAPW), &settings.capture_width.to_string());
        set_text(self.c(IDC_EDIT_CAPH), &settings.capture_height.to_string());
        set_text(self.c(IDC_EDIT_EXCLUDE), &settings.excluded_processes.join(", "));
        for action in ACTIONS {
            set_text(self.c(hk_edit_id(action)), &settings.hotkeys.label(action));
        }

        // Provider 下拉
        let combo = self.c(IDC_COMBO_PROVIDER);
        let mut provider_index = 0usize;
        for (i, p) in PROVIDERS.iter().enumerate() {
            let text = wide(p.name);
            unsafe {
                SendMessageW(combo, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
            }
            if p.id == settings.api_provider {
                provider_index = i;
            }
        }
        unsafe {
            SendMessageW(combo, CB_SETCURSEL, WPARAM(provider_index), LPARAM(0));
        }
        set_text(self.c(IDC_EDIT_BASEURL), &settings.api_base_url);
        set_text(self.c(IDC_EDIT_KEY), api_key);
        set_text(self.c(IDC_EDIT_MODEL), &settings.api_model);

        let target = self.c(IDC_COMBO_TARGET);
        let mut target_index = 0usize;
        for (i, (id, name)) in TARGET_LANGUAGES.iter().enumerate() {
            let text = wide(name);
            unsafe {
                SendMessageW(target, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
            }
            if *id == settings.target_language {
                target_index = i;
            }
        }
        unsafe {
            SendMessageW(target, CB_SETCURSEL, WPARAM(target_index), LPARAM(0));
        }

        let source = self.c(IDC_COMBO_SOURCE);
        let mut source_index = 0usize;
        for (i, (id, name)) in SOURCE_LANGUAGES.iter().enumerate() {
            let text = wide(name);
            unsafe {
                SendMessageW(source, CB_ADDSTRING, WPARAM(0), LPARAM(text.as_ptr() as isize));
            }
            if *id == settings.source_language {
                source_index = i;
            }
        }
        unsafe {
            SendMessageW(source, CB_SETCURSEL, WPARAM(source_index), LPARAM(0));
        }

        set_text(self.c(IDC_EDIT_TIMEOUT), &settings.request_timeout_ms.to_string());
        set_checked(self.c(IDC_CHK_DICT), settings.dictionary_enrichment);

        set_checked(self.c(IDC_CHK_AUTOSPEAK), settings.auto_speak);
        set_text(self.c(IDC_EDIT_VOLUME), &settings.volume.to_string());
        set_checked(self.c(IDC_CHK_VOICE), settings.system_voice_fallback);

        set_checked(self.c(IDC_CHK_PRIVACY), settings.privacy_mode);
        set_checked(self.c(IDC_CHK_CACHE), settings.cache_enabled);
        set_text(self.c(IDC_EDIT_CACHEMB), &settings.cache_limit_mb().to_string());

        set_checked(self.c(IDC_CHK_AUTOSTART), crate::bootstrap::autostart::is_enabled());

        self.sync_privacy_cache_state();
    }

    /// 「隐私模式」与「启用缓存」互斥：
    /// - 勾选隐私模式：缓存不读也不写（见 app.rs 的 `cache_enabled && !privacy_mode`），
    ///   把「启用缓存」置灰并显示提示；
    /// - 勾选启用缓存：把「隐私模式」置灰，并在其文字上说明原因。
    fn sync_privacy_cache_state(&self) {
        let privacy_box = self.c(IDC_CHK_PRIVACY);
        let cache_box = self.c(IDC_CHK_CACHE);
        let hint = self.c(IDC_LABEL_CACHE_HINT);
        let privacy = is_checked(privacy_box);
        let cache = is_checked(cache_box);
        // 隐私模式优先：两者同时为真时（历史设置）只锁缓存
        let lock_cache = privacy;
        let lock_privacy = !privacy && cache;

        unsafe {
            let _ = EnableWindow(cache_box, !lock_cache);
            let _ = EnableWindow(privacy_box, !lock_privacy);
            if !hint.is_invalid() {
                let _ = ShowWindow(hint, if lock_cache { SW_SHOW } else { SW_HIDE });
            }
        }
        set_text(
            privacy_box,
            if lock_privacy {
                PRIVACY_TEXT_LOCKED
            } else {
                PRIVACY_TEXT
            },
        );
    }

    fn c(&self, id: u16) -> HWND {
        self.controls.get(&id).copied().unwrap_or_default()
    }

    fn center_on_screen(&self) {
        unsafe {
            let mut rect = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rect);
            let width = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            );
            let height = windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            );
            let mut wr = RECT::default();
            let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(self.hwnd, &mut wr);
            let w = wr.right - wr.left;
            let h = wr.bottom - wr.top;
            let x = (width - w) / 2;
            let y = (height - h) / 2;
            let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
            );
            let _ = rect;
        }
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            // 从托盘菜单唤起时，窗口若不开到前台就会藏在当前程序后面，
            // 看起来像"点了设置没反应"。点击菜单时本进程刚收到输入，
            // 此时抢前台是合法的（不触发前台锁定）。
            let _ = BringWindowToTop(self.hwnd);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn set_status(&self, text: &str) {
        set_text(self.c(IDC_LABEL_STATUS), text);
    }

    fn set_hotkey_status(&self, text: &str) {
        set_text(self.c(IDC_LABEL_HK_STATUS), text);
    }

    fn reset_hotkey_buttons(&self, active: Option<HotkeyAction>) {
        for action in ACTIONS {
            let label = if Some(action) == active {
                "按键…"
            } else {
                "改键"
            };
            set_text(self.c(hk_button_id(action)), label);
        }
    }

    /// 进入组合键录制状态：焦点交给窗口本身，随后收到的键盘消息由 wndproc 捕获
    fn begin_hotkey_capture(&mut self, action: HotkeyAction) {
        self.capturing = Some(action);
        self.reset_hotkey_buttons(Some(action));
        self.set_hotkey_status(&format!(
            "正在录制「{}」：请按下包含 Ctrl/Alt/Win 的组合键（Esc 取消）",
            action.title()
        ));
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
        }
    }

    pub fn cancel_hotkey_capture(&mut self) {
        if self.capturing.take().is_some() {
            self.reset_hotkey_buttons(None);
            self.set_hotkey_status("已取消；可重新点击「改键」");
        }
    }

    pub fn is_capturing_hotkey(&self) -> bool {
        self.capturing.is_some()
    }

    fn hotkey_in_use(&self, hotkey: Hotkey, exclude: HotkeyAction) -> Option<HotkeyAction> {
        ACTIONS.into_iter().find(|action| {
            *action != exclude
                && Hotkey::parse(&get_text(self.c(hk_edit_id(*action)))).is_some_and(|h| h == hotkey)
        })
    }

    /// 处理录制期间的按键；返回 true 表示该按键已被消费
    pub fn handle_hotkey_key(&mut self, vk: u32) -> bool {
        let Some(action) = self.capturing else {
            return false;
        };
        let vk = vk & 0xFFFF;
        if vk == VK_ESCAPE.0 as u32 {
            self.cancel_hotkey_capture();
            return true;
        }
        if is_modifier_key(vk) {
            // 只按下修饰键时继续等待用户按主键
            return true;
        }
        let ctrl = key_down(VK_CONTROL);
        let alt = key_down(VK_MENU);
        let shift = key_down(VK_SHIFT);
        let win = key_down(VK_LWIN) || key_down(VK_RWIN);
        let Some(hotkey) = Hotkey::from_capture(ctrl, alt, shift, win, vk) else {
            self.set_hotkey_status("组合无效：必须包含 Ctrl / Alt / Win 之一，且主键需为字母、数字、F1-F24 或方向键等");
            return true;
        };
        if let Some(other) = self.hotkey_in_use(hotkey, action) {
            self.set_hotkey_status(&format!(
                "该组合已被「{}」占用，请换一个",
                other.title()
            ));
            return true;
        }
        let label = hotkey.label().unwrap_or_default();
        set_text(self.c(hk_edit_id(action)), &label);
        self.capturing = None;
        self.reset_hotkey_buttons(None);
        self.set_hotkey_status(&format!(
            "「{}」已改为 {}，点击「保存」后生效",
            action.title(),
            label
        ));
        true
    }

    /// 读取控件值，生成设置对象与 API Key
    pub fn collect(&self) -> (AppSettings, String) {
        let mut settings = self.original.clone();
        settings.hover_enabled = is_checked(self.c(IDC_CHK_HOVER));
        settings.hover_delay_ms = get_u64(self.c(IDC_EDIT_DELAY), settings.hover_delay_ms);
        settings.capture_width = get_u64(self.c(IDC_EDIT_CAPW), settings.capture_width as u64) as u32;
        settings.capture_height = get_u64(self.c(IDC_EDIT_CAPH), settings.capture_height as u64) as u32;
        settings.excluded_processes = get_text(self.c(IDC_EDIT_EXCLUDE))
            .split([',', '，', ';', '；'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for action in ACTIONS {
            let text = get_text(self.c(hk_edit_id(action)));
            settings.hotkeys.set_field(action, text.trim().to_string());
        }

        let provider_index = unsafe {
            SendMessageW(self.c(IDC_COMBO_PROVIDER), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0
        };
        if provider_index >= 0 {
            if let Some(p) = PROVIDERS.get(provider_index as usize) {
                settings.api_provider = p.id.to_string();
            }
        }
        settings.api_base_url = get_text(self.c(IDC_EDIT_BASEURL)).trim().to_string();
        settings.api_model = get_text(self.c(IDC_EDIT_MODEL)).trim().to_string();

        let target_index = unsafe {
            SendMessageW(self.c(IDC_COMBO_TARGET), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0
        };
        if target_index >= 0 {
            if let Some((id, _)) = TARGET_LANGUAGES.get(target_index as usize) {
                settings.target_language = id.to_string();
            }
        }
        let source_index = unsafe {
            SendMessageW(self.c(IDC_COMBO_SOURCE), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0
        };
        if source_index >= 0 {
            if let Some((id, _)) = SOURCE_LANGUAGES.get(source_index as usize) {
                settings.source_language = id.to_string();
            }
        }
        settings.request_timeout_ms = get_u64(self.c(IDC_EDIT_TIMEOUT), settings.request_timeout_ms);
        settings.dictionary_enrichment = is_checked(self.c(IDC_CHK_DICT));

        settings.auto_speak = is_checked(self.c(IDC_CHK_AUTOSPEAK));
        settings.volume = get_u64(self.c(IDC_EDIT_VOLUME), settings.volume as u64) as u32;
        settings.system_voice_fallback = is_checked(self.c(IDC_CHK_VOICE));

        settings.privacy_mode = is_checked(self.c(IDC_CHK_PRIVACY));
        settings.cache_enabled = is_checked(self.c(IDC_CHK_CACHE));
        let mb = get_u64(self.c(IDC_EDIT_CACHEMB), settings.cache_limit_mb()).clamp(2, 2048);
        settings.cache_limit_bytes = mb * 1024 * 1024;
        settings.autostart = is_checked(self.c(IDC_CHK_AUTOSTART));

        settings.sanitize();
        // trim 后再保存：避免首尾空格进入 DPAPI 文件和 Authorization 头
        let key = get_text(self.c(IDC_EDIT_KEY)).trim().to_string();
        (settings, key)
    }

    pub fn handle_command(&mut self, id: u16, code: u16) -> SettingsEvent {
        match (id, code) {
            (IDC_BTN_SAVE, BN_CLICKED) => {
                let (settings, key) = self.collect();
                SettingsEvent::Save(Box::new(settings), key)
            }
            (IDC_BTN_CANCEL, BN_CLICKED) => SettingsEvent::Cancel,
            (IDC_BTN_TEST, BN_CLICKED) => {
                let (settings, key) = self.collect();
                SettingsEvent::TestConnection(Box::new(settings), key)
            }
            (IDC_BTN_OPENDIR, BN_CLICKED) => SettingsEvent::OpenDataDir,
            (IDC_BTN_CLEARCACHE, BN_CLICKED) => SettingsEvent::ClearCache,
            (IDC_BTN_CLEARALL, BN_CLICKED) => SettingsEvent::ClearAll,
            (IDC_BTN_PRIVACY, BN_CLICKED) => SettingsEvent::ShowPrivacy,
            (IDC_CHK_PRIVACY, BN_CLICKED) | (IDC_CHK_CACHE, BN_CLICKED) => {
                self.sync_privacy_cache_state();
                SettingsEvent::None
            }
            (IDC_COMBO_PROVIDER, CBN_SELCHANGE) => {
                let index = unsafe {
                    SendMessageW(self.c(IDC_COMBO_PROVIDER), CB_GETCURSEL, WPARAM(0), LPARAM(0)).0
                };
                if index >= 0 {
                    if let Some(p) = PROVIDERS.get(index as usize) {
                        let current = get_text(self.c(IDC_EDIT_BASEURL));
                        let is_default_of_other = PROVIDERS
                            .iter()
                            .any(|x| !x.default_base_url.is_empty() && x.default_base_url == current);
                        if current.trim().is_empty() || is_default_of_other {
                            set_text(self.c(IDC_EDIT_BASEURL), p.default_base_url);
                        }
                        if p.id == "openai" && get_text(self.c(IDC_EDIT_MODEL)).trim().is_empty() {
                            set_text(self.c(IDC_EDIT_MODEL), "gpt-4o-mini");
                        }
                    }
                }
                SettingsEvent::None
            }
            (id, BN_CLICKED) if action_for_hotkey_button(id).is_some() => {
                let action = action_for_hotkey_button(id).unwrap();
                self.begin_hotkey_capture(action);
                SettingsEvent::None
            }
            _ => SettingsEvent::None,
        }
    }

    pub fn destroy(self: Box<Self>) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
        }
    }
}

pub fn register_class() -> bool {
    unsafe {
        let class = wide(SETTINGS_CLASS);
        let cursor = LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_ARROW)
            .unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hCursor: cursor,
            // COLOR_BTNFACE + 1 让对话框背景与系统一致，静态控件不再出现白块
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(
                (windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as isize as *mut core::ffi::c_void,
            ),
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // 录制组合键时截获按键，避免触发控件的默认行为
            let consumed = crate::app::with_app(|app| match app.settings_form_mut() {
                Some(form) if form.hwnd() == hwnd && form.is_capturing_hotkey() => {
                    form.handle_hotkey_key(wparam.0 as u32)
                }
                _ => false,
            })
            .unwrap_or(false);
            if consumed {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == WA_INACTIVE {
                crate::app::with_app(|app| {
                    if let Some(form) = app.settings_form_mut() {
                        if form.hwnd() == hwnd {
                            form.cancel_hotkey_capture();
                        }
                    }
                });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        windows::Win32::UI::WindowsAndMessaging::WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u16;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u16;
            crate::app::with_app(|app| {
                if let Some(form) = app.settings_form_mut() {
                    if form.hwnd() == hwnd {
                        let event = form.handle_command(id, code);
                        app.on_settings_event(event);
                    }
                }
            });
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_CLOSE => {
            crate::app::with_app(|app| app.on_settings_event(SettingsEvent::Cancel));
            LRESULT(0)
        }
        crate::messages::WM_APP_TEST_RESULT => {
            let Some(text) = (unsafe { crate::app::take_payload::<String>(lparam) }) else {
                return LRESULT(0);
            };
            crate::app::with_app(|app| {
                if let Some(form) = app.settings_form_mut() {
                    form.set_status(&text);
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
