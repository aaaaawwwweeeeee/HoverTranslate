//! 应用主控制器：消息循环、任务调度、状态机。

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW,
    SetTimer, ShowWindow, TranslateMessage, WindowFromPoint, KillTimer, LoadCursorW, CS_HREDRAW,
    CS_VREDRAW, IDC_ARROW, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_YESNO, MSG, SW_HIDE,
    SW_SHOWNORMAL, WM_DESTROY, WM_HOTKEY, WM_TIMER, WNDCLASSW, WS_POPUP,
};

use crate::bootstrap::single_instance::{InstanceState, MAIN_WINDOW_CLASS};
use crate::bootstrap::{autostart, portable_paths, single_instance};
use crate::cache::{audio_key, translation_key, word_only_key, CacheCmd, CacheStore};
use crate::capture::{CaptureContext, CaptureFailure};
use crate::input::foreground_guard;
use crate::input::global_hotkeys::{self, HotkeyAction};
use crate::input::{HoverEvent, HoverMonitor};
use crate::messages::*;
use crate::model::{CaptureConfig, CaptureResult, CaptureSource, ScreenRect, TranslationResult};
use crate::platform::com::ComGuard;
use crate::platform::dpi;
use crate::platform::winhttp::{request, HttpRequest};
use crate::security::dpapi;
use crate::settings::{AppSettings, SettingsStore};
use crate::speech::{SpeechEngine, SpeechOutcome};
use crate::task::{LatestTask, TaskControl};
use crate::translation::provider::{language_display_name, provider_info, TranslateError};
use crate::translation::providers::dictionary;
use crate::translation::service::{self, TranslateOptions};
use crate::ui::settings_window::SettingsEvent;
use crate::ui::floating_bar::{self, BarAction};
use crate::ui::{FloatingBar, Popup, PopupAction, PopupContent, SettingsForm, Tray};
use crate::util::{
    init_log, log_error, log_info, log_warn, sha256_hex, tick_ms, wide, wide_path,
    write_file_atomic,
};

// ---------------------------------------------------------------------------
// 工作线程任务
// ---------------------------------------------------------------------------

pub struct CaptureJob {
    request_id: u64,
    ctl: TaskControl,
    x: i32,
    y: i32,
    mode: CaptureMode,
    config: CaptureConfig,
    ocr_languages: Vec<String>,
}

/// 取词方式：光标下的词 / 鼠标选中的整段文本 / 框选屏幕区域
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Word,
    Selection,
    Screenshot(ScreenRect),
}

pub struct CaptureOutcome {
    request_id: u64,
    result: Result<CaptureResult, CaptureFailure>,
}

pub enum NetJob {
    Translate {
        request_id: u64,
        ctl: TaskControl,
        capture: CaptureResult,
        options: TranslateOptions,
        api_key: Option<String>,
    },
}

/// 发音下载任务：与翻译分开投递到独立线程，
/// 避免一次发音下载失败（最多 3×12s）阻塞后续翻译请求。
pub struct AudioJob {
    pub request_id: u64,
    pub ctl: TaskControl,
    /// 按优先级排列的候选发音地址，依次尝试直到有一个下载成功
    pub urls: Vec<String>,
    pub cache_key: String,
    pub audio_dir: PathBuf,
    pub cache_enabled: bool,
    pub privacy_mode: bool,
}

pub struct TranslateOutcome {
    request_id: u64,
    word: String,
    result: Result<TranslationResult, TranslateError>,
}

pub struct AudioOutcome {
    request_id: u64,
    path: Option<PathBuf>,
    temporary: bool,
    error: Option<String>,
}

pub enum SpeechJob {
    File {
        request_id: u64,
        path: PathBuf,
        temporary: bool,
        volume: u32,
        /// 音频文件播放失败时用于系统语音兜底的文本
        text: String,
    },
    System {
        request_id: u64,
        text: String,
        volume: u32,
    },
}

pub struct SpeechDone {
    temporary_path: Option<PathBuf>,
    error: Option<String>,
}

// ---------------------------------------------------------------------------
// 全局单例访问
// ---------------------------------------------------------------------------

thread_local! {
    static APP_PTR: Cell<*mut App> = const { Cell::new(std::ptr::null_mut()) };
}

pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let ptr = APP_PTR.with(|c| c.get());
    if ptr.is_null() {
        return None;
    }
    // 安全前提：仅在 UI 线程调用，且 App 生命周期覆盖整个消息循环
    Some(f(unsafe { &mut *ptr }))
}

/// 已投递但尚未被 wndproc 取走的载荷指针登记表。
/// WM_APP_* 消息只接受登记过的指针：外来进程 PostMessageW 伪造的
/// LPARAM 会在取表时被拒绝，不会解引用成野指针。
static PENDING_PAYLOADS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// 从登记表移除指针并交还所有权（Box）。未登记的指针返回 None。
fn take_registered<T>(ptr: *mut T) -> Option<Box<T>> {
    let key = ptr as usize;
    let mut pending = PENDING_PAYLOADS.lock().ok()?;
    let idx = pending.iter().position(|&p| p == key)?;
    pending.remove(idx);
    // 安全前提：指针由 post_payload 的 Box::into_raw 产生，且刚从登记表移除
    Some(unsafe { Box::from_raw(ptr) })
}

fn post_payload<T>(hwnd: HWND, msg: u32, id: u64, payload: T) {
    let boxed = Box::into_raw(Box::new(payload)) as usize;
    match PENDING_PAYLOADS.lock() {
        Ok(mut pending) => pending.push(boxed),
        Err(_) => {
            // 锁中毒等极端情况：放弃投递并回收内存
            unsafe { drop(Box::from_raw(boxed as *mut T)) };
            return;
        }
    }
    let posted = unsafe { PostMessageW(hwnd, msg, WPARAM(id as usize), LPARAM(boxed as isize)) };
    if posted.is_err() {
        // 投递失败（目标窗口已销毁、队列满）必须回收，否则永久泄漏
        if take_registered::<T>(boxed as *mut T).is_none() {
            // 登记失败时上面已回收，这里不会走到
        }
    }
}

