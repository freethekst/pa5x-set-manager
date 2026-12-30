@echo off
rem Runs cargo inside the MSVC build environment.
rem For PCs where the Rust toolchain can't locate link.exe by itself (see CONTRIBUTING.md).
rem Usage:  .\cargo.cmd test --workspace      .\cargo.cmd build -p pa5x-app
rem vcvars64 calls vswhere.exe by name; put its folder on PATH so it doesn't print an error.
set "PATH=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer;%PATH%"
call "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
cargo %*
