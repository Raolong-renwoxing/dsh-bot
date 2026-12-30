# ChaoBot Windows 原生版

双击 `ChaoBot.exe`。首次使用时，在设置里配置模型和工作目录。需要接入企业微信或 DSH Desktop 时，再配置相应连接。

| 入口 | 功能 |
| --- | --- |
| `ChaoBot.exe` | 打开 GPUI 主窗口，启动本机后台和系统托盘。Enter 发送，Shift+Enter 换行，Ctrl+K 打开命令面板 |
| `ChaoBot.exe --quick` | 打开 Win32 快捷输入。Ctrl+Enter 发送给主管家，Enter 换行 |

主窗口可以切换会话、查看任务和变更、处理审批、管理例行任务。重复启动会唤醒现有窗口。托盘可打开主窗口、快捷输入或待审批会话。托盘不可用时可重新运行启动器。

关闭主窗口后，后台继续运行并在内存中保留会话草稿。快捷输入的草稿仅保留在当前窗口。退出后台前请保存重要草稿并确认任务已结束。若发送结果不明，请先核对原会话再决定是否重发。

## 命令行

在程序所在目录打开 PowerShell。以下命令按需单独执行。

```powershell
.\ChaoBot.exe --quick
.\ChaoBot.exe --session t-105
.\ChaoBot.exe --open-approvals
.\ChaoBot.exe --close-window
.\ChaoBot.exe --quit
```

本机服务使用 `127.0.0.1:8787`。切换版本或数据目录前，请从托盘退出正在运行的后台。若使用 `--data-dir` 指定目录，对同一后台的后续命令也要带上该参数。

## 渲染

默认使用 Windows 自带的 D3D11 WARP。若希望减少大窗口持续滚动时的 CPU 占用，可关闭主窗口，在 PowerShell 中运行以下命令尝试显卡渲染。

```powershell
$env:CHAOBOT_RENDERER = 'gpu'
.\ChaoBot.exe
```

## 许可

GPUI 0.3.0 使用 Apache-2.0 许可。本程序对其 D3D11 渲染器应用了本地补丁。可执行文件的 RCDATA 资源包含 Apache-2.0、MIT、Lucide 许可和上游 NOTICE。
