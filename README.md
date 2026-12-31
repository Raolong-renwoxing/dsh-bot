# ChaoBot

ChaoBot 是 Windows 原生桌面助手。GPUI 主窗口和 Win32 快捷输入共用本机 Rust 服务，支持任务会话、审批、例行任务、企业微信和 DSH Desktop 桥接。关闭主窗口后，后台仍可接收消息和跟踪任务。

[下一步开发计划](docs/DEVELOPMENT_PLAN.md)列出了例行任务自动执行的开发顺序和逐项验收标准。

## 构建与启动

使用 Windows x64、PowerShell、Git、Rust GNU 工具链、MinGW-w64 和系统 D3DCompiler_47。确保 `gcc`、`windres` 在 PATH 中。在仓库根目录运行以下命令。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'
.\scripts\build-native.ps1
.\target\ChaoBot.exe
```

分发时只需复制 `target/ChaoBot.exe`。首次启动后在设置中配置模型和工作目录。详见[程序与快捷键](desktop/native/README.md)和[构建与验证](desktop/README.md)。

## 主对话与工作目录

主对话使用内嵌的 [ZeroClaw Agent 内核](docs/ZEROCLAW_AGENT.md)。无需单独安装或启动 ZeroClaw。自然语言派单需要模型支持原生工具调用。桌面和企业微信分别保留上下文，企业微信按机器人、聊天和发送人隔离。升级前缺少归属信息的旧消息仍在历史记录中，第一次派单请说清工作目录。

从主对话或企业微信派单时，ChaoBot 先列出工作目录、会话和任务原文。回复「确认」后才会发给 DSH，回复「取消」或发送其他消息则作废，10 分钟后自动过期。

| 目的 | 示例 |
| --- | --- |
| 确定当前目录 | `/sessions rods-etl` |
| 派发新任务 | `在 rods-etl 跑一下单测`，核对后回复 `确认` |
| 新建独立会话 | `在这个目录新建一个会话，检查最近代码有没有更新` |
| 继续刚才的会话 | `继续原会话，列出测试结果` |
| 放弃待确认的选择 | `取消` |

目录同名时请给出完整路径。模型无法确认目标时会停止派发。取消待确认的选择不会终止已在 DSH 运行的任务。

## 代码结构

| 路径 | 职责 |
| --- | --- |
| [desktop/resident](desktop/resident) | 启动器、Win32 托盘、通知、命名管道和本机 API |
| [desktop/native](desktop/native) | GPUI 聊天、任务、设置、内置图标及 D3D11 渲染补丁 |
| [desktop/quick](desktop/quick) | Win32 快捷输入与发送回执 |
| [desktop/native-common](desktop/native-common) | 原生编辑器、单实例、后台连接和会话快照 |
| [主 Agent](desktop/resident/src/backend/llm/agent.rs) | 上游内核、工具权限、模型与记忆适配 |
| [crates](crates) | 兼容已有模型协议、会话与记忆数据库的本地模块 |
| [packages/dsh-desktop-bridge](packages/dsh-desktop-bridge) | 随后端嵌入的 DSH Desktop 插件，由 DSH 加载 |
| [scripts](scripts) | 原生构建和隔离回归测试 |

## 数据与恢复

后台监听 `127.0.0.1:8787`。默认数据目录由 Windows 的本地应用数据路径决定，可用 `--data-dir` 指定。配置、聊天记录和数据库属于本地数据，请勿提交。切换数据目录前先从托盘退出后台。

中断任务请按[任务恢复说明](docs/AGENT_EXECUTION.md)核对。真实模型、企业微信和 DSH Desktop 的联调步骤见[集成验收](docs/TEST_PROMPTS.md)。

## 许可

保留上游 [MIT](LICENSE-MIT)、[Apache-2.0](LICENSE-APACHE) 和 [NOTICE](NOTICE)。图标许可见 [Lucide](desktop/native/assets/LUCIDE-LICENSE.txt)。