/// wndproc 侧取载荷：只接受本进程 post_payload 登记过的指针
pub(crate) unsafe fn take_payload<T>(lparam: LPARAM) -> Option<T> {
    let ptr = lparam.0 as *mut T;
    let boxed = take_registered(ptr)?;
    Some(*boxed)
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

pub struct App {
    hwnd: HWND,
    paths: portable_paths::AppPaths,
    settings: AppSettings,
    settings_store: SettingsStore,
    cache: Arc<CacheStore>,
    cache_tx: Sender<CacheCmd>,
    capture_tx: Sender<CaptureJob>,
    net_tx: Sender<NetJob>,
    audio_tx: Sender<AudioJob>,
    speech_tx: Sender<SpeechJob>,
    latest: Arc<LatestTask>,
    hover: HoverMonitor,
    popup: Popup,
    tray: Tray,
    settings_form: Option<Box<SettingsForm>>,
    api_key: Option<Zeroizing<String>>,
    current_ctl: Option<TaskControl>,
    /// 在途取词的请求号：Some 表示一次取词尚未返回结果。
    /// 点选模式持续期间光标静止会反复触发 Start，没有这个守卫会导致
    /// 「隐藏气泡→取词→显示→再隐藏」的循环闪烁。
    capture_in_flight: Option<u64>,
    /// 最近一次发起取词的光标位置（点选模式会 reset 悬停锚点，失败抑制不能依赖 hover.anchor）
    last_trigger_pos: (i32, i32),
    current_capture: Option<CaptureResult>,
    current_result: Option<TranslationResult>,
    paused: bool,
    own_pid: u32,
    tray_ok: bool,
    bar: Option<FloatingBar>,
    bar_pending: Option<BarAction>,
    ocr_languages: Vec<String>,
    ocr_note: String,
    ocr_warning_shown: bool,
    auth_error_shown: bool,
    last_auto_speak_ms: u64,
    last_failed_pos: Option<(i32, i32)>,
    popup_shown_ms: u64,
    /// 点选翻译模式：启动后的默认模式，鼠标移到目标词上稍停即翻译（Esc/菜单可退出）
    await_manual_click: bool,
    /// 进入点选模式时的光标位置（菜单/启动点），必须先离开这里才允许取词
    await_manual_origin: (i32, i32),
    await_manual_armed: bool,
    /// 手动取词后短暂抑制悬停取词，避免结果被新一轮取词作废
    hover_lock_until_ms: u64,
    /// 「选中即翻译」模式：拖选文字后自动整段翻译（托盘菜单可勾选）
    selection_mode: bool,
    /// 拖选跟踪：左键按下时的光标位置与按下时刻
    selection_drag_from: Option<(i32, i32, u64)>,
    /// 拖选结束后延迟到该时刻再读取选区，等目标程序完成选区更新
    selection_fire_at_ms: u64,
    /// 当前在途的选区取词是否由用户明确发起（热键），决定取不到选区时是否提示
    pending_selection_explicit: bool,
    /// 发起选区取词时的请求号，用于过期结果到达时精确清除上面的标志
    pending_selection_request_id: u64,
    /// 当前在途的取词是否来自截图翻译，用于给出更贴切的失败提示
    pending_screenshot_explicit: bool,
    /// 发起截图翻译时的请求号，用于过期结果到达时精确清除上面的标志
    pending_screenshot_request_id: u64,
    speech_error_shown: bool,
    pending_audio: Option<(u64, String, String)>, // (request_id, accent, word)
    quitting: bool,
    _mutex_guard: Option<crate::platform::raii::OwnedHandle>,
}

impl App {
    fn new(
        hwnd: HWND,
        paths: portable_paths::AppPaths,
        settings: AppSettings,
        mutex_guard: Option<crate::platform::raii::OwnedHandle>,
    ) -> Self {
        let settings_store = SettingsStore::new(paths.settings.clone());
        let cache = Arc::new(CacheStore::new(
            paths.translation_cache.clone(),
            paths.audio_dir.clone(),
            settings.cache_enabled && !settings.privacy_mode,
            settings.cache_limit_bytes,
        ));
        cache.load();
        cache.enforce_limit();
        let cache_tx = crate::cache::spawn_cache_worker(cache.clone());

        let capture_tx = spawn_capture_worker(hwnd);
        let net_tx = spawn_net_worker(hwnd);
        let audio_tx = spawn_audio_worker(hwnd);
        let speech_tx = spawn_speech_worker(hwnd);

        let ocr_languages = crate::capture::ocr_provider::available_languages();
        let ocr_note = if ocr_languages.is_empty() {
            "未检测到系统 OCR 语言：图片与视频取词不可用，请在 Windows 设置中安装“英语(美国)”语言包".to_string()
        } else {
            format!("系统 OCR 语言：{}", ocr_languages.join("、"))
        };

        let api_key = match dpapi::load_key_file(&paths.key_file) {
            Ok(Some(k)) => Some(k),
            Ok(None) => None,
            Err(e) => {
                log_warn("app", &format!("读取 API Key 失败：{}", e));
                None
            }
        };

        let tray = Tray::new(hwnd);
        let tray_ok = tray.is_added();
        let mut popup = Popup::new();
        popup.hide();

        Self {
            hwnd,
            paths,
            settings,
            settings_store,
            cache,
            cache_tx,
            capture_tx,
            net_tx,
            audio_tx,
            speech_tx,
            latest: Arc::new(LatestTask::new()),
            hover: HoverMonitor::new(),
            popup,
            tray,
            settings_form: None,
            api_key,
            current_ctl: None,
            capture_in_flight: None,
            last_trigger_pos: (0, 0),
            current_capture: None,
            current_result: None,
            paused: false,
            own_pid: unsafe { GetCurrentProcessId() },
            tray_ok,
            bar: None,
            bar_pending: None,
            ocr_languages,
            ocr_note,
            ocr_warning_shown: false,
            auth_error_shown: false,
            last_auto_speak_ms: 0,
            last_failed_pos: None,
            popup_shown_ms: 0,
            await_manual_click: true,
            await_manual_origin: {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                (pt.x, pt.y)
            },
            await_manual_armed: false,
            hover_lock_until_ms: 0,
            selection_mode: false,
            selection_drag_from: None,
            selection_fire_at_ms: 0,
            pending_selection_explicit: false,
            pending_selection_request_id: 0,
            pending_screenshot_explicit: false,
            pending_screenshot_request_id: 0,
            speech_error_shown: false,
            pending_audio: None,
            quitting: false,
            _mutex_guard: mutex_guard,
        }
    }

    fn start(&mut self) {
        self.register_hotkeys();
        self.update_tray_tip();
        // 启动成功提示：说明当前默认处于点选翻译模式及退出方式
        if self.tray_ok {
            self.tray.notify(
                "HoverTranslate 启动成功",
                "点选翻译已开启：把鼠标移到任意单词上稍停即可翻译，可连续点选；按 Esc 或右键托盘菜单可退出点选模式（恢复悬停自动翻译）。",
            );
        }
        let polling = self.settings.mouse_polling_ms as u32;
        unsafe {
            SetTimer(self.hwnd, TIMER_HOVER_POLL, polling.max(40), None);
        }
        let (level_name, level_rid) = crate::platform::integrity::current_level();
        log_info(
            "app",
            &format!("进程完整性级别：{} (0x{:X})", level_name, level_rid),
        );
        if level_name == "Low" || level_name == "Untrusted" {
            log_warn(
                "app",
                "进程被降权（低完整性级别）：音频输出设备与系统临时目录可能不可用，发音会失败。请从资源管理器直接双击运行，并确认 EXE 未被标记为低完整性。",
            );
        }
        if !self.tray_ok {
            log_warn(
                "app",
                "托盘图标无法显示：可能是进程被降权（低完整性级别无法向任务栏注册图标）或被安全软件拦截",
            );
            // 右下角常驻入口，保证一定能看到并操作
            self.bar = FloatingBar::create(self.paused);
            // 说明只弹一次，之后只保留控制条
            if !self.settings.tray_notice_shown {
                self.settings.tray_notice_shown = true;
                let _ = self.settings_store.save(&self.settings);
                self.message_box(
                "HoverTranslate 已在后台运行",
                &format!(
                    "托盘图标无法显示（进程权限受限或被安全软件拦截），所以看起来“没有反应”。\n右下角已提供悬浮控制条，功能与托盘菜单一致。\n\n程序已经在后台工作，请用快捷键操作：\n\n  {}  翻译鼠标位置的单词\n  {}  翻译选中的文本\n  {}  截图翻译（拖选屏幕区域）\n  {}  打开设置\n  {}  暂停/恢复悬停取词\n  {}  退出程序\n\n也可以直接把鼠标停在英文单词上，气泡会自动出现。",
                    self.hotkey_label(HotkeyAction::Translate),
                    self.hotkey_label(HotkeyAction::Selection),
                    self.hotkey_label(HotkeyAction::Screenshot),
                    self.hotkey_label(HotkeyAction::Settings),
                    self.hotkey_label(HotkeyAction::Pause),
                    self.hotkey_label(HotkeyAction::Quit)
                    ),
                    MB_OK,
                );
            }
        }
        log_info(
            "app",
            &format!(
                "已启动：数据目录 {}，OCR 语言 {}",
                self.paths.data.display(),
                if self.ocr_languages.is_empty() {
                    "无".to_string()
                } else {
                    self.ocr_languages.join(",")
                }
            ),
        );
    }

    fn hotkey_label(&self, action: HotkeyAction) -> String {
        self.settings.hotkeys.label(action)
    }

    /// 按当前设置（重新）注册全部全局热键；失败项提示用户改键
    fn register_hotkeys(&mut self) {
        let failed = global_hotkeys::register_all(self.hwnd, &self.settings.hotkeys);
        if failed.is_empty() {
            log_info("hotkeys", "全局快捷键已注册");
            return;
        }
        let names: Vec<String> = failed
            .iter()
            .map(|(action, label)| format!("{}（{}）", action.title(), label))
            .collect();
        log_warn(
            "hotkeys",
            &format!(
                "以下快捷键注册失败，可能已被其他程序占用：{}",
                names.join("、")
            ),
        );
        let text = format!(
            "{}\n\n可能已被其他程序占用。可在设置 → 快捷键中改成其他组合。",
            names.join("\n")
        );
        self.tray.notify("快捷键注册失败", &text);
    }

    /// 临时注销热键（设置窗口 / 区域选择期间，避免组合键被自身吞掉）
    fn suspend_hotkeys(&mut self) {
        global_hotkeys::unregister_all(self.hwnd);
    }

    fn update_tray_tip(&mut self) {
        let state = if self.selection_mode {            "翻译选中文本中（拖选文字即可，Esc 退出）"
        } else if self.await_manual_click && !self.paused {
            "点选翻译中（移到词上稍停）"
        } else if !self.settings.hover_enabled || self.paused {
            "已暂停"
        } else if self.settings.privacy_mode {
            "隐私模式"
        } else {
            "运行中"
        };
        self.tray
            .update_tip(&format!("HoverTranslate · {}", state));
    }

    /// 进入 / 退出「选中即翻译」模式
    fn set_selection_mode(&mut self, on: bool) {
        if self.selection_mode == on {
            return;
        }
        self.selection_mode = on;
        self.selection_drag_from = None;
        self.selection_fire_at_ms = 0;
        if on {
            // 与点选模式互斥：两者都会挂起悬停取词
            self.await_manual_click = false;
            self.popup.hide();
        }
        self.hover.reset();
        self.update_tray_tip();
        log_info(
            "capture",
            if on {
                "进入「翻译选中的文本」模式：拖选文字后自动翻译（Esc 或再点一次菜单退出）"
            } else {
                "已退出「翻译选中的文本」模式"
            },
        );
    }

    /// 「翻译选中的文本」模式下的鼠标轮询：识别「按下—拖动—松开」并触发选区翻译
    fn poll_selection_mode(&mut self, pos: &POINT) {
        let lmb = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        // 高字节：当前按下；低字节：自上次查询以来按下过（应对按下时间短于轮询间隔）
        let pressed = (lmb & 0x8000) != 0 || (lmb & 0x0001) != 0;
        let hwnd_under = unsafe { WindowFromPoint(POINT { x: pos.x, y: pos.y }) };
        let on_own = foreground_guard::is_own_window(hwnd_under, self.own_pid);

        if pressed {
            if self.selection_drag_from.is_none() && !on_own {
                self.selection_drag_from = Some((pos.x, pos.y, tick_ms()));
            }
        } else {
            if let Some((sx, sy, started)) = self.selection_drag_from.take() {
                // 只有「拖得够远 + 按得够久」才算选文字：
                // 普通单击、点按钮时手抖、拖滚动条/窗口都会被排除
                let moved = (pos.x - sx).abs() + (pos.y - sy).abs();
                let held_ms = tick_ms().saturating_sub(started);
                if moved > 12 && held_ms >= 150 && !on_own {
                    self.selection_fire_at_ms = tick_ms() + 120;
                }
            }
            if self.selection_fire_at_ms != 0 && tick_ms() >= self.selection_fire_at_ms {
                self.selection_fire_at_ms = 0;
                // 自动触发：取不到选区就静默忽略，不弹通知（绝大多数拖动不是选文字）
                self.trigger_selection_capture(false);
            }
        }
    }

    // -- 取词 --------------------------------------------------------------

    fn on_hover_poll(&mut self) {
        // Esc 关闭气泡 / 退出点选与选区模式（轮询键状态，不安装键盘钩子、不记录输入）
        // 高字节 0x8000 表示当前按下；低字节 0x0001 表示“自上次查询以来按下过”，
        // 可捕捉两次轮询之间的短按。气泡刚出现的 400ms 内忽略低字节，避免残留状态误关。
        let esc = unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16;
        let held = (esc & 0x8000) != 0;
        let tapped = (esc & 0x0001) != 0 && tick_ms().saturating_sub(self.popup_shown_ms) > 400;
        if held || tapped {
            if self.popup.is_visible() {
                self.popup.hide();
            }
            if self.await_manual_click {
                self.await_manual_click = false;
                self.update_tray_tip();
                log_info("capture", "点选翻译已取消");
            }
            if self.selection_mode {
                self.set_selection_mode(false);
            }
        }

        let mut pos = POINT::default();
        if unsafe { GetCursorPos(&mut pos) }.is_err() {
            return;
        }

        // 选中即翻译模式：拖选结束后自动整段翻译，悬停取词挂起
        if self.selection_mode {
            self.poll_selection_mode(&pos);
            self.hover.reset();
        } else if self.await_manual_click {
            // 点选翻译模式（启动后的默认模式）：把鼠标移到目标词上稍停即翻译，
            // 翻译后保持模式，可继续点选下一个词；
            // 按 Esc 或再次点击托盘菜单「翻译光标下的词」退出（恢复悬停自动翻译）。
            // 不依赖单击检测——GetAsyncKeyState 的“按下过”状态是全局的，
            // 会被系统里其他程序抢先读走，导致点击检测时灵时不灵。
            if self.paused {
                // 暂停优先：点选模式也不越过「暂停取词」
                self.hover.reset();
                return;
            }
            let now = tick_ms();
            // 必须先把光标移出进入模式时的位置（托盘菜单/启动点），
            // 避免立刻取到菜单或屏幕上的意外文字
            if !self.await_manual_armed {
                let dx = (pos.x - self.await_manual_origin.0).abs();
                let dy = (pos.y - self.await_manual_origin.1).abs();
                if dx > 40 || dy > 40 {
                    self.await_manual_armed = true;
                    self.hover.reset();
                } else {
                    return;
                }
            }
            // 光标在本程序自己的界面上（托盘菜单、控制条、设置窗口）时不取词，
            // 否则用户想再次打开菜单看看状态，就会被误触发而退出点选模式
            let hwnd_under = unsafe { WindowFromPoint(POINT { x: pos.x, y: pos.y }) };
            if foreground_guard::is_own_window(hwnd_under, self.own_pid) {
                self.hover.reset();
                return;
            }
            let event = self.hover.poll((pos.x, pos.y), now, true, 300, false);
            if let HoverEvent::Start = event {
                self.update_tray_tip();
                log_info("capture", "点选翻译：已在目标词上停留");
                self.trigger_capture(pos.x, pos.y, true);
                // 保持 await_manual_click：翻译后继续点选下一个词
            }
            return;
        } else {
        // 鼠标左键按下（正在拖选文本）时不取词，避免选区过程被悬停取词打断
        let lmb = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16;
        if (lmb & 0x8000) != 0 {
            self.hover.reset();
            return;
        }

        let suppressed = self.settings_form.is_some();
        let enabled = self.settings.hover_enabled
            && !self.paused
            && tick_ms() >= self.hover_lock_until_ms;
        let event = self.hover.poll(
            (pos.x, pos.y),
            tick_ms(),
            enabled,
            self.settings.hover_delay_ms,
            suppressed,
        );

        match event {
            HoverEvent::Start => self.trigger_capture(pos.x, pos.y, false),
            HoverEvent::Cancel => {
                if self.current_ctl.is_some() {
                    self.cancel_current_task();
                }
            }
            HoverEvent::None => {}
        }
        }

        // 普通气泡：鼠标既不在气泡内、也远离目标词时自动关闭
        // （移到气泡上准备点击按钮不应导致气泡消失）
        if self.popup.is_visible() && !self.popup.is_pinned() {
            let anchor = self.popup.anchor;
            let dx = (anchor.left - pos.x).max(0).max(pos.x - anchor.right);
            let dy = (anchor.top - pos.y).max(0).max(pos.y - anchor.bottom);
            let far = dx > 90 || dy > 90;
            if far && !self.popup.contains_point(pos.x, pos.y) {
                self.popup.hide();
            }
        }
    }

    fn trigger_capture(&mut self, x: i32, y: i32, manual: bool) {
        if foreground_guard::is_secure_desktop() {
            return;
        }
        if !manual && self.settings_form.is_some() {
            return;
        }
        // 鼠标在本程序窗口上时不取词
        let hwnd_under = unsafe { WindowFromPoint(POINT { x, y }) };
        if foreground_guard::is_own_window(hwnd_under, self.own_pid) {
            return;
        }
        // 排除名单对所有取词方式生效（含默认的点选模式与热键取词）。
        // 必须按鼠标下窗口的进程判断：悬停不会改变前台窗口，
        // 用前台进程名会在多窗口场景漏判/误判。
        if let Some(name) = foreground_guard::process_name_of_window(hwnd_under) {
            if self.settings.is_excluded_process(&name) {
                log_info("capture", &format!("目标应用 {} 在排除名单中，跳过取词", name));
                return;
            }
        }

        // 同一位置防重复取词（点选模式持续期间，光标静止会不断重新触发 Start）：
        // - 上一轮取词还在途：等结果，不叠加任务；
        // - 结果已显示且光标仍在词框附近：不重复取词，也不再隐藏气泡；
        // - 同一位置刚识别失败：等光标明显移开再试。
        // 缺少这些守卫时，新一轮取词会先隐藏气泡，结果到达后又重新显示，
        // 表现为气泡反复闪烁。
        if self.capture_in_flight.is_some() {
            return;
        }
        if self.popup.is_visible() {
            if let Some(capture) = &self.current_capture {
                let bounds = capture.word_bounds;
                if bounds.contains(x, y) || bounds.distance_to(x, y) < 8.0 {
                    return;
                }
            }
            if let Some((fx, fy)) = self.last_failed_pos {
                if (x - fx).abs() < 24 && (y - fy).abs() < 24 {
                    return;
                }
            }
        }
        self.last_trigger_pos = (x, y);

        if manual {
            // 手动取词优先：短暂抑制悬停取词，避免结果被新一轮取词作废
            self.hover_lock_until_ms = tick_ms() + 1500;
            self.hover.reset();
        }

        log_info(
            "capture",
            &format!(
                "{} ({}, {})",
                if manual { "手动取词" } else { "悬停取词" },
                x,
                y
            ),
        );

        let request_id = self.latest.next();
        let ctl = TaskControl::new(request_id);
        self.current_ctl = Some(ctl.clone());
        self.capture_in_flight = Some(request_id);
        self.current_capture = None;
        self.current_result = None;
        self.pending_audio = None;
        self.reset_pending_explicit_flags();
        // 固定状态的气泡不会被新的取词覆盖或关闭
        if !self.popup.is_pinned() {
            self.popup.hide();
        }

        let job = CaptureJob {
            request_id,
            ctl,
            x,
            y,
            mode: CaptureMode::Word,
            config: CaptureConfig {
                capture_width: self.settings.capture_width,
                capture_height: self.settings.capture_height,
                max_word_len: self.settings.max_word_len,
                source_language: self.settings.source_language.clone(),
            },
            ocr_languages: self.ocr_languages.clone(),
        };
        if self.capture_tx.send(job).is_err() {
            log_error("app", "取词线程不可用");
        }
    }

    /// 翻译鼠标选中的整段文本。
    /// `explicit` 为真表示用户按了热键明确发起，取不到选区时要提示；
    /// 为假表示拖选自动触发，取不到选区就静默忽略（绝大多数拖动并不是选文字）。
    fn trigger_selection_capture(&mut self, explicit: bool) {
        if foreground_guard::is_secure_desktop() {
            return;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return;
        }
        log_info(
            "capture",
            &format!(
                "{} ({}, {})",
                if explicit { "翻译选中的文本" } else { "拖选后自动取选区" },
                pt.x,
                pt.y
            ),
        );

        // 明确动作：退出点选模式并抑制悬停取词，避免结果被新一轮取词作废
        if self.await_manual_click {
            self.await_manual_click = false;
            self.update_tray_tip();
        }
        self.hover_lock_until_ms = tick_ms() + 1500;
        self.hover.reset();

        let request_id = self.latest.next();
        let ctl = TaskControl::new(request_id);
        self.current_ctl = Some(ctl.clone());
        self.capture_in_flight = Some(request_id);
        self.current_capture = None;
        self.current_result = None;
        self.pending_audio = None;
        self.reset_pending_explicit_flags();
        self.pending_selection_explicit = explicit;
        self.pending_selection_request_id = request_id;
        if !self.popup.is_pinned() {
            self.popup.hide();
        }

        let job = CaptureJob {
            request_id,
            ctl,
            x: pt.x,
            y: pt.y,
            mode: CaptureMode::Selection,
            config: CaptureConfig {
                capture_width: self.settings.capture_width,
                capture_height: self.settings.capture_height,
                max_word_len: self.settings.max_word_len,
                source_language: self.settings.source_language.clone(),
            },
            ocr_languages: self.ocr_languages.clone(),
        };
        if self.capture_tx.send(job).is_err() {
            log_error("app", "取词线程不可用");
        }
    }

    /// 截图翻译入口：先让用户框选屏幕区域，再交给取词线程 OCR
    fn start_screenshot_translation(&mut self) {
        if foreground_guard::is_secure_desktop() {
            return;
        }
        if self.settings_form.is_some() {
            return;
        }
        log_info("capture", "进入截图翻译区域选择");
        self.popup.hide();
        self.await_manual_click = false;
        self.set_selection_mode(false);
        self.update_tray_tip();

        // 区域选择期间注销热键，避免再次触发其它动作；结束后按设置恢复
        self.suspend_hotkeys();
        let rect = crate::ui::region_overlay::select_region();
        self.register_hotkeys();

        // 无论是否选中，都短暂抑制悬停取词，避免刚退出选择层就被普通取词打断
        self.hover_lock_until_ms = tick_ms() + 800;
        self.hover.reset();

        match rect {
            Some(rect) => {
                log_info(
                    "capture",
                    &format!(
                        "截图翻译选区：({}, {}) {}×{}",
                        rect.left,
                        rect.top,
                        rect.width(),
                        rect.height()
                    ),
                );
                self.trigger_screenshot_capture(rect);
            }
            None => log_info("capture", "截图翻译已取消"),
        }
    }

    fn trigger_screenshot_capture(&mut self, rect: ScreenRect) {
        if foreground_guard::is_secure_desktop() {
            return;
        }
        if rect.width() < 6 || rect.height() < 6 {
            return;
        }
        self.hover_lock_until_ms = tick_ms() + 1500;
        self.hover.reset();
        self.last_failed_pos = None;

        let request_id = self.latest.next();
        let ctl = TaskControl::new(request_id);
        self.current_ctl = Some(ctl.clone());
        self.capture_in_flight = Some(request_id);
        self.current_capture = None;
        self.current_result = None;
        self.pending_audio = None;
        self.reset_pending_explicit_flags();
        self.pending_screenshot_explicit = true;
        self.pending_screenshot_request_id = request_id;
        if !self.popup.is_pinned() {
            self.popup.hide();
        }

        let (cx, cy) = rect.center();
        let job = CaptureJob {
            request_id,
            ctl,
            x: cx,
            y: cy,
            mode: CaptureMode::Screenshot(rect),
            config: CaptureConfig {
                capture_width: self.settings.capture_width,
                capture_height: self.settings.capture_height,
                max_word_len: self.settings.max_word_len,
                source_language: self.settings.source_language.clone(),
            },
            ocr_languages: self.ocr_languages.clone(),
        };
        if self.capture_tx.send(job).is_err() {
            log_error("app", "取词线程不可用");
        }
    }

    fn cancel_current_task(&mut self) {
        if let Some(ctl) = self.current_ctl.take() {
            ctl.cancel();
        }
        self.capture_in_flight = None;
    }

    /// 按气泡锚点所在显示器的 DPI 缩放最大宽度。
    /// 固定按 96 DPI 会让高 DPI 屏上的气泡被钳得过窄、文字过早换行。
    fn popup_max_width_at(&self, x: i32, y: i32) -> i32 {
        dpi::scale(self.settings.popup_max_width as i32, dpi::dpi_for_point(x, y))
    }

    /// 发起新取词时使旧的显式标志失效，
    /// 避免上一轮截图/选区请求的标志错位到新的取词结果上
    fn reset_pending_explicit_flags(&mut self) {        self.pending_selection_explicit = false;
        self.pending_selection_request_id = 0;
        self.pending_screenshot_explicit = false;
        self.pending_screenshot_request_id = 0;
    }

    fn on_capture_done(&mut self, outcome: CaptureOutcome) {
        // 该请求的取词已结束（无论是否过期），解除"在途"守卫
        if Some(outcome.request_id) == self.capture_in_flight {
            self.capture_in_flight = None;
        }
        if outcome.request_id != self.latest.current() {
            // 过期的显式请求（截图翻译/选区热键）到达：意图已作废，
            // 必须清除对应标志，否则会错位到下一次普通取词
            if self.pending_screenshot_request_id == outcome.request_id {
                self.pending_screenshot_request_id = 0;
                self.pending_screenshot_explicit = false;
            }
            if self.pending_selection_request_id == outcome.request_id {
                self.pending_selection_request_id = 0;
                self.pending_selection_explicit = false;
            }
            return;
        }
        let screenshot = self.pending_screenshot_explicit;
        self.pending_screenshot_explicit = false;
        self.pending_screenshot_request_id = 0;
        let selection_explicit = self.pending_selection_explicit;
        self.pending_selection_explicit = false;
        self.pending_selection_request_id = 0;
        match outcome.result {
            Ok(mut capture) => {
                capture.request_id = outcome.request_id;
                self.handle_capture(capture);
            }
            Err(failure) => match failure {
                CaptureFailure::Cancelled => {}
                CaptureFailure::OcrLanguageMissing => {
                    if !self.ocr_warning_shown {
                        self.ocr_warning_shown = true;
                        self.tray.notify(
                            "OCR 语言缺失",
                            "系统未安装英文 OCR 语言组件，图片与视频取词不可用。可在 Windows 设置 → 时间和语言 → 语言中安装。",
                        );
                    }
                }
                CaptureFailure::NoSelection => {
                    if selection_explicit {
                        log_info("capture", "未检测到选中的文本");
                        let hotkey = self.hotkey_label(HotkeyAction::Selection);
                        self.tray.notify(
                            "未检测到选中的文本",
                            &format!(
                                "请先用鼠标选中一段文字，再按 {}。若该程序不支持读取选区（例如原生编辑框、PDF、图片），请先按 Ctrl+C 复制，再按 {}。",
                                hotkey, hotkey
                            ),
                        );
                    } else {
                        // 拖选自动触发：拖滚动条、拖窗口、点按钮等都会走到这里，静默忽略
                        log_info("capture", "拖选结束但未检测到选中的文本（已忽略）");
                    }
                }
                CaptureFailure::NoText if screenshot => {
                    log_info("capture", "截图区域未识别到文字");
                    self.tray.notify(
                        "未识别到文字",
                        "框选区域里没有识别到文字。请放大文字后重新框选；若系统缺少 OCR 语言包，请在 Windows 设置 → 时间和语言 → 语言中安装“英语(美国)”。",
                    );
                }
                other => {
                    let msg = other.user_message();
                    if !msg.is_empty() {
                        log_info("capture", msg);
                    }
                    if !screenshot {
                        // 用发起取词时的光标位置做失败抑制；
                        // 点选模式会 reset 悬停锚点，hover.anchor() 不可靠
                        self.last_failed_pos = Some(self.last_trigger_pos);
                    }
                }
            },
        }
    }

    fn handle_capture(&mut self, capture: CaptureResult) {
        self.last_failed_pos = None;
        let word = capture.word.clone();
        if word.is_empty() {
            return;
        }

        if let Some(result) = self.lookup_cache(&word, &capture.sentence) {
            self.show_result(capture, result, true);
            return;
        }

        let options = TranslateOptions {
            provider_id: self.settings.api_provider.clone(),
            base_url: self.settings.api_base_url.clone(),
            model: self.settings.api_model.clone(),
            target_language: self.settings.target_language.clone(),
            dictionary_enrichment: self.settings.dictionary_enrichment,
        };
        let api_key = self.api_key.as_ref().map(|k| k.to_string());
        let ctl = self
            .current_ctl
            .clone()
            .unwrap_or_else(|| TaskControl::new(capture.request_id));

        // 记录本次取词结果，翻译返回后据此显示气泡
        self.current_capture = Some(capture.clone());

        let job = NetJob::Translate {
            request_id: capture.request_id,
            ctl,
            capture,
            options,
            api_key,
        };
        if self.net_tx.send(job).is_err() {
            log_error("app", "网络线程不可用");
        }
    }

    /// 缓存键的服务端标识：base_url + model 的短哈希。
    /// 同一 provider 换自定义网关或换模型后，旧缓存键不再命中（自然失效）。
    fn api_endpoint_id(&self) -> String {
        let material = format!("{}|{}", self.settings.api_base_url, self.settings.api_model);
        let hash = sha256_hex(material.as_bytes());
        hash[..12].to_string()
    }

    fn lookup_cache(&self, word: &str, sentence: &str) -> Option<TranslationResult> {
        if !self.settings.cache_enabled || self.settings.privacy_mode {
            return None;
        }
        let lang = &self.settings.target_language;
        let provider = &self.settings.api_provider;
        let endpoint = &self.api_endpoint_id();
        let key = translation_key(word, sentence, lang, provider, endpoint);
        if let Some(result) = self.cache.get_translation(&key) {
            return Some(result);
        }
        let key2 = word_only_key(word, lang, provider, endpoint);
        self.cache.get_translation(&key2)
    }

    fn on_translate_done(&mut self, outcome: TranslateOutcome) {
        // 过期判断不能只看编号：用户在同一处停留时，新一轮取词可能已经发生，
        // 但目标词没变，结果依然应当显示。
        let still_target = self
            .current_capture
            .as_ref()
            .map(|c| c.word.eq_ignore_ascii_case(&outcome.word))
            .unwrap_or(false);
        if outcome.request_id != self.latest.current() && !still_target {
            if let Err(e) = &outcome.result {
                log_warn("translate", &format!("（已过期）{}", e.user_message()));
            }
            return;
        }
        match outcome.result {
            Ok(result) => {
                let capture = match self.current_capture.take() {
                    Some(c) => c,
                    None => return,
                };
                self.store_cache(&capture, &result);
                self.show_result(capture, result, false);
            }
            Err(e) => {
                log_warn("translate", &e.user_message());
                if e == TranslateError::Auth {
                    if self.auth_error_shown {
                        return;
                    }
                    self.auth_error_shown = true;
                }
                if e == TranslateError::Cancelled {
                    return;
                }
                let content = PopupContent::error(&e.user_message());
                let anchor = self
                    .current_capture
                    .as_ref()
                    .map(|c| rect_of(c.word_bounds))
                    .unwrap_or_else(|| {
                        let mut pt = POINT::default();
                        unsafe {
                            let _ = GetCursorPos(&mut pt);
                        }
                        RECT {
                            left: pt.x - 20,
                            top: pt.y - 12,
                            right: pt.x + 20,
                            bottom: pt.y + 12,
                        }
                    });
                self.popup.show(
                    content,
                    anchor,
                    self.popup_max_width_at(anchor.left, anchor.top),
                );
                self.popup_shown_ms = tick_ms();
            }
        }
    }

    fn store_cache(&mut self, capture: &CaptureResult, result: &TranslationResult) {
        if !self.settings.cache_enabled || self.settings.privacy_mode {
            return;
        }
        let lang = &self.settings.target_language;
        let provider = &self.settings.api_provider;
        let endpoint = &self.api_endpoint_id();
        let key = translation_key(&capture.word, &capture.sentence, lang, provider, endpoint);
        self.cache.put_translation(key, result.clone());
        if capture.sentence.is_empty() || capture.sentence.eq_ignore_ascii_case(&capture.word) {
            let key2 = word_only_key(&capture.word, lang, provider, endpoint);
            self.cache.put_translation(key2, result.clone());
        }
        let _ = self.cache_tx.send(CacheCmd::Save);
    }

    fn show_result(&mut self, capture: CaptureResult, result: TranslationResult, from_cache: bool) {
        let accent = self.settings.preferred_accent.clone();
        let phonetic = result
            .phonetic_for(&accent)
            .map(|p| {
                let label = if accent == "uk" { "英" } else { "美" };
                format!("{} {}", label, p)
            })
            .unwrap_or_default();

        let provider_name = provider_info(&result.provider).name;
        let provider_name = provider_name.split('（').next().unwrap_or(provider_name);
        let source_label = match capture.source {
            CaptureSource::Uia => "UIA",
            CaptureSource::Ocr => "OCR",
            CaptureSource::Selection => "选区",
            CaptureSource::Clipboard => "剪贴板",
            CaptureSource::Screenshot => "截图",
        };
        // 自动识别源语言时在 footer 展示识别结果，方便用户确认识别是否正确
        let lang_label = if self.settings.source_language == "auto" {
            format!(" · {}", language_display_name(&capture.source_language))
        } else {
            String::new()
        };
        let footer = format!(
            "{} · {}{} · {}{}",
            provider_name,
            source_label,
            lang_label,
            if from_cache { "缓存" } else { "在线" },
            if self.settings.privacy_mode { " · 隐私模式" } else { "" }
        );

        let is_selection = matches!(
            capture.source,
            CaptureSource::Selection | CaptureSource::Clipboard | CaptureSource::Screenshot
        );
        let is_screenshot = capture.source == CaptureSource::Screenshot;

        let pinned = self.popup.is_pinned();
        let content = PopupContent {
            // 气泡标题是单行，选区文本过长时截断显示（完整内容在译文里）
            title: if is_selection {
                truncate_for_title(&capture.word)
            } else {
                capture.word.clone()
            },
            phonetic,
            body: result.translated_text.clone(),
            footer,
            pinned,
            // 口音在气泡里选择：英文提供美音/英音，其他语言按识别结果朗读
            speak_buttons: if capture.source_language.starts_with("en") {
                vec![PopupAction::SpeakUs, PopupAction::SpeakUk]
            } else {
                vec![PopupAction::SpeakPlain]
            },
            is_error: false,
        };

        let anchor = rect_of(capture.word_bounds);
        let max_width = self.popup_max_width_at(anchor.left, anchor.top);
        self.popup.show(content, anchor, max_width);
        self.popup_shown_ms = tick_ms();
        log_info(
            "popup",
            &format!(
                "显示气泡：来源 {:?}，锚点 ({},{})，尺寸 {}x{}，可见={}",
                capture.source,
                anchor.left,
                anchor.top,
                self.popup.layout.as_ref().map(|l| l.width).unwrap_or(0),
                self.popup.layout.as_ref().map(|l| l.height).unwrap_or(0),
                self.popup.is_visible()
            ),
        );

        self.current_capture = Some(capture);
        self.current_result = Some(result);

        // 截图翻译的结果停留时间通常比取词长：锁住悬停取词，
        // 否则用户在框选结束位置停留 250ms，译文气泡立刻被普通取词顶掉。
        if is_screenshot {
            self.hover_lock_until_ms = tick_ms() + 3000;
            self.hover.reset();
        }

        // 选区可能是一整段文字，自动朗读整段没有意义，交给用户点按钮
        if self.settings.auto_speak && !is_selection {
            let now = tick_ms();
            if now.saturating_sub(self.last_auto_speak_ms) > 1500 {
                self.last_auto_speak_ms = now;
                self.speak(&accent);
            }
        }
    }

    // -- 发音 --------------------------------------------------------------

    fn speak(&mut self, accent: &str) {
        let (capture, result) = match (&self.current_capture, &self.current_result) {
            (Some(c), Some(r)) => (c.clone(), r.clone()),
            _ => return,
        };

        // 非英文文本没有英音/美音的概念，按识别出的语言朗读
        if !capture.source_language.starts_with("en") {
            return self.speak_plain();
        }

        // 候选地址按优先级排列：有道英/美音 → 有道通用 TTS（同一接口，不带口音参数）。
        // dictionaryapi.dev 的音频 CDN 已失效（404/403），不能再作为唯一来源。
        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = dictionary::youdao_audio_url(&capture.word, accent) {
            urls.push(url);
        }
        if let Some(url) = result.audio_url_for(accent) {
            if !urls.iter().any(|u| u == url) {
                urls.push(url.to_string());
            }
        }
        if let Some(url) = dictionary::tts_url(&capture.word, &capture.source_language) {
            if !urls.iter().any(|u| u == &url) {
                urls.push(url);
            }
        }

        let key = audio_key(&capture.word, "en", accent, "dictionary");
        self.start_audio_download(&capture.word, capture.request_id, urls, key, accent);
    }

    /// 按识别出的源语言朗读（任意语言的通用 TTS），失败时自动退回系统语音
    fn speak_plain(&mut self) {
        let (capture, _result) = match (&self.current_capture, &self.current_result) {
            (Some(c), Some(r)) => (c.clone(), r.clone()),
            _ => return,
        };
        let text = capture.word.clone();
        let lang = capture.source_language.clone();

        let mut urls: Vec<String> = Vec::new();
        if let Some(url) = dictionary::tts_url(&text, &lang) {
            urls.push(url);
        }
        if urls.is_empty() {
            return self.speak_with_system_voice(&text);
        }

        let key = audio_key(&text, &lang, "tts", "youdao");
        self.start_audio_download(&text, self.latest.current(), urls, key, "tts");
    }

    /// 发音下载的公共流程：命中缓存直接播放，否则发网络任务，失败退回系统语音
    fn start_audio_download(
        &mut self,
        text: &str,
        request_id: u64,
        urls: Vec<String>,
        cache_key: String,
        accent: &str,
    ) {
        if let Some(path) = self.cache.find_audio(&cache_key) {
            self.send_speech_file(path, false, text.to_string());
            return;
        }
        let job = AudioJob {
            request_id,
            // 已取消的令牌会让下载立刻中止，这里换一个新的
            ctl: match self.current_ctl.clone() {
                Some(c) if !c.is_cancelled() => c,
                _ => TaskControl::new(request_id),
            },
            urls,
            cache_key,
            audio_dir: self.paths.audio_dir.clone(),
            cache_enabled: self.settings.cache_enabled && !self.settings.privacy_mode,
            privacy_mode: self.settings.privacy_mode,
        };
        self.pending_audio = Some((request_id, accent.to_string(), text.to_string()));
        if self.audio_tx.send(job).is_err() {
            self.speak_with_system_voice(text);
        }
    }

    fn speak_with_system_voice(&mut self, text: &str) {
        if !self.settings.system_voice_fallback {
            self.tray.notify("无法发音", "该词没有可用的在线发音，且系统语音兜底已关闭。");
            return;
        }
        let job = SpeechJob::System {
            request_id: self.latest.current(),
            text: text.to_string(),
            volume: self.settings.volume,
        };
        let _ = self.speech_tx.send(job);
    }

    fn send_speech_file(&mut self, path: PathBuf, temporary: bool, text: String) {
        let job = SpeechJob::File {
            request_id: self.latest.current(),
            path,
            temporary,
            volume: self.settings.volume,
            text,
        };
        let _ = self.speech_tx.send(job);
    }

    fn on_audio_done(&mut self, outcome: AudioOutcome) {
        // 用户明确点了发音：下载期间即使又开始了新一轮取词，也照常播放，
        // 否则表现为"点了完全没声音"。只有系统语音兜底才要求目标词没有变化。
        let still_current = outcome.request_id == self.latest.current();
        let pending_word = self.pending_audio.take().map(|(_, _, word)| word);
        match outcome.path {
            Some(path) => {
                let text = pending_word
                    .or_else(|| self.current_capture.as_ref().map(|c| c.word.clone()))
                    .unwrap_or_default();
                self.send_speech_file(path, outcome.temporary, text);
            }
            None => {
                if let Some(err) = outcome.error {
                    log_warn("speech", &format!("在线音频不可用：{}", err));
                }
                if still_current {
                    if let Some(word) = self.current_capture.as_ref().map(|c| c.word.clone()) {
                        self.speak_with_system_voice(&word);
                    }
                }
            }
        }
    }

    fn on_speech_done(&mut self, done: SpeechDone) {
        if let Some(path) = done.temporary_path {
            let _ = std::fs::remove_file(path);
        }
        if let Some(err) = done.error {
            log_warn("speech", &err);
            // 一次提示即可，避免每次点发音都弹气泡
            if !self.speech_error_shown {
                self.speech_error_shown = true;
                self.tray.notify(
                    "发音不可用",
                    &format!("{}。可在设置中关闭自动朗读。", err),
                );
            }
        }
    }

    // -- 气泡交互 ----------------------------------------------------------

    pub fn on_popup_click(&mut self, screen_x: i32, screen_y: i32) {
        let action = match self.popup.hit_test(screen_x, screen_y) {
            Some(a) => a,
            None => {
                log_info(
                    "popup",
                    &format!("点击气泡空白区域 ({},{})", screen_x, screen_y),
                );
                return;
            }
        };
        log_info("popup", &format!("气泡按钮：{:?}", action));
        match action {
            PopupAction::SpeakUs => self.speak("us"),
            PopupAction::SpeakUk => self.speak("uk"),
            PopupAction::SpeakPlain => self.speak_plain(),
            PopupAction::Copy => {
                if let Some(result) = &self.current_result {
                    copy_to_clipboard(&result.translated_text);
                    self.popup.content.footer = "已复制到剪贴板".into();
                    self.repaint_popup();
                }
            }
            PopupAction::TogglePin => {
                let pinned = !self.popup.is_pinned();
                self.popup.set_pinned(pinned);
                self.popup.content.pinned = pinned;
                self.repaint_popup();
            }
            PopupAction::OpenSettings => {
                self.popup.hide();
                self.open_settings();
            }
            PopupAction::Close => self.popup.hide(),
        }
    }

    fn repaint_popup(&mut self) {
        let anchor = self.popup.anchor;
        let content = self.popup.content.clone();
        let max_width = self.popup_max_width_at(anchor.left, anchor.top);
        let visible = self.popup.is_visible();
        if visible {
            self.popup.show(content, anchor, max_width);
        }
    }

    // -- 设置 --------------------------------------------------------------

    pub fn open_settings(&mut self) {
        log_info("settings", "打开设置窗口");
        if let Some(form) = &self.settings_form {
            // 已存在则重新显示并置前，避免"点了没反应"
            form.show();
            return;
        }
        let key = self.api_key.as_ref().map(|k| k.as_str().to_string()).unwrap_or_default();
        match SettingsForm::create(self.hwnd, &self.settings, &key, &self.ocr_note) {
            Ok(form) => {
                form.show();
                self.settings_form = Some(form);
                self.popup.hide();
                // 设置窗口打开期间注销热键：否则录制组合键时会先被全局热键截走
                self.suspend_hotkeys();
            }
            Err(e) => {
                log_error("settings", &e);
                self.message_box("无法打开设置窗口", &e, MB_OK);
            }
        }
    }

    fn close_settings(&mut self) {
        if let Some(form) = self.settings_form.take() {
            form.destroy();
        }
        if !self.quitting {
            // 保存后按新组合键生效；取消则按原设置恢复
            self.register_hotkeys();
        }
    }

    pub fn on_settings_event(&mut self, event: SettingsEvent) {
        match event {
            SettingsEvent::None => {}
            SettingsEvent::Cancel => self.close_settings(),
            SettingsEvent::Save(settings, key) => {
                let settings = *settings;
                if provider_info(&settings.api_provider).needs_key && key.trim().is_empty() {
                    if let Some(form) = &self.settings_form {
                        form.set_status("请填写 API Key 后再保存");
                    }
                    return;
                }
                // 清空 Key：删除本地加密文件
                if key.trim().is_empty() && self.api_key.is_some() {
                    let _ = std::fs::remove_file(&self.paths.key_file);
                    self.api_key = None;
                    self.auth_error_shown = false;
                }

                // 保存 Key（DPAPI 加密）
                let key_changed = match (&self.api_key, key.is_empty()) {
                    (Some(existing), false) => existing.as_str() != key,
                    (None, false) => true,
                    _ => false,
                };
                if key_changed {
                    match dpapi::save_key_file(&self.paths.key_file, &key) {
                        Ok(()) => {
                            self.api_key = Some(Zeroizing::new(key.clone()));
                            self.auth_error_shown = false;
                        }
                        Err(e) => {
                            log_error("security", &e);
                            if let Some(form) = &self.settings_form {
                                form.set_status(&format!("保存 API Key 失败：{}", e));
                            }
                            return;
                        }
                    }
                }

                let autostart_requested = settings.autostart;
                self.apply_settings(settings);
                if let Err(e) = autostart::set_enabled(autostart_requested) {
                    // 写启动项失败不阻塞界面：回退该项设置并在设置页内提示
                    log_warn("autostart", &e);
                    self.settings.autostart = autostart::is_enabled();
                    let _ = self.settings_store.save(&self.settings);
                    if let Some(form) = &self.settings_form {
                        form.set_status(&format!("开机启动设置失败：{}", e));
                    }
                    return;
                }
                self.close_settings();
                log_info("settings", "设置已保存");
            }
            SettingsEvent::TestConnection(settings, key) => {
                let hwnd_settings = self.settings_form.as_ref().map(|f| f.hwnd().0 as isize);
                let options = TranslateOptions {
                    provider_id: settings.api_provider.clone(),
                    base_url: settings.api_base_url.clone(),
                    model: settings.api_model.clone(),
                    target_language: settings.target_language.clone(),
                    dictionary_enrichment: false,
                };
                let key_opt = if key.trim().is_empty() { None } else { Some(key) };
                std::thread::Builder::new()
                    .name("ht-test".into())
                    .spawn(move || {
                        let _com = ComGuard::mta();
                        let ctl = TaskControl::new(0);
                        let message = match service::test_connection(&options, key_opt.as_deref(), &ctl) {
                            Ok(text) => format!("连接成功，示例：hello → {}", text),
                            Err(e) => format!("连接失败：{}", e.user_message()),
                        };
                        if let Some(raw) = hwnd_settings {
                            post_payload(HWND(raw as *mut core::ffi::c_void), WM_APP_TEST_RESULT, 0, message);
                        }
                    })
                    .ok();
            }
            SettingsEvent::OpenDataDir => {
                open_folder(&self.paths.data);
            }
            SettingsEvent::ClearCache => {
                self.cache.clear_all();
                if let Some(form) = &self.settings_form {
                    form.set_status("缓存已清除");
                }
            }
            SettingsEvent::ShowPrivacy => {
                self.message_box(
                    "网络行为与隐私说明",
                    "1. 截图与文字识别（OCR）全部在本机完成，不会上传屏幕图像。\n2. 仅在缓存未命中时，把识别出的文字、目标语言发送给你自己配置的翻译服务。\n3. 在线发音会向词典服务请求对应的音频文件并缓存在本地。\n4. 程序不收集任何使用数据，不含广告与遥测，不会在后台静默检查更新。\n5. 翻译缓存、音频缓存、日志都保存在程序目录下的 Data 文件夹，可随时清除。\n6. API Key 使用 Windows DPAPI 加密保存，日志中不会出现 Key。",
                    MB_OK,
                );
            }
            SettingsEvent::ClearAll => {
                if self.confirm(
                    "清除全部本地数据",
                    "将删除设置、API Key、翻译缓存、音频缓存与日志，并退出程序。\n程序文件本身不会被删除。\n\n确定继续吗？",
                ) {
                    self.purge_all_data();
                }
            }
        }
    }

    fn apply_settings(&mut self, settings: AppSettings) {
        self.settings = settings;
        if let Err(e) = self.settings_store.save(&self.settings) {
            log_error("settings", &e);
        }
        self.cache.set_enabled(self.settings.cache_enabled && !self.settings.privacy_mode);
        self.cache.set_limit_bytes(self.settings.cache_limit_bytes);
        self.update_tray_tip();
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_HOVER_POLL);
            SetTimer(
                self.hwnd,
                TIMER_HOVER_POLL,
                self.settings.mouse_polling_ms.max(40) as u32,
                None,
            );
        }
        self.hover.reset();
    }

    fn purge_all_data(&mut self) {
        let _ = autostart::set_enabled(false);
        self.cache.clear_all();
        let _ = std::fs::remove_file(&self.paths.settings);
        let _ = std::fs::remove_file(&self.paths.key_file);
        let _ = std::fs::remove_file(&self.paths.translation_cache);
        if let Ok(rd) = std::fs::read_dir(&self.paths.logs_dir) {
            for entry in rd.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        log_info("app", "用户请求清除全部本地数据，程序退出");
        self.quit();
    }

    // -- 托盘 --------------------------------------------------------------

    fn on_tray_message(&mut self, lparam: LPARAM) {
        let event = (lparam.0 as u32) & 0xFFFF;
        const WM_RBUTTONUP: u32 = 0x0205;
        const WM_LBUTTONUP: u32 = 0x0202;
        const WM_LBUTTONDBLCLK: u32 = 0x0203;
        match event {
            WM_RBUTTONUP => {
                let cmd = self
                    .tray
                    .show_menu(
                        self.settings.hover_enabled,
                        self.settings.privacy_mode,
                        self.paused,
                        self.await_manual_click,
                        self.selection_mode,
                        &self.settings.hotkeys,
                    )
                    .unwrap_or(0);
                if cmd != 0 {
                    self.on_tray_command(cmd);
                }
            }
            WM_LBUTTONDBLCLK => self.open_settings(),
            WM_LBUTTONUP => {}
            _ => {}
        }
    }

    fn on_tray_command(&mut self, cmd: usize) {
        use crate::ui::tray::*;
        match cmd {
            CMD_TOGGLE_HOVER => {
                // 与 Ctrl+Alt+P 走同一条路径，避免两处状态不一致
                self.toggle_pause();
            }
            CMD_TRANSLATE_NOW => {
                // 已在点选模式时再点一次 = 退出该模式
                if self.await_manual_click {
                    self.await_manual_click = false;
                    self.popup.hide();
                    self.update_tray_tip();
                    log_info("capture", "已退出点选翻译模式");
                    return;
                }
                // 菜单弹出时光标在托盘菜单上，立即取词只会拿到菜单文字，
                // 延迟取词又容易被随后的悬停取词抢占而作废。
                // 因此改为「点选模式」：提示用户把鼠标移到目标词上稍停。
                log_info("capture", "进入点选翻译模式，等待用户把鼠标移到目标词上");
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                self.await_manual_click = true;
                self.await_manual_origin = (pt.x, pt.y);
                self.await_manual_armed = false;
                // 不弹任何提示气泡：进入模式后把鼠标移到目标词上稍停即可，
                // 状态通过托盘图标悬停提示与菜单对号体现。
                self.update_tray_tip();
            }
            CMD_OPEN_SETTINGS => self.open_settings(),
            // 可勾选：进入 / 退出「选中即翻译」模式（Ctrl+Alt+E 仍是立即翻译当前选区）
            CMD_TRANSLATE_SELECTION => self.set_selection_mode(!self.selection_mode),
            CMD_TRANSLATE_SCREENSHOT => self.start_screenshot_translation(),
            CMD_TOGGLE_PRIVACY => {
                self.settings.privacy_mode = !self.settings.privacy_mode;
                self.cache
                    .set_enabled(self.settings.cache_enabled && !self.settings.privacy_mode);
                let _ = self.settings_store.save(&self.settings);
                self.update_tray_tip();
            }
            CMD_CLEAR_CACHE => {
                self.cache.clear_all();
                self.tray.notify("缓存已清除", "翻译缓存与音频缓存已全部删除。");
            }
            CMD_OPEN_DATA_DIR => open_folder(&self.paths.data),
            CMD_ABOUT => {
                let stats = self.cache.stats();
                let text = format!(
                    "HoverTranslate 1.0.0\n\n绿色单文件悬停翻译工具\n\n快捷键（可在设置中自定义）：\n  {}  翻译鼠标位置\n  {}  翻译选中的文本\n  {}  截图翻译\n  {}  打开设置\n  {}  暂停/恢复\n  {}  退出\n\n数据目录：{}\n翻译缓存：{} 条\n音频缓存：{} 个（{:.1} MB）\n\n截图与 OCR 全部在本地完成；\n仅在缓存未命中时，把识别出的文字发送给你配置的翻译服务。",
                    self.hotkey_label(HotkeyAction::Translate),
                    self.hotkey_label(HotkeyAction::Selection),
                    self.hotkey_label(HotkeyAction::Screenshot),
                    self.hotkey_label(HotkeyAction::Settings),
                    self.hotkey_label(HotkeyAction::Pause),
                    self.hotkey_label(HotkeyAction::Quit),
                    self.paths.data.display(),
                    stats.translation_entries,
                    stats.audio_files,
                    stats.audio_bytes as f64 / (1024.0 * 1024.0)
                );
                self.message_box("关于 HoverTranslate", &text, MB_OK);
            }
            CMD_EXIT => self.quit(),
            _ => {}
        }
    }

    // -- 退出 --------------------------------------------------------------

    fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        self.cancel_current_task();
        self.popup.hide();
        self.close_settings();
        global_hotkeys::unregister_all(self.hwnd);
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_HOVER_POLL);
        }
        self.tray.remove();
        if let Some(bar) = &mut self.bar {
            bar.destroy();
        }
        let _ = self.cache_tx.send(CacheCmd::Shutdown);
        self.cache.save();
        log_info("app", "退出");
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    // -- 辅助 --------------------------------------------------------------

    fn message_box(&self, title: &str, text: &str, flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) {
        let t = wide(title);
        let m = wide(text);
        unsafe {
            MessageBoxW(self.hwnd, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), flags);
        }
    }

    fn confirm(&self, title: &str, text: &str) -> bool {
        let t = wide(title);
        let m = wide(text);
        let result = unsafe {
            MessageBoxW(
                self.hwnd,
                PCWSTR(m.as_ptr()),
                PCWSTR(t.as_ptr()),
                MB_YESNO | MB_ICONQUESTION,
            )
        };
        result == windows::Win32::UI::WindowsAndMessaging::IDYES
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        self.update_tray_tip();
        self.hover.reset();
        if let Some(bar) = &mut self.bar {
            bar.set_paused(self.paused);
        }
        if self.paused {
            self.cancel_current_task();
            self.popup.hide();
        }
        log_info(
            "app",
            if self.paused {
                "已暂停悬停取词"
            } else {
                "已恢复悬停取词"
            },
        );
        // 系统气泡可能被通知中心拦截，改用程序内气泡保证用户看得到状态变化
        if self.paused {
            let resume_key = self.hotkey_label(HotkeyAction::Pause);
            self.show_status(
                "已暂停取词",
                &format!(
                    "悬停不再弹出气泡。\n再按 {} 或点托盘「恢复取词」即可恢复。",
                    resume_key
                ),
                false,
            );
        } else {
            self.show_status(
                "已恢复取词",
                "把鼠标停在英文单词上约 0.25 秒，译文气泡就会出现。",
                false,
            );
        }
    }

    /// 在光标旁弹一个状态气泡，保证状态切换有可见反馈
    fn show_status(&mut self, title: &str, body: &str, pinned: bool) {
        log_info("popup", &format!("显示状态气泡：{}", title));
        let content = PopupContent {
            title: title.to_string(),
            phonetic: String::new(),
            body: body.to_string(),
            footer: "HoverTranslate 状态".to_string(),
            pinned,
            speak_buttons: Vec::new(),
            is_error: false,
        };
        let mut pt = POINT::default();
        let _ = unsafe { GetCursorPos(&mut pt) };
        let anchor = RECT {
            left: pt.x,
            top: pt.y,
            right: pt.x + 1,
            bottom: pt.y + 1,
        };
        self.popup.show(
            content,
            anchor,
            self.popup_max_width_at(pt.x, pt.y),
        );
        self.popup_shown_ms = tick_ms();
    }

    // -- 悬浮控制条 --------------------------------------------------------

    pub fn floating_bar(&self) -> Option<&FloatingBar> {
        self.bar.as_ref()
    }

    pub fn on_bar_mouse_down(&mut self, x: i32, y: i32) {
        let action = match &self.bar {
            Some(bar) => bar.hit_test(x, y),
            None => return,
        };
        log_info("bar", &format!("按下 ({}, {}) → {:?}", x, y, action));
        // 捕获鼠标，避免按下后光标滑出控制条导致抬起事件丢失
        if let Some(bar) = &self.bar {
            floating_bar::capture_mouse(bar);
        }
        if action == BarAction::Drag {
            if let Some(bar) = &mut self.bar {
                floating_bar::begin_drag(bar);
            }
        } else {
            self.bar_pending = Some(action);
        }
    }

    pub fn on_bar_mouse_move(&mut self) {
        if let Some(bar) = &mut self.bar {
            floating_bar::update_drag(bar);
        }
    }

    pub fn on_bar_mouse_up(&mut self) {
        let moved = match &mut self.bar {
            Some(bar) => floating_bar::end_drag(bar),
            None => false,
        };
        log_info(
            "bar",
            &format!("抬起 moved={} pending={:?}", moved, self.bar_pending),
        );
        if moved {
            self.bar_pending = None;
            return;
        }
        match self.bar_pending.take() {
            Some(BarAction::Settings) => self.open_settings(),
            Some(BarAction::TogglePause) => self.toggle_pause(),
            Some(BarAction::Quit) => self.quit(),
            _ => {}
        }
    }

    pub fn on_bar_right_click(&mut self) {
        let cmd = self
            .tray
            .show_menu(
                self.settings.hover_enabled,
                self.settings.privacy_mode,
                self.paused,
                self.await_manual_click,
                self.selection_mode,
                &self.settings.hotkeys,
            )
            .unwrap_or(0);
        if cmd != 0 {
            self.on_tray_command(cmd);
        }
    }

    fn on_already_running(&mut self) {
        self.tray
            .notify("HoverTranslate 已在运行", "程序已经在系统托盘中运行。");
    }

    // 供 UI 模块访问
    pub fn popup_ref(&self) -> Option<&Popup> {
        Some(&self.popup)
    }

    pub fn popup_mut(&mut self) -> Option<&mut Popup> {
        Some(&mut self.popup)
    }

    pub fn settings_form_mut(&mut self) -> Option<&mut SettingsForm> {
        self.settings_form.as_deref_mut()
    }
}

