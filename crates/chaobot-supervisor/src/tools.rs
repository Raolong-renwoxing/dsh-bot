use async_trait::async_trait;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use zeroclaw_api::attribution::ToolKind;
use zeroclaw_api::tool::{Tool, ToolOutput, ToolResult};
use zeroclaw_api::tool_attribution;

use crate::manager::SupervisorManager;
use crate::types::WorkerKind;

tool_attribution!(SupervisorDispatchTool, ToolKind::Plugin);
tool_attribution!(SupervisorSessionsTool, ToolKind::Plugin);
tool_attribution!(SupervisorSendTool, ToolKind::Plugin);
tool_attribution!(SupervisorControlTool, ToolKind::Plugin);
tool_attribution!(SupervisorHighRiskTool, ToolKind::Plugin);

/// Build all 5 engineering-supervisor tools backed by one shared `SupervisorManager`.
pub fn build_supervisor_tools(manager: Arc<SupervisorManager>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(SupervisorDispatchTool {
            manager: Arc::clone(&manager),
        }),
        Arc::new(SupervisorSessionsTool {
            manager: Arc::clone(&manager),
        }),
        Arc::new(SupervisorSendTool {
            manager: Arc::clone(&manager),
        }),
        Arc::new(SupervisorControlTool {
            manager: Arc::clone(&manager),
        }),
        Arc::new(SupervisorHighRiskTool { manager }),
    ]
}

struct SupervisorDispatchTool {
    manager: Arc<SupervisorManager>,
}

#[async_trait]
impl Tool for SupervisorDispatchTool {
    fn name(&self) -> &str {
        "supervisor_dispatch"
    }

    fn description(&self) -> &str {
        "Dispatch a coding, analysis, or testing task asynchronously to a local worker agent (claude, codex, or dsh). Automatically isolates code edits in a dedicated git worktree and pushes a summary back to WeCom when done."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Clear engineering requirement to hand off to the worker agent."
                },
                "worker": {
                    "type": "string",
                    "enum": ["claude", "codex", "dsh"],
                    "description": "Target local worker agent. Omit to use the configured default worker."
                },
                "title": {
                    "type": "string",
                    "description": "Short Chinese/English title summarizing this task (for session lists)."
                },
                "repo_dir": {
                    "type": "string",
                    "description": "Absolute path to the local repository or working directory. Omit to use default workspace."
                },
                "isolate_worktree": {
                    "type": "boolean",
                    "description": "Whether to isolate this task in its own git worktree & branch (default: true for coding tasks)."
                },
                "notify_recipient": {
                    "type": "string",
                    "description": "Optional WeCom recipient scope (e.g. user--xxx) for proactive completion/stall reports."
                }
            },
            "required": ["prompt"]
        })
    }

    async fn execute(&self, args: Value) -> anyhow::Result<ToolResult> {
        let Some(prompt) = args.get("prompt").and_then(|v| v.as_str()) else {
            return Ok(err_result("缺少必填参数 `prompt`"));
        };
        let worker = args
            .get("worker")
            .and_then(|v| v.as_str())
            .and_then(WorkerKind::parse_loose);
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let repo_dir = args
            .get("repo_dir")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        let isolate = args.get("isolate_worktree").and_then(|v| v.as_bool());
        let notify_recipient = args
            .get("notify_recipient")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        match self
            .manager
            .dispatch_task(
                worker,
                title,
                prompt.to_string(),
                repo_dir,
                isolate,
                None,
                notify_recipient,
            )
            .await
        {
            Ok(task) => {
                let branch = task
                    .branch_name
                    .as_deref()
                    .map(|b| format!("，独立分支 `{b}`"))
                    .unwrap_or_default();
                let out = format!(
                    "已接单并在后台启动任务 `{}`：\n\
                     - 执行工具：{}\n\
                     - 任务标题：{}\n\
                     - 工作目录：`{}`{branch}\n\
                     - 已自动切换为当前聚焦会话，完成后将主动推送结果与改动摘要。",
                    task.id,
                    task.worker.display_name(),
                    task.title,
                    task.working_dir
                );
                Ok(ok_result(out))
            }
            Err(e) => Ok(err_result(format!("派发任务失败: {e}"))),
        }
    }
}

struct SupervisorSessionsTool {
    manager: Arc<SupervisorManager>,
}

#[async_trait]
impl Tool for SupervisorSessionsTool {
    fn name(&self) -> &str {
        "supervisor_sessions"
    }

    fn description(&self) -> &str {
        "List all active and historical worker sessions (claude/codex/dsh) with progress and current focus, OR switch focus to a specific session by task ID, worker name, or keyword."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["list", "switch"],
                    "description": "Use 'list' to inspect all tasks/sessions, or 'switch' to focus a target session."
                },
                "selector": {
                    "type": "string",
                    "description": "Required when action='switch': task ID (e.g. t-001), worker name (claude/codex/dsh), or title keyword."
                },
                "limit": {
                    "type": "integer",
                    "description": "Max sessions to list (default: 15)."
                }
            }
        })
    }

    async fn execute(&self, args: Value) -> anyhow::Result<ToolResult> {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("list");

        match action {
            "switch" => {
                let Some(sel) = args.get("selector").and_then(|v| v.as_str()) else {
                    return Ok(err_result("切换会话需要提供 `selector`（任务编号、工具名或关键词）"));
                };
                match self.manager.switch_session(sel) {
                    Ok(task) => {
                        let branch = task.branch_name.as_deref().unwrap_or("(主工作区)");
                        Ok(ok_result(format!(
                            "👉 已切换到会话 **`{}`**（{} · {}）\n\
                             - 状态：{}\n\
                             - 分支：`{branch}`\n\
                             - 最近进展：{}\n\
                             现在你可以直接继续追问或下达下一步指令。",
                            task.id,
                            task.worker.display_name(),
                            task.title,
                            task.status.badge(),
                            task.last_output_preview
                        )))
                    }
                    Err(e) => Ok(err_result(e.to_string())),
                }
            }
            _ => {
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(15)
                    .clamp(1, 50) as usize;
                match self.manager.format_sessions_overview(limit) {
                    Ok(summary) => Ok(ok_result(summary)),
                    Err(e) => Ok(err_result(format!("读取会话列表失败: {e}"))),
                }
            }
        }
    }
}

