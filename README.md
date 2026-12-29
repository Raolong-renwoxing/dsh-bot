# ChaoBot

ChaoBot 是 Windows 原生桌面助手。GPUI 主窗口和 Win32 快捷输入共用本机 Rust 服务，支持任务会话、审批、例行任务、企业微信和 DSH Desktop 桥接。关闭主窗口后，后台仍可接收消息和跟踪任务。

## 构建与启动

使用 Windows x64、PowerShell、Git、Rust GNU 工具链、MinGW-w64 和系统 D3DCompiler_47。确保 `gcc`、`windres` 在 PATH 中。在仓库根目录运行以下命令。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'
.\scripts\build-native.ps1
.\target\native-bundle\ChaoBot.exe
```

完整程序在 `target/native-bundle`。分发时复制整个目录。首次启动后在设置中配置模型和工作目录。详见[程序与快捷键](desktop/native/README.md)和[构建与验证](desktop/README.md)。

## 代码结构

| 路径 | 职责 |
| --- | --- |
| [desktop/resident](desktop/resident) | 启动器、Win32 托盘、通知、命名管道和本机 API |
| [desktop/native](desktop/native) | GPUI 聊天、任务、设置、内置图标及 D3D11 渲染补丁 |
| [desktop/quick](desktop/quick) | Win32 快捷输入与发送回执 |
| [desktop/native-common](desktop/native-common) | 原生编辑器、单实例、后台连接和会话快照 |
| [crates](crates) | 内嵌的 ZeroClaw API、模型、工具解析、记忆和会话模块 |
| [packages/dsh-desktop-bridge](packages/dsh-desktop-bridge) | 随后端嵌入的 DSH Desktop 插件，由 DSH 加载 |
| [scripts](scripts) | 原生构建和隔离回归测试 |

## 数据与恢复

后台监听 `127.0.0.1:8787`。默认数据目录由 Windows 的本地应用数据路径决定，可用 `--data-dir` 指定。配置、聊天记录和数据库属于本地数据，请勿提交。切换数据目录前先从托盘退出后台。

中断任务请按[任务恢复说明](docs/AGENT_EXECUTION.md)核对。真实模型、企业微信和 DSH Desktop 的联调步骤见[集成验收](docs/TEST_PROMPTS.md)。

## 许可

保留上游 [MIT](LICENSE-MIT)、[Apache-2.0](LICENSE-APACHE) 和 [NOTICE](NOTICE)。图标许可见 [Lucide](desktop/native/assets/LUCIDE-LICENSE.txt)。