/// 气泡标题是单行文本，过长的选区只显示开头部分
fn truncate_for_title(text: &str) -> String {
    const MAX_TITLE_CHARS: usize = 48;
    if text.chars().count() <= MAX_TITLE_CHARS {
        text.to_string()
    } else {
        let head: String = text.chars().take(MAX_TITLE_CHARS).collect();
        format!("{}…", head.trim_end())
    }
}

fn rect_of(bounds: crate::model::ScreenRect) -> RECT {
    if bounds.is_sane() {
        RECT {
            left: bounds.left,
            top: bounds.top,
            right: bounds.right,
            bottom: bounds.bottom,
        }
    } else {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        RECT {
            left: pt.x - 20,
            top: pt.y - 12,
            right: pt.x + 20,
            bottom: pt.y + 12,
        }
    }
}

fn copy_to_clipboard(text: &str) {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let units = wide(text);
        let bytes = units.len() * 2;
        let mut handle = match GlobalAlloc(GMEM_MOVEABLE, bytes) {
            Ok(h) => h,
            Err(_) => {
                let _ = CloseClipboard();
                return;
            }
        };
        // 分配成功后再清空剪贴板，避免"分配失败还把用户剪贴板清了"
        let _ = EmptyClipboard();
        let ptr = GlobalLock(handle) as *mut u16;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
            let _ = GlobalUnlock(handle);
            match SetClipboardData(13, windows::Win32::Foundation::HANDLE(handle.0)) {
                Ok(_) => handle = Default::default(), // 成功后句柄由系统接管
                Err(_) => {}
            }
        }
        // 未被系统接管的句柄（分配后锁定失败/放置失败）必须释放
        if !handle.is_invalid() {
            let _ = GlobalFree(handle);
        }
        let _ = CloseClipboard();
    }
}

