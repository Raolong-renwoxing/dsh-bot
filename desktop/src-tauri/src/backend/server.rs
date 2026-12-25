use crate::backend::dsh_bridge::{
    run_dsh_desktop_turn, sync_dsh_bridge_file_config, DshSessionSummary,
};
use crate::backend::llm::{chat_with_supervisor, probe_model};
use crate::backend::models::{
    ActivityEvent, ApprovalRequest, ChatMessage, ConfigUpdatePayload, ConnectivityTestResult,
    ExecutionStep, InlineErrorCardData, RoutineItem, StoredConfig, StoredModelConfig,
    StoredWeComConfig, TaskStatus, ToolsConfig, WorkerKind, WorkerTask, WsServerEvent,
};
use crate::backend::risk::{assess_input, RiskAssessment};
use crate::backend::routing::{route_master_message, MasterIntent};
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
        .route("/api/dsh/sessions", get(get_dsh_sessions))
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
    content: String,
    #[allow(dead_code)]
    worker: Option<WorkerKind>,
    repo_root: Option<String>,
    force_dispatch: Option<bool>,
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

    let now = Utc::now().to_rfc3339();
    let user_msg_id = format!("u-{}", Uuid::new_v4().simple());
    st.append_message(ChatMessage {
        id: user_msg_id.clone(),
        session_id: session_id.clone(),
        role: "user".into(),
        source: Some("desktop".into()),
        content: content.clone(),
        thinking: None,
        created_at: now.clone(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;

    // A transcript request is read-only, including when its title contains an action verb.
    if session_id == "chaobot" && !body.force_dispatch.unwrap_or(false) {
        if let Some(query) = transcript_query(&content) {
            tokio::spawn(async move {
                let reply = match tokio::time::timeout(Duration::from_secs(12), read_transcript(&st, &query)).await {
                    Ok(Ok(text)) => text,
                    Ok(Err(err)) => format!("读取 DSH 对话失败：{err}"),
                    Err(_) => "读取 DSH 对话超时，请检查桌面端桥接。".into(),
                };
                append_assistant_reply(&st, "chaobot", reply, None).await;
            });
            return Json(json!({"ok":true}));
        }
    }

    let cfg = st.config.read().await.clone();

    // Check high-risk gate first when strong approval is enabled
    if cfg.safety.require_high_risk_approval {
        if let RiskAssessment::HighRisk {
            category,
            command_preview,
            reason,
        } = assess_input(&content)
        {
            if cfg.safety.high_risk_actions.contains(&category) {
                let target_task = if session_id != "chaobot" {
                    st.state
                        .read()
                        .await
                        .tasks
                        .iter()
                        .find(|t| t.id == session_id)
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
                    task_id: task_id.clone(),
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

                st.append_message(ChatMessage {
                    id: format!("a-{}", Uuid::new_v4().simple()),
                    session_id: session_id.clone(),
                    role: "assistant".into(),
                    source: None,
                    content: format!(
                        "检测到高风险操作 **{}**，已按安全策略暂停执行，请确认是否放行：",
                        category.label_zh()
                    ),
                    thinking: None,
                    created_at: Utc::now().to_rfc3339(),
                    streaming: None,
                    steps: None,
                    dispatch_task_id: None,
                    approval_id: Some(apr_id),
                    error_card: None,
                })
                .await;
                return Json(json!({ "ok": true, "intercepted": true }));
            }
        }
    }

    // Master ChaoBot chat: two-layer intent routing (control-plane query vs chat vs DSH Desktop task)
    if session_id == "chaobot" {
        let force_dispatch = body.force_dispatch.unwrap_or(false);
        let requested_repo = body.repo_root.clone();
        let st_bg = Arc::clone(&st);

        tokio::spawn(async move {
            let cfg_snap = st_bg.config.read().await.clone();
            let intent = route_master_message(&cfg_snap, &content, force_dispatch).await;
            st_bg
                .push_log(format!("INFO chaobot::router — 意图识别结果：{intent:?}"))
                .await;

            match intent {
                MasterIntent::ListRunningSessions => {
                    let reply = build_running_sessions_reply(&st_bg).await;
                    append_assistant_reply(&st_bg, "chaobot", reply, None).await;
                }
                MasterIntent::ListAllSessions => {
                    let reply = build_all_sessions_reply(&st_bg).await;
                    append_assistant_reply(&st_bg, "chaobot", reply, None).await;
                }
                MasterIntent::ListWorkspaces => {
                    let reply = build_workspaces_reply(&st_bg).await;
                    append_assistant_reply(&st_bg, "chaobot", reply, None).await;
                }
                MasterIntent::DshStatus => {
                    let reply = build_dsh_status_reply(&st_bg).await;
                    append_assistant_reply(&st_bg, "chaobot", reply, None).await;
                }
                MasterIntent::DispatchDshTask { task_prompt } => {
                    let repo_root = requested_repo
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| cfg_snap.tools.default_repo_root.clone());
                    let _ = spawn_worker_task(
                        st_bg,
                        WorkerKind::Dsh,
                        task_prompt,
                        repo_root,
                        cfg_snap.safety.isolate_worktrees_by_default,
                    )
                    .await;
                }
                MasterIntent::Chat => {
                    let history = {
                        let guard = st_bg.state.read().await;
                        guard.messages.get("chaobot").cloned().unwrap_or_default()
                    };
                    let live_context = build_live_supervisor_context(&st_bg).await;

                    match chat_with_supervisor(
                        &cfg_snap,
                        &history,
                        Some(&user_msg_id),
                        &content,
                        &live_context,
                    )
                    .await
                    {
                        Ok(reply) => {
                            append_assistant_reply(&st_bg, "chaobot", reply.content, reply.thinking)
                                .await;
                        }
                        Err(err_msg) => {
                            st_bg
                                .append_message(ChatMessage {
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
                                        reason: err_msg,
                                        fix_label: "前往配置大模型".into(),
                                        fix_tab: "model".into(),
                                    }),
                                })
                                .await;
                        }
                    }
                }
            }
        });

        return Json(json!({ "ok": true }));
    }

    // Worker session follow-up (continues inside the bound DSH Desktop session)
    let task_opt = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id == session_id)
        .cloned();
    if let Some(mut task) = task_opt {
        task.status = TaskStatus::Running;
        task.last_prompt = content.clone();
        task.last_output_preview = "正在 DSH 桌面端继续执行追问指令…".into();
        task.updated_at = Utc::now().to_rfc3339();
        st.upsert_task(task.clone()).await;

        let st_bg = st.clone();
        tokio::spawn(async move {
            run_worker_in_background(st_bg, task, content).await;
        });
    }

    Json(json!({ "ok": true }))
}

