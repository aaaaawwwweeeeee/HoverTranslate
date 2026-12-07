//! 通用工具：宽字符转换、时间、哈希、URL 编码、轻量日志。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::{Digest, Sha256};
use windows::core::PCWSTR;
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};

/// UTF-8 -> 以 NUL 结尾的 UTF-16 缓冲
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// OsStr -> 以 NUL 结尾的 UTF-16 缓冲
pub fn wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    wide_os(p.as_os_str())
}

/// 从 NUL 结尾的指针构造 String（长度上限保护）
///
/// 安全前提：`ptr` 要么为空，要么指向有效的 NUL 结尾 UTF-16 字符串。
pub unsafe fn from_wide_ptr(ptr: *const u16, max_len: usize) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < max_len && *ptr.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(ptr, len);
    String::from_utf16_lossy(slice)
}

/// 从定长 UTF-16 数组读取（自动在首个 NUL 处截断）
pub fn from_wide_fixed(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// 把 String 写入定长 UTF-16 数组（保留结尾 NUL）
pub fn write_wide_fixed(dst: &mut [u16], src: &str) {
    let mut encoded: Vec<u16> = src.encode_utf16().collect();
    let max = dst.len().saturating_sub(1);
    encoded.truncate(max);
    dst[..encoded.len()].copy_from_slice(&encoded);
    for slot in dst[encoded.len()..].iter_mut() {
        *slot = 0;
    }
}

/// 当前 Unix 时间戳（秒）
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 单调递增毫秒（系统启动以来）
pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

pub fn local_time_string() -> String {
    let st = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push_str(&format!("{:02x}", byte));
    }
    out
}

/// application/x-www-form-urlencoded 编码
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{:02X}", other)),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 轻量日志：固定大小上限，绝不写入 Key、请求头或识别到的屏幕文本
// ---------------------------------------------------------------------------

const LOG_MAX_BYTES: u64 = 512 * 1024;

struct Logger {
    dir: PathBuf,
}

static LOGGER: Mutex<Option<Logger>> = Mutex::new(None);

pub fn init_log(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut guard) = LOGGER.lock() {
        *guard = Some(Logger { dir });
    }
}

pub fn log(level: &str, module: &str, message: &str) {
    let guard = match LOGGER.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let logger = match guard.as_ref() {
        Some(l) => l,
        None => return,
    };
    let path = logger.dir.join("app.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > LOG_MAX_BYTES {
            let _ = std::fs::rename(&path, logger.dir.join("app.log.1"));
        }
    }
    let line = format!("{} [{}] {}: {}\r\n", local_time_string(), level, module, message);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn log_info(module: &str, message: &str) {
    log("INFO", module, message);
}

pub fn log_warn(module: &str, message: &str) {
    log("WARN", module, message);
}

pub fn log_error(module: &str, message: &str) {
    log("ERROR", module, message);
}

/// 原子写入：先写同目录临时文件，再替换目标文件
pub fn write_file_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // 目标可能被占用，退回 MoveFileEx 覆盖语义
            let from = wide_path(&tmp);
            let to = wide_path(path);
            unsafe {
                if windows::Win32::Storage::FileSystem::MoveFileExW(
                    PCWSTR(from.as_ptr()),
                    PCWSTR(to.as_ptr()),
                    windows::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING,
                )
                .is_ok()
                {
                    Ok(())
                } else {
                    let _ = std::fs::remove_file(&tmp);
                    Err(std::io::Error::last_os_error())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_url_encode() {
        assert_eq!(url_encode("a b&c"), "a+b%26c");
        assert_eq!(url_encode("don't"), "don%27t");
    }

    #[test]
    fn test_sha256_stable() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn test_wide_fixed_roundtrip() {
        let mut buf = [0u16; 8];
        write_wide_fixed(&mut buf, "abcdefghijk");
        assert_eq!(from_wide_fixed(&buf), "abcdefg");
    }
}