fn open_folder(path: &std::path::Path) {
    let target = wide_path(path);
    let verb = wide("open");
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

// ---------------------------------------------------------------------------
// 工作线程
// ---------------------------------------------------------------------------

fn spawn_capture_worker(hwnd: HWND) -> Sender<CaptureJob> {
    let (tx, rx) = channel::<CaptureJob>();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("ht-capture".into())
        .spawn(move || {
            let _com = ComGuard::mta();
            let _ro = crate::platform::com::RoGuard::mta();
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            while let Ok(job) = rx.recv() {
                if job.ctl.is_cancelled() {
                    continue;
                }
                let context = CaptureContext {
                    ocr_languages: job.ocr_languages.clone(),
                };
                // 单次取词即使出现意外也不能让线程退出，否则之后再也取不到词
                let captured = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match job.mode {
                        CaptureMode::Selection => {
                            crate::capture::capture_selection(job.x, job.y, job.ctl.flag())
                        }
                        CaptureMode::Screenshot(rect) => crate::capture::capture_screenshot(
                            rect,
                            &job.config,
                            &context,
                            job.ctl.flag(),
                        ),
                        CaptureMode::Word => crate::capture::capture_at(
                            job.x,
                            job.y,
                            &job.config,
                            &context,
                            job.ctl.flag(),
                        ),
                    }
                }));
                let result = match captured {
                    Ok(r) => r,
                    Err(_) => {
                        log_error("capture", "取词过程出现异常，已跳过本次（详见 panic 日志）");
                        continue;
                    }
                };
                let outcome = CaptureOutcome {
                    request_id: job.request_id,
                    result,
                };
                post_payload(hwnd, WM_APP_CAPTURE_DONE, job.request_id, outcome);
            }
        })
        .ok();
    tx
}

