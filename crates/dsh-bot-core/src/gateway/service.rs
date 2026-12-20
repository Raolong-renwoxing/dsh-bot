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
    parse_guide_reply, EffortChoice, GuideOption, GuideReply, GuideState, GuideStep, ModelChoice,
    SessionMode, EFFORT_LEVELS,
};
use crate::gateway::merge::{ChatMessageMerger, MergedSubmission};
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
use crate::gateway::translator::{PendingCandidateRef, TranslatorClient, TranslatorTestResult};
use crate::gateway::workspace_guard::{
    resolve_effective_cwd, same_directory, WorkspaceCandidate,
};
use crate::memory::{MemoryAddress, MemoryScope, MemoryStore};
use crate::schedule::bridge::format_schedule_push_markdown;
use crate::schedule::ScheduleBridge;
use crate::wecom::{
    format_error_block, ChannelStatusSnapshot, SimpleTemplateCardSpec, TemplateCardAction,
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
    pub pending_questions_count: usize,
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
    Workspace(WorkspaceRef),
    Session(SessionRef),
    Model(ModelRef),
    /// Create a fresh session in the current project on confirmation.
    NewSession,
    /// Deliver an approved task directly to the currently bound session.
    SendTask,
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
    /// Kept for audit/debug context; delivery uses `task` only.
    #[allow(dead_code)]
    original_text: String,
    /// True when the user is confirming a workspace outside the
    /// registered/allowed roots; the guard is not re-applied.
    guard_override: bool,
    expires_at: std::time::Instant,
    /// Confirmation heading shown identically on WeCom card and
    /// desktop approval card (same pending state, either end wins).
    heading: String,
    bot_id: String,
    /// Single-action confirmations get approve/cancel buttons;
    /// numbered lists are answered by typing the number.
    actionable: bool,
}

/// Desktop view of a pending route confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRouteView {
    pub confirm_id: String,
    pub bot_id: String,
    pub heading: String,
    pub guard_override: bool,
}

