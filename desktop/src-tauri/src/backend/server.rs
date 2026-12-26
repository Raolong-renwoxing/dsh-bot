use crate::backend::dsh_bridge::{
    run_dsh_desktop_turn, sync_dsh_bridge_file_config, DshSessionSummary, DshWorkspaceInfo,
};
use crate::backend::llm::{chat_with_supervisor, probe_model};
use crate::backend::models::{
    DshOptions, ActivityEvent, ApprovalRequest, ChatMessage, ConfigUpdatePayload, ConnectivityTestResult,
    ExecutionStep, InlineErrorCardData, RoutineItem, StoredConfig, StoredModelConfig,
    StoredWeComConfig, TaskStatus, ToolsConfig, WorkerKind, WorkerTask, WsServerEvent,
};
use crate::backend::risk::{assess_input, RiskAssessment};
use crate::backend::routing::{
    classify_deterministic, is_raw_transcript_command, route_master_message, MasterIntent,
};
use crate::backend::state::BackendState;
use crate::backend::tools::{
    cleanup_worktree, collect_git_diff, prepare_workspace, run_approved_shell_command,
    scan_dsh_desktop_tool,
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

pub async fn start_loopback_server(state: Arc<BackendState>) {
    // Spawn dedicated DSH Desktop reverse-bridge listener (default 127.0.0.1:3091/bridge)
    // matching `packages/dsh-desktop-bridge` from the `taimei` branch so existing plugins auto-connect.
    let bridge_port = state.config.read().await.tools.dsh_bridge_port;
    if bridge_port > 0 && bridge_port != 8787 {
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
        .route("/api/dsh/options", get(get_dsh_options))
        .route("/api/dsh/sessions", get(get_dsh_sessions))
        .route(
            "/api/dsh/sessions/{id}/transcript",
            get(get_dsh_session_transcript),
        )
        .route("/api/dsh/disconnect", post(post_dsh_disconnect))
        .route("/api/daemon/restart", post(post_daemon_restart))
        .route("/api/daemon/logs", get(get_daemon_logs))
        .route("/api/sessions/{id}/messages", post(post_session_message))
        .route("/api/tasks", post(post_dispatch_task))
        .route("/api/tasks/{id}/control", post(post_control_task))
        .route("/api/approvals/{id}/decision", post(post_approval_decision))
        .route("/api/routines", post(post_create_routine))
        .route("/api/routines/{id}/toggle", post(post_toggle_routine))
        .route("/api/routines/{id}/run", post(post_run_routine))
        .route("/ws/events", get(ws_events))
        .route("/bridge", get(ws_dsh_bridge))
        .layer(middleware::from_fn(loopback_cors_middleware))
        .with_state(state.clone());

    let addr = SocketAddr::from(([127, 0, 0, 1], 8787));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
            tokio::spawn(run_wecom(state.clone()));
            if let Err(err) = axum::serve(listener, app).await {
                state
                    .push_log(format!("ERROR chaobot::server — 本地服务退出：{err}"))
                    .await;
            }
        }
        Err(err) => {
            state
                .push_log(format!(
                    "WARN chaobot::server — 127.0.0.1:8787 已被占用，将复用已有本机守护进程 ({err})"
                ))
                .await;
        }
    }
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

fn is_allowed_loopback_origin(origin: &str) -> bool {
    let lower = origin.to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
        || lower == "tauri://localhost"
}

async fn loopback_cors_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let allowed_origin = origin
        .as_deref()
        .filter(|o| is_allowed_loopback_origin(o))
        .and_then(|o| HeaderValue::from_str(o).ok());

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

async fn get_bootstrap(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    Json(st.bootstrap_snapshot().await)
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
struct SendMessageBody {
    dsh_options: Option<DshOptions>,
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
    #[allow(dead_code)]
    pub intercepted: bool,
    #[allow(dead_code)]
    pub dispatched_task_id: Option<String>,
    pub workspace_choices: Vec<DshWorkspaceInfo>,
}

async fn maybe_intercept_high_risk(
    st: &Arc<BackendState>,
    cfg: &StoredConfig,
    session_id: &str,
    content: &str,
) -> Option<String> {
    if !cfg.safety.require_high_risk_approval {
        return None;
    }
    let RiskAssessment::HighRisk {
        category,
        command_preview,
        reason,
    } = assess_input(content)
    else {
        return None;
    };
    if !cfg.safety.high_risk_actions.contains(&category) {
        return None;
    }

    let target_task = if session_id != "chaobot" {
        st.state
            .read()
            .await
            .tasks
            .iter()
            .find(|t| t.id == session_id && t.worker == WorkerKind::Dsh)
            .cloned()
    } else {
        None
    };

    let (task_id, worker, target_path, branch_name) = match target_task {
        Some(mut t) => {
            t.status = TaskStatus::WaitingApproval;
            t.unread = true;
            t.updated_at = Utc::now().to_rfc3339();
            t.last_output_preview = format!("等待审批：{}", category.label_zh());
            let tid = t.id.clone();
            let wk = t.worker;
            let dir = t.working_dir.clone();
            let br = t.branch_name.clone();
            st.upsert_task(t).await;
            (tid, wk, dir, br)
        }
        None => (
            "chaobot".to_string(),
            WorkerKind::Dsh,
            cfg.tools.default_repo_root.clone(),
            None,
        ),
    };

    let apr_id = format!("apr-{}", &Uuid::new_v4().simple().to_string()[..6]);
    let apr = ApprovalRequest {
        id: apr_id.clone(),
        task_id,
        worker,
        category,
        action_label: category.label_zh().into(),
        target_path,
        branch_name,
        command_preview: command_preview.clone(),
        impact_summary: reason,
        status: "pending".into(),
        decided_at: None,
        note: None,
        created_at: Utc::now().to_rfc3339(),
    };
    st.insert_approval(apr).await;
    st.push_log(format!(
        "WARN chaobot::risk_gate — 拦截高风险操作 `{command_preview}` (approval={apr_id})"
    ))
    .await;

    let msg = format!(
        "检测到高风险操作 **{}**，已按安全策略暂停执行，请确认是否放行：",
        category.label_zh()
    );
    st.append_message(ChatMessage {
        id: format!("a-{}", Uuid::new_v4().simple()),
        session_id: session_id.to_string(),
        role: "assistant".into(),
        source: None,
        content: msg.clone(),
        thinking: None,
        created_at: Utc::now().to_rfc3339(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: Some(apr_id),
        error_card: None,
    })
    .await;
    Some(msg)
}

async fn clarify_dispatch(st: &Arc<BackendState>, reply: String) -> MasterMessageOutcome {
    append_assistant_reply(st, "chaobot", reply.clone(), None, None).await;
    MasterMessageOutcome { reply, intercepted: false, dispatched_task_id: None, workspace_choices: vec![] }
}

pub(super) async fn handle_master_message(
    st: Arc<BackendState>,
    input: MasterMessageInput,
) -> MasterMessageOutcome {
    let content = input.content.trim().to_string();
    if content.is_empty() {
        return MasterMessageOutcome {
            reply: "消息内容不能为空。".into(),
            intercepted: false,
            dispatched_task_id: None,
            workspace_choices: Vec::new(),
        };
    }

    let now = Utc::now().to_rfc3339();
    let user_msg_id = format!("u-{}", Uuid::new_v4().simple());
    st.append_message(ChatMessage {
        id: user_msg_id.clone(),
        session_id: "chaobot".into(),
        role: "user".into(),
        source: Some(input.source.into()),
        content: content.clone(),
        thinking: None,
        created_at: now,
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;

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
                | MasterIntent::ListRunningSessions
                | MasterIntent::ListAllSessions
                | MasterIntent::ListWorkspaces
                | MasterIntent::DshStatus
        )
    );
    if !is_readonly_det {
        if let Some(msg) = maybe_intercept_high_risk(&st, &cfg, "chaobot", &content).await {
            return MasterMessageOutcome {
                reply: msg,
                intercepted: true,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            };
        }
    }

    let intent = match pre_det {
        Some(det) => det,
        None => route_master_message(&cfg, &content, input.force_dispatch).await,
    };
    st.push_log(format!(
        "INFO chaobot::router — 意图识别结果：{intent:?} (source={})",
        input.source
    ))
    .await;

    match intent {
        MasterIntent::ListRunningSessions => {
            let reply = build_running_sessions_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome {
                reply,
                intercepted: false,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            }
        }
        MasterIntent::ListAllSessions => {
            let reply = build_all_sessions_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome {
                reply,
                intercepted: false,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            }
        }
        MasterIntent::ListWorkspaces => {
            let reply = build_workspaces_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome {
                reply,
                intercepted: false,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            }
        }
        MasterIntent::DshStatus => {
            let reply = build_dsh_status_reply(&st).await;
            append_assistant_reply(&st, "chaobot", reply.clone(), None, None).await;
            MasterMessageOutcome {
                reply,
                intercepted: false,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            }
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
            MasterMessageOutcome {
                reply,
                intercepted: false,
                dispatched_task_id: None,
                workspace_choices: Vec::new(),
            }
        }
        MasterIntent::DispatchDshTask {
            task_prompt,
            workspace_hint,
            session_hint,
        } => {
            let worker = WorkerKind::Dsh;
            let workspaces = st.dsh_bridge.workspaces_snapshot().await;
            let repo_root = match resolve_repo_root(
                &workspaces,
                input.repo_root.as_deref(),
                workspace_hint.as_deref(),
                &content,
                &cfg.tools.default_repo_root,
            ) {
                Ok(path) => path,
                Err(reason) if input.source == "wecom" && !workspaces.is_empty() && session_hint.is_none() => {
                    let choices = workspaces.iter().enumerate().map(|(index, ws)| {
                        let duplicate = workspaces.iter().any(|w| w.id != ws.id && w.name == ws.name);
                        let name = if duplicate { &ws.path } else { &ws.name };
                        format!("{}. {name}", index + 1)
                    }).collect::<Vec<_>>().join("\n");
                    let mut result = clarify_dispatch(&st, format!(
                        "{reason}\n{choices}\n请在 5 分钟内回复工作区编号，或回复「取消」。"
                    )).await;
                    result.workspace_choices = workspaces;
                    return result;
                }
                Err(reason) => return clarify_dispatch(&st, reason).await,
            };
            let native_session_id = match session_hint.as_deref() {
                Some(hint) => resolve_dsh_session_id(&st, &workspaces, workspace_hint.as_deref(), hint).await,
                None => None,
            };
            if session_hint.is_some() && native_session_id.is_none() {
                return clarify_dispatch(&st, "还未派单。无法定位指定的会话，请确认 DSH 工作区和会话名称。".into()).await;
            }
            if input.source == "wecom" && !st.dsh_bridge.is_connected() {
                return clarify_dispatch(&st, "还未派单。请打开 DSH 桌面端并连接桥接插件，再重新发送任务。".into()).await;
            }
            let task = spawn_worker_task(
                st,
                worker,
                task_prompt,
                repo_root,
                native_session_id.is_none() && cfg.safety.isolate_worktrees_by_default,
                native_session_id,
                input.source,
                input.dsh_options,
            )
            .await;
            let session_note = if task.native_session_id.is_some() { "，续接原会话" } else { "" };
            let branch_note = task
                .branch_name
                .as_deref()
                .map(|b| format!("，分支 `{b}`"))
                .unwrap_or_default();
            MasterMessageOutcome {
                reply: format!(
                    "{} 已接单 · {} · `{}`{session_note}{branch_note}。遇到阻塞或完成时会在这里回复。",
                    worker.display_name(), task.project_name, task.id
                ),
                intercepted: false,
                dispatched_task_id: Some(task.id),
                workspace_choices: Vec::new(),
            }
        }
        MasterIntent::Chat => {
            let history = {
                let guard = st.state.read().await;
                guard.messages.get("chaobot").cloned().unwrap_or_default()
            };
            let live_context = build_live_supervisor_context(&st).await;

            match chat_with_supervisor(
                &cfg,
                &history,
                Some(&user_msg_id),
                &content,
                &live_context,
            )
            .await
            {
                Ok(reply) => {
                    append_assistant_reply(
                        &st,
                        "chaobot",
                        reply.content.clone(),
                        reply.thinking,
                        None,
                    )
                    .await;
                    MasterMessageOutcome {
                        reply: reply.content,
                        intercepted: false,
                        dispatched_task_id: None,
                        workspace_choices: Vec::new(),
                    }
                }
                Err(err_msg) => {
                    st.append_message(ChatMessage {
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
                    .await;
                    MasterMessageOutcome {
                        reply: err_msg,
                        intercepted: false,
                        dispatched_task_id: None,
                        workspace_choices: Vec::new(),
                    }
                }
            }
        }
    }
}

async fn post_session_message(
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
        let st_bg = Arc::clone(&st);
        tokio::spawn(async move {
            let _ = handle_master_message(st_bg, input).await;
        });
        return Json(json!({ "ok": true }));
    }

    let result = continue_dsh_task(&st, &session_id, content, "desktop", body.dsh_options).await;
    Json(json!({"ok":result.dispatched_task_id.is_some() || result.intercepted,
        "intercepted":result.intercepted, "message":result.reply}))
}

pub(super) async fn continue_dsh_task(
    st: &Arc<BackendState>,
    session_id: &str,
    content: String,
    source: &'static str,
    options: Option<DshOptions>,
) -> MasterMessageOutcome {
    let archived = st.dsh_bridge.archived_session_ids().await;
    let task = st.state.read().await.tasks.iter().find(|t|
        t.id == session_id && t.worker == WorkerKind::Dsh && !t.archived
        && !t.native_session_id.as_ref().is_some_and(|id| archived.contains(id))
    ).cloned();
    let Some(mut task) = task else {
        return clarify_dispatch(st, "会话已归档或不存在，请重新派单。".into()).await;
    };
    if matches!(task.status, TaskStatus::Running | TaskStatus::Queued | TaskStatus::WaitingApproval | TaskStatus::Paused) {
        return clarify_dispatch(st, format!("任务 {} 尚未结束，未重复派单。{}", task.id, task.last_output_preview)).await;
    }
    if source == "wecom" && (task.native_session_id.is_none() || !st.dsh_bridge.is_connected()) {
        return clarify_dispatch(st, "未能连接原会话。请检查 DSH 桌面端和桥接，未新建任务。".into()).await;
    }
    let now = Utc::now().to_rfc3339();
    st.append_message(ChatMessage {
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
    })
    .await;

    let cfg = st.config.read().await.clone();
    if let Some(reply) = maybe_intercept_high_risk(st, &cfg, session_id, &content).await {
        return MasterMessageOutcome { reply, intercepted: true, dispatched_task_id: None, workspace_choices: vec![] };
    }
    task.status = TaskStatus::Running;
    task.last_prompt = content.clone();
    task.last_output_preview = "正在 DSH 桌面端继续执行…".into();
    task.updated_at = Utc::now().to_rfc3339();
    task.error_message = None;
    st.upsert_task(task.clone()).await;
    let reply = format!("已续接 {} 的 DSH 会话（{}）。完成后会在这里回复。", task.project_name, task.id);
    let st_bg = st.clone();
    tokio::spawn(async move {
        run_worker_in_background(st_bg, task, content, options).await;
    });
    MasterMessageOutcome { reply, intercepted: false, dispatched_task_id: Some(session_id.to_owned()), workspace_choices: vec![] }
}

async fn append_assistant_reply(
    st: &Arc<BackendState>,
    session_id: &str,
    content: String,
    thinking: Option<String>,
    dispatch_task_id: Option<String>,
) {
    st.append_message(ChatMessage {
        id: format!("a-{}", Uuid::new_v4().simple()),
        session_id: session_id.to_string(),
        role: "assistant".into(),
        source: None,
        content,
        thinking,
        created_at: Utc::now().to_rfc3339(),
        streaming: None,
        steps: None,
        dispatch_task_id,
        approval_id: None,
        error_card: None,
    })
    .await;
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

async fn resolve_dsh_session_id(
    st: &BackendState,
    workspaces: &[DshWorkspaceInfo],
    workspace_hint: Option<&str>,
    session_hint: &str,
) -> Option<String> {
    let hint = session_hint.trim();
    if hint.is_empty() || !st.dsh_bridge.is_connected() {
        return None;
    }
    let list = tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_list(usize::MAX))
        .await
        .ok()?
        .ok()?;
    let matched_ws = workspace_hint.and_then(|wh| match_workspace(workspaces, wh));
    let pool: Vec<&DshSessionSummary> = match matched_ws {
        Some(ws) => list.iter().filter(|s| session_in_workspace(s, ws)).collect(),
        None => list.iter().collect(),
    };
    if let Some(exact) = pool.iter().find(|s| s.id.eq_ignore_ascii_case(hint)) {
        return Some(exact.id.clone());
    }
    let lower = hint.to_ascii_lowercase();
    let mut matches = pool
        .iter()
        .filter(|s| s.title.to_ascii_lowercase().contains(&lower));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.id.clone())
}

pub(super) async fn build_workspace_context_reply(
    st: &Arc<BackendState>,
    workspace_hint: Option<&str>,
    session_hint: Option<&str>,
    question: &str,
) -> String {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return format!(
            "当前 **DSH 桌面端尚未连接**，暂时无法读取工作区或会话内容。\n\n\
            请在 DSH Desktop 左侧「插件 → 添加插件」安装并启用 `{}`，连入 `{}` 后再试。",
            status.plugin_path_hint, status.bridge_url
        );
    }

    let workspaces = st.dsh_bridge.workspaces_snapshot().await;
    let sessions = match tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_activity())
        .await
    {
        Ok(Ok(all)) => {
            let mut main_sessions: Vec<DshSessionSummary> =
                all.into_iter().filter(|s| !s.is_subagent).collect();
            main_sessions.sort_by(|a, b| {
                b.active
                    .cmp(&a.active)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
            main_sessions
        }
        Ok(Err(err)) => return format!("读取 DSH 会话列表失败：{err}"),
        Err(_) => return "读取 DSH 会话列表超时，请确认桌面端桥接响应正常。".into(),
    };

    let matched_ws = workspace_hint.and_then(|h| match_workspace(&workspaces, h));
    let wants_single = ["最近一条", "最新一条", "最后一条", "刚才的"]
        .iter()
        .any(|kw| question.contains(kw));
    let selected: Vec<&DshSessionSummary> = if let Some(sh) = session_hint.map(str::trim).filter(|s| !s.is_empty()) {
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
                return out;
            }
            if matches.is_empty() {
                let mut out = format!("没有找到与 `{sh}` 匹配的 DSH 会话。");
                if !sessions.is_empty() {
                    out.push_str("\n\n最近会话：\n");
                    for s in sessions.iter().take(5) {
                        out.push_str(&format!("- **{}** (`{}`)\n", s.title, s.id));
                    }
                }
                return out;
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
            return out;
        }
        matches
    } else {
        let take_n = if wants_single { 1 } else { 2 };
        sessions.iter().take(take_n).collect()
    };

    if selected.is_empty() {
        return "DSH 桌面端当前还没有可读取的会话记录。".into();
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
        return format!(
            "读取 DSH 对话失败：{}",
            last_err.unwrap_or_else(|| "未知错误".into())
        );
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
    match chat_with_supervisor(&cfg, &[], None, question, &synthesis_context).await {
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

async fn build_running_sessions_reply(st: &Arc<BackendState>) -> String {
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

    match tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_activity()).await {
        Ok(Ok(all_sessions)) => {
            let running: Vec<&DshSessionSummary> =
                all_sessions.iter().filter(|s| s.active && !s.is_subagent).collect();
            let running_subagents: Vec<&DshSessionSummary> =
                all_sessions.iter().filter(|s| s.active && s.is_subagent).collect();

            if running.is_empty() && running_subagents.is_empty() {
                let total_main = all_sessions.iter().filter(|s| !s.is_subagent).count();
                let mut msg = format!(
                    "当前 DSH 桌面端**没有正在运行中的会话**（已连接，共发现 {total_main} 个空闲/历史会话）。"
                );
                let recent: Vec<&DshSessionSummary> = all_sessions
                    .iter()
                    .filter(|s| !s.is_subagent)
                    .take(5)
                    .collect();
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
                "当前 DSH 桌面端共有 **{}** 个运行中的会话{}：\n\n",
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

async fn build_all_sessions_reply(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return format!(
            "当前 **DSH 桌面端尚未连接**，无法列出历史会话。请在「设置 → DSH 桌面端」确认桥接插件已连入 `{}`。",
            status.bridge_url
        );
    }

    match tokio::time::timeout(Duration::from_secs(6), st.dsh_bridge.session_list(15)).await {
        Ok(Ok(sessions)) => {
            if sessions.is_empty() {
                return "DSH 桌面端当前还没有任何会话记录。".into();
            }
            let mut out = format!("DSH 桌面端最近 **{}** 个会话：\n\n", sessions.len());
            out.push_str("点击侧栏中的 DSH 对话，或输入「查看 DSH 对话 会话ID」读取正文。\n\n");
            for s in sessions {
                let badge = if s.active { "🟢 运行中" } else { "⚪ 空闲" };
                let cwd = s.cwd.as_deref().unwrap_or("未指定目录");
                out.push_str(&format!(
                    "- {badge} **{}** (`{}`) · `{}`\n",
                    s.title, s.id, cwd
                ));
            }
            out
        }
        Ok(Err(err)) => format!("读取 DSH 桌面端会话列表失败：{err}"),
        Err(_) => "读取 DSH 桌面端会话列表超时。".into(),
    }
}

async fn build_workspaces_reply(st: &Arc<BackendState>) -> String {
    let status = st.build_dsh_bridge_status().await;
    if !status.connected {
        return format!(
            "当前 **DSH 桌面端尚未连接**，无法读取工作区列表。请确认桥接插件已连入 `{}`。",
            status.bridge_url
        );
    }
    if status.workspaces.is_empty() {
        return "DSH 桌面端已连接，当前尚未同步到已打开的工作区目录。".into();
    }
    let mut out = format!("DSH 桌面端当前已同步 **{}** 个工作区：\n\n", status.workspaces.len());
    for ws in &status.workspaces {
        out.push_str(&format!("- **{}** · `{}`\n", ws.name, ws.path));
    }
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
    let mut lines = Vec::new();
    if status.connected {
        lines.push(format!(
            "DSH 桌面端：已连接（桥接地址 {}，已同步 {} 个工作区）",
            status.bridge_url, status.workspace_count
        ));
        let sessions = tokio::time::timeout(Duration::from_secs(3), st.dsh_bridge.session_activity())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let mut main_sessions: Vec<DshSessionSummary> =
            sessions.into_iter().filter(|s| !s.is_subagent).collect();
        main_sessions.sort_by(|a, b| {
            b.active
                .cmp(&a.active)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });

        let running_count = main_sessions.iter().filter(|s| s.active).count();
        lines.push(format!(
            "DSH 会话总览：运行中 {running_count} 个，主会话共 {} 个",
            main_sessions.len()
        ));

        if status.workspaces.is_empty() {
            lines.push("已同步工作区：暂无".to_string());
        } else {
            lines.push("已同步工作区及会话：".to_string());
            for ws in &status.workspaces {
                lines.push(format!("- 工作区 **{}** (`{}`)", ws.name, ws.path));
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
            .filter(|s| !status.workspaces.iter().any(|ws| session_in_workspace(s, ws)))
            .take(5)
            .collect();
        if !ungrouped.is_empty() {
            lines.push("- 其他/未归类工作区会话：".to_string());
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
        for t in guard.tasks.iter().take(5) {
            let sid = t
                .native_session_id
                .as_deref()
                .map(|id| format!(" session={id}"))
                .unwrap_or_default();
            lines.push(format!(
                "- {} [{}] (DSH 桌面端{sid}): {} [{:?}]",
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
    )
    .await;
    Json(task).into_response()
}

async fn spawn_worker_task(
    st: Arc<BackendState>,
    worker: WorkerKind,
    prompt: String,
    repo_root: String,
    isolate: bool,
    native_session_id: Option<String>,
    source: &str,
    options: Option<DshOptions>,
) -> WorkerTask {
    let id = {
        let mut guard = st.state.write().await;
        let num = guard.task_counter;
        guard.task_counter += 1;
        format!("t-{num}")
    };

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
    let bound_session = native_session_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let now = Utc::now().to_rfc3339();
    let task = WorkerTask {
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
        created_at: now.clone(),
        updated_at: now.clone(),
    };

    st.upsert_task(task.clone()).await;
    st.add_activity(ActivityEvent {
        id: format!("act-{}", Uuid::new_v4().simple()),
        kind: "dispatch".into(),
        title: format!("派发任务 {id} 至 {}", worker.display_name()),
        detail: task.title.clone(),
        session_id: Some(id.clone()),
        worker: Some(worker),
        timestamp: now.clone(),
    })
    .await;

    // Seed initial user turn inside worker thread
    st.append_message(ChatMessage {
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
    })
    .await;

    // Post inline dispatch card inside ChaoBot master stream
    let session_note = bound_session
        .as_deref()
        .map(|sid| format!("，续接会话 `{sid}`"))
        .unwrap_or_default();
    let branch_note = branch_name
        .as_ref()
        .map(|b| format!("，分支 `{b}`"))
        .unwrap_or_default();
    st.append_message(ChatMessage {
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
    })
    .await;

    let st_bg = st.clone();
    let task_bg = task.clone();
    tokio::spawn(async move {
        run_worker_in_background(st_bg, task_bg, prompt, options).await;
    });

    task
}

async fn run_worker_in_background(st: Arc<BackendState>, mut task: WorkerTask, prompt: String, options: Option<DshOptions>) {
    let cfg = st.config.read().await.clone();

    let started = Instant::now();
    let res = run_dsh_desktop_turn(
        &st.dsh_bridge,
        &prompt,
        &task.working_dir,
        task.native_session_id.as_deref(),
        cfg.safety.turn_timeout_secs,
        options.as_ref(),
        Some((&st, &task.id)),
    ).await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if let Some(current) = st.state.read().await.tasks.iter().find(|t| t.id == task.id) {
        if current.status == TaskStatus::Cancelled { return; }
        task.archived = current.archived;
        task.native_session_id = current.native_session_id.clone();
    }
    match res {
        Ok(out) => {
            let (diff_summary, diff_patch) = collect_git_diff(&task.working_dir).await;
            task.native_session_id = Some(out.session_id.clone());
            task.status = TaskStatus::Completed;
            task.unread = true;
            task.updated_at = Utc::now().to_rfc3339();
            task.diff_summary = diff_summary.clone();
            task.diff_patch = diff_patch;
            task.terminal_tail = Some(out.terminal_tail);
            task.last_output_preview = out
                .reply
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("执行完成")
                .chars()
                .take(80)
                .collect();
            st.upsert_task(task.clone()).await;

            st.append_message(ChatMessage {
                id: format!("wa-{}", Uuid::new_v4().simple()),
                session_id: task.id.clone(),
                role: "assistant".into(),
                source: None,
                content: out.reply.clone(),
                thinking: out.thinking,
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: Some(vec![ExecutionStep {
                    id: format!("st-{}", Uuid::new_v4().simple()),
                    tool: task.worker.display_name().into(),
                    summary: format!(
                        "在 {} 会话 {} 完成执行 ({})", task.worker.display_name(),
                        out.session_id, task.working_dir
                    ),
                    duration_ms: elapsed_ms,
                    status: "done".into(),
                    output: None,
                }]),
                dispatch_task_id: None,
                approval_id: None,
                error_card: None,
            })
            .await;

            st.add_activity(ActivityEvent {
                id: format!("act-{}", Uuid::new_v4().simple()),
                kind: "completed".into(),
                title: format!("任务 {} 执行完成", task.id),
                detail: diff_summary
                    .clone()
                    .unwrap_or_else(|| task.last_output_preview.clone()),
                session_id: Some(task.id.clone()),
                worker: Some(task.worker),
                timestamp: Utc::now().to_rfc3339(),
            })
            .await;

            let diff_note = diff_summary
                .as_deref()
                .map(|d| format!(" · 变更：{d}"))
                .unwrap_or_default();
            append_assistant_reply(
                &st,
                "chaobot",
                format!(
                    "任务 `{}`（工作区 `{}`）已完成{diff_note}。\n\n{}",
                    task.id, task.project_name, out.reply
                ),
                None,
                Some(task.id.clone()),
            )
            .await;
        }
        Err(err_msg) => {
            task.status = TaskStatus::Failed;
            task.unread = true;
            task.error_message = Some(err_msg.clone());
            task.last_output_preview = err_msg.clone();
            task.updated_at = Utc::now().to_rfc3339();
            st.upsert_task(task.clone()).await;

            st.append_message(ChatMessage {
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
            })
            .await;

            let short_err: String = err_msg.chars().take(180).collect();
            append_assistant_reply(
                &st,
                "chaobot",
                format!(
                    "任务 `{}`（工作区 `{}`）执行失败：{short_err}",
                    task.id, task.project_name
                ),
                None,
                Some(task.id.clone()),
            )
            .await;
        }
    }
}

#[derive(Deserialize)]
struct ControlTaskBody {
    action: String,
}

async fn post_control_task(
    State(st): State<Arc<BackendState>>,
    Path(task_id): Path<String>,
    Json(body): Json<ControlTaskBody>,
) -> impl IntoResponse {
    let task_opt = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id == task_id && t.worker == WorkerKind::Dsh)
        .cloned();

    let Some(mut task) = task_opt else {
        return (StatusCode::NOT_FOUND, Json(json!({ "ok": false }))).into_response();
    };

    let now = Utc::now().to_rfc3339();
    match body.action.as_str() {
        "pause" => {
            task.status = TaskStatus::Paused;
            task.last_output_preview = "任务已暂停".into();
        }
        "cancel" => {
            if let Some(sid) = task.native_session_id.as_deref().filter(|_| task.worker == WorkerKind::Dsh) {
                let _ = st.dsh_bridge.session_cancel(sid).await;
            }
            task.status = TaskStatus::Cancelled;
            task.last_output_preview = "任务已取消".into();
        }
        "archive" => {
            task.archived = true;
        }
        "unarchive" => {
            task.archived = false;
        }
        "cleanup_worktree" => {
            if let Some(wt) = task.worktree_path.clone() {
                let _ = cleanup_worktree(&task.repo_root, &wt).await;
                task.worktree_path = None;
                task.last_output_preview = "隔离 git worktree 已清理释放".into();
            }
        }
        "resume" | "retry" => {
            task.status = TaskStatus::Running;
            task.last_output_preview = format!("正在 {} 重新执行任务…", task.worker.display_name());
            task.updated_at = now.clone();
            st.upsert_task(task.clone()).await;
            let prompt = task.last_prompt.clone();
            let st_bg = st.clone();
            let task_bg = task.clone();
            tokio::spawn(async move {
                run_worker_in_background(st_bg, task_bg, prompt, None).await;
            });
            return Json(task).into_response();
        }
        _ => {}
    }

    task.updated_at = now;
    st.upsert_task(task.clone()).await;
    Json(task).into_response()
}

#[derive(Deserialize)]
struct ApprovalDecisionBody {
    decision: String,
    note: Option<String>,
}

async fn post_approval_decision(
    State(st): State<Arc<BackendState>>,
    Path(approval_id): Path<String>,
    Json(body): Json<ApprovalDecisionBody>,
) -> impl IntoResponse {
    let apr_opt = {
        let mut guard = st.state.write().await;
        if let Some(apr) = guard.approvals.get_mut(&approval_id) {
            if apr.status != "pending" {
                return Json(json!({ "ok": true, "alreadyResolved": true }));
            }
            apr.status = body.decision.clone();
            apr.decided_at = Some(Utc::now().to_rfc3339());
            apr.note = body.note.clone().filter(|s| !s.trim().is_empty());
            Some(apr.clone())
        } else {
            None
        }
    };

    let Some(apr) = apr_opt else {
        return Json(json!({ "ok": false, "message": "未找到对应的审批记录" }));
    };

    st.persist_state().await;
    let _ = st
        .events_tx
        .send(WsServerEvent::ApprovalResolved { approval: apr.clone() });

    let approved = body.decision == "approved";
    st.push_log(format!(
        "INFO chaobot::audit — 审批 {} 决策：{} ({})",
        apr.id,
        if approved { "同意执行" } else { "拒绝拦截" },
        apr.command_preview
    ))
    .await;

    let target_task = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id == apr.task_id)
        .cloned();
    if let Some(mut task) = target_task {
        task.status = if approved {
            TaskStatus::Running
        } else {
            TaskStatus::Paused
        };
        task.updated_at = Utc::now().to_rfc3339();
        task.last_output_preview = if approved {
            format!("已放行执行 {}", apr.action_label)
        } else {
            format!("已拒绝拦截 {}", apr.action_label)
        };
        st.upsert_task(task).await;
    }

    if approved {
        let st_bg = st.clone();
        let apr_bg = apr.clone();
        tokio::spawn(async move {
            let result =
                run_approved_shell_command(&apr_bg.command_preview, &apr_bg.target_path).await;
            let task = st_bg.state.read().await.tasks.iter()
                .find(|t| t.id == apr_bg.task_id && t.status == TaskStatus::Running).cloned();
            if let Some(mut task) = task {
                task.status = if result.is_ok() { TaskStatus::Completed } else { TaskStatus::Failed };
                task.updated_at = Utc::now().to_rfc3339();
                task.last_output_preview = if result.is_ok() { "已执行审批命令" } else { "审批命令执行失败" }.into();
                st_bg.upsert_task(task).await;
            }
            let reply_text = match result {
                Ok(out) => format!(
                    "已按你的审批放行并执行完成：\n\n`{}`\n\n输出摘要：{}",
                    apr_bg.command_preview,
                    out.chars().take(600).collect::<String>()
                ),
                Err(err) => format!(
                    "已放行但命令返回异常：`{}`\n\n原因：{}",
                    apr_bg.command_preview, err
                ),
            };
            st_bg
                .append_message(ChatMessage {
                    id: format!("ap-{}", Uuid::new_v4().simple()),
                    session_id: apr_bg.task_id.clone(),
                    role: "assistant".into(),
                    source: None,
                    content: reply_text,
                    thinking: None,
                    created_at: Utc::now().to_rfc3339(),
                    streaming: None,
                    steps: None,
                    dispatch_task_id: None,
                    approval_id: None,
                    error_card: None,
                })
                .await;
        });
    }

    Json(json!({ "ok": true }))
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
    {
        let mut guard = st.state.write().await;
        guard.routines.insert(0, item.clone());
    }
    st.persist_state().await;
    let _ = st
        .events_tx
        .send(WsServerEvent::RoutineUpdated { routine: item.clone() });
    Json(item)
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
    let updated = {
        let mut guard = st.state.write().await;
        guard.routines.iter_mut().find(|r| r.id == id).map(|r| {
            r.enabled = body.enabled;
            r.next_run_label = if body.enabled {
                r.cron_label.clone()
            } else {
                "已暂停".into()
            };
            r.clone()
        })
    };
    if let Some(item) = updated {
        st.persist_state().await;
        let _ = st
            .events_tx
            .send(WsServerEvent::RoutineUpdated { routine: item.clone() });
        Json(json!({ "ok": true, "routine": item }))
    } else {
        Json(json!({ "ok": false }))
    }
}

async fn post_run_routine(
    State(st): State<Arc<BackendState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let routine_opt = {
        let mut guard = st.state.write().await;
        guard.routines.iter_mut().find(|r| r.id == id).map(|r| {
            r.running = true;
            r.clone()
        })
    };

    let Some(routine) = routine_opt else {
        return Json(json!({ "ok": false }));
    };

    let _ = st.events_tx.send(WsServerEvent::RoutineUpdated {
        routine: routine.clone(),
    });

    let st_bg = st.clone();
    tokio::spawn(async move {
        let prompt = format!("例行检查任务「{}」：{}", routine.name, routine.description);
        let outcome =
            run_dsh_desktop_turn(&st_bg.dsh_bridge, &prompt, &routine.repo_root, None, 300, None, None).await;
        let now = Utc::now().to_rfc3339();
        let updated = {
            let mut guard = st_bg.state.write().await;
            guard.routines.iter_mut().find(|r| r.id == routine.id).map(|r| {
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
                r.clone()
            })
        };
        if let Some(item) = updated {
            st_bg.persist_state().await;
            let _ = st_bg
                .events_tx
                .send(WsServerEvent::RoutineUpdated { routine: item });
        }
    });

    Json(json!({ "ok": true }))
}

async fn ws_events(ws: WebSocketUpgrade, State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_client(socket, st))
}

async fn handle_ws_client(socket: WebSocket, st: Arc<BackendState>) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = st.events_tx.subscribe();

    // Immediately push current health & DSH bridge snapshot upon connect
    let initial_health = WsServerEvent::HealthUpdate {
        health: st.build_health().await,
    };
    if let Ok(payload) = serde_json::to_string(&initial_health) {
        let _ = sender.send(Message::Text(payload.into())).await;
    }
    let initial_bridge = WsServerEvent::DshBridgeUpdate {
        dsh_bridge: st.build_dsh_bridge_status().await,
    };
    if let Ok(payload) = serde_json::to_string(&initial_bridge) {
        let _ = sender.send(Message::Text(payload.into())).await;
    }

    let send_task = tokio::spawn(async move {
        while let Ok(evt) = rx.recv().await {
            if let Ok(payload) = serde_json::to_string(&evt) {
                if sender.send(Message::Text(payload.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    while let Some(Ok(msg)) = receiver.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }

    send_task.abort();
}

#[allow(dead_code)]
fn _touch(_v: Value) {}
