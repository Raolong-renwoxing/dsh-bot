---
description: dsh-bot 项目开发后自动验证并打包 Release 桌面端
---

# 项目规则（dsh-bot）

## 每次改完代码后自动打包

在本项目（`e:\dsh-bot`）完成任何代码修改后，主动执行以下验证与打包流程（无需等用户再次提醒）：

1. **验证**
   - Rust 核心单元测试（注意将 `TMP`/`TEMP` 指向 `e:\dsh-bot\target\tmp`，并将 `~/.cargo/bin` 与 MinGW 加入 `PATH`）：
     ```powershell
     $TmpDir = "e:\dsh-bot\target\tmp"
     New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
     $env:TMP = $TmpDir
     $env:TEMP = $TmpDir
     $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:USERPROFILE\sdk\winlibs\mingw64\bin;$env:PATH"
     cargo test -p dsh-bot-core --lib
     ```
   - 前端类型检查：
     ```powershell
     pnpm exec tsc --noEmit
     ```
2. **自动打包 Release 桌面端**
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts/build-desktop.ps1
   ```
   确认产出 `target\release\dsh-bot-desktop.exe` 与 `target\release\WebView2Loader.dll`。

3. **运行中实例处理**
   - 如果 `scripts/build-desktop.ps1` 提示 `dsh-bot-desktop` 正在运行（并输出 PID），**不要擅自强杀进程**；直接告知用户先从系统托盘右键退出 DSH Bot，再重新执行打包。