async fn append_assistant_reply(
    st: &Arc<BackendState>,
    session_id: &str,
    content: String,
    thinking: Option<String>,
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
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;
}

fn transcript_query(content: &str) -> Option<String> {
    let lower = content.to_ascii_lowercase();
    let lower = lower.trim_end_matches(['？', '?', '。']);
    for prefix in [
        "查看 dsh 对话",
        "读取 dsh 对话",
        "查看 dsh 会话",
        "打开 dsh 对话",
        "查看dsh对话",
        "查看dsh会话",
    ] {
        if let Some(query) = lower.strip_prefix(prefix) {
            let query = query.trim_matches([' ', '：', ':', '《', '》']);
            if matches!(query, "最近一条" | "最新一条" | "最近" | "最新") {
                return Some(String::new());
            }
            if !query.is_empty() && query != "列表" {
                return Some(query.to_owned());
            }
        }
    }
    if lower.contains("dsh")
        && ["在聊什么", "聊了什么", "说了什么"]
            .iter()
            .any(|s| lower.contains(s))
    {
        return Some(String::new());
    }
    if lower.contains("dsh")
        && (lower.contains("对话") || lower.contains("会话"))
        && ["最近一", "最新一", "最后一", "刚才的", "最近的对话内容"]
            .iter()
            .any(|s| lower.contains(s))
        && !lower.contains("运行")
    {
        return Some(String::new());
    }
    None
}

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

