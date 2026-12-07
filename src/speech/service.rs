//! 发音服务：在线音频优先，系统语音兜底。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use super::mci_player;
use super::sapi_fallback::SapiVoice;

pub enum SpeechOutcome {
    Played,
    /// 音频不可用，可回退系统语音
    NeedFallback(String),
    /// 已取消/过期
    Cancelled,
    Failed(String),
}

pub struct SpeechEngine {
    sapi: Option<SapiVoice>,
    sapi_failed: bool,
}

impl SpeechEngine {
    pub fn new() -> Self {
        Self {
            sapi: None,
            sapi_failed: false,
        }
    }

    fn ensure_sapi(&mut self) -> Option<&SapiVoice> {
        if self.sapi.is_none() && !self.sapi_failed {
            match SapiVoice::new() {
                Ok(v) => self.sapi = Some(v),
                Err(e) => {
                    crate::util::log_warn("speech", &e);
                    self.sapi_failed = true;
                }
            }
        }
        self.sapi.as_ref()
    }

    pub fn play_file(&self, path: &PathBuf, volume: u32, cancel: &AtomicBool) -> SpeechOutcome {
        if cancel.load(Ordering::Acquire) {
            return SpeechOutcome::Cancelled;
        }
        match mci_player::play_file(path, volume, cancel) {
            Ok(()) => {
                if cancel.load(Ordering::Acquire) {
                    SpeechOutcome::Cancelled
                } else {
                    SpeechOutcome::Played
                }
            }
            Err(e) => {
                crate::util::log_warn("speech", &format!("音频播放失败：{}", e));
                SpeechOutcome::NeedFallback(e)
            }
        }
    }

    pub fn speak_system(&mut self, text: &str, volume: u32) -> SpeechOutcome {
        match self.ensure_sapi() {
            Some(voice) => match voice.speak(text, volume) {
                Ok(()) => SpeechOutcome::Played,
                Err(e) => SpeechOutcome::Failed(e),
            },
            None => SpeechOutcome::Failed("系统语音不可用".into()),
        }
    }

    pub fn stop(&self) {
        mci_player::stop_all();
        if let Some(v) = &self.sapi {
            v.stop();
        }
    }
}

impl Drop for SpeechEngine {
    fn drop(&mut self) {
        self.stop();
    }
}
