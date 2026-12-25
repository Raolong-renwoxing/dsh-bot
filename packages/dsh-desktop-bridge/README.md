# dsh-bot-desktop-bridge

极薄的 DeepSeek Harness Desktop Cordis 桥接插件。零依赖、免构建。

## 作用
- 所有企业微信配置、长连接、多 Bot 人设、记忆、定时任务界面与系统托盘仍全部保留在独立桌面应用 **DSH Bot** 中。
- 本插件仅在 DSH Desktop 启动时自动读取 `$DSH_HOME/dsh-bot/app-config.json` 中的 `mcp.port` 与 `mcp.token`，主动反向连入 `ws://127.0.0.1:<port>/bridge?token=<token>`，通过官方 Host 服务（`ctx.connection.createPeer` + `ctx.typertGateway`）把当前正在运行的 DSH Desktop 安全桥接给 DSH Bot。

## 安装步骤
> 注意：DSH Desktop 的 `desktop` profile 由 Electron 应用独占管理，不支持在终端运行 `dsh plugin --profile desktop add ...`。请直接通过 DSH Desktop 界面的插件管理器安装。

1. **卸载/禁用旧版 `dsh-bot` 插件**（如 DSH Desktop 的「插件」列表中仍有旧版 `dsh-bot`，请先卸载/禁用，避免两个进程同时连接同一个企业微信机器人互相踢下线）。
2. 打开 DSH Desktop 左侧 **「插件」→「添加插件」**，粘贴本地目录路径并安装：
   ```text
   <仓库路径>\packages\dsh-desktop-bridge
   ```
3. 安装完成后点击 **「立即启用」**（如提示需要重启则重启 DSH Desktop），再在 **DSH Bot → DSH 连接** 中切换到 **「DSH Desktop 桥接」** 模式即可自动连接。
