@echo off
chcp 65001 >nul
setlocal

echo ==================================================
echo   ChaoBot - 本地随叫随到的 AI 工程主管 (Windows)
echo ==================================================

if exist "target\release\chaobot.exe" (
    echo [ChaoBot] 启动 release 版本常驻服务...
    "target\release\chaobot.exe" daemon
) else (
    echo [ChaoBot] 未发现 release 二进制，使用 cargo run 启动...
    cargo run --bin chaobot -- daemon
)

endlocal
