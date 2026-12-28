# ChaoBot Windows 原生预览

把便携包完整解压到一个目录。三个入口复用同一个 Windows 常驻后台，旧版本运行时请先退出旧后台。同一目录的快捷输入和 GPUI 各自只保留一个窗口。两种原生窗口都能独立启动，不要求先打开 Tauri。

| 程序 | 入口与用途 |
| --- | --- |
| chaobot-quick.exe | Win32 快捷输入，发送给主管家，发送时才连接后台 |
| chaobot-native.exe | GPUI 聊天预览，支持切换任务、历史翻页、查看回复和发送文本 |
| ChaoBot.exe | 完整桌面端，负责审批、设置、任务管理和后台控制 |

也可以运行 `ChaoBot.exe --quick`、`ChaoBot.exe --native`，或从可用的托盘菜单打开。GPUI 使用 Enter 发送、Shift+Enter 换行。Win32 快捷输入使用 Ctrl+Enter 发送、Enter 换行。两者均支持 Ctrl+A 全选。托盘不可用时，双击 ChaoBot.exe 即可进入完整桌面。关闭原生窗口后后台继续运行。需要停止后台时，先保存草稿并确认任务已结束，再运行 `ChaoBot.exe --quit`。

GPUI 可在切换会话后恢复草稿。关闭窗口会丢弃草稿。发送结果不明时请先核对会话，避免重复发送。长回复先展示最多 4096 字节的预览，点击“展开完整消息”查看全文。支持标题、列表、引用、粗体、代码块、表格和 HTTP/HTTPS 链接。超出 8192 行的日志按纯文本分组。

可用 Ctrl+K 搜索今日总览、例行任务和设置。GPUI 支持查看任务变更、终端与审批卡。真实模型、企微、DSH 桥接和审批执行尚未完整验收，完整桌面端仍是默认入口。

## 渲染选择

本版原生聊天窗口默认使用 Windows 自带的 D3D11 WARP，适合希望减少进程私有提交的场景。软件渲染按场景顺序绘制，不分配整窗深度缓冲。显卡模式保持原有深度测试。它会使用 CPU 绘制，持续滚动和大窗口下的开销高于显卡模式。WARP 设备创建失败时尝试使用系统默认适配器。已开启的窗口复用原渲染器，先保存草稿并关闭原生聊天窗口才能切换。

若优先降低持续滚动时的 CPU 开销，可在解压目录运行下方 PowerShell 命令。变量只用于本次进程启动。

```powershell
$previous = $env:CHAOBOT_RENDERER
try {
    $env:CHAOBOT_RENDERER = 'gpu'
    Start-Process -FilePath .\chaobot-native.exe
} finally {
    $env:CHAOBOT_RENDERER = $previous
}
```

## 构建

此配方使用 PowerShell 7、Windows x64 GNU Rust、MinGW 的 gcc 和 windres、系统 D3DCompiler_47、已安装依赖的 desktop 前端。GPUI 和 gpui_platform 锁定 0.3.0。构建脚本从 Cargo 解析的同版渲染器读取 HLSL，生成 16 个着色器，使用 GPUI_SHADERS_DIR 交给 GPUI。还需要 Git。脚本将 gpui_renderer_d3d11 0.3.0 的源码复制到 target/c2，应用 gpui-0.3.0.patch，再通过本次 Cargo 命令的 paths 配置编译。仅修改副本，仓库外的 Cargo 缓存保持原样。直接运行普通 cargo build 会使用上游默认渲染器。加 -ChatOnly 只重建原生主窗口，输出在 target/c2/release。

```powershell
pwsh -NoProfile -File scripts/build-native.ps1
./target/native-bundle/chaobot-native.exe
```

本机依赖缓存完整时可加 `-Offline`。构建产物在 `target/native-bundle`，不会覆盖 release 下原来的正式版。

## 复测

只使用支持隔离目录的同版整包。脚本要求本机 8787 空闲、Node 22.4 以上。脚本创建临时目录和合成数据，不连接真实模型、企微或 DSH。测量期间会打开和关闭原生窗口。首次检查重复启动，独立跑数时关闭复用检查。

```powershell
$exe = 'target/native-bundle/ChaoBot.exe'
$env:CHAOBOT_ROUNDS = 1
$env:CHAOBOT_CHECK_REUSE = 1
node scripts/verify-core.mjs $exe native
Remove-Item Env:CHAOBOT_CHECK_REUSE
$env:CHAOBOT_ROUNDS = 30
node scripts/verify-core.mjs $exe native
$env:CHAOBOT_ROUNDS = 10
$env:CHAOBOT_TAURI_CONTROL = 1
node scripts/verify-core.mjs $exe native
Remove-Item Env:CHAOBOT_TAURI_CONTROL,Env:CHAOBOT_ROUNDS
```

