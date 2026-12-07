@echo off
chcp 65001 >nul
echo 正在移除本目录下 exe 的“来自网络”标记（可避免 SmartScreen 拦截）...
powershell -NoProfile -Command "Get-ChildItem -Path '%~dp0' -Filter *.exe | Unblock-File; Write-Output '完成'"
echo.
echo 如果仍然提示“Windows 已保护你的电脑”：
echo   点击“更多信息” → “仍要运行” 即可，只需一次。
echo.
echo 说明：本程序未做数字签名，Windows 对“从网络下载”的未签名程序会默认拦截。
pause
