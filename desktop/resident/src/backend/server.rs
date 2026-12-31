use super::approval::maybe_intercept_high_risk;
use super::history::{Cursor, ExecutionSnapshot, HistoryQuery, Page};
use crate::backend::dsh_bridge::{
    run_dsh_desktop_turn, sync_dsh_bridge_file_config, DshSessionSummary, DshWorkspaceInfo,
};
use crate::backend::llm::{maybe_compact_master_session, probe_model, run_agent};
use crate::backend::models::{
    ActivityEvent, ApprovalExecution, ChatMessage, ConfigUpdatePayload, ConnectivityTestResult,
    DshOptions, ExecutionStep, InlineErrorCardData, ResumeQuestion, StoredConfig,
    StoredModelConfig, StoredWeComConfig, TaskStatus, ToolsConfig, WorkerKind, WorkerTask, WsServerEvent,
};
use crate::backend::risk::{assess_input, RiskAssessment};
use super::routing::{self, Command, Focus};
#[path="targets.rs"]
mod targets;
#[path="confirm.rs"]
pub(super) mod confirm;
pub(super) use targets::Targets;
use targets::{remember,dispatch_command};
use crate::backend::state::BackendState;
use crate::backend::tools::{
    collect_git_diff, prepare_workspace, scan_dsh_desktop_tool,
};
use crate::backend::wecom::{probe_wecom, run as run_wecom};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Query, State,
    },
    http::{header, HeaderMap, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) async fn start_loopback_server(
    listener: tokio::net::TcpListener,
    state: Arc<BackendState>,
) -> std::io::Result<()> {
    // Spawn dedicated DSH Desktop reverse-bridge listener (default 127.0.0.1:3091/bridge)
    // matching `packages/dsh-desktop-bridge` from the `taimei` branch so existing plugins auto-connect.
    let bridge_port = state.config.read().await.tools.dsh_bridge_port;
    if state.writable() && bridge_port > 0 && bridge_port != 8787 {
        let bridge_state = Arc::clone(&state);
        tokio::spawn(async move {
            start_dsh_bridge_listener(bridge_state, bridge_port).await;
        });
    }

    let app = Router::new()
        .route("/api/health", get(get_health))
        .route("/api/bootstrap", get(get_bootstrap))
        .route("/api/config", get(get_config))
        .route("/api/config", put(put_config))
        .route("/api/test/model", post(post_test_model))
        .route("/api/test/wecom", post(post_test_wecom))
        .route("/api/tools/scan", post(post_scan_tools))
        .route("/api/dsh/status", get(get_dsh_status))
        .route("/api/dsh/sessions", get(get_dsh_sessions))
        .route("/api/dsh/disconnect", post(post_dsh_disconnect))
        .route("/api/daemon/restart", post(post_daemon_restart))
        .route("/api/daemon/logs", get(get_daemon_logs))
        .route(
            "/api/sessions/{id}/messages",
            post(post_session_message)
                .layer(middleware::from_fn(finish_submission))
                .get(get_messages),
        )
        .route(
            "/api/tasks/{id}/control",
            post(post_control_task).layer(middleware::from_fn(finish_submission)),
        )
        .route(
            "/api/approvals/{id}/decision",
            post(post_approval_decision).layer(middleware::from_fn(finish_submission)),
        )
        .route("/ws/events", get(ws_events))
        .route("/bridge", get(ws_dsh_bridge))
        .layer(middleware::from_fn(loopback_cors_middleware))
        .with_state(state.clone());

    if state.writable() {
        tokio::spawn(run_wecom(state));
    }
    axum::serve(listener, app).await
}

/// DSH's Node plugin sends no Origin header. A web page always does.
pub(super) fn bridge_router(state: Arc<BackendState>) -> Router {
    Router::new()
        .route("/bridge", get(ws_dsh_bridge))
        .route("/health", get(get_bridge_health))
        .layer(middleware::from_fn(loopback_cors_middleware))
        .with_state(state)
}

async fn start_dsh_bridge_listener(state: Arc<BackendState>, port: u16) {
    let bridge_app = bridge_router(state.clone());

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
            state
                .push_log(format!(
                    "INFO chaobot::dsh_bridge — DSH 桌面端桥接端口已监听 ws://127.0.0.1:{port}/bridge"
                ))
                .await;
            if let Err(err) = axum::serve(listener, bridge_app).await {
                state
                    .push_log(format!(
                        "WARN chaobot::dsh_bridge — 桥接端口 127.0.0.1:{port} 服务退出：{err}"
                    ))
                    .await;
            }
        }
        Err(err) => {
            state
                .push_log(format!(
                    "WARN chaobot::dsh_bridge — 127.0.0.1:{port} 已被占用（可确认是否同时运行了其他 DSH Bot 实例）：{err}"
                ))
                .await;
        }
    }
}

async fn get_bridge_health(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "service": "chaobot-dsh-desktop-bridge",
        "connected": st.dsh_bridge.is_connected()
    }))
}

pub(super) async fn ws_dsh_bridge(
    State(st): State<Arc<BackendState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
) -> Response {
    let expected = st.config.read().await.tools.dsh_bridge_token.trim().to_string();
    if !expected.is_empty() {
        let header_ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")))
            .map(|tok| tok.trim() == expected)
            .unwrap_or(false);
        let query_ok = params
            .get("token")
            .map(|tok| tok.trim() == expected)
            .unwrap_or(false);
        if !header_ok && !query_ok {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "ok": false, "error": "Invalid or missing bridge token" })),
            )
                .into_response();
        }
    }

    ws.on_upgrade(move |socket| async move {
        match st.dsh_bridge.attach_bridge(socket).await {
            Ok((cid, home)) => {
                st.push_log(format!(
                    "INFO chaobot::dsh_bridge — 桥接握手成功 (client={cid}, home={home})"
                ))
                .await;
                st.refresh_dsh_status_and_broadcast().await;
            }
            Err(err) => {
                st.push_log(format!("WARN chaobot::dsh_bridge — 桥接握手失败：{err}"))
                    .await;
                st.refresh_dsh_status_and_broadcast().await;
            }
        }
    })
}

// Once accepted, a transition that launches a background job must finish even if
// the HTTP peer drops during commit. The client can inspect state on reconnect.
async fn finish_submission(req: Request<axum::body::Body>, next: Next) -> Response {
    tokio::spawn(next.run(req))
        .await
        .unwrap_or_else(|_| conflict("请求中断，请核对状态后再操作。"))
}

fn is_allowed_loopback_origin(origin: &str) -> bool {
    let lower = origin.to_ascii_lowercase();
    let Ok(uri) = lower.parse::<axum::http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("http")
        && matches!(uri.host(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

pub(super) async fn loopback_cors_middleware(
    req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let allowed_origin = origin
        .as_deref()
        .filter(|o| is_allowed_loopback_origin(o))
        .and_then(|o| HeaderValue::from_str(o).ok());

    // WebSocket clients do not rely on CORS response headers. Check the origin
    // before sending conversation snapshots, bridging, or accepting browser decisions.
    if req.headers().contains_key(header::ORIGIN) && allowed_origin.is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }

    if req.method() == Method::OPTIONS {
        let mut resp = Response::new(axum::body::Body::empty());
        *resp.status_mut() = StatusCode::NO_CONTENT;
        if let Some(orig) = allowed_origin {
            let headers = resp.headers_mut();
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, orig);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, DELETE, OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("Content-Type, X-ChaoBot-Client"),
            );
        }
        return resp;
    }

    let mut resp = next.run(req).await;
    if let Some(orig) = allowed_origin {
        resp.headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, orig);
    }
    resp
}

async fn get_health(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.build_health().await)
}

async fn get_bootstrap(
    State(st): State<Arc<BackendState>>,
    Query(query): Query<HistoryQuery>,
) -> impl IntoResponse {
    Json(st.bootstrap_snapshot(&query).await)
}

async fn get_messages(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
    Query(cursor): Query<Cursor>,
) -> Response {
    let page = {
        let state = st.state.read().await;
        let Some(messages) = state.messages.get(&id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        Page::before(messages, cursor)
    };
    match page {
        Some(page) => Json(page).into_response(),
        None => conflict("消息列表已变化，请刷新会话。"),
    }
}

async fn get_config(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.config.read().await.to_masked())
}

async fn get_dsh_status(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.build_dsh_bridge_status().await)
}

async fn get_dsh_sessions(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    if !st.dsh_bridge.is_connected() {
        return Json(json!({
            "ok": false,
            "connected": false,
            "sessions": [],
            "runningCount": 0,
            "error": "DSH 桌面端尚未连接"
        }));
    }
    match tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_activity()).await {
        Ok(Ok(sessions)) => {
            let running_count = sessions.iter().filter(|s| s.active).count();
            Json(json!({
                "ok": true,
                "connected": true,
                "sessions": sessions,
                "archivedSessionIds": st.dsh_bridge.archived_session_ids().await,
                "runningCount": running_count
            }))
        }
        Ok(Err(err)) => Json(json!({
            "ok": false,
            "connected": true,
            "sessions": [],
            "runningCount": 0,
            "error": err
        })),
        Err(_) => Json(json!({
            "ok": false,
            "connected": true,
            "sessions": [],
            "runningCount": 0,
            "error": "查询 DSH 桌面端会话列表超时"
        })),
    }
}

async fn post_dsh_disconnect(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    st.dsh_bridge.disconnect().await;
    st.refresh_dsh_status_and_broadcast().await;
    Json(json!({ "ok": true, "dshBridge": st.build_dsh_bridge_status().await }))
}

