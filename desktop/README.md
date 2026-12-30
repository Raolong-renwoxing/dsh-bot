# 原生桌面构建与验证

在仓库根目录按[构建与启动](../README.md)准备 Windows GNU 工具链。`desktop/native` 将 GPUI 主窗口、Win32 快捷输入和常驻后台链接成 `target/ChaoBot.exe`。构建脚本从 GPUI 0.3.0 读取 HLSL，在 target 下生成着色器和渲染器源代码副本，应用 [D3D11 补丁](native/gpui-0.3.0.patch)。仓库外的 Cargo 缓存保持原样。

```powershell
.\scripts\build-native.ps1 -Test
cargo test --locked --workspace --lib
cargo build --locked -p chaobot-desktop --no-default-features --features headless --bin chaobot-core
```

`-Test` 运行 GPUI 和快捷输入单元测试。依赖已缓存时可加 `-Offline`。加 `-Candidate` 写入 `target/candidate/ChaoBot.exe`，保留原有 EXE。主窗口、快捷输入和托盘各自运行在独立进程中，共用同一份可执行文件。内核版本、兼容边界、回退和隔离验证见 [ZeroClaw Agent](../docs/ZEROCLAW_AGENT.md)。

## 隔离测试

以下脚本需要 Node.js 22.4 或更新版本。请退出正在运行的 ChaoBot，确保 8787 端口空闲。测试使用本机临时目录和模拟数据，会打开真实窗口。若系统临时目录不可写，可把当前 PowerShell 会话的 TEMP 和 TMP 指向仓库内可写的 target 子目录。

```powershell
node scripts/verify-core.mjs
node scripts/smoke-default-gpui.mjs
node scripts/smoke-master-agent.mjs
node scripts/smoke-dsh-workspaces.mjs
node scripts/smoke-draft-restore.mjs
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-gpui-scrollbars.ps1 -ResizeCycles 3
$env:CHAOBOT_ROUNDS = '1'
$env:CHAOBOT_CHECK_REUSE = '1'
node scripts/verify-core.mjs target/ChaoBot.exe native
```

检查项包括历史分页与重连、重复唤起、草稿恢复、托盘回调、窗口缩放、滚动条、命令面板和密钥显隐。其他交互测试位于 `scripts/verify-gpui-*.mjs`，部分脚本会使用剪贴板或写入大体积测试数据。调试截图和测量输出应保存在 target 下。

`smoke-dsh-workspaces.mjs` 用本机模拟桥接验证同名和嵌套目录、归档和恢复、重连和重启。脚本会在隔离窗口展开工具明细，分别拒绝和批准仅输出测试标记的命令，再从输入框向本机模拟模型发送一条消息。截图位于 `target/parity/workspaces-*`，可对照检查流式预览、分段和最终正文。工作区归属以 DSH 的 `sessionIds` 为准，继续会话时保留实际执行目录。

`smoke-master-agent.mjs` 从原生输入框发送 22 轮消息，在本机记录模型请求和 DSH 反向桥接调用。断言包括重启后的上下文、同名目录、切换工作区、归档、断线、截断响应、重连、冲突、错误续接、越权和待审批。预期共 6 次 `session/create` 和 7 次 `session/prompt`。企业微信回调到桥接的对应测试为 `wecom_master_binds_real_callbacks_to_exact_native_sessions`。这些测试使用本地模拟模型和服务，验证渠道、执行边界和真实请求参数。模型能否理解不同措辞仍需用实际配置验收。

## 真实环境验收

- 在装有微软拼音的桌面验证候选位置、选词和回车发送。在不同缩放比例的显示器之间移动窗口并调整大小。
- 验证托盘图标、右键菜单、系统通知点击和会话跳转。受限桌面可能拒绝注册托盘图标。自动化调用托盘回调只能验证程序内部路径。
- 使用专用测试账号检查真实模型、企业微信收发、DSH 桥接与审批。隔离脚本仅使用模拟服务。任务变更或发送结果不明时先核对原会话。
