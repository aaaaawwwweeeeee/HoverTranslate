//! HoverTranslate：基于 Rust 的 Windows 绿色单文件悬停翻译工具。

#![windows_subsystem = "windows"]
#![allow(clippy::too_many_arguments)]
#![allow(non_snake_case)]

mod app;
mod bootstrap;
mod cache;
mod capture;
mod input;
mod lang_detect;
mod messages;
mod model;
mod platform;
mod selftest;
mod security;
mod settings;
mod speech;
mod task;
mod translation;
mod ui;
mod util;

fn main() {
    // 自检模式：HoverTranslate.exe --selftest
    if std::env::args().any(|a| a == "--selftest") {
        std::process::exit(selftest::run());
    }
    app::run();
}