async fn put_config(
    State(st): State<Arc<BackendState>>,
    Json(payload): Json<ConfigUpdatePayload>,
) -> impl IntoResponse {
    let prev = st.config.read().await.clone();

    let next_api_key = payload
        .model
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prev.model.api_key.clone());

    let next_wecom_secret = payload
        .wecom
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| prev.wecom.secret.clone());

    // Anti-foolproof atomic probe when a new API key is explicitly submitted
    if let Some(new_key) = payload
        .model
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let probe = probe_model(
            &payload.model.provider,
            &payload.model.base_url,
            &payload.model.model_name,
            new_key,
        )
        .await;
        if !probe.ok {
            return Json(json!({
                "ok": false,
                "message": format!("探活校验未通过，已自动回滚至上一可用版本：{}", probe.message)
            }));
        }
        *st.model_latency_ms.write().await = Some(probe.latency_ms);
    }

    let next_bridge_port = if payload.tools.dsh_bridge_port == 0 {
        3091
    } else {
        payload.tools.dsh_bridge_port
    };
    let next_bridge_token = payload.tools.dsh_bridge_token.trim().to_string();

    if payload.wecom.share_desktop && matches!(payload.wecom.allowed_user_id.trim(), "" | "*") {
        return Json(json!({"ok":false,"message":"跨端共享需要指定唯一的企微 UserID。"}));
    }
    let next_cfg = StoredConfig {
        is_configured: true,
        model: StoredModelConfig {
            provider: payload.model.provider,
            base_url: payload.model.base_url,
            model_name: payload.model.model_name,
            api_key: next_api_key,
        },
        wecom: StoredWeComConfig {
            enabled: payload.wecom.enabled,
            share_desktop: payload.wecom.share_desktop,
            bot_id: payload.wecom.bot_id.trim().to_owned(),
            secret: next_wecom_secret,
            allowed_user_id: match payload.wecom.allowed_user_id.trim() {
                "" => "*".into(),
                id => id.to_owned(),
            },
        },
        tools: ToolsConfig {
            default_worker: WorkerKind::Dsh,
            default_repo_root: payload.tools.default_repo_root,
            dsh_bridge_port: next_bridge_port,
            dsh_bridge_token: next_bridge_token.clone(),
        },
        safety: payload.safety,
    };

    let bridge_changed = prev.tools.dsh_bridge_port != next_cfg.tools.dsh_bridge_port
        || prev.tools.dsh_bridge_token != next_cfg.tools.dsh_bridge_token;

    match st.save_config_atomic(next_cfg.clone()).await {
        Ok(()) => {
            if bridge_changed {
                sync_dsh_bridge_file_config(next_bridge_port, &next_bridge_token);
                if prev.tools.dsh_bridge_port != next_bridge_port && next_bridge_port != 8787 {
                    let st_bg = Arc::clone(&st);
                    tokio::spawn(async move {
                        start_dsh_bridge_listener(st_bg, next_bridge_port).await;
                    });
                }
            }
            st.refresh_dsh_status_and_broadcast().await;
            Json(json!({
                "ok": true,
                "config": next_cfg.to_masked(),
                "message": "配置探活通过，已安全持久化并热生效。"
            }))
        }
        Err(err) => Json(json!({
            "ok": false,
            "message": err
        })),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestModelBody {
    provider: String,
    base_url: String,
    model_name: String,
    api_key: Option<String>,
}

async fn post_test_model(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<TestModelBody>,
) -> impl IntoResponse {
    let stored_key = st.config.read().await.model.api_key.clone();
    let effective_key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(stored_key);

    let res: ConnectivityTestResult =
        probe_model(&body.provider, &body.base_url, &body.model_name, &effective_key).await;
    if res.ok {
        *st.model_latency_ms.write().await = Some(res.latency_ms);
        let health = st.build_health().await;
        let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
    }
    Json(res)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestWeComBody {
    bot_id: String,
    secret: Option<String>,
}

async fn post_test_wecom(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<TestWeComBody>,
) -> impl IntoResponse {
    let saved = st.config.read().await.wecom.clone();
    let effective_secret = body
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| saved.secret.clone());

    // A second subscription can displace the bot that is already receiving messages.
    if saved.enabled && saved.bot_id == body.bot_id.trim() && saved.secret == effective_secret {
        if let Some(latency_ms) = *st.wecom_latency_ms.read().await {
            return Json(ConnectivityTestResult {
                ok: true,
                latency_ms,
                message: "机器人已连接".into(),
                fix_hint: None,
            });
        }
    }
    Json(probe_wecom(&body.bot_id, &effective_secret).await)
}

async fn post_scan_tools(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    let cfg = st.config.read().await.clone();
    let scans = scan_dsh_desktop_tool(&st.dsh_bridge, &cfg).await;
    *st.tool_scans.write().await = scans.clone();
    st.push_log("INFO chaobot::tools — 已刷新 DSH 桌面端桥接状态")
        .await;
    let health = st.build_health().await;
    let dsh_bridge = st.build_dsh_bridge_status().await;
    let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
    let _ = st
        .events_tx
        .send(WsServerEvent::DshBridgeUpdate { dsh_bridge });
    Json(scans)
}

async fn post_daemon_restart(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    st.refresh_dsh_status_and_broadcast().await;
    st.push_log("INFO chaobot::daemon — 本机服务与 DSH 桌面端桥接状态已刷新")
        .await;
    Json(json!({ "ok": true, "message": "本机服务已刷新就绪" }))
}

async fn get_daemon_logs(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    let logs = st.state.read().await.daemon_logs.clone();
    Json(logs)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SendMessageBody {
    dsh_options: Option<DshOptions>,
    #[serde(default)]
    stream: bool,
    content: String,
    worker: Option<WorkerKind>,
    repo_root: Option<String>,
    force_dispatch: Option<bool>,
}

#[derive(Debug, Clone)]
pub(super) struct MasterMessageInput {
    pub content: String,
    pub source: &'static str, // "desktop" | "wecom"
    pub repo_root: Option<String>,
    pub force_dispatch: bool,
    pub dsh_options: Option<DshOptions>,
    pub worker: Option<WorkerKind>,
}

#[derive(Debug, Clone)]
pub(super) struct MasterMessageOutcome {
    pub reply: String,
    pub intercepted: bool,
    pub dispatched_task_ids: Vec<String>,
    pub task: Option<WorkerTask>,
    pub outbound_files: Vec<std::path::PathBuf>,
}

impl MasterMessageOutcome {
    #[cfg(test)]
    pub(super) fn dispatched_task_id(&self) -> Option<&str> {
        self.dispatched_task_ids.last().map(String::as_str)
    }

    fn text(reply: String) -> Self {
        Self {
            reply,
            intercepted: false,
            dispatched_task_ids: Vec::new(),
            task: None,
            outbound_files: Vec::new(),
        }
    }
}

async fn clarify_dispatch(st: &Arc<BackendState>, reply: String) -> MasterMessageOutcome {
    clarify_dispatch_from(st, reply, "desktop").await
}

async fn clarify_dispatch_from(
    st: &Arc<BackendState>,
    reply: String,
    source: &'static str,
) -> MasterMessageOutcome {
    let mut msg = ChatMessage::assistant("chaobot", reply.clone());
    msg.source = Some(source.into());
    st.append_message(msg).await;
    MasterMessageOutcome::text(reply)
}

pub(super) async fn handle_master_message(
    st: Arc<BackendState>,
    input: MasterMessageInput,
) -> MasterMessageOutcome {
    let key = if input.source == "wecom" {
        routing::CONVERSATION
            .try_with(Clone::clone)
            .unwrap_or_else(|_| "master/wecom".into())
    } else {
        st.config.read().await.wecom.desktop_scope()
    };
    routing::CONVERSATION
        .scope(key, async {
            match accept_master_message(&st, &input).await {
                Ok(id) => run_master_message(st, input, id, false).await,
                Err(err) => MasterMessageOutcome::text(err),
            }
        })
        .await
}

async fn accept_master_message(
    st: &BackendState,
    input: &MasterMessageInput,
) -> Result<String, String> {
    let content = input.content.trim();
    if content.is_empty() {
        return Err("消息内容不能为空。".into());
    }
    let now = Utc::now().to_rfc3339();
    let user_msg_id = format!("u-{}", Uuid::new_v4().simple());
    st.save_message(ChatMessage {
        id: user_msg_id.clone(),
        session_id: "chaobot".into(),
        role: "user".into(),
        source: Some(input.source.into()),
        content: content.to_owned(),
        thinking: None,
        created_at: now,
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await?;
    Ok(user_msg_id)
}

async fn run_master_message(
    st: Arc<BackendState>,
    input: MasterMessageInput,
    user_msg_id: String,
    stream: bool,
) -> MasterMessageOutcome {
    let content = input.content.trim().to_string();
    let cfg = st.config.read().await.clone();
    let command = if input.force_dispatch {
        Some(Command::Dispatch)
    } else {
        routing::command(&content)
    };
    if input.worker == Some(WorkerKind::Codex) {
        return clarify_dispatch_from(&st, "还未派单。当前只支持 DSH。".into(), input.source).await;
    }
    match confirm::answer(&st, &input).await {
        Ok(Some(outcome)) => return outcome,
        Err(note) => return clarify_dispatch_from(&st, note, input.source).await,
        Ok(None) => {}
    }
    if matches!(command, Some(Command::Cancel)) {
        remember(&st, None).await;
        return clarify_dispatch_from(&st, "已取消待确认的请求，未发起新任务。".into(), input.source)
            .await;
    }
    let read_only =
        !matches!(command, None | Some(Command::Dispatch)) || routing::non_execution(&content);
    if !read_only && cfg.safety.require_high_risk_approval {
        if let RiskAssessment::HighRisk { category, .. } = assess_input(&content) {
            if cfg.safety.high_risk_actions.contains(&category) {
                let spaces = st.dsh_bridge.workspaces_snapshot().await;
                let target_repo = match targets::explicit_workspace(
                    &spaces,
                    &content,
                    input.repo_root.as_deref(),
                ) {
                    Some(w) => w.path.clone(),
                    None if spaces.is_empty()
                        && input.source == "desktop"
                        && input
                            .repo_root
                            .as_deref()
                            .is_some_and(|p| std::path::Path::new(p).is_absolute()) =>
                    {
                        input.repo_root.clone().unwrap()
                    }
                    None => {
                        return clarify_dispatch(&st, "尚未提交审批。请指定唯一的工作目录。".into())
                            .await
                    }
                };
                if let Some(msg) = maybe_intercept_high_risk(
                    &st,
                    &cfg,
                    "chaobot",
                    &content,
                    Some(&target_repo),
                    None,
                )
                .await
                {
                    return MasterMessageOutcome {
                        reply: msg,
                        intercepted: true,
                        dispatched_task_ids: Vec::new(),
                        task: None,
                        outbound_files: Vec::new(),
                    };
                }
            }
        }
    }

    let reply = match command {
        Some(Command::Workspaces) => build_workspaces_reply(&st).await,
        Some(Command::Sessions(hint, running)) => {
            let list = st.dsh_bridge.workspaces_snapshot().await;
            if let Some(hint) = hint {
                let next = match_workspace(&list, hint).map(|w| Focus::workspace(w));
                remember(&st, next).await;
            }
            if running {
                build_running_sessions_reply(&st, hint).await
            } else {
                build_all_sessions_reply(&st, hint).await
            }
        }
        Some(Command::Options) => build_dsh_options_reply(&st, None).await,
        Some(Command::Status) => build_dsh_status_reply(&st).await,
        Some(Command::Transcript(id)) => match read_named_session(&st, None, id).await {
            Ok((text, focus)) => {
                remember(&st, focus).await;
                text
            }
            Err(reason) => {
                remember(&st, None).await;
                reason
            }
        },
        Some(Command::Confirm | Command::Cancel) => unreachable!(),
        Some(Command::Dispatch) => return dispatch_command(&st, &input).await,
        None => {
            if cfg.model.api_key.trim().is_empty() {
                return clarify_dispatch(&st, "还未派单。请先在设置中配置主控模型。".into()).await;
            }
            let mut targets = Targets::load(&st, &content, &user_msg_id).await;
            if let Some(repo) = input.repo_root.as_deref() {
                if !targets
                    .next
                    .as_ref()
                    .is_some_and(|f| super::dsh_bridge::same_path(&f.path, repo))
                {
                    targets.next = None;
                }
            }
            let live_context = targets.prompt();
            return match run_agent(
                &cfg,
                super::llm::SupervisorTurn {
                    state: &st,
                    source: input.source,
                    id: &user_msg_id,
                    stream,
                    targets: Some(&targets),
                },
                &content,
                &live_context,
            )
            .await
            {
                Ok(reply) => {
                    let mut msg = ChatMessage::assistant("chaobot", reply.content.clone());
                    msg.source = Some(input.source.into());
                    msg.thinking = reply.thinking;
                    if let Err(err) = st.finish_turn(&user_msg_id, msg).await {
                        return MasterMessageOutcome::text(err);
                    }
                    if reply.dispatched_task_ids.is_empty()
                        && !reply.intercepted
                        && !routing::denied(&content)
                    {
                        remember(&st, targets.next.clone()).await;
                    }
                    let scope = routing::scope();
                    let store = st.session_store.clone();
                    let owner = Arc::downgrade(&st);
                    let cfg_compact = cfg.clone();
                    tokio::spawn(async move {
                        if let zeroclaw_session::CompactionOutcome::Compacted {
                            dropped_messages,
                            tokens_before,
                            tokens_after,
                        } = maybe_compact_master_session(&cfg_compact, &store, &scope).await
                        {
                            let Some(st_compact) = owner.upgrade() else {
                                return;
                            };
                            st_compact
                                .push_log(format!(
                                    "INFO chaobot::session — ZeroClaw 会话压缩完成：归档 {dropped_messages} 条消息 ({tokens_before} -> {tokens_after} tokens)"
                                ))
                                .await;
                        }
                    });
                    MasterMessageOutcome {
                        reply: reply.content,
                        intercepted: reply.intercepted,
                        dispatched_task_ids: reply.dispatched_task_ids,
                        task: None,
                        outbound_files: reply.outbound_files,
                    }
                }
                Err(err_msg) => {
                    if let Err(err) = st
                        .finish_turn(
                            &user_msg_id,
                            ChatMessage {
                                id: format!("e-{}", Uuid::new_v4().simple()),
                                session_id: "chaobot".into(),
                                role: "system".into(),
                                source: None,
                                content: String::new(),
                                thinking: None,
                                created_at: Utc::now().to_rfc3339(),
                                streaming: None,
                                steps: None,
                                dispatch_task_id: None,
                                approval_id: None,
                                error_card: Some(InlineErrorCardData {
                                    id: format!("ec-{}", Uuid::new_v4().simple()),
                                    title: "主控大模型暂不可用".into(),
                                    reason: err_msg.clone(),
                                    fix_label: "前往配置大模型".into(),
                                    fix_tab: "model".into(),
                                }),
                            },
                        )
                        .await
                    {
                        return MasterMessageOutcome::text(err);
                    }
                    MasterMessageOutcome::text(err_msg)
                }
            };
        }
    };
    let mut msg = ChatMessage::assistant("chaobot", reply.clone());
    msg.source = Some(input.source.into());
    st.append_message(msg).await;
    MasterMessageOutcome::text(reply)
}

pub(super) async fn post_session_message(
    State(st): State<Arc<BackendState>>,
    Path(session_id): Path<String>,
    Json(body): Json<SendMessageBody>,
) -> Response {
    if session_id != "chaobot" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "message": "桌面端仅支持在 ChaoBot 主对话发送消息，具体会话操作请在 DSH 桌面端进行。"
            })),
        )
            .into_response();
    }
    let content = body.content.trim().to_string();
    if content.is_empty() {
        return Json(json!({ "ok": false, "message": "消息内容不能为空" })).into_response();
    }

    // Master ChaoBot chat runs through the unified pipeline shared with WeCom.
    // Spawn in background so the HTTP response returns immediately without blocking the UI.
    let input = MasterMessageInput {
        content,
        source: "desktop",
        repo_root: body.repo_root,
        force_dispatch: body.force_dispatch.unwrap_or(false),
        worker: body.worker,
        dsh_options: body.dsh_options,
    };
    let guard = st.desktop_turn.clone().lock_owned().await;
    let scope = st.config.read().await.wecom.desktop_scope();
    let id = match routing::CONVERSATION
        .scope(scope.clone(), accept_master_message(&st, &input))
        .await
    {
        Ok(id) => id,
        Err(err) => return Json(json!({"ok":false, "message":err})).into_response(),
    };
    tokio::spawn(async move {
        let _guard = guard;
        routing::CONVERSATION
            .scope(scope, run_master_message(st, input, id, body.stream))
            .await
    });
    Json(json!({ "ok": true })).into_response()
}