fn spawn_net_worker(hwnd: HWND) -> Sender<NetJob> {
    let (tx, rx) = channel::<NetJob>();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("ht-network".into())
        .spawn(move || {
            let _com = ComGuard::mta();
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let rx: Receiver<NetJob> = rx;
            while let Ok(job) = rx.recv() {
                match job {
                    NetJob::Translate {
                        request_id,
                        ctl,
                        capture,
                        options,
                        api_key,
                    } => {
                        if ctl.is_cancelled() {
                            continue;
                        }
                        log_info("translate", "开始请求翻译服务");
                        let started = tick_ms();
                        let word = capture.word.clone();
                        let result = service::translate_capture(
                            &capture,
                            &options,
                            api_key.as_deref(),
                            &ctl,
                        );
                        log_info(
                            "translate",
                            &format!(
                                "翻译请求结束，耗时 {}ms，结果={}",
                                tick_ms().saturating_sub(started),
                                if result.is_ok() { "成功" } else { "失败" }
                            ),
                        );
                        if ctl.is_cancelled() {
                            continue;
                        }
                        post_payload(
                            hwnd,
                            WM_APP_TRANSLATE_DONE,
                            request_id,
                            TranslateOutcome {
                                request_id,
                                word,
                                result,
                            },
                        );
                    }
                }
            }
        })
        .ok();
    tx
}

