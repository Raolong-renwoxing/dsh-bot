use super::approval::maybe_intercept_high_risk;
use super::history::{Cursor, ExecutionSnapshot, HistoryQuery, Page};
use crate::backend::dsh_bridge::{
    run_dsh_desktop_turn, sync_dsh_bridge_file_config, DshSessionSummary, DshWorkspaceInfo,
};
use crate::backend::llm::{chat_with_supervisor, maybe_compact_master_session, probe_model};
use crate::backend::models::{
    ActivityEvent, ApprovalExecution, ChatMessage, ConfigUpdatePayload, ConnectivityTestResult,
    DshOptions, ExecutionStep, InlineErrorCardData, RoutineItem, StoredConfig, StoredModelConfig,
    StoredWeComConfig, TaskStatus, ToolsConfig, WorkerKind, WorkerTask, WsServerEvent,
};
use crate::backend::risk::{assess_input, RiskAssessment};
use crate::backend::routing::{
    classify_deterministic, is_raw_transcript_command, route_master_message, MasterIntent,
};
use crate::backend::state::BackendState;
use crate::backend::tools::{
    cleanup_worktree, collect_git_diff, prepare_workspace, scan_dsh_desktop_tool,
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
        .route("/api/tasks/{id}/diff", get(get_diff))
        .route("/api/config", get(get_config))
        .route("/api/config", put(put_config))
        .route("/api/test/model", post(post_test_model))
        .route("/api/test/wecom", post(post_test_wecom))
        .route("/api/tools/scan", post(post_scan_tools))
        .route("/api/dsh/status", get(get_dsh_status))
        .route("/api/dsh/options", get(get_dsh_options))
        .route("/api/dsh/sessions", get(get_dsh_sessions))
        .route(
            "/api/dsh/sessions/{id}/transcript",
            get(get_dsh_session_transcript),
        )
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
            "/api/tasks",
            post(post_dispatch_task).layer(middleware::from_fn(finish_submission)),
        )
        .route(
            "/api/tasks/{id}/control",
            post(post_control_task).layer(middleware::from_fn(finish_submission)),
        )
        .route(
            "/api/approvals/{id}/decision",
            post(post_approval_decision).layer(middleware::from_fn(finish_submission)),
        )
        .route("/api/routines", post(post_create_routine))
        .route("/api/routines/{id}/toggle", post(post_toggle_routine))
        .route(
            "/api/routines/{id}/run",
            post(post_run_routine).layer(middleware::from_fn(finish_submission)),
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

async fn start_dsh_bridge_listener(state: Arc<BackendState>, port: u16) {
    let bridge_app = Router::new()
        .route("/bridge", get(ws_dsh_bridge))
        .route("/health", get(get_bridge_health))
        .with_state(state.clone());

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
    if matches!(
        lower.as_str(),
        "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost"
    ) {
        return true;
    }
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

async fn get_diff(State(st): State<Arc<BackendState>>, Path(id): Path<String>) -> Response {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Diff {
        id: String,
        updated_at: String,
        attempt_id: String,
        diff_patch: Option<Arc<str>>,
    }
    let diff = {
        let state = st.state.read().await;
        let Some(task) = state
            .tasks
            .iter()
            .find(|t| t.worker == WorkerKind::Dsh && t.id == id)
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        Diff {
            id,
            updated_at: task.updated_at.clone(),
            attempt_id: task.attempt_id.clone(),
            diff_patch: task.diff_patch.clone(),
        }
    };
    Json(diff).into_response()
}

async fn get_config(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.config.read().await.to_masked())
}

async fn get_dsh_status(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.build_dsh_bridge_status().await)
}

