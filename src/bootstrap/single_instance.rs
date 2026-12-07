//! 单实例：命名互斥体 + 唤醒已有实例。
//!
//! 不写注册表、不使用共享内存，互斥体在进程退出时由系统回收。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

use crate::messages::WM_APP_ALREADY_RUNNING;
use crate::platform::raii::OwnedHandle;
use crate::util::wide;

pub const MUTEX_NAME: &str = "Local\\HoverTranslate.SingleInstance.v1";
pub const MAIN_WINDOW_CLASS: &str = "HoverTranslateMainWindow";

pub enum InstanceState {
    First(OwnedHandle),
    AlreadyRunning,
}

/// 是否已有实例在运行（主窗口已存在或互斥体已存在）
pub fn is_running() -> bool {
    let class = wide(MAIN_WINDOW_CLASS);
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) } {
        if !hwnd.is_invalid() && !hwnd.0.is_null() {
            return true;
        }
    }
    false
}

pub fn acquire() -> InstanceState {
    let name = wide(MUTEX_NAME);
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.unwrap_or_default();
    let err = unsafe { GetLastError() };
    match OwnedHandle::new(handle) {
        Some(h) => {
            if err == ERROR_ALREADY_EXISTS {
                InstanceState::AlreadyRunning
            } else {
                InstanceState::First(h)
            }
        }
        None => InstanceState::AlreadyRunning,
    }
}

/// 通知已有实例显示托盘提示
pub fn notify_existing_instance() {
    let class = wide(MAIN_WINDOW_CLASS);
    if let Ok(hwnd) = unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) } {
        if !hwnd.is_invalid() && !hwnd.0.is_null() {
            let _ = unsafe { PostMessageW(hwnd, WM_APP_ALREADY_RUNNING, WPARAM(0), LPARAM(0)) };
        }
    }
}