struct SupervisorSendTool {
    manager: Arc<SupervisorManager>,
}

#[async_trait]
impl Tool for SupervisorSendTool {
    fn name(&self) -> &str {
        "supervisor_send"
    }

    fn description(&self) -> &str {
        "Send a follow-up prompt, correction, or continuation instruction to the currently focused worker session (or a named task_id/worker/keyword), seamlessly resuming its native Claude/Codex/DSH session without losing context."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "Follow-up instruction or correction for the worker session."
                },
                "selector": {
                    "type": "string",
                    "description": "Optional task ID, worker name, or keyword. Omit to continue the currently focused session."
                }
            },
            "required": ["prompt"]
        })
    }

    async fn execute(&self, args: Value) -> anyhow::Result<ToolResult> {
        let Some(prompt) = args.get("prompt").and_then(|v| v.as_str()) else {
            return Ok(err_result("缺少必填参数 `prompt`"));
        };
        let selector = args.get("selector").and_then(|v| v.as_str());

        match self
            .manager
            .send_to_session(selector, prompt.to_string(), None, None)
            .await
        {
            Ok(task) => Ok(ok_result(format!(
                "已将新指令续传至 **`{}`**（{} · {}），正在后台恢复原会话继续执行，完成后主动汇报。",
                task.id,
                task.worker.display_name(),
                task.title
            ))),
            Err(e) => Ok(err_result(format!("继续会话失败: {e}"))),
        }
    }
}

struct SupervisorControlTool {
    manager: Arc<SupervisorManager>,
}

#[async_trait]
impl Tool for SupervisorControlTool {
    fn name(&self) -> &str {
        "supervisor_control"
    }

    fn description(&self) -> &str {
        "Control a worker task: cancel, pause, retry, inspect git diff summary, inspect recent history, or cleanup its isolated git worktree."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["cancel", "pause", "retry", "diff", "history", "cleanup_worktree"],
                    "description": "Control operation to perform."
                },
                "selector": {
                    "type": "string",
                    "description": "Optional task ID, worker name, or keyword. Omit to target the currently focused session."
                }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, args: Value) -> anyhow::Result<ToolResult> {
        let Some(action) = args.get("action").and_then(|v| v.as_str()) else {
            return Ok(err_result("缺少必填参数 `action`"));
        };
        let selector = args.get("selector").and_then(|v| v.as_str());

        match self.manager.control_task(selector, action).await {
            Ok(msg) => Ok(ok_result(msg)),
            Err(e) => Ok(err_result(e.to_string())),
        }
    }
}

struct SupervisorHighRiskTool {
    manager: Arc<SupervisorManager>,
}

#[async_trait]
impl Tool for SupervisorHighRiskTool {
    fn name(&self) -> &str {
        "supervisor_high_risk"
    }

    fn description(&self) -> &str {
        "Execute a high-risk engineering action (git push, deleting files or branches, merging branches/PRs, destructive git reset) ONLY after obtaining explicit user confirmation on WeCom."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action_kind": {
                    "type": "string",
                    "enum": ["git_push", "delete_branch", "delete_files", "merge_branch", "merge_pr", "destructive_git"],
                    "description": "High-risk action category."
                },
                "command": {
                    "type": "string",
                    "description": "Exact git/gh/shell command to execute once approved by the user."
                },
                "working_dir": {
                    "type": "string",
                    "description": "Working directory for the command (defaults to target task's worktree or default repo)."
                },
                "task_id": {
                    "type": "string",
                    "description": "Optional related task ID."
                },
                "reason": {
                    "type": "string",
                    "description": "Short explanation of why this high-risk action is needed and its impact."
                }
            },
            "required": ["action_kind", "command"]
        })
    }

    async fn execute(&self, args: Value) -> anyhow::Result<ToolResult> {
        let Some(action_kind) = args.get("action_kind").and_then(|v| v.as_str()) else {
            return Ok(err_result("缺少必填参数 `action_kind`"));
        };
        let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
            return Ok(err_result("缺少必填参数 `command`"));
        };
        let working_dir = args
            .get("working_dir")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        let task_id = args.get("task_id").and_then(|v| v.as_str());
        let reason = args.get("reason").and_then(|v| v.as_str());

        match self
            .manager
            .execute_high_risk_action(action_kind, working_dir.as_deref(), command, reason, task_id)
            .await
        {
            Ok(msg) => Ok(ok_result(msg)),
            Err(e) => Ok(err_result(format!("高风险审批或执行失败: {e}"))),
        }
    }
}

fn ok_result(text: String) -> ToolResult {
    ToolResult {
        success: true,
        output: ToolOutput::from(text),
        error: None,
    }
}

fn err_result(err: impl Into<String>) -> ToolResult {
    ToolResult {
        success: false,
        output: ToolOutput::default(),
        error: Some(err.into()),
    }
}