async fn get_dsh_options(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    let (models, permissions) = tokio::join!(
        st.dsh_bridge.call_unary("models/catalog", json!({})),
        st.dsh_bridge.call_unary("permissionPresets/catalog", json!({})),
    );
    Json(json!({
        "models": models.ok().map(|v| v["groups"].clone()),
        "permissions": permissions.ok().map(|v| v["options"].clone()),
    }))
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

pub(super) async fn get_dsh_session_transcript(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if !st.dsh_bridge.is_connected() {
        return Json(json!({
            "ok": false,
            "sessionId": id,
            "error": "DSH 桌面端尚未连接"
        }));
    }
    let meta = tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_activity())
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|list| list.into_iter().find(|s| s.id == id));
    match tokio::time::timeout(Duration::from_secs(60), st.dsh_bridge.transcript_messages(&id)).await {
        Ok(Ok(messages)) => {
            let (title, cwd) = match meta {
                Some(s) => (s.title, s.cwd),
                None => (id.clone(), None),
            };
            Json(json!({
                "ok": true,
                "sessionId": id,
                "title": title,
                "cwd": cwd,
                "messages": messages,
                "transcript": super::dsh_bridge::render_transcript(&messages)
            }))
        }
        Ok(Err(error)) => Json(json!({
            "ok": false,
            "sessionId": id,
            "error": error
        })),
        Err(_) => Json(json!({
            "ok": false,
            "sessionId": id,
            "error": "读取 DSH 会话正文超时"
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
    pub workspace_choices: Vec<DshWorkspaceInfo>,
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
            workspace_choices: Vec::new(),
            outbound_files: Vec::new(),
        }
    }
}

async fn clarify_dispatch(st: &Arc<BackendState>, reply: String) -> MasterMessageOutcome {
    append_assistant_reply(st, "chaobot", reply.clone(), None, None).await;
    MasterMessageOutcome::text(reply)
}

pub(super) async fn handle_master_message(
    st: Arc<BackendState>,
    input: MasterMessageInput,
) -> MasterMessageOutcome {
    match accept_master_message(&st, &input).await {
        Ok(id) => run_master_message(st, input, id, false).await,
        Err(err) => MasterMessageOutcome::text(err),
    }
}

async fn accept_master_message(st: &BackendState, input: &MasterMessageInput) -> Result<String, String> {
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
    if input.worker == Some(WorkerKind::Codex) || super::routing::unsupported_target(&content) {
        return clarify_dispatch(&st, "还未派单。目前仅支持 DSH，请确认后发送「DSH：任务内容」。".into()).await;
    }
    let cfg = st.config.read().await.clone();

    // Read-only control-plane and transcript queries must not be blocked by the risk gate
    // (e.g. reading a session titled "讨论删除文件策略").
    let pre_det = if !input.force_dispatch {
        classify_deterministic(&content)
    } else {
        None
    };
    let is_readonly_det = matches!(
        pre_det,
        Some(
            MasterIntent::ReadWorkspaceContext { .. }
                | MasterIntent::ListRunningSessions { .. }
                | MasterIntent::ListAllSessions { .. }
                | MasterIntent::ListWorkspaces
                | MasterIntent::ListDshOptions { .. }
                | MasterIntent::SendWeComFile { .. }
                | MasterIntent::DshStatus
        )
    );
    if !is_readonly_det && cfg.safety.require_high_risk_approval {
        if let RiskAssessment::HighRisk { category, .. } = assess_input(&content) {
            if cfg.safety.high_risk_actions.contains(&category) {
                let target_repo = match input.repo_root.as_deref() {
                    Some(explicit) if !explicit.trim().is_empty() => explicit.trim().to_string(),
                    _ => {
                        let cached = st.dsh_bridge.workspaces_snapshot().await;
                        let workspaces = if cached.is_empty() {
                            effective_workspaces(&st).await.0
                        } else {
                            cached
                        };
                        match resolve_repo_root(
                            &workspaces,
                            None,
                            None,
                            &content,
                            &cfg.tools.default_repo_root,
                        ) {
                            Ok(path) => path,
                            Err(reason) => return clarify_dispatch(&st, reason).await,
                        }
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
                        workspace_choices: Vec::new(),
                        outbound_files: Vec::new(),
                    };
                }
            }
        }
    }

    let (intent, router_diag) = match pre_det {
        Some(det) => (det, None),
        None => {
            let router_ctx = if !input.force_dispatch && !cfg.model.api_key.trim().is_empty() {
                Some(build_router_context(&st, &cfg, &user_msg_id, &content).await)
            } else {
                None
            };
            route_master_message(&cfg, &content, input.force_dispatch, router_ctx.as_deref()).await
        }
    };
    if let Some(diag) = router_diag {
        st.push_log(format!(
            "WARN chaobot::router — 路由器回退 ({diag}) -> {intent:?} (source={})",
            input.source
        ))
        .await;
    } else {
        st.push_log(format!(
            "INFO chaobot::router — 意图识别结果：{intent:?} (source={})",
            input.source
        ))
        .await;
    }

    match intent {
        MasterIntent::ListRunningSessions { workspace_hint } => {
            let reply = build_running_sessions_reply(&st, workspace_hint.as_deref()).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::ListAllSessions { workspace_hint } => {
            let reply = build_all_sessions_reply(&st, workspace_hint.as_deref()).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::ListWorkspaces => {
            let reply = build_workspaces_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::ListDshOptions { session_hint } => {
            let reply = build_dsh_options_reply(&st, session_hint.as_deref()).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::ConfigureDshSession {
            workspace_hint,
            session_hint,
            dsh_options,
        } => {
            let reply = apply_dsh_session_options_reply(
                &st,
                workspace_hint.as_deref(),
                session_hint.as_deref(),
                &dsh_options,
            )
            .await.unwrap_or_else(|err| err);
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::SendWeComFile {
            file_path,
            workspace_hint,
        } => match resolve_local_file_for_wecom(&st, &file_path, workspace_hint.as_deref()).await {
            Ok(resolved) => {
                let name = resolved
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&file_path);
                let reply = if input.source == "wecom" {
                    format!("正在发送文件 `{name}` 到企业微信…")
                } else {
                    format!("已定位文件 `{}`（仅在企业微信会话中可直接回传文件消息）。", resolved.display())
                };
                append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
                MasterMessageOutcome {
                    reply,
                    intercepted: false,
                    dispatched_task_ids: Vec::new(),
                    task: None,
                    workspace_choices: Vec::new(),
                    outbound_files: vec![resolved],
                }
            }
            Err(err) => {
                append_assistant_reply(&st, "chaobot", err.clone(), None, None).await;
                MasterMessageOutcome::text(err)
            }
        },
        MasterIntent::DshStatus => {
            let reply = build_dsh_status_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::ReadWorkspaceContext {
            workspace_hint,
            session_hint,
            question,
        } => {
            let reply = build_workspace_context_reply(
                &st,
                workspace_hint.as_deref(),
                session_hint.as_deref(),
                &question,
            )
            .await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome::text(reply)
        }
        MasterIntent::DispatchDshTask {
            task_prompt,
            workspace_hint,
            session_hint,
            dsh_options: router_dsh_options,
            deliver_files_to_wecom,
        } => {
            let worker = WorkerKind::Dsh;
            let cached_workspaces = st.dsh_bridge.workspaces_snapshot().await;
            let needs_session_lookup = session_hint.is_some()
                || (input.repo_root.is_none()
                    && (cached_workspaces.is_empty()
                        || workspace_hint.as_deref().is_some_and(|wh| {
                            match_workspace(&cached_workspaces, wh).is_none()
                        })));
            let (workspaces, sessions) = if needs_session_lookup {
                effective_workspaces(&st).await
            } else {
                (cached_workspaces, Vec::new())
            };
            let resolved_session = match session_hint.as_deref() {
                Some(hint) => {
                    resolve_dsh_session(
                        &st,
                        &workspaces,
                        &sessions,
                        workspace_hint.as_deref(),
                        hint,
                    )
                    .await
                }
                None => None,
            };
            if session_hint.is_some() && resolved_session.is_none() {
                return clarify_dispatch(
                    &st,
                    "还未派单。无法定位指定的会话，请确认 DSH 工作区和会话名称。".into(),
                )
                .await;
            }
            let (native_session_id, session_cwd) = match resolved_session {
                Some(s) => (
                    Some(s.session_id),
                    s.cwd.filter(|c| !c.trim().is_empty()),
                ),
                None => (None, None),
            };
            let resolved_session_title = native_session_id.as_deref().and_then(|sid| {
                sessions
                    .iter()
                    .find(|s| s.id == sid)
                    .map(|s| s.title.clone())
            });
            let repo_root = match resolve_repo_root(
                &workspaces,
                input.repo_root.as_deref().or(session_cwd.as_deref()),
                workspace_hint.as_deref(),
                &content,
                &cfg.tools.default_repo_root,
            ) {
                Ok(path) => path,
                Err(reason)
                    if input.source == "wecom"
                        && !workspaces.is_empty()
                        && native_session_id.is_none() =>
                {
                    let choices = workspaces
                        .iter()
                        .enumerate()
                        .map(|(index, ws)| {
                            let duplicate =
                                workspaces.iter().any(|w| w.id != ws.id && w.name == ws.name);
                            let name = if duplicate { &ws.path } else { &ws.name };
                            format!("{}. {name}", index + 1)
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut result = clarify_dispatch(
                        &st,
                        format!("{reason}\n{choices}\n请在 5 分钟内回复工作区编号，或回复「取消」。"),
                    )
                    .await;
                    result.workspace_choices = workspaces;
                    return result;
                }
                Err(reason) => return clarify_dispatch(&st, reason).await,
            };
            if input.source == "wecom" && !st.dsh_bridge.is_connected() {
                return clarify_dispatch(&st, "还未派单。请打开 DSH 桌面端并连接桥接插件，再重新发送任务。".into()).await;
            }
            let resolved_dsh_options = if input.dsh_options.is_some() {
                input.dsh_options
            } else if let Some(raw_opts) = router_dsh_options.as_ref() {
                let catalog = match st.dsh_bridge.fetch_options_catalog().await {
                    Ok(c) => c,
                    Err(err) => return clarify_dispatch(&st, format!("还未派单。{err}")).await,
                };
                match catalog.resolve_options(
                    raw_opts.model.as_deref(),
                    raw_opts.reasoning_effort.as_deref(),
                    raw_opts.permission.as_deref(),
                    raw_opts.agent_teams,
                ) {
                    Ok(opts) => Some(opts),
                    Err(err) => return clarify_dispatch(&st, format!("还未派单。{err}")).await,
                }
            } else {
                None
            };
            let options_note = resolved_dsh_options
                .as_ref()
                .map(format_dsh_options_summary)
                .filter(|s| !s.is_empty())
                .map(|s| format!("，配置：{s}"))
                .unwrap_or_default();
            let polished_prompt = polish_dsh_prompt(
                &task_prompt,
                resolved_session_title.as_deref(),
                deliver_files_to_wecom,
            );
            let task = match spawn_worker_task(
                st.clone(),
                worker,
                polished_prompt,
                repo_root,
                native_session_id.is_none() && cfg.safety.isolate_worktrees_by_default,
                native_session_id,
                input.source,
                resolved_dsh_options,
                deliver_files_to_wecom,
            )
            .await {
                Ok(task) => task,
                Err(err) => return clarify_dispatch(&st, err).await,
            };
            let session_note = if task.native_session_id.is_some() { "，续接原会话" } else { "" };
            let branch_note = task
                .branch_name
                .as_deref()
                .map(|b| format!("，分支 `{b}`"))
                .unwrap_or_default();
            let file_note = if deliver_files_to_wecom { "，完成后自动回传文件" } else { "" };
            MasterMessageOutcome {
                reply: format!(
                    "{} 已接单 · {} · `{}`{session_note}{branch_note}{options_note}{file_note}。遇到阻塞或完成时会在这里回复。",
                    worker.display_name(), task.project_name, task.id
                ),
                intercepted: false,
                dispatched_task_ids: vec![task.id.clone()],
                task: Some(task),
                workspace_choices: Vec::new(),
                outbound_files: Vec::new(),
            }
        }
        MasterIntent::Chat => {
            let live_context = build_live_supervisor_context(&st).await;

            match chat_with_supervisor(
                &cfg,
                Some(super::llm::SupervisorTurn {
                    state: &st,
                    source: input.source,
                    id: &user_msg_id,
                    stream,
                }),
                &content,
                &live_context,
            )
            .await
            {
                Ok(reply) => {
                    let mut msg = ChatMessage::assistant("chaobot", reply.content.clone());
                    msg.thinking = reply.thinking;
                    if let Err(err) = st.finish_turn(&user_msg_id, msg).await {
                        return MasterMessageOutcome::text(err);
                    }
                    let store = st.session_store.clone();
                    let owner = Arc::downgrade(&st);
                    let cfg_compact = cfg.clone();
                    tokio::spawn(async move {
                        if let zeroclaw_session::CompactionOutcome::Compacted {
                            dropped_messages,
                            tokens_before,
                            tokens_after,
                        } = maybe_compact_master_session(&cfg_compact, &store).await
                        {
                            let Some(st_compact) = owner.upgrade() else { return };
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
                        workspace_choices: Vec::new(),
                        outbound_files: reply.outbound_files,
                    }
                }
                Err(err_msg) => {
                    if let Err(err) = st.finish_turn(&user_msg_id, ChatMessage {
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
                    })
                    .await {
                        return MasterMessageOutcome::text(err);
                    }
                    MasterMessageOutcome::text(err_msg)
                }
            }
        }
    }
}

pub(super) async fn post_session_message(
    State(st): State<Arc<BackendState>>,
    Path(session_id): Path<String>,
    Json(body): Json<SendMessageBody>,
) -> impl IntoResponse {
    let content = body.content.trim().to_string();
    if content.is_empty() {
        return Json(json!({ "ok": false, "message": "消息内容不能为空" }));
    }

    // Master ChaoBot chat runs through the unified pipeline shared with WeCom.
    // Spawn in background so the HTTP response returns immediately without blocking the UI.
    if session_id == "chaobot" {
        let input = MasterMessageInput {
            content,
            source: "desktop",
            repo_root: body.repo_root,
            force_dispatch: body.force_dispatch.unwrap_or(false),
            worker: body.worker,
            dsh_options: body.dsh_options,
        };
        let id = match accept_master_message(&st, &input).await {
            Ok(id) => id,
            Err(err) => return Json(json!({"ok":false, "message":err})),
        };
        tokio::spawn(run_master_message(st, input, id, body.stream));
        return Json(json!({ "ok": true }));
    }

    let result = continue_dsh_task(&st, &session_id, content, "desktop", body.dsh_options).await;
    Json(json!({
        "ok": !result.dispatched_task_ids.is_empty() || result.intercepted,
        "intercepted": result.intercepted,
        "message": result.reply,
        "task": result.task,
    }))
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
    if task.status == TaskStatus::Paused && !task.attempt_id.starts_with("apr-") {
        return reject(format!(
            "任务 {} 尚未结束，未重复派单。{}",
            task.id, task.last_output_preview
        ))
        .await;
    }
    if source == "wecom" && (task.native_session_id.is_none() || !st.dsh_bridge.is_connected()) {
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
            workspace_choices: vec![],
            outbound_files: vec![],
        };
    }
    let deliver_files = source == "wecom" && crate::backend::routing::wants_wecom_file_delivery(&content);
    let polished = polish_dsh_prompt(&content, Some(&task.title), deliver_files);
    let previous = task.attempt_id.clone();
    task.begin_attempt();
    task.last_prompt = polished.clone();
    task.deliver_files_to_wecom = deliver_files;
    task.last_output_preview = "正在 DSH 桌面端继续执行…".into();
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
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            Ok(())
        })
        .await
    {
        return reject(err).await;
    }
    let reply = format!(
        "已续接 {} 的 DSH 会话（{}）。完成后会在这里回复。",
        task.project_name, task.id
    );
    start_worker(st.clone(), task.clone(), polished, options);
    MasterMessageOutcome {
        reply,
        intercepted: false,
        dispatched_task_ids: vec![session_id.to_owned()],
        task: Some(task),
        workspace_choices: vec![],
        outbound_files: vec![],
    }
}

async fn append_assistant_reply(
    st: &Arc<BackendState>,
    session_id: &str,
    content: String,
    thinking: Option<String>,
    dispatch_task_id: Option<String>,
) {
    let mut msg = ChatMessage::assistant(session_id, content);
    msg.thinking = thinking;
    msg.dispatch_task_id = dispatch_task_id;
    st.append_message(msg).await;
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
    let h_base = workspace_basename(hint);
    if let Some(exact) = workspaces.iter().find(|w| {
        normalize_workspace_key(&w.id) == h
            || normalize_workspace_key(&w.name) == h
            || normalize_workspace_key(&w.path) == h
            || workspace_basename(&w.path) == h
            || (h.contains('/') && workspace_basename(&w.path) == h_base)
    }) {
        return Some(exact);
    }
    if h.chars().count() < 2 {
        return None;
    }
    workspaces
        .iter()
        .filter(|w| {
            normalize_workspace_key(&w.name).contains(&h)
                || workspace_basename(&w.path).contains(&h)
                || (h.contains('/') && normalize_workspace_key(&w.path).contains(&h))
        })
        .min_by_key(|w| w.name.len())
}

fn contains_workspace_token(lower_text: &str, token: &str) -> bool {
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
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        let right_ok = lower_text[end..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        if left_ok && right_ok {
            return true;
        }
        start = end;
    }
    false
}

fn resolve_repo_root(
    workspaces: &[DshWorkspaceInfo],
    requested_repo: Option<&str>,
    workspace_hint: Option<&str>,
    task_prompt: &str,
    default_repo_root: &str,
) -> Result<String, String> {
    if let Some(explicit) = requested_repo.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(explicit.to_string());
    }
    let lower = task_prompt.to_ascii_lowercase();
    let hint = workspace_hint.map(normalize_workspace_key);
    let mut candidates = workspaces.iter().filter(|ws| {
        let names = [ws.name.trim().to_ascii_lowercase(), workspace_basename(&ws.path)];
        if let Some(h) = &hint {
            if normalize_workspace_key(&ws.id) == *h || normalize_workspace_key(&ws.path) == *h
                || names.contains(h) {
                return true;
            }
        }
        names.iter().any(|name| {
            name.chars().count() >= 2 && !matches!(name.as_str(), "dsh" | "codex" | "deepseekharness")
                && contains_workspace_token(&lower, name)
        })
    });
    if let Some(ws) = candidates.next() {
        if candidates.any(|other| other.path != ws.path) {
            return Err("还未派单。匹配到多个工作区，请选择一个。".into());
        }
        return Ok(ws.path.clone());
    }
    if let Some(h) = hint {
        if workspace_basename(default_repo_root) != h && normalize_workspace_key(default_repo_root) != h {
            return Err(format!("还未派单。找不到工作区「{h}」。"));
        }
    }
    if default_repo_root.trim().is_empty() {
        if let [only] = workspaces { return Ok(only.path.clone()); }
        return Err("还未派单。请指定 DSH 工作区。".into());
    }
    Ok(default_repo_root.to_owned())
}

fn session_in_workspace(s: &DshSessionSummary, ws: &DshWorkspaceInfo) -> bool {
    let Some(cwd) = s.cwd.as_deref() else {
        return false;
    };
    let cwd_norm = normalize_workspace_key(cwd);
    let ws_norm = normalize_workspace_key(&ws.path);
    !ws_norm.is_empty() && (cwd_norm == ws_norm || cwd_norm.starts_with(&format!("{ws_norm}/")))
}

struct ResolvedDshSession {
    session_id: String,
    cwd: Option<String>,
}

/// Merge explicitly synced DSH workspaces with unique working directories discovered from
/// live/recent DSH main sessions so directories like `E:\wangzi` remain visible and addressable
/// even when `workspace/follow` has not synced any workspace entries.
pub(super) async fn effective_workspaces(
    st: &BackendState,
) -> (Vec<DshWorkspaceInfo>, Vec<DshSessionSummary>) {
    let mut workspaces = st.dsh_bridge.workspaces_snapshot().await;
    let mut seen: std::collections::HashSet<String> = workspaces
        .iter()
        .map(|w| normalize_workspace_key(&w.path))
        .filter(|k| !k.is_empty())
        .collect();

    let mut sessions = if st.dsh_bridge.is_connected() {
        tokio::time::timeout(Duration::from_secs(4), st.dsh_bridge.session_activity())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.is_subagent)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    sessions.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });

    for s in &sessions {
        let Some(cwd) = s.cwd.as_deref().map(str::trim).filter(|c| !c.is_empty()) else {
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

    (workspaces, sessions)
}

async fn resolve_dsh_session(
    st: &BackendState,
    workspaces: &[DshWorkspaceInfo],
    sessions: &[DshSessionSummary],
    workspace_hint: Option<&str>,
    session_hint: &str,
) -> Option<ResolvedDshSession> {
    let hint = session_hint.trim();
    if hint.is_empty() {
        return None;
    }
    // Support referencing a ChaoBot task ID (e.g. `t-105`) directly.
    if let Some(task) = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(hint) && !t.archived)
        .cloned()
    {
        if let Some(sid) = task.native_session_id.filter(|s| !s.trim().is_empty()) {
            let cwd = (!task.working_dir.trim().is_empty()).then_some(task.working_dir);
            return Some(ResolvedDshSession {
                session_id: sid,
                cwd,
            });
        }
    }
    if !st.dsh_bridge.is_connected() {
        return None;
    }
    let matched_ws = workspace_hint.and_then(|wh| match_workspace(workspaces, wh));
    let pool: Vec<&DshSessionSummary> = match matched_ws {
        Some(ws) => {
            let scoped: Vec<&DshSessionSummary> = sessions
                .iter()
                .filter(|s| session_in_workspace(s, ws))
                .collect();
            if scoped.is_empty() {
                sessions.iter().collect()
            } else {
                scoped
            }
        }
        None => sessions.iter().collect(),
    };
    if let Some(exact) = pool.iter().find(|s| s.id.eq_ignore_ascii_case(hint)) {
        return Some(ResolvedDshSession {
            session_id: exact.id.clone(),
            cwd: exact.cwd.clone(),
        });
    }
    let lower = hint.to_ascii_lowercase();
    let mut matches = pool
        .iter()
        .filter(|s| s.title.to_ascii_lowercase().contains(&lower));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(ResolvedDshSession {
        session_id: first.id.clone(),
        cwd: first.cwd.clone(),
    })
}

async fn build_router_context(
    st: &BackendState,
    cfg: &StoredConfig,
    current_user_msg_id: &str,
    current_input: &str,
) -> String {
    let (workspaces, sessions) = effective_workspaces(st).await;
    let mut lines = Vec::new();
    let default_root = cfg.tools.default_repo_root.trim();
    if !default_root.is_empty() {
        lines.push(format!("默认工作目录: {default_root}"));
    }
    if !workspaces.is_empty() {
        lines.push("可用工作目录:".to_string());
        for ws in workspaces.iter().take(10) {
            lines.push(format!("- {} ({})", ws.name, ws.path));
        }
    }
    if !sessions.is_empty() {
        lines.push("最近 DSH 会话:".to_string());
        for s in sessions.iter().take(8) {
            let state = if s.active { "运行中" } else { "空闲" };
            let cwd = s.cwd.as_deref().unwrap_or("-");
            lines.push(format!("- id={} title={} cwd={} [{}]", s.id, s.title, cwd, state));
        }
    }
    let (recent_lines, recent_mentions_options) = {
        let guard = st.state.read().await;
        if !guard.tasks.is_empty() {
            lines.push("最近任务:".to_string());
            for t in guard.tasks.iter().filter(|t| !t.archived).take(5) {
                let sid = t.native_session_id.as_deref().unwrap_or("-");
                lines.push(format!(
                    "- {} [{}] session={} title={} [{:?}]",
                    t.id, t.project_name, sid, t.title, t.status
                ));
            }
        }
        let mut rlines = Vec::new();
        let mut mentions = false;
        if let Some(history) = guard.messages.get("chaobot") {
            let recent: Vec<_> = history
                .iter()
                .rev()
                .filter(|m| m.id != current_user_msg_id && (m.role == "user" || m.role == "assistant"))
                .take(4)
                .collect();
            for m in recent.into_iter().rev() {
                let snippet: String = m.content.chars().take(120).collect();
                if snippet.contains("模型") || snippet.contains("权限") || snippet.contains("强度") {
                    mentions = true;
                }
                rlines.push(format!("- {}: {}", m.role, snippet.replace('\n', " ")));
            }
        }
        (rlines, mentions)
    };
    let lower_in = current_input.to_ascii_lowercase();
    let wants_options_ctx = recent_mentions_options
        || ["模型", "权限", "强度", "智能体", "替换", "换成", "切换", "改成", "hy4", "gpt", "glm", "claude", "deepseek", "workbuddy", "worker"]
            .iter()
            .any(|kw| lower_in.contains(kw));
    if wants_options_ctx && st.dsh_bridge.is_connected() {
        if let Ok(Ok(catalog)) = tokio::time::timeout(
            Duration::from_millis(800),
            st.dsh_bridge.fetch_options_catalog(),
        )
        .await
        {
            if !catalog.models.is_empty() {
                let ids: Vec<&str> = catalog.models.iter().take(24).map(|m| m.id.as_str()).collect();
                lines.push(format!("可用 DSH 模型: {}", ids.join(", ")));
            }
            if !catalog.permissions.is_empty() {
                let perms: Vec<&str> = catalog.permissions.iter().map(|p| p.value.as_str()).collect();
                lines.push(format!("可用 DSH 权限: {}", perms.join(", ")));
            }
        }
    }
    if !recent_lines.is_empty() {
        lines.push("最近对话:".to_string());
        lines.extend(recent_lines);
    }
    lines.join("\n")
}

pub(super) async fn fetch_workspace_context_markdown(
    st: &Arc<BackendState>,
    workspace_hint: Option<&str>,
    session_hint: Option<&str>,
    question: &str,
) -> Result<String, String> {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return Err(format!(
            "当前 **DSH 桌面端尚未连接**，暂时无法读取工作区或会话内容。\n\n\
            请在 DSH Desktop 左侧「插件 → 添加插件」安装并启用 `{}`，连入 `{}` 后再试。",
            status.plugin_path_hint, status.bridge_url
        ));
    }

    let (workspaces, sessions) = effective_workspaces(st).await;
    // Allow reading a ChaoBot task by ID (e.g. `t-105`) directly.
    let task_resolved_sid = if let Some(sh) = session_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let task_opt = st
            .state
            .read()
            .await
            .tasks
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(sh) && !t.archived)
            .cloned();
        if let Some(task) = task_opt {
            if let Some(sid) = task.native_session_id.filter(|s| !s.trim().is_empty()) {
                Some(sid)
            } else {
                let detail = st
                    .state
                    .read()
                    .await
                    .messages
                    .get(&task.id)
                    .and_then(|msgs| {
                        msgs.iter()
                            .rev()
                            .find(|m| m.role == "assistant")
                            .map(|m| m.content.clone())
                    })
                    .unwrap_or_else(|| task.last_output_preview.clone());
                return Err(format!("### {} (`{}`)\n\n{}", task.title, task.id, detail));
            }
        } else {
            None
        }
    } else {
        None
    };
    let effective_session_hint = task_resolved_sid.as_deref().or(session_hint);

    let matched_ws = workspace_hint.and_then(|h| match_workspace(&workspaces, h));
    let wants_single = ["最近一条", "最新一条", "最后一条", "刚才的"]
        .iter()
        .any(|kw| question.contains(kw));
    let selected: Vec<&DshSessionSummary> = if let Some(sh) = effective_session_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let pool: Vec<&DshSessionSummary> = match matched_ws {
            Some(ws) => {
                let scoped: Vec<&DshSessionSummary> =
                    sessions.iter().filter(|s| session_in_workspace(s, ws)).collect();
                if scoped.is_empty() {
                    sessions.iter().collect()
                } else {
                    scoped
                }
            }
            None => sessions.iter().collect(),
        };
        if let Some(exact) = pool.iter().find(|s| s.id.eq_ignore_ascii_case(sh)) {
            vec![*exact]
        } else {
            let sh_lower = sh.to_ascii_lowercase();
            let matches: Vec<&DshSessionSummary> = pool
                .into_iter()
                .filter(|s| s.title.to_ascii_lowercase().contains(&sh_lower))
                .collect();
            if matches.len() > 1 {
                let mut out = format!("匹配到 **{}** 个与 `{sh}` 相关的 DSH 会话，请指定具体会话 ID：\n\n", matches.len());
                for s in matches.iter().take(8) {
                    let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
                    out.push_str(&format!("- **{}** (`{}`) · `{}`\n", s.title, s.id, cwd));
                }
                return Err(out);
            }
            if matches.is_empty() {
                let mut out = format!("没有找到与 `{sh}` 匹配的 DSH 会话。");
                if !sessions.is_empty() {
                    out.push_str("\n\n最近会话：\n");
                    for s in sessions.iter().take(5) {
                        out.push_str(&format!("- **{}** (`{}`)\n", s.title, s.id));
                    }
                }
                return Err(out);
            }
            matches
        }
    } else if let Some(wh) = workspace_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let ws_norm = normalize_workspace_key(wh);
        let matches: Vec<&DshSessionSummary> = match matched_ws {
            Some(ws) => sessions
                .iter()
                .filter(|s| session_in_workspace(s, ws))
                .take(2)
                .collect(),
            None => sessions
                .iter()
                .filter(|s| {
                    s.cwd
                        .as_deref()
                        .is_some_and(|c| normalize_workspace_key(c).contains(&ws_norm))
                })
                .take(2)
                .collect(),
        };
        if matches.is_empty() {
            let mut out = format!("没有在工作区 `{wh}` 下找到 DSH 会话。");
            if !workspaces.is_empty() {
                out.push_str("\n\n当前已同步工作区：\n");
                for ws in &workspaces {
                    out.push_str(&format!("- **{}** · `{}`\n", ws.name, ws.path));
                }
            }
            return Err(out);
        }
        matches
    } else {
        let take_n = if wants_single { 1 } else { 2 };
        sessions.iter().take(take_n).collect()
    };

    if selected.is_empty() {
        return Err("DSH 桌面端当前还没有可读取的会话记录。".into());
    }

    let mut fetched: Vec<(&DshSessionSummary, String)> = Vec::new();
    let mut last_err: Option<String> = None;
    for s in selected {
        match tokio::time::timeout(Duration::from_secs(8), st.dsh_bridge.transcript(&s.id)).await {
            Ok(Ok(text)) => fetched.push((s, text)),
            Ok(Err(err)) => last_err = Some(err),
            Err(_) => last_err = Some("读取 DSH 对话超时，请检查桌面端桥接。".into()),
        }
    }

    if fetched.is_empty() {
        return Err(format!(
            "读取 DSH 对话失败：{}",
            last_err.unwrap_or_else(|| "未知错误".into())
        ));
    }

    let raw_markdown = if fetched.len() == 1 {
        let (s, transcript) = &fetched[0];
        let ws_line = matched_ws
            .map(|w| format!("工作区：`{}` · ", w.name))
            .unwrap_or_default();
        let cwd_line = s
            .cwd
            .as_deref()
            .map(|c| format!("目录：`{c}`\n\n"))
            .unwrap_or_default();
        format!(
            "### {}\n\n{ws_line}会话：`{}`\n{cwd_line}{transcript}",
            s.title, s.id
        )
    } else {
        let header = matched_ws
            .map(|w| format!("### 工作区 `{}` 最近 {} 个会话\n\n", w.name, fetched.len()))
            .unwrap_or_else(|| format!("### DSH 最近 {} 个会话\n\n", fetched.len()));
        let mut out = header;
        for (s, transcript) in &fetched {
            let state = if s.active { "运行中" } else { "空闲" };
            let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
            out.push_str(&format!(
                "#### {} (`{}` · {state})\n目录：`{cwd}`\n\n{transcript}\n\n",
                s.title, s.id
            ));
        }
        out.trim_end().to_string()
    };

    Ok(raw_markdown)
}