/// 发音下载专用线程：与翻译队列分离，
/// 一次发音下载失败不会拖慢后续翻译请求。
fn spawn_audio_worker(hwnd: HWND) -> Sender<AudioJob> {
    let (tx, rx) = channel::<AudioJob>();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("ht-audio".into())
        .spawn(move || {
            let _com = ComGuard::mta();
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let rx: Receiver<AudioJob> = rx;
            while let Ok(job) = rx.recv() {
                let AudioJob {
                    request_id,
                    ctl,
                    urls,
                    cache_key,
                    audio_dir,
                    cache_enabled,
                    privacy_mode,
                } = job;
                let outcome = download_audio(
                    request_id,
                    &ctl,
                    &urls,
                    &cache_key,
                    &audio_dir,
                    cache_enabled,
                    privacy_mode,
                );
                post_payload(hwnd, WM_APP_AUDIO_DONE, request_id, outcome);
            }
        })
        .ok();
    tx
}

fn spawn_speech_worker(hwnd: HWND) -> Sender<SpeechJob> {
    let (tx, rx) = channel::<SpeechJob>();
    let hwnd_raw = hwnd.0 as isize;
    std::thread::Builder::new()
        .name("ht-speech".into())
        .spawn(move || {
            let _com = ComGuard::sta();
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let mut engine = SpeechEngine::new();
            // 当前播放的取消令牌：新任务到达时置位，打断上一段尚未播完的音频，
            // 保证连续点击发音按钮时新发音立即开始
            let mut current_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            while let Ok(job) = rx.recv() {
                current_cancel.store(true, std::sync::atomic::Ordering::Release);
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                current_cancel = cancel.clone();
                match job {
                    SpeechJob::File {
                        request_id,
                        path,
                        temporary,
                        volume,
                        text,
                    } => {
                        let outcome = engine.play_file(&path, volume, &cancel);
                        let error = match outcome {
                            SpeechOutcome::Failed(e) => Some(e),
                            // 音频文件放不出来时退回系统语音，避免「点了完全没声音」
                            SpeechOutcome::NeedFallback(_) if !text.trim().is_empty() => {
                                match engine.speak_system(&text, volume) {
                                    SpeechOutcome::Failed(e) => Some(e),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        post_payload(
                            hwnd,
                            WM_APP_SPEECH_DONE,
                            request_id,
                            SpeechDone {
                                temporary_path: if temporary { Some(path) } else { None },
                                error,
                            },
                        );
                    }
                    SpeechJob::System {
                        request_id,
                        text,
                        volume,
                    } => {
                        let outcome = engine.speak_system(&text, volume);
                        let error = match outcome {
                            SpeechOutcome::Failed(e) => Some(e),
                            _ => None,
                        };
                        post_payload(
                            hwnd,
                            WM_APP_SPEECH_DONE,
                            request_id,
                            SpeechDone {
                                temporary_path: None,
                                error,
                            },
                        );
                    }
                }
            }
            engine.stop();
        })
        .ok();
    tx
}

/// 依次尝试候选发音地址，返回第一个下载成功的音频文件
fn download_audio(
    request_id: u64,
    ctl: &TaskControl,
    urls: &[String],
    cache_key: &str,
    audio_dir: &std::path::Path,
    cache_enabled: bool,
    privacy_mode: bool,
) -> AudioOutcome {
    let fail = |error: String| AudioOutcome {
        request_id,
        path: None,
        temporary: false,
        error: Some(error),
    };

    if urls.is_empty() {
        return fail("没有可用的发音地址".into());
    }

    let mut last_error = String::from("没有可用的发音地址");
    for (index, url) in urls.iter().enumerate() {
        match fetch_audio(url, ctl) {
            Ok((body, ext)) => {
                let path = match save_audio(&body, ext, cache_key, audio_dir) {
                    Ok(p) => p,
                    Err(e) => return fail(e),
                };

                return AudioOutcome {
                    request_id,
                    path: Some(path),
                    temporary: privacy_mode || !cache_enabled,
                    error: None,
                };
            }
            Err(e) => {
                // 不记录完整地址（其中包含取到的词），只记录序号与失败原因
                log_warn(
                    "speech",
                    &format!("第 {} 个发音地址不可用：{}", index + 1, e),
                );
                last_error = e;
            }
        }
    }

    fail(last_error)
}

/// 把音频写入程序自己的数据目录。
///
/// 不再优先使用系统临时目录：进程被降权（低完整性级别）时 `%TEMP%` 不可写，
/// 会导致「写入音频失败：系统找不到指定的路径」。数据目录始终可写，
/// 隐私模式下播放完即删除，不会留下痕迹。
fn save_audio(
    body: &[u8],
    ext: &str,
    cache_key: &str,
    audio_dir: &std::path::Path,
) -> Result<PathBuf, String> {
    let file_name = format!("{}.{}", cache_key, ext);

    if let Err(e) = std::fs::create_dir_all(audio_dir) {
        log_warn("speech", &format!("创建音频目录失败：{}", e));
    }
    let primary = audio_dir.join(&file_name);
    match write_file_atomic(&primary, body) {
        Ok(()) => Ok(primary),
        Err(e) => {
            log_warn("speech", &format!("写入音频目录失败，改用临时目录：{}", e));
            let mut dir = std::env::temp_dir();
            dir.push("HoverTranslate");
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return Err(format!("写入音频失败：{}", e));
            }
            let fallback = dir.join(&file_name);
            write_file_atomic(&fallback, body).map_err(|e| format!("写入音频失败：{}", e))?;
            Ok(fallback)
        }
    }
}

/// 下载并校验单个音频地址，返回音频内容与扩展名
fn fetch_audio(url: &str, ctl: &TaskControl) -> Result<(Vec<u8>, &'static str), String> {
    let http_req = HttpRequest {
        method: "GET",
        url: url.to_string(),
        headers: vec![("Accept".into(), "audio/mpeg,audio/*;q=0.9,*/*;q=0.5".into())],
        body: None,
        timeout_ms: 12_000,
    };
    let resp = request(&http_req, 3 * 1024 * 1024, ctl.flag()).map_err(|e| e.to_string())?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("HTTP {}", resp.status));
    }
    let content_type = resp.content_type.to_ascii_lowercase();
    if !content_type.is_empty()
        && !content_type.starts_with("audio")
        && !content_type.contains("octet-stream")
        && !content_type.contains("mpeg")
    {
        return Err(format!("内容类型不支持：{}", content_type));
    }
    if resp.body.len() < 512 {
        return Err("音频内容过小".into());
    }

    let lower = url.to_ascii_lowercase();
    let ext = if lower.contains(".wav") {
        "wav"
    } else if lower.contains(".m4a") {
        "m4a"
    } else {
        "mp3"
    };

    Ok((resp.body, ext))
}