### C3 长消息与滚动

下列命令单独测 GPUI。前台测试会依次弹出窗口，测试时不要切换焦点，检查输出的 active 是否为 120。合成 Markdown 为 70831 个 UTF-8 字节，向下和向上各移动 60 步，每步 72 个逻辑像素。测量会自动核对每步都有绘制回调。可加 `$env:CHAOBOT_RENDERER = 'gpu'` 比较显卡模式。另开一个 PowerShell 会话复测默认模式，避免继承上一次测量的参数。

```powershell
$exe = 'target/native-bundle/ChaoBot.exe'
$env:CHAOBOT_GPUI_ONLY = 1
$env:CHAOBOT_ROUNDS = 5
$env:CHAOBOT_LONG = 1
$env:CHAOBOT_SCROLL = 1
$env:CHAOBOT_ACTIVE = 1
node scripts/verify-core.mjs $exe native | Tee-Object -FilePath target/c3-scroll.log
node scripts/summarize-native.mjs target/c3-scroll.log
Remove-Item Env:CHAOBOT_LONG,Env:CHAOBOT_SCROLL,Env:CHAOBOT_ACTIVE
$env:CHAOBOT_ROUNDS = 1
$env:CHAOBOT_IDLE = 1
node scripts/verify-core.mjs $exe native
Remove-Item Env:CHAOBOT_IDLE,Env:CHAOBOT_GPUI_ONLY,Env:CHAOBOT_ROUNDS
```

### 连续滚动和输入复测

- 在前台滚动命令中额外设置 `CHAOBOT_CYCLES=10` 和 `CHAOBOT_ROUNDS=1`，同一窗口往返 10 次，共 1200 步。每 12 步采样一次私有提交。可再加 `CHAOBOT_LARGE=1`，测试 1320 × 840 逻辑像素的窗口。输出含实际视口尺寸和缩放比例。
- 输入探针核对每个字符发送时的编辑框焦点与前台窗口。前台模式下焦点离开会导致校验失败。连续输入和间隔输入分别测量。只测间隔输入时，设置 `CHAOBOT_PACED=1`，让 GPUI 在两个字符之间等待 50 ms，保留实际间隔记录。各次实验结束后清理上述临时变量。
- 运行下面的命令可在两个完整版本间交替测试。只指定可信的本地解压目录，保持 8787 空闲，执行期间不要操作测试窗口。输入测试每版 6 批，每批 5 次。滚动测试每版 4 批，每批 1 次。每批交换版本先后顺序。

```powershell
$old = 'release/native-c3/ChaoBot.exe'
$new = 'release/native-c3b/ChaoBot.exe'
node scripts/compare-native.mjs $old $new input > target/c3b-input.jsonl
node scripts/compare-native.mjs $old $new scroll > target/c3b-scroll.jsonl
node scripts/summarize-native.mjs target/c3b-input.jsonl target/c3b-scroll.jsonl
node scripts/summarize-native.mjs docs/NATIVE_C3B.jsonl
```

前台长消息输入测试单独设置 `CHAOBOT_GPUI_ONLY=1`、`CHAOBOT_ACTIVE=1`、`CHAOBOT_LONG=1` 和 `CHAOBOT_ROUNDS=30`，保持 `CHAOBOT_SCROLL` 未设置。单独设置 `CHAOBOT_TAURI_CONTROL=1` 与 `CHAOBOT_ACTIVE=1` 可打开可见 Tauri 对照，保留默认尺寸。对照只统计进程树内存与退出情况。运行 `node scripts/summarize-native.mjs docs/NATIVE_C3.jsonl` 可以复算本次结果。

单独的闲置测试先等待首屏绘制标记，随后读取约 5 秒的主窗口、后台 CPU 时间及 Windows GPU 进程计数器。首字测试只向隔离窗口自己的编辑框发送字符，不模拟真实输入法。首屏、绘制回调和帧间隔都没有计入显示器扫描。

设置 `CHAOBOT_NATIVE_VISUAL=1` 后运行同一条 node 命令会打开可交互的隔离 GPUI 主窗口，模拟模型只返回固定文本，退出或 180 秒超时后清理。实测口径见 [优化清单](../../docs/OPTIMIZATION_TODO.md)。
