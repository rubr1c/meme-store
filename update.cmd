@echo off
rem Installs the newest release build over the installed Meme Store, then starts it.
rem Double-click it, or from a sandboxed shell: explorer.exe update.cmd
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\update.ps1"
if errorlevel 1 (
  echo.
  echo Update failed. See %APPDATA%\com.memestore.desktop\update.log
  pause
)
