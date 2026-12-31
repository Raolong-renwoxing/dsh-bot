use crate::backend::dsh_bridge::{read_dsh_bridge_file_config, DshBridgeStatus};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Active engineering worker type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerKind {
    #[default]
    Dsh,
    Codex,
}

impl<'de> Deserialize<'de> for WorkerKind {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match Option::<String>::deserialize(deserializer)?.as_deref() {
            Some("codex") => Ok(Self::Codex),
            Some("dsh" | "claude") | None => Ok(Self::Dsh),
            Some(_) => Err(serde::de::Error::custom("unknown worker")),
        }
    }
}

impl WorkerKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Dsh => "DSH 桌面端",
            Self::Codex => "Codex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalExecution {
    Running,
    Succeeded,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    WaitingInput,
    WaitingApproval,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatusTone {
    Muted,
    Mist,
    Amber,
    Green,
    Red,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskDisplayState {
    pub code: &'static str,
    pub label: &'static str,
    pub next_step: &'static str,
    pub tone: TaskStatusTone,
}

#[allow(clippy::too_many_arguments)]
pub fn task_display_state(
    status: &str,
    archived: bool,
    needs_review: bool,
    attempt_id: &str,
    has_receipt: bool,
    receipt_accepted: bool,
    receipt_started: bool,
    receipt_reconciling: bool,
    has_local_approval: bool,
) -> TaskDisplayState {
    use TaskStatusTone::*;
    if archived {
        return TaskDisplayState {
            code: "archived",
            label: "已归档",
            next_step: "",
            tone: Muted,
        };
    }
    if status == "cancelled" && !attempt_id.starts_with("apr-") {
        return TaskDisplayState {
            code: if needs_review { "needs_review" } else { "cancelled" },
            label: "已停止本机跟踪",
            next_step: if needs_review { "远端状态未知，请在 DSH 核对原会话" } else { "" },
            tone: if needs_review { Amber } else { Muted },
        };
    }
    if needs_review {
        return TaskDisplayState {
            code: "needs_review",
            label: "送达/结果待核对",
            next_step: "请核对原 DSH 会话和工作区变更，再点击「已核对」或「重新核对」",
            tone: Amber,
        };
    }
    match status {
        "running" if receipt_reconciling => TaskDisplayState {
            code: "reconciling",
            label: "正在核对 DSH 回执",
            next_step: "自动核对中，未重发指令",
            tone: Mist,
        },
        "running" if !has_receipt => TaskDisplayState {
            code: "registered",
            label: "本机已登记 · 等待受理",
            next_step: "正在提交给 DSH，请等待受理回执",
            tone: Mist,
        },
        "running" if !receipt_accepted => TaskDisplayState {
            code: "awaiting_ack",
            label: "已提交 · 等待 DSH 确认",
            next_step: "尚未收到 DSH 受理回执，请勿重复派单",
            tone: Mist,
        },
        "running" if !receipt_started => TaskDisplayState {
            code: "accepted",
            label: "DSH 已受理",
            next_step: "等待 DSH 确认开始执行，请勿重复派单",
            tone: Mist,
        },
        "running" => TaskDisplayState {
            code: "executing",
            label: "DSH 执行中",
            next_step: "DSH 已受理并正在执行",
            tone: Mist,
        },
        "queued" if has_receipt => TaskDisplayState {
            code: "dsh_queued",
            label: "DSH 排队中",
            next_step: "任务已在 DSH 队列中等待开始执行，请勿重复派单",
            tone: Mist,
        },
        "queued" => TaskDisplayState {
            code: "queued",
            label: "本机排队中",
            next_step: "等待开始处理",
            tone: Muted,
        },
        "waiting_approval" if has_local_approval || attempt_id.starts_with("apr-") => {
            TaskDisplayState {
                code: "waiting_local_approval",
                label: "等待本机审批",
                next_step: "请在本机审批卡或已绑定的企微私聊确认",
                tone: Amber,
            }
        }
        "waiting_approval" => TaskDisplayState {
            code: "waiting_dsh_approval",
            label: "请在 DSH 桌面端确认",
            next_step: "请到 DSH 桌面端核对权限请求，这里与企微不会放行",
            tone: Amber,
        },
        "waiting_input" if receipt_reconciling => TaskDisplayState {
            code: "waiting_dsh_input",
            label: "请在 DSH 桌面端回答",
            next_step: "原连接已结束，请到 DSH 桌面端回答",
            tone: Amber,
        },
        "waiting_input" => TaskDisplayState {
            code: "waiting_input",
            label: "等待回答",
            next_step: "可在原企微聊天或 DSH 桌面端直接回答",
            tone: Amber,
        },
        "paused" => TaskDisplayState {
            code: "paused",
            label: "已暂停",
            next_step: "如需继续请重新说明下一步",
            tone: Muted,
        },
        "completed" => TaskDisplayState {
            code: "completed",
            label: "已完成",
            next_step: "",
            tone: Green,
        },
        "failed" => TaskDisplayState {
            code: "failed",
            label: "执行失败",
            next_step: "请查看错误说明后再决定是否重试",
            tone: Red,
        },
        "cancelled" => TaskDisplayState {
            code: "cancelled",
            label: "已取消",
            next_step: "",
            tone: Muted,
        },
        _ => TaskDisplayState {
            code: "unknown",
            label: "状态待核对",
            next_step: "请核对原会话实际状态",
            tone: Amber,
        },
    }
}

impl WorkerTask {
    pub fn display_state(&self) -> TaskDisplayState {
        let status = match self.status {
            TaskStatus::Queued => "queued",
            TaskStatus::Running => "running",
            TaskStatus::WaitingInput => "waiting_input",
            TaskStatus::WaitingApproval => "waiting_approval",
            TaskStatus::Paused => "paused",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        };
        let (has_receipt, accepted, reconciling) = match self.dsh_receipt.as_ref() {
            Some(r) => (true, r.accepted, r.reconciling),
            None => (false, false, false),
        };
        task_display_state(
            status,
            self.archived,
            self.needs_review,
            &self.attempt_id,
            has_receipt,
            accepted,
            self.dsh_receipt.as_ref().is_some_and(|r| r.started),
            reconciling,
            false,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighRiskCategory {
    GitPush,
    DeleteBranchOrTag,
    DeleteFiles,
    MergeBranchOrPr,
    DestructiveGitReset,
}

impl HighRiskCategory {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::GitPush => "推送远端 (git push)",
            Self::DeleteBranchOrTag => "删除分支/标签",
            Self::DeleteFiles => "删除文件/目录",
            Self::MergeBranchOrPr => "合并分支 / PR",
            Self::DestructiveGitReset => "破坏性 Git 重置/清理",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthServiceItem {
    pub id: String,
    pub label: String,
    pub state: String,
    pub latency_ms: Option<u64>,
    pub detail: String,
    pub fix_tab: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthSnapshot {
    pub daemon_online: bool,
    pub mode: String,
    pub endpoint: String,
    pub uptime_secs: u64,
    pub services: Vec<HealthServiceItem>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolScanItem {
    pub worker: WorkerKind,
    pub name: String,
    pub bin_path: String,
    pub installed: bool,
    pub logged_in: bool,
    pub version: Option<String>,
    pub latency_ms: Option<u64>,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredModelConfig {
    pub provider: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StoredWeComConfig {
    pub enabled: bool,
    pub bot_id: String,
    pub secret: String,
    #[serde(default)]
    pub allowed_user_id: String,
    #[serde(default)]
    pub share_desktop: bool,
}

fn default_bridge_port() -> u16 {
    read_dsh_bridge_file_config().0
}

fn default_bridge_token() -> String {
    read_dsh_bridge_file_config().1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsConfig {
    #[serde(default)]
    pub default_worker: WorkerKind,
    #[serde(default)]
    pub default_repo_root: String,
    #[serde(default = "default_bridge_port")]
    pub dsh_bridge_port: u16,
    #[serde(default = "default_bridge_token")]
    pub dsh_bridge_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetyConfig {
    pub require_high_risk_approval: bool,
    pub isolate_worktrees_by_default: bool,
    pub stall_timeout_secs: u64,
    pub turn_timeout_secs: u64,
    pub max_concurrent_tasks: u32,
    pub high_risk_actions: Vec<HighRiskCategory>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredConfig {
    pub is_configured: bool,
    pub model: StoredModelConfig,
    pub wecom: StoredWeComConfig,
    pub tools: ToolsConfig,
    pub safety: SafetyConfig,
}

impl Default for StoredConfig {
    fn default() -> Self {
        let default_repo = std::env::current_dir()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| ".".to_string());
        let (bridge_port, bridge_token) = read_dsh_bridge_file_config();
        Self {
            is_configured: false,
            model: StoredModelConfig {
                provider: "openai-compatible".into(),
                base_url: "https://api.deepseek.com/v1".into(),
                model_name: "deepseek-chat".into(),
                api_key: String::new(),
            },
            wecom: StoredWeComConfig {
                enabled: false,
                bot_id: String::new(),
                secret: String::new(),
                allowed_user_id: "*".into(),
                share_desktop: false,
            },
            tools: ToolsConfig {
                default_worker: WorkerKind::Dsh,
                default_repo_root: default_repo,
                dsh_bridge_port: bridge_port,
                dsh_bridge_token: bridge_token,
            },
            safety: SafetyConfig {
                require_high_risk_approval: true,
                isolate_worktrees_by_default: false,
                stall_timeout_secs: 180,
                turn_timeout_secs: 1800,
                max_concurrent_tasks: 3,
                high_risk_actions: vec![
                    HighRiskCategory::GitPush,
                    HighRiskCategory::DeleteBranchOrTag,
                    HighRiskCategory::DeleteFiles,
                    HighRiskCategory::MergeBranchOrPr,
                    HighRiskCategory::DestructiveGitReset,
                ],
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskedModelConfig {
    pub provider: String,
    pub base_url: String,
    pub model_name: String,
    pub has_api_key: bool,
    pub masked_api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskedWeComConfig {
    pub enabled: bool,
    pub bot_id: String,
    pub has_secret: bool,
    pub masked_secret: String,
    #[serde(default)]
    pub allowed_user_id: String,
    #[serde(default)]
    pub share_desktop: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskedConfig {
    pub is_configured: bool,
    pub model: MaskedModelConfig,
    pub wecom: MaskedWeComConfig,
    pub tools: ToolsConfig,
    pub safety: SafetyConfig,
}

impl StoredConfig {
    pub fn to_masked(&self) -> MaskedConfig {
        MaskedConfig {
            is_configured: self.is_configured,
            model: MaskedModelConfig {
                provider: self.model.provider.clone(),
                base_url: self.model.base_url.clone(),
                model_name: self.model.model_name.clone(),
                has_api_key: !self.model.api_key.trim().is_empty(),
                masked_api_key: mask_secret(&self.model.api_key),
            },
            wecom: MaskedWeComConfig {
                enabled: self.wecom.enabled,
                bot_id: self.wecom.bot_id.clone(),
                has_secret: !self.wecom.secret.trim().is_empty(),
                masked_secret: mask_secret(&self.wecom.secret),
                allowed_user_id: self.wecom.allowed_user_id.clone(),
                share_desktop: self.wecom.share_desktop,
            },
            tools: self.tools.clone(),
            safety: self.safety.clone(),
        }
    }
}

pub fn mask_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••••".into();
    }
    let prefix: String = chars[..3].iter().collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}••••••••••••••••{suffix}")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelUpdateInput {
    pub provider: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeComUpdateInput {
    pub enabled: bool,
    pub bot_id: String,
    pub secret: Option<String>,
    #[serde(default)]
    pub allowed_user_id: String,
    #[serde(default)]
    pub share_desktop: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigUpdatePayload {
    pub model: ModelUpdateInput,
    pub wecom: WeComUpdateInput,
    pub tools: ToolsConfig,
    pub safety: SafetyConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectivityTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub fix_hint: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct ResumeQuestion {
    pub focus: super::routing::Focus,
    pub title: String,
    pub connection: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionStep {
    pub id: String,
    pub tool: String,
    pub summary: String,
    pub duration_ms: u64,
    pub status: String,
    pub output: Option<String>,
    // Only a live, host-issued question can be answered on the next turn.
    // Never restore this authority from history after a restart.
    #[serde(skip)]
    pub(super) resume_question: Option<Box<ResumeQuestion>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<ApprovalExecution>,
    pub id: String,
    pub task_id: String,
    pub worker: WorkerKind,
    pub category: HighRiskCategory,
    pub action_label: String,
    pub target_path: String,
    pub branch_name: Option<String>,
    pub command_preview: String,
    pub impact_summary: String,
    pub status: String,
    pub decided_at: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineErrorCardData {
    pub id: String,
    pub title: String,
    pub reason: String,
    pub fix_label: String,
    pub fix_tab: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub session_id: String,
    pub role: String,
    pub source: Option<String>,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub created_at: String,
    pub streaming: Option<bool>,
    pub steps: Option<Vec<ExecutionStep>>,
    pub dispatch_task_id: Option<String>,
    pub approval_id: Option<String>,
    pub error_card: Option<InlineErrorCardData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshReceipt {
    pub request_id: String,
    pub session_id: String,
    pub host_home: String,
    pub submitted_at_ms: i64,
    // Never restore a live connection capability in a new process.
    #[serde(skip)]
    pub bridge_generation: Option<u64>,
    pub accepted: bool,
    #[serde(default)]
    pub started: bool,
    pub reconciling: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<DshProof>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshProof {
    pub request_seq: u64,
    pub first_turn: u64,
    pub final_turn: u64,
    pub end_seq: u64,
    pub tool_results: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerTask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dsh_receipt: Option<DshReceipt>,
    #[serde(default)]
    pub attempt_id: String,
    #[serde(default)]
    pub needs_review: bool,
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
    pub archived: bool,
    pub unread: bool,
    pub last_prompt: String,
    pub last_output_preview: String,
    pub diff_summary: Option<String>,
    pub diff_patch: Option<Arc<str>>,
    pub terminal_tail: Option<Vec<String>>,
    pub error_message: Option<String>,
    #[serde(default)]
    pub deliver_files_to_wecom: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_files: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineItem {
    pub id: String,
    pub name: String,
    pub description: String,
    pub cron: String,
    pub cron_label: String,
    pub worker: WorkerKind,
    pub repo_root: String,
    pub enabled: bool,
    pub running: bool,
    pub last_status: String,
    pub last_run_at: Option<String>,
    pub last_summary: String,
    pub next_run_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub session_id: Option<String>,
    pub worker: Option<WorkerKind>,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) mobile_cards: HashMap<String, super::mobile::Card>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) mobile_outbox: HashMap<String, super::mobile::Notice>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) pending_dispatches: HashMap<String, super::routing::PendingDispatch>,
    // The desktop timeline stays unified. Model context and follow-ups are private to a conversation.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) master_scopes: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(super) focus: HashMap<String, super::routing::Focus>,
    /// Only active tool loops. Finished traces move to the corresponding assistant message.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub active_turns: HashMap<String, Vec<ExecutionStep>>,
    #[serde(default, skip_serializing_if = "std::collections::VecDeque::is_empty")]
    pub wecom_receipts: std::collections::VecDeque<(String, String)>,
    pub task_counter: u64,
    pub tasks: Vec<WorkerTask>,
    pub messages: HashMap<String, Vec<Arc<ChatMessage>>>,
    pub approvals: HashMap<String, ApprovalRequest>,
    pub routines: Vec<RoutineItem>,
    pub activities: Vec<ActivityEvent>,
    pub daemon_logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapResponse {
    pub health: HealthSnapshot,
    pub config: MaskedConfig,
    pub tool_scans: Vec<ToolScanItem>,
    pub dsh_bridge: DshBridgeStatus,
    #[serde(flatten)]
    pub(super) execution: super::history::ExecutionSnapshot,
    pub daemon_logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum WsServerEvent {
    HealthUpdate { health: HealthSnapshot },
    DshBridgeUpdate { dsh_bridge: DshBridgeStatus },
    TaskUpdated { task: WorkerTask },
    MessageAdded { message: Arc<ChatMessage> },
    MessageDelta { session_id: &'static str, turn_id: String, delta: String, done: bool },
    ApprovalRequested { approval: ApprovalRequest },
    ApprovalResolved { approval: ApprovalRequest },
    ActivityAdded { activity: ActivityEvent },
    RoutineUpdated { routine: RoutineItem },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bridge_event_matches_desktop_contract() {
        let bridge = crate::backend::dsh_bridge::DshDesktopBridge::new();
        let dsh_bridge = bridge.status_snapshot(3091, false).await;
        let value = serde_json::to_value(WsServerEvent::DshBridgeUpdate { dsh_bridge }).unwrap();
        assert_eq!(value["type"], "dsh_bridge_update");
        assert_eq!(value["dshBridge"]["connected"], false);
        assert!(value["dshBridge"]["workspaces"].is_array());
    }

    #[test]
    fn wecom_accepts_bot_credentials_and_defaults_to_everyone() {
        let input: WeComUpdateInput = serde_json::from_str(
            r#"{"enabled":true,"botId":"bot","secret":"test"}"#,
        ).unwrap();
        assert_eq!(input.bot_id, "bot");
        assert_eq!(StoredConfig::default().wecom.allowed_user_id, "*");
    }

    #[test]
    fn codex_is_distinct_from_legacy_dsh_values() {
        let w1: WorkerKind = serde_json::from_str("\"claude\"").unwrap();
        let w2: WorkerKind = serde_json::from_str("\"codex\"").unwrap();
        let w3: WorkerKind = serde_json::from_str("\"dsh\"").unwrap();
        assert_eq!(w1, WorkerKind::Dsh);
        assert_eq!(w2, WorkerKind::Codex);
        assert_eq!(w3, WorkerKind::Dsh);
    }

    #[test]
    fn legacy_stored_config_deserializes_without_losing_api_key() {
        let legacy_json = r#"{
            "isConfigured": true,
            "model": {
                "provider": "openai-compatible",
                "baseUrl": "https://api.deepseek.com/v1",
                "modelName": "deepseek-reasoner",
                "apiKey": "sk-secret-12345"
            },
            "wecom": {
                "enabled": false,
                "corpId": "",
                "agentId": "",
                "botId": "",
                "secret": "",
                "allowedUserId": ""
            },
            "tools": {
                "defaultWorker": "claude",
                "defaultRepoRoot": "E:/dsh-bot",
                "claudeBin": "claude",
                "codexBin": "codex",
                "dshBin": "dsh",
                "dshPort": 39180
            },
            "safety": {
                "requireHighRiskApproval": true,
                "isolateWorktreesByDefault": true,
                "stallTimeoutSecs": 180,
                "turnTimeoutSecs": 1800,
                "maxConcurrentTasks": 3,
                "highRiskActions": ["git_push"]
            }
        }"#;
        let parsed: StoredConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.model.api_key, "sk-secret-12345");
        assert_eq!(parsed.tools.default_worker, WorkerKind::Dsh);
        assert_eq!(parsed.tools.default_repo_root, "E:/dsh-bot");
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DshOptions {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub permission: Option<String>,
    pub agent_teams: Option<bool>,
}

impl DshOptions {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.reasoning_effort.is_none() && self.permission.is_none() && self.agent_teams.is_none()
    }
}