// ---------------------------------------------------------------------------
// 窗口过程与启动
// ---------------------------------------------------------------------------

extern "system" fn main_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TIMER_HOVER_POLL {
                with_app(|app| app.on_hover_poll());
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            with_app(|app| match id {
                HOTKEY_TRANSLATE => {
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        app.trigger_capture(pt.x, pt.y, true);
                    }
                }
                HOTKEY_SETTINGS => app.open_settings(),
                HOTKEY_SELECTION => app.trigger_selection_capture(true),
                HOTKEY_SCREENSHOT => app.start_screenshot_translation(),
                HOTKEY_QUIT => app.quit(),
                HOTKEY_PAUSE => app.toggle_pause(),
                _ => {}
            });
            LRESULT(0)
        }
        WM_APP_TRAY => {
            with_app(|app| app.on_tray_message(lparam));
            LRESULT(0)
        }
        WM_APP_CAPTURE_DONE => {
            let Some(outcome) = (unsafe { take_payload::<CaptureOutcome>(lparam) }) else {
                return LRESULT(0);
            };
            with_app(|app| app.on_capture_done(outcome));
            LRESULT(0)
        }
        WM_APP_TRANSLATE_DONE => {
            let Some(outcome) = (unsafe { take_payload::<TranslateOutcome>(lparam) }) else {
                return LRESULT(0);
            };
            with_app(|app| app.on_translate_done(outcome));
            LRESULT(0)
        }
        WM_APP_AUDIO_DONE => {
            let Some(outcome) = (unsafe { take_payload::<AudioOutcome>(lparam) }) else {
                return LRESULT(0);
            };
            with_app(|app| app.on_audio_done(outcome));
            LRESULT(0)
        }
        WM_APP_SPEECH_DONE => {
            let Some(done) = (unsafe { take_payload::<SpeechDone>(lparam) }) else {
                return LRESULT(0);
            };
            with_app(|app| app.on_speech_done(done));
            LRESULT(0)
        }
        WM_APP_ALREADY_RUNNING => {
            with_app(|app| app.on_already_running());
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn register_main_class(hinst: HINSTANCE) -> bool {
    unsafe {
        let class = wide(MAIN_WINDOW_CLASS);
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(main_wndproc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc) != 0
    }
}

pub fn run() {
    dpi::set_process_dpi_awareness();

    // 崩溃时写入日志，便于排查（正常路径不依赖 panic）
    std::panic::set_hook(Box::new(|info| {
        log_error("panic", &format!("{}", info));
    }));

    // 调试开关：允许并行第二个实例（用于在已有实例运行时验证界面行为）
    let allow_second = std::env::args().any(|a| a == "--allow-second");
    let mutex_guard = if allow_second {
        None
    } else {
        if single_instance::is_running() {
            single_instance::notify_existing_instance();
            return;
        }
        match single_instance::acquire() {
            InstanceState::First(guard) => Some(guard),
            InstanceState::AlreadyRunning => {
                single_instance::notify_existing_instance();
                return;
            }
        }
    };
    let _ = &mutex_guard;

    let paths = match portable_paths::resolve() {
        Ok(p) => p,
        Err(e) => {
            let t = wide("HoverTranslate");
            let m = wide(&format!("无法初始化数据目录：{}", e));
            unsafe {
                MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_ICONWARNING | MB_OK);
            }
            return;
        }
    };
    init_log(&paths.data);

    let _com = match ComGuard::sta() {
        Ok(g) => g,
        Err(e) => {
            log_error("app", &e);
            return;
        }
    };

    let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
    if !register_main_class(HINSTANCE(hinst.0)) {
        log_error("app", "注册主窗口类失败");
        return;
    }
    crate::ui::popup_window::register_class();
    crate::ui::settings_window::register_class();
    crate::ui::floating_bar::register_class();
    crate::ui::region_overlay::register_class();

    let hwnd = match unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
            PCWSTR(wide(MAIN_WINDOW_CLASS).as_ptr()),
            PCWSTR(wide("HoverTranslate").as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            HINSTANCE(hinst.0),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            log_error("app", &format!("创建主窗口失败：0x{:08X}", e.code().0 as u32));
            return;
        }
    };
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };

    let settings_store = SettingsStore::new(paths.settings.clone());
    let settings = settings_store.load();

    let app = Box::new(App::new(hwnd, paths, settings, mutex_guard));
    let app_ptr = Box::into_raw(app);
    APP_PTR.with(|c| c.set(app_ptr));
    with_app(|app| app.start());
    // 支持 HoverTranslate.exe --settings 直接打开设置（便于首次配置）
    if std::env::args().any(|a| a == "--settings") {
        with_app(|app| app.open_settings());
    }

    // 消息循环
    let mut msg = MSG::default();
    loop {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 == 0 || ret.0 == -1 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // 清理
    with_app(|app| {
        app.cache.save();
        let _ = app.cache_tx.send(CacheCmd::Shutdown);
    });
}