#[cfg(test)]
#[test]
fn transcript_queries_are_distinct_from_lists_and_tasks() {
    assert_eq!(
        transcript_query("查看 DSH 对话 ABC").as_deref(),
        Some("abc")
    );
    assert_eq!(
        transcript_query("DSH 最近一条会话是什么？").as_deref(),
        Some("")
    );
    assert_eq!(transcript_query("查看 DSH 对话列表"), None);
    assert_eq!(transcript_query("查看 DSH 当前运行的会话"), None);
    assert_eq!(transcript_query("让 DSH 修复会话列表"), None);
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
        if let Ok(Ok(sessions)) =
            tokio::time::timeout(Duration::from_secs(3), st.dsh_bridge.session_activity()).await
        {
            let running: Vec<&DshSessionSummary> =
                sessions.iter().filter(|s| s.active).collect();
            if running.is_empty() {
                lines.push(format!(
                    "DSH 桌面端当前运行中会话：0 个（总会话 {} 个）",
                    sessions.len()
                ));
            } else {
                lines.push(format!("DSH 桌面端当前运行中会话（{} 个）：", running.len()));
                for s in running.iter().take(6) {
                    lines.push(format!(
                        "- {} ({}) cwd={}",
                        s.title,
                        s.id,
                        s.cwd.as_deref().unwrap_or("未指定")
                    ));
                }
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
            lines.push(format!(
                "- {} (DSH 桌面端): {} [{:?}]",
                t.id, t.title, t.status
            ));
        }
    }
    lines.join("\n")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DispatchTaskBody {
    #[allow(dead_code)]
    worker: Option<WorkerKind>,
    prompt: String,
    repo_root: Option<String>,
    isolate_worktree: Option<bool>,
}

async fn post_dispatch_task(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<DispatchTaskBody>,
) -> impl IntoResponse {
    let cfg = st.config.read().await.clone();
    let repo_root = body
        .repo_root
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(cfg.tools.default_repo_root);
    let isolate = body
        .isolate_worktree
        .unwrap_or(cfg.safety.isolate_worktrees_by_default);

    let task = spawn_worker_task(st, WorkerKind::Dsh, body.prompt, repo_root, isolate).await;
    Json(task)
}

async fn spawn_worker_task(
    st: Arc<BackendState>,
    worker: WorkerKind,
    prompt: String,
    repo_root: String,
    isolate: bool,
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

    let now = Utc::now().to_rfc3339();
    let task = WorkerTask {
        id: id.clone(),
        title,
        worker,
        project_name,
        repo_root,
        working_dir: working_dir.clone(),
        worktree_path,
        branch_name: branch_name.clone(),
        native_session_id: None,
        status: TaskStatus::Running,
        archived: false,
        unread: false,
        last_prompt: prompt.clone(),
        last_output_preview: format!("正在通过 {} 桥接执行任务…", worker.display_name()),
        diff_summary: None,
        diff_patch: None,
        terminal_tail: Some(vec![format!(
            "[{}] 已派发 {} 至工作区 {}",
            chrono::Local::now().format("%H:%M:%S"),
            worker.display_name(),
            working_dir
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
        source: Some("desktop".into()),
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
    st.append_message(ChatMessage {
        id: format!("ack-{}", Uuid::new_v4().simple()),
        session_id: "chaobot".into(),
        role: "assistant".into(),
        source: None,
        content: format!(
            "已派发给 **{}** 在本机后台执行{}，点击下方任务卡可随时查看实时进展与 Diff：",
            worker.display_name(),
            branch_name
                .as_ref()
                .map(|b| format!("（分支 `{b}`）"))
                .unwrap_or_default()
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
        run_worker_in_background(st_bg, task_bg, prompt).await;
    });

    task
}

async fn run_worker_in_background(st: Arc<BackendState>, mut task: WorkerTask, prompt: String) {
    let cfg = st.config.read().await.clone();

    let started = Instant::now();
    let res = run_dsh_desktop_turn(
        &st.dsh_bridge,
        &prompt,
        &task.working_dir,
        task.native_session_id.as_deref(),
        cfg.safety.turn_timeout_secs,
    )
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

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
                content: out.reply,
                thinking: out.thinking,
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: Some(vec![ExecutionStep {
                    id: format!("st-{}", Uuid::new_v4().simple()),
                    tool: task.worker.display_name().into(),
                    summary: format!(
                        "在 DSH 桌面端会话 {} 完成执行 ({})",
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
                detail: diff_summary.unwrap_or_else(|| task.last_output_preview.clone()),
                session_id: Some(task.id.clone()),
                worker: Some(task.worker),
                timestamp: Utc::now().to_rfc3339(),
            })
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
                    reason: err_msg,
                    fix_label: "检查 DSH 桌面端桥接".into(),
                    fix_tab: "tools".into(),
                }),
            })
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
        .find(|t| t.id == task_id)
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
            if let Some(sid) = task.native_session_id.as_deref() {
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
            task.last_output_preview = "正在 DSH 桌面端重新执行任务…".into();
            task.updated_at = now.clone();
            st.upsert_task(task.clone()).await;
            let prompt = task.last_prompt.clone();
            let st_bg = st.clone();
            let task_bg = task.clone();
            tokio::spawn(async move {
                run_worker_in_background(st_bg, task_bg, prompt).await;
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

    if approved {
        let st_bg = st.clone();
        let apr_bg = apr.clone();
        tokio::spawn(async move {
            let result =
                run_approved_shell_command(&apr_bg.command_preview, &apr_bg.target_path).await;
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

    if let Some(mut task) = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id == apr.task_id)
        .cloned()
    {
        task.status = if approved {
            TaskStatus::Completed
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
            run_dsh_desktop_turn(&st_bg.dsh_bridge, &prompt, &routine.repo_root, None, 300).await;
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
