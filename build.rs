use std::path::{Path, PathBuf};
use std::process::Command;

/// 编译 Windows 资源（图标、版本信息、应用程序清单）并链接进 EXE。
///
/// - MSVC 工具链使用 `rc.exe`
/// - GNU 工具链使用 `windres`
///
/// 找不到资源编译器时只打印警告，不影响编译（只是没有图标和清单）。
fn main() {
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if !cfg!(target_os = "windows") {
        return;
    }

    if target_env == "msvc" {
        build_msvc(&manifest_dir, &out_dir);
    } else {
        build_gnu(&manifest_dir, &out_dir);
    }
}

fn build_msvc(manifest_dir: &Path, out_dir: &Path) {
    let res = out_dir.join("app.res");
    let status = Command::new("rc.exe")
        .current_dir(manifest_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg("app.rc")
        .status();
    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg={}", res.display());
        }
        _ => println!("cargo:warning=未找到 rc.exe，跳过资源嵌入（无图标/清单）"),
    }
}

fn build_gnu(manifest_dir: &Path, out_dir: &Path) {
    let obj = out_dir.join("app_res.o");
    let candidates = ["windres", "x86_64-w64-mingw32-windres"];
    for tool in candidates {
        let status = Command::new(tool)
            .current_dir(manifest_dir)
            .arg("-I")
            .arg(".")
            // app.rc 是 UTF-8（无 BOM），显式声明代码页避免中文描述变乱码
            .arg("-c")
            .arg("65001")
            .arg("app.rc")
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj)
            .status();
        match status {
            Ok(s) if s.success() => {
                println!("cargo:rustc-link-arg={}", obj.display());
                return;
            }
            _ => continue,
        }
    }
    println!("cargo:warning=未找到 windres，跳过资源嵌入（无图标/清单）");
}
