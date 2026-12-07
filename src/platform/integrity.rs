//! 进程完整性级别检测（用于诊断托盘图标注册失败的原因）。
//!
//! Windows 的 UIPI 不允许低完整性进程向任务栏（资源管理器，中完整性）注册图标，
//! 因此当程序被降权运行时，托盘图标会返回 ERROR_ACCESS_DENIED。

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::GetCurrentProcess;

/// 返回 (可读名称, RID)
pub fn current_level() -> (&'static str, u32) {
    unsafe {
        let mut token = HANDLE::default();
        if windows::Win32::System::Threading::OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return ("未知", 0);
        }
        let mut buffer = [0u8; 128];
        let mut returned: u32 = 0;
        let ok = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
            buffer.len() as u32,
            &mut returned,
        );
        let _ = CloseHandle(token);
        if ok.is_err() {
            return ("未知", 0);
        }

        let label = &*(buffer.as_ptr() as *const TOKEN_MANDATORY_LABEL);
        let sid = label.Label.Sid;
        if sid.is_invalid() || sid.0.is_null() {
            return ("未知", 0);
        }
        let bytes = sid.0 as *const u8;
        let count = *bytes.add(1) as usize;
        if count == 0 || count > 8 {
            return ("未知", 0);
        }
        let rid = *(bytes.add(8 + (count - 1) * 4) as *const u32);
        let name = match rid {
            0x0000 => "Untrusted",
            0x1000 => "Low",
            0x2000 => "Medium",
            0x2100 => "MediumPlus",
            0x3000 => "High",
            0x4000 => "System",
            _ => "未知",
        };
        (name, rid)
    }
}