pub(super) async fn build_workspace_context_reply(
    st: &Arc<BackendState>,
    workspace_hint: Option<&str>,
    session_hint: Option<&str>,
    question: &str,
) -> String {
    let raw_markdown = match fetch_workspace_context_markdown(st, workspace_hint, session_hint, question).await {
        Ok(md) => md,
        Err(msg) => return msg,
    };

    if is_raw_transcript_command(question) {
        return raw_markdown;
    }

    let cfg = st.config.read().await.clone();
    if cfg.model.api_key.trim().is_empty() {
        return raw_markdown;
    }

    let synthesis_context = format!(
        "以下是刚从本机 DSH 桌面端实时读取的工作区与会话正文，请严格基于这些内容，用简洁清晰的中文回答用户问题（结论先行，不编造不存在的细节，必要时标注会话标题和 ID）：\n\n{raw_markdown}"
    );
    match chat_with_supervisor(&cfg, None, question, &synthesis_context).await {
        Ok(reply) if !reply.content.trim().is_empty() => reply.content,
        _ => raw_markdown,
    }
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
    s.cwd.as_deref().is_some_and(|cwd| {
        let norm = normalize_workspace_key(cwd);
        norm == h || workspace_basename(cwd) == h || norm.contains(&h)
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

    match tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_activity()).await {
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
                        let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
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
                let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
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
        let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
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
        out.push_str(&format!("**可用模型（共 {} 个）与推理强度**：\n", catalog.models.len()));
        for m in catalog.models.iter().take(18) {
            let eff = if m.efforts.is_empty() {
                "默认".to_string()
            } else {
                m.efforts.join(" / ")
            };
            out.push_str(&format!("- `{}`（{}）· 推理强度：{eff}\n", m.id, m.group));
        }
        if catalog.models.len() > 18 {
            out.push_str(&format!("- ……其余 {} 个模型可直接报名称匹配\n", catalog.models.len() - 18));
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
        if let Some(resolved) = resolve_dsh_session(st, &workspaces, &sessions, None, hint).await {
            if let Some(s) = sessions.iter().find(|s| s.id == resolved.session_id) {
                let perm = s.permission_preset.as_deref().unwrap_or("默认");
                out.push_str(&format!(
                    "\n当前会话「{}」（`{}`）权限预设：`{perm}`。\n",
                    s.title, s.id
                ));
            }
        }
    }

    out.push_str("\n你可以直接一句话设置并执行，例如：「用 `auto/gpt-6-luna` 推理强度 high，权限 `workspace-write`，开启智能体团队，续跑调研本周末体育比赛：补充明天赛程」。");
    out
}

pub(super) struct ToolExecOutcome {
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
            summary: "查询已返回".into(),
            status: "done",
            intercepted: false,
            text,
            dispatched_task_id: None,
            outbound_file: None,
        }
    }

    fn error(text: String) -> Self {
        Self { status: "error", summary: "未确认成功".into(), ..Self::text(text) }
    }
}

