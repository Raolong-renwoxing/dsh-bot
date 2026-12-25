use crate::backend::llm::{chat_with_supervisor, probe_model, probe_wecom};
use crate::backend::models::{
    ActivityEvent, ApprovalRequest, ChatMessage, ConfigUpdatePayload, ConnectivityTestResult,
    ExecutionStep, InlineErrorCardData, RoutineItem, StoredConfig, StoredModelConfig,
    StoredWeComConfig, TaskStatus, WorkerKind, WorkerTask, WsServerEvent,
};
use crate::backend::risk::{assess_input, RiskAssessment};
use crate::backend::state::BackendState;
use crate::backend::tools::{
    cleanup_worktree, execute_worker_turn, prepare_workspace, run_approved_shell_command,
    scan_all_tools,
};
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

pub async fn start_loopback_server(state: Arc<BackendState>) {
    let app = Router::new()
        .route("/api/health", get(get_health))
        .route("/api/bootstrap", get(get_bootstrap))
        .route("/api/config", get(get_config))
        .route("/api/config", put(put_config))
        .route("/api/test/model", post(post_test_model))
        .route("/api/test/wecom", post(post_test_wecom))
        .route("/api/tools/scan", post(post_scan_tools))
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
        .layer(middleware::from_fn(loopback_cors_middleware))
        .with_state(state.clone());

    let addr = SocketAddr::from(([127, 0, 0, 1], 8787));
    match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => {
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
            corp_id: payload.wecom.corp_id,
            agent_id: payload.wecom.agent_id,
            bot_id: payload.wecom.bot_id,
            secret: next_wecom_secret,
            allowed_user_id: payload.wecom.allowed_user_id,
        },
        tools: payload.tools,
        safety: payload.safety,
    };

    let tools_changed = prev.tools.claude_bin != next_cfg.tools.claude_bin
        || prev.tools.codex_bin != next_cfg.tools.codex_bin
        || prev.tools.dsh_bin != next_cfg.tools.dsh_bin;

    match st.save_config_atomic(next_cfg.clone()).await {
        Ok(()) => {
            if tools_changed {
                let scans = scan_all_tools(&next_cfg).await;
                *st.tool_scans.write().await = scans;
            }
            let health = st.build_health().await;
            let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
            Json(json!({
                "ok": true,
                "config": next_cfg.to_masked(),
                "message": "临时配置探活通过，已安全持久化并热生效。"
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
    corp_id: String,
    agent_id: String,
    secret: Option<String>,
    allowed_user_id: String,
}

async fn post_test_wecom(
    State(st): State<Arc<BackendState>>,
    Json(body): Json<TestWeComBody>,
) -> impl IntoResponse {
    let stored_secret = st.config.read().await.wecom.secret.clone();
    let effective_secret = body
        .secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(stored_secret);

    let res = probe_wecom(
        &body.corp_id,
        &body.agent_id,
        &effective_secret,
        &body.allowed_user_id,
    )
    .await;
    if res.ok {
        *st.wecom_latency_ms.write().await = Some(res.latency_ms);
        let health = st.build_health().await;
        let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
    }
    Json(res)
}

async fn post_scan_tools(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    let cfg = st.config.read().await.clone();
    let scans = scan_all_tools(&cfg).await;
    *st.tool_scans.write().await = scans.clone();
    st.push_log("INFO chaobot::tools — 已完成本机 Claude Code / Codex / DSH 扫描")
        .await;
    let health = st.build_health().await;
    let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
    Json(scans)
}

async fn post_daemon_restart(State(st): State<Arc<BackendState>>) -> impl IntoResponse {
    let cfg = st.config.read().await.clone();
    let scans = scan_all_tools(&cfg).await;
    *st.tool_scans.write().await = scans;
    st.push_log("INFO chaobot::daemon — 本机服务状态已刷新并重新探测 CLI 环境")
        .await;
    let health = st.build_health().await;
    let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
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
    st.append_message(ChatMessage {
        id: format!("u-{}", Uuid::new_v4().simple()),
        session_id: session_id.clone(),
        role: "user".into(),
        source: Some("desktop".into()),
        content: content.clone(),
        created_at: now.clone(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;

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
                        cfg.tools.default_worker,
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

    // Master ChaoBot chat vs Worker follow-up
    if session_id == "chaobot" {
        let should_dispatch = body.force_dispatch.unwrap_or(false)
            || body.worker.is_some()
            || is_dispatch_intent(&content);

        if should_dispatch {
            let worker = body
                .worker
                .unwrap_or_else(|| WorkerKind::detect_from_prompt(&content, cfg.tools.default_worker));
            let repo_root = body
                .repo_root
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| cfg.tools.default_repo_root.clone());
            let task = spawn_worker_task(
                st.clone(),
                worker,
                content,
                repo_root,
                cfg.safety.isolate_worktrees_by_default,
            )
            .await;
            return Json(json!({ "ok": true, "taskId": task.id }));
        }

        // Direct supervisor LLM conversation
        let st_bg = st.clone();
        tokio::spawn(async move {
            let (history, summary) = {
                let guard = st_bg.state.read().await;
                let hist = guard.messages.get("chaobot").cloned().unwrap_or_default();
                let sum = if guard.tasks.is_empty() {
                    "暂无运行中的 Worker 任务。".to_string()
                } else {
                    guard
                        .tasks
                        .iter()
                        .take(5)
                        .map(|t| format!("- {} ({:?}): {} [{:?}]", t.id, t.worker, t.title, t.status))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                (hist, sum)
            };

            let cfg_snap = st_bg.config.read().await.clone();
            match chat_with_supervisor(&cfg_snap, &history, &content, &summary).await {
                Ok(reply) => {
                    st_bg
                        .append_message(ChatMessage {
                            id: format!("a-{}", Uuid::new_v4().simple()),
                            session_id: "chaobot".into(),
                            role: "assistant".into(),
                            source: None,
                            content: reply,
                            created_at: Utc::now().to_rfc3339(),
                            streaming: None,
                            steps: None,
                            dispatch_task_id: None,
                            approval_id: None,
                            error_card: None,
                        })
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
        });

        return Json(json!({ "ok": true }));
    }

    // Worker session follow-up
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
        task.last_output_preview = "正在本机执行追问指令…".into();
        task.updated_at = Utc::now().to_rfc3339();
        st.upsert_task(task.clone()).await;

        let st_bg = st.clone();
        tokio::spawn(async move {
            run_worker_in_background(st_bg, task, content).await;
        });
    }

    Json(json!({ "ok": true }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DispatchTaskBody {
    worker: WorkerKind,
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

    let task = spawn_worker_task(st, body.worker, body.prompt, repo_root, isolate).await;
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
        native_session_id: Some(format!("{}_{}", worker.display_name().to_ascii_lowercase().replace(' ', "_"), &id)),
        status: TaskStatus::Running,
        archived: false,
        unread: false,
        last_prompt: prompt.clone(),
        last_output_preview: format!("正在本机调用 {} 执行任务…", worker.display_name()),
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
    let bin = match task.worker {
        WorkerKind::Claude => cfg.tools.claude_bin.clone(),
        WorkerKind::Codex => cfg.tools.codex_bin.clone(),
        WorkerKind::Dsh => cfg.tools.dsh_bin.clone(),
    };

    let started = Instant::now();
    let res = execute_worker_turn(
        task.worker,
        &bin,
        &prompt,
        &task.working_dir,
        cfg.safety.turn_timeout_secs,
    )
    .await;
    let elapsed_ms = started.elapsed().as_millis() as u64;

    match res {
        Ok(out) => {
            task.status = TaskStatus::Completed;
            task.unread = true;
            task.updated_at = Utc::now().to_rfc3339();
            task.diff_summary = out.diff_summary.clone();
            task.diff_patch = out.diff_patch;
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
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: Some(vec![ExecutionStep {
                    id: format!("st-{}", Uuid::new_v4().simple()),
                    tool: task.worker.display_name().into(),
                    summary: format!("在本机工作区完成执行 ({})", task.working_dir),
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
                detail: out
                    .diff_summary
                    .unwrap_or_else(|| task.last_output_preview.clone()),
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
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: None,
                dispatch_task_id: None,
                approval_id: None,
                error_card: Some(InlineErrorCardData {
                    id: format!("ec-{}", Uuid::new_v4().simple()),
                    title: format!("{} 本次执行受阻", task.worker.display_name()),
                    reason: err_msg,
                    fix_label: "检查本机工具配置".into(),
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
            task.last_output_preview = "正在重新执行任务…".into();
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
    worker: WorkerKind,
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
        worker: body.worker,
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
        let cfg = st_bg.config.read().await.clone();
        let bin = match routine.worker {
            WorkerKind::Claude => cfg.tools.claude_bin.clone(),
            WorkerKind::Codex => cfg.tools.codex_bin.clone(),
            WorkerKind::Dsh => cfg.tools.dsh_bin.clone(),
        };
        let prompt = format!("例行检查任务「{}」：{}", routine.name, routine.description);
        let outcome = execute_worker_turn(routine.worker, &bin, &prompt, &routine.repo_root, 300).await;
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

    // Immediately push current health snapshot upon connect
    let initial = WsServerEvent::HealthUpdate {
        health: st.build_health().await,
    };
    if let Ok(payload) = serde_json::to_string(&initial) {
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

fn is_dispatch_intent(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    lower.contains("claude")
        || lower.contains("codex")
        || lower.contains("dsh")
        || content.contains("派单")
        || content.contains("开个任务")
        || content.contains("帮我改")
        || content.contains("排查")
        || content.contains("补全单测")
        || content.contains("重构")
}

#[allow(dead_code)]
fn _touch(_v: Value) {}
