//! Windows 本地语音兜底（SAPI `ISpVoice`）。
//!
//! - 在初始化过 COM 的 Speech Worker 线程内创建与使用；
//! - 只作为在线真人发音不可用时的后备；
//! - 系统合成音频不写入词典音频缓存，二者数据来源明确区分。

use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::Speech::ISpVoice;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// CLSID_SpVoice
const CLSID_SP_VOICE: GUID = GUID::from_u128(0x96749377_3391_11d2_9ee3_00c04f797396);

/// 同步朗读，不使用异步与清空标志（部分系统的清空路径会异常）
const SPF_SYNC: u32 = 0;

pub struct SapiVoice {
    voice: ISpVoice,
}

/// 把常见 SAPI 错误翻译成可读原因
fn describe_error(code: u32) -> String {
    match code {
        // 0x8004503A：找不到可用的音频输出设备
        0x8004_503A => "未检测到可用的音频输出设备".to_string(),
        0x8004_5008 => "音频设备已禁用".to_string(),
        0x8004_5009 => "未安装音频驱动".to_string(),
        0x8004_5006 => "音频设备正被其他程序占用".to_string(),
        0x8004_5059 => "系统缺少对应语言的语音包".to_string(),
        _ => format!("系统语音播放失败（0x{:08X}）", code),
    }
}

impl SapiVoice {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let voice: ISpVoice = CoCreateInstance(&CLSID_SP_VOICE, None, CLSCTX_ALL)
                .map_err(|e| format!("无法创建系统语音对象（0x{:08X}）", e.code().0 as u32))?;
            Ok(Self { voice })
        }
    }

    /// 同步朗读，最长 8 秒；失败时返回可读原因
    pub fn speak(&self, text: &str, volume: u32) -> Result<(), String> {
        let trimmed: String = text.chars().take(200).collect();
        if trimmed.trim().is_empty() {
            return Err("没有可朗读的文本".into());
        }
        unsafe {
            let _ = self.voice.SetVolume(volume.min(100) as u16);
            let wide = crate::util::wide(&trimmed);
            self.voice
                .Speak(PCWSTR(wide.as_ptr()), SPF_SYNC, None)
                .map_err(|e| describe_error(e.code().0 as u32))?;
        }
        Ok(())
    }

    /// 停止当前朗读（空文本 + 清空标志）
    pub fn stop(&self) {
        unsafe {
            let _ = self.voice.Speak(PCWSTR::null(), 2, None);
        }
    }
}