pub(super) async fn continue_dsh_task(
    st: &Arc<BackendState>,
    session_id: &str,
    content: String,
    source: &'static str,
    options: Option<DshOptions>,
) -> MasterMessageOutcome {
    let reject = |reason: String| async move {
        if source == "desktop" {
            MasterMessageOutcome::text(reason)
        } else {
            clarify_dispatch(st, reason).await
        }
    };
    let archived = st.dsh_bridge.archived_session_ids().await;
    let task = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| {
            t.id == session_id
                && t.worker == WorkerKind::Dsh
                && !t.archived
                && !t
                    .native_session_id
                    .as_ref()
                    .is_some_and(|id| archived.contains(id))
        })
        .cloned();
    let Some(mut task) = task else {
        return reject("会话已归档或不存在，请重新派单。".into()).await;
    };
    if let Err(err) = task.check_start() {
        return reject(err).await;
    }
    if source == "desktop" && st.state.read().await.master_scopes.get(session_id)
        .is_some_and(|owner|owner.starts_with("master/paired/") && owner != &routing::scope())
    {
        return reject("此任务属于另一个绑定的私聊，请在原账号继续。".into()).await;
    }
    if task.status == TaskStatus::Paused && !task.attempt_id.starts_with("apr-") {
        return reject(format!(
            "任务 {} 尚未结束，未重复派单。{}",
            task.id, task.last_output_preview
        ))
        .await;
    }
    let mut binding = None;
    if source == "wecom" {
        let scope = routing::scope();
        let state = st.state.read().await;
        let focus = state.focus.get(&scope).filter(|_| state.master_scopes.get(session_id)==Some(&scope)).cloned();
        drop(state);
        let conn = st.dsh_bridge.connection().await;
        if let (Some(f), Some(c)) = (focus, conn) {
            if f.task.as_deref() == Some(session_id) && f.session.as_ref().is_none_or(|s| Some(s)==task.native_session_id.as_ref())
                && super::dsh_bridge::same_path(&f.path, &task.repo_root)
            {
                binding = Some((c.id, f));
            }
        }
    }
    if task
        .native_session_id
        .as_deref()
        .is_none_or(|id| id.trim().is_empty() || id.starts_with("dsh_t-"))
        || (source == "wecom" && binding.is_none())
    {
        return reject("未能连接原会话。请检查 DSH 桌面端和桥接，未新建任务。".into()).await;
    }
    let now = Utc::now().to_rfc3339();
    let user = ChatMessage {
        id: format!("u-{}", Uuid::new_v4().simple()),
        session_id: session_id.to_owned(),
        role: "user".into(),
        source: Some(source.into()),
        content: content.clone(),
        thinking: None,
        created_at: now,
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    };

    let cfg = st.config.read().await.clone();
    if let Some(reply) =
        maybe_intercept_high_risk(st, &cfg, session_id, &content, None, Some(&user)).await
    {
        return MasterMessageOutcome {
            reply,
            intercepted: true,
            dispatched_task_ids: Vec::new(),
            task: None,
            outbound_files: vec![],
        };
    }
    let deliver_files =
        source == "wecom" && crate::backend::routing::wants_wecom_file_delivery(&content);
    if deliver_files && cfg.wecom.shared_scope().is_some_and(|s|s != routing::scope()) {
        return reject("请在已绑定的企微私聊中请求文件。".into()).await;
    }
    let polished = polish_dsh_prompt(&content, Some(&task.title), deliver_files);
    let previous = task.attempt_id.clone();
    task.begin_attempt();
    task.last_prompt = polished.clone();
    task.deliver_files_to_wecom = deliver_files;
    task.last_output_preview = "正在 DSH 桌面端继续执行…".into();
    let reply = format!(
        "已续接并登记任务 `{}` · 工作区 `{}`：本机已受理，正在等待 DSH 确认。完成后会在这里汇报。",
        task.id, task.project_name
    );
    let mut ack = ChatMessage::assistant(
        "chaobot",
        format!(
            "任务 `{}` · 工作区 `{}`（续接原会话）：本机已登记，正在等待 DSH 受理。",
            task.id, task.project_name
        ),
    );
    ack.id = format!("ack-{}", Uuid::new_v4().simple());
    ack.source = Some(source.into());
    ack.dispatch_task_id = Some(task.id.clone());
    if let Err(err) = st
        .commit(|state, events| {
            state.check_session(task.native_session_id.as_deref(), &task.id)?;
            let current = state
                .tasks
                .iter_mut()
                .find(|t| t.id == task.id && t.attempt_id == previous)
                .ok_or("任务已更新，未重复派单。")?;
            current.check_start()?;
            *current = task.clone();
            state.record_message(user, events);
            state.record_message(ack, events);
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            Ok(())
        })
        .await
    {
        return reject(err).await;
    }
    start_worker(st.clone(), task.clone(), polished, options, binding);
    MasterMessageOutcome {
        reply,
        intercepted: false,
        dispatched_task_ids: vec![session_id.to_owned()],
        task: Some(task),
        outbound_files: vec![],
    }
}

fn normalize_workspace_key(raw: &str) -> String {
    raw.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn workspace_basename(path: &str) -> String {
    path.split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn match_workspace<'a>(
    workspaces: &'a [DshWorkspaceInfo],
    hint: &str,
) -> Option<&'a DshWorkspaceInfo> {
    let h = normalize_workspace_key(hint);
    if h.is_empty() {
        return None;
    }
    let mut direct = workspaces
        .iter()
        .filter(|w| normalize_workspace_key(&w.path) == h || normalize_workspace_key(&w.id) == h);
    if let Some(ws) = direct.next() {
        return direct.next().is_none().then_some(ws);
    }
    if h.contains('/') {
        return None;
    }
    let mut exact = workspaces
        .iter()
        .filter(|w| normalize_workspace_key(&w.name) == h || workspace_basename(&w.path) == h);
    if let Some(ws) = exact.next() {
        return exact.next().is_none().then_some(ws);
    }
    None
}

fn contains_workspace_token(lower_text: &str, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(rel) = lower_text[start..].find(token) {
        let idx = start + rel;
        let end = idx + token.len();
        let is_ascii_tok = token.is_ascii();
        if !is_ascii_tok {
            return true;
        }
        let left_ok = lower_text[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && !"-_./\\".contains(c));
        let right_ok = lower_text[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && !"-_./\\".contains(c));
        if left_ok && right_ok {
            return true;
        }
        start = end;
    }
    false
}

#[test]
fn full_path_beats_ambiguous_folder_names_when_dispatching() {
    let dirs = ["C:/North/Downloads", "D:/South/Downloads"]
        .map(|p| DshWorkspaceInfo::from_path(p.into(), "Downloads".into(), p.into()));
    let select = |hint| match_workspace(&dirs, hint).map(|w| &w.path).ok_or(());
    assert_eq!(
        select("d:\\South\\Downloads\\").unwrap(),
        "D:/South/Downloads"
    );
    assert!(select("Downloads").is_err());
    assert!(select("E:/missing/Downloads").is_err());
}

fn session_in_workspace(s: &DshSessionSummary, ws: &DshWorkspaceInfo) -> bool {
    let Some(cwd) = s.directory() else {
        return false;
    };
    let cwd_norm = normalize_workspace_key(cwd);
    let ws_norm = normalize_workspace_key(&ws.path);
    !ws_norm.is_empty() && cwd_norm == ws_norm
}

/// Merge explicitly synced DSH workspaces with unique working directories discovered from
/// live/recent DSH main sessions so directories like `E:\wangzi` remain visible and addressable
/// even when `workspace/follow` has not synced any workspace entries.
pub(super) async fn effective_workspaces(
    st: &BackendState,
) -> (Vec<DshWorkspaceInfo>, Vec<DshSessionSummary>) {
    live_workspaces(st)
        .await
        .unwrap_or((st.dsh_bridge.workspaces_snapshot().await, vec![]))
}

// Native ids can also be supplied directly by the model, bypassing task ids.
// Filter the catalogue before both prompting and resolving an explicit read.
async fn visible_sessions(st: &BackendState) -> Result<Vec<DshSessionSummary>,String> {
    let mut list = st.dsh_bridge.session_activity().await?;
    let scope = routing::scope();
    let state = st.state.read().await;
    list.retain(|s| {
        !state.tasks.iter().any(|task| {
            task.native_session_id.as_ref().is_some_and(|id| id == &s.id || Some(id)==s.parent_session_id.as_ref())
                && state.master_scopes.get(&task.id).is_some_and(|owner|owner != &scope)
        })
    });
    Ok(list)
}

async fn live_workspaces(
    st: &BackendState,
) -> Result<(Vec<DshWorkspaceInfo>, Vec<DshSessionSummary>), String> {
    let mut workspaces = st.dsh_bridge.workspaces_snapshot().await;
    let mut seen: std::collections::HashSet<String> = workspaces
        .iter()
        .map(|w| normalize_workspace_key(&w.path))
        .filter(|k| !k.is_empty())
        .collect();

    let mut sessions =
        tokio::time::timeout(Duration::from_secs(4), visible_sessions(st))
            .await
            .map_err(|_| "核验 DSH 会话超时。")??
            .into_iter()
            .filter(|s| !s.is_subagent)
            .collect::<Vec<_>>();
    sessions.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });

    for s in &sessions {
        let Some(cwd) = s.directory().map(str::trim).filter(|c| !c.is_empty()) else {
            continue;
        };
        let key = normalize_workspace_key(cwd);
        if key.is_empty() || !seen.insert(key.clone()) {
            continue;
        }
        let name = cwd
            .split(['/', '\\'])
            .rfind(|seg| !seg.is_empty())
            .unwrap_or(cwd)
            .to_string();
        workspaces.push(DshWorkspaceInfo::from_path(
            format!("cwd:{key}"),
            name,
            cwd.to_string(),
        ));
    }

    Ok((workspaces, sessions))
}

async fn resolve_dsh_session<'a>(
    st: &BackendState,
    workspaces: &[DshWorkspaceInfo],
    sessions: &'a [DshSessionSummary],
    workspace_hint: Option<&str>,
    hint: &str,
) -> Option<&'a DshSessionSummary> {
    let hint = hint.trim();
    if hint.is_empty() {
        return None;
    }
    let workspace = match workspace_hint {
        Some(h) => Some(match_workspace(workspaces, h)?),
        None => None,
    };
    let state = st.state.read().await;
    let task = state.tasks.iter().find(|t| t.id.eq_ignore_ascii_case(hint));
    let id = if let Some(t) = task {
        if t.archived || state.master_scopes.get(&t.id) != Some(&routing::scope()) {
            return None;
        }
        t.native_session_id.as_deref()?
    } else {
        hint
    };
    let mut pool = sessions
        .iter()
        .filter(|s| workspace.is_none_or(|w| session_in_workspace(s, w)));
    let mut exact = pool.clone().filter(|s| s.id == id);
    if let Some(s) = exact.next() {
        return exact.next().is_none().then_some(s);
    }
    if task.is_some() {
        return None;
    }
    let first = pool.find(|s| s.title.eq_ignore_ascii_case(hint))?;
    (!pool.any(|s| s.title.eq_ignore_ascii_case(hint))).then_some(first)
}

// Only /read or a verified request to resume a specific title can bind a read.
async fn read_named_session(
    st: &BackendState,
    workspace_hint: Option<&str>,
    hint: &str,
) -> Result<(String, Option<Focus>), String> {
    let conn = st
        .dsh_bridge
        .connection()
        .await
        .ok_or("DSH 桌面端未连接。")?;
    let (workspaces, sessions) = live_workspaces(st).await?;
    let session = resolve_dsh_session(st, &workspaces, &sessions, workspace_hint, hint)
        .await
        .ok_or("未找到唯一的可用会话，请确认完整路径和会话 ID。")?;
    let transcript = tokio::time::timeout(
        Duration::from_secs(8),
        st.dsh_bridge.transcript(&session.id),
    )
    .await
    .map_err(|_| "读取 DSH 对话超时。")??;
    if st
        .dsh_bridge
        .connection()
        .await
        .is_none_or(|c| c.id != conn.id)
        || st
            .dsh_bridge
            .archived_session_ids()
            .await
            .contains(&session.id)
    {
        return Err("连接或会话状态已变化，请重新读取。".into());
    }
    let mut owners = workspaces
        .iter()
        .filter(|w| session_in_workspace(session, w));
    let focus = owners
        .next()
        .filter(|_| owners.next().is_none())
        .map(|w| Focus {
            session: Some(session.id.clone()),
            ..Focus::workspace(w)
        });
    let dir = session.directory().unwrap_or("未指定目录");
    let text = format!(
        "### {}\n\n会话：`{}`\n目录：`{dir}`\n\n{transcript}",
        session.title, session.id
    );
    Ok((text, focus))
}

