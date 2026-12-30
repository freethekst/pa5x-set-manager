@echo off
rem Starts the desktop app in development mode inside the MSVC build environment.
rem (Rust can't locate the MSVC linker on its own on some PCs; see CONTRIBUTING.md.)
set "PATH=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer;%PATH%"
call "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
cd /d "%~dp0app" && npm run tauri dev
