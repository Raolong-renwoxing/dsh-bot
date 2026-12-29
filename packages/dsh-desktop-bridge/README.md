# dsh-bot-desktop-bridge

极薄的 DeepSeek Harness Desktop Cordis 桥接插件。零依赖、免构建。

## 作用

ChaoBot 的常驻服务会嵌入插件源码。插件运行在 DSH Desktop 内，通过本机 WebSocket 连接 ChaoBot。默认读取 `$DSH_HOME/dsh-bot/app-config.json` 中的 `mcp.port` 和 `mcp.token`。如需手工安装，可使用本目录。

## 安装步骤
> 注意：DSH Desktop 的 `desktop` profile 由 Electron 应用独占管理，不支持在终端运行 `dsh plugin --profile desktop add ...`。请直接通过 DSH Desktop 界面的插件管理器安装。

1. **卸载/禁用旧版 `dsh-bot` 插件**（如 DSH Desktop 的「插件」列表中仍有旧版 `dsh-bot`，请先卸载/禁用，避免两个进程同时连接同一个企业微信机器人互相踢下线）。
2. 打开 DSH Desktop 左侧 **「插件」→「添加插件」**，粘贴本地目录路径并安装：
   ```text
   <仓库路径>\packages\dsh-desktop-bridge
   ```
3. 安装完成后点击 **「立即启用」**（如提示需要重启则重启 DSH Desktop），再回到 ChaoBot 设置中的 DSH 页面检查连接状态。
