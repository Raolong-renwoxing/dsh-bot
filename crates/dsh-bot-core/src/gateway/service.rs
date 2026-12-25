pub(crate) mod cards;
use cards::{parse_key as parse_route_card_key, Action as CardAction};
mod desktop;
mod quotes;
mod harness;
pub mod agent;
use harness::{surface_id, ASSISTANT, LOCAL};
#[cfg(test)]
use harness::MAIN_CHAT;
pub use desktop::{DesktopGuide, DesktopSession, SessionAction};

use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

use crate::bots::{
    BotActor, BotModelSelection, BotProfile, BotRegistry, ChatBinding,
};
use crate::config::{
    detect_legacy_wecom_channels, mask_secret_id, parse_dsh_launch_url, AppConfig,
    DshConnectionConfig, DshConnectionMode, GroupPolicy, PolicyConfig, TranslatorConfig,
    WeComChannelConfig, WeComRoutingMode,
};
use crate::dsh::{
    DirectoryListingView, DshConnectionState, DshInboundEvent, DshModelInfo,
    DshPermissionPresetInfo, DshProcessManager, DshStatusSnapshot, DshWebClient,
    RemoteEventOutcome,
};
use crate::fs_util::{resolve_data_dir, resolve_dsh_home, InstanceLock};
use crate::gateway::approval::{ApprovalBroker, ApprovalDecision, ApprovalRequest, PendingApprovalView};
use crate::gateway::audit::{build_timeline_summary, AuditEntry, AuditLog};
use crate::gateway::escape::{parse_escape_command, EscapeCommand};
use crate::gateway::habits::{extract_habits, habit_summary, render_habits, HABIT_TOPIC};
use crate::gateway::guide::{
    parse_guide_reply, AfterOpen, EffortChoice, GuideOption, GuideReply, GuideState, GuideStep, ModelChoice,
    SessionMode, EFFORT_LEVELS,
};
use crate::gateway::questions::{QuestionBroker, QuestionOption, QuestionOutcome, QuestionPromptItem};
use crate::gateway::routing::{
    is_option_reply, looks_like_routing, parse_confirmation_reply, parse_dispatch_confirmation,
    parse_route, parse_strict_confirmation, sanitize_task, ControlOps, ModelRef, RouteDecision,
    SessionRef, WorkspaceRef,
};
use crate::gateway::source::{
    MessageSource, QuoteResolution, SentMessage, SentRegistry, CONTROL_LABEL,
};
use crate::gateway::stream::{PendingDelegationReport, StreamDispatcher};
use crate::gateway::translator::{TranslatorClient, TranslatorTestResult};
use crate::gateway::workspace_guard::{
    resolve_effective_cwd, same_directory, WorkspaceCandidate,
};
use crate::memory::{MemoryAddress, MemoryScope, MemoryStore};
use crate::schedule::bridge::format_schedule_push_markdown;
use crate::schedule::ScheduleBridge;
use crate::wecom::{
    ChannelStatusSnapshot, SimpleTemplateCardSpec, TemplateCardAction,
    TemplateCardField, WeComCallbacks, WeComCardEvent, WeComChannel, WeComEnterChatEvent,
    WeComInboundMessage, WeComQrManager,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatusSnapshot {
    pub enabled: bool,
    pub running: bool,
    pub url: String,
    pub port: u16,
    pub token: String,
    pub registered_in_dsh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppOverview {
    pub dsh: DshStatusSnapshot,
    pub mcp: McpStatusSnapshot,
    pub channels: Vec<ChannelStatusSnapshot>,
    pub bots_count: usize,
    pub schedules_count: usize,
    pub active_schedules_count: usize,
    pub pending_approvals: Vec<PendingApprovalView>,
    pub pending_route_confirmations: Vec<PendingRouteView>,
    pub running_sessions: Vec<RunningSessionView>,
    pub desktop_sessions: Vec<DesktopSession>,
    pub desktop_guides: Vec<DesktopGuide>,
    pub pending_questions_count: usize,
    pub pending_questions: Vec<crate::gateway::questions::QuestionView>,
    pub desktop_chat_keys: HashMap<String,String>,
    pub recent_audit: Vec<AuditEntry>,
    pub memory_count: usize,
    pub data_dir: String,
}

/// One DSH session currently executing (or dispatched and awaiting a
/// reply), for the desktop timeline / second layer and WeCom queries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningSessionView {
    pub session_id: String,
    pub title: String,
    pub cwd: Option<String>,
    /// "running" = DSH session/list reports active; "awaiting" =
    /// bridge dispatched a turn and no final reply has landed yet.
    pub state: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogsView {
    pub models: Vec<DshModelInfo>,
    pub permission_presets: Vec<DshPermissionPresetInfo>,
    pub workspaces: Vec<WorkspaceCandidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeComChannelUpsertInput {
    pub id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub bot_id: Option<String>,
    pub secret: Option<String>,
    pub routing_mode: Option<WeComRoutingMode>,
    pub default_bot_id: Option<String>,
    pub group_policy: Option<GroupPolicy>,
    pub group_allow_from: Option<Vec<String>>,
    pub allow_all_users: Option<bool>,
    pub allowed_user_ids: Option<Vec<String>>,
    pub desktop_chat_id: Option<String>,
}

/// What the settings UI may see: never the full API key.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslatorConfigView {
    pub enabled: bool,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub has_api_key: bool,
    pub masked_api_key: String,
    pub timeout_ms: u64,
    pub polish_output: bool,
    pub min_confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslatorConfigInput {
    pub enabled: bool,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    /// `None`/empty keeps the saved key; `clear_api_key` removes it.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub timeout_ms: u64,
    #[serde(default = "default_true_input")]
    pub polish_output: bool,
    #[serde(default)]
    pub min_confidence: f64,
}

fn default_true_input() -> bool {
    true
}

impl TranslatorConfigView {
    fn from_config(cfg: &TranslatorConfig) -> Self {
        Self {
            enabled: cfg.enabled,
            provider: cfg.provider.clone(),
            base_url: cfg.base_url.clone(),
            model: cfg.model.clone(),
            has_api_key: !cfg.api_key.trim().is_empty(),
            masked_api_key: mask_secret_id(cfg.api_key.trim()),
            timeout_ms: cfg.clamped_timeout_ms(),
            polish_output: cfg.polish_output,
            min_confidence: cfg.clamped_min_confidence(),
        }
    }
}

/// One held routing decision waiting for a numbered reply. The task text
/// is stored here so a switch+task sentence is delivered exactly once,
/// after the user picks — never dropped, never duplicated.
#[derive(Debug, Clone)]
#[allow(dead_code)] // legacy pending variants kept for in-flight confirmations
enum PendingRouteCandidate {
    StopSession(String),
    Tool(harness::Tool),
    Workspace(WorkspaceRef),
    Session(SessionRef),
    Model(ModelRef),
    /// Create a fresh session in the current project on confirmation.
    NewSession,
    /// Deliver an approved task directly to the currently bound session.
    SendTask,
    QuotedTask { session: String, path: String },
    ReopenQuote(WorkspaceRef, Vec<String>),
    Control { ops: ControlOps, model: Option<(String, String, String)> },
    /// Final guided-open-session plan, all four elements collected.
    Guide(GuideState),
    ModelChoice { ops: ControlOps, provider: String, model: String, name: String },
}

#[derive(Debug, Clone)]
struct PendingRouteConfirmation {
    confirm_id: String,
    candidates: Vec<PendingRouteCandidate>,
    task: Option<String>,
    attachment_paths: Vec<String>,
    /// Kept for audit/debug context; delivery uses `task` only.
    #[allow(dead_code)]
    original_text: String,
    original_message_id: String,
    /// True when the user is confirming a workspace outside the
    /// registered/allowed roots; the guard is not re-applied.
    guard_override: bool,
    expires_at: std::time::Instant,
    /// Confirmation is scoped to the originating conversation.
    heading: String,
    bot_id: String,
    /// Only single-action confirmations can be approved from the desktop.
    actionable: bool,
    session_id: Option<String>,
}

/// Desktop view of a pending route confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRouteView {
    pub confirm_id: String,
    pub bot_id: String,
    pub heading: String,
    pub guard_override: bool,
    pub can_back: bool,
    pub reopen_quote: bool,
}

fn strip_md_inline(s: &str) -> String {
    s.replace("**", "").replace('`', "").trim().to_string()
}

fn build_route_confirm_card(
    confirm_id: &str,
    heading: &str,
    guard_override: bool,
) -> SimpleTemplateCardSpec {
    let mut intent = String::new();
    let mut command = String::new();
    for line in heading.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("- **意图**：") {
            intent = strip_md_inline(v);
        } else if let Some(v) = trimmed.strip_prefix("- **将执行**：") {
            command = strip_md_inline(v);
        }
    }
    if intent.is_empty() {
        intent = if guard_override {
            "目录超出白名单".to_string()
        } else {
            "执行控制操作".to_string()
        };
    }
    if command.is_empty() {
        command = strip_md_inline(heading);
    }
    SimpleTemplateCardSpec {
        title: if guard_override {
            "确认高风险操作".to_string()
        } else {
            "确认执行操作".to_string()
        },
        subtitle: Some(intent),
        body: Some(command),
        task_id: confirm_id.to_string(),
        selection: Vec::new(),
        actions: vec![
            TemplateCardAction {
                key: format!("route:{confirm_id}:approve"),
                text: if guard_override { "确认切换" } else { "批准执行" }.to_string(),
                style: if guard_override { "danger" } else { "primary" }.to_string(),
            },
            TemplateCardAction {
                key: format!("route:{confirm_id}:cancel"),
                text: "取消".to_string(),
                style: "default".to_string(),
            },
        ],
        source_desc: Some("主助理".to_string()),
        source_desc_color: Some(if guard_override { 2 } else { 0 }),
        danger: guard_override,
        fields: Vec::new(),
        links: Vec::new(),
        footer: Some("10 分钟内有效".to_string()),
    }
}


/// Render the running sessions/tasks answer. DSH `active` flags are
/// the truth; bridge-awaiting turns are labelled as such.
fn render_running_sessions(running: &[RunningSessionView], dsh_connected: bool) -> String {
    if !dsh_connected && running.is_empty() {
        return "执行器还没连接，看不到 DSH 的运行状态。连上之后再问我「哪些任务在跑」。".to_string();
    }
    if running.is_empty() {
        return "现在没有正在执行的会话/任务。已投递的任务都已回复，或还没派活。".to_string();
    }
    let mut lines = vec![format!("正在执行的会话/任务共 {} 个：", running.len())];
    for (i, r) in running.iter().enumerate() {
        let state = if r.state == "running" { "执行中" } else { "已投递待回复" };
        let cwd = r.cwd.as_deref().map(|c| format!("（`{c}`）")).unwrap_or_default();
        lines.push(format!("{}. [{}] {}{}", i + 1, state, r.title, cwd));
    }
    lines.push("想停掉当前任务回复「停一下」；想看某个会话直接引用它上次的回复。".to_string());
    lines.join("\n")
}

/// Unified confirmation card header: always shows the understood intent
/// and the exact DSH command that will run once the user approves.
fn format_confirm_heading(intent: &str, command: &str) -> String {
    format!(
        "请确认意图与即将执行的命令：\n- **意图**：{intent}\n- **将执行**：{command}\n（批准前 DSH 那边不会收到任何操作）"
    )
}

/// One-line task summary for the pre-dispatch confirmation card.
fn summarize_task(task: &str) -> String {
    let one_line = task.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > 120 {
        format!("{}…", one_line.chars().take(120).collect::<String>())
    } else {
        one_line
    }
}

fn search_candidates(val: &Value, sessions: &[SessionRef]) -> Vec<PendingRouteCandidate> {
    let mut seen = HashSet::new();
    val["results"].as_array().or_else(|| val["sessions"].as_array())
        .or_else(|| val["items"].as_array()).or_else(|| val.as_array())
        .into_iter().flatten().filter_map(|item| {
            let id = item["sessionId"].as_str().or_else(|| item["id"].as_str())?;
            if id.is_empty() || !seen.insert(id) { return None; }
            let s = sessions.iter().find(|s| s.id == id).cloned().unwrap_or_else(|| SessionRef {
                id: id.to_owned(), title: item["title"].as_str().or(item["name"].as_str()).unwrap_or("未命名对话").into(),
                cwd: item["cwd"].as_str().map(str::to_owned),
            });
            s.cwd.as_ref().filter(|p| !p.is_empty())?;
            Some(PendingRouteCandidate::Session(s))
        }).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GatewayEvent {
    StateChanged { reason: String },
    DshLog { line: String },
}

#[derive(Debug, Clone)]
pub struct SessionRuntimeMeta {
    pub workspace_path: Option<String>,
    pub chat_key: Option<String>,
    pub channel_id: Option<String>,
    pub chat_id: Option<String>,
    pub chat_type: Option<String>,
    pub bot_id: String,
    pub hop_count: u32,
}

pub struct GatewayService {
    agent: agent::AgentStore,
    model_edit: tokio::sync::Mutex<()>,
    pub dsh_home: PathBuf,
    pub data_dir: PathBuf,
    pub attachments_dir: PathBuf,
    pub config_path: PathBuf,

    pub config: RwLock<AppConfig>,
    pub bots: Mutex<BotRegistry>,
    pub memory: Mutex<MemoryStore>,
    pub schedules: tokio::sync::Mutex<ScheduleBridge>,
    pub audit: Arc<AuditLog>,
    pub qr: Arc<WeComQrManager>,
    pub dsh: Arc<DshWebClient>,
    pub dsh_process: DshProcessManager,
    pub approvals: Arc<ApprovalBroker>,
    pub questions: Arc<QuestionBroker>,
    pub dispatcher: Arc<StreamDispatcher>,

    local: Arc<WeComChannel>,
    channels: RwLock<HashMap<String, Arc<WeComChannel>>>,
    channel_edits: tokio::sync::Mutex<()>,
    shared_peer: Mutex<Option<(String, String)>>,
    session_meta: Mutex<HashMap<String, SessionRuntimeMeta>>,
    last_active_session: Mutex<Option<String>>,
    pending_approval_events: Mutex<HashMap<String, String>>, // dsh event_id -> approval_id
    pending_question_events: Mutex<HashMap<String, String>>, // dsh event_id -> call_id
    pending_route_confirmations: Mutex<HashMap<String, PendingRouteConfirmation>>,
    pending_guides: Mutex<HashMap<String, GuideState>>,
    sent_messages: Mutex<SentRegistry>,
    models_cache: Mutex<Option<(std::time::Instant, Vec<DshModelInfo>)>>,
    session_change: tokio::sync::Mutex<()>,
    desktop_send_cancel: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    dsh_state: Mutex<(DshConnectionState, Option<String>, String)>,
    mcp_runtime: Mutex<(bool, u16, bool)>, // (running, bound_port, registered_in_dsh)
    lock: Mutex<Option<InstanceLock>>,
    events_tx: broadcast::Sender<GatewayEvent>,
}

fn bind_assistant(channel: &mut WeComChannelConfig) {
    channel.routing_mode = WeComRoutingMode::Portal;
    channel.default_bot_id = ASSISTANT.into();
}

impl GatewayService {
    pub fn new(custom_data_dir: Option<PathBuf>) -> Result<Arc<Self>> {
        Self::from_dirs(custom_data_dir.unwrap_or_else(resolve_data_dir), resolve_dsh_home())
    }

    fn from_dirs(data_dir:PathBuf,dsh_home:PathBuf) -> Result<Arc<Self>> {
        let attachments_dir = data_dir.join("attachments");
        let config_path = data_dir.join("app-config.json");

        std::fs::create_dir_all(&data_dir)?;
        let cfg = AppConfig::load(&config_path).unwrap_or_default();
        // Ensure MCP token exists
        let mut cfg = cfg;
        for channel in &mut cfg.channels { bind_assistant(channel); }
        if cfg.mcp.token.trim().is_empty() {
            cfg.mcp.token = crate::config::generate_mcp_token();
            let _ = cfg.save(&config_path);
        }

        let mut bots = BotRegistry::new(&data_dir);
        bots.load()?;
        let memory = MemoryStore::new(&data_dir);
        memory.ensure_layout()?;
        let mut schedules = ScheduleBridge::new(&data_dir);
        schedules.load()?;

        let audit = Arc::new(AuditLog::new(&data_dir));
        let qr = Arc::new(WeComQrManager::new());
        let dsh = Arc::new(DshWebClient::new());
        let dsh_process = DshProcessManager::new(data_dir.clone());
        let (events_tx, _) = broadcast::channel(256);

        let initial_throttle = cfg.policy.stream_throttle_ms;
        let initial_appr_to = cfg.policy.approval_timeout_secs;
        let initial_q_to = cfg.policy.question_timeout_secs;

        let agent = agent::AgentStore::open(&data_dir, &cfg.translator)?;
        let local = harness::local_adapter(&attachments_dir)?;
        let svc = Arc::new_cyclic(|weak: &std::sync::Weak<GatewayService>| {
            let w_thr = weak.clone();
            let dispatcher = Arc::new(StreamDispatcher::new(move || {
                w_thr
                    .upgrade()
                    .and_then(|s| s.config.try_read().ok().map(|c| c.policy.stream_throttle_ms))
                    .unwrap_or(initial_throttle)
            }));

            let w_ato = weak.clone();
            let w_acard = weak.clone();
            let approvals = Arc::new(ApprovalBroker::new(
                move || {
                    w_ato
                        .upgrade()
                        .and_then(|s| s.config.try_read().ok().map(|c| c.policy.approval_timeout_secs))
                        .unwrap_or(initial_appr_to)
                },
                move |ch_id, chat_id, card| {
                    if let Some(s) = w_acard.upgrade() {
                        s.notify_state_changed("pending-input");
                        if ch_id == LOCAL { return; }
                        tokio::spawn(async move {
                            if let Some(ch) = s.get_channel(&ch_id).await {
                                let _ = ch.send_template_card(&chat_id, &card, None).await;
                            }
                        });
                    }
                },
            ));

            let w_qto = weak.clone();
            let w_qcard = weak.clone();
            let w_qmd = weak.clone();
            let questions = Arc::new(QuestionBroker::new(
                move || {
                    w_qto
                        .upgrade()
                        .and_then(|s| s.config.try_read().ok().map(|c| c.policy.question_timeout_secs))
                        .unwrap_or(initial_q_to)
                },
                move |ch_id, chat_id, card| {
                    if let Some(s) = w_qcard.upgrade() {
                        s.notify_state_changed("pending-input");
                        if ch_id == LOCAL { return; }
                        tokio::spawn(async move {
                            if let Some(ch) = s.get_channel(&ch_id).await {
                                let fallback = card.task_id.starts_with("q-").then(|| {
                                    let mut text = cards::page_fallback(&card);
                                    if let Some(body) = &card.body { text = format!("{body}\n{text}"); }
                                    text
                                });
                                let _ = ch.send_card_with_fallback(&chat_id, &card, None, fallback.as_deref()).await;
                            }
                        });
                    }
                },
                move |ch_id, chat_id, md| {
                    if let Some(s) = w_qmd.upgrade() {
                        s.notify_state_changed("pending-input");
                        if ch_id == LOCAL { return; }
                        tokio::spawn(async move {
                            if let Some(ch) = s.get_channel(&ch_id).await {
                                let _ = ch.proactive_send_markdown(&chat_id, &md).await;
                            }
                        });
                    }
                },
            ));

            let init_port = cfg.mcp.port;
            Self {
                agent,
                model_edit: Default::default(),
                dsh_home,
                data_dir,
                attachments_dir,
                config_path,
                config: RwLock::new(cfg),
                bots: Mutex::new(bots),
                memory: Mutex::new(memory),
                schedules: tokio::sync::Mutex::new(schedules),
                audit,
                qr,
                dsh,
                dsh_process,
                approvals,
                questions,
                dispatcher,
                local,
                channels: RwLock::new(HashMap::new()),
                channel_edits: tokio::sync::Mutex::new(()),
                shared_peer: Mutex::new(None),
                session_meta: Mutex::new(HashMap::new()),
                last_active_session: Mutex::new(None),
                pending_approval_events: Mutex::new(HashMap::new()),
                pending_question_events: Mutex::new(HashMap::new()),
                pending_route_confirmations: Mutex::new(HashMap::new()),
                pending_guides: Mutex::new(HashMap::new()),
                sent_messages: Mutex::new(SentRegistry::new(200)),
                models_cache: Mutex::new(None),
                session_change: tokio::sync::Mutex::new(()),
                desktop_send_cancel: Mutex::new(HashMap::new()),
                dsh_state: Mutex::new((DshConnectionState::Disconnected, None, "未连接".into())),
                mcp_runtime: Mutex::new((false, init_port, false)),
                lock: Mutex::new(None),
                events_tx,
            }
        });

        // Output polish: final text only, current config read per turn so
        // saving a key in the UI takes effect without a restart. Any
        // failure returns the harness text unchanged (see translator.rs).
        let weak_polish = Arc::downgrade(&svc);
        svc.dispatcher.set_output_polisher(Arc::new(move |text: String| {
            let weak = weak_polish.clone();
            Box::pin(async move {
                match weak.upgrade() {
                    Some(s) => {
                        s.translator_client().await.polish_output(&text, "主助理，忠实整理 DSH 的执行结果").await
                    }
                    None => text,
                }
            })
        }));

        // Wire DSH process log forwarding
        let tx_log = svc.events_tx.clone();
        svc.dsh_process.set_log_callback(Arc::new(move |line| {
            let _ = tx_log.send(GatewayEvent::DshLog { line });
        }));

        Ok(svc)
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<GatewayEvent> {
        self.events_tx.subscribe()
    }

    pub fn notify_state_changed(&self, reason: &str) {
        let _ = self.events_tx.send(GatewayEvent::StateChanged {
            reason: reason.to_string(),
        });
    }

    pub fn set_mcp_runtime(&self, running: bool, port: u16, registered: bool) {
        *self.mcp_runtime.lock().unwrap() = (running, port, registered);
        self.notify_state_changed("mcp");
    }

    pub async fn mcp_status(&self) -> McpStatusSnapshot {
        let cfg = self.config.read().await.mcp.clone();
        let (running, bound_port, registered) = *self.mcp_runtime.lock().unwrap();
        let port = if bound_port > 0 { bound_port } else { cfg.port };
        McpStatusSnapshot {
            enabled: cfg.enabled,
            running,
            url: format!("http://127.0.0.1:{port}/mcp"),
            port,
            token: cfg.token,
            registered_in_dsh: registered,
        }
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let lock = InstanceLock::acquire(self.data_dir.join("gateway.lock"))?;
        *self.lock.lock().unwrap() = Some(lock);

        self.agent.recover()?;
        self.spawn_dsh_event_loop();

        let cfg = self.config.read().await.clone();
        self.sync_channels(&cfg.channels).await?;

        if cfg.dsh.mode == DshConnectionMode::Managed && cfg.dsh.auto_start_managed {
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(err) = me.start_managed_dsh().await {
                    tracing::error!("[dsh-bot] auto-start managed dsh failed: {err}");
                }
            });
        } else if cfg.dsh.mode == DshConnectionMode::DesktopBridge {
            self.set_dsh_state(
                DshConnectionState::Disconnected,
                None,
                "等待 DSH Desktop 桥接插件连入…",
            );
        } else if cfg.dsh.mode == DshConnectionMode::External
            && !cfg.dsh.external_url.trim().is_empty()
            && (!cfg.dsh.external_token.trim().is_empty()
                || cfg.dsh.external_url.contains("token="))
        {
            let me = self.clone();
            tokio::spawn(async move {
                let _ = me
                    .connect_dsh(&cfg.dsh.external_url, Some(&cfg.dsh.external_token))
                    .await;
            });
        }

        tracing::info!("[dsh-bot] GatewayService started at {}", self.data_dir.display());
        Ok(())
    }

    pub async fn stop(&self) {
        let channels: Vec<_> = self.channels.read().await.values().cloned().collect();
        for ch in channels {
            ch.stop().await;
        }
        self.channels.write().await.clear();
        self.dsh.disconnect().await;
        self.dsh_process.stop().await;
        *self.lock.lock().unwrap() = None;
    }

    pub async fn save_config(&self, next: AppConfig) -> Result<()> {
        next.save(&self.config_path)?;
        *self.config.write().await = next;
        self.notify_state_changed("config");
        Ok(())
    }

    // ---- DSH connection & process lifecycle ----

    pub async fn dsh_status(&self) -> DshStatusSnapshot {
        let mode = self.config.read().await.dsh.mode;
        let (state, last_err, detail) = self.dsh_state.lock().unwrap().clone();
        let conn = self.dsh.connection_info().await;
        let (_, _, registered) = *self.mcp_runtime.lock().unwrap();
        DshStatusSnapshot {
            mode,
            state: if self.dsh.is_connected() {
                DshConnectionState::Connected
            } else {
                state
            },
            managed_running: self.dsh_process.is_running(),
            managed_pid: self.dsh_process.pid(),
            base_url: conn.as_ref().map(|c| c.0.clone()),
            host_home: conn.as_ref().map(|c| c.2.clone()),
            client_id: conn.as_ref().map(|c| c.1.clone()),
            mcp_registered: registered,
            last_error: last_err,
            detail,
            updated_at: Utc::now().to_rfc3339(),
        }
    }

    pub async fn update_dsh_config(&self, next_dsh: DshConnectionConfig) -> Result<DshStatusSnapshot> {
        let mut cfg = self.config.read().await.clone();
        cfg.dsh = next_dsh;
        self.save_config(cfg).await?;
        Ok(self.dsh_status().await)
    }

    pub async fn start_managed_dsh(self: &Arc<Self>) -> Result<DshStatusSnapshot> {
        let cfg = self.config.read().await.clone();
        self.set_dsh_state(DshConnectionState::Starting, None, "正在启动托管 dsh web…");

        let mcp = self.mcp_status().await;
        let overlay = if mcp.enabled && mcp.running {
            Some(self.dsh_process.write_mcp_overlay(&mcp.url, &mcp.token)?)
        } else {
            None
        };

        let (base_url, token) = match self
            .dsh_process
            .start_managed(&cfg.dsh.dsh_command, cfg.dsh.managed_port, overlay.as_deref())
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                self.set_dsh_state(DshConnectionState::Error, Some(err.to_string()), "启动失败");
                return Err(err);
            }
        };

        if overlay.is_some() {
            let (r, p, _) = *self.mcp_runtime.lock().unwrap();
            *self.mcp_runtime.lock().unwrap() = (r, p, true);
        }

        let _ = self.connect_dsh(&base_url, Some(&token)).await?;
        self.audit
            .record("info", "dsh", "desktop-ui", format!("已启动托管 dsh web: {base_url}"), None)
            .await;
        Ok(self.dsh_status().await)
    }

    pub async fn stop_managed_dsh(&self) -> Result<DshStatusSnapshot> {
        self.dsh.disconnect().await;
        self.dsh_process.stop().await;
        let (r, p, _) = *self.mcp_runtime.lock().unwrap();
        *self.mcp_runtime.lock().unwrap() = (r, p, false);
        self.set_dsh_state(DshConnectionState::Disconnected, None, "托管 dsh web 已停止");
        Ok(self.dsh_status().await)
    }

    pub async fn connect_dsh(self: &Arc<Self>, raw_url: &str, raw_token: Option<&str>) -> Result<DshStatusSnapshot> {
        self.set_dsh_state(DshConnectionState::Connecting, None, "正在连接 dsh web…");
        let (base_url, extracted_tok) = parse_dsh_launch_url(raw_url);
        match self.dsh.connect(&base_url, raw_token.or(extracted_tok.as_deref())).await {
            Ok((_client_id, host_home)) => {
                self.set_dsh_state(
                    DshConnectionState::Connected,
                    None,
                    &format!("已连接 {base_url}（{host_home}）"),
                );
                let auto_reg = self.config.read().await.dsh.auto_register_mcp;
                let mcp = self.mcp_status().await;
                if auto_reg && mcp.enabled && mcp.running && !mcp.registered_in_dsh {
                    let _ = self.register_mcp_in_dsh().await;
                }
                Ok(self.dsh_status().await)
            }
            Err(err) => {
                self.set_dsh_state(DshConnectionState::Error, Some(err.to_string()), "连接失败");
                Err(err)
            }
        }
    }

    pub async fn accept_desktop_bridge(self: &Arc<Self>, socket: axum::extract::ws::WebSocket) {
        self.set_dsh_state(
            DshConnectionState::Connecting,
            None,
            "DSH Desktop 桥接插件接入中…",
        );
        match self.dsh.attach_bridge(socket).await {
            Ok((_cid, host_home)) => {
                self.set_dsh_state(
                    DshConnectionState::Connected,
                    None,
                    &format!("已桥接 DSH Desktop（{host_home}）"),
                );
                self.audit
                    .record(
                        "info",
                        "dsh",
                        "desktop-bridge",
                        format!("DSH Desktop 桥接插件已接入（{host_home}）"),
                        None,
                    )
                    .await;
                let auto_reg = self.config.read().await.dsh.auto_register_mcp;
                let mcp = self.mcp_status().await;
                if auto_reg && mcp.enabled && mcp.running && !mcp.registered_in_dsh {
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(err) = me.register_mcp_in_dsh().await {
                            tracing::warn!("[dsh-bot] auto-register MCP on desktop bridge failed: {err}");
                        }
                    });
                }
            }
            Err(err) => {
                self.set_dsh_state(
                    DshConnectionState::Error,
                    Some(err.to_string()),
                    "DSH Desktop 桥接失败",
                );
            }
        }
    }

    pub async fn disconnect_dsh(&self) -> DshStatusSnapshot {
        self.dsh.disconnect().await;
        self.set_dsh_state(DshConnectionState::Disconnected, None, "已断开连接");
        self.dsh_status().await
    }

    pub async fn register_mcp_in_dsh(&self) -> Result<String> {
        let mcp = self.mcp_status().await;
        if !mcp.running {
            anyhow::bail!("内置 MCP Server 尚未启动");
        }
        let ns = self.dsh.register_mcp_server(&mcp.url, &mcp.token).await?;
        let (r, p, _) = *self.mcp_runtime.lock().unwrap();
        *self.mcp_runtime.lock().unwrap() = (r, p, true);
        self.audit
            .record("info", "dsh", "desktop-ui", format!("已将内置 MCP 注入 DSH ({ns})"), None)
            .await;
        self.notify_state_changed("mcp");
        Ok(ns)
    }

    fn set_dsh_state(&self, state: DshConnectionState, err: Option<String>, detail: &str) {
        *self.dsh_state.lock().unwrap() = (state, err, detail.to_string());
        self.notify_state_changed("dsh");
    }

    // ---- Channels ----

    // Only authorized, previously established direct chats qualify. Neither an
    // allowlist entry nor a "last seen" callback proves a conversation exists.
    fn direct_chats(&self, cfg: &WeComChannelConfig, policy: &PolicyConfig) -> Vec<String> {
        self.bots.lock().unwrap().list_bindings().into_iter()
            .filter(|b| b.channel_id == cfg.id && b.chat_type == "single"
                && b.user_id.as_deref() == Some(&b.chat_id)
                && b.chat_key == BotRegistry::make_chat_key(&cfg.id, "single", &b.chat_id)
                && cfg.allows_user(policy, &b.chat_id))
            .map(|b| b.chat_id).collect()
    }

    async fn refresh_shared_peer(&self) {
        let channels = self.channels.read().await;
        let config = self.config.read().await;
        let mut peer = self.shared_peer.lock().unwrap();
        *peer = channels.values().next().filter(|_| channels.len() == 1).and_then(|ch| {
            let cfg = ch.current_config();
            if !cfg.enabled { return None; }
            let chats = self.direct_chats(&cfg, &config.policy);
            let selected = match cfg.desktop_chat_id {
                Some(id) => chats.contains(&id).then_some(id),
                None if chats.len() == 1 => chats.into_iter().next(),
                _ => None,
            };
            selected.map(|id| (cfg.id, id))
        });
    }

    pub async fn list_channel_statuses(&self) -> Vec<ChannelStatusSnapshot> {
        let map = self.channels.read().await;
        let config = self.config.read().await;
        let peer = self.shared_peer.lock().unwrap().clone();
        let mut out: Vec<_> = map.values().map(|ch| {
            let mut status = ch.status();
            status.direct_chat_ids = self.direct_chats(&ch.current_config(), &config.policy);
            status.desktop_chat_id = peer.as_ref().filter(|(id, _)| id == &status.id)
                .map(|(_, chat)| chat.clone());
            status
        }).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub async fn test_shared_chat(&self, id: &str) -> Result<(bool, Option<String>, String)> {
        let (channel, user) = self.shared_peer.lock().unwrap().clone()
            .filter(|(channel, _)| channel == id)
            .ok_or_else(|| anyhow::anyhow!("请先在手机上给机器人发消息，并确认共享单聊"))?;
        let ch = self.get_channel(&channel).await.ok_or_else(|| anyhow::anyhow!("机器人已解绑"))?;
        Ok(ch.send_test_message(&user).await)
    }

    pub async fn get_channel(&self, id: &str) -> Option<Arc<WeComChannel>> {
        if id == LOCAL { return Some(self.local.clone()); }
        self.channels.read().await.get(id).cloned()
    }

    pub async fn sync_channels(self: &Arc<Self>, configs: &[WeComChannelConfig]) -> Result<()> {
        // Keep ambiguous legacy entries editable, without connecting to any of them.
        let incoming: HashSet<String> = configs.iter().map(|c| c.id.clone()).collect();
        let to_remove: Vec<(String, Arc<WeComChannel>)> = {
            let mut map = self.channels.write().await;
            let keys: Vec<String> = map
                .keys()
                .filter(|k| !incoming.contains(*k))
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|k| map.remove(&k).map(|v| (k, v)))
                .collect()
        };
        for (_, ch) in to_remove {
            ch.stop().await;
        }

        for mut cfg in configs.iter().cloned() {
            anyhow::ensure!(cfg.id != LOCAL, "企微通道不能使用桌面保留标识");
            bind_assistant(&mut cfg);
            cfg.enabled &= configs.len() == 1;
            let existing = self.channels.read().await.get(&cfg.id).cloned();
            if let Some(ch) = existing {
                ch.update_config(cfg.clone()).await?;
            } else {
                let cb = Arc::new(GatewayWeComCallbacks {
                    gw: self.clone(),
                });
                let ch = WeComChannel::new(cfg.clone(), self.attachments_dir.clone(), cb);
                self.channels.write().await.insert(cfg.id.clone(), ch.clone());
                if cfg.enabled {
                    let ch_bg = ch.clone();
                    tokio::spawn(async move {
                        if let Err(err) = ch_bg.start().await {
                            tracing::error!("[wecom:{}] start failed: {err}", ch_bg.id());
                        }
                    });
                }
            }
        }
        self.refresh_shared_peer().await;
        self.notify_state_changed("channels");
        Ok(())
    }

    pub async fn upsert_channel(self: &Arc<Self>, input: WeComChannelUpsertInput) -> Result<Value> {
        let _edit = self.channel_edits.lock().await;
        let mut cfg = self.config.read().await.clone();
        let id = input
            .id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("wecom-{}", &Uuid::new_v4().simple().to_string()[..8]));
        anyhow::ensure!(id != LOCAL, "企微通道不能使用桌面保留标识");
        let pos = cfg.channels.iter().position(|c| c.id == id);
        anyhow::ensure!(cfg.channels.is_empty() || (cfg.channels.len() == 1 && pos.is_some()),
            "只能绑定一个企业微信机器人，请先移除多余配置");
        let prev = pos.map(|i| cfg.channels[i].clone());

        let next = WeComChannelConfig {
            id: id.clone(),
            name: if input.name.trim().is_empty() {
                "企业微信机器人".into()
            } else {
                input.name.trim().to_string()
            },
            enabled: input.enabled,
            bot_id: input
                .bot_id
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_string())
                .or_else(|| prev.as_ref().map(|p| p.bot_id.clone()))
                .unwrap_or_default(),
            secret: input
                .secret
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_string())
                .or_else(|| prev.as_ref().map(|p| p.secret.clone()))
                .unwrap_or_default(),
            routing_mode: WeComRoutingMode::Portal,
            default_bot_id: ASSISTANT.into(),
            group_policy: input.group_policy.or_else(|| prev.as_ref().map(|p| p.group_policy)).unwrap_or_default(),
            group_allow_from: input.group_allow_from.or_else(|| prev.as_ref().map(|p| p.group_allow_from.clone())).unwrap_or_default(),
            allow_all_users: input.allow_all_users.or_else(|| prev.as_ref().map(|p| p.allow_all_users)).unwrap_or(false),
            desktop_chat_id: input.desktop_chat_id.clone().or_else(|| prev.as_ref().and_then(|p| p.desktop_chat_id.clone())),
            allowed_user_ids: input
                .allowed_user_ids
                .or_else(|| prev.as_ref().map(|p| p.allowed_user_ids.clone()))
                .unwrap_or_default(),
        };

        if let Some(chat) = input.desktop_chat_id {
            anyhow::ensure!(prev.is_some() && self.direct_chats(&next, &cfg.policy).contains(&chat),
                "请选择该机器人已有的授权单聊");
        }
        anyhow::ensure!(prev.as_ref().is_none_or(|old| old.bot_id.is_empty() || old.bot_id == next.bot_id),
            "更换机器人请先删除旧绑定，再重新添加");
        let is_update = pos.is_some();
        if let Some(i) = pos {
            cfg.channels[i] = next.clone();
        } else {
            cfg.channels.push(next.clone());
        }
        let channels_clone = cfg.channels.clone();
        self.save_config(cfg).await?;
        self.sync_channels(&channels_clone).await?;

        self.audit
            .record(
                "info",
                "wecom",
                "desktop-ui",
                format!(
                    "{}企微通道：{} ({})",
                    if is_update { "更新" } else { "添加" },
                    next.name,
                    mask_secret_id(&next.bot_id)
                ),
                None,
            )
            .await;

        Ok(json!({
            "ok": true,
            "channel": {
                "id": next.id,
                "name": next.name,
                "maskedBotId": mask_secret_id(&next.bot_id),
                "hasSecret": !next.secret.is_empty(),
            }
        }))
    }

    pub async fn delete_channel(self: &Arc<Self>, id: &str) -> Result<()> {
        let _edit = self.channel_edits.lock().await;
        let mut cfg = self.config.read().await.clone();
        cfg.channels.retain(|c| c.id != id);
        let list = cfg.channels.clone();
        self.save_config(cfg).await?;
        self.sync_channels(&list).await?;
        self.audit
            .record("warn", "wecom", "desktop-ui", format!("删除企微通道：{id}"), None)
            .await;
        Ok(())
    }

    pub async fn import_legacy_channels(self: &Arc<Self>) -> Result<usize> {
        let _edit = self.channel_edits.lock().await;
        let found = detect_legacy_wecom_channels(&self.dsh_home);
        if found.is_empty() {
            return Ok(0);
        }
        let mut cfg = self.config.read().await.clone();
        anyhow::ensure!(cfg.channels.is_empty() && found.len() == 1,
            "只支持一个企微机器人，请手动配置要绑定的机器人");
        let mut channel = found.into_iter().next().unwrap();
        anyhow::ensure!(channel.id != LOCAL, "企微通道不能使用桌面保留标识");
        bind_assistant(&mut channel);
        channel.enabled = false;
        channel.desktop_chat_id = None;
        cfg.channels.push(channel);
        let list = cfg.channels.clone();
        self.save_config(cfg).await?;
        self.sync_channels(&list).await?;
        Ok(1)
    }

    // ---- Overview / Catalogs / Policy ----

    async fn cached_models_catalog(&self) -> Vec<DshModelInfo> {
        let now = std::time::Instant::now();
        let stale = {
            let guard = self.models_cache.lock().unwrap();
            if let Some((at, models)) = guard.as_ref() {
                if now.duration_since(*at) < Duration::from_secs(60) {
                    return models.clone();
                }
                models.clone()
            } else {
                Vec::new()
            }
        };
        if !self.dsh.is_connected() {
            return stale;
        }
        match tokio::time::timeout(Duration::from_secs(5), self.dsh.models_catalog()).await {
            Ok(Ok(models)) => {
                *self.models_cache.lock().unwrap() = Some((std::time::Instant::now(), models.clone()));
                models
            }
            Ok(Err(err)) => {
                tracing::warn!("[gateway] models/catalog failed: {err}");
                stale
            }
            Err(_) => {
                tracing::warn!("[gateway] models/catalog timed out (>5s); using cached list");
                stale
            }
        }
    }

    pub async fn get_overview(&self) -> AppOverview {
        let dsh = self.dsh_status().await;
        let mcp = self.mcp_status().await;
        let channels = self.list_channel_statuses().await;
        let bots_count = self.bots.lock().unwrap().list_bots().len();
        let memory_count = self.memory.lock().unwrap().list_visible(&BotActor::Human, None).len();
        let (schedules, (mut running_sessions, desktop_sessions)) = tokio::join!(
            async {
                if self.dsh.is_connected() {
                    let items = tokio::time::timeout(Duration::from_secs(4), self.dsh.schedule_catalog())
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default();
                    self.schedules.lock().await.merge_catalog(items, None)
                } else {
                    Vec::new()
                }
            },
            self.session_snapshot(),
        );
        let chat_key = self.desktop_chat_key();
        running_sessions.retain(|s| self.session_available(&chat_key, &s.session_id));
        let questions: Vec<_> = self.questions.list().into_iter().filter(|q| q.chat_key == chat_key).collect();
        let active_schedules_count = schedules.iter().filter(|s| s.status == "active").count();
        AppOverview {
            dsh,
            mcp,
            channels,
            bots_count,
            schedules_count: schedules.len(),
            active_schedules_count,
            pending_approvals: self.approvals.list_pending().into_iter().filter(|p| p.chat_key == chat_key).collect(),
            pending_route_confirmations: self.pending_route_views(),
            running_sessions,
            desktop_sessions,
            desktop_guides: self.desktop_guides(),
            pending_questions_count: questions.len(),
            pending_questions: questions,
            desktop_chat_keys: HashMap::from([(ASSISTANT.to_owned(), chat_key)]),
            recent_audit: self.audit.list_recent(15, None),
            memory_count,
            data_dir: self.data_dir.to_string_lossy().to_string(),
        }
    }

    pub async fn list_catalogs(&self) -> CatalogsView {
        let fallback_presets = vec![
            DshPermissionPresetInfo {
                id: "read-only".into(),
                name: "只读 (read-only)".into(),
                description: Some("仅浏览和检索，不修改文件".into()),
            },
            DshPermissionPresetInfo {
                id: "workspace-write".into(),
                name: "工作区读写 (workspace-write)".into(),
                description: Some("默认推荐：工作区内读写，高危需审批".into()),
            },
            DshPermissionPresetInfo {
                id: "danger-full-access".into(),
                name: "完全访问 (danger-full-access)".into(),
                description: Some("无限制执行，谨慎开启".into()),
            },
        ];
        let (models, permission_presets) = if self.dsh.is_connected() {
            let (m, p) = tokio::join!(
                self.cached_models_catalog(),
                async {
                    tokio::time::timeout(Duration::from_secs(4), self.dsh.permission_presets_catalog())
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_else(|| fallback_presets.clone())
                },
            );
            (m, if p.is_empty() { fallback_presets } else { p })
        } else {
            (Vec::new(), fallback_presets)
        };
        let workspaces = self.collect_workspace_candidates().await;
        CatalogsView {
            models,
            permission_presets,
            workspaces,
        }
    }

    pub async fn collect_workspace_candidates(&self) -> Vec<WorkspaceCandidate> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut push = |c: WorkspaceCandidate| {
            let key = if cfg!(windows) {
                c.path.replace('/', "\\").to_lowercase()
            } else {
                c.path.clone()
            };
            if seen.insert(key) {
                out.push(c);
            }
        };

        for ws in self.dsh.workspaces_snapshot().await {
            push(WorkspaceCandidate {
                id: Some(ws.id),
                name: ws.name,
                path: ws.path,
                source: "dsh-workspace".into(),
            });
        }

        for ws in load_local_dsh_workspaces(&self.dsh_home) {
            push(WorkspaceCandidate {
                id: Some(ws.id),
                name: ws.name,
                path: ws.path,
                source: "dsh-workspace".into(),
            });
        }

        let roots = self.config.read().await.policy.allowed_workspace_roots.clone();
        for root in roots {
            let p = Path::new(&root);
            if root.trim().is_empty() || !p.exists() {
                continue;
            }
            let rname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&root)
                .to_string();
            push(WorkspaceCandidate {
                id: None,
                name: rname,
                path: root.clone(),
                source: "allowed-root".into(),
            });
            if let Ok(entries) = std::fs::read_dir(p) {
                for entry in entries.flatten() {
                    let ep = entry.path();
                    if !ep.is_dir() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with('.') || name == "node_modules" {
                        continue;
                    }
                    push(WorkspaceCandidate {
                        id: None,
                        name,
                        path: ep.to_string_lossy().to_string(),
                        source: "allowed-root".into(),
                    });
                }
            }
        }
        out
    }

    pub async fn list_directory(&self, path: Option<&str>) -> Result<DirectoryListingView> {
        if self.dsh.is_connected() {
            if let Ok(listing) = self.dsh.directory_picker_list(path).await {
                return Ok(listing);
            }
        }
        // Fallback: local filesystem browse
        let target = path
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let parent = target.parent().map(|p| p.to_string_lossy().to_string());
        let mut entries = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&target) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    entries.push(crate::dsh::DirectoryEntryView {
                        name: e.file_name().to_string_lossy().to_string(),
                        path: p.to_string_lossy().to_string(),
                    });
                }
            }
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        Ok(DirectoryListingView {
            path: target.to_string_lossy().to_string(),
            parent,
            entries,
        })
    }

    pub async fn get_policy(&self) -> PolicyConfig {
        self.config.read().await.policy.clone()
    }

    pub async fn update_policy(&self, next: PolicyConfig) -> Result<PolicyConfig> {
        let mut cfg = self.config.read().await.clone();
        cfg.policy = next.clone();
        self.save_config(cfg).await?;
        self.refresh_shared_peer().await;
        self.audit
            .record("info", "permission", "desktop-ui", "更新安全与运行时策略", None)
            .await;
        Ok(next)
    }

    // ---- Translator (bot-owned small model) ----

    pub async fn translator_client(&self) -> TranslatorClient {
        TranslatorClient::new(self.config.read().await.translator.clone())
    }

    pub async fn get_translator_config(&self) -> TranslatorConfigView {
        TranslatorConfigView::from_config(&self.config.read().await.translator)
    }

    fn merge_translator_input(
        saved: &TranslatorConfig,
        input: &TranslatorConfigInput,
    ) -> TranslatorConfig {
        let api_key = if input.clear_api_key {
            String::new()
        } else {
            match input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
                Some(key) => key.to_string(),
                None => saved.api_key.clone(),
            }
        };
        TranslatorConfig {
            enabled: input.enabled,
            provider: input.provider.trim().to_string(),
            base_url: input.base_url.trim().to_string(),
            model: input.model.trim().to_string(),
            api_key,
            timeout_ms: if input.timeout_ms == 0 {
                saved.clamped_timeout_ms()
            } else {
                input.timeout_ms.clamp(500, 120_000)
            },
            polish_output: input.polish_output,
            min_confidence: if input.min_confidence > 0.0 {
                input.min_confidence.clamp(0.0, 1.0)
            } else {
                saved.clamped_min_confidence()
            },
        }
    }

    pub async fn update_translator_config(
        &self,
        input: TranslatorConfigInput,
    ) -> Result<TranslatorConfigView> {
        let mut cfg = self.config.read().await.clone();
        cfg.translator = Self::merge_translator_input(&cfg.translator, &input);
        let view = TranslatorConfigView::from_config(&cfg.translator);
        self.save_config(cfg).await?;
        self.audit
            .record("info", "translator", "desktop-ui", "更新理解模型配置", None)
            .await;
        Ok(view)
    }

    /// Test with the form values; an empty key field reuses the saved key
    /// so "保存后自动测试" and "已配置时直接测试" both work.
    pub async fn test_translator_config(
        &self,
        input: TranslatorConfigInput,
    ) -> TranslatorTestResult {
        let saved = self.config.read().await.translator.clone();
        let mut candidate = Self::merge_translator_input(&saved, &input);
        candidate.enabled = true; // testing must work before first save
        TranslatorClient::new(candidate).test_connection().await
    }

    // ---- Session helpers ----

    pub fn get_session_meta(&self, session_id: Option<&str>) -> Option<SessionRuntimeMeta> {
        let sid = session_id?;
        if let Some(m) = self.session_meta.lock().unwrap().get(sid).cloned() {
            return Some(m);
        }
        let binding = self.bots.lock().unwrap().find_binding_by_session_id(sid)?;
        let info = SessionRuntimeMeta {
            workspace_path: binding.workspace_path.clone().or(binding.override_cwd.clone()),
            chat_key: Some(binding.chat_key),
            channel_id: Some(binding.channel_id),
            chat_id: Some(binding.chat_id),
            chat_type: Some(binding.chat_type),
            bot_id: binding.bot_id,
            hop_count: 0,
        };
        self.session_meta.lock().unwrap().insert(sid.to_string(), info.clone());
        Some(info)
    }

    pub fn resolve_active_session_id(&self, explicit: Option<&str>) -> Option<String> {
        if let Some(s) = explicit.filter(|s| !s.trim().is_empty()) {
            return Some(s.trim().to_string());
        }
        self.last_active_session.lock().unwrap().clone()
    }

    pub fn set_session_meta(&self, session_id: &str, meta: SessionRuntimeMeta) {
        self.session_meta.lock().unwrap().insert(session_id.to_string(), meta);
    }

    /// Kept for API compatibility: the bridge no longer injects any
    /// system prompt / memory index into DSH sessions, so there is
    /// nothing to mark dirty.
    pub fn mark_prompt_dirty(&self) {}

    pub fn clear_session_injected(&self, _session_id: &str) {}

    pub fn get_bot_for_session(&self, session_id: Option<&str>) -> BotProfile {
        let bot_id = self.get_session_meta(session_id).map(|m| m.bot_id);
        let reg = self.bots.lock().unwrap();
        reg.get_bot(bot_id.as_deref()).unwrap_or_else(|| reg.get_main_bot())
    }

    pub async fn create_session_in(
        &self,
        cwd: &str,
        mut binding: ChatBinding,
        bot: &BotProfile,
    ) -> Result<String> {
        let target_cwd = if Path::new(cwd).exists() { Some(cwd) } else { None };
        let matched_workspace_id = self
            .collect_workspace_candidates()
            .await
            .into_iter()
            .find(|c| {
                c.source == "dsh-workspace"
                    && c.id.is_some()
                    && crate::gateway::workspace_guard::same_directory(&c.path, cwd)
            })
            .and_then(|c| c.id);
        anyhow::ensure!(matched_workspace_id.is_some() || target_cwd.is_some(), "所选目录已不可用，请重新选择");
        let session_id = if let Some(wid) = matched_workspace_id.as_deref() {
            match self.dsh.session_create(Some(wid), None).await {
                Ok(id) => id,
                Err(_) if target_cwd.is_some() => self.dsh.session_create(None, target_cwd).await?,
                Err(err) => return Err(err),
            }
        } else {
            self.dsh.session_create(None, target_cwd).await?
        };

        // Apply the intended scope before publishing the chat binding. A failed
        // preset must never leave a new chat running with broader defaults.
        self.dsh.permission_presets_set(&session_id, bot.permission_preset.as_str())
            .await.map_err(|e| anyhow::anyhow!("无法设置新对话的权限，原对话未切换：{e}"))?;
        binding.bot_id = bot.id.clone();
        binding.session_id = Some(session_id.clone());
        if let Some(c) = target_cwd {
            binding.override_cwd = Some(c.to_string());
            binding.workspace_path = Some(c.to_string());
        }
        binding.workspace_id = matched_workspace_id;
        if binding.harness_id.trim().is_empty() {
            binding.harness_id = "dsh".to_string();
        }
        self.bots.lock().unwrap().upsert_binding(binding.clone())?;
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
                workspace_path: Some(cwd.to_string()),
                chat_key: Some(binding.chat_key.clone()),
                channel_id: Some(binding.channel_id.clone()),
                chat_id: Some(binding.chat_id.clone()),
                chat_type: Some(binding.chat_type.clone()),
                bot_id: bot.id.clone(),
                hop_count: 0,
            },
        );

        if let Some(model) = binding.override_model.as_ref().or(bot.default_model.as_ref()) {
            let _ = self
                .dsh
                .session_select_model(
                    &session_id,
                    &model.provider,
                    &model.model,
                    model.reasoning_effort.as_deref(),
                )
                .await;
        }
        // Calling session/rename pins a user title and disables DSH's first-prompt naming.
        Ok(session_id)
    }

    pub async fn ensure_session_for_binding(&self, binding: &ChatBinding, bot: &BotProfile) -> Result<String> {
        let cwd = resolve_effective_cwd(Some(binding), bot);
        if let Some(sid) = binding.session_id.as_deref().filter(|s| !s.is_empty()) {
            self.set_session_meta(
                sid,
                SessionRuntimeMeta {
                    workspace_path: binding.workspace_path.clone().or(binding.override_cwd.clone()),
                    chat_key: Some(binding.chat_key.clone()),
                    channel_id: Some(binding.channel_id.clone()),
                    chat_id: Some(binding.chat_id.clone()),
                    chat_type: Some(binding.chat_type.clone()),
                    bot_id: bot.id.clone(),
                    hop_count: 0,
                },
            );
            return Ok(sid.to_string());
        }
        self.create_session_in(&cwd, binding.clone(), bot).await
    }

    pub async fn delegate_to_bot(
        &self,
        from_bot: &BotProfile,
        target_bot: &BotProfile,
        message: &str,
        mode: &str,
        source_channel_id: Option<String>,
        source_chat_id: Option<String>,
        hop_count: u32,
    ) -> Result<Value> {
        let max_hops = self.config.read().await.policy.max_bot_hops;
        if hop_count >= max_hops {
            anyhow::bail!("Bot 间协作跳数已达上限（maxBotHops={max_hops}），已阻止潜在死循环");
        }
        let cwd = target_bot
            .default_cwd
            .as_deref()
            .filter(|p| Path::new(p).exists());
        let matched_workspace_id = if let Some(c) = cwd {
            self.collect_workspace_candidates()
                .await
                .into_iter()
                .find(|ws| {
                    ws.source == "dsh-workspace"
                        && ws.id.is_some()
                        && crate::gateway::workspace_guard::same_directory(&ws.path, c)
                })
                .and_then(|ws| ws.id)
        } else {
            None
        };
        let session_id = if let Some(wid) = matched_workspace_id.as_deref() {
            match self.dsh.session_create(Some(wid), None).await {
                Ok(id) => id,
                Err(_) => self.dsh.session_create(None, cwd).await?,
            }
        } else {
            self.dsh.session_create(None, cwd).await?
        };
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
                workspace_path: cwd.map(str::to_owned),
                chat_key: None,
                channel_id: source_channel_id.clone(),
                chat_id: source_chat_id.clone(),
                chat_type: None,
                bot_id: target_bot.id.clone(),
                hop_count: hop_count + 1,
            },
        );
        if let Some(m) = &target_bot.default_model {
            let _ = self
                .dsh
                .session_select_model(&session_id, &m.provider, &m.model, m.reasoning_effort.as_deref())
                .await;
        }
        let _ = self
            .dsh
            .permission_presets_set(&session_id, target_bot.permission_preset.as_str())
            .await;
        let _ = self
            .dsh
            .session_rename(&session_id, &format!("[{}→{}] 协作", from_bot.name, target_bot.name))
            .await;

        // Bridge only: no system prompt / memory injection into DSH.
        let prompt = format!("[来自同事 Bot「{}」的协作请求]\n\n{message}", from_bot.name);

        let _ = self.dsh.ensure_follow_session(&session_id).await;
        if mode == "async" {
            if let (Some(ch), Some(chat)) = (source_channel_id, source_chat_id) {
                self.dispatcher.register_delegation(
                    &session_id,
                    PendingDelegationReport {
                        source_channel_id: ch,
                        source_chat_id: chat,
                        target_bot_name: target_bot.name.clone(),
                    },
                );
            }
        }
        *self.last_active_session.lock().unwrap() = Some(session_id.clone());
        let _ = self.dsh.session_prompt(&session_id, &prompt, None).await?;

        if mode == "sync" {
            let waited = self.dsh.session_wait(&session_id, 120_000).await?;
            let reply = waited["output"]
                .as_str()
                .or_else(|| waited["assistantText"].as_str())
                .unwrap_or("")
                .to_string();
            return Ok(json!({
                "sessionId": session_id,
                "status": "completed",
                "reply": reply,
            }));
        }
        Ok(json!({ "sessionId": session_id, "status": "queued" }))
    }

    // ---- Inbound WeCom handling ----

    async fn is_authorized(&self, msg: &WeComInboundMessage, cfg: &WeComChannelConfig) -> bool {
        if !cfg.enabled || cfg.id != msg.channel_id || msg.chat_id.is_empty() { return false; }
        let allowed_chat = match msg.chat_type.as_str() {
            "single" => msg.chat_id == msg.user_id,
            "group" => match cfg.group_policy {
                GroupPolicy::Disabled => false,
                GroupPolicy::Allowlist => cfg.group_allow_from.contains(&msg.chat_id),
                GroupPolicy::Open => true,
            },
            _ => false,
        };
        allowed_chat && cfg.allows_user(&self.config.read().await.policy, &msg.user_id)
    }

    /// Refresh the bot's habit memory from real audit records.
    fn update_habits(&self, bot_id: &str) {
        let entries = self.audit.list_recent(300, None);
        let habits = extract_habits(&entries, bot_id);
        if habits.is_empty() {
            return;
        }
        let body = render_habits(&habits, entries.len());
        let addr = MemoryAddress {
            scope: MemoryScope::Bot,
            bot_id: Some(bot_id.to_string()),
            chat_key: None,
            topic: Some(HABIT_TOPIC.to_string()),
        };
        let _ = self.memory.lock().unwrap().save(
            &addr,
            &body,
            &BotActor::Human,
            Some("用户操作习惯：常用说法、常选项目/模型/强度、操作顺序".into()),
            Some(vec!["habit".into(), "user-habits".into()]),
            false,
            None,
        );
    }

    fn habit_summary_for_bot(&self, bot_id: &str) -> String {
        let addr = MemoryAddress {
            scope: MemoryScope::Bot,
            bot_id: Some(bot_id.to_string()),
            chat_key: None,
            topic: Some(HABIT_TOPIC.to_string()),
        };
        self.memory
            .lock()
            .unwrap()
            .read(&addr, &BotActor::Human, None)
            .ok()
            .flatten()
            .map(|r| habit_summary(&r.body, 1200))
            .unwrap_or_default()
    }

    /// Signal any in-flight desktop message send to cancel immediately.
    pub fn cancel_desktop_message(&self, bot_id: &str) -> bool {
        if let Some(tx) = self.desktop_send_cancel.lock().unwrap().remove(bot_id) {
            let _ = tx.send(());
            self.notify_state_changed("desktop-cancel");
            true
        } else {
            false
        }
    }

    pub async fn send_desktop_message(self: &Arc<Self>, bot_id: &str, text: &str) -> Result<()> {
        self.desktop_input(bot_id, text, None).await
    }

    pub async fn desktop_input(self: &Arc<Self>, bot_id: &str, text: &str, guide_id: Option<&str>) -> Result<()> {
        self.desktop_input_for(bot_id, text, guide_id, &self.desktop_chat_key(), &Uuid::new_v4().to_string()).await
    }

    pub async fn desktop_input_for(
        self: &Arc<Self>, bot_id: &str, text: &str, guide_id: Option<&str>, expected_key: &str, message_id: &str,
    ) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            anyhow::bail!("消息不能为空");
        }
        anyhow::ensure!(bot_id == ASSISTANT, "请通过主助理对话，不能直接向连接器发送消息");
        let (ch, msg) = self.desktop_message(text, message_id, expected_key).await?;
        let cfg = self.config.read().await.clone();
        // A clicked guide choice must never become a free-form reply to a
        // concurrent approval, question, or different chat.
        if let Some(id) = guide_id {
            let binding = self.desktop_binding(bot_id).filter(|b| b.chat_key == expected_key)
                .ok_or_else(|| anyhow::anyhow!("当前对话已变化，请重新选择"))?;
            if id.starts_with("q-") || id.starts_with("appr-") {
                let key = &binding.chat_key;
                let summary = if id.starts_with("q-") {
                    self.questions.answer(key,id,text,false).map_err(anyhow::Error::msg)?
                } else {
                    let verb = match text { "批准" => "allow", "拒绝" => "deny", _ => anyhow::bail!("无效审批") };
                    self.approvals.try_handle_card_key(key,&format!("approval:{verb}:{id}")).1
                        .ok_or_else(|| anyhow::anyhow!("审批已过期"))?
                };
                self.reply_control(&msg,key,&ch,&summary).await;
                return Ok(());
            }
            if id.starts_with("rt-") {
                let action = match text {
                    "上一步" => CardAction::Back,
                    "取消" => CardAction::Cancel,
                    _ => CardAction::Pick(text.parse::<usize>()?.checked_sub(1).ok_or_else(|| anyhow::anyhow!("选项无效"))?),
                };
                let key = &binding.chat_key;
                let p = self.take_route_action(key,id,action).ok_or_else(|| anyhow::anyhow!("选项已过期，请重新选择"))?;
                match action {
                    CardAction::Pick(i) => {
                        let (ws,sessions,_) = self.route_candidates(key).await;
                        self.execute_pending_candidate(&p,i,&msg,key,&ch,&ws,&sessions).await;
                    }
                    CardAction::Back => {
                        if let Some(PendingRouteCandidate::Guide(mut state)) = p.candidates.into_iter().next() {
                            state.back();
                            self.finish_guide_choice(state,"上一步".into(),false,key,&msg,&ch).await;
                        }
                    }
                    _ => self.reply_control(&msg,key,&ch,"已取消操作。").await,
                }
                self.notify_state_changed("desktop-choice");
                return Ok(());
            }
            return self.desktop_guide_choice(id, &binding, &msg, &ch).await;
        }
        let total_timeout = Duration::from_millis(
            self.agent_timeout().unwrap_or_else(|| cfg.translator.clamped_timeout_ms())
                .saturating_add(12_000)
                .max(20_000),
        );
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut sends = self.desktop_send_cancel.lock().unwrap();
            anyhow::ensure!(!sends.contains_key(bot_id), "当前对话正在发送，请稍等");
            sends.insert(bot_id.to_owned(), cancel_tx);
        }
        let result = tokio::select! {
            _ = self.handle_inbound_message(msg) => Ok(()),
            _ = cancel_rx => Err(anyhow::anyhow!("已取消发送")),
            _ = tokio::time::sleep(total_timeout) => {
                let secs = total_timeout.as_secs();
                self.audit
                    .record(
                        "warn",
                        "routing",
                        "desktop-ui",
                        format!("桌面端发送超时（>{secs}s），可能是理解模型或执行器响应过慢"),
                        None,
                    )
                    .await;
                Err(anyhow::anyhow!("发送超时（超过 {secs} 秒未完成，可能是理解模型或执行器响应过慢）"))
            }
        };
        self.desktop_send_cancel.lock().unwrap().remove(bot_id);
        self.notify_state_changed(if result.is_ok() { "desktop-message" } else { "desktop-send-abort" });
        result
    }

    async fn desktop_message(&self, text: &str, message_id: &str, expected_key: &str)
        -> Result<(Arc<WeComChannel>, WeComInboundMessage)> {
        let (channel_id, chat_id, user_id) = self.desktop_target();
        anyhow::ensure!(BotRegistry::make_chat_key(&channel_id, "single", &chat_id) == expected_key,
            "企微绑定已变化，请刷新后再发送");
        let ch = self.get_channel(&channel_id).await.ok_or_else(|| anyhow::anyhow!("原通道不可用"))?;
        let channel = ch.current_config();
        let msg = WeComInboundMessage {
            channel_id: channel.id.clone(),
            channel_name: channel.name.clone(),
            msg_id: message_id.to_string(),
            ai_bot_id: channel.bot_id.clone(),
            chat_type: "single".into(),
            chat_id,
            user_id,
            text: text.to_string(),
            raw_msg_type: "desktop".into(),
            quote_text: None,
            quote_msg_id: None,
            attachments: Vec::new(),
            response_url: None,
            timestamp_ms: Utc::now().timestamp_millis(),
            frame: crate::wecom::ReplyFrameRef {
                headers: crate::wecom::FrameHeaders { req_id: String::new() },
            },
        };
        anyhow::ensure!(channel_id == LOCAL || (self.is_authorized(&msg, &channel).await && self.desktop_chat_key() == expected_key), "企微绑定已变化");
        Ok((ch, msg))
    }

    /// Both surfaces operate on the same single-use confirmation.
    pub fn pending_route_views(&self) -> Vec<PendingRouteView> {
        let now = std::time::Instant::now();
        self.pending_route_confirmations
            .lock()
            .unwrap()
            .get(&self.desktop_chat_key())
            .into_iter()
            .filter(|p| p.actionable && p.expires_at > now)
            .map(|p| PendingRouteView {
                confirm_id: p.confirm_id.clone(),
                bot_id: p.bot_id.clone(),
                heading: p.heading.clone(),
                reopen_quote: matches!(p.candidates.first(), Some(PendingRouteCandidate::ReopenQuote(..))),
                guard_override: p.guard_override,
                can_back: matches!(p.candidates.as_slice(), [PendingRouteCandidate::Guide(g)] if !g.history.is_empty()),
            })
            .collect()
    }

    /// Resolve a pending confirmation from the desktop card.
    /// Consume once, even if another click arrives during execution.
    pub async fn resolve_route_confirmation(
        self: &Arc<Self>,
        confirm_id: &str,
        approve: bool,
    ) -> Result<String> {
        let chat_key = self.desktop_chat_key();
        let (ch, mut msg) = self.desktop_message("", &Uuid::new_v4().to_string(), &chat_key).await?;
        let action = if approve { CardAction::Approve } else { CardAction::Cancel };
        let pending = self.take_route_action(&chat_key, confirm_id, action)
            .ok_or_else(|| anyhow::anyhow!("这张确认卡已处理或已过期，没有执行任何操作"))?;
        msg.text = pending.original_text.clone();
        if !approve {
            self.reply_control_result(&msg, &chat_key, &ch, "好的，已取消，DSH 未收到任何操作。", true)
                .await;
            self.notify_state_changed("desktop-card");
            return Ok("已取消".into());
        }
        let (workspaces, sessions, _models) = self.route_candidates(&chat_key).await;
        self.execute_pending_candidate(&pending, 0, &msg, &chat_key, &ch, &workspaces, &sessions)
            .await;
        self.notify_state_changed("desktop-card");
        Ok("已确认".into())
    }

    async fn handle_inbound_message(self: &Arc<Self>, msg: WeComInboundMessage) {
        self.handle_inbound_inner(msg).await;
    }

    async fn handle_inbound_inner(self: &Arc<Self>, mut msg: WeComInboundMessage) {
        let Some(ch) = self.get_channel(&msg.channel_id).await else {
            return;
        };
        let ch_cfg = ch.current_config();
        if msg.channel_id != LOCAL && !self.is_authorized(&msg, &ch_cfg).await {
            self.audit
                .record(
                    "warn",
                    "wecom",
                    &msg.user_id,
                    format!("拒绝未授权用户消息 ({})", ch_cfg.name),
                    Some(json!({ "chatType": msg.chat_type, "chatId": msg.chat_id })),
                )
                .await;
            return;
        }

        let chat_key = BotRegistry::make_chat_key(&msg.channel_id, &msg.chat_type, &msg.chat_id);

        // Only explicitly addressed compatibility commands enter the legacy router.
        let native=self.agent.native_mode();
        let legacy = msg.text.strip_prefix("/legacy ").filter(|_| native || self.agent_timeout().is_none()).map(str::to_owned);
        if legacy.is_none() && !native {
            self.get_or_create_binding(&msg,&chat_key,&self.execution_profile());
        } else if let Err(err) = self.prepare_assistant_chat(&msg, &chat_key) {
            self.reply_control_result(&msg, &chat_key, &ch, &err.to_string(), false).await;
            return;
        }
        if msg.channel_id != LOCAL && msg.chat_type == "single" && msg.raw_msg_type != "desktop" {
            self.refresh_shared_peer().await;
        }
        // Conversation timeline: the user's own instruction, mirrored
        // for the desktop control surface. Real message only.
        {
            self.audit
                .record(
                    "info",
                    "timeline-user",
                    &msg.user_id,
                    msg.text.chars().take(2000).collect::<String>(),
                    Some(json!({ "botId": surface_id(&chat_key), "chatKey": chat_key, "messageId": msg.msg_id })),
                )
                .await;
            self.notify_state_changed("timeline-user");
            if legacy.is_some() { self.update_habits(&surface_id(&chat_key)); }
            if msg.raw_msg_type == "desktop" && msg.channel_id != LOCAL {
                let echo = format!("【桌面端】\n{}", msg.text);
                if ch.proactive_send_markdown(&msg.chat_id, &echo).await.is_err() {
                    self.record_control_result(&msg, &chat_key,
                        "这条消息未能同步到企微，主助理会在桌面继续处理。", false).await;
                }
            }
        }

        let main=native && legacy.is_none();
        if let Some(text) = legacy {
            msg.text = text;
        } else if !native {
            self.pending_guides.lock().unwrap().remove(&chat_key);
            self.pending_route_confirmations.lock().unwrap().remove(&chat_key);
            self.agent_input(&msg, &chat_key, &ch).await;
            return;
        }

        // Resolve quotes before numbered answers, escape commands and attachments:
        // an old message must never authorize or run work in an unrelated chat.
        if main && msg.attachments.is_empty() && msg.text.trim_start().starts_with('/')
            && matches!(msg.text.split_whitespace().next(),Some("/记忆"|"/项目记住"|"/记住"|"/忘记"|"/新主会话"|"/停止主会话"|"/回忆")) {
            self.main_input(&msg,&chat_key,&ch).await;
            return;
        }
        if self.agent_quote(&msg, &chat_key, &ch).await { return; }
        if self.handle_quote(&msg, &chat_key, &ch).await { return; }

        let unambiguous = msg.chat_type != "group" && !self.has_draft(&chat_key, &msg.user_id);
        if unambiguous && self.approvals.list_pending().iter().filter(|p|p.chat_key==chat_key).count()==1 {
            let (handled, summary) = self.approvals.try_handle_text(&chat_key, &msg.text);
            if handled {
                if let Some(s) = summary {
                    self.reply_control(&msg,&chat_key,&ch,&s).await;
                }
                return;
            }
        }

        if unambiguous && self.questions.list().iter().filter(|p|p.chat_key==chat_key).count()==1 {
            let (handled, summary) = self.questions.try_handle_text(&chat_key, &msg.text);
            if handled {
                if let Some(s) = summary {
                    self.reply_control(&msg,&chat_key,&ch,&s).await;
                }
                return;
            }
        }

        let escape_enabled = self.config.read().await.policy.escape_commands_enabled;
        if escape_enabled {
            if let Some(esc) = parse_escape_command(&msg.text) {
                self.handle_escape_command(esc, &msg, &chat_key, &ch).await;
                return;
            }
        }


        // No fall-through to session/prompt. Only a consumed confirmation can dispatch.
        self.try_handle_route(&msg, &chat_key, &ch, main).await;
    }

    // ---- Bridge routing (small-model translator + rule referee) ----

    fn get_or_create_binding(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        bot: &BotProfile,
    ) -> ChatBinding {
        if let Some(existing) = self.bots.lock().unwrap().get_binding(chat_key) {
            return existing;
        }
        let created = ChatBinding {
            chat_key: chat_key.to_string(),
            channel_id: msg.channel_id.clone(),
            chat_type: msg.chat_type.clone(),
            chat_id: msg.chat_id.clone(),
            user_id: Some(msg.user_id.clone()),
            bot_id: bot.id.clone(),
            session_id: None,
            previous_session_ids: Vec::new(),
            override_cwd: None,
            override_model: None,
            workspace_id: None,
            workspace_path: None,
            harness_id: "dsh".to_string(),
            last_route_at: None,
            updated_at: Utc::now().to_rfc3339(),
        };
        match self.bots.lock().unwrap().upsert_binding(created.clone()) {
            Ok(b) => b,
            Err(_) => created,
        }
    }


    /// Record a control-layer execution step/result on the desktop
    /// timeline (category timeline-control) — success and failure
    /// alike, never silent.
    async fn record_control_result(&self, msg: &WeComInboundMessage, chat_key: &str, text: &str, ok: bool) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let guide_id = if text.ends_with("10 分钟内有效。") {
            self.pending_guides.lock().unwrap().get(chat_key).map(|g| g.view_id.clone())
        } else { None };
        self.audit
            .record(
                if ok { "info" } else { "warn" },
                "timeline-control",
                &msg.user_id,
                text.to_string(),
                Some(json!({
                    "botId": surface_id(chat_key),
                    "sessionId": binding.as_ref().and_then(|b| b.session_id.clone()),
                    "chatKey": chat_key,
                    "guideId": guide_id,
                    "ok": ok,
                })),
            )
            .await;
        self.notify_state_changed("timeline-control");
    }

    /// Control result: timeline audit + labeled WeCom message. Card-
    /// event frames only accept an in-place card update, so results
    /// for card-originated work go out as proactive messages.
    async fn reply_control_result(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        text: &str,
        ok: bool,
    ) {
        if msg.raw_msg_type == "card_event" || msg.channel_id == LOCAL {
            self.record_control_result(msg, chat_key, text, ok).await;
            if msg.channel_id == LOCAL { return; }
            let labeled = format!("{CONTROL_LABEL}\n{text}");
            self.record_sent(chat_key, &labeled, MessageSource::Control);
            if let Err(err) = ch.proactive_send_markdown(&msg.chat_id, &labeled).await {
                tracing::warn!("[gateway] proactive control result failed: {err}");
            }
        } else {
            self.reply_control(msg, chat_key, ch, text).await;
        }
    }

    pub(crate) fn is_main_chat(&self, sid: &str) -> bool {
        self.agent.is_root(sid)
    }

    pub(crate) fn session_available(&self, key: &str, sid: &str) -> bool {
        if self.is_main_chat(sid) { return false; }
        let in_use_elsewhere = self.session_meta.lock().unwrap().get(sid)
            .and_then(|m| m.chat_key.as_deref()).is_some_and(|k| k != key);
        !in_use_elsewhere && self.bots.lock().unwrap().session_available(key, sid)
    }

    async fn route_candidates(&self, chat_key: &str) -> (Vec<WorkspaceRef>, Vec<SessionRef>, Vec<ModelRef>) {
        let workspaces = self
            .collect_workspace_candidates()
            .await
            .into_iter()
            .map(|c| WorkspaceRef::new(c.id, c.name, c.path))
            .collect();
        let (sessions, models) = if self.dsh.is_connected() {
            let (sessions, models) = tokio::join!(
                async {
                    tokio::time::timeout(Duration::from_secs(5), self.dsh.session_list(usize::MAX))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|s| !s.is_subagent && self.session_available(chat_key, &s.id))
                        .map(|s| SessionRef { id: s.id, title: s.title, cwd: s.cwd })
                        .collect()
                },
                async {
                    self.cached_models_catalog()
                        .await
                        .into_iter()
                        .map(|m| ModelRef::new(m.provider, m.model, m.name))
                        .collect()
                },
            );
            (sessions, models)
        } else {
            (Vec::new(), Vec::new())
        };
        (workspaces, sessions, models)
    }

        // Removed unused helpers (might_route_message, build_pending_candidate_refs).

    fn format_current_route_summary(
        binding: Option<&ChatBinding>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) -> String {
        match binding {
            Some(b) => {
                let ws = b.workspace_path.as_deref().map(|path| {
                    workspaces
                        .iter()
                        .find(|w| same_directory(&w.path, path))
                        .map(|w| format!("{} ({})", w.name, w.path))
                        .unwrap_or_else(|| path.to_string())
                });
                let sess = b.session_id.as_deref().map(|sid| {
                    sessions
                        .iter()
                        .find(|s| s.id == sid)
                        .map(|s| format!("{} ({})", s.title, s.id))
                        .unwrap_or_else(|| sid.to_string())
                });
                format!(
                    "workspace={} session={}",
                    ws.as_deref().unwrap_or("未绑定"),
                    sess.as_deref().unwrap_or("未绑定")
                )
            }
            None => "尚未绑定".to_string(),
        }
    }

    // ---- Source labeling + quoted-message routing ----

    fn record_sent(&self, chat_key: &str, text: &str, source: MessageSource) {
        self.sent_messages.lock().unwrap().record(SentMessage {
            chat_key: chat_key.to_string(),
            msg_id: None,
            text: text.to_string(),
            source,
        });
    }

    /// Control-layer reply: labeled, and recorded for quote matching.
    async fn reply_control(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        text: &str,
    ) {
        let labeled = if text.starts_with(CONTROL_LABEL) {
            text.to_string()
        } else {
            format!("{CONTROL_LABEL}\n{text}")
        };
        self.record_sent(chat_key, &labeled, MessageSource::Control);
        // Every control reply lands on the desktop IM timeline too,
        // so desktop-originated commands see their replies there.
        self.record_control_result(msg, chat_key, text, true).await;
        if msg.channel_id == LOCAL { return; }
        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &labeled).await;
    }

    fn dsh_source_for_session(&self, chat_key: &str, session_id: &str) -> MessageSource {
        let binding = self.bots.lock().unwrap().get_binding(chat_key)
            .filter(|b| b.session_id.as_deref() == Some(session_id));
        let sel = binding.as_ref().and_then(|b| b.override_model.clone());
        MessageSource::Dsh {
            workspace_path: self.get_session_meta(Some(session_id)).and_then(|m| m.workspace_path),
            session_id: session_id.to_string(),
            session_title: None,
            model: sel.as_ref().map(|m| format!("{}/{}", m.provider, m.model)),
            effort: sel.and_then(|m| m.reasoning_effort),
        }
    }

    // ---- Guided open-session flow ----

    fn prefill_guide_from_binding(
        &self,
        state: &mut GuideState,
        chat_key: &str,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.execution_profile();
        if state.workspace.is_none() {
            if let Some(path) = binding.as_ref().and_then(|b| b.workspace_path.clone()) {
                state.workspace = workspaces
                    .iter()
                    .find(|w| same_directory(&w.path, &path))
                    .cloned()
                    .or_else(|| {
                        let name = path
                            .rsplit(['/', '\\'])
                            .find(|s| !s.is_empty())
                            .unwrap_or(&path)
                            .to_string();
                        Some(WorkspaceRef::new(
                            binding.as_ref().and_then(|b| b.workspace_id.clone()),
                            name,
                            path,
                        ))
                    });
            }
        }
        if state.session.is_none() {
            if let Some(sid) = binding
                .as_ref()
                .and_then(|b| b.session_id.clone())
                .filter(|s| !s.trim().is_empty())
            {
                if let Some(s) = sessions.iter().find(|s| s.id == sid) {
                    state.session = Some(s.clone());
                    if state.session_mode.is_none() {
                        state.session_mode = Some(SessionMode::History);
                    }
                }
            }
        }
        if state.model == ModelChoice::Unknown {
            if let Some(sel) = binding
                .as_ref()
                .and_then(|b| b.override_model.clone())
                .or_else(|| bot.default_model.clone())
            {
                state.model = ModelChoice::Default {
                    known: Some(ModelRef::new(sel.provider, sel.model.clone(), sel.model)),
                };
            }
        }
    }

    async fn start_guide(
        &self,
        mut state: GuideState,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        heading: Option<&str>,
    ) {
        state.step = state.next_missing().unwrap_or(GuideStep::Confirm);
        self.render_guide(state, msg, chat_key, ch, workspaces, sessions, heading)
            .await;
    }

    async fn render_guide(
        &self,
        state: GuideState,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        heading: Option<&str>,
    ) {
        self.render_guide_preset(state, None, msg, chat_key, ch, workspaces, sessions, heading)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn render_guide_with_options(
        &self,
        state: GuideState,
        options: Vec<GuideOption>,
        heading: &str,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        self.render_guide_preset(
            state,
            Some(options),
            msg,
            chat_key,
            ch,
            workspaces,
            sessions,
            Some(heading),
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn render_guide_preset(
        &self,
        mut state: GuideState,
        preset: Option<Vec<GuideOption>>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        heading: Option<&str>,
    ) {
        // Delegated tasks use the connector defaults unless the request
        // specifically asks to configure a model or reasoning level.
        if state.task.is_some() && state.model == ModelChoice::Unknown
            && state.effort == EffortChoice::Unknown && preset.is_none() {
            state.model = ModelChoice::Default { known: None };
            state.effort = EffortChoice::Default;
        }
        state.step = state.next_missing().unwrap_or(GuideStep::Confirm);
        // Preset choices can precede the project question (e.g. an
        // ambiguous model name provided with a new task).
        if let Some(GuideOption::Model(_)) = preset.as_ref().and_then(|opts|opts.first()) {
            state.step = GuideStep::Model;
        }
        if state.step == GuideStep::Confirm {
            self.pending_guides.lock().unwrap().remove(chat_key);
            let heading = format!(
                "**{}**\n{}",
                if state.task.is_some() { "确认交给 DSH？" } else { "确认对话设置？" },
                state.summary_lines().join("\n")
            );
            let task = state.task.clone();
            self.store_pending_confirmation(
                msg,
                chat_key,
                ch,
                vec![PendingRouteCandidate::Guide(state)],
                task,
                false,
                &heading,
            )
            .await;
            return;
        }
        let (question, options): (String, Vec<GuideOption>) = if let Some(preset) = preset {
            (String::new(), preset)
        } else {
            match state.step {
            GuideStep::Project => {
                if workspaces.is_empty() {
                    self.pending_guides.lock().unwrap().remove(chat_key);
                    self.reply_control(
                        msg,
                        chat_key,
                        ch,
                        "还没有可用的项目。先在执行器里打开一个项目，或在桌面端高级设置里添加允许的目录，再说「开会话」。",
                    )
                    .await;
                    return;
                }
                (
                    "先定一下：在哪个项目（工作目录）干活？回复编号选：".to_string(),
                    workspaces
                        .iter()
                        .cloned()
                        .map(GuideOption::Workspace)
                        .collect(),
                )
            }
            GuideStep::SessionMode => {
                let name = state
                    .workspace
                    .as_ref()
                    .map(|w| w.name.clone())
                    .unwrap_or_default();
                (
                    format!("项目定了：**{name}**。接着选会话方式，回复编号："),
                    vec![GuideOption::History, GuideOption::New],
                )
            }
            GuideStep::SessionPick => {
                let cwd = state.workspace.as_ref().map(|w| w.path.clone());
                let in_project: Vec<SessionRef> = sessions
                    .iter()
                    .filter(|s| match (&cwd, &s.cwd) {
                        (Some(c), Some(sc)) => same_directory(sc, c),
                        _ => false,
                    })
                    .cloned()
                    .collect();
                let listed = if cwd.is_none() { sessions.to_vec() } else { in_project };
                if listed.is_empty() {
                    (
                        "这个项目还没有历史会话。回复 1 新建一个：".to_string(),
                        vec![GuideOption::New],
                    )
                } else {
                    (
                        "选一个历史会话接管，回复编号：".to_string(),
                        listed
                            .into_iter()
                            .map(GuideOption::Session)
                            .collect(),
                    )
                }
            }
            GuideStep::Model => {
                let models: Vec<ModelRef> = if self.dsh.is_connected() {
                    self.cached_models_catalog()
                        .await
                        .into_iter()
                        .map(|m| ModelRef::new(m.provider, m.model, m.name))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut opts = if matches!(state.effort,EffortChoice::Chosen(_)) {
                    Vec::new()
                } else { vec![GuideOption::DefaultModel] };
                opts.extend(models.into_iter().map(GuideOption::Model));
                (
                    "模型用默认还是自己选？回复编号（回复「默认」也行）：".to_string(),
                    opts,
                )
            }
            GuideStep::Effort => {
                let mut opts: Vec<GuideOption> = EFFORT_LEVELS
                    .iter()
                    .map(|(v, _)| GuideOption::Effort(v.to_string()))
                    .collect();
                opts.push(GuideOption::DefaultEffort);
                (
                    "最后选模型强度（思考强度），回复编号，也可以直接说 low / medium / high / max："
                        .to_string(),
                    opts,
                )
            }
            GuideStep::Confirm => unreachable!(),
            }
        };
        if options.is_empty() {
            self.reply_control_result(msg,chat_key,ch,"暂时没有可用选项，请检查 DSH 连接。",false).await;
            return;
        }
        state.options = options;
        state.view_id = Uuid::new_v4().simple().to_string();
        state.touch();
        if msg.raw_msg_type == "desktop" {
            let bot = self.execution_profile();
            self.get_or_create_binding(msg, chat_key, &bot);
        }
        let text = heading.unwrap_or(&question).to_owned();
        let card = cards::guide(&state, 0);
        self.pending_guides
            .lock()
            .unwrap()
            .insert(chat_key.to_string(), state);
        if let Some(card) = card {
            let fallback = cards::page_fallback(&card);
            self.record_control_result(msg, chat_key, &format!("{} · 10 分钟内有效。", card.title), true).await;
            self.send_choice_card(msg, chat_key, ch, card, fallback).await;
        } else {
            self.reply_control(msg, chat_key, ch, &text).await;
        }
    }

    /// Returns true when the guide consumed the reply. Numbered replies
    /// have priority over ordinary routing while a guide is active.
    async fn handle_guide_reply(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        let state = {
            let mut map = self.pending_guides.lock().unwrap();
            match map.get(chat_key) {
                Some(g) if g.expires_at > std::time::Instant::now() => Some(g.clone()),
                Some(_) => {
                    map.remove(chat_key);
                    None
                }
                None => None,
            }
        };
        let Some(mut state) = state else {
            return false;
        };
        let text = msg.text.trim();
        let (workspaces, sessions, _models) = self.route_candidates(&chat_key).await;
        // Atomically claim the same view that desktop and WeCom buttons use.
        {
            let mut guides = self.pending_guides.lock().unwrap();
            if !guides.get(chat_key).is_some_and(|g| g.view_id == state.view_id && g.expires_at > std::time::Instant::now()) {
                return true;
            }
            guides.remove(chat_key);
        }
        match parse_guide_reply(text, state.options.len()) {
            GuideReply::Cancel => {
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "好的，已取消开会话，DSH 那边什么都没收到。",
                )
                .await;
                true
            }
            GuideReply::Back => {
                if state.back() {
                    self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                        .await;
                } else {
                    self.pending_guides.lock().unwrap().insert(chat_key.to_owned(), state);
                    self.reply_control(
                        msg,
                        chat_key,
                        ch,
                        "已经是第一步了，回复编号选，或「取消」放弃。",
                    )
                    .await;
                }
                true
            }
            GuideReply::Select(index) => {
                if state.apply(index) {
                    self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                        .await;
                }
                true
            }
            GuideReply::Default => {
                let index = state.options.iter().position(|o| {
                    matches!(o, GuideOption::DefaultModel | GuideOption::DefaultEffort)
                });
                let index = index.or(match state.step {
                    // Skip = current/first project, new session, most recent.
                    GuideStep::Project | GuideStep::SessionPick => Some(0),
                    GuideStep::SessionMode => state
                        .options
                        .iter()
                        .position(|o| matches!(o, GuideOption::New)),
                    _ => None,
                });
                match index {
                    Some(i) if state.apply(i) => {
                        self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                            .await;
                    }
                    _ => {
                        self.render_guide(
                            state,
                            msg,
                            chat_key,
                            ch,
                            &workspaces,
                            &sessions,
                            Some("这一步没有默认项，回复编号选一个："),
                        )
                        .await;
                    }
                }
                true
            }
            GuideReply::Effort(value) => {
                if state.step == GuideStep::Effort {
                    if let Some(i) = state
                        .options
                        .iter()
                        .position(|o| matches!(o, GuideOption::Effort(e) if e == &value))
                    {
                        state.apply(i);
                    }
                } else {
                    state.effort = EffortChoice::Chosen(value);
                    state.step = state.next_missing().unwrap_or(GuideStep::Confirm);
                }
                self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                    .await;
                true
            }
            GuideReply::Unknown => {
                // A fresh query/list abandons the guide and is answered
                // normally. Anything else just re-asks the question.
                let decision = parse_route(text, &workspaces, &sessions);
                if decision.is_bridge_handled() {
                    return false;
                }
                {
                    // Unknown text inside the guide is never stashed as
                    // a task: that is how a stray number/option word
                    // used to leak into DSH after the switch. Re-ask.
                    self.render_guide(
                        state,
                        msg,
                        chat_key,
                        ch,
                        &workspaces,
                        &sessions,
                        Some("没看懂，回复编号选就行："),
                    )
                    .await;
                }
                true
            }
        }
    }

    /// Compound control ("新建会话，当前目录，模型切到 X，强度 max")
    /// enters the guide prefilled with whatever was said; only the
    /// missing elements are asked. Ambiguous model references list
    /// candidates, never guessed.
    #[allow(clippy::too_many_arguments)]
    async fn start_control_guide(
        &self,
        ops: ControlOps,
        task: Option<String>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        let mut state = GuideState::default();
        self.prefill_guide_from_binding(&mut state, chat_key, workspaces, sessions);
        if ops.new_session {
            state.session_mode = Some(SessionMode::New);
            state.session = None;
        }
        if !ops.current_dir && state.workspace.is_some() && ops.new_session {
            // "新建会话" without a directory still asks which project,
            // unless the user said current dir.
            state.workspace = None;
        }
        if let Some(effort) = &ops.effort {
            if matches!(effort.as_str(), "low" | "medium" | "high" | "max" | "minimal" | "xhigh") {
                state.effort = EffortChoice::Chosen(effort.clone());
            } else {
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    &format!("强度「{effort}」不是我认识的档位。回复「模型强度」我列出来让你选，没有发进会话。"),
                )
                .await;
                return;
            }
        }
        state.task = task;
        if let Some(query) = ops.model_query.as_deref() {
            let catalog = if self.dsh.is_connected() {
                self.dsh.models_catalog().await.unwrap_or_default()
            } else {
                Vec::new()
            };
            if catalog.is_empty() {
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "拿不到 DSH 的模型列表，模型这一项现在选不了，我不会把设置指令当任务发进会话。执行器连通后再发一次。",
                )
                .await;
                return;
            }
            let q = query.trim().to_lowercase();
            let numeric_only = !q.is_empty() && q.chars().all(|c| c.is_ascii_digit());
            let exact: Vec<&DshModelInfo> = catalog
                .iter()
                .filter(|m| {
                    m.model.to_lowercase() == q
                        || m.name.to_lowercase() == q
                        || format!("{}/{}", m.provider, m.model).to_lowercase() == q
                })
                .collect();
            let contains: Vec<&DshModelInfo> = catalog
                .iter()
                .filter(|m| m.model.to_lowercase().contains(&q) || m.name.to_lowercase().contains(&q))
                .collect();
            if !numeric_only && exact.len() == 1 {
                let m = exact[0];
                state.model = ModelChoice::Chosen(ModelRef::new(
                    m.provider.clone(),
                    m.model.clone(),
                    m.name.clone(),
                ));
            } else if !numeric_only && exact.is_empty() && contains.len() == 1 {
                let m = contains[0];
                state.model = ModelChoice::Chosen(ModelRef::new(
                    m.provider.clone(),
                    m.model.clone(),
                    m.name.clone(),
                ));
            } else {
                let pool: Vec<&DshModelInfo> = if contains.is_empty() {
                    catalog.iter().collect()
                } else {
                    contains
                };
                state.model = ModelChoice::Unknown;
                state.step = GuideStep::Model;
                let options: Vec<GuideOption> = pool
                    .into_iter()
                    .map(|m| {
                        GuideOption::Model(ModelRef::new(
                            m.provider.clone(),
                            m.model.clone(),
                            m.name.clone(),
                        ))
                    })
                    .collect();
                self.render_guide_with_options(
                    state,
                    options,
                    &format!("「{query}」指的是哪个模型？我不猜，回复编号选一个："),
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                )
                .await;
                return;
            }
        }
        self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
            .await;
    }

    async fn execute_guide(
        &self,
        state: GuideState,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        _sessions: &[SessionRef],
    ) {
        if !self.dsh.is_connected() {
            self.reply_control_result(
                msg, chat_key, ch,
                "执行器还没连接，会话没有开启。先在桌面端「DSH 连接器」里连上，再说「开会话」。",
                false,
            )
            .await;
            return;
        }
        let Some(workspace) = state.workspace.clone() else {
            self.reply_control_result(
                msg, chat_key, ch,
                "还没选定项目目录，会话没有开启。回复「开会话」重新选项目。",
                false,
            )
            .await;
            return;
        };
        let bot = self.execution_profile();
        if !bot.tool_groups.control {
            self.reply_control_result(msg,chat_key,ch,"此连接器未启用会话控制，请在设置中检查权限。",false).await;
            return;
        }
        let mut binding = self.get_or_create_binding(msg, chat_key, &bot);
        if let Some(s) = &state.session {
            if !self.session_available(chat_key, &s.id) {
                self.reply_control_result(msg, chat_key, ch, "此会话属于其他对话，请新建会话。", false).await;
                return;
            }
            if !s.cwd.as_deref().is_some_and(|cwd| same_directory(cwd, &workspace.path)) {
                self.reply_control_result(msg, chat_key, ch, "历史对话与所选目录不匹配，请重新选择。", false).await;
                return;
            }
        }
        let session_id = match (state.session_mode, &state.session) {
            (Some(SessionMode::History), Some(s)) => s.id.clone(),
            _ => match self
                .create_session_in(&workspace.path, binding.clone(), &bot)
                .await
            {
                Ok(id) => id,
                Err(err) => {
                    self.reply_control_result(
                        msg, chat_key, ch,
                        &format!("新建会话失败：{err}。任务没有发出去。"),
                        false,
                    )
                    .await;
                    return;
                }
            },
        };
        binding = self
            .bots
            .lock()
            .unwrap()
            .get_binding(chat_key)
            .unwrap_or(binding);
        if binding.session_id.as_ref() != Some(&session_id) {
            binding.override_model = None;
        }
        binding.bot_id = bot.id.clone();
        binding.session_id = Some(session_id.clone());
        binding.workspace_id = workspace.id.clone().or_else(|| {
            workspaces
                .iter()
                .find(|w| same_directory(&w.path, &workspace.path))
                .and_then(|w| w.id.clone())
        });
        binding.workspace_path = Some(workspace.path.clone());
        binding.override_cwd = Some(workspace.path.clone());
        binding.harness_id = "dsh".to_string();
        binding.last_route_at = Some(Utc::now().to_rfc3339());

        // Apply model/effort only when the user chose something; pure
        // defaults leave DSH settings untouched.
        let chosen_model = match &state.model {
            ModelChoice::Chosen(m) => Some(m.clone()),
            ModelChoice::Default { known } => known.clone(),
            ModelChoice::Unknown => None,
        };
        let chosen_effort = match &state.effort {
            EffortChoice::Chosen(e) => Some(e.clone()),
            _ => None,
        };
        let need_apply = matches!(state.model, ModelChoice::Chosen(_)) || chosen_effort.is_some();
        if need_apply {
            if let Some(m) = &chosen_model {
                if let Err(err) = self
                    .dsh
                    .session_select_model(&session_id, &m.provider, &m.model, chosen_effort.as_deref())
                    .await
                {
                    let _ = self.bots.lock().unwrap().upsert_binding(binding);
                    self.reply_control_result(
                        msg, chat_key, ch,
                        &format!("会话已开启，但模型/强度设置失败：{err}。任务没有发出去。"),
                        false,
                    )
                    .await;
                    return;
                }
                binding.override_model = Some(BotModelSelection {
                    provider: m.provider.clone(),
                    model: m.model.clone(),
                    reasoning_effort: chosen_effort.clone(),
                });
            }
        }
        let saved = self.bots.lock().unwrap().upsert_binding(binding);
        if let Err(error) = saved {
            self.reply_control_result(msg, chat_key, ch, &format!("未能切换会话，任务没有发送。{error}"), false).await;
            return;
        }
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
                workspace_path: Some(workspace.path.clone()),
                chat_key: Some(chat_key.to_string()),
                channel_id: Some(msg.channel_id.clone()),
                chat_id: Some(msg.chat_id.clone()),
                chat_type: Some(msg.chat_type.clone()),
                bot_id: bot.id.clone(),
                hop_count: 0,
            },
        );
        self.audit
            .record(
                "info",
                "routing",
                &msg.user_id,
                format!("引导开会话：{}", state.summary_lines().join("；")),
                Some(json!({ "botId": bot.id, "sessionId": session_id })),
            )
            .await;
        if let Some(task) = state.task.as_deref() {
            self.deliver_with_files(task, &state.attachment_paths, msg).await;
        } else if let Some(next) = state.after_open {
            let tool = match next {
                AfterOpen::Permissions => harness::Tool::Permissions,
                AfterOpen::Plans => harness::Tool::Plans,
                AfterOpen::Skills => harness::Tool::Skills,
            };
            let mut follow = msg.clone();
            follow.frame.headers.req_id.clear();
            self.show_settings(tool,&follow,chat_key,ch).await;
        } else if msg.raw_msg_type != "card_event" {
            self.reply_control(msg, chat_key, ch, &format!("已选择项目「{}」，可以告诉我任务了。", workspace.name)).await;
        }
    }

    async fn execute_pending_candidate(
        &self,
        pending: &PendingRouteConfirmation,
        index: usize,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        if binding.as_ref().and_then(|b| b.session_id.as_ref()) != pending.session_id.as_ref() {
            self.reply_control_result(msg,chat_key,ch,"对话已经切换，请重新选择。",false).await;
            return;
        }
        let owner = self.execution_profile();
        if owner.connector_id.as_deref() != Some("dsh") || binding.as_ref().is_some_and(|b| b.bot_id != owner.id) {
            self.reply_control_result(msg,chat_key,ch,"DSH 尚未绑定，请先配置连接器。",false).await;
            return;
        }
        let mut original = msg.clone();
        original.msg_id = pending.original_message_id.clone();
        original.text = pending.original_text.clone();
        let msg = &original;
        match &pending.candidates[index] {
            PendingRouteCandidate::StopSession(id) => {
                let result=self.stop_selected_session(chat_key,id).await;
                let (ok,text)=match result {
                    Ok(())=>(true,"已向选中的会话请求停止，等待 DSH 确认。".to_owned()),
                    Err(e)=>(false,e.to_string()),
                };
                self.reply_control_result(msg,chat_key,ch,&text,ok).await;
                return;
            }
            PendingRouteCandidate::QuotedTask { session, path } => {
                if self.validate_quoted_task(msg, chat_key, ch, session, path, pending).await {
                    if let Some(task) = &pending.task {
                        self.deliver_with_files(task, &pending.attachment_paths, msg).await;
                    }
                }
                return;
            }
            PendingRouteCandidate::ReopenQuote(ws, files) => {
                if !self.quote_directory_available(&ws.path).await {
                    self.reply_control_result(msg, chat_key, ch, "原目录已不可用，请重新选择项目。任务未发送。", false).await;
                    return;
                }
                let state = GuideState {
                    workspace: Some(ws.clone()), session_mode: Some(SessionMode::New),
                    model: ModelChoice::Default { known: None }, effort: EffortChoice::Default,
                    task: pending.task.clone(), attachment_paths: files.clone(),
                    ..Default::default()
                };
                self.execute_guide(state, msg, chat_key, ch, workspaces, sessions).await;
                return;
            }
            PendingRouteCandidate::Tool(tool) => {
                self.run_tool(tool, pending, msg, chat_key, ch, workspaces, sessions).await;
                return;
            }
            PendingRouteCandidate::Control { ops, model } => {
                self.execute_control_ops(ops.clone(), model.clone(), pending.task.clone(), msg, chat_key, ch, true).await;
                return;
            }
            PendingRouteCandidate::ModelChoice { ops, provider, model, name } => {
                self.execute_control_ops(ops.clone(), Some((provider.clone(), model.clone(), name.clone())), pending.task.clone(), msg, chat_key, ch, false).await;
                return;
            }
            PendingRouteCandidate::Guide(state) => {
                self.execute_guide(state.clone(), msg, chat_key, ch, workspaces, sessions).await;
                return;
            }
            _ => {}
        }
        if matches!(&pending.candidates[index], PendingRouteCandidate::SendTask) {
            if let Some(task) = pending.task.as_deref() {
                self.deliver_with_files(task, &pending.attachment_paths, msg).await;
            }
            return;
        }
        let decision = match &pending.candidates[index] {
            PendingRouteCandidate::Workspace(w) => RouteDecision::SwitchWorkspace {
                workspace: w.clone(),
                task: pending.task.clone(),
            },
            PendingRouteCandidate::Session(s) => RouteDecision::SwitchSession {
                session: s.clone(),
                task: pending.task.clone(),
            },
            PendingRouteCandidate::Model(m) => RouteDecision::SwitchModel {
                model: m.clone(),
            },
            PendingRouteCandidate::NewSession => RouteDecision::NewSession {
                task: pending.task.clone(),
            },
            PendingRouteCandidate::SendTask
            | PendingRouteCandidate::StopSession(_)
            | PendingRouteCandidate::ReopenQuote(..)
            | PendingRouteCandidate::QuotedTask { .. }
            | PendingRouteCandidate::Tool(_)
            | PendingRouteCandidate::Control { .. }
            | PendingRouteCandidate::Guide(_)
            | PendingRouteCandidate::ModelChoice { .. } => unreachable!(),
        };
        self.execute_route_decision(
            decision,
            msg,
            chat_key,
            ch,
            workspaces,
            sessions,
            pending.guard_override,
            true,
        )
        .await;
    }

    /// Every user task, including attachments and quotes, passes through this gate.
    async fn try_handle_route(
        self: &Arc<Self>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        main: bool,
    ) -> bool {
        if main && msg.attachments.is_empty() && msg.text.split_whitespace().next()==Some("/执行") {
            let mut request=msg.clone();
            request.text=msg.text.trim_start().trim_start_matches("/执行").trim().to_string();
            if request.text.is_empty() {
                self.reply_control(msg,chat_key,ch,"请在 /执行 后填写任务，确认项目与会话后再发送。").await;
                return true;
            }
            self.pending_guides.lock().unwrap().remove(chat_key);
            self.pending_route_confirmations.lock().unwrap().remove(chat_key);
            let (ws,sessions,_)=self.route_candidates(chat_key).await;
            return self.gate_dsh_dispatch(&request,chat_key,ch,&ws,&sessions).await;
        }
        if !msg.attachments.is_empty() {
            if msg.attachments.iter().any(|a| a.local_path.is_none()) {
                self.reply_control_result(msg, chat_key, ch, "附件未下载成功，请重新发送。任务尚未提交。", false).await;
                return true;
            }
            self.pending_guides.lock().unwrap().remove(chat_key);
            self.pending_route_confirmations.lock().unwrap().remove(chat_key);
            let mut request = msg.clone();
            if request.text.trim().is_empty() {
                request.text = "查看附件并概括内容".into();
            }
            for attachment in &msg.attachments {
                request.text.push_str(&format!("\n附件：{}", attachment.filename.as_deref().unwrap_or("企微附件")));
            }
            let (ws, sessions, _) = self.route_candidates(chat_key).await;
            return self.gate_dsh_dispatch(&request, chat_key, ch, &ws, &sessions).await;
        }

        // Guided open-session replies (numbers/default/back/cancel)
        // have priority over ordinary routing and the translator.
        if self.handle_page_request(msg, chat_key, ch).await { return true; }
        if matches!(msg.text.trim(), "菜单"|"选项"|"操作"|"/help") {
            self.pending_guides.lock().unwrap().remove(chat_key);
        }
        if self.handle_guide_reply(msg, chat_key, ch).await {
            return true;
        }

        let client = self.translator_client().await;
        let model_ready = !main && client.is_ready();

        // A held confirmation gets first claim on replies.
        let pending = {
            let mut map = self.pending_route_confirmations.lock().unwrap();
            match map.get(chat_key) {
                Some(p) if p.expires_at > std::time::Instant::now() => Some(p.clone()),
                Some(_) => {
                    map.remove(chat_key);
                    None
                }
                None => None,
            }
        };
        if let Some(pending) = pending {
            let text = msg.text.trim();
            if matches!(text, "上一步" | "返回" | "改选" | "重选")
                && matches!(pending.candidates.first(), Some(PendingRouteCandidate::Guide(_)))
            {
                if self.take_route_action(chat_key, &pending.confirm_id, CardAction::Back).is_none() {
                    return true;
                }
                if let Some(PendingRouteCandidate::Guide(mut state)) =
                    pending.candidates.first().cloned()
                {
                    state.back();
                    let (workspaces, sessions, _models) = self.route_candidates(&chat_key).await;
                    self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                        .await;
                }
                return true;
            }
            if matches!(text, "取消" | "算了" | "不用了" | "cancel") {
                if self.take_route_action(chat_key, &pending.confirm_id, CardAction::Cancel).is_none() {
                    return true;
                }
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "好的，已取消切换，任务没有发出去。",
                )
                .await;
                return true;
            }
            let confirmed_index = (!pending.guard_override).then(|| parse_confirmation_reply(text, pending.candidates.len())).flatten().or_else(
                || {
                    if pending.candidates.len() == 1 {
                        let ok = if pending.guard_override {
                            parse_strict_confirmation(text)
                        } else {
                            parse_dispatch_confirmation(text)
                        };
                        ok.then_some(0)
                    } else {
                        None
                    }
                },
            );
            if let Some(index) = confirmed_index {
                if pending.actionable && pending.task.is_some() {
                    self.reply_control(msg,chat_key,ch,"请点击最新卡片上的执行按钮，文字确认不会派发任务。").await;
                    return true;
                }
                let action = if pending.actionable { CardAction::Approve } else { CardAction::Pick(index) };
                if self.take_route_action(chat_key, &pending.confirm_id, action).is_none() {
                    return true;
                }
                let (workspaces, sessions, _models) = self.route_candidates(&chat_key).await;
                self.execute_pending_candidate(&pending, index, msg, chat_key, ch, &workspaces, &sessions)
                    .await;
                return true;
            }

            // Deterministic only: a reply that is not a number /
            // confirm / cancel for this list never gets reinterpreted
            // by the small model. An out-of-range option word keeps
            // the list alive and re-prompts; real new work drops the
            // pending list and continues below.
            if is_option_reply(text) {
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "这个编号不在刚才的列表里。回复列表里的编号选，或回复「取消」放弃。",
                )
                .await;
                return true;
            }
            self.take_route_action(chat_key, &pending.confirm_id, CardAction::Cancel);
        }

        if self.handle_harness(msg, chat_key, ch).await { return true; }
        if main && self.agent.rig_mode() && (matches!(parse_route(&msg.text,&[],&[]), RouteDecision::ListRunning)
            || (self.agent_timeout().is_some() && msg.text.contains('第') && msg.text.contains('个') && !msg.text.starts_with('/'))) {
            self.main_input(msg,chat_key,ch).await;
            return true;
        }
        if main && !looks_like_routing(&msg.text,&[]) && !msg.text.trim_start().starts_with('/')
            && matches!(parse_route(&msg.text,&[],&[]),RouteDecision::Passthrough) {
            self.main_input(msg,chat_key,ch).await;
            return true;
        }

        // Simplified control plane: deterministic rules first. The
        // small model only classifies a message the rules could not
        // settle but that still smells like a control instruction;
        // it never reinterprets numbered replies (consumed above)
        // and never splits tasks out of control sentences.
        let (workspaces, sessions, models) = self.route_candidates(&chat_key).await;
        // Explicit skill references must reach the normal approval gate verbatim;
        // words in their arguments are not requests to switch folders or models.
        if msg.text.trim_start().starts_with('/') {
            let sid = self.bots.lock().unwrap().get_binding(chat_key).and_then(|b| b.session_id);
            if let (Some(sid), Some(token)) = (sid, msg.text.split_whitespace().next()) {
                let skills = self.dsh.session_skills(&sid).await.unwrap_or_default();
                if skills.iter().any(|s| s.name == &token[1..]) {
                    return self.gate_dsh_dispatch(msg, chat_key, ch, &workspaces, &sessions).await;
                }
            }
        }
        let rule_decision = parse_route(&msg.text, &workspaces, &sessions);
        if main && matches!(rule_decision,RouteDecision::Passthrough) {
            self.main_input(msg,chat_key,ch).await;
            return true;
        }
        if matches!(rule_decision, RouteDecision::Passthrough)
            && !crate::gateway::routing::is_obvious_task_for_model_skip(&msg.text) {
            let binding = self.bots.lock().unwrap().get_binding(chat_key);
            let named: Vec<_> = workspaces.iter().filter(|w| w.name.chars().count() >= 2
                && msg.text.to_lowercase().contains(&w.name.to_lowercase())).cloned().collect();
            let current = binding.as_ref().and_then(|b| b.workspace_path.as_deref());
            // A named project must not silently fall through to another active directory.
            if !named.is_empty() && !(named.len() == 1 && current.is_some_and(|path| same_directory(path,&named[0].path))) {
                let state = GuideState {
                    workspace: (named.len() == 1).then(|| named[0].clone()),
                    task: sanitize_task(Some(msg.text.clone())),
                    model: ModelChoice::Default { known: None },
                    effort: EffortChoice::Default,
                    ..Default::default()
                };
                self.start_guide(state,msg,chat_key,ch,&named,&sessions,None).await;
                return true;
            }
        }
        let decision = if !matches!(rule_decision, RouteDecision::Passthrough) {
            rule_decision
        } else if model_ready && looks_like_routing(&msg.text, &workspaces) {
            let binding = self.bots.lock().unwrap().get_binding(chat_key);
            let current =
                Self::format_current_route_summary(binding.as_ref(), &workspaces, &sessions);
            let habits = self.habit_summary_for_bot(&surface_id(chat_key));
            match client
                .translate_input(&msg.text, &workspaces, &sessions, &models, &[], &current, &habits)
                .await
            {
                Ok(RouteDecision::SelectCandidate { .. } | RouteDecision::CancelPending |
                    RouteDecision::StopCurrent | RouteDecision::CompactCurrent) => {
                    rule_decision
                }
                Ok(model_decision) => model_decision,
                Err(err) => {
                    self.audit
                        .record("warn", "routing", &msg.user_id, err, None)
                        .await;
                    self.notify_state_changed("routing-warn");
                    rule_decision
                }
            }
        } else {
            rule_decision
        };
        if matches!(decision, RouteDecision::Passthrough) {
            return self.gate_dsh_dispatch(msg, chat_key, ch, &workspaces, &sessions).await;
        }
        self.execute_route_decision(decision, msg, chat_key, ch, &workspaces, &sessions, false, false)
            .await;
        true
    }

    /// Gate every task dispatch to DSH so the user always sees the understood
    /// intent and exact command before approving execution.
    async fn gate_dsh_dispatch(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) -> bool {
        // Hard guard: option/confirmation/greeting text is never work.
        if sanitize_task(Some(msg.text.clone())).is_none() {
            self.reply_control(
                msg,
                chat_key,
                ch,
                "这条是选项/确认/寒暄，我不发给 DSH。需要输入什么命令、执行什么任务吗？",
            )
            .await;
            return true;
        }
        if !self.dsh.is_connected() {
            self.reply_control(
                msg,
                chat_key,
                ch,
                "DSH 还没连接。请在桌面端左上角展开侧栏，打开「DSH 连接器」完成连接。任务尚未发送。",
            )
            .await;
            return true;
        }
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let session_id = binding
            .as_ref()
            .and_then(|b| b.session_id.as_deref())
            .filter(|sid| !sid.trim().is_empty());
        let summary = summarize_task(&msg.text);
        if let Some(sid) = session_id {
            let bot = self.execution_profile();
            let cwd = binding
                .as_ref()
                .and_then(|b| b.workspace_path.clone())
                .unwrap_or_else(|| resolve_effective_cwd(binding.as_ref(), &bot));
            let ws_name = workspaces
                .iter()
                .find(|w| same_directory(&w.path, &cwd))
                .map(|w| w.name.clone())
                .unwrap_or_else(|| cwd.clone());
            let sess_title = sessions
                .iter()
                .find(|s| s.id == sid)
                .map(|s| s.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| sid.to_string());
            let heading = format_confirm_heading(
                "交给 DSH 执行",
                &format!("项目「{ws_name}」 · {sess_title} · 任务：{summary}"),
            );
            self.store_pending_confirmation(
                msg,
                chat_key,
                ch,
                vec![PendingRouteCandidate::SendTask],
                Some(msg.text.clone()),
                false,
                &heading,
            )
            .await;
        } else {
            let mut state = GuideState::default();
            state.task = sanitize_task(Some(msg.text.clone()));
            state.attachment_paths = msg.attachments.iter().filter_map(|a| a.local_path.clone()).collect();
            state.model = ModelChoice::Default { known: None };
            state.effort = EffortChoice::Default;
            self.start_guide(
                state,
                msg,
                chat_key,
                ch,
                workspaces,
                sessions,
                Some(&format!("任务记下了：「{summary}」。先把会话选好，我一步步问：")),
            )
            .await;
        }
        true
    }

    async fn store_pending_confirmation(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        candidates: Vec<PendingRouteCandidate>,
        task: Option<String>,
        guard_override: bool,
        heading: &str,
    ) {
        self.store_pending_confirmation_with_opts(
            msg,
            chat_key,
            ch,
            candidates,
            task,
            guard_override,
            heading,
            None,
            false,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn store_pending_confirmation_with_opts(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        candidates: Vec<PendingRouteCandidate>,
        task: Option<String>,
        guard_override: bool,
        heading: &str,
        _current_session_id: Option<&str>,
        is_list_query: bool,
    ) {
        let text = if guard_override {
            format!("{heading}\n这是高风险操作。回复「确认」才执行，或回复「取消」。")
        } else {
            format!("{heading}\n回复「确认」执行，或回复「取消」。")
        };
        let confirm_id = format!("rt-{}", Uuid::new_v4().simple());
        let use_card = !is_list_query && candidates.len() == 1;
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let pending = PendingRouteConfirmation {
            confirm_id,
            candidates,
            task,
            original_text: msg.text.clone(),
            original_message_id: msg.msg_id.clone(),
            attachment_paths: msg.attachments.iter().filter_map(|a| a.local_path.clone()).collect(),
            guard_override,
            expires_at: std::time::Instant::now() + Duration::from_secs(600),
            heading: heading.to_string(),
            bot_id: ASSISTANT.into(),
            actionable: use_card,
            session_id: binding.and_then(|b| b.session_id),
        };
        let card = cards::route(&pending, 0);
        self.pending_route_confirmations.lock().unwrap().insert(chat_key.to_string(), pending);
        self.notify_state_changed("pending-route");
        if let Some(card) = card {
            let text = if use_card {text} else {cards::page_fallback(&card)};
            self.send_choice_card(msg, chat_key, ch, card, text).await;
        } else {
            self.reply_control(msg, chat_key, ch, &text).await;
        }
    }

    async fn deliver_with_files(&self, task: &str, files: &[String], msg: &WeComInboundMessage) {
        let mut prompt = task.to_owned();
        for path in files {
            prompt.push_str(&format!("\n[企微附件本地路径：{path}]"));
        }
        self.deliver_routed_task(&prompt, msg).await;
    }

    async fn deliver_routed_task(&self, task: &str, msg: &WeComInboundMessage) {
        // Last line of defence: a consumed number/option/greeting
        // must never reach DSH as a prompt, whatever path produced it.
        let Some(task) = sanitize_task(Some(task.to_string())) else {
            tracing::warn!("[gateway] refused to deliver non-task text to DSH: {task:?}");
            return;
        };
        self.dispatch_confirmed_task(task, msg).await;
    }

    /// Execute compound control ops (new session / model switch / effort
    /// switch) through the DSH API. These are control-layer operations:
    /// they are never delivered into a session as a task prompt. An
    /// ambiguous model reference ("那个16") is clarified with a numbered
    /// catalog list, never guessed.
    async fn execute_control_ops(
        &self,
        ops: ControlOps,
        resolved_model: Option<(String, String, String)>,
        task: Option<String>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        dispatch_confirmed: bool,
    ) {
        if !self.dsh.is_connected() {
            self.reply_control_result(msg, chat_key, ch, "执行器还没连接，控制操作没有执行。先在桌面端「DSH 连接器」里连上再发一次。", false).await;
            return;
        }
        // Resolve the model target against the real catalog.
        let mut model = resolved_model;
        if model.is_none() {
            if let Some(query) = ops.model_query.as_deref() {
                let catalog = self.dsh.models_catalog().await.unwrap_or_default();
                if catalog.is_empty() {
                    self.reply_control_result(msg, chat_key, ch, "拿不到 DSH 的模型列表，模型切换这一项现在做不了，我不会把设置指令当任务发进会话。其他操作也先停在这里，你确认执行器连通后再发一次。", false).await;
                    return;
                }
                let q = query.trim().to_lowercase();
                let numeric_only = !q.is_empty() && q.chars().all(|c| c.is_ascii_digit());
                let exact: Vec<&DshModelInfo> = catalog
                    .iter()
                    .filter(|m| {
                        m.model.to_lowercase() == q
                            || m.name.to_lowercase() == q
                            || format!("{}/{}", m.provider, m.model).to_lowercase() == q
                    })
                    .collect();
                let contains: Vec<&DshModelInfo> = catalog
                    .iter()
                    .filter(|m| {
                        m.model.to_lowercase().contains(&q) || m.name.to_lowercase().contains(&q)
                    })
                    .collect();
                // A bare number could be a list index or part of a model
                // name — never guess it, even on a single contains hit.
                if !numeric_only && exact.len() == 1 {
                    let m = exact[0];
                    model = Some((m.provider.clone(), m.model.clone(), m.name.clone()));
                } else if !numeric_only && exact.is_empty() && contains.len() == 1 {
                    let m = contains[0];
                    model = Some((m.provider.clone(), m.model.clone(), m.name.clone()));
                } else {
                    let pool: Vec<&DshModelInfo> = if contains.is_empty() {
                        catalog.iter().collect()
                    } else {
                        contains
                    };
                    let candidates: Vec<PendingRouteCandidate> = pool
                        .into_iter()
                        .map(|m| PendingRouteCandidate::ModelChoice {
                            ops: ops.clone(),
                            provider: m.provider.clone(),
                            model: m.model.clone(),
                            name: m.name.clone(),
                        })
                        .collect();
                    self.store_pending_confirmation(
                        msg,
                        chat_key,
                        ch,
                        candidates,
                        task,
                        false,
                        &format!(
                            "「{query}」指的是哪个模型？我不猜，你回复编号选一个，选完我再逐项确认后执行："
                        ),
                    )
                    .await;
                    return;
                }
            }
        }
        // Effort-only switch needs a known current model: the DSH API
        // (session/selectModel) takes provider+model+reasoningEffort.
        let existing = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.execution_profile();
        if model.is_none() && ops.effort.is_some() {
            let current = existing
                .as_ref()
                .and_then(|b| b.override_model.clone())
                .or_else(|| bot.default_model.clone());
            match current {
                Some(sel) => {
                    model = Some((sel.provider, sel.model.clone(), sel.model));
                }
                None => {
                    self.reply_control_result(msg, chat_key, ch, "强度切换需要知道当前模型，但这边没有记录当前模型，DSH 接口也不能只改强度。先告诉我切到哪个模型（带上强度一起说），我一并设置；这条没有发进会话。", false).await;
                    return;
                }
            }
        }
        if let Some(effort) = ops.effort.as_deref() {
            if !matches!(effort, "low" | "medium" | "high" | "max" | "minimal" | "xhigh") {
                self.reply_control_result(msg, chat_key, ch, &format!("强度「{effort}」不是我认识的档位（low/medium/high/max），没有执行，也没有发进会话。换个说法再发一次。"), false).await;
                return;
            }
        }

        let binding = self.get_or_create_binding(msg, chat_key, &bot);
        let cwd = resolve_effective_cwd(Some(&binding), &bot);

        if !dispatch_confirmed {
            let mut items = vec![format!("- 项目：{cwd}")];
            if ops.new_session {
                items.push(format!("- 新建会话：当前项目/目录（`{cwd}`）"));
            }
            if let Some((provider, model_id, name)) = &model {
                items.push(format!(
                    "- 模型：{}（{provider}/{model_id}）",
                    if name.trim().is_empty() { model_id.as_str() } else { name.trim() }
                ));
            }
            if let Some(effort) = &ops.effort {
                items.push(format!("- 强度：{effort}"));
            }
            match &task {
                Some(task) => items.push(format!("- 任务：{}", summarize_task(task))),
                None => items.push("- 任务：无（只做上面的控制操作，不发消息进会话）".to_string()),
            }
            let heading = format!(
                "分发前确认一下，我理解的控制操作是：\n{}\n确认后才执行，DSH 那边现在还没收到。",
                items.join("\n")
            );
            self.store_pending_confirmation(
                msg,
                chat_key,
                ch,
                vec![PendingRouteCandidate::Control { ops, model }],
                task,
                false,
                &heading,
            )
            .await;
            return;
        }

        // Confirmed: create/bind the session, then apply model+effort via
        // session/selectModel. Task delivery only when real work was given.
        let session_id = if ops.new_session {
            match self.create_session_in(&cwd, binding.clone(), &bot).await {
                Ok(id) => id,
                Err(err) => {
                    self.reply_control_result(msg, chat_key, ch, &format!("新建会话失败：{err}。模型/强度没有改，任务没有发出去。"), false).await;
                    return;
                }
            }
        } else {
            match binding.session_id.clone().filter(|s| !s.trim().is_empty()) {
                Some(id) => id,
                None => {
                    self.reply_control_result(msg, chat_key, ch, "当前还没绑定会话，没法改模型/强度。先说「新建会话，模型切换到 …」或者发第一条任务开始。", false).await;
                    return;
                }
            }
        };
        let mut done: Vec<String> = Vec::new();
        if ops.new_session {
            done.push(format!("已在当前目录（`{cwd}`）新建会话"));
        }
        if let Some((provider, model_id, name)) = &model {
            match self
                .dsh
                .session_select_model(&session_id, provider, model_id, ops.effort.as_deref())
                .await
            {
                Ok(_) => {
                    // Remember the selection so later effort-only changes
                    // and new sessions keep it.
                    let mut updated = self
                        .bots
                        .lock()
                        .unwrap()
                        .get_binding(chat_key)
                        .unwrap_or_else(|| binding.clone());
                    updated.session_id = Some(session_id.clone());
                    updated.override_model = Some(crate::bots::BotModelSelection {
                        provider: provider.clone(),
                        model: model_id.clone(),
                        reasoning_effort: ops.effort.clone(),
                    });
                    let _ = self.bots.lock().unwrap().upsert_binding(updated);
                    done.push(format!(
                        "模型已切到 {}（{provider}/{model_id}）{}",
                        if name.trim().is_empty() { model_id.as_str() } else { name.trim() },
                        ops.effort
                            .as_deref()
                            .map(|e| format!("，强度 {e}"))
                            .unwrap_or_default()
                    ));
                }
                Err(err) => {
                    self.reply_control_result(msg, chat_key, ch, &format!(
                                "{}。但模型/强度设置失败：{err}。任务没有发出去。",
                                done.join("；")
                            ), false).await;
                    return;
                }
            }
        }
        self.audit
            .record(
                "info",
                "routing",
                &msg.user_id,
                format!("控制操作：{}", done.join("；")),
                Some(json!({ "botId": bot.id, "sessionId": session_id })),
            )
            .await;
        if let Some(task) = task {
            self.deliver_routed_task(&task, msg).await;
        } else if msg.raw_msg_type != "card_event" {
            self.reply_control(msg, chat_key, ch, &done.join("；")).await;
        }
    }

    async fn execute_route_decision(
        &self,
        decision: RouteDecision,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        _guard_override: bool,
        _dispatch_confirmed: bool,
    ) {
        match decision {
            RouteDecision::Passthrough => {}
            RouteDecision::ListCapabilities => {
                self.show_tools(msg,chat_key,ch).await;
            }
            RouteDecision::SearchSessions { query } => {
                if !self.dsh.is_connected() {
                    self.reply_control(msg, chat_key, ch, "执行器还没连接，连上之后才能搜索历史会话。").await;
                    return;
                }
                match self.dsh.session_search(&query).await {
                    Ok(val) => {
                        let found: Vec<_> = search_candidates(&val, sessions).into_iter().filter(|item| {
                            matches!(item, PendingRouteCandidate::Session(s) if self.session_available(chat_key, &s.id))
                        }).collect();
                        if found.is_empty() {
                            self.reply_control(msg,chat_key,ch,"没有找到带工作目录的可接续对话，请换个关键词。").await;
                        } else {
                            self.store_pending_confirmation_with_opts(msg, chat_key, ch, found, None, false,
                                "继续哪个历史对话？", None, true).await;
                        }
                    }
                    Err(err) => {
                        self.reply_control(msg, chat_key, ch, &format!("搜索会话失败：{err}")).await;
                    }
                }
            }
            RouteDecision::StopCurrent => {
                let sid = self.bots.lock().unwrap().get_binding(chat_key).and_then(|b| b.session_id);
                match sid.filter(|s| !s.trim().is_empty()) {
                    Some(sid) => {
                        self.dispatcher.abort_stream(&sid);
                        match self.dsh.session_cancel(&sid).await {
                            Ok(_) => {
                                self.reply_control(msg, chat_key, ch, "已请求停止，等待执行器确认。").await;
                            }
                            Err(err) => {
                                self.reply_control(msg, chat_key, ch, &format!("停止失败：{err}")).await;
                            }
                        }
                    }
                    None => {
                        self.reply_control(msg, chat_key, ch, "当前没有正在运行的会话。").await;
                    }
                }
            }
            RouteDecision::CompactCurrent => {
                let sid = self.bots.lock().unwrap().get_binding(chat_key).and_then(|b| b.session_id);
                match sid.filter(|s| !s.trim().is_empty()) {
                    Some(sid) => match self.dsh.commands_execute(&sid, "/compact").await {
                        Ok(_) => {
                            self.reply_control(msg, chat_key, ch, "已压缩当前会话上下文。").await;
                        }
                        Err(err) => {
                            self.reply_control(msg, chat_key, ch, &format!("压缩失败：{err}")).await;
                        }
                    },
                    None => {
                        self.reply_control(msg, chat_key, ch, "当前没有会话可压缩。").await;
                    }
                }
            }
            RouteDecision::QueryCurrent => {
                let binding = self.bots.lock().unwrap().get_binding(chat_key);
                let text = match &binding {
                    Some(b) if b.session_id.is_none() && b.workspace_path.is_none() && b.override_cwd.is_none() =>
                        "还没有打开项目。直接说任务，或发「菜单」选择项目和历史对话。".into(),
                    Some(b) => {
                        let bot = self.execution_profile();
                        let cwd = b
                            .workspace_path
                            .clone()
                            .unwrap_or_else(|| resolve_effective_cwd(Some(b), &bot));
                        let name = workspaces
                            .iter()
                            .find(|w| same_directory(&w.path, &cwd))
                            .map(|w| w.name.clone())
                            .unwrap_or_else(|| cwd.clone());
                        let session_title = b
                            .session_id
                            .as_deref()
                            .and_then(|sid| sessions.iter().find(|s| s.id == sid))
                            .map(|s| s.title.clone())
                            .filter(|t| !t.trim().is_empty())
                            .unwrap_or_else(|| "尚未创建".to_string());
                        let model_label = b
                            .override_model
                            .as_ref()
                            .or(bot.default_model.as_ref())
                            .map(|m| format!("{}/{}", m.provider, m.model))
                            .unwrap_or_else(|| "跟随 DSH 默认".to_string());
                        format!(
                            "当前项目 **{name}**（`{cwd}`）\n\n对话 · {session_title}\n\n模型 · `{model_label}`\n\n发「菜单」可以调整设置。"
                        )
                    }
                    None => "还没绑定项目。回复「开会话」我一步步带你选项目、会话、模型和强度；也可以先问「有哪些项目」。".to_string(),
                };
                self.reply_control(msg, chat_key, ch, &text).await;
            }

            RouteDecision::ListRunning => {
                let (mut running, _) = self.session_snapshot().await;
                running.retain(|s| self.session_available(chat_key, &s.session_id));
                let text = render_running_sessions(&running, self.dsh.is_connected());
                self.reply_control(msg, chat_key, ch, &text).await;
            }
            RouteDecision::ListWorkspaces => {
                // Answer + next question: picking a number starts the
                // guided flow, it does not switch anything yet.
                let mut state = GuideState::default();
                state.step = GuideStep::Project;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some("所有工作项目都在这儿了。要在哪个项目干活？"),
                )
                .await;
            }
            RouteDecision::ListSessions => {
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, workspaces, sessions);
                state.session = None;
                state.session_mode = Some(SessionMode::History);
                state.step = GuideStep::SessionPick;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some("这个项目下的会话都在这儿了。"),
                )
                .await;
            }
            RouteDecision::ListModels => {
                if !self.dsh.is_connected() {
                    self.reply_control(
                        msg,
                        chat_key,
                        ch,
                        "执行器还没连接，连上之后才能读取可选模型列表。",
                    )
                    .await;
                    return;
                }
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, workspaces, sessions);
                state.model = ModelChoice::Unknown;
                state.effort = EffortChoice::Unknown;
                state.step = GuideStep::Model;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some("当前可选的执行模型都在这儿了。"),
                )
                .await;
            }
            RouteDecision::ListEfforts => {
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, workspaces, sessions);
                state.effort = EffortChoice::Unknown;
                state.step = GuideStep::Effort;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some("模型强度（思考强度）有这几档，选一档我就记下："),
                )
                .await;
            }
            RouteDecision::SwitchModel { model } => {
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, workspaces, sessions);
                state.model = ModelChoice::Chosen(model);
                state.effort = EffortChoice::Unknown;
                self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
                    .await;
            }
            RouteDecision::SwitchWorkspace { workspace, task } => {
                let mut state = GuideState::default();
                state.workspace = Some(workspace);
                state.task = task;
                self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
                    .await;
            }
            RouteDecision::SwitchSession { session, task } => {
                let mut state = GuideState::default();
                if let Some(cwd) = &session.cwd {
                    state.workspace = workspaces
                        .iter()
                        .find(|w| same_directory(&w.path, cwd))
                        .cloned()
                        .or_else(|| {
                            let name = cwd
                                .rsplit(['/', '\\'])
                                .find(|s| !s.is_empty())
                                .unwrap_or(cwd)
                                .to_string();
                            Some(WorkspaceRef::new(None, name, cwd.clone()))
                        });
                }
                state.session_mode = Some(SessionMode::History);
                state.session = Some(session);
                state.task = task;
                self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
                    .await;
            }
            RouteDecision::NewSession { task } => {
                let mut state = GuideState::default();
                state.session_mode = Some(SessionMode::New);
                state.task = task;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some("好，开新会话。先定项目："),
                )
                .await;
            }
            RouteDecision::Control { ops, task } => {
                self.start_control_guide(ops, task, msg, chat_key, ch, workspaces, sessions)
                    .await;
            }
            RouteDecision::AmbiguousWorkspace { candidates, task } => {
                let mut state = GuideState::default();
                state.task = task;
                state.step = GuideStep::Project;
                state.options = candidates
                    .into_iter()
                    .map(|c| GuideOption::Workspace(c.workspace))
                    .collect();
                // Render with only the ambiguous candidates.
                let options = state.options.clone();
                self.render_guide_with_options(
                    state,
                    options,
                    "有几个同名或相近的项目，你指的是哪个？",
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                )
                .await;
            }
            RouteDecision::AmbiguousSession { candidates, task } => {
                // Resolve a cross-project history by its own cwd, never
                // transplant the selected session into the previous project.
                let candidates = candidates.into_iter().map(|c| PendingRouteCandidate::Session(c.session)).collect();
                self.store_pending_confirmation_with_opts(msg,chat_key,ch,candidates,task,false,
                    "继续哪个历史对话？",None,true).await;
            }
            RouteDecision::ConfirmWorkspace { workspace, task } => {
                let mut state = GuideState::default();
                state.workspace = Some(workspace);
                state.task = task;
                self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
                    .await;
            }
            RouteDecision::ConfirmSession { session, task } => {
                let mut state = GuideState::default();
                if let Some(cwd) = &session.cwd {
                    state.workspace = workspaces
                        .iter()
                        .find(|w| same_directory(&w.path, cwd))
                        .cloned();
                }
                state.session_mode = Some(SessionMode::History);
                state.session = Some(session);
                state.task = task;
                self.start_guide(state, msg, chat_key, ch, workspaces, sessions, None)
                    .await;
            }
            RouteDecision::TargetNotFound { query, task } => {
                let mut state = GuideState::default();
                state.task = task;
                state.step = GuideStep::Project;
                self.start_guide(
                    state,
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                    Some(&format!("没找到叫「{query}」的项目。下面这些里选一个？")),
                )
                .await;
            }
            RouteDecision::OrphanOption => {
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "现在没有待选的列表，这个编号/选项我不发给 DSH。想干活直接说任务；想切换说「开会话」或「有哪些项目/模型」。",
                )
                .await;
            }
            RouteDecision::SelectCandidate { .. } | RouteDecision::CancelPending => {}
        }
    }

    async fn update_receipt(&self, ch: &WeComChannel, evt: &WeComCardEvent, receipt: &SimpleTemplateCardSpec) {
        let recipient = (evt.chat_type == "group").then_some(evt.user_id.as_str());
        if let Err(err) = ch.update_template_card(&evt.frame, receipt, recipient).await {
            self.audit.record("warn", "wecom", &evt.user_id,
                format!("企微卡片更新失败：{err}"), Some(json!({"taskId": receipt.task_id}))).await;
            // An absent ACK isn't a rejection. Don't duplicate successful clicks.
            if !err.is::<crate::wecom::client::MissingAck>() {
                let status = format!("{} · {}", receipt.title, receipt.subtitle.as_deref().unwrap_or_default());
                let _ = ch.proactive_send_markdown(&evt.chat_id, &status).await;
            }
        }
    }

    async fn handle_card_event(self: &Arc<Self>, evt: WeComCardEvent) {
        if evt.channel_id == LOCAL { return; }
        let Some(ch) = self.get_channel(&evt.channel_id).await else {
            tracing::warn!("[gateway] card event for unknown channel {}", evt.channel_id);
            return;
        };
        let chat_key = BotRegistry::make_chat_key(&evt.channel_id, &evt.chat_type, &evt.chat_id);
        // Borrowed from mature WeCom bridges (official aibot SDK,
        // fryghost/deepseek-harness-wecom-plus): the event frame only
        // accepts an in-place card update within 5s, so ack the click
        // on the card itself first, then push results proactively.
        // Every path below replies — a click is never silent.
        let ack_card = |title: &str, subtitle: &str| SimpleTemplateCardSpec {
            title: title.to_string(),
            subtitle: Some(subtitle.to_string()),
            body: None,
            task_id: evt
                .task_id
                .clone()
                .or_else(|| parse_route_card_key(&evt.event_key).map(|(id, _)| id.to_string()))
                .unwrap_or_else(|| "card-ack".to_string()),
            selection: Vec::new(),
            actions: Vec::new(),
            source_desc: Some("主助理".to_string()),
            source_desc_color: Some(0),
            danger: false,
            fields: Vec::new(),
            links: Vec::new(),
            footer: None,
        };
        let synthetic_msg = WeComInboundMessage {
            channel_id: evt.channel_id.clone(),
            channel_name: ch.current_config().name,
            msg_id: evt.msg_id.clone(),
            ai_bot_id: ch.current_config().bot_id,
            chat_type: evt.chat_type.clone(),
            chat_id: evt.chat_id.clone(),
            user_id: evt.user_id.clone(),
            text: String::new(),
            raw_msg_type: "card_event".to_string(),
            quote_text: None,
            quote_msg_id: None,
            attachments: Vec::new(),
            response_url: None,
            timestamp_ms: Utc::now().timestamp_millis(),
            frame: evt.frame.clone(),
        };

        if evt.user_id.is_empty() || !self.is_authorized(&synthetic_msg, &ch.current_config()).await {
            tracing::warn!("[gateway] rejected unauthorized card click");
            return;
        }
        if evt.event_key.starts_with("agent:") {
            let receipt = ack_card("已收到操作", "正在核对最新方案");
            self.update_receipt(&ch,&evt,&receipt).await;
            if let Err(e) = self.agent_click(&evt,&synthetic_msg,&ch).await {
                let _ = ch.proactive_send_markdown(&evt.chat_id,&format!("操作未生效：{e}")).await;
            }
            return;
        }
        if evt.event_key.trim().is_empty() {
            tracing::warn!(
                "[gateway] card event without usable event_key (task_id={:?}); replying instead of dropping",
                evt.task_id
            );
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("没识别出这次点击", "请重新发送指令"), Some(&evt.user_id))
                .await;
            return;
        }

        let scoped_key=if evt.chat_type=="group" {format!("{chat_key}:actor:{}",evt.user_id)}else{chat_key.clone()};
        let (title, (handled, summary)) = if evt.event_key.starts_with("approval:") {
            if evt.task_id.as_deref().is_some_and(|t| evt.event_key.rsplit(':').next() != Some(t)) { return; }
            {
                let key=if self.approvals.list_pending().iter().any(|p|p.chat_key==chat_key&&evt.event_key.rsplit(':').next()==Some(p.id.as_str())){&chat_key}else{&scoped_key};
                ("审批结果", self.approvals.try_handle_card_key(key,&evt.event_key))
            }
        } else if let Some(rest) = evt.event_key.strip_prefix("question:") {
            let Some((id, action)) = rest.split_once(':') else { return };
            if evt.task_id.as_deref().is_some_and(|t|t!=id) { return; }
            let Some(view) = self.questions.list().into_iter().find(|v|(v.chat_key == chat_key||v.chat_key==scoped_key) && v.id == id) else {
                let _ = ch.update_template_card(&evt.frame,&ack_card("已处理","请使用最新卡片"),Some(&evt.user_id)).await;
                return;
            };
            if let Some(page) = action.strip_prefix("page:").and_then(|n|n.parse().ok()) {
                if let Some(card) = view.card(page) {
                    if ch.update_template_card(&evt.frame,&card,Some(&evt.user_id)).await.is_err() {
                        let _ = ch.send_card_with_fallback(&evt.chat_id,&card,None,Some(&cards::page_fallback(&card))).await;
                    }
                }
                return;
            }
            let choice = match action {
                "done" => "done".to_owned(),
                "cancel" => "取消".to_owned(),
                _ => match action.strip_prefix("pick:").and_then(|s|s.parse::<usize>().ok()).and_then(|n|n.checked_add(1)) {
                    Some(n) => n.to_string(),
                    None => {
                        if let Some(mut card) = view.card(0) {
                            card.subtitle = Some("请先选择一项，再提交".into());
                            let _ = ch.update_template_card(&evt.frame, &card, Some(&evt.user_id)).await;
                        }
                        return;
                    }
                }
            };
            match self.questions.answer(&view.chat_key,id,&choice,false) {
                Ok(text) => ("选择结果",(true,Some(text))),
                Err(err) => { let _ = ch.proactive_send_markdown(&evt.chat_id,&err).await; return; }
            }
        } else { ("",(false,None)) };
        if handled {
            let text = summary.unwrap_or_else(|| "已处理".to_string());
            let receipt = ack_card(title, &strip_md_inline(&text));
            self.update_receipt(&ch, &evt, &receipt).await;
            self.record_control_result(&synthetic_msg, &chat_key, &text, true).await;
            return;
        }
        if let Some(id) = evt.event_key.strip_prefix("route:").and_then(|k| k.strip_suffix(":submit")) {
            if evt.task_id.as_deref().is_some_and(|task| task != id) { return; }
            if let Some(mut card) = self.choice_page(&chat_key,id,0) {
                card.subtitle = Some("请先选择一项，再提交".into());
                let _ = ch.update_template_card(&evt.frame, &card, Some(&evt.user_id)).await;
            }
            return;
        }
        let Some((confirm_id, action)) = parse_route_card_key(&evt.event_key) else {
            tracing::warn!("[gateway] unrecognized card event_key: {}", evt.event_key);
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("没识别出这次点击", "请重新发送指令"), Some(&evt.user_id))
                .await;
            return;
        };
        if evt.task_id.as_deref().is_some_and(|id| id != confirm_id) {
            tracing::warn!("[gateway] ignoring mismatched card task id");
            return;
        }
        let mut msg = synthetic_msg;
        // The event frame can only update the clicked card. Subsequent steps
        // and results must be sent proactively with a fresh request id.
        msg.frame.headers.req_id.clear();
        if let CardAction::Page(page) = action {
            let card = self.choice_page(&chat_key, confirm_id, page)
                .unwrap_or_else(|| ack_card("选项已失效", "请使用最新的卡片"));
            if let Err(err) = ch.update_template_card(&evt.frame, &card, Some(&evt.user_id)).await {
                tracing::warn!("[gateway] card pagination failed: {err}");
                if !card.actions.is_empty() {
                    let fallback = cards::page_fallback(&card);
                    let _ = ch.send_card_with_fallback(&evt.chat_id, &card, None, Some(&fallback)).await;
                }
            }
            return;
        }
        if !confirm_id.starts_with("rt-") {
            let selection = match action {
                CardAction::Pick(i) if i < usize::MAX => (i + 1).to_string(),
                CardAction::Back => "上一步".into(),
                CardAction::Cancel => "取消".into(),
                _ => return,
            };
            let Ok((state, label, cancel)) = self.take_guide_choice(confirm_id, &chat_key, &selection) else {
                let _ = ch.update_template_card(&evt.frame, &ack_card("选项已失效", "请使用最新的卡片"), Some(&evt.user_id)).await;
                return;
            };
            let receipt = if cancel { ack_card("已取消", "未开启新对话") }
                else if action == CardAction::Back { ack_card("已返回上一步", "") }
                else { ack_card("已选择", &label) };
            self.update_receipt(&ch, &evt, &receipt).await;
            self.finish_guide_choice(state, label, cancel, &chat_key, &msg, &ch).await;
            return;
        }
        let matched = self.take_route_action(&chat_key, confirm_id, action);
        let Some(pending) = matched else {
            let _ = ch.update_template_card(&evt.frame, &ack_card("确认卡已过期", "请使用最新的卡片"), Some(&evt.user_id)).await;
            return;
        };
        self.notify_state_changed("card-event");
        let index = match action {
            CardAction::Cancel => {
                let receipt = ack_card("已取消", "未执行任何操作");
                self.update_receipt(&ch, &evt, &receipt).await;
                self.record_control_result(&msg, &chat_key, "已取消，未执行任何操作。", true).await;
                return;
            }
            CardAction::Back => {
                let _ = ch.update_template_card(&evt.frame, &ack_card("已返回上一步", ""), Some(&evt.user_id)).await;
                if let Some(PendingRouteCandidate::Guide(mut state)) = pending.candidates.into_iter().next() {
                    state.back();
                    self.finish_guide_choice(state, "上一步".into(), false, &chat_key, &msg, &ch).await;
                }
                return;
            }
            CardAction::Pick(i) => i,
            CardAction::Approve => 0,
            CardAction::Page(_) => unreachable!(),
        };
        let dispatch = pending.actionable && (pending.task.is_some() || matches!(
            pending.candidates.first(), Some(PendingRouteCandidate::Tool(harness::Tool::Skill(..)))
        ));
        let title = if dispatch { "已确认 · 主助理 @DSH 请执行" }
            else if pending.actionable { "已确认" } else { "已选择" };
        let detail = pending.task.as_deref().map(summarize_task).unwrap_or_default();
        self.update_receipt(&ch, &evt, &ack_card(title, &detail)).await;
        msg.text = pending.original_text.clone();
        if !dispatch { self.record_control_result(&msg, &chat_key, title, true).await; }
        let (workspaces, sessions, _models) = self.route_candidates(&chat_key).await;
        self.execute_pending_candidate(
            &pending, index, &msg, &chat_key, &ch, &workspaces, &sessions,
        ).await;
        self.notify_state_changed("card-event");
    }

    async fn handle_escape_command(
        &self,
        cmd: EscapeCommand,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.execution_profile();

        match cmd {
            EscapeCommand::Stop => {
                if let Some(sid) = binding.as_ref().and_then(|b| b.session_id.as_deref()) {
                    self.dispatcher.abort_stream(sid);
                    let _ = self.dsh.session_cancel(sid).await;
                    self.audit
                        .record("info", "escape", &msg.user_id, format!("执行 /stop 中止会话 {sid}"), None)
                        .await;
                    self.reply_control(
                        msg,
                        chat_key,
                        ch,
                        "🛑 **已中止当前任务**\n原因：收到 `/stop` 指令\n👉 直接发新消息即可开始下一轮。",
                    )
                    .await;
                } else {
                    self.reply_control(
                        msg,
                        chat_key,
                        ch,
                        "ℹ️ **当前没有正在执行的任务**\n👉 直接发消息就能开始新一轮。",
                    )
                    .await;
                }
            }
            EscapeCommand::Reset => {
                if let Some(sid) = binding.as_ref().and_then(|b| b.session_id.as_deref()) {
                    self.dispatcher.abort_stream(sid);
                }
                let _ = self.bots.lock().unwrap().clear_binding_session(chat_key);
                self.audit
                    .record("info", "escape", &msg.user_id, format!("执行 /reset 重置会话 ({})", bot.name), None)
                    .await;
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    "已清空当前会话上下文。告诉我接下来想完成什么。",
                )
                .await;
            }
            EscapeCommand::Status => {
                let st = ch.status();
                let dsh_st = self.dsh_status().await;
                let model = binding
                    .as_ref()
                    .and_then(|b| b.override_model.as_ref())
                    .or(bot.default_model.as_ref())
                    .map(|m| format!("{}/{}", m.provider, m.model))
                    .unwrap_or_else(|| "跟随 DSH 默认".into());
                let cwd = resolve_effective_cwd(binding.as_ref(), &bot);
                let sid = binding
                    .as_ref()
                    .and_then(|b| b.session_id.as_deref())
                    .unwrap_or("尚未创建");
                let text = format!(
                    "### 📊 DSH Bot 状态快照\n\n- DSH 引擎：{}\n- 企微通道：{}（{}）\n- 执行配置：**{}**（`{}` / {}）\n- 绑定会话：`{sid}`\n- 工作目录：`{cwd}`\n- 模型：`{model}`\n- 权限预设：`{}`\n- 待处理：审批 {} 条 · 提问 {} 条\n\n> 💡 平时无需输入任何斜杠命令，直接用自然语言告诉我需求即可。",
                    if dsh_st.state == DshConnectionState::Connected { "🟢 已连接" } else { "🔴 未连接" },
                    st.name,
                    if st.state == crate::wecom::ChannelConnectionState::Connected { "🟢 已连接" } else { "🔴 未连接" },
                    bot.name,
                    bot.id,
                    bot.role,
                    bot.permission_preset.as_str(),
                    self.approvals.list_pending().iter().filter(|p| p.chat_key == chat_key).count(),
                    self.questions.list().iter().filter(|q| q.chat_key == chat_key).count(),
                );
                self.reply_control(msg, chat_key, ch, &text).await;
            }
        }
    }

    async fn dispatch_confirmed_task(&self, outgoing: String, msg: &WeComInboundMessage) {
        let Some(ch) = self.get_channel(&msg.channel_id).await else {
            return;
        };
        let chat_key = BotRegistry::make_chat_key(&msg.channel_id, &msg.chat_type, &msg.chat_id);
        if !self.dsh.is_connected() {
            self.reply_control_result(
                &msg,
                &chat_key,
                &ch,
                "任务没有发出去：DSH 引擎未连接。请在桌面端「DSH 连接器」页启动托管 dsh web 或粘贴外部链接接入。",
                false,
            )
            .await;
            return;
        }

        let existing_binding = self.bots.lock().unwrap().get_binding(&chat_key);
        let bot = self.execution_profile();
        if bot.connector_id.as_deref() != Some("dsh") {
            self.reply_control_result(&msg,&chat_key,&ch,"当前助手未绑定 DSH，任务没有发送。",false).await;
            return;
        }
        let Some(binding) = existing_binding.filter(|b| b.bot_id == bot.id && b.session_id.as_deref().is_some_and(|id| !id.trim().is_empty())) else {
            self.reply_control_result(msg, &chat_key, &ch, "对话已变化，请重新确认任务。", false).await;
            return;
        };
        if !binding.session_id.as_deref().is_some_and(|sid| self.session_available(&chat_key, sid)) {
            self.reply_control_result(msg, &chat_key, &ch, "此会话属于其他对话，请新建会话。", false).await;
            return;
        }

        let session_id = match self.ensure_session_for_binding(&binding, &bot).await {
            Ok(id) => id,
            Err(err) => {
                self.reply_control_result(
                    &msg,
                    &chat_key,
                    &ch,
                    &format!("任务没有发出去：创建 DSH 会话失败：{err}"),
                    false,
                )
                .await;
                return;
            }
        };

        if let Err(err) = self.dsh.ensure_follow_session(&session_id).await {
            tracing::warn!("[gateway] ensure_follow_session failed for {session_id}: {err}");
        }
        let mention = if msg.chat_type == "group" { format!("@{}", msg.user_id) } else { "@用户".into() };
        self.dispatcher.register_turn_target(
            &session_id,
            &ch,
            &msg.chat_id,
            crate::wecom::ReplyFrameRef { headers: crate::wecom::FrameHeaders { req_id: String::new() } },
            format!("【DSH】 {mention} @主助理"),
        );
        *self.last_active_session.lock().unwrap() = Some(session_id.clone());

        // The clicked card already carries the handoff on WeCom.
        let summary = summarize_task(outgoing.split("\n[企微附件本地路径：").next().unwrap_or(&outgoing));
        let handoff = format!("@DSH 请执行「{summary}」");
        if msg.raw_msg_type == "card_event" {
            self.record_control_result(msg, &chat_key, &handoff, true).await;
        } else {
            self.reply_control(msg, &chat_key, &ch, &handoff).await;
        }
        match self.dsh.session_prompt(&session_id, &outgoing, None).await {
            Ok(_) => {
                let text = outgoing.split("\n[企微附件本地路径：").next().unwrap_or(&outgoing);
                self.audit.record("info", "session-task", &msg.user_id, text,
                    Some(json!({"chatKey": chat_key, "sessionId": session_id, "messageId": msg.msg_id,
                        "workspacePath": binding.workspace_path.as_ref().or(binding.override_cwd.as_ref())}))).await;
                self.notify_state_changed("dispatch");
            }
            Err(err) => {
                self.dispatcher.abort_stream(&session_id);
                self.reply_control_result(
                    &msg,
                    &chat_key,
                    &ch,
                    &format!("任务投递失败，没能送进 DSH：{err}"),
                    false,
                )
                .await;
            }
        }
    }

    // ---- DSH `$events` & `session/follow` pump ----


    /// Conversation compression. Threshold: >=60 timeline entries or
    /// >=30k chars for this bot, and >=40 entries since the last
    /// summary. The extractive summary (<=3000 chars, with source
    /// session/time) is saved into the bot's own memory under topic
    /// `conversation-summary` for bridge-side reference only; nothing
    /// is injected into DSH sessions.
    async fn maybe_compress_timeline(&self, bot_id: &str, session_id: &str) {
        if bot_id.is_empty() {
            return;
        }
        let entries: Vec<AuditEntry> = self
            .audit
            .list_recent(500, None)
            .into_iter()
            .filter(|e| {
                e.category.starts_with("timeline-")
                    && e.detail
                        .as_ref()
                        .and_then(|d| d["botId"].as_str())
                        .map(|b| b == bot_id)
                        .unwrap_or(false)
            })
            .collect();
        let total_chars: usize = entries.iter().map(|e| e.summary.chars().count()).sum();
        if entries.len() < 60 && total_chars < 30_000 {
            return;
        }
        let last_covered = self
            .audit
            .list_recent(500, Some("timeline-summary"))
            .into_iter()
            .filter(|e| {
                e.detail
                    .as_ref()
                    .and_then(|d| d["botId"].as_str())
                    .map(|b| b == bot_id)
                    .unwrap_or(false)
            })
            .filter_map(|e| e.detail.as_ref().and_then(|d| d["covered"].as_u64()))
            .max()
            .unwrap_or(0) as usize;
        if entries.len().saturating_sub(last_covered) < 40 && last_covered > 0 {
            return;
        }
        let mut chronological = entries.clone();
        chronological.reverse();
        let summary = build_timeline_summary(&chronological, 3000);
        let now = Utc::now().to_rfc3339();
        let content = format!(
            "# 对话压缩摘要\n\n> 自动压缩生成，来源会话 `{session_id}`，生成时间 {now}，覆盖最近 {} 条时间线消息。原文不注入新会话；需要细节时用 memory_search 索引检索。\n\n{summary}",
            entries.len()
        );
        let addr = MemoryAddress {
            scope: MemoryScope::Bot,
            bot_id: Some(bot_id.to_string()),
            chat_key: None,
            topic: Some("conversation-summary".to_string()),
        };
        let actor = BotActor::Bot { bot_id: bot_id.to_string(), is_main: false };
        let saved = {
            let mut mem = self.memory.lock().unwrap();
            mem.save(
                &addr,
                &content,
                &actor,
                Some("对话压缩摘要：决策/改动文件/测试/待办/约束".to_string()),
                Some(vec!["conversation-summary".to_string(), "auto-compressed".to_string()]),
                false,
                None,
            )
        };
        if saved.is_ok() {
            self.audit
                .record(
                    "info",
                    "timeline-summary",
                    "bridge",
                    format!("对话已压缩为摘要并存入 Bot 记忆（覆盖 {} 条）", entries.len()),
                    Some(json!({ "botId": bot_id, "sessionId": session_id, "covered": entries.len() })),
                )
                .await;
        }
    }

    fn spawn_dsh_event_loop(self: &Arc<Self>) {
        let mut rx = self.dsh.subscribe();
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let evt = match rx.recv().await {
                    Ok(e) => e,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                match evt {
                    DshInboundEvent::Ready { host_home, .. } => {
                        me.set_dsh_state(
                            DshConnectionState::Connected,
                            None,
                            &format!("已连接（{host_home}）"),
                        );
                    }
                    DshInboundEvent::Disconnected { reason } => {
                        me.agent_disconnected(None);
                        me.main_disconnected(None);
                        let mode = me.config.read().await.dsh.mode;
                        let detail = if mode == DshConnectionMode::DesktopBridge {
                            format!("DSH Desktop 桥接已断开，等待插件重连：{reason}")
                        } else {
                            format!("连接断开，自动重连中：{reason}")
                        };
                        me.set_dsh_state(
                            DshConnectionState::Disconnected,
                            Some(reason.clone()),
                            &detail,
                        );
                    }
                    DshInboundEvent::StreamItem { stream_id, value } => {
                        let Some(session_id) = me.dsh.lookup_session_for_stream(&stream_id) else {
                            continue;
                        };
                        if me.main_event(&session_id,&stream_id,&value).await { continue; }
                        if me.agent_event(&session_id,&stream_id,&value) { continue; }
                        let channels_snapshot = me.channels.read().await.clone();
                        if let Some((sid, body, message_ids)) = me
                            .dispatcher
                            .handle_follow_item(&session_id, &value, true, |cid| {
                                channels_snapshot.get(cid).cloned()
                            })
                            .await
                        {
                            if !body.trim().is_empty() {
                                let bot_id = me
                                    .get_session_meta(Some(&sid))
                                    .map(|m| surface_id(m.chat_key.as_deref().unwrap_or_default()))
                                    .unwrap_or_default();
                                me.audit
                                    .record(
                                        "info",
                                        "timeline-dsh",
                                        "dsh",
                                        body.chars().take(4000).collect::<String>(),
                                        Some(json!({ "botId": bot_id, "sessionId": sid, "messageIds": message_ids,
                                            "workspacePath": me.get_session_meta(Some(&sid)).and_then(|m| m.workspace_path),
                                            "chatKey": me.get_session_meta(Some(&sid)).and_then(|m| m.chat_key) })),
                                    )
                                    .await;
                                {
                                    let meta = me.get_session_meta(Some(&sid));
                                    let ck = meta
                                        .as_ref()
                                        .and_then(|m| m.chat_key.clone())
                                        .unwrap_or_default();
                                    if !ck.is_empty() {
                                        let source = me.dsh_source_for_session(&ck, &sid);
                                        me.record_sent(&ck, &body, source);
                                    }
                                }
                                if !me.agent.native_mode() {
                                    me.maybe_compress_timeline(&bot_id, &sid).await;
                                }
                            }
                            me.notify_state_changed("timeline-dsh");
                            // Check if this turn belonged to a scheduled reminder push
                            let pending = me.schedules.lock().await.pop_pending_for_push(&sid);
                            if let Some(b) = pending {
                                if b.push_mode != crate::schedule::SchedulePushMode::Silent {
                                    if let Some(ch) = channels_snapshot.get(&b.channel_id) {
                                        let payload = format_schedule_push_markdown(&b, &body);
                                        match ch.proactive_send_markdown(&b.chat_id, &payload).await {
                                            Ok(_) => {
                                                me.schedules.lock().await.record_push_outcome(&b.schedule_id, true, None);
                                            }
                                            Err(e) => {
                                                me.schedules.lock().await.record_push_outcome(
                                                    &b.schedule_id,
                                                    false,
                                                    Some(e.to_string()),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // Also detect reminder entering session inbox
                        if value["event"]["type"].as_str() == Some("user/message") {
                            let src = &value["event"]["source"];
                            if src["kind"].as_str() == Some("schedule") {
                                if let Some(sched_id) = src["scheduleId"].as_str() {
                                    me.schedules.lock().await.mark_delivery_pending(&session_id, sched_id);
                                }
                            }
                        }
                    }
                    DshInboundEvent::StreamEnded { stream_id, .. } => {
                        me.agent_disconnected(Some(&stream_id));
                        me.main_disconnected(Some(&stream_id));
                        me.dsh.forget_follow_stream(&stream_id);
                    }
                    DshInboundEvent::Waterfall {
                        event,
                        event_id,
                        agent_id: _,
                        request,
                    } => {
                        let me2 = me.clone();
                        tokio::spawn(async move {
                            me2.handle_dsh_waterfall(event, event_id, request).await;
                        });
                    }
                    DshInboundEvent::CancelWaterfall { event_id } => {
                        if let Some(aid) = me.pending_approval_events.lock().unwrap().remove(&event_id) {
                            me.approvals.cancel_by_id(&aid);
                        }
                        if let Some(cid) = me.pending_question_events.lock().unwrap().remove(&event_id) {
                            me.questions.cancel_by_call_id(&cid);
                        }
                    }
                    DshInboundEvent::Emit { .. } => {}
                }
            }
        });
    }

    async fn handle_dsh_waterfall(&self, event: String, event_id: String, request: Value) {
        let session_id = request["sessionId"]
            .as_str()
            .or_else(|| request["agent"]["session"]["id"].as_str())
            .or_else(|| request["wait"]["sessionId"].as_str());
        let meta = self.get_session_meta(session_id);
        let (Some(chat_key), Some(channel_id), Some(chat_id)) = (
            meta.as_ref().and_then(|m| m.chat_key.clone()),
            meta.as_ref().and_then(|m| m.channel_id.clone()),
            meta.as_ref().and_then(|m| m.chat_id.clone()),
        ) else {
            let _ = self
                .dsh
                .reply_remote_event(&event_id, RemoteEventOutcome::Next)
                .await;
            return;
        };

        let task = self.agent_owner(session_id);
        let chat_key=match task.as_ref().filter(|t| t.chat_type=="group"){
            Some(t)=>format!("{chat_key}:actor:{}",t.owner),
            None=>chat_key,
        };
        if event == "approval/request" {
            let tool_name = request["toolName"]
                .as_str()
                .or_else(|| request["tool"].as_str())
                .unwrap_or("")
                .to_string();
            let reason = request["reason"]
                .as_str()
                .unwrap_or("Agent 请求执行需要审批的操作")
                .to_string();
            let appr_id = self.approvals.next_id();
            self.pending_approval_events
                .lock()
                .unwrap()
                .insert(event_id.clone(), appr_id.clone());
            self.notify_state_changed("waterfall");
            let (appr_id, decision) = self
                .approvals
                .request(ApprovalRequest {
                    id: Some(appr_id),
                    chat_key,
                    channel_id: channel_id.clone(),
                    chat_id: chat_id.clone(),
                    title: format!(
                        "工具审批：{}",
                        if tool_name.is_empty() { "敏感操作" } else { &tool_name }
                    ),
                    reason: task.as_ref().map(|t|format!("{} · {}\n{}",t.plan.goal,t.plan.workspace,reason)).unwrap_or(reason),
                    tool_name: if tool_name.is_empty() { None } else { Some(tool_name.clone()) },
                    danger: None,
                    fields: vec![
                        crate::wecom::TemplateCardField {
                            key: "会话".into(),
                            value: session_id.unwrap_or("—").into(),
                        },
                        crate::wecom::TemplateCardField {
                            key: "通道".into(),
                            value: channel_id,
                        },
                    ],
                })
                .await;
            self.pending_approval_events.lock().unwrap().remove(&event_id);
            self.notify_state_changed("waterfall");
            let _ = appr_id;
            let outcome = match decision {
                ApprovalDecision::AllowedOnce => RemoteEventOutcome::Result {
                    value: Some(json!("allowed-once")),
                },
                ApprovalDecision::Rejected => RemoteEventOutcome::Result {
                    value: Some(json!("rejected")),
                },
                ApprovalDecision::Cancelled => RemoteEventOutcome::Result {
                    value: Some(json!("cancelled")),
                },
                ApprovalDecision::Timeout if task.is_some()=>RemoteEventOutcome::Result{value:Some(json!("rejected"))},
                ApprovalDecision::Timeout => RemoteEventOutcome::Next,
            };
            let _ = self.dsh.reply_remote_event(&event_id, outcome).await;
            return;
        }

        if event == "user-questions/request" {
            let call_id = request["wait"]["callId"].as_str().map(str::to_string);
            let items: Vec<QuestionPromptItem> = request["questions"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .enumerate()
                        .map(|(i, q)| QuestionPromptItem {
                            id: q["id"]
                                .as_str()
                                .or_else(|| q["header"].as_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("q{}", i + 1)),
                            question: q["question"]
                                .as_str()
                                .or_else(|| q["prompt"].as_str())
                                .unwrap_or("")
                                .to_string(),
                            header: q["header"].as_str().map(str::to_string),
                            options: q["options"]
                                .as_array()
                                .map(|opts| {
                                    opts.iter()
                                        .map(|o| QuestionOption {
                                            label: o["label"]
                                                .as_str()
                                                .or_else(|| o["value"].as_str())
                                                .or_else(|| o.as_str())
                                                .unwrap_or("")
                                                .to_string(),
                                            description: o["description"].as_str().map(str::to_string),
                                        })
                                        .collect()
                                })
                                .unwrap_or_default(),
                            multi_select: q["multiSelect"].as_bool().unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();

            if items.is_empty() {
                let _ = self
                    .dsh
                    .reply_remote_event(&event_id, RemoteEventOutcome::Next)
                    .await;
                return;
            }
            if let Some(cid) = &call_id {
                self.pending_question_events
                    .lock()
                    .unwrap()
                    .insert(event_id.clone(), cid.clone());
            }
            self.notify_state_changed("waterfall");
            let res = self
                .questions
                .ask(chat_key, channel_id, chat_id, items.clone(), call_id)
                .await;
            self.pending_question_events.lock().unwrap().remove(&event_id);
            self.notify_state_changed("waterfall");

            let outcome = match res {
                QuestionOutcome::Answered(map) => {
                    let answers: Vec<Value> = items
                        .iter()
                        .map(|it| {
                            let selected = map.get(&it.id).cloned().unwrap_or_default();
                            json!({ "id": it.id, "selected": selected })
                        })
                        .collect();
                    RemoteEventOutcome::Result {
                        value: Some(json!({ "answers": answers })),
                    }
                }
                QuestionOutcome::Cancelled | QuestionOutcome::Timeout => RemoteEventOutcome::Next,
            };
            let _ = self.dsh.reply_remote_event(&event_id, outcome).await;
            return;
        }

        let _ = self
            .dsh
            .reply_remote_event(&event_id, RemoteEventOutcome::Next)
            .await;
    }
}

struct GatewayWeComCallbacks {
    gw: Arc<GatewayService>,
}

#[async_trait]
impl WeComCallbacks for GatewayWeComCallbacks {
    async fn on_message(&self, msg: WeComInboundMessage) {
        self.gw.handle_inbound_message(msg).await;
    }

    async fn on_card_event(&self, evt: WeComCardEvent) {
        self.gw.handle_card_event(evt).await;
    }

    async fn on_enter_chat(&self, evt: WeComEnterChatEvent) {
        let Some(ch) = self.gw.get_channel(&evt.channel_id).await else {
            return;
        };
        let cfg = ch.current_config();
        if !cfg.enabled || !cfg.allows_user(&self.gw.config.read().await.policy, &evt.user_id) { return; }
        let welcome = "你好，我是主助理。告诉我想完成的事，我会先和你确认项目和任务，再交给 DSH。发送「菜单」可以选择操作。";
        let _ = ch.reply_welcome(&evt.frame, welcome).await;
    }

    fn on_status_change(&self, _status: ChannelStatusSnapshot) {
        self.gw.notify_state_changed("channels");
    }
}

/// Read workspaces registered in `$DSH_HOME/storages/workspace.json` (ordered by `global.workspaceIds`).
pub fn load_local_dsh_workspaces(dsh_home: &Path) -> Vec<crate::dsh::DshWorkspaceInfo> {
    let path = dsh_home.join("storages").join("workspace.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(table) = val["tables"]["workspaces"].as_object() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_entry = |id: &str, entry: &Value| {
        if !seen.insert(id.to_string()) {
            return;
        }
        let Some(ws_path) = entry["path"].as_str().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let name = entry["title"]
            .as_str()
            .or_else(|| entry["name"].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                // Workspace paths may come from Windows (E:\\projects\\temp)
                // even when this runs elsewhere; split on both separators
                // instead of Path::file_name, which is platform-specific.
                ws_path
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(ws_path)
                    .to_string()
            });
        out.push(crate::dsh::DshWorkspaceInfo {
            id: id.to_string(),
            name,
            path: ws_path.to_string(),
        });
    };

    if let Some(order) = val["global"]["workspaceIds"].as_array() {
        for id_val in order {
            if let Some(id) = id_val.as_str() {
                if let Some(entry) = table.get(id) {
                    push_entry(id, entry);
                }
            }
        }
    }
    for (id, entry) in table {
        push_entry(id, entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_semantic_routing_reaches_translator_and_replies() {
        use axum::{routing::post, Json, Router};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (requests, mut received) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| async move {
                let user = body["messages"][1]["content"].as_str().unwrap();
                let input: Value = serde_json::from_str(user).unwrap();
                requests.send(input).unwrap();
                // A fixed read-only intent makes the reply independent of a live DSH executor.
                Json(json!({"choices": [{"message": {"content": r#"{"intent":"query_current"}"#}}]}))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().to_path_buf())).unwrap();
        let channel: WeComChannelConfig = serde_json::from_value(json!({
            "id": "local", "name": "local", "enabled": false
        }))
        .unwrap();
        gw.sync_channels(std::slice::from_ref(&channel))
            .await
            .unwrap();
        {
            let mut cfg = gw.config.write().await;
            cfg.channels = vec![channel];
            cfg.translator = TranslatorConfig {
                enabled: true,
                base_url: format!("http://{addr}/v1"),
                model: "mock".into(),
                ..Default::default()
            };
        }
        let binding = serde_json::from_value(json!({
            "chatKey": MAIN_CHAT, "channelId": LOCAL,
            "chatType": "single", "chatId": "desktop:__assistant__", "botId": "main",
            "sessionId": "session-test", "workspacePath": "/work/demo", "updatedAt": ""
        }))
        .unwrap();
        gw.bots.lock().unwrap().upsert_binding(binding).unwrap();

        for text in ["现在模型排行榜前十是谁", "当前有哪些目录", "你在那个目录下工作"] {
            // A synchronous mutex deadlock also blocks the send's own Tokio timer.
            // Run it off the test runtime thread so the watchdog stays responsive.
            let sender = gw.clone();
            let runtime = tokio::runtime::Handle::current();
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(runtime.block_on(sender.send_desktop_message(ASSISTANT, &format!("/legacy {text}"))));
            });
            tokio::time::timeout(Duration::from_secs(5), rx)
                .await
                .unwrap_or_else(|_| panic!("desktop routing stalled for {text}"))
                .unwrap()
                .unwrap();
            let input = received.try_recv().expect("translator was not called");
            assert_eq!(input["originalText"], text);
            assert!(input["current"].as_str().unwrap().contains("session-test"));
            let latest = gw.audit.list_recent(1, None);
            assert_eq!(latest[0].category, "timeline-control");
            assert!(latest[0].summary.contains("/work/demo"));
        }
        server.abort();
    }

    #[test]
    fn loads_local_dsh_workspaces_in_global_order() {
        let dir = tempfile::tempdir().unwrap();
        let storage_dir = dir.path().join("storages");
        std::fs::create_dir_all(&storage_dir).unwrap();
        let fixture = json!({
            "unit": { "name": "workspace", "version": 2 },
            "global": {
                "workspaceIds": ["ws-b", "ws-a"]
            },
            "tables": {
                "workspaces": {
                    "ws-a": { "path": "E:\\projects\\alpha", "title": "alpha" },
                    "ws-b": { "path": "E:\\dsh-bot", "title": "dsh-bot" },
                    "ws-c": { "path": "E:\\projects\\temp" }
                }
            }
        });
        std::fs::write(
            storage_dir.join("workspace.json"),
            serde_json::to_string_pretty(&fixture).unwrap(),
        )
        .unwrap();

        let loaded = load_local_dsh_workspaces(dir.path());
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].id, "ws-b");
        assert_eq!(loaded[0].name, "dsh-bot");
        assert_eq!(loaded[1].id, "ws-a");
        assert_eq!(loaded[1].name, "alpha");
        assert_eq!(loaded[2].id, "ws-c");
        assert_eq!(loaded[2].name, "temp");
    }

    #[test]
    fn summarize_task_normalizes_whitespace_and_truncates_unicode() {
        assert_eq!(summarize_task("  修一下\n  水平仪   bug\t"), "修一下 水平仪 bug");
        let long: String = "测".repeat(130);
        let summary = summarize_task(&long);
        assert_eq!(summary.chars().count(), 121);
        assert!(summary.ends_with('…'));
    }

    #[test]
    fn route_card_key_and_spec_round_trip() {
        assert_eq!(parse_route_card_key("route:rt-abc:approve"), Some(("rt-abc", CardAction::Approve)));
        assert_eq!(parse_route_card_key("route:rt-abc:cancel"), Some(("rt-abc", CardAction::Cancel)));
        assert_eq!(parse_route_card_key("route:rt-abc:other"), None);
        assert_eq!(parse_route_card_key("approval:123:approve"), None);

        let heading = format_confirm_heading(
            "切换执行模型",
            "`session/selectModel` → `GPT-4o`（`openai/gpt-4o`）",
        );
        let card = build_route_confirm_card("rt-abc", &heading, false);
        assert_eq!(card.title, "确认执行操作");
        assert_eq!(card.subtitle.as_deref(), Some("切换执行模型"));
        assert_eq!(card.actions.len(), 2);
        assert_eq!(card.actions[0].key, "route:rt-abc:approve");
        assert_eq!(card.actions[1].key, "route:rt-abc:cancel");
    }
    #[test]
    fn running_sessions_render_states() {
        let rows = vec![
            RunningSessionView { session_id: "s1".into(), title: "修水平仪".into(), cwd: Some("/work/camera".into()), state: "running".into(), updated_at: None },
            RunningSessionView { session_id: "s2".into(), title: "（已投递，等待 DSH 回复）".into(), cwd: None, state: "awaiting".into(), updated_at: None },
        ];
        let text = render_running_sessions(&rows, true);
        assert!(text.contains("共 2 个"));
        assert!(text.contains("[执行中] 修水平仪"));
        assert!(text.contains("[已投递待回复]"));
        assert!(render_running_sessions(&[], true).contains("没有正在执行"));
        assert!(render_running_sessions(&[], false).contains("执行器还没连接"));
    }
}
