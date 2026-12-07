//! 前台窗口与进程判断：排除自身窗口、锁屏与用户指定的应用。

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
};

use crate::util::from_wide_fixed;

pub fn foreground_window() -> HWND {
    unsafe { GetForegroundWindow() }
}

pub fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        String::new()
    } else {
        from_wide_fixed(&buf[..len])
    }
}

/// 窗口所属进程的可执行文件名（小写，不含路径）
pub fn process_name_of_window(hwnd: HWND) -> Option<String> {
    if hwnd.is_invalid() || hwnd.0.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut size)
    };
    let _ = unsafe { CloseHandle(handle) };
    if ok.is_err() {
        return None;
    }
    let full = from_wide_fixed(&buf[..size as usize]);
    let name = full
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&full)
        .to_ascii_lowercase();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// 锁屏 / 安全桌面检测
pub fn is_secure_desktop() -> bool {
    let hwnd = foreground_window();
    if hwnd.is_invalid() || hwnd.0.is_null() {
        return true;
    }
    let class = window_class(hwnd);
    matches!(class.as_str(), "LockScreenBackground" | "Winlogon")
}

/// 判断窗口是否属于本进程（用于排除自身气泡与设置窗口）
pub fn is_own_window(hwnd: HWND, own_pid: u32) -> bool {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid == own_pid && pid != 0
}
