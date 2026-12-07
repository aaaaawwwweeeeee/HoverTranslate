//! 自检模式（`HoverTranslate.exe --selftest`）。
//!
//! 用于排查环境问题：OCR 语言、局部截图、OCR 识别、翻译接口连通性。
//! 结果写入 `Data/logs/selftest.log`，便于用户反馈问题。

use std::io::Write;

use crate::platform::com::{ComGuard, RoGuard};

pub fn run() -> i32 {
    let paths = match crate::bootstrap::portable_paths::resolve() {
        Ok(p) => p,
        Err(e) => return report(&format!("数据目录初始化失败：{}", e)),
    };
    crate::util::init_log(&paths.data);

    let log_path = paths.logs_dir.join("selftest.log");
    let mut out = String::new();
    out.push_str(&format!("HoverTranslate 自检 {}\n", crate::util::local_time_string()));
    out.push_str(&format!("数据目录：{}\n", paths.data.display()));
    out.push_str(&format!("程序：{}\n", paths.exe.display()));

    let _com = ComGuard::mta();
    let _ro = RoGuard::mta();

    // OCR 语言
    let languages = crate::capture::ocr_provider::available_languages();
    out.push_str(&format!("OCR 语言：{:?}\n", languages));

    // 屏幕尺寸
    let (sw, sh) = unsafe {
        (
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
            ),
            windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
            ),
        )
    };
    out.push_str(&format!("屏幕（物理像素）：{}x{}\n", sw, sh));

    // 鼠标位置
    let mut pt = windows::Win32::Foundation::POINT::default();
    let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) };
    out.push_str(&format!("鼠标位置：({}, {})\n", pt.x, pt.y));

    // 局部截图 + OCR
    let rect = crate::model::ScreenRect::new(pt.x - 200, pt.y - 70, pt.x + 200, pt.y + 150);
    match crate::capture::screen_capturer::capture_region(rect) {
        Ok(image) => {
            out.push_str(&format!(
                "截图：{}x{}，首像素 BGRA={:?}，空白判定={}\n",
                image.width,
                image.height,
                &image.bgra[..4.min(image.bgra.len())],
                image.looks_blank()
            ));
            let lang = crate::capture::ocr_provider::pick_language("en", &languages);
            out.push_str(&format!("选择 OCR 语言：{:?}\n", lang));
            if let Some(lang) = lang {
                let started = crate::util::tick_ms();
                let result = crate::capture::ocr_provider::capture_at(
                    pt.x,
                    pt.y,
                    rect.width() as u32,
                    rect.height() as u32,
                    &lang,
                    48,
                );
                out.push_str(&format!(
                    "OCR 耗时 {}ms，结果：{:?}\n",
                    crate::util::tick_ms().saturating_sub(started),
                    result.as_ref().map(|r| (r.word.clone(), r.sentence.clone(), r.word_bounds))
                ));
            }
        }
        Err(e) => out.push_str(&format!("截图失败：{}\n", e)),
    }

    // UIA
    let uia = crate::capture::uia_provider::capture_at(pt.x, pt.y, 48);
    out.push_str(&format!(
        "UIA 结果：{:?}\n",
        uia.as_ref().map(|r| (r.word.clone(), r.sentence.clone()))
    ));

    let mut f = match std::fs::File::create(&log_path) {
        Ok(f) => f,
        Err(_) => return 1,
    };
    let _ = f.write_all(out.as_bytes());
    let _ = f.write_all(b"\n");
    0
}

fn report(message: &str) -> i32 {
    let path = std::env::temp_dir().join("HoverTranslate-selftest-error.txt");
    let _ = std::fs::write(path, message);
    1
}
