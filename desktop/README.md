# 原生桌面构建与验证

在仓库根目录按[构建与启动](../README.md)准备 Windows GNU 工具链。根工作区构建后台，GPUI 和快捷输入各自使用独立的 Cargo.lock。构建脚本从 GPUI 0.3.0 读取 HLSL，在 target 下生成着色器和渲染器源代码副本，应用 [D3D11 补丁](native/gpui-0.3.0.patch)。仓库外的 Cargo 缓存保持原样。

```powershell
.\scripts\build-native.ps1 -Test
cargo test --locked --workspace --lib
cargo test --locked --release --manifest-path desktop/quick/Cargo.toml
cargo build --locked -p chaobot-desktop --no-default-features --features headless --bin chaobot-core
```

`-Test` 让 GPUI 单元测试使用与便携包相同的渲染器。依赖已缓存时可加 `-Offline`。只重建 GPUI 可加 `-ChatOnly`，此时输出在 `target/c2/release`，便携包保持原样。

## 隔离测试

以下脚本需要 Node.js 22.4 或更新版本。请退出正在运行的 ChaoBot，确保 8787 端口空闲。测试使用本机临时目录和模拟数据，会打开真实窗口。若系统临时目录不可写，可把当前 PowerShell 会话的 TEMP 和 TMP 指向仓库内可写的 target 子目录。

```powershell
node scripts/verify-core.mjs
node scripts/smoke-default-gpui.mjs
node scripts/smoke-draft-restore.mjs
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify-gpui-scrollbars.ps1 -ResizeCycles 3
$env:CHAOBOT_ROUNDS = '1'
$env:CHAOBOT_CHECK_REUSE = '1'
node scripts/verify-core.mjs target/native-bundle/ChaoBot.exe native
```

检查项包括历史分页与重连、重复唤起、草稿恢复、托盘回调、窗口缩放、滚动条、命令面板和密钥显隐。其他交互测试位于 `scripts/verify-gpui-*.mjs`，部分脚本会使用剪贴板或写入大体积测试数据。调试截图和测量输出应保存在 target 下。

## 真实环境验收

- 在装有微软拼音的桌面验证候选位置、选词和回车发送。在不同缩放比例的显示器之间移动窗口并调整大小。
- 验证托盘图标、右键菜单、系统通知点击和会话跳转。受限桌面可能拒绝注册托盘图标。自动化调用托盘回调只能验证程序内部路径。
- 使用专用测试账号检查真实模型、企业微信收发、DSH 桥接与审批。隔离脚本仅使用模拟服务。任务变更或发送结果不明时先核对原会话。