#[cfg(test)]
pub(super) async fn read_transcript(st: &BackendState, query: &str) -> Result<String, String> {
    let mut list = st.dsh_bridge.session_list(usize::MAX).await?;
    list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let selected = if query.is_empty() {
        list.first()
    } else if let Some(exact) = list.iter().find(|s| s.id.eq_ignore_ascii_case(query)) {
        Some(exact)
    } else {
        let mut matches = list
            .iter()
            .filter(|s| s.title.to_ascii_lowercase().contains(query));
        let first = matches.next();
        if matches.next().is_some() {
            return Err("匹配到多个会话，请从侧栏选择具体对话。".into());
        }
        first
    }
    .ok_or("没有找到对应会话，请刷新侧栏中的 DSH 对话。")?;
    let transcript = st.dsh_bridge.transcript(&selected.id).await?;
    Ok(format!("### {}\n\n{}", selected.title, transcript))
}

fn session_matches_workspace_hint(
    s: &DshSessionSummary,
    matched_ws: Option<&DshWorkspaceInfo>,
    hint: &str,
) -> bool {
    if let Some(ws) = matched_ws {
        return session_in_workspace(s, ws);
    }
    let h = normalize_workspace_key(hint);
    if h.is_empty() {
        return true;
    }
    s.directory().is_some_and(|cwd| {
        let norm = normalize_workspace_key(cwd);
        norm == h || workspace_basename(cwd) == h
    })
}

async fn build_running_sessions_reply(st: &Arc<BackendState>, workspace_hint: Option<&str>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return format!(
            "当前 **DSH 桌面端尚未连接**，暂时无法读取 DSH Desktop 里的运行会话。\n\n\
            连接方式：\n\
            1. 打开本机 **DSH Desktop**，在左侧 **「插件 → 添加插件」** 中安装本地目录 `{}` 并启用。\n\
            2. 插件会自动连接 `{}`，连上后你再问一次即可实时查看全部运行中的会话。",
            status.plugin_path_hint, status.bridge_url
        );
    }

    let hint = workspace_hint.map(str::trim).filter(|s| !s.is_empty());
    let synced_workspaces = st.dsh_bridge.workspaces_snapshot().await;
    let matched_ws = hint.and_then(|h| match_workspace(&synced_workspaces, h));

    match tokio::time::timeout(Duration::from_secs(6), visible_sessions(st)).await {
        Ok(Ok(all_sessions)) => {
            let main_pool: Vec<&DshSessionSummary> = all_sessions
                .iter()
                .filter(|s| {
                    !s.is_subagent
                        && hint.is_none_or(|h| session_matches_workspace_hint(s, matched_ws, h))
                })
                .collect();
            let running: Vec<&DshSessionSummary> =
                main_pool.iter().copied().filter(|s| s.active).collect();
            let running_subagents: Vec<&DshSessionSummary> = all_sessions
                .iter()
                .filter(|s| {
                    s.active
                        && s.is_subagent
                        && (hint.is_none()
                            || running.iter().any(|p| Some(p.id.as_str()) == s.parent_session_id.as_deref()))
                })
                .collect();

            let scope_label = hint
                .map(|h| format!("目录 `{}` 下", matched_ws.map_or(h, |w| w.name.as_str())))
                .unwrap_or_else(|| "当前 DSH 桌面端".to_string());

            if running.is_empty() && running_subagents.is_empty() {
                let total_main = main_pool.len();
                let mut msg = format!(
                    "{scope_label}**没有正在运行中的会话**（已连接，共发现 {total_main} 个空闲/历史会话）。"
                );
                let recent: Vec<&DshSessionSummary> = main_pool.into_iter().take(5).collect();
                if !recent.is_empty() {
                    msg.push_str("\n\n最近会话：\n");
                    for s in recent {
                        let cwd = s.directory().unwrap_or("未指定目录");
                        msg.push_str(&format!("- **{}** (`{}`) · `{}`\n", s.title, s.id, cwd));
                    }
                }
                return msg;
            }

            let mut out = format!(
                "{scope_label}共有 **{}** 个运行中的会话{}：\n\n",
                running.len(),
                if running_subagents.is_empty() {
                    String::new()
                } else {
                    format!("（另含 {} 个运行中的子任务）", running_subagents.len())
                }
            );
            for s in &running {
                let cwd = s.directory().unwrap_or("未指定目录");
                out.push_str(&format!("- 🟢 **{}** (`{}`)\n  - 目录：`{}`\n", s.title, s.id, cwd));
                let children: Vec<&&DshSessionSummary> = running_subagents
                    .iter()
                    .filter(|c| c.parent_session_id.as_deref() == Some(s.id.as_str()))
                    .collect();
                if !children.is_empty() {
                    let names: Vec<&str> = children.iter().map(|c| c.title.as_str()).collect();
                    out.push_str(&format!("  - 协作子任务：{}\n", names.join("、")));
                }
            }
            for orphan in running_subagents
                .iter()
                .filter(|c| !running.iter().any(|p| Some(p.id.as_str()) == c.parent_session_id.as_deref()))
            {
                out.push_str(&format!("- 🟢 子任务 **{}** (`{}`)\n", orphan.title, orphan.id));
            }
            out
        }
        Ok(Err(err)) => format!("查询 DSH 桌面端运行会话失败：{err}"),
        Err(_) => "查询 DSH 桌面端运行会话超时，请确认 DSH Desktop 是否处于响应状态。".into(),
    }
}

async fn build_all_sessions_reply(st: &Arc<BackendState>, workspace_hint: Option<&str>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return format!(
            "当前 **DSH 桌面端尚未连接**，无法列出历史会话。请在「设置 → DSH 桌面端」确认桥接插件已连入 `{}`。",
            status.bridge_url
        );
    }

    let hint = workspace_hint.map(str::trim).filter(|s| !s.is_empty());
    let (all_workspaces, all_sessions) = effective_workspaces(st).await;
    let matched_ws = hint.and_then(|h| match_workspace(&all_workspaces, h));
    if hint.is_some() && matched_ws.is_none(){return "工作目录不存在或名称重复，请提供完整路径。".into();}
    let filtered: Vec<&DshSessionSummary> = all_sessions
        .iter()
        .filter(|s| hint.is_none_or(|h| session_matches_workspace_hint(s, matched_ws, h)))
        .take(15)
        .collect();

    if filtered.is_empty() {
        if let Some(h) = hint {
            let mut out = format!("目录 `{h}` 下当前没有 DSH 会话。");
            if !all_workspaces.is_empty() {
                out.push_str("\n\n当前可用目录：\n");
                for ws in &all_workspaces {
                    out.push_str(&format!("- **{}** · `{}`\n", ws.name, ws.path));
                }
            }
            return out;
        }
        return "DSH 桌面端当前还没有任何会话记录。".into();
    }

    let mut out = if let Some(h) = hint {
        let label = matched_ws
            .map(|w| format!("`{}` (`{}`)", w.name, w.path))
            .unwrap_or_else(|| format!("`{h}`"));
        format!("目录 {label} 下共有 **{}** 个 DSH 会话：\n\n", filtered.len())
    } else {
        format!("DSH 桌面端最近 **{}** 个会话：\n\n", filtered.len())
    };
    out.push_str("可直接点名会话标题续跑，或输入「查看 DSH 对话 会话ID」读取正文。\n\n");
    for s in filtered {
        let badge = if s.active { "🟢 运行中" } else { "⚪ 空闲" };
        let cwd = s.directory().unwrap_or("未指定目录");
        out.push_str(&format!(
            "- {badge} **{}** (`{}`) · `{}`\n",
            s.title, s.id, cwd
        ));
    }
    out
}

fn format_dsh_options_summary(opts: &DshOptions) -> String {
    let mut parts = Vec::new();
    if let Some(m) = opts.model.as_deref() {
        let eff = opts
            .reasoning_effort
            .as_deref()
            .map(|e| format!("（推理强度 {e}）"))
            .unwrap_or_default();
        parts.push(format!("模型 `{m}`{eff}"));
    }
    if let Some(p) = opts.permission.as_deref() {
        parts.push(format!("权限 `{p}`"));
    }
    if let Some(enabled) = opts.agent_teams {
        parts.push(format!("智能体团队 `{}`", if enabled { "开启" } else { "关闭" }));
    }
    parts.join(" · ")
}

async fn build_dsh_options_reply(st: &Arc<BackendState>, session_hint: Option<&str>) -> String {
    let catalog = match st.dsh_bridge.fetch_options_catalog().await {
        Ok(c) => c,
        Err(err) => return err,
    };
    let mut out = String::from("DSH 桌面端当前可选配置如下：\n\n");

    if catalog.models.is_empty() {
        out.push_str("**模型**：暂未读取到可用模型列表。\n\n");
    } else {
        out.push_str(&format!(
            "**可用模型（共 {} 个）与推理强度**：\n",
            catalog.models.len()
        ));
        for m in catalog.models.iter().take(18) {
            let eff = if m.efforts.is_empty() {
                "默认".to_string()
            } else {
                m.efforts.join(" / ")
            };
            out.push_str(&format!("- `{}`（{}）· 推理强度：{eff}\n", m.id, m.group));
        }
        if catalog.models.len() > 18 {
            out.push_str(&format!(
                "- ……其余 {} 个模型可直接报名称匹配\n",
                catalog.models.len() - 18
            ));
        }
        out.push('\n');
    }

    if !catalog.permissions.is_empty() {
        out.push_str("**文件与执行权限预设**：\n");
        for p in &catalog.permissions {
            let desc = p
                .description
                .as_deref()
                .map(|d| format!(" — {d}"))
                .unwrap_or_default();
            out.push_str(&format!("- `{}`{desc}\n", p.value));
        }
        out.push('\n');
    }

    out.push_str("**智能体团队（Agent Teams）**：支持 `开启` / `关闭`。\n");

    if let Some(hint) = session_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let (workspaces, sessions) = effective_workspaces(st).await;
        if let Some(s) = resolve_dsh_session(st, &workspaces, &sessions, None, hint).await {
            let perm = s.permission_preset.as_deref().unwrap_or("默认");
            out.push_str(&format!(
                "\n当前会话「{}」（`{}`）权限预设：`{perm}`。\n",
                s.title, s.id
            ));
        }
    }

    out.push_str("\n你可以直接一句话设置并执行，例如：「继续调研本周末体育比赛，用 auto/gpt-6-luna 推理强度 high，权限 workspace-write，开启智能体团队，补充明天赛程」。");
    out
}

pub(super) struct ToolExecOutcome {
    pub resume_question: Option<Box<ResumeQuestion>>,
    pub text: String,
    pub summary: String,
    pub status: &'static str,
    pub intercepted: bool,
    pub dispatched_task_id: Option<String>,
    pub outbound_file: Option<std::path::PathBuf>,
}

impl ToolExecOutcome {
    fn text(text: String) -> Self {
        Self {
            resume_question: None,
            summary: "查询已返回".into(),
            status: "done",
            intercepted: false,
            text,
            dispatched_task_id: None,
            outbound_file: None,
        }
    }

    fn error(text: String) -> Self {
        Self {
            status: "error",
            summary: "未确认成功".into(),
            ..Self::text(text)
        }
    }
}

