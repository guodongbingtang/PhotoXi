@echo off
setlocal
chcp 65001 >nul
title PhotoXi 开发测试
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\start-dev.ps1" %*
set "PHOTOCRAFT_START_EXIT=%ERRORLEVEL%"
if "%PHOTOCRAFT_START_EXIT%"=="0" exit /b 0
echo.
echo 启动未完成，请查看上面的报错和日志路径。
if not "%PHOTOCRAFT_NO_PAUSE%"=="1" pause
exit /b %PHOTOCRAFT_START_EXIT%
