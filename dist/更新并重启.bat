@echo off
chcp 65001 >nul
cd /d "%~dp0"
title HoverTranslate 更新

echo 正在关闭已运行的版本...
taskkill /F /IM HoverTranslate.exe >nul 2>&1
taskkill /F /IM HoverTranslate.fix20.exe >nul 2>&1

set /a tries=0
:wait
set /a tries+=1
if %tries% GTR 15 goto giveup
tasklist 2>nul | find /i "HoverTranslate" >nul
if not errorlevel 1 (
    timeout /t 1 >nul
    goto wait
)

set NEWFILE=
if exist "HoverTranslate.fix20.exe" set NEWFILE=HoverTranslate.fix20.exe

if not defined NEWFILE (
    echo 未找到待更新的文件，可能已经更新过了。
    goto launch
)

echo 正在替换程序文件...
move /y "%NEWFILE%" "HoverTranslate.exe" >nul
if errorlevel 1 (
    echo 替换失败：文件可能仍被占用。
    echo 请先在托盘图标上右键选择「退出」，再运行本脚本。
    pause
    exit /b 1
)

if exist "HoverTranslate.fix20.exe" del /f /q "HoverTranslate.fix20.exe" >nul 2>&1

:launch
echo 启动新版 HoverTranslate...
start "" "HoverTranslate.exe"
echo.
echo 完成。右下角托盘区应能看到蓝色 T 图标。
echo 提示：若日志提示「进程被降权」，说明 EXE 带了低完整性标签，
echo       请运行：icacls "%~dp0HoverTranslate.exe" /setintegritylevel M
timeout /t 2 >nul
exit /b 0

:giveup
echo 旧版本仍在运行，无法结束（可能以管理员权限运行）。
echo 请在托盘图标上右键选择「退出」（或按 Ctrl+Alt+Q），然后重新运行本脚本。
pause
exit /b 1
