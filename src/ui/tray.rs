//! 系统托盘图标与菜单（`Shell_NotifyIconW`）。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics,
    LoadImageW, PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, MF_CHECKED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SM_CYSMICON,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

use crate::input::global_hotkeys::{HotkeyAction, HotkeySettings};
use crate::util::{wide, write_wide_fixed};

const TRAY_ICON_ID: u32 = 1;

pub const CMD_TOGGLE_HOVER: usize = 1001;
pub const CMD_TRANSLATE_NOW: usize = 1002;
pub const CMD_OPEN_SETTINGS: usize = 1003;
pub const CMD_TOGGLE_PRIVACY: usize = 1004;
pub const CMD_CLEAR_CACHE: usize = 1005;
pub const CMD_OPEN_DATA_DIR: usize = 1006;
pub const CMD_ABOUT: usize = 1007;
pub const CMD_EXIT: usize = 1008;
pub const CMD_TRANSLATE_SELECTION: usize = 1009;
pub const CMD_TRANSLATE_SCREENSHOT: usize = 1010;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    added: bool,
    tip: String,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Self {
        // 必须传入本模块句柄，否则按资源 ID 加载会失败（图标不可见）
        let hinst = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
            .unwrap_or_default();
        let icon = unsafe {
            LoadImageW(
                windows::Win32::Foundation::HINSTANCE(hinst.0),
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            )
        }
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        if icon.is_invalid() {
            crate::util::log_warn("tray", "托盘图标资源加载失败，使用系统默认图标");
        }

        let mut tray = Self {
            hwnd,
            icon,
            added: false,
            tip: "HoverTranslate".to_string(),
        };
        tray.add("HoverTranslate 已启动，鼠标停留即可取词");
        tray
    }

    /// 托盘图标是否添加成功（部分环境会被安全软件拦截）
    pub fn is_added(&self) -> bool {
        self.added
    }

    fn data(&self, flags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: flags,
            uCallbackMessage: crate::messages::WM_APP_TRAY,
            hIcon: self.icon,
            ..Default::default()
        };
        write_wide_fixed(&mut data.szTip, &self.tip);
        data
    }

    fn add(&mut self, tip: &str) {
        self.tip = tip.to_string();
        let data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP);
        let mut ok = false;
        let mut last_err = 0u32;
        // 资源管理器刚启动或繁忙时可能失败，短暂重试
        for attempt in 0..5 {
            ok = unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool();
            if ok {
                break;
            }
            last_err = unsafe { windows::Win32::Foundation::GetLastError() }.0;
            std::thread::sleep(std::time::Duration::from_millis(200 * (attempt + 1)));
        }
        self.added = ok;
        crate::util::log_info(
            "tray",
            &format!(
                "添加托盘图标：{}（错误码 {}，hIcon={:?}）",
                if ok { "成功" } else { "失败" },
                last_err,
                self.icon.0
            ),
        );
    }

    pub fn update_tip(&mut self, tip: &str) {
        self.tip = tip.to_string();
        let data = self.data(NIF_TIP);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    /// 气泡提示（仅用户可感知的重要事件）
    pub fn notify(&mut self, title: &str, text: &str) {
        let mut data = self.data(NIF_INFO);
        write_wide_fixed(&mut data.szInfoTitle, title);
        write_wide_fixed(&mut data.szInfo, text);
        data.dwInfoFlags = NIIF_INFO;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }

    /// `manual_mode` 为真表示正处于「点选翻译」模式，此时悬停取词被挂起
    /// `selection_mode` 为真表示正处于「选中即翻译」模式，悬停取词同样被挂起
    pub fn show_menu(
        &self,
        hover_enabled: bool,
        privacy_mode: bool,
        paused: bool,
        manual_mode: bool,
        selection_mode: bool,
        hotkeys: &HotkeySettings,
    ) -> Option<usize> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;

            // 这一项是「临时暂停」开关，与暂停热键完全等价。
            // 对号表示「悬停取词当前生效」；进入点选/选区模式时悬停被挂起，所以不打勾。
            let hover_label = if paused { "恢复取词" } else { "暂停取词" };
            let mut flags = MF_STRING;
            if hover_enabled && !paused && !manual_mode && !selection_mode {
                flags |= MF_CHECKED;
            }
            let text = wide(&format!(
                "{}\t{}",
                hover_label,
                hotkeys.label(HotkeyAction::Pause)
            ));
            let _ = AppendMenuW(menu, flags, CMD_TOGGLE_HOVER, PCWSTR(text.as_ptr()));

            // 点选翻译模式下打勾，与「暂停取词」互斥，保证同一时刻只有一个对号
            let t2_flags = if manual_mode {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let t2 = wide(&format!(
                "翻译光标下的词\t{}",
                hotkeys.label(HotkeyAction::Translate)
            ));
            let _ = AppendMenuW(menu, t2_flags, CMD_TRANSLATE_NOW, PCWSTR(t2.as_ptr()));

            // 可勾选：勾上之后拖选文字即自动整段翻译（热键仍是立即翻译当前选区）
            let t2b_flags = if selection_mode {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let t2b = wide(&format!(
                "翻译选中的文本\t{}",
                hotkeys.label(HotkeyAction::Selection)
            ));
            let _ = AppendMenuW(menu, t2b_flags, CMD_TRANSLATE_SELECTION, PCWSTR(t2b.as_ptr()));

            let t2c = wide(&format!(
                "截图翻译…\t{}",
                hotkeys.label(HotkeyAction::Screenshot)
            ));
            let _ = AppendMenuW(menu, MF_STRING, CMD_TRANSLATE_SCREENSHOT, PCWSTR(t2c.as_ptr()));

            let t3 = wide(&format!(
                "打开设置…\t{}",
                hotkeys.label(HotkeyAction::Settings)
            ));
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS, PCWSTR(t3.as_ptr()));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let privacy_flags = if privacy_mode {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let t4 = wide("隐私模式（不写入缓存）");
            let _ = AppendMenuW(menu, privacy_flags, CMD_TOGGLE_PRIVACY, PCWSTR(t4.as_ptr()));

            let t5 = wide("清除缓存");
            let _ = AppendMenuW(menu, MF_STRING, CMD_CLEAR_CACHE, PCWSTR(t5.as_ptr()));

            let t6 = wide("打开数据目录");
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_DATA_DIR, PCWSTR(t6.as_ptr()));

            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

            let t7 = wide("关于 HoverTranslate");
            let _ = AppendMenuW(menu, MF_STRING, CMD_ABOUT, PCWSTR(t7.as_ptr()));

            let t8 = wide("退出");
            let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, PCWSTR(t8.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);

            // 必须先把窗口设为前台，否则菜单点击外部不会消失
            let _ = SetForegroundWindow(self.hwnd);
            // 必须带 TPM_RETURNCMD，否则返回的是成功标志而不是菜单项 ID
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                None,
            );
            let _ = PostMessageW(self.hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);

            if cmd.as_bool() {
                Some(cmd.0 as usize)
            } else {
                None
            }
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            let data = self.data(windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(0));
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
            self.added = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        // LoadImageW 加载的图标需要显式销毁，否则进程退出前一直占用句柄
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
            self.icon = HICON::default();
        }
    }
}
