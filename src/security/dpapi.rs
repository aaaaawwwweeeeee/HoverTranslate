//! DPAPI 密钥保护。
//!
//! - 使用当前 Windows 用户维度的 DPAPI 加密 API Key；
//! - 加密时禁止系统弹出额外 UI；
//! - 文件带版本号与长度校验，损坏文件不会导致异常分配；
//! - 解密结果用 `Zeroizing` 包裹，离开作用域即清零。

use zeroize::Zeroizing;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

const MAGIC: &[u8; 4] = b"HTK1";
const MAX_KEY_BYTES: usize = 8192;

fn blob_from(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

pub fn encrypt(plain: &[u8]) -> Result<Vec<u8>, String> {
    if plain.is_empty() {
        return Err("内容为空".into());
    }
    if plain.len() > MAX_KEY_BYTES {
        return Err("内容过长".into());
    }
    let mut input = blob_from(plain);
    let mut output = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &mut input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
        .map_err(|e| format!("DPAPI 加密失败（0x{:08X}）", e.code().0 as u32))?;
    }

    let cipher = unsafe {
        if output.pbData.is_null() || output.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        }
    };
    unsafe {
        if !output.pbData.is_null() {
            LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        }
    }

    if cipher.is_empty() {
        return Err("DPAPI 加密返回空结果".into());
    }

    let mut file = Vec::with_capacity(8 + cipher.len());
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&(cipher.len() as u32).to_le_bytes());
    file.extend_from_slice(&cipher);
    Ok(file)
}

pub fn decrypt(file: &[u8]) -> Result<Zeroizing<String>, String> {
    if file.len() < 8 {
        return Err("密钥文件格式错误".into());
    }
    if &file[..4] != MAGIC {
        return Err("密钥文件版本不匹配".into());
    }
    let len = u32::from_le_bytes([file[4], file[5], file[6], file[7]]) as usize;
    if len == 0 || len > MAX_KEY_BYTES * 2 || file.len() < 8 + len {
        return Err("密钥文件长度异常".into());
    }
    let cipher = &file[8..8 + len];

    let mut input = blob_from(cipher);
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&mut input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
            .map_err(|e| format!("DPAPI 解密失败（0x{:08X}）", e.code().0 as u32))?;
    }

    let plain = unsafe {
        if output.pbData.is_null() || output.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        }
    };
    unsafe {
        if !output.pbData.is_null() {
            LocalFree(HLOCAL(output.pbData as *mut core::ffi::c_void));
        }
    }

    let text = String::from_utf8(plain).map_err(|_| "密钥内容不是合法 UTF-8".to_string())?;
    Ok(Zeroizing::new(text))
}

/// 保存加密后的 Key 到文件（原子替换）
pub fn save_key_file(path: &std::path::Path, plain: &str) -> Result<(), String> {
    let encrypted = encrypt(plain.as_bytes())?;
    crate::util::write_file_atomic(path, &encrypted).map_err(|e| format!("写入密钥文件失败：{}", e))
}

/// 读取并解密 Key 文件；文件不存在时返回 Ok(None)
pub fn load_key_file(path: &std::path::Path) -> Result<Option<Zeroizing<String>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            if bytes.is_empty() {
                return Ok(None);
            }
            decrypt(&bytes).map(Some)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读取密钥文件失败：{}", e)),
    }
}
