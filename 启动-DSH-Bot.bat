@echo off
chcp 65001 >nul
setlocal
set "ROOT=%~dp0"
set "REL=%ROOT%target\release"
set "EXE=%REL%\dsh-bot-desktop.exe"

if not exist "%EXE%" (
    echo Release binary not found, running build-desktop.ps1...
    powershell -ExecutionPolicy Bypass -File "%ROOT%scripts\build-desktop.ps1"
    if errorlevel 1 (
        echo Build failed. Press any key to exit.
        pause >nul
        exit /b 1
    )
)

start "" /D "%REL%" "%EXE%"
