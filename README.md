# ChaoBot — 本地随叫随到的 AI 工程主管

> 当前 ChaoBot 桌面分支支持桌面和企微入口，内嵌精简 ZeroClaw，任务交由 DSH Desktop 执行。本机命令在 ChaoBot 审批，DSH 权限请求在 DSH 审批。请参考[执行内核与恢复验收](docs/AGENT_EXECUTION.md)、[后续规划](docs/AGENT_ROADMAP.md)和[性能基线与验收](docs/AGENT_PERFORMANCE.md)。下文为早期版本说明。

基于开源项目 **ZeroClaw（Rust）** 深度裁剪并轻量二开，运行在你的本地 Windows 开发机上，以**企业微信私聊**为唯一对话入口，统一调度本机的 **Claude Code**、**Codex** 和 **DSH（DeepSeek Harness）**。

## 精简改造说明

相比上游 ZeroClaw 全量源码，本分支已移除所有无关组件：
- **已移除**：30+ 个非企微渠道（Telegram/Discord/Slack/Matrix/WhatsApp/XMPP/Lark/QQ/Email 等）、WASM 插件引擎、硬件外设、Tauri/Web/Relay 客户端、浏览器自动化及 Jira/Notion/M365/Google Workspace 等 SaaS 集成。
- **仅保留**：ZeroClaw 核心 Agent 运行时、企业微信智能机器人 WebSocket 长连接渠道（`wecom_ws`，免公网 IP）、SQLite 长期记忆、安全审批与本地核心工具。
- **核心新增**：[`crates/chaobot-supervisor`](crates/chaobot-supervisor) — 专注工程主管编排的独立 crate。

## 核心能力

1. **一句话异步派活（`supervisor_dispatch`）**：企微私聊提需求后立刻确认接单，后台异步调用 `claude` / `codex` / `dsh`，完成后主动推送结果与代码 diff 摘要。
2. **多会话托管与丝滑切换（`supervisor_sessions` / `supervisor_send`）**：SQLite 持久化每个任务的原生会话 ID（Claude `--resume`、Codex `exec resume`、DSH 原生 `session_id`）及当前焦点，支持自然语言随时切换追问，服务重启不丢失。
3. **多任务并发隔离与后台监督（`WorktreeManager` + `TaskWatchdog`）**：写代码任务自动分配独立 `git worktree`（`chaobot/<task_id>` 分支）互不覆盖；后台 watchdog 检测静默/卡死并主动推送企微提醒；支持取消、暂停、重试、查 diff、清理 worktree（`supervisor_control`）。
4. **高风险企微二次审批（`supervisor_high_risk` + `wecom_ws` 交互审批）**：常规编码测试全自动；`git push`、删除文件/分支、合并分支/PR、破坏性 reset 以及 DSH 敏感工具请求必须经你本人企微回复「同意/拒绝」后才放行，超时默认拒绝并记入审计日志。
5. **项目长期记忆沉淀**：每个任务完成后自动提炼项目结论写入 ZeroClaw SQLite 长期记忆，下次聊同一项目自动接上上下文。

## Windows 快速启动

1. **确认本机依赖已安装并在 `PATH` 中**：
   - Rust 工具链（`cargo --version`）
   - Git（`git --version`）
   - 按需安装：`claude`、`codex`、`dsh`
2. **准备配置文件**：
   - 将 `config.example.toml` 复制到 `%USERPROFILE%\.zeroclaw\config.toml`，填入模型 API Key 与企微智能机器人 `bot_id` / `secret` / 本人 `allowed_users`。
   - 将 `chaobot-supervisor.toml.example` 复制到工作区并改名为 `chaobot-supervisor.toml`，按需调整 `default_repo_root` 与工具路径。
3. **编译并常驻运行**：
   ```powershell
   cargo build --release --bin chaobot
   .\start-chaobot.bat
   ```

## 企业微信常用话术示例

- 派活：`让 Codex 帮我排查下登录态过期的问题` / `给 Claude 开个任务把缓存层单测补全` / `让 DSH 分析下昨天的报错日志`
- 查进度：`现在都在跑哪些任务？`
- 切会话 & 追问：`切到 Codex 那个任务，顺便把边界条件也测一下`
- 控任务：`暂停 t-002` / `取消 t-001` / `看看 t-001 改了哪些代码` / `重试 t-003`
- 高风险操作：`把 t-001 的分支推送到远端`（机器人会发审批消息，回复「同意」后执行）