pub(super) async fn execute_supervisor_tool(
    st: &Arc<BackendState>,
    source: &'static str,
    name: &str,
    args: &Value,
    turn: Option<(&Targets, &str)>,
) -> ToolExecOutcome {
    use zeroclaw_api::{Memory as _, MemoryCategory};

    let opt_str = |k: &str| {
        args[k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    st.push_log(format!(
        "INFO chaobot::tool — 主控调用工具 `{name}` (source={source})"
    ))
    .await;

    let binding = if matches!(name, "dsh_dispatch_or_resume" | "dsh_configure_session") {
        let Some((targets, user)) = turn else {
            return ToolExecOutcome::error("缺少本轮用户授权。".into());
        };
        match targets.authorize(user, name, args) {
            Ok(targets::Authorization::Confirm(target)) => {
                if let Err(e) = targets.verify(st).await {
                    return ToolExecOutcome::error(e);
                }
                let Some(prompt) = opt_str("prompt") else {
                    return ToolExecOutcome::error("缺少优化后的任务指令 prompt，未生成方案。".into());
                };
                let cfg = st.config.read().await.clone();
                if let Some(msg) =
                    maybe_intercept_high_risk(st, &cfg, "chaobot", user, Some(&target.path), None)
                        .await
                {
                    return ToolExecOutcome {
                        status: "blocked",
                        summary: "高风险操作已拦截，未生成派单方案".into(),
                        intercepted: true,
                        ..ToolExecOutcome::text(msg)
                    };
                }
                if prompt != user {
                    if let Some(msg) = maybe_intercept_high_risk(
                        st,
                        &cfg,
                        "chaobot",
                        &prompt,
                        Some(&target.path),
                        None,
                    )
                    .await
                    {
                        return ToolExecOutcome {
                            status: "blocked",
                            summary: "优化后指令包含高风险操作，已拦截".into(),
                            intercepted: true,
                            ..ToolExecOutcome::text(msg)
                        };
                    }
                }
                let raw_opts = routing::options(args);
                let resolved_opts = if !raw_opts.is_empty() {
                    let catalog = match st.dsh_bridge.fetch_options_catalog().await {
                        Ok(c) => c,
                        Err(e) => return ToolExecOutcome::error(format!("还未派单。{e}")),
                    };
                    match catalog.resolve_options(
                        raw_opts.model.as_deref(),
                        raw_opts.reasoning_effort.as_deref(),
                        raw_opts.permission.as_deref(),
                        raw_opts.agent_teams,
                    ) {
                        Ok(o) => Some(o),
                        Err(e) => return ToolExecOutcome::error(format!("还未派单。{e}")),
                    }
                } else {
                    None
                };
                let deliver_files =
                    source == "wecom" && args["deliver_files_to_wecom"].as_bool().unwrap_or(false);
                let title = target
                    .session
                    .as_ref()
                    .and_then(|id| targets.sessions.iter().find(|s| &s.id == id))
                    .map(|s| s.title.as_str());
                let optimized = polish_dsh_prompt(&prompt, title, deliver_files);
                let plan_summary = opt_str("plan_summary").unwrap_or_else(|| {
                    let action = target
                        .session
                        .as_deref()
                        .map_or_else(|| "新建会话".into(), |sid| format!("续接会话 {sid}"));
                    format!("在 {} 执行{action}", target.path)
                });
                return match confirm::offer(
                    st,
                    user.to_owned(),
                    optimized,
                    plan_summary,
                    vec![target],
                    resolved_opts,
                    true,
                    deliver_files,
                )
                .await
                {
                    Ok(text) => ToolExecOutcome {
                        summary: "等待确认执行方案".into(),
                        status: "pending",
                        ..ToolExecOutcome::text(text)
                    },
                    Err(e) => ToolExecOutcome::error(e),
                };
            }
            Err(e) => return ToolExecOutcome::error(e),
            Ok(targets::Authorization::Execute) => {}
        }
        match targets.verify(st).await {
            Ok(v) => Some(v),
            Err(e) => return ToolExecOutcome::error(e),
        }
    } else {
        None
    };
    match name {
        "dsh_list_workspaces" => ToolExecOutcome::text(build_workspaces_reply(st).await),
        "dsh_list_sessions" => {
            let ws = opt_str("workspace");
            let running_only = args["running_only"].as_bool().unwrap_or(false);
            let text = if running_only {
                build_running_sessions_reply(st, ws.as_deref()).await
            } else {
                build_all_sessions_reply(st, ws.as_deref()).await
            };
            ToolExecOutcome::text(text)
        }
        "dsh_read_session" => {
            let session = opt_str("session");
            let ws = opt_str("workspace");
            let Some(id) = session.as_deref() else {
                return ToolExecOutcome::error("请指定要读取的会话 ID。".into());
            };
            let (text, focus) = match read_named_session(st, ws.as_deref(), id).await {
                Ok(read) => read,
                Err(err) => return ToolExecOutcome::error(err),
            };
            if let Some((targets, _)) = turn.filter(|(t, _)| t.needs_instruction()) {
                let question = match targets.resume_question(st, focus).await {
                    Ok(question) => question,
                    Err(err) => return ToolExecOutcome::error(err),
                };
                let prompt = format!(
                    "已定位到 `{}` 下的「{}」。请告诉我这次要让它继续做什么。",
                    question.focus.path, question.title
                );
                return ToolExecOutcome {
                    resume_question: Some(Box::new(question)),
                    ..ToolExecOutcome::text(prompt)
                };
            }
            ToolExecOutcome::text(text)
        }
        "chaobot_list_tasks" => ToolExecOutcome::text(build_tasks_summary_reply(st).await),
        "chaobot_stop_task" => {
            let Some(task_id) = opt_str("task_id") else {
                return ToolExecOutcome::error("请指定要取消的任务 ID（如 t-12）。".into());
            };
            let Some(attempt_id) = opt_str("attempt_id") else {
                return ToolExecOutcome::error("缺少当前执行轮次 attempt_id，未取消。请先查询任务状态。".into());
            };
            let Some((targets, user_text)) = turn else {
                return ToolExecOutcome::error("缺少本轮用户授权。".into());
            };
            stop_task_reply(st, &task_id, &attempt_id, user_text, targets.next.as_ref()).await
        }
        "dsh_list_options" => {
            let session = opt_str("session");
            ToolExecOutcome::text(build_dsh_options_reply(st, session.as_deref()).await)
        }
        "dsh_configure_session" => {
            let raw_opts = routing::options(args);
            if raw_opts.is_empty() {
                return ToolExecOutcome::error(
                    "未提供任何要修改的配置项（model / reasoning_effort / permission / agent_teams）。".into(),
                );
            }
            match apply_dsh_session_options_reply(st, binding.unwrap(), &raw_opts).await {
                Ok(text) => ToolExecOutcome {
                    summary: "DSH 已确认设置".into(),
                    ..ToolExecOutcome::text(text)
                },
                Err(err) => ToolExecOutcome::error(err),
            }
        }
        "dsh_dispatch_or_resume" => {
            ToolExecOutcome::error("所有新建和续接任务均须经过方案确认卡，未直接派发。".into())
        }
        "wecom_send_file" => {
            if source != "wecom" {
                return ToolExecOutcome::error("仅在企业微信对话中支持回传文件。".into());
            }
            if st.config.read().await.wecom.shared_scope().is_some_and(|s|s != routing::scope()) {
                return ToolExecOutcome::error("请在已绑定的企微私聊中请求文件。".into());
            }
            let Some(fp) = opt_str("file_path") else {
                return ToolExecOutcome::error("缺少 file_path 参数。".into());
            };
            if !turn.is_some_and(|(targets, text)| {
                (std::path::Path::new(&fp).is_absolute()
                    || targets
                        .next
                        .as_ref()
                        .is_some_and(|f| args["workspace"] == f.workspace && targets.named))
                    && text.contains(&fp)
                    && routing::wants_wecom_file_delivery(text)
                    && !routing::non_execution(text)
            }) {
                return ToolExecOutcome::error("请明确要发送的文件路径。".into());
            }
            let ws = opt_str("workspace");
            match resolve_local_file_for_wecom(st, &fp, ws.as_deref()).await {
                Ok(path) => ToolExecOutcome {
                    resume_question: None,
                    text: format!("已加入企业微信文件发送队列：{}", path.display()),
                    dispatched_task_id: None,
                    outbound_file: Some(path),
                    summary: "已选取文件，送达待确认".into(),
                    status: "done",
                    intercepted: false,
                },
                Err(err) => ToolExecOutcome::error(err),
            }
        }
        "memory_store" => {
            if !turn.is_some_and(|(_, text)| {
                !routing::non_execution(text)
                    && ["记住", "记录", "保存", "记下", "remember "]
                        .iter()
                        .any(|p| text.contains(p))
            }) {
                return ToolExecOutcome::error("未收到保存记忆的请求。".into());
            }
            let key = opt_str("key").unwrap_or_else(|| "note".into());
            let content = opt_str("content").unwrap_or_default();
            let cat = opt_str("category")
                .as_deref()
                .map(MemoryCategory::parse)
                .unwrap_or(MemoryCategory::Core);
            if !st.memory_durable {
                return ToolExecOutcome::error("记忆数据库不可用，未保存。".into());
            }
            match st
                .memory
                .store(&key, &content, cat, Some(&routing::scope()))
                .await
            {
                Ok(id) if !id.is_empty() => ToolExecOutcome {
                    summary: format!("已保存记忆 {id}"),
                    ..ToolExecOutcome::text(format!("已保存长期记忆 ({id})"))
                },
                Ok(_) => ToolExecOutcome::error("记忆内容为空，未保存。".into()),
                Err(e) => ToolExecOutcome::error(format!("保存记忆失败：{e}")),
            }
        }
        "memory_recall" => {
            let query = opt_str("query").unwrap_or_default();
            let limit = args["limit"].as_u64().unwrap_or(5) as usize;
            let text = match st
                .memory
                .recall(&query, limit, Some(&routing::scope()))
                .await
            {
                Ok(entries) if entries.is_empty() => "未检索到匹配的长期记忆。".into(),
                Ok(entries) => entries
                    .into_iter()
                    .map(|e| format!("- [{}] {}: {}", e.category.as_str(), e.key, e.content))
                    .collect::<Vec<_>>()
                    .join("\n"),
                Err(e) => return ToolExecOutcome::error(format!("检索记忆失败：{e}")),
            };
            ToolExecOutcome::text(text)
        }
        "session_search" => {
            let query = opt_str("query").unwrap_or_default();
            let limit = args["limit"].as_u64().unwrap_or(6) as usize;
            let text = match st
                .session_store
                .search(&query, Some(&routing::scope()), limit)
            {
                Ok(hits) if hits.is_empty() => "未检索到匹配的历史对话记录。".into(),
                Ok(hits) => hits
                    .into_iter()
                    .map(|h| {
                        let snippet: String = h.content.chars().take(160).collect();
                        format!(
                            "- [{} {}] {}",
                            h.session_id,
                            h.role,
                            snippet.replace('\n', " ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                Err(e) => return ToolExecOutcome::error(format!("检索历史对话失败：{e}")),
            };
            ToolExecOutcome::text(text)
        }
        other => ToolExecOutcome::error(format!("未知工具：{other}")),
    }
}

async fn apply_dsh_session_options_reply(
    st: &Arc<BackendState>,
    (focus, bridge): (&Focus, u64),
    raw_opts: &DshOptions,
) -> Result<String, String> {
    if !st.dsh_bridge.is_connected() {
        return Err("DSH 桌面端尚未连接，无法修改会话设置。".into());
    }
    let catalog = match st.dsh_bridge.fetch_options_catalog().await {
        Ok(c) => c,
        Err(err) => return Err(err),
    };
    let resolved_opts = match catalog.resolve_options(
        raw_opts.model.as_deref(),
        raw_opts.reasoning_effort.as_deref(),
        raw_opts.permission.as_deref(),
        raw_opts.agent_teams,
    ) {
        Ok(o) => o,
        Err(err) => return Err(err),
    };
    let sid = focus.session.as_deref().ok_or("请指定会话 ID。")?;
    let (workspaces, sessions) = live_workspaces(st).await?;
    let workspace = match_workspace(&workspaces, &focus.workspace)
        .filter(|w| super::dsh_bridge::same_path(&w.path, &focus.path))
        .ok_or("工作区已变化。")?;
    if !sessions
        .iter()
        .any(|s| s.id == sid && !s.active && session_in_workspace(s, workspace))
    {
        return Err("原会话已变化、归档或正在运行，未修改设置。".into());
    }
    st.state.read().await.check_session(Some(sid), "")?;
    let conn = st
        .dsh_bridge
        .connection()
        .await
        .filter(|c| c.id == bridge)
        .ok_or("DSH 连接已变化。")?;
    st.dsh_bridge
        .apply_options(&conn, sid, &resolved_opts)
        .await?;
    let summary = format_dsh_options_summary(&resolved_opts);
    Ok(format!("已为 DSH 会话 `{sid}` 应用设置：{summary}。"))
}

async fn build_workspaces_reply(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    let default_root = st.config.read().await.tools.default_repo_root.trim().to_string();
    if !status.connected {
        let mut msg = format!(
            "当前 **DSH 桌面端尚未连接**，无法读取实时工作区列表。请确认桥接插件已连入 `{}`。",
            status.bridge_url
        );
        if !default_root.is_empty() {
            msg.push_str(&format!("\n\n当前默认工作目录（设置）：`{default_root}`"));
        }
        return msg;
    }
    let (all_workspaces, _) = effective_workspaces(st).await;
    let synced_count = status.workspaces.len();
    let discovered: Vec<&DshWorkspaceInfo> = all_workspaces.iter().skip(synced_count).collect();

    if all_workspaces.is_empty() && default_root.is_empty() {
        return "DSH 桌面端已连接，当前尚未同步到工作区目录，也未在「设置 → DSH 桌面端」配置默认工作目录。".into();
    }

    let mut out = String::new();
    if !default_root.is_empty() {
        out.push_str(&format!(
            "默认工作目录（在「设置 → DSH 桌面端」配置）：`{default_root}`\n\n"
        ));
    }
    if !status.workspaces.is_empty() {
        out.push_str(&format!(
            "DSH 桌面端已同步 **{}** 个工作区：\n",
            status.workspaces.len()
        ));
        for ws in &status.workspaces {
            out.push_str(&format!("- **{}** · `{}`\n", ws.name, ws.path));
        }
        out.push('\n');
    }
    if !discovered.is_empty() {
        out.push_str(&format!(
            "从当前 DSH 会话中识别到 **{}** 个工作目录：\n",
            discovered.len()
        ));
        for ws in &discovered {
            out.push_str(&format!("- **{}** · `{}`\n", ws.name, ws.path));
        }
        out.push('\n');
    }
    out.push_str("直接在对话里说目录名或任务内容即可指挥 DSH（目标不明确时会先向你确认）。");
    out
}

pub(super) fn task_status_label(task: &WorkerTask) -> &'static str {
    task.display_state().label
}

fn extract_task_id_tokens(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b't' && bytes[i + 1] == b'-' {
            let left_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            let right_ok = j == bytes.len() || !bytes[j].is_ascii_alphanumeric();
            if left_ok && right_ok && j > i + 2 {
                let id = lower[i..j].to_owned();
                if !found.contains(&id) {
                    found.push(id);
                }
                i = j;
                continue;
            }
        }
        let ch = lower[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    found
}

async fn build_tasks_summary_reply(st: &BackendState) -> String {
    let scope = routing::scope();
    let archived = st.dsh_bridge.archived_session_ids().await;
    let state = st.state.read().await;
    let rows: Vec<_> = state
        .tasks
        .iter()
        .filter(|t| {
            !t.archived
                && state.master_scopes.get(&t.id) == Some(&scope)
                && !t
                    .native_session_id
                    .as_ref()
                    .is_some_and(|sid| archived.contains(sid))
        })
        .take(10)
        .map(|t| {
            let ds = t.display_state();
            let sid = t
                .native_session_id
                .as_deref()
                .map(|id| format!(" · 会话 `{id}`"))
                .unwrap_or_default();
            let next = if ds.next_step.is_empty() {
                String::new()
            } else {
                format!("（{}）", ds.next_step)
            };
            let preview: String = t.last_output_preview.chars().take(80).collect();
            format!(
                "- `{}` [轮次 `{}`] · **{}** · {}{} · {}{sid}\n  {}",
                t.id,
                t.attempt_id,
                t.project_name,
                ds.label,
                next,
                t.title,
                if preview.is_empty() {
                    "暂无输出摘要"
                } else {
                    preview.as_str()
                }
            )
        })
        .collect();
    if rows.is_empty() {
        "当前对话还没有进行中或最近的任务。".into()
    } else {
        format!("当前对话最近 {} 个任务：\n\n{}", rows.len(), rows.join("\n"))
    }
}

pub(super) async fn stop_task_reply(
    st: &Arc<BackendState>,
    task_id: &str,
    attempt_id: &str,
    user_text: &str,
    focus: Option<&Focus>,
) -> ToolExecOutcome {
    let trimmed = user_text.trim();
    let has_intent = ["取消", "停止", "终止", "停掉", "停止跟踪", "别跑了"]
        .iter()
        .any(|p| trimmed.contains(p));
    let negated = [
        "不要取消",
        "别取消",
        "不用取消",
        "先别取消",
        "不要停止",
        "别停止",
        "先别停",
    ]
    .iter()
    .any(|p| trimmed.contains(p));
    let question = trimmed.ends_with(['?', '？', '吗', '么'])
        || ["怎么", "如何", "为什么", "是否", "能不能"]
            .iter()
            .any(|p| trimmed.contains(p));
    if !has_intent || negated || question {
        return ToolExecOutcome::error("未检测到明确的取消指令，未停止任何任务。".into());
    }
    let mentioned = extract_task_id_tokens(trimmed);
    if mentioned.len() > 1 {
        return ToolExecOutcome::error("一次只能取消一个明确指定的任务，未停止任何任务。".into());
    }
    if let Some(target_id) = mentioned.first() {
        if !target_id.eq_ignore_ascii_case(task_id) {
            return ToolExecOutcome::error(format!(
                "指令指定的是 `{target_id}`，与工具目标 `{task_id}` 不一致，未取消。"
            ));
        }
    }
    let scope = routing::scope();
    let commit = st
        .commit(|state, events| {
            if state.master_scopes.get(task_id) != Some(&scope) {
                return Err("未在当前对话找到该任务，未取消。".into());
            }
            if mentioned.is_empty() {
                let focus_task = focus.and_then(|f| f.task.as_deref());
                let active_ids: Vec<&str> = state
                    .tasks
                    .iter()
                    .filter(|t| {
                        t.worker == WorkerKind::Dsh
                            && !t.archived
                            && t.active()
                            && state.master_scopes.get(&t.id) == Some(&scope)
                    })
                    .map(|t| t.id.as_str())
                    .collect();
                let matches_focus = focus_task == Some(task_id);
                let only_active = active_ids.as_slice() == [task_id];
                if !matches_focus && !only_active {
                    return Err("无法唯一确认要取消的任务，请明确指定任务 ID（如 t-12），未取消。".into());
                }
            }
            let Some(index) = state
                .tasks
                .iter()
                .position(|t| t.id == task_id && t.worker == WorkerKind::Dsh && !t.archived)
            else {
                return Err("未找到活动任务，未取消。".into());
            };
            let task = &state.tasks[index];
            if !task.active() {
                return Err(format!(
                    "任务 {task_id} 当前状态为「{}」，无需取消。",
                    task.display_state().label
                ));
            }
            if attempt_id.is_empty() || task.attempt_id != attempt_id {
                return Err(
                    "任务执行轮次已变化（与指定轮次不匹配），未取消。请先刷新任务状态。".into(),
                );
            }
            if state.approvals.values().any(|a| {
                a.task_id == task_id
                    && (a.status == "pending" || a.execution == Some(ApprovalExecution::Running))
            }) {
                return Err("请先在本机审批卡处理待审批或执行中的命令；已放行命令无法通过取消 DSH 任务撤回。".into());
            }
            let sid = task.native_session_id.clone();
            let same_session_conflict = sid.as_deref().is_some_and(|s| {
                state.tasks.iter().any(|other| {
                    other.id != task_id
                        && other.native_session_id.as_deref() == Some(s)
                        && (other.active() || other.needs_review)
                })
            });
            let task = &mut state.tasks[index];
            let reconciling = task.reconciling();
            let needs_review_before = task.needs_review;
            let receipt = task.dsh_receipt.clone();
            let local_only_reason = if reconciling {
                Some("任务正在对账中，未强制取消远端 DSH")
            } else if needs_review_before {
                Some("任务当前处于待核对状态，未强制取消远端 DSH")
            } else if same_session_conflict {
                Some("同一会话已有其他活跃或待核对任务，未强制取消远端 DSH")
            } else if sid.is_none() {
                None
            } else {
                match receipt.as_ref() {
                    None => Some("缺少本轮 DSH 受理凭证，未发送远端取消"),
                    Some(r) if !r.accepted => Some("未收到 DSH 受理回执，未发送远端取消"),
                    Some(r) if r.proof.is_some() => Some("本轮已有终态回执，未发送远端取消"),
                    Some(r) if r.bridge_generation.is_none() => {
                        Some("原 DSH 连接已失效，未发送远端取消")
                    }
                    Some(r)
                        if r.session_id != sid.as_deref().unwrap_or_default()
                            || r.request_id != format!("chaobot-{attempt_id}") =>
                    {
                        Some("回执与当前任务轮次不匹配，未发送远端取消")
                    }
                    Some(_) if !st.dsh_bridge.supports_fenced_cancel() => Some(
                        "当前 DSH 协议不支持按请求或轮次精确取消（session/cancel 会忽略 requestId），未发送远端取消，远端状态未知",
                    ),
                    Some(_) => None,
                }
            };
            task.status = TaskStatus::Cancelled;
            if let Some(r) = &mut task.dsh_receipt {
                r.reconciling = false;
            }
            task.needs_review = sid.is_some();
            task.updated_at = Utc::now().to_rfc3339();
            task.last_output_preview = if sid.is_some() {
                local_only_reason
                    .unwrap_or("已停止本机跟踪；DSH 远端结果请在原会话核对。")
                    .into()
            } else {
                "已取消本机任务。".into()
            };
            let snapshot = task.clone();
            events.push(WsServerEvent::TaskUpdated { task: snapshot });
            Ok((sid, receipt, local_only_reason))
        })
        .await;
    let (sid, receipt, local_only_reason) = match commit {
        Ok(value) => value,
        Err(err) => return ToolExecOutcome::error(err),
    };
    let reply = if let Some(reason) = local_only_reason {
        format!(
            "已停止 `{task_id}`（轮次 `{attempt_id}`）的本机跟踪。{reason}；如 DSH 仍在运行请在桌面端核对并停止，完成后可在本卡片点击「已核对」。"
        )
    } else if let (Some(sid), Some(receipt)) = (sid.as_deref(), receipt.as_ref()) {
        match st.dsh_bridge.session_cancel(sid, receipt).await {
            Ok(_) => format!(
                "已取消 `{task_id}`（轮次 `{attempt_id}`）并向原 DSH 连接发送取消请求；请在原会话核对实际变更后点击「已核对」。"
            ),
            Err(err) => {
                st.push_log(format!(
                    "WARN chaobot::worker — {task_id} ({attempt_id}) 远端取消未确认：{err}"
                ))
                .await;
                format!(
                    "已停止 `{task_id}`（轮次 `{attempt_id}`）的本机跟踪，但 DSH 远端取消未确认（{err}）。请到 DSH 桌面端确认是否已停止。"
                )
            }
        }
    } else {
        format!("已取消本机任务 `{task_id}`（轮次 `{attempt_id}`）。")
    };
    let notice = ChatMessage::assistant("chaobot", reply.clone());
    let _ = st
        .commit(|state, events| {
            state.master_scopes.insert(notice.id.clone(), scope.clone());
            if scope.starts_with("master/paired/") {
                state.queue_mobile(&format!("{task_id}:{attempt_id}"), scope.clone(), reply.clone());
            }
            let message = std::sync::Arc::new(notice);
            state
                .messages
                .entry("chaobot".into())
                .or_default()
                .push(message.clone());
            events.push(WsServerEvent::MessageAdded { message });
            Ok(())
        })
        .await;
    ToolExecOutcome {
        summary: format!("已停止跟踪 {task_id}"),
        ..ToolExecOutcome::text(reply)
    }
}

async fn build_dsh_status_reply(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if status.connected {
        let running_count = tokio::time::timeout(
            Duration::from_secs(4),
            visible_sessions(st),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(|list| list.into_iter().filter(|s| s.active).count())
        .unwrap_or(0);
        format!(
            "DSH 桌面端已连接 ✅\n\n\
            - 桥接地址：`{}`\n\
            - 客户端 ID：`{}`\n\
            - 主机目录：`{}`\n\
            - 已同步工作区：{} 个\n\
            - 当前运行中会话：{} 个",
            status.bridge_url,
            status.client_id.as_deref().unwrap_or("desktop-bridge"),
            status.host_home.as_deref().unwrap_or("本机"),
            status.workspace_count,
            running_count
        )
    } else {
        format!(
            "DSH 桌面端**尚未连接** ⚠️\n\n\
            - 监听地址：`{}`\n\
            - 桥接插件路径：`{}`\n\
            - 请在 DSH Desktop 左侧「插件 → 添加插件」安装并启用 `dsh-bot-desktop-bridge`，启用后会自动连入。",
            status.bridge_url, status.plugin_path_hint
        )
    }
}

/// Clean and polish a prompt before handing it to DSH Desktop:
/// 1) Strip channel-layer WeCom delivery clauses so DSH never tries to invoke a WeCom plugin.
/// 2) Replace internal ChaoBot task IDs (e.g. `t-106`) when resuming a DSH session that has its own context.
/// 3) When ChaoBot will deliver generated files to WeCom natively, append a concise file-path contract.
pub(super) fn polish_dsh_prompt(
    raw_prompt: &str,
    resolved_session_title: Option<&str>,
    deliver_files_to_wecom: bool,
) -> String {
    let mut cleaned = raw_prompt.trim().to_string();
    for phrase in [
        "并发送到企业微信给我",
        "并发到企业微信给我",
        "并发送给企业微信",
        "发送到企业微信给我",
        "发给我企业微信上面",
        "发给我企业微信上",
        "发给我企业微信",
        "发到企业微信上面",
        "发到企业微信上",
        "发送到企业微信",
        "发到企业微信",
        "发给我企微上",
        "发给我企微",
        "发送到企微",
        "发到企微",
    ] {
        cleaned = cleaned.replace(phrase, "");
    }
    if let Some(title) = resolved_session_title.map(str::trim).filter(|s| !s.is_empty()) {
        // Strip ChaoBot-only `t-NNN` / `T-NNN` / `TNNN` internal references when DSH already holds the session.
        let mut out = String::with_capacity(cleaned.len());
        let bytes = cleaned.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if matches!(bytes[i], b't' | b'T') {
                let left_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
                let mut j = i + 1;
                if j < bytes.len() && bytes[j] == b'-' {
                    j += 1;
                }
                let digits_start = j;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                let right_ok = j == bytes.len() || !bytes[j].is_ascii_alphanumeric();
                if left_ok && right_ok && j >= digits_start + 2 {
                    out.push_str(&format!("本会话（{title}）"));
                    i = j;
                    continue;
                }
            }
            let ch = cleaned[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        cleaned = out;
    }
    cleaned = cleaned
        .trim()
        .trim_end_matches(['，', ',', '、', '并'])
        .trim()
        .to_string();
    if cleaned.is_empty() {
        cleaned = raw_prompt.trim().to_string();
    }
    if deliver_files_to_wecom {
        cleaned.push_str(
            "\n\n[执行约定] 请直接在当前工作目录生成目标文件。不要调用任何企业微信或外部发送插件，也不要输出 ACTION-CARD。完成后请在回复最后一行严格按格式注明「产出文件：<文件绝对路径>」，并附简短摘要。",
        );
    }
    cleaned
}

/// Remove DSH-client-only `action-card` fenced JSON blocks and WeCom-connector nag lines
/// so WeCom and desktop chat stay clean.
pub(super) fn strip_dsh_action_cards(raw: &str) -> String {
    let mut out_lines: Vec<&str> = Vec::new();
    let mut in_action_card = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if !in_action_card && (lower.starts_with("```action-card") || lower.starts_with("```action_card")) {
            in_action_card = true;
            continue;
        }
        if in_action_card {
            if trimmed.starts_with("```") {
                in_action_card = false;
            }
            continue;
        }
        if trimmed.contains("尚未安装企业微信连接器")
            || (trimmed.contains("enable_official_plugin") && trimmed.contains("WeCom"))
        {
            continue;
        }
        out_lines.push(line);
    }
    out_lines.join("\n").trim().to_string()
}

fn is_safe_outbound_file(path: &std::path::Path, data_dir: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 || meta.len() > 20 * 1024 * 1024 {
        return false;
    }
    let Ok(canon_file) = std::fs::canonicalize(path) else {
        return false;
    };
    if let Ok(canon_data) = std::fs::canonicalize(data_dir) {
        if canon_file.starts_with(&canon_data) {
            return false;
        }
    }
    true
}

/// Extract generated file paths from a DSH reply (`产出文件：<path>` or referenced filenames existing on disk).
pub(super) fn extract_output_files(
    reply: &str,
    working_dir: &str,
    data_dir: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let try_push = |candidate: std::path::PathBuf,
                    found: &mut Vec<std::path::PathBuf>,
                    seen: &mut std::collections::HashSet<String>| {
        if is_safe_outbound_file(&candidate, data_dir) {
            let key = candidate.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                found.push(candidate);
            }
        }
    };

    // 1) Explicit `产出文件：<path>` contract lines take highest priority.
    for line in reply.lines() {
        let trimmed = line.trim();
        for prefix in ["产出文件：", "产出文件:", "输出文件：", "输出文件:", "文件路径：", "文件路径:"] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let raw_path = rest.trim().trim_matches(|c: char| {
                    matches!(c, '`' | '"' | '\'' | '<' | '>' | '「' | '」' | '《' | '》' | '。')
                });
                if !raw_path.is_empty() {
                    let p = std::path::PathBuf::from(raw_path);
                    if p.is_absolute() {
                        try_push(p, &mut found, &mut seen);
                    } else if !working_dir.trim().is_empty() {
                        try_push(std::path::Path::new(working_dir).join(p), &mut found, &mut seen);
                    }
                }
            }
        }
    }
    if !found.is_empty() {
        return found;
    }

    // 2) Fallback: scan tokens/code spans with common document/image extensions inside `working_dir`.
    const EXTS: &[&str] = &[
        ".md", ".txt", ".pdf", ".docx", ".xlsx", ".csv", ".zip", ".json", ".png", ".jpg", ".jpeg",
        ".webp", ".html",
    ];
    for token in reply.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '<' | '>' | '，' | ',' | '。' | '；' | ';'
            )
    }) {
        let tok = token.trim_matches(|c: char| matches!(c, '*' | ':' | '：'));
        if tok.len() < 4 || tok.starts_with("http://") || tok.starts_with("https://") {
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if !EXTS.iter().any(|ext| lower.ends_with(ext)) {
            continue;
        }
        let p = std::path::PathBuf::from(tok);
        if p.is_absolute() {
            try_push(p, &mut found, &mut seen);
        } else if !working_dir.trim().is_empty() {
            try_push(std::path::Path::new(working_dir).join(p), &mut found, &mut seen);
        }
    }
    found
}

async fn resolve_local_file_for_wecom(
    st: &BackendState,
    raw_file: &str,
    workspace_hint: Option<&str>,
) -> Result<std::path::PathBuf, String> {
    let trimmed = raw_file.trim().trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '「' | '」'));
    if trimmed.is_empty() {
        return Err("请提供要发送的文件路径或文件名。".into());
    }
    let direct = std::path::PathBuf::from(trimmed);
    if direct.is_absolute() {
        return if is_safe_outbound_file(&direct, &st.data_dir) {
            Ok(direct)
        } else {
            Err(format!("无法发送文件 `{trimmed}`（文件不存在、超过 20MB 或位于受保护目录）。"))
        };
    }
    let (workspaces, _) = effective_workspaces(st).await;
    let mut search_dirs: Vec<String> = Vec::new();
    if let Some(wh) = workspace_hint {
        if let Some(ws) = match_workspace(&workspaces, wh) {
            search_dirs.push(ws.path.clone());
        }
    }
    if workspace_hint.is_some() && search_dirs.is_empty() {
        return Err("未找到唯一的文件工作区，未发送。".into());
    }
    if workspace_hint.is_none() {
        for ws in workspaces {search_dirs.push(ws.path);}
    }
    let mut found=None;
    for dir in search_dirs {
        let cand = std::path::Path::new(&dir).join(trimmed);
        if is_safe_outbound_file(&cand, &st.data_dir) {
            if found.replace(cand).is_some(){return Err("有多个同名文件，请指定绝对路径。".into());}
        }
    }
    if let Some(file)=found{return Ok(file);}
    Err(format!("在已配置工作目录中未找到可发送的文件 `{trimmed}`。"))
}

