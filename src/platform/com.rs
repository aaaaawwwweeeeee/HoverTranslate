//! COM / WinRT 单元初始化。
//!
//! 规则：
//! - UI 线程与 SAPI 使用 STA；
//! - 取词（UIA/OCR）与网络工作线程使用 MTA；
//! - 每个线程在退出前必须反初始化，RAII 保证错误路径也释放。

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

pub struct ComGuard {
    needs_uninit: bool,
}

impl ComGuard {
    /// STA 单元（UI 线程、SAPI）
    pub fn sta() -> Result<Self, String> {
        Self::init(COINIT_APARTMENTTHREADED)
    }

    /// MTA 单元（取词、网络工作线程）
    pub fn mta() -> Result<Self, String> {
        Self::init(COINIT_MULTITHREADED)
    }

    fn init(kind: windows::Win32::System::Com::COINIT) -> Result<Self, String> {
        unsafe {
            let hr = CoInitializeEx(None, kind);
            if hr.is_ok() {
                Ok(Self { needs_uninit: true })
            } else if hr == RPC_E_CHANGED_MODE {
                // 该线程已经以另一种模式初始化，继续使用但不由我们反初始化
                Ok(Self {
                    needs_uninit: false,
                })
            } else {
                Err(format!("CoInitializeEx 失败: 0x{:08X}", hr.0 as u32))
            }
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.needs_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// WinRT 初始化（OCR 工作线程使用 MTA）
pub struct RoGuard {
    needs_uninit: bool,
}

impl RoGuard {
    pub fn mta() -> Result<Self, String> {
        unsafe {
            match RoInitialize(RO_INIT_MULTITHREADED) {
                // S_FALSE 表示该线程已初始化，引用计数仍然增加，因此同样需要反初始化
                Ok(()) => Ok(Self { needs_uninit: true }),
                Err(e) if e.code() == RPC_E_CHANGED_MODE => Ok(Self {
                    needs_uninit: false,
                }),
                Err(e) => Err(format!("RoInitialize 失败: 0x{:08X}", e.code().0 as u32)),
            }
        }
    }
}

impl Drop for RoGuard {
    fn drop(&mut self) {
        if self.needs_uninit {
            unsafe { RoUninitialize() };
        }
    }
}
