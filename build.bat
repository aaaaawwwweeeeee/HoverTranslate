@echo off
chcp 65001 >nul
setlocal

echo ============================================
echo  HoverTranslate 构建脚本
echo ============================================

where cargo >nul 2>nul
if errorlevel 1 (
    echo [错误] 未找到 cargo，请先安装 Rust：https://rustup.rs
    pause
    exit /b 1
)

echo [1/3] 编译 release 版本...
cargo build --release
if errorlevel 1 (
    echo [错误] 编译失败
    pause
    exit /b 1
)

set SRC=target\release\HoverTranslate.exe
if not exist "%SRC%" (
    set SRC=target\x86_64-pc-windows-gnu\release\HoverTranslate.exe
)
if not exist "%SRC%" (
    echo [错误] 未找到编译产物
    pause
    exit /b 1
)

echo [2/3] 复制到 dist\ ...
if not exist dist mkdir dist
copy /y "%SRC%" dist\HoverTranslate.exe >nul

echo [3/3] 计算 SHA256 ...
certutil -hashfile dist\HoverTranslate.exe SHA256 | findstr /v ":"

echo.
echo 完成：dist\HoverTranslate.exe
echo 提示：首次运行会在 EXE 同级创建 Data 目录保存设置与缓存。
pause