fn conflict(message: impl Into<String>) -> Response {
    (
        StatusCode::CONFLICT,
        Json(json!({"ok": false, "message":message.into()})),
    )
        .into_response()
}

#[allow(clippy::too_many_arguments)]
async fn spawn_worker_task(
    st: Arc<BackendState>,
    worker: WorkerKind,
    prompt: String,
    repo_root: String,
    isolate: bool,
    native_session_id: Option<String>,
    source: &str,
    options: Option<DshOptions>,
    deliver_files_to_wecom: bool,
    binding: Option<(u64, Focus)>,
    confirmation: Option<(&str, &str)>,
) -> Result<WorkerTask, String> {
    if deliver_files_to_wecom && st.config.read().await.wecom.shared_scope().is_some_and(|s|s != routing::scope()) {
        return Err("请在已绑定的企微私聊中请求文件。".into());
    }
    let bound_session = native_session_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(sid) = &bound_session {
        if st.dsh_bridge.archived_session_ids().await.contains(sid) {
            return Err("会话已归档，请先在 DSH 恢复会话。".into());
        }
    }
    // Common boundary for the native client, explicit commands and model tools.
    let cfg = st.config.read().await.clone();
    if cfg.safety.require_high_risk_approval {
        if let RiskAssessment::HighRisk { category, .. } = assess_input(&prompt) {
            if cfg.safety.high_risk_actions.contains(&category) {
                return Err("高风险操作未派发，请通过主对话提交具体命令并审批。".into());
            }
        }
    }
    let id = st
        .commit(|state, _| {
            state.check_session(bound_session.as_deref(), "")?;
            let id = format!("t-{}", state.task_counter);
            state.task_counter += 1;
            Ok(id)
        })
        .await?;

    let (working_dir, worktree_path, branch_name) =
        prepare_workspace(&repo_root, &id, isolate && bound_session.is_none()).await;
    let project_name = repo_root
        .split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or("workspace")
        .to_string();

    let title: String = if prompt.chars().count() > 28 {
        format!("{}…", prompt.chars().take(28).collect::<String>())
    } else {
        prompt.clone()
    };
    let now = Utc::now().to_rfc3339();
    let task = WorkerTask {
        dsh_receipt: None,
        attempt_id: Uuid::new_v4().to_string(),
        needs_review: false,
        id: id.clone(),
        title,
        worker,
        project_name: project_name.clone(),
        repo_root,
        working_dir: working_dir.clone(),
        worktree_path,
        branch_name: branch_name.clone(),
        native_session_id: bound_session.clone(),
        status: TaskStatus::Running,
        archived: false,
        unread: false,
        last_prompt: prompt.clone(),
        last_output_preview: format!("正在通过 {} 桥接执行任务…", worker.display_name()),
        diff_summary: None,
        diff_patch: None,
        terminal_tail: Some(vec![format!(
            "[{}] 已派发 {} 至工作区 {}{}",
            chrono::Local::now().format("%H:%M:%S"),
            worker.display_name(),
            working_dir,
            bound_session
                .as_deref()
                .map(|sid| format!("（续接会话 {sid}）"))
                .unwrap_or_default()
        )]),
        error_message: None,
        deliver_files_to_wecom,
        output_files: Vec::new(),
        created_at: now.clone(),
        updated_at: now.clone(),
    };

    let activity = ActivityEvent {
        id: format!("act-{}", Uuid::new_v4().simple()),
        kind: "dispatch".into(),
        title: format!("派发任务 {id} 至 {}", worker.display_name()),
        detail: task.title.clone(),
        session_id: Some(id.clone()),
        worker: Some(worker),
        timestamp: now.clone(),
    };

    // Seed initial user turn inside worker thread
    let user = ChatMessage {
        id: format!("wu-{}", Uuid::new_v4().simple()),
        session_id: id.clone(),
        role: "user".into(),
        source: Some(source.to_string()),
        content: prompt.clone(),
        thinking: None,
        created_at: now.clone(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    };

    // Post inline dispatch card inside ChaoBot master stream
    let session_note = bound_session
        .as_deref()
        .map(|sid| format!("，续接会话 `{sid}`"))
        .unwrap_or_default();
    let branch_note = branch_name
        .as_ref()
        .map(|b| format!("，分支 `{b}`"))
        .unwrap_or_default();
    let ack = ChatMessage {
        id: format!("ack-{}", Uuid::new_v4().simple()),
        session_id: "chaobot".into(),
        role: "assistant".into(),
        source: Some(source.into()),
        content: format!(
            "任务 `{id}` · 工作区 `{project_name}`{session_note}{branch_note}：本机已登记，正在等待 {}受理。",
            worker.display_name(),
        ),
        thinking: None,
        created_at: now,
        streaming: None,
        steps: None,
        dispatch_task_id: Some(id.clone()),
        approval_id: None,
        error_card: None,
    };
    let scope = routing::scope();
    let mut focus = binding.as_ref().map(|(_,f)|f.clone());
    if focus.is_none() && scope.starts_with("master/paired/") {
        let spaces = st.dsh_bridge.workspaces_snapshot().await;
        focus = match_workspace(&spaces,&task.repo_root).map(Focus::workspace);
    }
    st.commit(|state, events| {
        state.check_session(bound_session.as_deref(), "")?;
        if bound_session.is_some() && state.tasks.iter().any(|t| {
            t.native_session_id == bound_session && state.master_scopes.get(&t.id)
                .is_some_and(|owner| owner != &scope && (owner.starts_with("master/paired/") || scope.starts_with("master/paired/")))
        }) {
            return Err("会话属于另一个对话，未续接。".into());
        }
        if let Some((code, plan_hash)) = confirmation {
            // Consume the exact plan offer and create its task in a single durable commit.
            if !state.pending_dispatches.get(&scope).is_some_and(|p| {
                p.code == code
                    && !plan_hash.is_empty()
                    && p.plan_hash == plan_hash
                    && p.plan_hash == p.compute_hash()
                    && (0..300).contains(&Utc::now().timestamp().saturating_sub(p.created))
            }) {
                return Err("确认已处理、方案已变更或已过期，未重复派单。".into());
            }
            state.pending_dispatches.remove(&scope);
        }
        if let Some(f) = &focus {
            state.focus.insert(
                routing::scope(),
                Focus {
                    session: bound_session.clone(),
                    task: Some(id.clone()),
                    ..f.clone()
                },
            );
        }
        state.tasks.insert(0, task.clone());
        events.push(WsServerEvent::TaskUpdated { task: task.clone() });
        state.record_activity(activity, events);
        state.record_message(user, events);
        state.record_message(ack, events);
        Ok(())
    })
    .await?;

    start_worker(st, task.clone(), prompt, options, binding);
    Ok(task)
}

fn start_worker(
    st: Arc<BackendState>,
    task: WorkerTask,
    prompt: String,
    options: Option<DshOptions>,
    binding: Option<(u64, Focus)>,
) {
    let route = super::questions::ORIGIN.try_with(Clone::clone).ok();
    tokio::spawn(run_worker_in_background(
        st, task, prompt, options, route, binding,
    ));
}

async fn run_worker_in_background(
    st: Arc<BackendState>,
    task: WorkerTask,
    prompt: String,
    options: Option<DshOptions>,
    route: Option<super::questions::Route>,
    binding: Option<(u64, Focus)>,
) {
    let cfg = st.config.read().await.clone();

    let started = Instant::now();
    let res = run_dsh_desktop_turn(
        &st.dsh_bridge,
        &prompt,
        &task.working_dir,
        task.native_session_id.as_deref(),
        cfg.safety.turn_timeout_secs,
        options.as_ref(),
        Some((&st, &task.id, &task.attempt_id, route.as_ref())),
        binding.as_ref(),
    )
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    // A modern stream is a wake-up hint. A lost prompt acknowledgement can
    // also leave a durable request, so take this path even on transport errors.
    if st.state.read().await.tasks.iter().any(|current| {
        current.id == task.id && current.attempt_id == task.attempt_id && current.can_reconcile()
    }) {
        super::dsh_receipts::watch(&st, &task);
        return;
    }
    let _ = finish_worker(&st, task, res, elapsed_ms).await;
}

pub(super) async fn finish_worker(
    st: &BackendState,
    mut task: WorkerTask,
    res: Result<super::dsh_bridge::DshTurnOutcome, String>,
    elapsed_ms: u64,
) -> Result<(), String> {
    if let Some(receipt) = &mut task.dsh_receipt {
        receipt.reconciling = false;
    }
    let (message, activity, report) = match res {
        Ok(out) => {
            // DSH may return a separate private trace. Never persist that
            // field in the chat, the search index or the phone outbox.
            drop(out.thinking);
            let (diff_summary, diff_patch) = collect_git_diff(&task.working_dir).await;
            let detected_files = extract_output_files(&out.reply, &task.working_dir, &st.data_dir);
            let clean_reply = strip_dsh_action_cards(&out.reply);
            let final_reply = super::llm::public_reply(&clean_reply);
            task.native_session_id = Some(out.session_id.clone());
            task.status = TaskStatus::Completed;
            task.error_message = None;
            task.unread = true;
            task.updated_at = Utc::now().to_rfc3339();
            task.diff_summary = diff_summary.clone();
            task.diff_patch = diff_patch.map(Into::into);
            task.terminal_tail = Some(out.terminal_tail);
            task.output_files = detected_files
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
            task.last_output_preview = final_reply
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("执行完成")
                .chars()
                .take(80)
                .collect();
            let message = ChatMessage {
                id: format!("wa-{}", Uuid::new_v4().simple()),
                session_id: task.id.clone(),
                role: "assistant".into(),
                source: None,
                content: final_reply.clone(),
                thinking: None,
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: Some(vec![ExecutionStep {
                    id: format!("st-{}", Uuid::new_v4().simple()),
                    tool: task.worker.display_name().into(),
                    // Keep the proof with this reply even after a new attempt
                    // replaces the task's current receipt.
                    summary: match task.dsh_receipt.as_ref().and_then(|r| r.proof.as_ref().map(|p| (r, p))) {
                        Some((r, p)) => format!(
                            "DSH 会话 {} · 请求 {} · 第 {}–{} 轮 · 日志 {}–{} · 工具回执 {} 条",
                            r.session_id, r.request_id, p.first_turn, p.final_turn, p.request_seq,
                            p.end_seq, p.tool_results
                        ),
                        None => format!(
                            "在 {} 会话 {} 完成执行 ({})", task.worker.display_name(),
                            out.session_id, task.working_dir
                        ),
                    },
                    duration_ms: elapsed_ms,
                    status: "done".into(),
                    output: None,
                    resume_question: None,
                }]),
                dispatch_task_id: None,
                approval_id: None,
                error_card: None,
            };

            let activity = ActivityEvent {
                id: format!("act-{}", Uuid::new_v4().simple()),
                kind: "completed".into(),
                title: format!("任务 {} 执行完成", task.id),
                detail: diff_summary
                    .clone()
                    .unwrap_or_else(|| task.last_output_preview.clone()),
                session_id: Some(task.id.clone()),
                worker: Some(task.worker),
                timestamp: Utc::now().to_rfc3339(),
            };

            let diff_note = diff_summary
                .as_deref()
                .map(|d| format!(" · 变更：{d}"))
                .unwrap_or_default();
            let report = format!(
                "任务 `{}`（工作区 `{}`）已完成{diff_note}。\n\n{}",
                task.id, task.project_name, final_reply
            );
            (message, Some(activity), report)
        }
        Err(err_msg) => {
            task.status = TaskStatus::Failed;
            task.unread = true;
            task.error_message = Some(err_msg.clone());
            task.last_output_preview = err_msg.clone();
            task.updated_at = Utc::now().to_rfc3339();
            let message = ChatMessage {
                id: format!("we-{}", Uuid::new_v4().simple()),
                session_id: task.id.clone(),
                role: "system".into(),
                source: None,
                content: String::new(),
                thinking: None,
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: None,
                dispatch_task_id: None,
                approval_id: None,
                error_card: Some(InlineErrorCardData {
                    id: format!("ec-{}", Uuid::new_v4().simple()),
                    title: format!("{} 本次执行受阻", task.worker.display_name()),
                    reason: err_msg.clone(),
                    fix_label: format!("检查 {}", task.worker.display_name()),
                    fix_tab: "tools".into(),
                }),
            };
            let status = if task.dsh_receipt.is_some() { "无法确认 DSH 结果" } else { "执行失败" };
            let report = format!("任务 `{}`（工作区 `{}`）{status}：{}",
                task.id, task.project_name, err_msg.chars().take(180).collect::<String>());
            (message, None, report)
        }
    };

    let result = st.commit(|state, events| {
        // Diff collection may have raced a cancellation or a newer attempt.
        let native_session_id = state
            .current_attempt(&task.id, &task.attempt_id)?
            .native_session_id
            .clone();
        // A successful recheck supersedes the previous "result needs review"
        // notice; keep only the verified answer instead of showing both.
        for messages in state.messages.values_mut() {
            messages.retain(|old| {
                let stale_report = old.dispatch_task_id.as_deref() == Some(task.id.as_str())
                    && old.error_card.is_none()
                    && (old.content.contains("无法确认 DSH 结果")
                        || old.content.contains("执行结果待核对"));
                let stale_card = old.session_id == task.id && old.error_card.is_some();
                !(stale_report || stale_card)
            });
        }
        let mut report = ChatMessage::assistant("chaobot", report);
        if task.status == TaskStatus::Failed && native_session_id.is_some() {
            task.native_session_id = native_session_id;
            task.interrupt(&task.last_output_preview.clone());
            report.content.push_str("。执行结果待核对，未自动重试。");
        }
        report.dispatch_task_id = Some(task.id.clone());
        let current = state.current_attempt(&task.id, &task.attempt_id)?;
        *current = task.clone();
        events.push(WsServerEvent::TaskUpdated { task });
        state.record_message(message, events);
        if let Some(activity) = activity {
            state.record_activity(activity, events);
        }
        state.record_message(report, events);
        Ok(())
    }).await;
    if let Err(err) = &result {
        st.push_log(format!("WARN chaobot::worker — 未提交本轮回执：{err}")).await;
    }
    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlTaskBody {
    action: String,
    attempt_id: Option<String>,
}

pub(super) async fn post_control_task(
    State(st): State<Arc<BackendState>>,
    Path(task_id): Path<String>,
    Json(body): Json<ControlTaskBody>,
) -> Response {
    let action = body.action.as_str();
    if !matches!(action, "acknowledge" | "recheck") {
        return conflict("桌面端仅支持对“待核对”任务执行已核对或重新核对，其他操作请在 DSH 桌面端进行。");
    }
    let result = st
        .commit(|state, events| {
            let index = state
                .tasks
                .iter()
                .position(|t| t.id == task_id && t.worker == WorkerKind::Dsh)
                .ok_or("未找到任务")?;
            let task = &state.tasks[index];
            if body.attempt_id.is_none() {
                return Err("缺少当前轮次标识，请刷新后核对。".into());
            }
            if body
                .attempt_id
                .as_ref()
                .is_some_and(|id| id != &task.attempt_id)
            {
                return Err("任务已更新，请刷新后核对。".into());
            }
            if task.active() {
                return Err("任务尚未结束，暂时无法核对。".into());
            }
            if state.approvals.values().any(|a| {
                a.task_id == task_id
                    && (a.status == "pending" || a.execution == Some(ApprovalExecution::Running))
            }) {
                return Err("请在本机审批卡处理请求。".into());
            }
            let task = &mut state.tasks[index];
            match action {
                "recheck"
                    if task.needs_review
                        && task.worker == WorkerKind::Dsh
                        && task.dsh_receipt.as_ref().is_some_and(|r| {
                            r.proof.is_none()
                                && task.native_session_id.as_deref() == Some(r.session_id.as_str())
                                && r.request_id == format!("chaobot-{}", task.attempt_id)
                        }) =>
                {
                    task.needs_review = false;
                    task.error_message = None;
                    task.mark_reconciling();
                }
                "acknowledge" if task.needs_review && body.attempt_id.is_some() => {
                    task.needs_review = false;
                    task.last_output_preview = "已人工核对，未重发指令。可指定后续步骤。".into();
                }
                _ => return Err("当前任务不允许此操作，请核对执行状态。".into()),
            }
            task.updated_at = Utc::now().to_rfc3339();
            let task = task.clone();
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            if action == "acknowledge" {
                let text = format!(
                    "任务 `{}`（{}）已人工核对，未重发指令。如需继续可直接说明下一步。",
                    task.id, task.project_name
                );
                let notice = ChatMessage::assistant("chaobot", text.clone());
                if let Some(owner) = state.master_scopes.get(&task.id).cloned() {
                    state.master_scopes.insert(notice.id.clone(), owner.clone());
                    if owner.starts_with("master/paired/") {
                        state.queue_mobile(
                            &format!("ack-review:{}:{}", task.id, task.attempt_id),
                            owner,
                            text,
                        );
                    }
                }
                events.push(WsServerEvent::MessageAdded {
                    message: std::sync::Arc::new(notice.clone()),
                });
                state
                    .messages
                    .entry("chaobot".into())
                    .or_default()
                    .push(std::sync::Arc::new(notice));
            }
            Ok(task)
        })
        .await;
    let task = match result {
        Ok(task) => task,
        Err(err) => return conflict(err),
    };
    if action == "recheck" {
        super::dsh_receipts::watch(&st, &task);
    }
    Json(task).into_response()
}

#[derive(Deserialize)]
pub(super) struct ApprovalDecisionBody {
    decision: String,
    note: Option<String>,
}

pub(super) async fn post_approval_decision(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
    Json(body): Json<ApprovalDecisionBody>,
) -> Response {
    let approved = match body.decision.as_str() {
        "approved" => true,
        "rejected" => false,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"ok":false,"message":"审批决策无效"})),
            )
                .into_response()
        }
    };
    match super::approval::decide(st, id, approved, body.note, None).await {
        Ok(already) => Json(json!({"ok":true,"alreadyResolved":already})).into_response(),
        Err(err) => conflict(err),
    }
}