fn parse_route_card_key(event_key: &str) -> Option<(&str, bool)> {
    let rest = event_key.strip_prefix("route:")?;
    let (confirm_id, action) = rest.rsplit_once(':')?;
    if confirm_id.is_empty() {
        return None;
    }
    match action {
        "approve" => Some((confirm_id, true)),
        "cancel" => Some((confirm_id, false)),
        _ => None,
    }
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
    let fields = vec![
        TemplateCardField {
            key: "来源".to_string(),
            value: "bot 控制层".to_string(),
        },
        TemplateCardField {
            key: "意图".to_string(),
            value: intent.clone(),
        },
    ];
    SimpleTemplateCardSpec {
        title: if guard_override {
            "确认高风险操作".to_string()
        } else {
            "确认执行操作".to_string()
        },
        subtitle: Some(intent),
        body: Some(command),
        task_id: confirm_id.to_string(),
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
        source_desc: Some("DSH 控制层".to_string()),
        source_desc_color: Some(if guard_override { 2 } else { 0 }),
        danger: guard_override,
        fields,
        links: Vec::new(),
        footer: Some("10分钟内有效".to_string()),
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

/// Render `session/search` results defensively: DSH shapes vary across
/// versions, so pull title/id/snippet from whichever fields exist.
fn format_session_search_results(query: &str, val: &Value) -> String {
    let items = val["results"]
        .as_array()
        .or_else(|| val["sessions"].as_array())
        .or_else(|| val["items"].as_array())
        .or_else(|| val.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return format!("没有搜到和「{query}」相关的历史会话。");
    }
    let mut out = format!("搜到 {} 条和「{query}」相关的会话：\n", items.len().min(15));
    for (i, item) in items.iter().take(15).enumerate() {
        let title = item["title"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("未命名会话");
        let id = item["sessionId"].as_str().or_else(|| item["id"].as_str()).unwrap_or("");
        let snippet = item["snippet"]
            .as_str()
            .or_else(|| item["preview"].as_str())
            .or_else(|| item["summary"].as_str())
            .unwrap_or("");
        out.push_str(&format!("{}. **{}**", i + 1, title.trim()));
        if !id.is_empty() {
            out.push_str(&format!("（`{id}`）"));
        }
        if !snippet.trim().is_empty() {
            out.push_str(&format!("\n   {}", summarize_task(snippet.trim())));
        }
        out.push('\n');
    }
    out.push_str("想接管哪条，说「接管会话 标题」就行。");
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GatewayEvent {
    StateChanged { reason: String },
    DshLog { line: String },
}

#[derive(Debug, Clone)]
pub struct SessionRuntimeMeta {
    pub chat_key: Option<String>,
    pub channel_id: Option<String>,
    pub chat_id: Option<String>,
    pub chat_type: Option<String>,
    pub bot_id: String,
    pub hop_count: u32,
}

pub struct GatewayService {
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

    channels: RwLock<HashMap<String, Arc<WeComChannel>>>,
    session_meta: Mutex<HashMap<String, SessionRuntimeMeta>>,
    last_active_session: Mutex<Option<String>>,
    pending_approval_events: Mutex<HashMap<String, String>>, // dsh event_id -> approval_id
    pending_question_events: Mutex<HashMap<String, String>>, // dsh event_id -> call_id
    pending_route_confirmations: Mutex<HashMap<String, PendingRouteConfirmation>>,
    pending_guides: Mutex<HashMap<String, GuideState>>,
    sent_messages: Mutex<SentRegistry>,
    dsh_state: Mutex<(DshConnectionState, Option<String>, String)>,
    mcp_runtime: Mutex<(bool, u16, bool)>, // (running, bound_port, registered_in_dsh)
    lock: Mutex<Option<InstanceLock>>,
    events_tx: broadcast::Sender<GatewayEvent>,
    merger: Mutex<Option<Arc<ChatMessageMerger<WeComInboundMessage>>>>,
}

impl GatewayService {
    pub fn new(custom_data_dir: Option<PathBuf>) -> Result<Arc<Self>> {
        let dsh_home = resolve_dsh_home();
        let data_dir = custom_data_dir.unwrap_or_else(resolve_data_dir);
        let attachments_dir = data_dir.join("attachments");
        let config_path = data_dir.join("app-config.json");

        std::fs::create_dir_all(&data_dir)?;
        let cfg = AppConfig::load(&config_path).unwrap_or_default();
        // Ensure MCP token exists
        let mut cfg = cfg;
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
                        tokio::spawn(async move {
                            if let Some(ch) = s.get_channel(&ch_id).await {
                                let _ = ch.send_template_card(&chat_id, &card, None).await;
                            }
                        });
                    }
                },
                move |ch_id, chat_id, md| {
                    if let Some(s) = w_qmd.upgrade() {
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
                channels: RwLock::new(HashMap::new()),
                session_meta: Mutex::new(HashMap::new()),
                last_active_session: Mutex::new(None),
                pending_approval_events: Mutex::new(HashMap::new()),
                pending_question_events: Mutex::new(HashMap::new()),
                pending_route_confirmations: Mutex::new(HashMap::new()),
                pending_guides: Mutex::new(HashMap::new()),
                sent_messages: Mutex::new(SentRegistry::new(200)),
                dsh_state: Mutex::new((DshConnectionState::Disconnected, None, "未连接".into())),
                mcp_runtime: Mutex::new((false, init_port, false)),
                lock: Mutex::new(None),
                events_tx,
                merger: Mutex::new(None),
            }
        });

        // Wire message merger
        let svc_merge = svc.clone();
        let svc_to = svc.clone();
        let merger = Arc::new(ChatMessageMerger::new(
            move || {
                let secs = svc_to
                    .config
                    .try_read()
                    .map(|c| c.policy.merge_timeout_secs)
                    .unwrap_or(2.5);
                Duration::from_millis((secs.max(0.0) * 1000.0) as u64)
            },
            move |sub: MergedSubmission<WeComInboundMessage>| {
                let s = svc_merge.clone();
                tokio::spawn(async move {
                    s.dispatch_merged_message(sub.text, sub.last_meta, sub.items)
                        .await;
                });
            },
        ));
        *svc.merger.lock().unwrap() = Some(merger);

        // Output polish: final text only, current config read per turn so
        // saving a key in the UI takes effect without a restart. Any
        // failure returns the harness text unchanged (see translator.rs).
        let weak_polish = Arc::downgrade(&svc);
        svc.dispatcher.set_output_polisher(Arc::new(move |text: String| {
            let weak = weak_polish.clone();
            Box::pin(async move {
                match weak.upgrade() {
                    Some(s) => {
                        let persona = {
                            let reg = s.bots.lock().unwrap();
                            let bot = reg.get_main_bot();
                            format!("名字：{}；角色：{}；人设：{}", bot.name, bot.role, bot.description)
                        };
                        s.translator_client().await.polish_output(&text, &persona).await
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
        if let Some(m) = self.merger.lock().unwrap().as_ref() {
            m.clear_all();
        }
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

    pub async fn list_channel_statuses(&self) -> Vec<ChannelStatusSnapshot> {
        let map = self.channels.read().await;
        let mut out: Vec<_> = map.values().map(|c| c.status()).collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub async fn get_channel(&self, id: &str) -> Option<Arc<WeComChannel>> {
        self.channels.read().await.get(id).cloned()
    }

    pub async fn sync_channels(self: &Arc<Self>, configs: &[WeComChannelConfig]) -> Result<()> {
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

        for cfg in configs {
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
        self.notify_state_changed("channels");
        Ok(())
    }

    pub async fn upsert_channel(self: &Arc<Self>, input: WeComChannelUpsertInput) -> Result<Value> {
        let mut cfg = self.config.read().await.clone();
        let id = input
            .id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("wecom-{}", &Uuid::new_v4().simple().to_string()[..8]));
        let pos = cfg.channels.iter().position(|c| c.id == id);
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
            routing_mode: input
                .routing_mode
                .or_else(|| prev.as_ref().map(|p| p.routing_mode))
                .unwrap_or(WeComRoutingMode::Portal),
            default_bot_id: input
                .default_bot_id
                .or_else(|| prev.as_ref().map(|p| p.default_bot_id.clone()))
                .unwrap_or_default(),
            group_policy: input
                .group_policy
                .or_else(|| prev.as_ref().map(|p| p.group_policy))
                .unwrap_or(GroupPolicy::Allowlist),
            group_allow_from: input
                .group_allow_from
                .or_else(|| prev.as_ref().map(|p| p.group_allow_from.clone()))
                .unwrap_or_default(),
            allow_all_users: input
                .allow_all_users
                .or_else(|| prev.as_ref().map(|p| p.allow_all_users))
                .unwrap_or(false),
            allowed_user_ids: input
                .allowed_user_ids
                .or_else(|| prev.as_ref().map(|p| p.allowed_user_ids.clone()))
                .unwrap_or_default(),
        };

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
        let found = detect_legacy_wecom_channels(&self.dsh_home);
        if found.is_empty() {
            return Ok(0);
        }
        let mut cfg = self.config.read().await.clone();
        let existing_ids: HashSet<String> = cfg.channels.iter().map(|c| c.id.clone()).collect();
        let mut imported = 0usize;
        for ch in found {
            if !existing_ids.contains(&ch.id) {
                cfg.channels.push(ch);
                imported += 1;
            }
        }
        if imported > 0 {
            let list = cfg.channels.clone();
            self.save_config(cfg).await?;
            self.sync_channels(&list).await?;
        }
        Ok(imported)
    }

    // ---- Overview / Catalogs / Policy ----

    pub async fn get_overview(&self) -> AppOverview {
        let dsh = self.dsh_status().await;
        let mcp = self.mcp_status().await;
        let channels = self.list_channel_statuses().await;
        let bots_count = self.bots.lock().unwrap().list_bots().len();
        let memory_count = self.memory.lock().unwrap().list_visible(&BotActor::Human, None).len();
        let schedules = if self.dsh.is_connected() {
            let items = self.dsh.schedule_catalog().await.unwrap_or_default();
            self.schedules.lock().await.merge_catalog(items, None)
        } else {
            Vec::new()
        };
        let active_schedules_count = schedules.iter().filter(|s| s.status == "active").count();
        AppOverview {
            dsh,
            mcp,
            channels,
            bots_count,
            schedules_count: schedules.len(),
            active_schedules_count,
            pending_approvals: self.approvals.list_pending(),
            pending_route_confirmations: self.pending_route_views(),
            running_sessions: self.running_sessions().await,
            pending_questions_count: self.questions.pending_count(),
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
            let m = self.dsh.models_catalog().await.unwrap_or_default();
            let p = self
                .dsh
                .permission_presets_catalog()
                .await
                .unwrap_or_else(|_| fallback_presets.clone());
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
                input.timeout_ms.clamp(500, 30_000)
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
        let session_id = if let Some(wid) = matched_workspace_id.as_deref() {
            match self.dsh.session_create(Some(wid), None).await {
                Ok(id) => id,
                Err(_) => self.dsh.session_create(None, target_cwd).await?,
            }
        } else {
            self.dsh.session_create(None, target_cwd).await?
        };

        binding.bot_id = bot.id.clone();
        binding.session_id = Some(session_id.clone());
        if let Some(c) = target_cwd {
            binding.override_cwd = Some(c.to_string());
            binding.workspace_path = Some(c.to_string());
        }
        if matched_workspace_id.is_some() {
            binding.workspace_id = matched_workspace_id.clone();
        }
        if binding.harness_id.trim().is_empty() {
            binding.harness_id = "dsh".to_string();
        }
        self.bots.lock().unwrap().upsert_binding(binding.clone())?;
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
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
        let _ = self
            .dsh
            .permission_presets_set(&session_id, bot.permission_preset.as_str())
            .await;
        let _ = self
            .dsh
            .session_rename(&session_id, &format!("[{}] 企微对话", bot.name))
            .await;

        Ok(session_id)
    }

    pub async fn ensure_session_for_binding(&self, binding: &ChatBinding, bot: &BotProfile) -> Result<String> {
        let cwd = resolve_effective_cwd(Some(binding), bot);
        if let Some(sid) = binding.session_id.as_deref().filter(|s| !s.is_empty()) {
            self.set_session_meta(
                sid,
                SessionRuntimeMeta {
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

    async fn is_authorized(&self, msg: &WeComInboundMessage, ch_cfg: &WeComChannelConfig) -> bool {
        if msg.chat_type == "group" {
            match ch_cfg.group_policy {
                GroupPolicy::Disabled => return false,
                GroupPolicy::Allowlist => {
                    if !ch_cfg.group_allow_from.contains(&msg.chat_id) {
                        return false;
                    }
                }
                GroupPolicy::Open => {}
            }
        }
        let policy = self.config.read().await.policy.clone();
        if ch_cfg.allow_all_users || policy.allow_all_users {
            return true;
        }
        let mut allowed = ch_cfg.allowed_user_ids.clone();
        if let Some(wild) = policy.allowed_user_ids.get("*") {
            allowed.extend(wild.clone());
        }
        if let Some(ch_list) = policy.allowed_user_ids.get(&ch_cfg.id) {
            allowed.extend(ch_list.clone());
        }
        if allowed.is_empty() {
            return false; // fail closed
        }
        allowed.contains(&msg.user_id)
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

    /// Desktop IM input: synthesize an inbound message on the bot's
    /// existing WeCom conversation (or a desktop-only chat when no
    /// binding exists yet) and run the exact same control pipeline —
    /// guide, numbered picks, confirmation, source labels, timeline.
    /// Replies appear on the desktop timeline; when a real WeCom
    /// chat is bound they also sync there via proactive push.
    pub async fn send_desktop_message(self: &Arc<Self>, bot_id: &str, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            anyhow::bail!("消息不能为空");
        }
        let binding = self
            .bots
            .lock()
            .unwrap()
            .list_bindings()
            .into_iter()
            .filter(|b| b.bot_id == bot_id)
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at));
        let cfg = self.config.read().await.clone();
        let channel = binding
            .as_ref()
            .and_then(|b| cfg.channels.iter().find(|c| c.id == b.channel_id))
            .or_else(|| cfg.channels.iter().find(|c| c.default_bot_id == bot_id))
            .or_else(|| cfg.channels.first())
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("还没有配置企微机器人，先在设置里绑定一个"))?;
        let (chat_type, chat_id, user_id) = match &binding {
            Some(b) => (
                b.chat_type.clone(),
                b.chat_id.clone(),
                b.user_id.clone().unwrap_or_else(|| "desktop".into()),
            ),
            None => ("single".into(), format!("desktop:{bot_id}"), "desktop".into()),
        };
        let msg = WeComInboundMessage {
            channel_id: channel.id.clone(),
            channel_name: channel.name.clone(),
            msg_id: format!("desktop-{}", Utc::now().timestamp_millis()),
            ai_bot_id: channel.bot_id.clone(),
            chat_type,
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
        self.handle_inbound_message(msg).await;
        self.notify_state_changed("desktop-message");
        Ok(())
    }

    /// Pending single-action confirmations for the desktop approval
    /// card. Same state as the WeCom card: whichever end resolves
    /// first removes it, so it can never execute twice.
    pub fn pending_route_views(&self) -> Vec<PendingRouteView> {
        let now = std::time::Instant::now();
        self.pending_route_confirmations
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.actionable && p.expires_at > now)
            .map(|p| PendingRouteView {
                confirm_id: p.confirm_id.clone(),
                bot_id: p.bot_id.clone(),
                heading: p.heading.clone(),
                guard_override: p.guard_override,
            })
            .collect()
    }

    /// Resolve a pending confirmation from the desktop card.
    /// Atomically removes it first (WeCom card then reports expired).
    pub async fn resolve_route_confirmation(
        self: &Arc<Self>,
        confirm_id: &str,
        approve: bool,
    ) -> Result<String> {
        let taken = {
            let mut map = self.pending_route_confirmations.lock().unwrap();
            let key = map
                .iter()
                .find(|(_, p)| {
                    p.confirm_id == confirm_id && p.expires_at > std::time::Instant::now()
                })
                .map(|(k, _)| k.clone());
            key.and_then(|k| map.remove(&k).map(|p| (k, p)))
        };
        let Some((chat_key, pending)) = taken else {
            anyhow::bail!("这张确认卡已处理或已过期，没有执行任何操作");
        };
        let binding = self.bots.lock().unwrap().get_binding(&chat_key);
        let (channel_id, chat_type, chat_id, user_id) = match &binding {
            Some(b) => (
                b.channel_id.clone(),
                b.chat_type.clone(),
                b.chat_id.clone(),
                b.user_id.clone().unwrap_or_else(|| "desktop".into()),
            ),
            None => {
                // chat_key = {channel}:{type}:{chat}; chat may contain ':'
                let mut it = chat_key.splitn(3, ':');
                (
                    it.next().unwrap_or_default().to_string(),
                    it.next().unwrap_or("single").to_string(),
                    it.next().unwrap_or_default().to_string(),
                    "desktop".to_string(),
                )
            }
        };
        let ch = self
            .get_channel(&channel_id)
            .await
            .ok_or_else(|| anyhow::anyhow!("企微通道不存在，确认未执行"))?;
        let mut msg = WeComInboundMessage {
            channel_id: channel_id.clone(),
            channel_name: ch.current_config().name,
            msg_id: format!("desktop-card-{}", Utc::now().timestamp_millis()),
            ai_bot_id: ch.current_config().bot_id,
            chat_type,
            chat_id,
            user_id,
            text: pending.original_text.clone(),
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
        if !approve {
            self.reply_control_result(&msg, &chat_key, &ch, "好的，已取消，DSH 未收到任何操作。", true)
                .await;
            self.notify_state_changed("desktop-card");
            return Ok("已取消".into());
        }
        msg.text = pending.original_text.clone();
        self.reply_control_result(
            &msg,
            &chat_key,
            &ch,
            "已批准，正在执行，结果马上同步。",
            true,
        )
        .await;
        let (workspaces, sessions, _models) = self.route_candidates().await;
        self.execute_pending_candidate(&pending, 0, &msg, &chat_key, &ch, &workspaces, &sessions)
            .await;
        self.notify_state_changed("desktop-card");
        Ok("已批准并执行".into())
    }

    async fn handle_inbound_message(self: &Arc<Self>, msg: WeComInboundMessage) {
        self.handle_inbound_inner(msg).await;
    }

    async fn handle_inbound_inner(self: &Arc<Self>, msg: WeComInboundMessage) {
        let Some(ch) = self.get_channel(&msg.channel_id).await else {
            return;
        };
        let ch_cfg = ch.current_config();
        if msg.raw_msg_type != "desktop" && !self.is_authorized(&msg, &ch_cfg).await {
            self.audit
                .record(
                    "warn",
                    "wecom",
                    &msg.user_id,
                    format!("拒绝未授权用户消息 ({})", ch_cfg.name),
                    Some(json!({ "chatType": msg.chat_type, "chatId": msg.chat_id })),
                )
                .await;
            let _ = ch
                .reply_markdown(
                    &msg.frame,
                    &msg.chat_id,
                    &format_error_block(
                        "当前账号未获授权",
                        &format!("账号 `{}` 不在机器人白名单中", msg.user_id),
                        Some("请在 DSH Bot 桌面端 → 企业微信 / 安全策略中添加授权。"),
                    ),
                )
                .await;
            return;
        }

        let chat_key = BotRegistry::make_chat_key(&msg.channel_id, &msg.chat_type, &msg.chat_id);

        // Conversation timeline: the user's own instruction, mirrored
        // for the desktop control surface. Real message only.
        {
            let binding = self.bots.lock().unwrap().get_binding(&chat_key);
            let bot = self.resolve_bot_for_channel(binding.as_ref(), &ch_cfg);
            self.audit
                .record(
                    "info",
                    "timeline-user",
                    &msg.user_id,
                    msg.text.chars().take(2000).collect::<String>(),
                    Some(json!({ "botId": bot.id, "chatKey": chat_key })),
                )
                .await;
            self.update_habits(&bot.id);
        }

        if self.approvals.has_pending_for_chat(&chat_key) {
            let (handled, summary) = self.approvals.try_handle_text(&chat_key, &msg.text);
            if handled {
                if let Some(s) = summary {
                    let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &s).await;
                }
                return;
            }
        }

        if self.questions.has_pending_for_chat(&chat_key) {
            let (handled, summary) = self.questions.try_handle_text(&chat_key, &msg.text);
            if handled {
                if let Some(s) = summary {
                    let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &s).await;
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

        // Bridge routing before the merger: switch/query/confirm are
        // settled here so a task sentence is never merged into the
        // session being switched away from.
        if self.try_handle_route(&msg, &chat_key, &ch).await {
            return;
        }

        let immediate = !msg.attachments.is_empty();
        if let Some(merger) = self.merger.lock().unwrap().clone() {
            merger.push(chat_key, msg.text.clone(), msg, immediate);
        }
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


    /// DSH sessions executing right now: session/list `active` flags
    /// are the source of truth; bridge-dispatched turns still awaiting
    /// a final reply are merged in as "awaiting" so a just-approved
    /// task is visible even before DSH flips its flag.
    async fn running_sessions(&self) -> Vec<RunningSessionView> {
        let awaiting: std::collections::HashSet<String> =
            self.dispatcher.active_session_ids().into_iter().collect();
        let mut out: Vec<RunningSessionView> = Vec::new();
        if self.dsh.is_connected() {
            for s in self.dsh.session_list(50).await.unwrap_or_default() {
                if s.active || awaiting.contains(&s.id) {
                    out.push(RunningSessionView {
                        session_id: s.id.clone(),
                        title: s.title,
                        cwd: s.cwd,
                        state: if s.active { "running" } else { "awaiting" }.to_string(),
                        updated_at: s.updated_at,
                    });
                }
            }
        }
        for id in &awaiting {
            if !out.iter().any(|r| &r.session_id == id) {
                out.push(RunningSessionView {
                    session_id: id.clone(),
                    title: "（已投递，等待 DSH 回复）".to_string(),
                    cwd: None,
                    state: "awaiting".to_string(),
                    updated_at: None,
                });
            }
        }
        out
    }

    /// Record a control-layer execution step/result on the desktop
    /// timeline (category timeline-control) — success and failure
    /// alike, never silent.
    async fn record_control_result(&self, msg: &WeComInboundMessage, chat_key: &str, text: &str, ok: bool) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        self.audit
            .record(
                if ok { "info" } else { "warn" },
                "timeline-control",
                &msg.user_id,
                text.to_string(),
                Some(json!({
                    "botId": binding.as_ref().map(|b| b.bot_id.clone()),
                    "sessionId": binding.as_ref().and_then(|b| b.session_id.clone()),
                    "chatKey": chat_key,
                    "ok": ok,
                })),
            )
            .await;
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
        if msg.raw_msg_type == "card_event" {
            self.record_control_result(msg, chat_key, text, ok).await;
            let labeled = format!("{CONTROL_LABEL}\n{text}");
            self.record_sent(chat_key, &labeled, MessageSource::Control);
            if let Err(err) = ch.proactive_send_markdown(&msg.chat_id, &labeled).await {
                tracing::warn!("[gateway] proactive control result failed: {err}");
            }
        } else {
            self.reply_control(msg, chat_key, ch, text).await;
        }
    }

    async fn route_candidates(&self) -> (Vec<WorkspaceRef>, Vec<SessionRef>, Vec<ModelRef>) {
        let workspaces = self
            .collect_workspace_candidates()
            .await
            .into_iter()
            .map(|c| WorkspaceRef::new(c.id, c.name, c.path))
            .collect();
        let (sessions, models) = if self.dsh.is_connected() {
            let sessions = self
                .dsh
                .session_list(50)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|s| SessionRef { id: s.id, title: s.title, cwd: s.cwd })
                .collect();
            let models = self
                .dsh
                .models_catalog()
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|m| ModelRef::new(m.provider, m.model, m.name))
                .collect();
            (sessions, models)
        } else {
            (Vec::new(), Vec::new())
        };
        (workspaces, sessions, models)
    }

    /// Cheap pre-check so ordinary tasks never pay for candidate loading
    /// or a model call.
    fn might_route_message(text: &str) -> bool {
        if crate::gateway::routing::is_running_query(text) {
            return true;
        }
        if (text.contains("模型") && (text.contains("切换") || text.contains("换")))
            || text.contains("强度")
            || text.to_lowercase().contains("effort")
        {
            return true;
        }
        if looks_like_routing(text, &[]) {
            return true;
        }
        if (text.contains("模型") && (text.contains("切换") || text.contains("换")))
            || text.contains("强度")
            || text.to_lowercase().contains("effort")
        {
            return true;
        }
        let body = text.trim();
        let body = ["麻烦你", "麻烦", "请帮我", "帮我", "帮忙", "请", "我想", "我要"]
            .iter()
            .find_map(|p| body.strip_prefix(p))
            .unwrap_or(body)
            .trim_start();
        [
            "切换到", "切到", "换到", "转到", "打开", "进入", "去", "在", "当前", "现在",
            "有哪些", "新开", "新建", "接管", "恢复会话", "switch", "open", "list", "new session",
            // Enumeration queries are bridge business, never DSH work.
            "列出", "列一下", "列举", "查看", "所有", "全部", "项目", "会话",
        ]
        .iter()
        .any(|t| body.to_lowercase().starts_with(t))
    }

    fn build_pending_candidate_refs(candidates: &[PendingRouteCandidate]) -> Vec<PendingCandidateRef> {
        candidates
            .iter()
            .enumerate()
            .map(|(i, c)| match c {
                PendingRouteCandidate::Workspace(w) => PendingCandidateRef {
                    index: i + 1,
                    kind: "workspace".to_string(),
                    label: w.name.clone(),
                    detail: Some(w.path.clone()),
                },
                PendingRouteCandidate::Session(s) => PendingCandidateRef {
                    index: i + 1,
                    kind: "session".to_string(),
                    label: if s.title.trim().is_empty() {
                        "未命名会话".to_string()
                    } else {
                        s.title.trim().to_string()
                    },
                    detail: s.cwd.clone(),
                },
                PendingRouteCandidate::Model(m) => PendingCandidateRef {
                    index: i + 1,
                    kind: "model".to_string(),
                    label: m.name.clone(),
                    detail: Some(m.key.clone()),
                },
                PendingRouteCandidate::NewSession => PendingCandidateRef {
                    index: i + 1,
                    kind: "new_session".to_string(),
                    label: "新建会话".to_string(),
                    detail: None,
                },
                PendingRouteCandidate::Control { .. } => PendingCandidateRef {
                    index: i + 1,
                    kind: "control".to_string(),
                    label: "执行控制操作".to_string(),
                    detail: None,
                },
                PendingRouteCandidate::ModelChoice { provider, model, name, .. } => PendingCandidateRef {
                    index: i + 1,
                    kind: "model".to_string(),
                    label: name.clone(),
                    detail: Some(format!("{provider}/{model}")),
                },
                PendingRouteCandidate::Guide(_) => PendingCandidateRef {
                    index: i + 1,
                    kind: "guide".to_string(),
                    label: "开启会话".to_string(),
                    detail: None,
                },
                PendingRouteCandidate::SendTask => PendingCandidateRef {
                    index: i + 1,
                    kind: "send_task".to_string(),
                    label: "投递任务到当前会话".to_string(),
                    detail: None,
                },
            })
            .collect()
    }

    fn format_current_route_summary(
        &self,
        chat_key: &str,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) -> String {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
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
        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &labeled).await;
    }

    fn dsh_source_for_session(&self, chat_key: &str, session_id: &str) -> MessageSource {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let sel = binding.as_ref().and_then(|b| b.override_model.clone());
        MessageSource::Dsh {
            workspace_path: binding.as_ref().and_then(|b| b.workspace_path.clone()),
            session_id: session_id.to_string(),
            session_title: None,
            model: sel.as_ref().map(|m| format!("{}/{}", m.provider, m.model)),
            effort: sel.and_then(|m| m.reasoning_effort),
        }
    }

    /// Resolve a quoted message to its source conversation. Registry
    /// first (control replies + recorded DSH replies), then the
    /// timeline audit for DSH bodies sent before this version.
    fn resolve_quote(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
    ) -> QuoteResolution {
        let resolution = self.sent_messages.lock().unwrap().resolve(
            chat_key,
            msg.quote_msg_id.as_deref(),
            msg.quote_text.as_deref(),
        );
        if resolution != QuoteResolution::NotFound {
            return resolution;
        }
        let Some(quote) = msg.quote_text.as_deref().filter(|s| !s.trim().is_empty()) else {
            return QuoteResolution::NotFound;
        };
        let needle = crate::gateway::source::normalize_quote(quote);
        if needle.chars().count() < 4 {
            return QuoteResolution::NotFound;
        }
        let mut sources: Vec<MessageSource> = Vec::new();
        for entry in self.audit.list_recent(300, Some("timeline-dsh")) {
            let hay = crate::gateway::source::normalize_quote(&entry.summary);
            if hay.contains(&needle) || (needle.contains(&hay) && hay.chars().count() >= 4) {
                if let Some(sid) = entry
                    .detail
                    .as_ref()
                    .and_then(|d| d["sessionId"].as_str())
                {
                    let source = self.dsh_source_for_session(chat_key, sid);
                    if !sources.contains(&source) {
                        sources.push(source);
                    }
                }
            }
        }
        match sources.len() {
            0 => QuoteResolution::NotFound,
            1 => QuoteResolution::Found(sources.remove(0)),
            _ => QuoteResolution::Ambiguous(sources),
        }
    }

    /// Handle a quoted reply. Returns Some(handled) when the quote
    /// decides routing; None to continue normal processing.
    async fn handle_quote(
        &self,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) -> Option<bool> {
        if msg.quote_text.as_deref().map(|s| s.trim().is_empty()).unwrap_or(true)
            && msg.quote_msg_id.is_none()
        {
            return None;
        }
        let (workspaces, sessions, _models) = self.route_candidates().await;
        match self.resolve_quote(msg, chat_key) {
            QuoteResolution::Found(MessageSource::Control) => {
                // Continue the control-layer flow as-is.
                None
            }
            QuoteResolution::Found(source @ MessageSource::Dsh { .. }) => {
                let target = source.session_id().unwrap_or_default().to_string();
                let current = self
                    .bots
                    .lock()
                    .unwrap()
                    .get_binding(chat_key)
                    .and_then(|b| b.session_id)
                    .unwrap_or_default();
                let decision = parse_route(&msg.text, &workspaces, &sessions);
                if !matches!(decision, RouteDecision::Passthrough) {
                    return None;
                }
                if current == target {
                    // Same session follow-up: no repeated confirmation.
                    self.deliver_routed_task(&msg.text, msg).await;
                    Some(true)
                } else {
                    // Cross-session quote: confirm takeover via guide.
                    let session = sessions.iter().find(|s| s.id == target).cloned();
                    let mut state = GuideState::default();
                    self.prefill_guide_from_binding(
                        &mut state,
                        chat_key,
                        ch,
                        &workspaces,
                        &sessions,
                    );
                    if let MessageSource::Dsh { workspace_path, .. } = &source {
                        if let Some(path) = workspace_path {
                            state.workspace = workspaces
                                .iter()
                                .find(|w| same_directory(&w.path, path))
                                .cloned()
                                .or_else(|| {
                                    let name = path
                                        .rsplit(['/', '\\'])
                                        .find(|s| !s.is_empty())
                                        .unwrap_or(path)
                                        .to_string();
                                    Some(WorkspaceRef::new(None, name, path.clone()))
                                });
                        }
                    }
                    state.session_mode = Some(SessionMode::History);
                    state.session = session.or_else(|| {
                        Some(SessionRef {
                            id: target.clone(),
                            title: String::new(),
                            cwd: state.workspace.as_ref().map(|w| w.path.clone()),
                        })
                    });
                    if state.model == ModelChoice::Unknown {
                        state.model = ModelChoice::Default { known: None };
                        state.effort = EffortChoice::Default;
                    } else if state.effort == EffortChoice::Unknown {
                        state.effort = EffortChoice::Default;
                    }
                    state.task = sanitize_task(Some(msg.text.clone()));
                    self.start_guide(
                        state,
                        msg,
                        chat_key,
                        ch,
                        &workspaces,
                        &sessions,
                        Some(&format!(
                            "你引用的是 {} 的回复。切过去接管那个会话再继续，需要你确认：",
                            source.label()
                        )),
                    )
                    .await;
                    Some(true)
                }
            }
            QuoteResolution::Ambiguous(sources) => {
                let labels: Vec<String> = sources.iter().map(|s| s.label()).collect();
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    &format!(
                        "你引用的那条我匹配到多个来源，不确定是哪条：{}。你直接说要去哪个项目/会话，或者重新发任务，我按当前会话处理。",
                        labels.join("、")
                    ),
                )
                .await;
                Some(true)
            }
            QuoteResolution::NotFound => {
                // Say so plainly, then process normally.
                self.audit
                    .record(
                        "info",
                        "routing",
                        &msg.user_id,
                        "引用消息未匹配到来源，按普通消息处理".to_string(),
                        None,
                    )
                    .await;
                None
            }
        }
    }

    // ---- Guided open-session flow ----

    fn prefill_guide_from_binding(
        &self,
        state: &mut GuideState,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let ch_cfg = ch.current_config();
        let bot = self.resolve_bot_for_channel(binding.as_ref(), &ch_cfg);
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
        state.step = state.next_missing().unwrap_or(GuideStep::Confirm);
        if state.step == GuideStep::Confirm {
            self.pending_guides.lock().unwrap().remove(chat_key);
            let heading = format!(
                "信息收集齐了，确认一下再开启会话：\n{}\n是否开启会话？批准前 DSH 那边不会收到任何操作；回复「上一步」可改选。",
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
                    let _ = ch
                        .reply_markdown(
                            &msg.frame,
                            &msg.chat_id,
                            "还没有可用的项目。先在执行器里打开一个项目，或在桌面端高级设置里添加允许的目录，再说「开会话」。",
                        )
                        .await;
                    return;
                }
                (
                    "先定一下：在哪个项目（工作目录）干活？回复编号选：".to_string(),
                    workspaces
                        .iter()
                        .take(20)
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
                let listed = if in_project.is_empty() {
                    sessions.to_vec()
                } else {
                    in_project
                };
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
                            .take(15)
                            .map(GuideOption::Session)
                            .collect(),
                    )
                }
            }
            GuideStep::Model => {
                let models: Vec<ModelRef> = if self.dsh.is_connected() {
                    self.dsh
                        .models_catalog()
                        .await
                        .unwrap_or_default()
                        .into_iter()
                        .map(|m| ModelRef::new(m.provider, m.model, m.name))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut opts = vec![GuideOption::DefaultModel];
                opts.extend(models.into_iter().take(19).map(GuideOption::Model));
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
        state.options = options;
        state.touch();
        let mut lines: Vec<String> = Vec::new();
        if let Some(h) = heading {
            lines.push(h.to_string());
        }
        let collected = state.summary_lines();
        if !collected.is_empty() {
            lines.push(format!("已定：\n{}", collected.join("\n")));
        }
        lines.push(question);
        for (i, option) in state.options.iter().enumerate() {
            lines.push(format!("{}. {}", i + 1, option.label()));
        }
        lines.push(
            "回复编号选；「默认/跳过」用默认；「上一步」改选；「取消」放弃。10 分钟内有效。"
                .to_string(),
        );
        self.pending_guides
            .lock()
            .unwrap()
            .insert(chat_key.to_string(), state);
        self.reply_control(msg, chat_key, ch, &lines.join("\n")).await;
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
        let (workspaces, sessions, _models) = self.route_candidates().await;
        match parse_guide_reply(text, state.options.len()) {
            GuideReply::Cancel => {
                self.pending_guides.lock().unwrap().remove(chat_key);
                let _ = ch
                    .reply_markdown(
                        &msg.frame,
                        &msg.chat_id,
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
                    let _ = ch
                        .reply_markdown(&msg.frame, &msg.chat_id, "已经是第一步了，回复编号选，或「取消」放弃。")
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
                    self.pending_guides.lock().unwrap().remove(chat_key);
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
        self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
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
                let _ = ch
                    .reply_markdown(
                        &msg.frame,
                        &msg.chat_id,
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
                let _ = ch
                    .reply_markdown(
                        &msg.frame,
                        &msg.chat_id,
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
                    .take(20)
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
                "执行器还没连接，会话没有开启。先在桌面端「连接执行器」里连上，再说「开会话」。",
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
        let ch_cfg = ch.current_config();
        let existing = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.resolve_bot_for_channel(existing.as_ref(), &ch_cfg);
        let mut binding = self.get_or_create_binding(msg, chat_key, &bot);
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
        let _ = self.bots.lock().unwrap().upsert_binding(binding);
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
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
        self.reply_control_result(
            msg,
            chat_key,
            ch,
            &format!(
                "会话已开启：\n{}\n{}",
                state.summary_lines().join("\n"),
                if state.task.is_some() {
                    "正在投递你确认过的任务，投递结果马上同步。"
                } else {
                    "需要输入什么命令、执行什么任务吗？我等你下一条明确任务，不会自行解读。"
                }
            ),
            true,
        )
        .await;
        if let Some(task) = state.task.clone() {
            self.deliver_routed_task(&task, msg).await;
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
        match &pending.candidates[index] {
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
            if let Some(task) = pending.task.clone() {
                self.deliver_routed_task(&task, msg).await;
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

    fn is_chat_unbound(&self, chat_key: &str) -> bool {
        self.bots
            .lock()
            .unwrap()
            .get_binding(chat_key)
            .and_then(|b| b.session_id)
            .map(|sid| sid.trim().is_empty())
            .unwrap_or(true)
    }

    /// Returns true when the bridge handled the message (query, list,
    /// switch, confirmation). Ordinary tasks return false and continue
    /// into the merger exactly as before. Messages with attachments keep
    /// the existing immediate-merge path so files are never dropped by a
    /// routing decision.
    ///
    /// Strategy:
    /// 1. Deterministic fast paths for exact pending replies & short exact queries (0ms).
    /// 2. When the small-model translator is ready, use it as the PRIMARY semantic
    ///    router (including pending list resolution and disambiguating rule misses/ties),
    ///    skipping only obvious long code/log dumps inside an already-bound session.
    /// 3. Fall back to the deterministic rule router when unconfigured or on API errors.
    /// 4. Rust always validates targets, allowlist guards, and confirmation gates.
    async fn try_handle_route(
        self: &Arc<Self>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        if !msg.attachments.is_empty() {
            return false;
        }

        // Quoted replies continue their source conversation.
        if let Some(handled) = self.handle_quote(msg, chat_key, ch).await {
            return handled;
        }
        // Guided open-session replies (numbers/default/back/cancel)
        // have priority over ordinary routing and the translator.
        if self.handle_guide_reply(msg, chat_key, ch).await {
            return true;
        }

        let client = self.translator_client().await;
        let model_ready = client.is_ready();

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
                self.pending_route_confirmations.lock().unwrap().remove(chat_key);
                if let Some(PendingRouteCandidate::Guide(mut state)) =
                    pending.candidates.first().cloned()
                {
                    state.back();
                    let (workspaces, sessions, _models) = self.route_candidates().await;
                    self.render_guide(state, msg, chat_key, ch, &workspaces, &sessions, None)
                        .await;
                }
                return true;
            }
            if matches!(text, "取消" | "算了" | "不用了" | "cancel") {
                self.pending_route_confirmations.lock().unwrap().remove(chat_key);
                let _ = ch
                    .reply_markdown(&msg.frame, &msg.chat_id, "好的，已取消切换，任务没有发出去。")
                    .await;
                return true;
            }
            let confirmed_index = parse_confirmation_reply(text, pending.candidates.len()).or_else(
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
                self.pending_route_confirmations.lock().unwrap().remove(chat_key);
                let (workspaces, sessions, _models) = self.route_candidates().await;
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
            self.pending_route_confirmations.lock().unwrap().remove(chat_key);
        }

        // Simplified control plane: deterministic rules first. The
        // small model only classifies a message the rules could not
        // settle but that still smells like a control instruction;
        // it never reinterprets numbered replies (consumed above)
        // and never splits tasks out of control sentences.
        let (workspaces, sessions, models) = self.route_candidates().await;
        let rule_decision = parse_route(&msg.text, &workspaces, &sessions);
        let decision = if !matches!(rule_decision, RouteDecision::Passthrough) {
            rule_decision
        } else if model_ready && looks_like_routing(&msg.text, &workspaces) {
            let current = self.format_current_route_summary(chat_key, &workspaces, &sessions);
            let habit_bot = self.resolve_bot_for_channel(
                self.bots.lock().unwrap().get_binding(chat_key).as_ref(),
                &ch.current_config(),
            );
            let habits = self.habit_summary_for_bot(&habit_bot.id);
            match client
                .translate_input(&msg.text, &workspaces, &sessions, &models, &[], &current, &habits)
                .await
            {
                Ok(RouteDecision::SelectCandidate { .. } | RouteDecision::CancelPending) => {
                    rule_decision
                }
                Ok(model_decision) => model_decision,
                Err(err) => {
                    self.audit
                        .record("warn", "routing", &msg.user_id, err, None)
                        .await;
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
            let _ = ch
                .reply_markdown(
                    &msg.frame,
                    &msg.chat_id,
                    "执行器还没连接，先在桌面端「连接执行器」里连上。任务没有发出去。",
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
            let ch_cfg = ch.current_config();
            let bot = self.resolve_bot_for_channel(binding.as_ref(), &ch_cfg);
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
                "向当前会话投递任务",
                &format!("`session/prompt` → `{ws_name}` / **{sess_title}**：「{summary}」"),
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
            // No session yet: collect project/session/model/effort
            // step by step instead of popping a create-session card.
            let mut state = GuideState::default();
            state.task = sanitize_task(Some(msg.text.clone()));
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

    #[allow(dead_code)]
    async fn notify_switch_result(
        &self,
        ch: &Arc<WeComChannel>,
        msg: &WeComInboundMessage,
        text: &str,
        has_task: bool,
    ) {
        if has_task {
            // Keep msg.frame's inbound req_id free for the streaming task reply.
            let _ = ch.proactive_send_markdown(&msg.chat_id, text).await;
        } else {
            let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, text).await;
        }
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
        current_session_id: Option<&str>,
        is_list_query: bool,
    ) {
        let mut lines = vec![heading.to_string()];
        // Single-action confirmation cards already spell out intent + exact
        // command in `heading`; only render numbered rows for lists/choices.
        if is_list_query || candidates.len() > 1 {
            for (i, candidate) in candidates.iter().enumerate() {
                match candidate {
                    PendingRouteCandidate::Workspace(w) => {
                        // Protect names containing `_` in inline code so WeCom markdown
                        // doesn't pair underscores across name + path into italics.
                        if w.name.contains('_') {
                            lines.push(format!("{}. `{}`（`{}`）", i + 1, w.name, w.path));
                        } else {
                            lines.push(format!("{}. **{}**（`{}`）", i + 1, w.name, w.path));
                        }
                    }
                    PendingRouteCandidate::Session(s) => {
                        let mark = if current_session_id == Some(s.id.as_str()) {
                            " ← 当前"
                        } else {
                            ""
                        };
                        lines.push(format!(
                            "{}. **{}**{}{}",
                            i + 1,
                            if s.title.trim().is_empty() { "未命名会话" } else { s.title.trim() },
                            s.cwd.as_deref().map(|c| format!("（`{c}`）")).unwrap_or_default(),
                            mark
                        ));
                    }
                    PendingRouteCandidate::Model(m) => {
                        let mark = if current_session_id == Some(m.key.as_str()) {
                            " ← 当前"
                        } else {
                            ""
                        };
                        lines.push(format!("{}. `{}`（`{}`）{}", i + 1, m.name, m.key, mark));
                    }
                    PendingRouteCandidate::NewSession => {
                        lines.push(format!("{}. **新建会话**（当前项目）", i + 1));
                    }
                    PendingRouteCandidate::SendTask => {
                        lines.push(format!("{}. **投递任务到当前会话**", i + 1));
                    }
                    PendingRouteCandidate::Guide(_) => {
                        lines.push(format!("{}. **开启会话**", i + 1));
                    }
                    PendingRouteCandidate::Control { .. } => {
                        lines.push(format!("{}. **执行上面的控制操作**", i + 1));
                    }
                    PendingRouteCandidate::ModelChoice { provider, model, name, .. } => {
                        lines.push(format!("{}. **{}**（{}/{}）", i + 1, if name.trim().is_empty() { model.as_str() } else { name.trim() }, provider, model));
                    }
                }
            }
        }
        lines.push(if is_list_query {
            if candidates.len() == 1 {
                "回复「1」（或确认）切换过去接管；不需要切换可直接忽略或发新指令。10 分钟内有效。"
                    .to_string()
            } else {
                "回复编号确认切换，回复「取消」放弃。".to_string()
            }
        } else if candidates.len() == 1 {
            if guard_override {
                "这是未注册/白名单外目录，回复「确认」或「是」才执行，回复「取消」放弃。10 分钟内有效。"
                    .to_string()
            } else {
                "回复「确认」（或好/是）我就执行，回复「取消」放弃。10 分钟内有效。".to_string()
            }
        } else {
            match &task {
                Some(task) => {
                    format!("回复编号我就切过去并把这件事发过去：「{task}」；回复「取消」放弃。")
                }
                None => "回复编号确认切换，回复「取消」放弃。".to_string(),
            }
        });
        let confirm_id = format!("rt-{}", Uuid::new_v4().simple());
        let use_card = !is_list_query && candidates.len() == 1;
        let bot_id = {
            let binding = self.bots.lock().unwrap().get_binding(chat_key);
            self.resolve_bot_for_channel(binding.as_ref(), &ch.current_config()).id
        };
        self.pending_route_confirmations.lock().unwrap().insert(
            chat_key.to_string(),
            PendingRouteConfirmation {
                confirm_id: confirm_id.clone(),
                candidates,
                task,
                original_text: msg.text.clone(),
                guard_override,
                expires_at: std::time::Instant::now() + Duration::from_secs(600),
                heading: heading.to_string(),
                bot_id,
                actionable: use_card,
            },
        );
        if use_card {
            // Interactive WeCom card with approve/cancel buttons; automatically
            // falls back to markdown if the client rejects template_card.
            let card = build_route_confirm_card(&confirm_id, heading, guard_override);
            self.record_sent(chat_key, heading, MessageSource::Control);
            if let Err(err) = ch.send_template_card(&msg.chat_id, &card, Some(&msg.frame)).await {
                // Card delivery failed: never leave the user staring at
                // nothing — fall back to a text confirmation.
                tracing::warn!("[gateway] confirm card send failed: {err}");
                self.reply_control_result(
                    msg,
                    chat_key,
                    ch,
                    &format!("确认卡没发出去（{err}），改用文字确认：\n{}", lines.join("\n")),
                    false,
                )
                .await;
            }
        } else {
            self.reply_control(msg, chat_key, ch, &lines.join("\n")).await;
        }
    }

    async fn deliver_routed_task(&self, task: &str, msg: &WeComInboundMessage) {
        // Last line of defence: a consumed number/option/greeting
        // must never reach DSH as a prompt, whatever path produced it.
        let Some(task) = sanitize_task(Some(task.to_string())) else {
            tracing::warn!("[gateway] refused to deliver non-task text to DSH: {task:?}");
            return;
        };
        let task = task.as_str();
        let mut routed = msg.clone();
        routed.text = task.to_string();
        routed.quote_text = None;
        routed.quote_msg_id = None;
        routed.attachments = Vec::new();
        self.dispatch_merged_message(task.to_string(), routed.clone(), vec![routed])
            .await;
    }

    #[allow(dead_code)]
    async fn switch_to_workspace(
        &self,
        workspace: &WorkspaceRef,
        task: Option<String>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        if !self.dsh.is_connected() {
            let _ = ch
                .reply_markdown(
                    &msg.frame,
                    &msg.chat_id,
                    "执行器还没连接，先在桌面端「连接执行器」里连上，再发一次切换。任务没有发出去。",
                )
                .await;
            return;
        }
        let ch_cfg = ch.current_config();
        let existing = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.resolve_bot_for_channel(existing.as_ref(), &ch_cfg);
        let mut binding = self.get_or_create_binding(msg, chat_key, &bot);

        // Take over the most recent session in that workspace; only
        // create one when the workspace has none.
        let mut summaries = self.dsh.session_list(50).await.unwrap_or_default();
        summaries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        let recent = summaries
            .into_iter()
            .find(|s| s.cwd.as_deref().map(|c| same_directory(c, &workspace.path)).unwrap_or(false));
        let (session_id, took_over) = match recent {
            Some(s) => (s.id, true),
            None => match self.create_session_in(&workspace.path, binding.clone(), &bot).await {
                Ok(id) => (id, false),
                Err(err) => {
                    let _ = ch
                        .reply_markdown(
                            &msg.frame,
                            &msg.chat_id,
                            &format!("切到 **{}** 时新建会话失败：{err}。任务没有发出去。", workspace.name),
                        )
                        .await;
                    return;
                }
            },
        };

        // Move the pointer first, then deliver the task — this ordering
        // is the fix for switch+task sentences losing their task half.
        binding.bot_id = bot.id.clone();
        binding.session_id = Some(session_id.clone());
        binding.workspace_id = workspace.id.clone();
        binding.workspace_path = Some(workspace.path.clone());
        binding.override_cwd = Some(workspace.path.clone());
        binding.harness_id = "dsh".to_string();
        binding.last_route_at = Some(Utc::now().to_rfc3339());
        let _ = self.bots.lock().unwrap().upsert_binding(binding);
        self.set_session_meta(
            &session_id,
            SessionRuntimeMeta {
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
                format!("切换到工作区 {}", workspace.name),
                None,
            )
            .await;
        let notice = format!(
            "已切到 **{}**（{}）。{}",
            workspace.name,
            if took_over { "接管最近会话" } else { "新建会话" },
            if task.is_some() { "正在把任务发过去…" } else { "直接发任务就行。" }
        );
        self.notify_switch_result(ch, msg, &notice, task.is_some()).await;
        if let Some(task) = task {
            self.deliver_routed_task(&task, msg).await;
        }
    }

    #[allow(dead_code)]
    async fn switch_to_session(
        &self,
        session: &SessionRef,
        task: Option<String>,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
        workspaces: &[WorkspaceRef],
    ) {
        if !self.dsh.is_connected() {
            let _ = ch
                .reply_markdown(
                    &msg.frame,
                    &msg.chat_id,
                    "执行器还没连接，先在桌面端「连接执行器」里连上，再发一次切换。任务没有发出去。",
                )
                .await;
            return;
        }
        let ch_cfg = ch.current_config();
        let existing = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.resolve_bot_for_channel(existing.as_ref(), &ch_cfg);
        let mut binding = self.get_or_create_binding(msg, chat_key, &bot);
        binding.bot_id = bot.id.clone();
        binding.session_id = Some(session.id.clone());
        if let Some(cwd) = &session.cwd {
            binding.workspace_path = Some(cwd.clone());
            binding.override_cwd = Some(cwd.clone());
            binding.workspace_id = workspaces
                .iter()
                .find(|w| same_directory(&w.path, cwd))
                .and_then(|w| w.id.clone());
        }
        binding.harness_id = "dsh".to_string();
        binding.last_route_at = Some(Utc::now().to_rfc3339());
        let _ = self.bots.lock().unwrap().upsert_binding(binding);
        self.set_session_meta(
            &session.id,
            SessionRuntimeMeta {
                chat_key: Some(chat_key.to_string()),
                channel_id: Some(msg.channel_id.clone()),
                chat_id: Some(msg.chat_id.clone()),
                chat_type: Some(msg.chat_type.clone()),
                bot_id: bot.id.clone(),
                hop_count: 0,
            },
        );
        let title = if session.title.trim().is_empty() { "未命名会话" } else { session.title.trim() };
        let notice = format!(
            "已切到会话 **{title}**。{}",
            if task.is_some() { "正在把任务发过去…" } else { "直接发任务就行。" }
        );
        self.notify_switch_result(ch, msg, &notice, task.is_some()).await;
        if let Some(task) = task {
            self.deliver_routed_task(&task, msg).await;
        }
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
            self.reply_control_result(msg, chat_key, ch, "执行器还没连接，控制操作没有执行。先在桌面端「连接执行器」里连上再发一次。", false).await;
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
                        .take(20)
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
        let ch_cfg = ch.current_config();
        let existing = self.bots.lock().unwrap().get_binding(chat_key);
        let bot = self.resolve_bot_for_channel(existing.as_ref(), &ch_cfg);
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
            let mut items: Vec<String> = Vec::new();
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
        self.reply_control_result(msg, chat_key, ch, &format!(
                    "{}。{}",
                    done.join("；"),
                    if task.is_some() { "正在投递任务，投递结果马上同步。" } else { "直接发任务就行。" }
                ), true).await;
        if let Some(task) = task {
            self.deliver_routed_task(&task, msg).await;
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
                self.reply_control(
                    msg,
                    chat_key,
                    ch,
                    &crate::gateway::capabilities::render_capabilities_help(),
                )
                .await;
            }
            RouteDecision::SearchSessions { query } => {
                if !self.dsh.is_connected() {
                    let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, "执行器还没连接，连上之后才能搜索历史会话。").await;
                    return;
                }
                match self.dsh.session_search(&query).await {
                    Ok(val) => {
                        let text = format_session_search_results(&query, &val);
                        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &text).await;
                    }
                    Err(err) => {
                        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &format!("搜索会话失败：{err}")).await;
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
                                let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, "已停止当前任务。").await;
                            }
                            Err(err) => {
                                let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &format!("停止失败：{err}")).await;
                            }
                        }
                    }
                    None => {
                        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, "当前没有正在运行的会话。").await;
                    }
                }
            }
            RouteDecision::CompactCurrent => {
                let sid = self.bots.lock().unwrap().get_binding(chat_key).and_then(|b| b.session_id);
                match sid.filter(|s| !s.trim().is_empty()) {
                    Some(sid) => match self.dsh.commands_execute(&sid, "/compact").await {
                        Ok(_) => {
                            let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, "已压缩当前会话上下文。").await;
                        }
                        Err(err) => {
                            let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &format!("压缩失败：{err}")).await;
                        }
                    },
                    None => {
                        let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, "当前没有会话可压缩。").await;
                    }
                }
            }
            RouteDecision::QueryCurrent => {
                let binding = self.bots.lock().unwrap().get_binding(chat_key);
                let text = match &binding {
                    Some(b) => {
                        let ch_cfg = ch.current_config();
                        let bot = self.resolve_bot_for_channel(Some(b), &ch_cfg);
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
                            "当前在 **{name}**（`{cwd}`），会话：{session_title}，模型：`{model_label}`。\n要开始干活回复「开会话」，我一步步带你选项目、会话、模型和强度；也可以直接问「有哪些项目/模型/强度」。"
                        )
                    }
                    None => "还没绑定项目。回复「开会话」我一步步带你选项目、会话、模型和强度；也可以先问「有哪些项目」。".to_string(),
                };
                self.reply_control(msg, chat_key, ch, &text).await;
            }

            RouteDecision::ListRunning => {
                let running = self.running_sessions().await;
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
                self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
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
                    let _ = ch
                        .reply_markdown(
                            &msg.frame,
                            &msg.chat_id,
                            "执行器还没连接，连上之后才能读取可选模型列表。",
                        )
                        .await;
                    return;
                }
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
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
                self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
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
                self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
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
                let mut state = GuideState::default();
                self.prefill_guide_from_binding(&mut state, chat_key, ch, workspaces, sessions);
                state.session = None;
                state.session_mode = Some(SessionMode::History);
                state.task = task;
                state.step = GuideStep::SessionPick;
                let options: Vec<GuideOption> = candidates
                    .into_iter()
                    .map(|c| GuideOption::Session(c.session))
                    .collect();
                self.render_guide_with_options(
                    state,
                    options,
                    "有几个相近的会话，你指的是哪个？",
                    msg,
                    chat_key,
                    ch,
                    workspaces,
                    sessions,
                )
                .await;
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

    async fn handle_card_event(&self, evt: WeComCardEvent) {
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
            actions: Vec::new(),
            source_desc: Some("DSH 控制层".to_string()),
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

        if evt.event_key.trim().is_empty() {
            tracing::warn!(
                "[gateway] card event without usable event_key (task_id={:?}); replying instead of dropping",
                evt.task_id
            );
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("没识别出这次点击", "请重新发送指令"), Some(&evt.user_id))
                .await;
            self.reply_control_result(
                &synthetic_msg,
                &chat_key,
                &ch,
                "收到卡片点击，但没识别出按钮（企微回调没带可用的按钮标识）。没有执行任何操作，请重新发送指令，或直接回复「确认」/「取消」。",
                false,
            )
            .await;
            return;
        }

        let (handled, summary) = self.approvals.try_handle_card_key(&evt.event_key);
        if handled {
            let text = summary.unwrap_or_else(|| "已处理审批。".to_string());
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("审批已处理", &strip_md_inline(&text)), Some(&evt.user_id))
                .await;
            self.reply_control_result(&synthetic_msg, &chat_key, &ch, &text, true).await;
            return;
        }
        let (q_handled, q_summary) = self.questions.try_handle_card_key(&evt.event_key);
        if q_handled {
            let text = q_summary.unwrap_or_else(|| "已记录你的选择。".to_string());
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("已选择", &strip_md_inline(&text)), Some(&evt.user_id))
                .await;
            self.reply_control_result(&synthetic_msg, &chat_key, &ch, &text, true).await;
            return;
        }
        let Some((confirm_id, approve)) = parse_route_card_key(&evt.event_key) else {
            tracing::warn!("[gateway] unrecognized card event_key: {}", evt.event_key);
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("没识别出这次点击", "请重新发送指令"), Some(&evt.user_id))
                .await;
            self.reply_control_result(
                &synthetic_msg,
                &chat_key,
                &ch,
                "收到卡片点击，但这个按钮我不认识。没有执行任何操作，请重新发送指令。",
                false,
            )
            .await;
            return;
        };
        let matched = {
            let mut map = self.pending_route_confirmations.lock().unwrap();
            match map.get(&chat_key) {
                Some(p)
                    if p.confirm_id == confirm_id
                        && p.expires_at > std::time::Instant::now() =>
                {
                    map.remove(&chat_key)
                }
                _ => None,
            }
        };
        let Some(pending) = matched else {
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("确认卡已过期", "请重新发送指令"), Some(&evt.user_id))
                .await;
            self.reply_control_result(
                &synthetic_msg,
                &chat_key,
                &ch,
                "这张确认卡片已处理或已过期，没有执行任何操作。请重新发送指令。",
                false,
            )
            .await;
            return;
        };
        if !approve {
            let _ = ch
                .update_template_card(&evt.frame, &ack_card("已取消", "DSH 未收到任何操作"), Some(&evt.user_id))
                .await;
            self.reply_control_result(
                &synthetic_msg,
                &chat_key,
                &ch,
                "好的，已取消，DSH 未收到任何操作。",
                true,
            )
            .await;
            return;
        }
        // Approved: ack on the card within the 5s window first, then
        // execute; each step's result is pushed proactively and
        // recorded on the desktop timeline.
        if let Err(err) = ch
            .update_template_card(
                &evt.frame,
                &ack_card("已批准，正在执行…", "结果会紧接着发到这个会话"),
                Some(&evt.user_id),
            )
            .await
        {
            tracing::warn!("[gateway] card ack update failed: {err}");
        }
        let mut msg = synthetic_msg;
        msg.text = pending.original_text.clone();
        self.reply_control_result(
            &msg,
            &chat_key,
            &ch,
            "已批准，正在执行，结果马上同步。",
            true,
        )
        .await;
        let (workspaces, sessions, _models) = self.route_candidates().await;
        self.execute_pending_candidate(
            &pending,
            0,
            &msg,
            &chat_key,
            &ch,
            &workspaces,
            &sessions,
        )
        .await;
    }

    async fn handle_escape_command(
        &self,
        cmd: EscapeCommand,
        msg: &WeComInboundMessage,
        chat_key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        let binding = self.bots.lock().unwrap().get_binding(chat_key);
        let ch_cfg = ch.current_config();
        let bot = self.resolve_bot_for_channel(binding.as_ref(), &ch_cfg);

        match cmd {
            EscapeCommand::Stop => {
                if let Some(sid) = binding.as_ref().and_then(|b| b.session_id.as_deref()) {
                    self.dispatcher.abort_stream(sid);
                    let _ = self.dsh.session_cancel(sid).await;
                    self.audit
                        .record("info", "escape", &msg.user_id, format!("执行 /stop 中止会话 {sid}"), None)
                        .await;
                    let _ = ch
                        .reply_markdown(
                            &msg.frame,
                            &msg.chat_id,
                            "🛑 **已中止当前任务**\n原因：收到 `/stop` 指令\n👉 直接发新消息即可开始下一轮。",
                        )
                        .await;
                } else {
                    let _ = ch
                        .reply_markdown(
                            &msg.frame,
                            &msg.chat_id,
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
                let _ = ch
                    .reply_markdown(
                        &msg.frame,
                        &msg.chat_id,
                        &format!(
                            "♻️ **已开启干净上下文**\n- 保留：长期记忆 `MEMORY.md` / 人设 `SOUL.md`\n- 清空：本会话的对话历史\n\n👉 直接发消息继续和 **{}** 对话。",
                            bot.name
                        ),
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
                    "### 📊 DSH Bot 状态快照\n\n- DSH 引擎：{}\n- 企微通道：{}（{}）\n- 当前 Bot：**{}**（`{}` / {}）\n- 绑定会话：`{sid}`\n- 工作目录：`{cwd}`\n- 模型：`{model}`\n- 权限预设：`{}`\n- 待处理：审批 {} 条 · 提问 {} 条\n\n> 💡 平时无需输入任何斜杠命令，直接用自然语言告诉我需求即可。",
                    if dsh_st.state == DshConnectionState::Connected { "🟢 已连接" } else { "🔴 未连接" },
                    st.name,
                    if st.state == crate::wecom::ChannelConnectionState::Connected { "🟢 已连接" } else { "🔴 未连接" },
                    bot.name,
                    bot.id,
                    bot.role,
                    bot.permission_preset.as_str(),
                    self.approvals.pending_count(),
                    self.questions.pending_count(),
                );
                let _ = ch.reply_markdown(&msg.frame, &msg.chat_id, &text).await;
            }
        }
    }

    async fn dispatch_merged_message(
        &self,
        merged_text: String,
        msg: WeComInboundMessage,
        items: Vec<WeComInboundMessage>,
    ) {
        let Some(ch) = self.get_channel(&msg.channel_id).await else {
            return;
        };
        let chat_key = BotRegistry::make_chat_key(&msg.channel_id, &msg.chat_type, &msg.chat_id);
        if !self.dsh.is_connected() {
            self.reply_control_result(
                &msg,
                &chat_key,
                &ch,
                "任务没有发出去：DSH 引擎未连接。请在桌面端「DSH 连接」页启动托管 dsh web 或粘贴外部链接接入。",
                false,
            )
            .await;
            return;
        }

        let ch_cfg = ch.current_config();
        let existing_binding = self.bots.lock().unwrap().get_binding(&chat_key);
        let bot = self.resolve_bot_for_channel(existing_binding.as_ref(), &ch_cfg);
        let binding = match existing_binding {
            Some(b) => b,
            None => {
                let created = ChatBinding {
                    chat_key: chat_key.clone(),
                    channel_id: msg.channel_id.clone(),
                    chat_type: msg.chat_type.clone(),
                    chat_id: msg.chat_id.clone(),
                    user_id: Some(msg.user_id.clone()),
                    bot_id: bot.id.clone(),
                    session_id: None,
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
        };

        let mut parts = Vec::new();
        if let Some(q) = msg.quote_text.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("> 引用消息：{q}"));
        }
        if !merged_text.trim().is_empty() {
            parts.push(merged_text.trim().to_string());
        }
        for item in &items {
            for att in &item.attachments {
                if let Some(lp) = &att.local_path {
                    parts.push(format!(
                        "[收到企微{:?}附件：{}，本地路径：{lp}]",
                        att.kind,
                        att.filename.as_deref().unwrap_or("attachment")
                    ));
                } else if let Some(err) = &att.error {
                    parts.push(format!("[企微{:?}附件下载失败：{err}]", att.kind));
                }
            }
        }
        let final_text = parts.join("\n\n").trim().to_string();
        if final_text.is_empty() {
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

        // Bridge only: task text is delivered verbatim. No system
        // prompt, persona block, memory index or habit summary is
        // injected into the DSH session (habits only feed the small
        // model's classification on the bridge side).
        let outgoing = final_text;

        let _ = self.dsh.ensure_follow_session(&session_id).await;
        let source = self.dsh_source_for_session(&chat_key, &session_id);
        self.dispatcher.register_turn_target(
            &session_id,
            &ch,
            &msg.chat_id,
            msg.frame.clone(),
            source.label(),
        );
        *self.last_active_session.lock().unwrap() = Some(session_id.clone());

        match self.dsh.session_prompt(&session_id, &outgoing, None).await {
            Ok(_) => {
                // Delivery is confirmed, not assumed: timeline audit
                // always; card-originated work also gets a proactive
                // WeCom note because its frame was spent on the card
                // ack. Normal messages keep the streaming reply as
                // the visible signal (no extra noise).
                self.record_control_result(
                    &msg,
                    &chat_key,
                    &"任务已投递到 DSH，等待回复。",
                    true,
                )
                .await;
                if msg.raw_msg_type == "card_event" {
                    let labeled = format!(
                        "{CONTROL_LABEL}\n任务已投递到 DSH，正在执行。回复会发到这个会话；问「哪些任务在跑」可查进度。"
                    );
                    self.record_sent(&chat_key, &labeled, MessageSource::Control);
                    let _ = ch.proactive_send_markdown(&msg.chat_id, &labeled).await;
                }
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

    fn resolve_bot_for_channel(&self, binding: Option<&ChatBinding>, cfg: &WeComChannelConfig) -> BotProfile {
        let reg = self.bots.lock().unwrap();
        if let Some(bid) = binding.map(|b| b.bot_id.as_str()) {
            if let Some(b) = reg.get_bot(Some(bid)) {
                return b;
            }
        }
        if !cfg.default_bot_id.is_empty() {
            if let Some(b) = reg.get_bot(Some(&cfg.default_bot_id)) {
                return b;
            }
        }
        reg.get_main_bot()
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
                        let channels_snapshot = me.channels.read().await.clone();
                        if let Some((sid, body)) = me
                            .dispatcher
                            .handle_follow_item(&session_id, &value, |cid| {
                                channels_snapshot.get(cid).cloned()
                            })
                            .await
                        {
                            if !body.trim().is_empty() {
                                let bot_id = me
                                    .get_session_meta(Some(&sid))
                                    .map(|m| m.bot_id)
                                    .unwrap_or_default();
                                me.audit
                                    .record(
                                        "info",
                                        "timeline-dsh",
                                        "dsh",
                                        body.chars().take(4000).collect::<String>(),
                                        Some(json!({ "botId": bot_id, "sessionId": sid })),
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
                                me.maybe_compress_timeline(&bot_id, &sid).await;
                            }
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
                    reason,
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
            let res = self
                .questions
                .ask(chat_key, channel_id, chat_id, items.clone(), call_id)
                .await;
            self.pending_question_events.lock().unwrap().remove(&event_id);

            let outcome = match res {
                QuestionOutcome::Answered(map) => {
                    let answers: Vec<Value> = items
                        .iter()
                        .map(|it| {
                            let selected: Vec<String> = map
                                .get(&it.id)
                                .map(|s| {
                                    s.split(',')
                                        .map(str::trim)
                                        .filter(|x| !x.is_empty())
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default();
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
        let bot = self.gw.resolve_bot_for_channel(None, &cfg);
        let welcome = format!(
            "👋 你好！我是 **{}**（{}）。\n\n直接说你想让我做什么就行，**不用记斜杠命令**：\n- 切项目 / 换模型 → 「切到 demo 项目」「换成 deepseek」\n- 接管网页端对话 → 「把刚才那个会话接过来」\n- 记住偏好 → 「以后都用 pnpm」\n- 定时巡检 → 「每天 9 点报一次磁盘占用」\n- 找人协作 → 「让审查 Bot 看下这段代码」\n\n---\n> 极端情况保留硬中断逃生命令：`/stop`、`/reset`、`/status`",
            bot.name, bot.role
        );
        let _ = ch.reply_markdown(&evt.frame, &evt.user_id, &welcome).await;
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
        assert_eq!(parse_route_card_key("route:rt-abc:approve"), Some(("rt-abc", true)));
        assert_eq!(parse_route_card_key("route:rt-abc:cancel"), Some(("rt-abc", false)));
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
