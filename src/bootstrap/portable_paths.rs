//! 便携数据目录解析。
//!
//! 默认使用 EXE 同级的 `Data` 目录，保证整个文件夹可整体移动与删除。
//! 目录不可写时明确提示用户，而不是静默写到别处。

use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO};

use crate::util::{from_wide_fixed, wide};

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub exe: PathBuf,
    pub data: PathBuf,
    pub settings: PathBuf,
    pub key_file: PathBuf,
    pub translation_cache: PathBuf,
    pub audio_dir: PathBuf,
    pub logs_dir: PathBuf,
}

pub fn exe_path() -> Option<PathBuf> {
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buf = vec![0u16; 1024];
    loop {
        let len = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        if len == 0 {
            return None;
        }
        if len < buf.len() {
            let path = from_wide_fixed(&buf[..len]);
            return Some(PathBuf::from(path));
        }
        // 缓冲区不足，扩大后重试
        let new_len = buf.len() * 2;
        if new_len > 32768 {
            return None;
        }
        buf = vec![0u16; new_len];
    }
}

fn dir_is_writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".ht_write_test");
    match std::fs::write(&probe, b"1") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn local_appdata_fallback() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("HoverTranslate").join("Data");
        }
    }
    std::env::temp_dir().join("HoverTranslate").join("Data")
}

fn ask_use_fallback(attempted: &Path) -> bool {
    let text = format!(
        "程序目录不可写：\n{}\n\n是否改用当前用户的本地应用数据目录？\n（选择“否”将退出程序，建议把 EXE 放到可写文件夹后重新运行）",
        attempted.display()
    );
    let msg = wide(&text);
    let title = wide("HoverTranslate");
    let result = unsafe {
        MessageBoxW(
            None,
            PCWSTR(msg.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_YESNO | MB_ICONWARNING,
        )
    };
    result == IDYES
}

/// 解析并创建数据目录
pub fn resolve() -> Result<AppPaths, String> {
    let exe = exe_path().ok_or_else(|| "无法获取程序路径".to_string())?;
    let exe_dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| "无法获取程序目录".to_string())?;

    let mut data = if let Ok(custom) = std::env::var("HT_DATA_DIR") {
        if custom.trim().is_empty() {
            exe_dir.join("Data")
        } else {
            PathBuf::from(custom)
        }
    } else {
        exe_dir.join("Data")
    };

    if !dir_is_writable(&data) {
        if ask_use_fallback(&data) {
            data = local_appdata_fallback();
            if !dir_is_writable(&data) {
                return Err(format!("数据目录不可写：{}", data.display()));
            }
        } else {
            return Err("用户取消：程序目录不可写".into());
        }
    }

    let audio_dir = data.join("audio");
    let logs_dir = data.join("logs");
    let _ = std::fs::create_dir_all(&audio_dir);
    let _ = std::fs::create_dir_all(&logs_dir);

    Ok(AppPaths {
        settings: data.join("settings.json"),
        key_file: data.join("api-key.dat"),
        translation_cache: data.join("translation-cache.json"),
        audio_dir,
        logs_dir,
        data,
        exe,
    })
}