pub(super) async fn ws_events(
    ws: WebSocketUpgrade,
    State(st): State<Arc<BackendState>>,
    Query(query): Query<HistoryQuery>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_client(socket, st, query))
}

async fn send_frame(
    sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    payload: String,
) -> bool {
    // A stalled TCP write must not retain a large frame indefinitely.
    matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            sender.send(Message::Text(payload.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn handle_ws_client(socket: WebSocket, st: Arc<BackendState>, query: HistoryQuery) {
    let recent = query.recent();
    let mut selected = query.selected().map(str::to_owned);
    let mut covered_events = 0usize;
    let (mut sender, mut receiver) = socket.split();
    // Subscribe under the commit lock, then encode the captured state after releasing it.
    let (snapshot, mut rx) = {
        let state = st.state.read().await;
        (
            ExecutionSnapshot::capture(&state, recent, selected.as_deref()),
            st.events_tx.subscribe(),
        )
    };
    let Ok(initial) = snapshot.encode() else {
        return;
    };
    drop(snapshot);
    if !send_frame(&mut sender, initial).await {
        return;
    }

    // Immediately push current health & DSH bridge snapshot upon connect
    let initial_health = WsServerEvent::HealthUpdate {
        health: st.build_health().await,
    };
    if let Ok(payload) = serde_json::to_string(&initial_health) {
        if !send_frame(&mut sender, payload).await {
            return;
        }
    }
    let initial_bridge = WsServerEvent::DshBridgeUpdate {
        dsh_bridge: st.build_dsh_bridge_status().await,
    };
    if let Ok(payload) = serde_json::to_string(&initial_bridge) {
        if !send_frame(&mut sender, payload).await {
            return;
        }
    }

    loop {
        tokio::select! {
            // On lag, close the socket so the client resubscribes with a fresh snapshot.
            result = rx.recv() => {
                let Ok(evt) = result else { break };
                let covered = covered_events > 0;
                covered_events = covered_events.saturating_sub(1);
                if let (Some(id), WsServerEvent::MessageAdded { message }) = (&selected, &evt) {
                    if covered || message.session_id != *id { continue; }
                }
                if let WsServerEvent::MessageDelta { session_id, .. } = &evt {
                    if covered || query.stream != Some(1) || selected.as_deref() != Some(*session_id) {
                        continue;
                    }
                }
                if let Ok(payload) = super::history::encode_event(evt, recent) {
                    if !send_frame(&mut sender, payload).await { break; }
                }
            }
            msg = receiver.next() => {
                let Some(Ok(msg)) = msg else { break };
                if matches!(msg, Message::Close(_)) { break; }
                let Message::Text(text) = msg else { continue };
                if selected.is_none() { continue; }
                let Ok(super::history::ClientEvent::SelectSession { session_id }) =
                    serde_json::from_str(&text) else { continue };
                if session_id.is_empty() || selected.as_ref() == Some(&session_id) { continue; }
                let page = {
                    let state = st.state.read().await;
                    // Commits publish under this lock. Pending message events are already
                    // in the tail. Still deliver global task and approval events in order.
                    covered_events = rx.len();
                    Page::tail(state.messages.get(&session_id).map(Vec::as_slice).unwrap_or_default())
                };
                let Ok(payload) = super::history::encode_page(&session_id, page) else { break };
                selected = Some(session_id);
                if !send_frame(&mut sender, payload).await { break; }
            }
        }
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod snapshot_tests;

#[allow(dead_code)]
fn _touch(_v: Value) {}
