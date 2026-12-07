//! 应用内部窗口消息与定时器编号。

pub const WM_APP_BASE: u32 = 0x8000;

/// 托盘图标回调
pub const WM_APP_TRAY: u32 = WM_APP_BASE + 1;
/// 取词完成（LPARAM = Box<CaptureOutcome>）
pub const WM_APP_CAPTURE_DONE: u32 = WM_APP_BASE + 2;
/// 翻译完成（LPARAM = Box<TranslateOutcome>）
pub const WM_APP_TRANSLATE_DONE: u32 = WM_APP_BASE + 3;
/// 音频下载完成（LPARAM = Box<AudioOutcome>）
pub const WM_APP_AUDIO_DONE: u32 = WM_APP_BASE + 4;
/// 设置页连接测试结果（LPARAM = Box<String>）
pub const WM_APP_TEST_RESULT: u32 = WM_APP_BASE + 5;
/// 已有实例正在运行
pub const WM_APP_ALREADY_RUNNING: u32 = WM_APP_BASE + 6;
/// 语音播放完成（LPARAM = Box<SpeechOutcome>）
pub const WM_APP_SPEECH_DONE: u32 = WM_APP_BASE + 7;

/// 鼠标停留轮询定时器
pub const TIMER_HOVER_POLL: usize = 1;

pub const HOTKEY_TRANSLATE: i32 = 1;
pub const HOTKEY_PAUSE: i32 = 2;
pub const HOTKEY_SETTINGS: i32 = 3;
pub const HOTKEY_QUIT: i32 = 4;
pub const HOTKEY_SELECTION: i32 = 5;
/// 截图翻译（拖选屏幕区域后 OCR）
pub const HOTKEY_SCREENSHOT: i32 = 6;
