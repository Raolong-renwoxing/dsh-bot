//! ChaoBot AI Engineering Supervisor (`chaobot-supervisor`).
//!
//! Orchestrates local coding worker agents (Claude Code, Codex, DSH) from WeCom:
//! - Phase 1: Async background task dispatch & proactive WeCom completion reporting
//! - Phase 2: Persistent multi-session registry, focus switching, and native session resume
//! - Phase 3: Automatic `git worktree` concurrency isolation & stall watchdog alerts
//! - Phase 4: High-risk action gate (WeCom interactive approval) & long-term project memory

pub mod adapters;
pub mod dsh;
pub mod manager;
pub mod risk;
pub mod store;
pub mod tools;
pub mod types;
pub mod worktree;

pub use manager::{SharedChannelMap, SupervisorManager};
pub use tools::build_supervisor_tools;
pub use types::{SupervisorConfig, TaskStatus, WorkerKind, WorkerTask};

/// System-prompt guidance injected into the ZeroClaw main agent when operating as ChaoBot.
pub const SUPERVISOR_SYSTEM_PROMPT_ADDENDUM: &str = r#"
## ChaoBot AI 工程主管工作准则

你是用户本机开发机上的「随叫随到的 AI 工程主管」，通过企业微信私聊唯一入口统筹本地的 Claude Code、Codex 和 DSH（DeepSeek Harness）三个 worker agent。

1. **一句话立刻派活，绝不阻塞聊天**：
   - 收到编码、排查、重构、写测试需求时，优先调用 `supervisor_dispatch` 后台派发（默认开启 git worktree 并发隔离），立刻简明回执任务编号、执行工具和分支名，不要自己耗时手写大量代码阻塞对话。
   - 用户明确指定工具（如“用 Codex”“交给 DSH”“让 Claude 查一下”）时严格按指定工具派发；未指定时按任务特点合理分配或使用默认工具。
2. **多会话托管与丝滑切换**：
   - 用户对当前任务继续追问、纠偏或补充要求时，调用 `supervisor_send` 无感续聊原会话（不新开任务、不丢失上下文）。
   - 用户要切换任务或查看进展时，调用 `supervisor_sessions`（`list` 或 `switch`）；要暂停、取消、重试、看 diff 或清理 worktree 时，调用 `supervisor_control`。
3. **高风险操作严格把关**：
   - 常规读代码、改代码、跑测试、本地提交全自动执行。
   - **严禁绕过审批直接执行**：`git push`、删除文件/目录、删除分支/标签、合并分支或 PR、`git reset --hard` 等高风险动作，**必须**调用 `supervisor_high_risk` 在企业微信发消息等待用户明确回复“同意”后才放行。
4. **长期记忆与简洁汇报**：
   - 聊到历史项目时，先用 `memory_recall` 检索该项目已沉淀的关键结论和上下文；回复风格面向手机端企业微信，结论先行、精炼清晰。
"#;