pub(super) async fn execute_supervisor_tool(
    st: &Arc<BackendState>,
    source: &'static str,
    name: &str,
    args: &Value,
) -> ToolExecOutcome {
    use zeroclaw_api::{Memory as _, MemoryCategory};

    let opt_str = |k: &str| {
        args[k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    st.push_log(format!("INFO chaobot::tool — 主控调用工具 `{name}` (source={source})"))
        .await;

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
            let q = format!("查看 DSH 对话 {}", session.as_deref().unwrap_or("最近一条"));
            let text = match fetch_workspace_context_markdown(st, ws.as_deref(), session.as_deref(), &q).await {
                Ok(md) => md,
                Err(err) => return ToolExecOutcome::error(err),
            };
            ToolExecOutcome::text(text)
        }
        "dsh_list_options" => {
            let session = opt_str("session");
            ToolExecOutcome::text(build_dsh_options_reply(st, session.as_deref()).await)
        }
        "dsh_configure_session" => {
            let ws = opt_str("workspace");
            let session = opt_str("session");
            let raw_opts = crate::backend::routing::RouterDshOptions {
                model: opt_str("model"),
                reasoning_effort: opt_str("reasoning_effort"),
                permission: opt_str("permission"),
                agent_teams: args["agent_teams"].as_bool(),
            };
            if raw_opts.is_empty() {
                return ToolExecOutcome::error(
                    "未提供任何要修改的配置项（model / reasoning_effort / permission / agent_teams）。".into(),
                );
            }
            match apply_dsh_session_options_reply(st, ws.as_deref(), session.as_deref(), &raw_opts).await {
                Ok(text) => ToolExecOutcome {
                    summary: "DSH 已确认设置".into(),
                    ..ToolExecOutcome::text(text)
                },
                Err(err) => ToolExecOutcome::error(err),
            }
        }
        "dsh_dispatch_or_resume" => {
            let Some(prompt) = opt_str("prompt") else {
                return ToolExecOutcome::error("缺少 prompt 参数，未派单。".into());
            };
            let cfg = st.config.read().await.clone();
            let ws_hint = opt_str("workspace");
            let session_hint = opt_str("session");
            let deliver_files =
                source == "wecom" && args["deliver_files_to_wecom"].as_bool().unwrap_or(false);
            let raw_opts = crate::backend::routing::RouterDshOptions {
                model: opt_str("model"),
                reasoning_effort: opt_str("reasoning_effort"),
                permission: opt_str("permission"),
                agent_teams: args["agent_teams"].as_bool(),
            };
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
            let (workspaces, sessions) = effective_workspaces(st).await;
            let resolved_session = match session_hint.as_deref() {
                Some(h) => resolve_dsh_session(st, &workspaces, &sessions, ws_hint.as_deref(), h).await,
                None => None,
            };
            if session_hint.is_some() && resolved_session.is_none() {
                return ToolExecOutcome::error(
                    "还未派单。未找到指定 DSH 会话，请先调用 dsh_list_sessions 确认会话 ID。".into(),
                );
            }
            let (native_session_id, session_cwd) = match resolved_session {
                Some(s) => (Some(s.session_id), s.cwd.filter(|c| !c.trim().is_empty())),
                None => (None, None),
            };
            let resolved_title = native_session_id
                .as_deref()
                .and_then(|sid| sessions.iter().find(|s| s.id == sid).map(|s| s.title.clone()));
            let repo_root = match resolve_repo_root(
                &workspaces,
                session_cwd.as_deref(),
                ws_hint.as_deref(),
                &prompt,
                &cfg.tools.default_repo_root,
            ) {
                Ok(p) => p,
                Err(e) => return ToolExecOutcome::error(e),
            };
            if let Some(msg) = maybe_intercept_high_risk(st, &cfg, "chaobot", &prompt, Some(&repo_root), None).await {
                return ToolExecOutcome {
                    status: "blocked",
                    summary: "高风险操作已拦截，未派单".into(),
                    intercepted: true,
                    ..ToolExecOutcome::text(msg)
                };
            }
            if !st.dsh_bridge.is_connected() {
                return ToolExecOutcome::error("还未派单。DSH 桌面端尚未连接。".into());
            }
            let polished = polish_dsh_prompt(&prompt, resolved_title.as_deref(), deliver_files);
            let options_note = resolved_opts
                .as_ref()
                .map(format_dsh_options_summary)
                .filter(|s| !s.is_empty())
                .map(|s| format!("，配置：{s}"))
                .unwrap_or_default();
            let task = match spawn_worker_task(
                Arc::clone(st),
                WorkerKind::Dsh,
                polished,
                repo_root,
                native_session_id.is_none() && cfg.safety.isolate_worktrees_by_default,
                native_session_id,
                source,
                resolved_opts,
                deliver_files,
            )
            .await {
                Ok(task) => task,
                Err(err) => return ToolExecOutcome::error(err),
            };
            let session_note = if task.native_session_id.is_some() { "，续接原会话" } else { "" };
            let file_note = if deliver_files { "，完成后自动回传文件" } else { "" };
            ToolExecOutcome {
                text: format!(
                    "已真实派发给 DSH 桌面端：任务 `{}` · 工作区 `{}`{session_note}{options_note}{file_note}。",
                    task.id, task.project_name
                ),
                summary: format!("已派单 {}，执行结果见任务", task.id),
                status: "done",
                intercepted: false,
                dispatched_task_id: Some(task.id),
                outbound_file: None,
            }
        }
        "wecom_send_file" => {
            if source != "wecom" {
                return ToolExecOutcome::error("仅在企业微信对话中支持回传文件。".into());
            }
            let Some(fp) = opt_str("file_path") else {
                return ToolExecOutcome::error("缺少 file_path 参数。".into());
            };
            let ws = opt_str("workspace");
            match resolve_local_file_for_wecom(st, &fp, ws.as_deref()).await {
                Ok(path) => ToolExecOutcome {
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
            let key = opt_str("key").unwrap_or_else(|| "note".into());
            let content = opt_str("content").unwrap_or_default();
            let cat = opt_str("category")
                .as_deref()
                .map(MemoryCategory::parse)
                .unwrap_or(MemoryCategory::Core);
            if !st.memory_durable {
                return ToolExecOutcome::error("记忆数据库不可用，未保存。".into());
            }
            match st.memory.store(&key, &content, cat, None).await {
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
            let text = match st.memory.recall(&query, limit, None).await {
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
            let text = match st.session_store.search(&query, None, limit) {
                Ok(hits) if hits.is_empty() => "未检索到匹配的历史对话记录。".into(),
                Ok(hits) => hits
                    .into_iter()
                    .map(|h| {
                        let snippet: String = h.content.chars().take(160).collect();
                        format!("- [{} {}] {}", h.session_id, h.role, snippet.replace('\n', " "))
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
    workspace_hint: Option<&str>,
    session_hint: Option<&str>,
    raw_opts: &crate::backend::routing::RouterDshOptions,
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
    let (workspaces, sessions) = effective_workspaces(st).await;
    let target = if let Some(hint) = session_hint.map(str::trim).filter(|s| !s.is_empty()) {
        resolve_dsh_session(st, &workspaces, &sessions, workspace_hint, hint).await
    } else if let Some(wh) = workspace_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let matched_ws = match_workspace(&workspaces, wh);
        sessions
            .iter()
            .find(|s| session_matches_workspace_hint(s, matched_ws, wh))
            .map(|s| ResolvedDshSession {
                session_id: s.id.clone(),
                cwd: s.cwd.clone(),
            })
    } else {
        sessions.first().map(|s| ResolvedDshSession {
            session_id: s.id.clone(),
            cwd: s.cwd.clone(),
        })
    };
    let Some(target) = target else {
        return Err("未找到要修改设置的 DSH 会话，请指明会话名称或先发起一个任务。".into());
    };
    if let Err(err) = st.dsh_bridge.apply_options(&target.session_id, &resolved_opts).await {
        return Err(format!("修改 DSH 会话 `{}` 设置失败：{err}", target.session_id));
    }
    let summary = format_dsh_options_summary(&resolved_opts);
    Ok(format!("已为 DSH 会话 `{}` 应用设置：{summary}。", target.session_id))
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
    out.push_str("直接在对话里说目录名或任务内容即可指挥 DSH（未指定目录时默认使用默认工作目录）。");
    out
}

async fn build_dsh_status_reply(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if status.connected {
        let running_count = tokio::time::timeout(
            Duration::from_secs(4),
            st.dsh_bridge.session_activity(),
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

async fn build_live_supervisor_context(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    let default_root = st.config.read().await.tools.default_repo_root.trim().to_string();
    let mut lines = Vec::new();
    if !default_root.is_empty() {
        lines.push(format!("默认工作目录（设置）：{default_root}"));
    }
    if status.connected {
        let (all_workspaces, main_sessions) = effective_workspaces(st).await;
        lines.push(format!(
            "DSH 桌面端：已连接（桥接地址 {}，已同步 {} 个工作区，识别到 {} 个可用工作目录）",
            status.bridge_url,
            status.workspace_count,
            all_workspaces.len()
        ));

        let running_count = main_sessions.iter().filter(|s| s.active).count();
        lines.push(format!(
            "DSH 会话总览：运行中 {running_count} 个，主会话共 {} 个",
            main_sessions.len()
        ));

        if all_workspaces.is_empty() {
            lines.push("可用工作目录：暂无".to_string());
        } else {
            lines.push("可用工作目录及会话：".to_string());
            for ws in &all_workspaces {
                lines.push(format!("- 工作目录 **{}** (`{}`)", ws.name, ws.path));
                let ws_sessions: Vec<&DshSessionSummary> = main_sessions
                    .iter()
                    .filter(|s| session_in_workspace(s, ws))
                    .take(5)
                    .collect();
                if ws_sessions.is_empty() {
                    lines.push("  - 暂无关联会话".to_string());
                } else {
                    for s in ws_sessions {
                        let badge = if s.active { "运行中" } else { "空闲" };
                        let updated = s.updated_at.as_deref().unwrap_or("-");
                        lines.push(format!(
                            "  - [{badge}] {} ({}) updated={updated}",
                            s.title, s.id
                        ));
                    }
                }
            }
        }

        let ungrouped: Vec<&DshSessionSummary> = main_sessions
            .iter()
            .filter(|s| !all_workspaces.iter().any(|ws| session_in_workspace(s, ws)))
            .take(5)
            .collect();
        if !ungrouped.is_empty() {
            lines.push("- 其他未指定目录会话：".to_string());
            for s in ungrouped {
                let badge = if s.active { "运行中" } else { "空闲" };
                lines.push(format!(
                    "  - [{badge}] {} ({}) cwd={}",
                    s.title,
                    s.id,
                    s.cwd.as_deref().unwrap_or("未指定")
                ));
            }
        }
    } else {
        lines.push(format!(
            "DSH 桌面端：未连接（等待插件连入 {}）",
            status.bridge_url
        ));
    }

    let guard = st.state.read().await;
    if guard.tasks.is_empty() {
        lines.push("ChaoBot 派发任务记录：暂无。".to_string());
    } else {
        lines.push("ChaoBot 最近派发任务：".to_string());
        for t in guard.tasks.iter().filter(|t| !t.archived).take(5) {
            let sid = t
                .native_session_id
                .as_deref()
                .map(|id| format!(" session={id}"))
                .unwrap_or_default();
            let preview = t.last_output_preview.trim();
            let preview_note = if preview.is_empty() {
                String::new()
            } else {
                format!(" | 摘要: {}", preview.chars().take(80).collect::<String>())
            };
            lines.push(format!(
                "- {} [{}] (DSH 桌面端{sid}): {} [{:?}]{preview_note}",
                t.id, t.project_name, t.title, t.status
            ));
        }
    }
    lines.join("\n")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DispatchTaskBody {
    dsh_options: Option<DshOptions>,
    #[allow(dead_code)]
    worker: Option<WorkerKind>,
    prompt: String,
    repo_root: Option<String>,
    isolate_worktree: Option<bool>,
    native_session_id: Option<String>,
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
    let default_root = st.config.read().await.tools.default_repo_root.trim().to_string();
    if !default_root.is_empty() {
        search_dirs.push(default_root);
    }
    for ws in workspaces {
        search_dirs.push(ws.path);
    }
    for dir in search_dirs {
        let cand = std::path::Path::new(&dir).join(trimmed);
        if is_safe_outbound_file(&cand, &st.data_dir) {
            return Ok(cand);
        }
    }
    Err(format!("在已配置工作目录中未找到可发送的文件 `{trimmed}`。"))
}

pub(super) async fn post_dispatch_task(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<DispatchTaskBody>,
) -> impl IntoResponse {
    if body.worker.is_some_and(|worker| worker != WorkerKind::Dsh) {
        return (StatusCode::BAD_REQUEST, Json(json!({"message":"目前仅支持 DSH"}))).into_response();
    }
    let cfg = st.config.read().await.clone();
    let repo_root = body
        .repo_root
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(cfg.tools.default_repo_root);
    let isolate = body
        .isolate_worktree
        .unwrap_or(cfg.safety.isolate_worktrees_by_default);

    let task = spawn_worker_task(
        st,
        body.worker.unwrap_or_default(),
        body.prompt,
        repo_root,
        isolate,
        body.native_session_id,
        "desktop",
        body.dsh_options,
        false,
    )
    .await;
    match task {
        Ok(task) => Json(task).into_response(),
        Err(err) => conflict(err),
    }
}

fn conflict(message: impl Into<String>) -> Response {
    (StatusCode::CONFLICT, Json(json!({"ok": false, "message":message.into()}))).into_response()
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
) -> Result<WorkerTask, String> {
    let bound_session = native_session_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    // This is the common boundary for HTTP, router-generated prompts and model tools.
    let cfg = st.config.read().await.clone();
    if cfg.safety.require_high_risk_approval {
        if let RiskAssessment::HighRisk { category, .. } = assess_input(&prompt) {
            if cfg.safety.high_risk_actions.contains(&category) {
                return Err("高风险操作未派发，请通过主对话提交具体命令并审批。".into());
            }
        }
    }
    let id = st.commit(|state, _| {
        state.check_session(bound_session.as_deref(), "")?;
        let id = format!("t-{}", state.task_counter);
        state.task_counter += 1;
        Ok(id)
    }).await?;

    let (working_dir, worktree_path, branch_name) =
        prepare_workspace(&repo_root, &id, isolate).await;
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
        source: None,
        content: format!(
            "已派发给 **{}** 在工作区 `{project_name}` 后台执行（任务 `{id}`{session_note}{branch_note}），点击下方任务卡可随时查看实时进展与 Diff：",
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
    st.commit(|state, events| {
        state.check_session(bound_session.as_deref(), "")?;
        state.tasks.insert(0, task.clone());
        events.push(WsServerEvent::TaskUpdated { task: task.clone() });
        state.record_activity(activity, events);
        state.record_message(user, events);
        state.record_message(ack, events);
        Ok(())
    }).await?;

    start_worker(st, task.clone(), prompt, options);
    Ok(task)
}

fn start_worker(st: Arc<BackendState>, task: WorkerTask, prompt: String, options: Option<DshOptions>) {
    let route = super::questions::ORIGIN.try_with(Clone::clone).ok();
    tokio::spawn(run_worker_in_background(st, task, prompt, options, route));
}

async fn run_worker_in_background(
    st: Arc<BackendState>,
    task: WorkerTask,
    prompt: String,
    options: Option<DshOptions>,
    route: Option<super::questions::Route>,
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
    ).await;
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
            let (diff_summary, diff_patch) = collect_git_diff(&task.working_dir).await;
            let detected_files = extract_output_files(&out.reply, &task.working_dir, &st.data_dir);
            let clean_reply = strip_dsh_action_cards(&out.reply);
            let final_reply = if clean_reply.is_empty() {
                out.reply.clone()
            } else {
                clean_reply
            };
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
                thinking: out.thinking,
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
        let current = state.current_attempt(&task.id, &task.attempt_id)?;
        let mut report = ChatMessage::assistant("chaobot", report);
        if task.status == TaskStatus::Failed && current.native_session_id.is_some() {
            task.native_session_id = current.native_session_id.clone();
            task.interrupt(&task.last_output_preview.clone());
            report.content.push_str("。执行结果待核对，未自动重试。");
        }
        report.dispatch_task_id = Some(task.id.clone());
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
    let cfg = st.config.read().await.clone();
    let result = st
        .commit(|state, events| {
            let index = state
                .tasks
                .iter()
                .position(|t| t.id == task_id && t.worker == WorkerKind::Dsh)
                .ok_or("未找到任务")?;
            let task = &state.tasks[index];
            if matches!(
                action,
                "acknowledge" | "cancel" | "retry" | "resume" | "pause"
            ) && body.attempt_id.is_none()
            {
                return Err("缺少当前轮次标识，请刷新后核对。".into());
            }
            if body
                .attempt_id
                .as_ref()
                .is_some_and(|id| id != &task.attempt_id)
            {
                return Err("任务已更新，请刷新后核对。".into());
            }
            if task.active() && action != "cancel" {
                return Err("任务尚未结束，暂时只能取消。".into());
            }
            if state.approvals.values().any(|a| {
                a.task_id == task_id
                    && (a.status == "pending" || a.execution == Some(ApprovalExecution::Running))
            }) {
                return Err(
                    "请在本机审批卡处理请求。已放行的命令不能通过取消 DSH 任务撤回。".into(),
                );
            }
            if matches!(action, "retry" | "resume") {
                task.check_start()?;
                state.check_session(task.native_session_id.as_deref(), &task.id)?;
                if state.approvals.contains_key(&task.attempt_id)
                    || !matches!(
                        (action, task.status),
                        ("retry", TaskStatus::Failed | TaskStatus::Cancelled)
                            | ("resume", TaskStatus::Paused)
                    )
                {
                    return Err("此状态不能重放原提示词，请提交新的指令。".into());
                }
                if let RiskAssessment::HighRisk { category, .. } = assess_input(&task.last_prompt) {
                    if cfg.safety.require_high_risk_approval
                        && cfg.safety.high_risk_actions.contains(&category)
                    {
                        return Err("该指令需要重新审批，请通过对话提交。".into());
                    }
                }
            }
            let task = &mut state.tasks[index];
            let detach = task.reconciling();
            match action {
                "acknowledge" if task.needs_review && body.attempt_id.is_some() => {
                    task.needs_review = false;
                    task.last_output_preview = "已人工核对，未重发指令。可指定后续步骤。".into();
                }
                "pause"
                    if !task.needs_review
                        && matches!(task.status, TaskStatus::Failed | TaskStatus::Cancelled) =>
                {
                    task.status = TaskStatus::Paused;
                    task.last_output_preview = "任务已暂停".into();
                }
                "cancel" if task.active() => {
                    task.status = TaskStatus::Cancelled;
                    if let Some(receipt) = &mut task.dsh_receipt {
                        receipt.reconciling = false;
                    }
                    task.needs_review = task.native_session_id.is_some();
                    task.last_output_preview =
                        "已停止本机跟踪，远端执行结果请在原会话核对。".into();
                }
                "archive" if !task.needs_review => task.archived = true,
                "unarchive" => task.archived = false,
                "cleanup_worktree" if !task.needs_review && task.worktree_path.is_some() => {}
                "resume" | "retry" => {
                    task.begin_attempt();
                    task.last_output_preview =
                        format!("正在 {} 重新执行任务…", task.worker.display_name());
                }
                _ => return Err("当前任务不允许此操作，请核对执行状态。".into()),
            }
            task.updated_at = Utc::now().to_rfc3339();
            let task = task.clone();
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            if action == "acknowledge" {
                state.record_message(
                    ChatMessage::assistant(&task.id, task.last_output_preview.clone()),
                    events,
                );
            }
            Ok((task, detach))
        })
        .await;
    let (mut task, detach) = match result {
        Ok(task) => task,
        Err(err) => return conflict(err),
    };
    match action {
        "retry" | "resume" => start_worker(st, task.clone(), task.last_prompt.clone(), None),
        // Reconciliation only observes the original request. The session may
        // now be owned by another DSH turn, so never cancel it on detach.
        "cancel" if detach => {}
        "cancel" => {
            if let Some(sid) = task.native_session_id.as_deref() {
                if let Err(err) = st.dsh_bridge.session_cancel(sid, task.dsh_receipt.as_ref()).await {
                    st.push_log(format!(
                        "WARN chaobot::worker — {} 远端取消未确认：{err}",
                        task.id
                    ))
                    .await;
                }
            }
        }
        "cleanup_worktree" => {
            if let Some(path) = &task.worktree_path {
                if let Err(err) = cleanup_worktree(&task.repo_root, path).await {
                    return conflict(err);
                }
                let updated = st
                    .commit(|state, events| {
                        let current = state
                            .tasks
                            .iter_mut()
                            .find(|t| t.id == task.id && t.attempt_id == task.attempt_id)
                            .ok_or("任务已更新")?;
                        current.worktree_path = None;
                        current.last_output_preview = "隔离 git worktree 已清理释放".into();
                        events.push(WsServerEvent::TaskUpdated {
                            task: current.clone(),
                        });
                        Ok(current.clone())
                    })
                    .await;
                task = match updated {
                    Ok(updated) => updated,
                    Err(err) => return conflict(err),
                };
            }
        }
        _ => {}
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
    match super::approval::decide(st, id, approved, body.note).await {
        Ok(already) => Json(json!({"ok":true,"alreadyResolved":already})).into_response(),
        Err(err) => conflict(err),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRoutineBody {
    name: String,
    description: String,
    cron: String,
    cron_label: String,
    #[allow(dead_code)]
    worker: Option<WorkerKind>,
    repo_root: String,
}

async fn post_create_routine(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<CreateRoutineBody>,
) -> impl IntoResponse {
    let item = RoutineItem {
        id: format!("rt-{}", &Uuid::new_v4().simple().to_string()[..6]),
        name: body.name,
        description: body.description,
        cron: body.cron,
        cron_label: body.cron_label.clone(),
        worker: WorkerKind::Dsh,
        repo_root: body.repo_root,
        enabled: true,
        running: false,
        last_status: "idle".into(),
        last_run_at: None,
        last_summary: "尚未运行，点击「立即执行」可立即验证。".into(),
        next_run_label: body.cron_label,
    };
    match st
        .commit(|state, events| {
            state.routines.insert(0, item.clone());
            events.push(WsServerEvent::RoutineUpdated {
                routine: item.clone(),
            });
            Ok(())
        })
        .await
    {
        Ok(()) => Json(item).into_response(),
        Err(err) => conflict(err),
    }
}

#[derive(Deserialize)]
struct ToggleRoutineBody {
    enabled: bool,
}

async fn post_toggle_routine(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
    Json(body): Json<ToggleRoutineBody>,
) -> impl IntoResponse {
    match st
        .commit(|state, events| {
            let r = state
                .routines
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or("找不到例行任务")?;
            r.enabled = body.enabled;
            r.next_run_label = if body.enabled {
                r.cron_label.clone()
            } else {
                "已暂停".into()
            };
            events.push(WsServerEvent::RoutineUpdated { routine: r.clone() });
            Ok(r.clone())
        })
        .await
    {
        Ok(item) => Json(json!({ "ok": true, "routine": item })).into_response(),
        Err(err) => conflict(err),
    }
}

async fn post_run_routine(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let routine = match st
        .commit(|state, events| {
            let routine = state
                .routines
                .iter_mut()
                .find(|r| r.id == id && !r.running)
                .ok_or("例行任务不存在或正在运行")?;
            routine.running = true;
            events.push(WsServerEvent::RoutineUpdated {
                routine: routine.clone(),
            });
            Ok(routine.clone())
        })
        .await
    {
        Ok(routine) => routine,
        Err(err) => return conflict(err),
    };

    let st_bg = st.clone();
    tokio::spawn(async move {
        let prompt = format!("例行检查任务「{}」：{}", routine.name, routine.description);
        let outcome = run_dsh_desktop_turn(
            &st_bg.dsh_bridge,
            &prompt,
            &routine.repo_root,
            None,
            300,
            None,
            None,
        )
        .await;
        let now = Utc::now().to_rfc3339();
        let saved = st_bg
            .commit(|state, events| {
                if let Some(r) = state.routines.iter_mut().find(|r| r.id == routine.id) {
                    r.running = false;
                    r.last_run_at = Some(now.clone());
                    match &outcome {
                        Ok(out) => {
                            r.last_status = "success".into();
                            r.last_summary = out
                                .reply
                                .lines()
                                .find(|l| !l.trim().is_empty())
                                .unwrap_or("巡检完成")
                                .chars()
                                .take(90)
                                .collect();
                        }
                        Err(e) => {
                            r.last_status = "warning".into();
                            r.last_summary = e.chars().take(90).collect();
                        }
                    }
                    events.push(WsServerEvent::RoutineUpdated { routine: r.clone() });
                }
                Ok(())
            })
            .await;
        if let Err(err) = saved {
            st_bg
                .push_log(format!("WARN chaobot::routine — {err}"))
                .await;
        }
    });

    Json(json!({ "ok": true })).into_response()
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
