use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

/// Supported local coding worker agents orchestrated by ChaoBot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerKind {
    Claude,
    Codex,
    Dsh,
}

impl WorkerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Dsh => "dsh",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Dsh => "DSH",
        }
    }

    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude_code" | "claude-code" | "cc" => Some(Self::Claude),
            "codex" | "codex_cli" | "codex-cli" => Some(Self::Codex),
            "dsh" | "deepseek" | "deepseek_harness" | "deepseek-harness" => Some(Self::Dsh),
            _ => None,
        }
    }
}

impl fmt::Display for WorkerKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lifecycle state of a managed worker task/session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    WaitingApproval,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::WaitingApproval => "waiting_approval",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "waiting_approval" => Self::WaitingApproval,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Queued,
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Queued => "⏳ 排队中",
            Self::Running => "🔄 执行中",
            Self::WaitingApproval => "🛑 待审批",
            Self::Paused => "⏸️ 已暂停",
            Self::Completed => "✅ 已完成",
            Self::Failed => "❌ 失败",
            Self::Cancelled => "🚫 已取消",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::WaitingApproval)
    }
}

/// Persistent record of one orchestrated worker session / task.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerTask {
    pub id: String,
    pub title: String,
    pub worker: WorkerKind,
    pub project_name: String,
    pub repo_root: String,
    pub working_dir: String,
    pub worktree_path: Option<String>,
    pub branch_name: Option<String>,
    pub native_session_id: Option<String>,
    pub status: TaskStatus,
    pub last_prompt: String,
    pub last_output_preview: String,
    pub diff_summary: Option<String>,
    pub error_message: Option<String>,
    pub notify_channel: Option<String>,
    pub notify_recipient: Option<String>,
    pub stall_notified: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_activity_at: DateTime<Utc>,
}

/// One turn recorded inside a worker session for fast history inspection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskTurnLog {
    pub id: i64,
    pub task_id: String,
    pub role: String,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

/// Durable audit record of a high-risk approval decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalAuditRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub action_kind: String,
    pub command_preview: String,
    pub reason: String,
    pub decision: String,
    pub created_at: DateTime<Utc>,
}

/// Runtime event streamed from a worker adapter back to `SupervisorManager`.
#[derive(Debug, Clone)]
pub enum WorkerEvent {
    SessionBound {
        native_session_id: String,
    },
    Progress {
        summary: String,
    },
    ApprovalRequested {
        event_id: String,
        tool_name: String,
        summary: String,
    },
    Completed {
        summary: String,
        native_session_id: Option<String>,
    },
    Failed {
        error: String,
    },
}

/// Configuration for the local engineering supervisor (`chaobot-supervisor.toml` or env).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupervisorConfig {
    /// Default worker when the user does not specify one explicitly.
    #[serde(default = "default_worker")]
    pub default_worker: WorkerKind,
    /// Optional default workspace / repository directory for tasks when omitted.
    #[serde(default)]
    pub default_repo_root: Option<PathBuf>,
    /// Directory where isolated git worktrees are created (defaults to `<repo>/.chaobot-worktrees`).
    #[serde(default)]
    pub worktree_root: Option<PathBuf>,
    /// Whether to isolate coding tasks in a dedicated git worktree by default.
    #[serde(default = "default_true")]
    pub isolate_worktrees_by_default: bool,
    /// Seconds without any worker output before watchdog alerts the user on WeCom.
    #[serde(default = "default_stall_timeout_secs")]
    pub stall_timeout_secs: u64,
    /// Maximum runtime in seconds for a single CLI turn (0 = no hard timeout).
    #[serde(default = "default_turn_timeout_secs")]
    pub turn_timeout_secs: u64,
    /// Default WeCom channel alias used for proactive push notifications (e.g. `"wecom_ws"` or `"wecom_ws.default"`).
    #[serde(default)]
    pub notify_channel: Option<String>,
    /// Default WeCom DM recipient scope (e.g. `"user--zhangsan"`). Auto-learned from inbound turns if unset.
    #[serde(default)]
    pub notify_recipient: Option<String>,
    /// Claude Code CLI executable name or full path.
    #[serde(default = "default_claude_bin")]
    pub claude_bin: String,
    /// Extra CLI flags passed to Claude Code.
    #[serde(default)]
    pub claude_extra_args: Vec<String>,
    /// Default safe tools allowed for autonomous Claude Code runs (high-risk git push/delete goes via RiskGate).
    #[serde(default = "default_claude_allowed_tools")]
    pub claude_allowed_tools: Vec<String>,
    /// Codex CLI executable name or full path.
    #[serde(default = "default_codex_bin")]
    pub codex_bin: String,
    /// Extra CLI flags passed to `codex exec`.
    #[serde(default)]
    pub codex_extra_args: Vec<String>,
    /// DSH CLI executable name or full path (used to spawn `dsh web --no-open` if no URL is configured).
    #[serde(default = "default_dsh_bin")]
    pub dsh_bin: String,
    /// Port used when ChaoBot manages `dsh web --no-open --port <port>`.
    #[serde(default = "default_dsh_port")]
    pub dsh_port: u16,
    /// Optional already-running DSH Web URL (can include `?token=...`).
    #[serde(default)]
    pub dsh_url: Option<String>,
    /// Optional DSH launch token if not embedded in `dsh_url`.
    #[serde(default)]
    pub dsh_token: Option<String>,
}

