//! 开机启动：在用户启动文件夹创建/删除快捷方式，不写注册表 Run 键。

use std::path::PathBuf;

use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
};
use windows::Win32::UI::Shell::{IShellLinkW, SHGetKnownFolderPath, FOLDERID_Startup};

use crate::util::{from_wide_ptr, wide, wide_path};

pub const LINK_NAME: &str = "HoverTranslate.lnk";

fn startup_folder() -> Result<PathBuf, String> {
    unsafe {
        let path: PWSTR = SHGetKnownFolderPath(&FOLDERID_Startup, Default::default(), None)
            .map_err(|e| format!("无法获取启动文件夹：0x{:08X}", e.code().0 as u32))?;
        let text = from_wide_ptr(path.0, 32_768);
        CoTaskMemFree(Some(path.0 as *const core::ffi::c_void));
        if text.is_empty() {
            return Err("启动文件夹路径为空".into());
        }
        Ok(PathBuf::from(text))
    }
}

pub fn link_path() -> Result<PathBuf, String> {
    Ok(startup_folder()?.join(LINK_NAME))
}

pub fn is_enabled() -> bool {
    link_path().map(|p| p.exists()).unwrap_or(false)
}

/// 创建或删除启动快捷方式
pub fn set_enabled(enable: bool) -> Result<(), String> {
    let link = link_path()?;
    if !enable {
        if link.exists() {
            std::fs::remove_file(&link).map_err(|e| format!("删除启动快捷方式失败：{}", e))?;
        }
        return Ok(());
    }

    let exe = super::portable_paths::exe_path().ok_or_else(|| "无法获取程序路径".to_string())?;
    let work_dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_default();

    unsafe {
        let link_obj: IShellLinkW = CoCreateInstance(
            &windows::Win32::UI::Shell::ShellLink,
            None,
            CLSCTX_INPROC_SERVER,
        )
        .map_err(|e| format!("创建快捷方式对象失败：0x{:08X}", e.code().0 as u32))?;

        let exe_w = wide_path(&exe);
        link_obj
            .SetPath(PCWSTR(exe_w.as_ptr()))
            .map_err(|e| format!("设置快捷方式目标失败：0x{:08X}", e.code().0 as u32))?;

        let dir_w = wide_path(&work_dir);
        let _ = link_obj.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()));

        let desc = wide("HoverTranslate 悬停翻译工具");
        let _ = link_obj.SetDescription(PCWSTR(desc.as_ptr()));

        let persist: IPersistFile = link_obj
            .cast()
            .map_err(|e| format!("快捷方式接口转换失败：0x{:08X}", e.code().0 as u32))?;
        let link_w = wide_path(&link);
        persist
            .Save(PCWSTR(link_w.as_ptr()), BOOL(1))
            .map_err(|e| format!("保存快捷方式失败：0x{:08X}", e.code().0 as u32))?;
    }

    Ok(())
}
