//! 本地音频播放。
//!
//! 首版使用系统 MCI（`winmm.dll`）播放缓存的 MP3/WAV：
//! - 不引入任何第三方音频库；
//! - 支持播放状态查询与中途停止；
//! - 播放器只存在于 Speech Worker 线程。
//!
//! 设计文档 §14.4 允许首版先用 MCI 验证播放链路，正式版可替换为
//! Media Foundation；播放接口已按「文件路径 + 取消标记」抽象，替换时不影响上层。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::Media::Multimedia::{mciGetErrorStringW, mciSendStringW};

const ALIAS: &str = "htaudio";

fn mci_error_text(code: u32) -> String {
    let mut buf = [0u16; 256];
    let ok = unsafe { mciGetErrorStringW(code, &mut buf) };
    if ok.as_bool() {
        crate::util::from_wide_fixed(&buf)
    } else {
        format!("MCI 错误码 {}", code)
    }
}

fn send(command: &str) -> Result<(), String> {
    let wide = crate::util::wide(command);
    let code = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), None, HWND::default()) };
    if code == 0 {
        Ok(())
    } else {
        Err(mci_error_text(code))
    }
}

fn query(command: &str) -> String {
    let wide = crate::util::wide(command);
    let mut buf = [0u16; 128];
    let code = unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), Some(&mut buf), HWND::default()) };
    if code != 0 {
        return String::new();
    }
    crate::util::from_wide_fixed(&buf)
}

fn close() {
    let _ = send(&format!("close {}", ALIAS));
}

/// 同步播放一个本地音频文件，期间可被 `cancel` 中止
pub fn play_file(path: &Path, volume: u32, cancel: &AtomicBool) -> Result<(), String> {
    if !path.is_file() {
        return Err("音频文件不存在".into());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3")
        .to_ascii_lowercase();
    let device_type = match ext.as_str() {
        "wav" => "waveaudio",
        "m4a" | "mp4" => "mpegvideo",
        _ => "mpegvideo",
    };

    // 避免上一次残留实例占用别名
    close();

    let path_text = path.display().to_string();
    if path_text.contains('"') {
        return Err("音频路径包含非法字符".into());
    }
    send(&format!(
        "open \"{}\" type {} alias {}",
        path_text, device_type, ALIAS
    ))?;

    let vol = (volume.min(100) * 10) as u32;
    let _ = send(&format!("setaudio {} volume to {}", ALIAS, vol));

    if let Err(e) = send(&format!("play {}", ALIAS)) {
        close();
        return Err(e);
    }

    // 轮询播放状态，最长 15 秒，避免异常文件无限占用线程
    let mut waited_ms = 0u32;
    loop {
        if cancel.load(Ordering::Acquire) {
            let _ = send(&format!("stop {}", ALIAS));
            close();
            return Ok(());
        }
        let mode = query(&format!("status {} mode", ALIAS));
        if mode.is_empty() || mode == "stopped" || mode == "not ready" {
            break;
        }
        if waited_ms >= 15_000 {
            let _ = send(&format!("stop {}", ALIAS));
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
        waited_ms += 40;
    }

    close();
    Ok(())
}

/// 程序退出前停止播放
pub fn stop_all() {
    let _ = send(&format!("stop {}", ALIAS));
    close();
}