fn default_worker() -> WorkerKind {
    WorkerKind::Claude
}
fn default_true() -> bool {
    true
}
fn default_stall_timeout_secs() -> u64 {
    180
}
fn default_turn_timeout_secs() -> u64 {
    1800
}
fn default_claude_bin() -> String {
    "claude".to_string()
}
fn default_claude_allowed_tools() -> Vec<String> {
    vec![
        "Read".into(),
        "Edit".into(),
        "Write".into(),
        "Glob".into(),
        "Grep".into(),
        "Bash".into(),
    ]
}
fn default_codex_bin() -> String {
    "codex".to_string()
}
fn default_dsh_bin() -> String {
    "dsh".to_string()
}
fn default_dsh_port() -> u16 {
    39180
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            default_worker: default_worker(),
            default_repo_root: None,
            worktree_root: None,
            isolate_worktrees_by_default: true,
            stall_timeout_secs: default_stall_timeout_secs(),
            turn_timeout_secs: default_turn_timeout_secs(),
            notify_channel: None,
            notify_recipient: None,
            claude_bin: default_claude_bin(),
            claude_extra_args: Vec::new(),
            claude_allowed_tools: default_claude_allowed_tools(),
            codex_bin: default_codex_bin(),
            codex_extra_args: Vec::new(),
            dsh_bin: default_dsh_bin(),
            dsh_port: default_dsh_port(),
            dsh_url: None,
            dsh_token: None,
        }
    }
}

impl SupervisorConfig {
    /// Load supervisor config from `<workspace>/chaobot-supervisor.toml` (falling back to defaults + env overrides).
    pub fn load(workspace_dir: &Path) -> Self {
        let mut cfg = Self::default();
        let candidates = [
            workspace_dir.join("chaobot-supervisor.toml"),
            workspace_dir.join(".chaobot").join("supervisor.toml"),
        ];
        for path in candidates {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(parsed) = toml::from_str::<SupervisorConfig>(&raw) {
                    cfg = parsed;
                    break;
                }
            }
        }
        if cfg.default_repo_root.is_none() {
            cfg.default_repo_root = Some(workspace_dir.to_path_buf());
        }
        if let Ok(v) = std::env::var("CHAOBOT_DEFAULT_WORKER") {
            if let Some(w) = WorkerKind::parse_loose(&v) {
                cfg.default_worker = w;
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_CLAUDE_BIN") {
            if !v.trim().is_empty() {
                cfg.claude_bin = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_CODEX_BIN") {
            if !v.trim().is_empty() {
                cfg.codex_bin = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_DSH_BIN") {
            if !v.trim().is_empty() {
                cfg.dsh_bin = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_DSH_URL") {
            if !v.trim().is_empty() {
                cfg.dsh_url = Some(v.trim().to_string());
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_DSH_TOKEN") {
            if !v.trim().is_empty() {
                cfg.dsh_token = Some(v.trim().to_string());
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_NOTIFY_RECIPIENT") {
            if !v.trim().is_empty() {
                cfg.notify_recipient = Some(v.trim().to_string());
            }
        }
        if let Ok(v) = std::env::var("CHAOBOT_NOTIFY_CHANNEL") {
            if !v.trim().is_empty() {
                cfg.notify_channel = Some(v.trim().to_string());
            }
        }
        cfg
    }
}

/// Safely truncate UTF-8 strings on a character boundary.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_worker_aliases() {
        assert_eq!(WorkerKind::parse_loose("claude"), Some(WorkerKind::Claude));
        assert_eq!(
            WorkerKind::parse_loose("Claude-Code"),
            Some(WorkerKind::Claude)
        );
        assert_eq!(WorkerKind::parse_loose("CODEX"), Some(WorkerKind::Codex));
        assert_eq!(WorkerKind::parse_loose("dsh"), Some(WorkerKind::Dsh));
        assert_eq!(
            WorkerKind::parse_loose("deepseek"),
            Some(WorkerKind::Dsh)
        );
        assert_eq!(WorkerKind::parse_loose("unknown"), None);
    }

    #[test]
    fn truncates_multibyte_safely() {
        assert_eq!(truncate_chars("你好世界测试", 4), "你好世界…");
        assert_eq!(truncate_chars("short", 10), "short");
    }
}
