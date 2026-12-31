# ChaoBot

ChaoBot 是 Windows 和 macOS 桌面助手。两个平台使用相同的 Rust 后台、ZeroClaw 主控、企业微信和 DSH Desktop 桥接。

## 下载安装

从 [GitHub Releases](https://github.com/Raolong-renwoxing/dsh-bot/releases) 选择对应平台的文件，无需安装 Rust 或 Node.js。

- Windows x64 下载 `ChaoBot.exe`，双击运行。关闭窗口后可从托盘恢复。
- macOS 13 及以上下载 `ChaoBot-macOS-universal.zip`，解压后将 `ChaoBot.app` 拖到「应用程序」，双击打开。支持 Apple 芯片和 Intel。应用使用本地签名，尚未经过 Apple 公证，系统可能限制首次启动。退出应用会一同关闭本机后台。

首次使用请进入设置配置模型。需要派单时，在 DSH Desktop 中启用同批发布的桥接插件。Mac 原生窗口提供主对话、最近 100 条消息、任务状态、审批与连接设置。Windows 保留 GPUI 主窗口、托盘和快捷输入。

[下一步开发计划](docs/DEVELOPMENT_PLAN.md)列出了例行任务自动执行的开发顺序和逐项验收标准。

## 构建与启动

macOS 开发机需安装 Xcode 和 Rust，运行 `rustup target add aarch64-apple-darwin x86_64-apple-darwin` 和 `bash scripts/build-macos.sh` 生成通用应用压缩包。

Windows 构建使用 Windows x64、PowerShell、Git、Rust GNU 工具链、MinGW-w64 和系统 D3DCompiler_47。确保 `gcc`、`windres` 在 PATH 中。在仓库根目录运行以下命令。

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
$env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'
.\scripts\build-native.ps1
.\target\ChaoBot.exe
```

分发时只需复制 `target/ChaoBot.exe`。首次启动后在设置中配置模型和工作目录。详见[程序与快捷键](desktop/native/README.md)和[构建与验证](desktop/README.md)。

## 主对话与工作目录

主对话使用内嵌的 [ZeroClaw Agent 内核](docs/ZEROCLAW_AGENT.md)。无需单独安装或启动 ZeroClaw。自然语言派单需要模型支持原生工具调用。在「设置 → 企业微信」填写自己的 UserID，启用机器人和「与我的企微私聊共享主对话」，保存后即可在手机接续电脑上的新对话。首次使用请说清工作目录。之后可以直接说「帮我整理一下昨天的改动」或「刚才那件事进展如何」。

- 同一机器人和成员的私聊与桌面共用新消息、记忆、目录焦点和任务状态。群聊独立。空白或 `*` 白名单无法启用共享。更换账号会切换上下文。原历史在电脑上保留，不会自动发送给新账号。
- 新建和续接都会先显示执行方案。核对目录、会话、完整指令和参数后，在 5 分钟内回复卡片上的 `确认 确认码`。多目录时回复 `确认 确认码 序号`。单独回复「确认」或数字不会派单。修改要求后请用新卡片，方案过长时请缩短重提。
- 高风险本机命令有独立审批单。手机发送「待审批」可查看命令、路径和影响，再按卡片上的确认码批准或拒绝。单独回复「同意」、语音和群消息不会放行。DSH 自己的权限请求仍在 DSH 桌面端处理。
- 「DSH 已受理」表示已收到请求，确认该请求进入执行轮次后才显示「DSH 执行中」。停止本机跟踪后请到 DSH 核对远端状态。任务完成、失败或需要操作时会提醒。长结果可在原私聊发送「结果」分页查看。

| 目的 | 示例 |
| --- | --- |
| 确定当前目录 | `/sessions rods-etl` |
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
