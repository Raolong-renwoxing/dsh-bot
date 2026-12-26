//! Fault injection uses temporary state, loopback providers and harmless marker files only.
use super::*;
use crate::backend::models::{ApprovalExecution, PersistedState, TaskStatus, WorkerTask};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroclaw_api::Memory as _;

fn input(text: &str) -> MasterMessageInput {
    MasterMessageInput {
        content: text.into(),
        source: "desktop",
        repo_root: None,
        force_dispatch: false,
        dsh_options: None,
        worker: None,
    }
}

pub(super) async fn reopen(st: Arc<BackendState>) -> Arc<BackendState> {
    let dir = st.data_dir.clone();
    // A terminal event is observable just before the background task returns.
    // Simulate process exit, not concurrent instances (tested separately).
    let old = Arc::downgrade(&st);
    drop(st);
    timeout(Duration::from_secs(3), async {
        while old.strong_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("old backend still owns the state directory");
    let st = BackendState::init_at(dir).await;
    st.config.write().await.tools.dsh_bridge_token.clear();
    st
}

async fn decide(st: &Arc<BackendState>, id: &str, decision: &str) -> Response {
    server::post_approval_decision(
        State(st.clone()),
        Path(id.into()),
        Json(serde_json::from_value(json!({"decision": decision})).unwrap()),
    )
    .await
}

pub(super) async fn control(
    st: &Arc<BackendState>,
    id: &str,
    action: &str,
    attempt: Option<&str>,
) -> Response {
    server::post_control_task(
        State(st.clone()),
        Path(id.into()),
        Json(serde_json::from_value(json!({"action": action, "attemptId": attempt})).unwrap()),
    )
    .await
}

async fn wait_for_execution(st: &Arc<BackendState>, id: &str, expected: ApprovalExecution) {
    timeout(Duration::from_secs(5), async {
        while st.state.read().await.approvals[id].execution != Some(expected) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

async fn pending_marker(st: &Arc<BackendState>) -> String {
    // Exercise the real risk classifier, then substitute a local test command before any decision.
    st.config.write().await.tools.default_repo_root = st.data_dir.to_string_lossy().into_owned();
    let outcome = server::handle_master_message(st.clone(), input("git push origin test")).await;
    assert!(outcome.intercepted);
    st.commit(|s, _| {
        let a = s
            .approvals
            .values_mut()
            .find(|a| a.status == "pending")
            .unwrap();
        a.command_preview = "echo once >> marker.txt".into();
        Ok(a.id.clone())
    })
    .await
    .unwrap()
}

pub(super) fn disk(st: &BackendState) -> PersistedState {
    serde_json::from_slice(&std::fs::read(st.state_path()).unwrap()).unwrap()
}

#[tokio::test]
async fn decision_is_durable_single_use_and_bound_to_one_command() {
    let st = fixture().await;
    let id = pending_marker(&st).await;
    let st = reopen(st).await;
    assert_eq!(
        decide(&st, &id, "approve").await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(disk(&st).approvals[&id].status, "pending");
    let (a, b) = tokio::join!(decide(&st, &id, "approved"), decide(&st, &id, "approved"));
    assert!(a.status().is_success() && b.status().is_success());
    wait_for_execution(&st, &id, ApprovalExecution::Succeeded).await;
    let st = reopen(st).await;
    let replay = decide(&st, &id, "approved").await;
    assert!(replay.status().is_success());
    let body = axum::body::to_bytes(replay.into_body(), 4096)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap()["alreadyResolved"],
        true
    );
    let state = disk(&st);
    assert_eq!(
        state.approvals[&id].execution,
        Some(ApprovalExecution::Succeeded)
    );
    assert_eq!(
        state.messages["chaobot"]
            .iter()
            .filter(|m| m.content.contains("命令执行成功"))
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(st.data_dir.join("marker.txt"))
            .unwrap()
            .trim(),
        "once"
    );
}

#[tokio::test]
async fn failed_persist_does_not_publish_or_execute_and_rejection_survives_restart() {
    let st = fixture().await;
    let id = pending_marker(&st).await;
    let mut rx = st.events_tx.subscribe();
    let tmp = st.data_dir.join("state.tmp.json");
    std::fs::create_dir(&tmp).unwrap();
    assert_eq!(
        decide(&st, &id, "approved").await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(st.state.read().await.approvals[&id].status, "pending");
    assert_eq!(disk(&st).approvals[&id].status, "pending");
    assert!(rx.try_recv().is_err());
    std::fs::remove_dir(&tmp).unwrap();
    assert!(decide(&st, &id, "rejected").await.status().is_success());
    let st = reopen(st).await;
    decide(&st, &id, "approved").await;
    assert_eq!(disk(&st).approvals[&id].status, "rejected");
    assert!(!st.data_dir.join("marker.txt").exists());
}

#[tokio::test]
async fn interrupted_approval_is_unknown_not_replayed_and_missing_target_never_falls_back() {
    let st = fixture().await;
    let id = pending_marker(&st).await;
    st.commit(|s, _| {
        let a = s.approvals.get_mut(&id).unwrap();
        a.status = "approved".into();
        a.execution = Some(ApprovalExecution::Running);
        Ok(())
    })
    .await
    .unwrap();
    let st = reopen(st).await;
    assert_eq!(
        disk(&st).approvals[&id].execution,
        Some(ApprovalExecution::Unknown)
    );
    decide(&st, &id, "approved").await;
    let count = disk(&st).messages["chaobot"].len();
    let st = reopen(st).await;
    assert_eq!(disk(&st).messages["chaobot"].len(), count);
    assert!(!st.data_dir.join("marker.txt").exists());
    let other = pending_marker(&st).await;
    st.commit(|s, _| {
        let a = s.approvals.get_mut(&other).unwrap();
        a.target_path = st.data_dir.join("missing").display().to_string();
        a.command_preview = "echo harmless".into();
        Ok(())
    })
    .await
    .unwrap();
    decide(&st, &other, "approved").await;
    wait_for_execution(&st, &other, ApprovalExecution::Failed).await;
}

pub(super) fn legacy_task(id: &str, status: &str, dir: &std::path::Path) -> WorkerTask {
    serde_json::from_value(json!({
        "id":id, "worker":"dsh", "title":"example", "projectName":"demo",
        "repoRoot":dir, "workingDir":dir, "nativeSessionId":format!("session-{id}"),
        "archived":false, "unread":false, "status":status, "lastPrompt":"old work",
        "lastOutputPreview":"existing result", "createdAt":"then", "updatedAt":"then"
    }))
    .unwrap()
}

#[tokio::test]
async fn repeated_restart_preserves_completed_work_and_only_live_local_approvals() {
    let st = fixture().await;
    st.commit(|s, _| {
        for (id, status) in [
            ("done", "completed"),
            ("running", "running"),
            ("input", "waiting_input"),
            ("queued", "queued"),
            ("remote", "waiting_approval"),
            ("local", "completed"),
        ] {
            s.tasks.push(legacy_task(id, status, &st.data_dir));
        }
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        server::continue_dsh_task(&st, "local", "git push".into(), "desktop", None)
            .await
            .intercepted
    );
    let st = reopen(st).await;
    let saved = disk(&st);
    let local = saved.approvals.values().next().unwrap();
    assert_eq!(local.status, "pending");
    assert_eq!(saved.tasks[5].status, TaskStatus::WaitingApproval);
    assert_eq!(saved.tasks[0].status, TaskStatus::Completed);
    assert_eq!(saved.tasks[0].last_output_preview, "existing result");
    for task in &saved.tasks[1..5] {
        assert!(task.needs_review);
        assert_eq!(task.status, TaskStatus::Failed);
        assert_eq!(task.last_prompt, "old work");
        assert_eq!(task.native_session_id, Some(format!("session-{}", task.id)));
    }
    let st = reopen(st).await;
    assert_eq!(disk(&st).messages["chaobot"].len(), 4);
    assert_eq!(
        control(&st, "done", "retry", None).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        control(&st, "running", "retry", None).await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        control(&st, "running", "acknowledge", Some("stale"))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert!(
        server::continue_dsh_task(&st, "running", "继续".into(), "wecom", None)
            .await
            .dispatched_task_id
            .is_none()
    );
    assert!(control(&st, "running", "acknowledge", Some(""))
        .await
        .status()
        .is_success());
    assert!(!disk(&st).tasks[1].needs_review);
    assert_eq!(disk(&st).tasks[1].status, TaskStatus::Failed);
    assert!(decide(&st, &local.id, "rejected")
        .await
        .status()
        .is_success());
    assert_eq!(
        control(&st, "local", "resume", None).await.status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn corrupt_snapshot_and_second_writer_cannot_overwrite_user_state() {
    let st = fixture().await;
    let id = pending_marker(&st).await;
    let other = BackendState::init_at(st.data_dir.clone()).await;
    assert_eq!(
        decide(&other, &id, "approved").await.status(),
        StatusCode::CONFLICT
    );
    drop(other);
    let dir = st.data_dir.clone();
    drop(st);
    let path = dir.join("state.json");
    std::fs::write(&path, b"{broken").unwrap();
    let st = BackendState::init_at(dir).await;
    let result = server::handle_master_message(st.clone(), input("git push")).await;
    assert!(result.reply.contains("禁止写入"));
    assert_eq!(std::fs::read(path).unwrap(), b"{broken");
}

#[tokio::test]
async fn wecom_replayed_callback_after_restart_cannot_start_another_turn() {
    let st = fixture().await;
    let key = ("bot".into(), "msg-1".into());
    assert!(wecom::claim_message(&st, key.clone()).await.unwrap());
    let st = reopen(st).await;
    assert!(!wecom::claim_message(&st, key).await.unwrap());
    assert!(wecom::claim_message(&st, ("other".into(), "msg-1".into()))
        .await
        .unwrap());
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"id":id,"type":"function","function":{"name":name,"arguments":args.to_string()}})
}

async fn model(st: &BackendState, rounds: Vec<Vec<Value>>) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let rounds = Arc::new(rounds);
    let router = Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let calls = calls.clone();
            let rounds = rounds.clone();
            async move {
                let message = if body["temperature"].as_f64() == Some(0.0) {
                    json!({"content":r#"{"intent":"chat","confidence":0.99}"#})
                } else {
                    let n = calls.fetch_add(1, Ordering::SeqCst);
                    json!({"content":"", "tool_calls":rounds.get(n).cloned().unwrap_or_default()})
                };
                Json(json!({"choices":[{"message":message}]}))
            }
        }),
    );
    let addr = serve(router).await;
    let mut cfg = st.config.write().await;
    cfg.model.api_key = "test".into();
    cfg.model.base_url = format!("http://{addr}");
    cfg.tools.default_repo_root = st.data_dir.display().to_string();
    count
}

#[tokio::test]
async fn multiround_tool_gate_stops_batch_and_keeps_receipts_across_restart() {
    let st = fixture().await;
    let count = model(
        &st,
        vec![
            vec![call(
                "save",
                "memory_store",
                json!({"key":"stage","content":"milestone"}),
            )],
            vec![
                call(
                    "gate",
                    "dsh_dispatch_or_resume",
                    json!({"prompt":"git push origin example"}),
                ),
                call(
                    "later",
                    "memory_store",
                    json!({"key":"later","content":"forbidden"}),
                ),
            ],
        ],
    )
    .await;
    let result =
        server::handle_master_message(st.clone(), input("请根据对话处理接下来的工作")).await;
    assert!(result.intercepted, "{}", result.reply);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let st = reopen(st).await;
    let state = disk(&st);
    assert!(state.active_turns.is_empty());
    let steps = state.messages["chaobot"]
        .last()
        .unwrap()
        .steps
        .as_ref()
        .unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].status, "done");
    assert_eq!(steps[1].status, "blocked");
    assert_eq!(st.memory.stats().await.unwrap().total_entries, 1);
    let receipt = st.memory.recall("milestone", 3, None).await.unwrap();
    assert!(steps[0].summary.contains(&receipt[0].id));
    assert_eq!(state.approvals.len(), 1);
    let id = state.approvals.keys().next().unwrap();
    assert!(decide(&st, id, "rejected").await.status().is_success());
    assert_eq!(st.memory.stats().await.unwrap().total_entries, 1);
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repeated_mutation_and_round_limit_stop_without_claiming_completion() {
    let st = fixture().await;
    let args = json!({"key":"same","content":"same"});
    model(
        &st,
        vec![
            vec![call("1", "memory_store", args.clone())],
            vec![call("2", "memory_store", args)],
        ],
    )
    .await;
    let result = server::handle_master_message(st.clone(), input("记录偏好")).await;
    assert!(result.reply.contains("重复"), "{}", result.reply);
    assert_eq!(
        disk(&st).messages["chaobot"]
            .last()
            .unwrap()
            .steps
            .as_ref()
            .unwrap()
            .len(),
        1
    );
    let count = model(
        &st,
        vec![vec![call("read", "memory_recall", json!({"query":"same"}))]; 5],
    )
    .await;
    let result = server::handle_master_message(st.clone(), input("回想偏好")).await;
    assert_eq!(count.load(Ordering::SeqCst), 5);
    assert!(result.reply.contains("上限") && !result.reply.contains("已执行完毕"));
}

#[tokio::test]
async fn restart_and_review_continue_only_the_new_instruction_in_the_original_session() {
    let st = fixture().await;
    st.commit(|s, _| {
        let mut task = legacy_task("t-1", "running", &st.data_dir);
        task.attempt_id = "old".into();
        s.tasks.push(task);
        Ok(())
    })
    .await
    .unwrap();
    let st = reopen(st).await;
    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .route("/events", get(server::ws_events))
            .with_state(st.clone()),
    )
    .await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut ws, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    ws.send(frame(json!({"type":"hello","clientId":"reconnected"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    let blocked = server::continue_dsh_task(&st, "t-1", "old work".into(), "desktop", None).await;
    assert!(blocked.dispatched_task_id.is_none());
    assert!(control(&st, "t-1", "acknowledge", Some("old"))
        .await
        .status()
        .is_success());
    assert!(timeout(Duration::from_millis(120), ws.next())
        .await
        .is_err());

    let (a, b) = tokio::join!(
        server::continue_dsh_task(&st, "t-1", "only next step".into(), "desktop", None),
        server::continue_dsh_task(&st, "t-1", "only next step".into(), "desktop", None)
    );
    assert_ne!(
        a.dispatched_task_id.is_some(),
        b.dispatched_task_id.is_some()
    );
    let follow = receive(&mut ws).await;
    assert_eq!(follow["endpoint"], "session/follow");
    let prompt = receive(&mut ws).await;
    assert_eq!(prompt["endpoint"], "session/prompt");
    let task = disk(&st).tasks.remove(0);
    assert_ne!(task.attempt_id, "old");
    let request = &prompt["args"]["request"];
    assert_eq!(request["sessionId"], "session-t-1");
    assert_eq!(request["requestId"], format!("chaobot-{}", task.attempt_id));
    assert_eq!(request["content"][0]["text"], "only next step");
    assert!(st
        .update_dsh_progress("t-1", "old", "wrong", TaskStatus::WaitingInput)
        .await
        .is_err());
    ws.send(frame(
        json!({"type":"rpc-result","id":prompt["id"],"ok":true,"value":{}}),
    ))
    .await
    .unwrap();
    for event in [
        json!({"type":"assistant/message","message":{"content":[{"type":"text","text":"new answer"}]}}),
        json!({"type":"turn/end"}),
    ] {
        ws.send(frame(
            json!({"type":"stream-item","streamId":follow["streamId"],
            "value":{"type":"event","event":event}}),
        ))
        .await
        .unwrap();
    }
    let list = receive(&mut ws).await;
    assert_eq!(list["endpoint"], "session/list");
    ws.send(frame(json!({"type":"rpc-result","id":list["id"],"ok":true,
        "value":{"items":[{"sessionId":"session-t-1","running":false}]}})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), async {
        while st.state.read().await.tasks[0].status != TaskStatus::Completed {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let state = disk(&st);
    assert_eq!(state.tasks[0].status, TaskStatus::Completed);
    assert_eq!(state.messages["t-1"].last().unwrap().content, "new answer");
    assert!(state.messages["chaobot"]
        .last()
        .unwrap()
        .content
        .contains("new answer"));
    let (mut ui, _) = connect_async(format!("ws://{addr}/events")).await.unwrap();
    let snapshot = receive(&mut ui).await;
    assert_eq!(snapshot["type"], "execution_snapshot");
    assert_eq!(snapshot["tasks"][0]["status"], "completed");
    assert!(timeout(Duration::from_millis(120), ws.next())
        .await
        .is_err());
}

#[tokio::test]
async fn lost_tool_result_is_not_mistaken_for_a_completed_action() {
    use crate::backend::models::ExecutionStep;
    let st = fixture().await;
    st.commit(|s, _| {
        s.active_turns.insert(
            "u-test".into(),
            vec![
                ExecutionStep {
                    id: "one".into(),
                    tool: "memory_store".into(),
                    summary: "已保存记忆 mem-42".into(),
                    status: "done".into(),
                    duration_ms: 12,
                    output: None,
                },
                ExecutionStep {
                    id: "two".into(),
                    tool: "dsh_dispatch_or_resume".into(),
                    summary: "等待工具返回".into(),
                    status: "running".into(),
                    duration_ms: 0,
                    output: None,
                },
            ],
        );
        Ok(())
    })
    .await
    .unwrap();
    let st = reopen(st).await;
    let st = reopen(st).await;
    let state = disk(&st);
    assert!(state.active_turns.is_empty());
    assert!(state.tasks.is_empty());
    assert_eq!(state.messages["chaobot"].len(), 1);
    let recovery = &state.messages["chaobot"][0];
    let steps = recovery.steps.as_ref().unwrap();
    assert_eq!(steps[0].status, "done");
    assert_eq!(steps[1].status, "unknown");
    assert!(recovery.content.contains("mem-42"));
    let context = st.session_store.load_since("chaobot", 0).unwrap();
    assert_eq!(context.len(), 1);
    assert!(context[0].content.contains("结果未知"));
}

#[tokio::test]
async fn browser_origin_checked_before_reading_state_or_making_a_decision() {
    let addr = serve(
        Router::new()
            .route("/", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn(server::loopback_cors_middleware)),
    )
    .await;
    let client = reqwest::Client::new();
    for (origin, expected) in [
        ("http://127.0.0.1:1420", 200),
        ("http://localhost:1420", 200),
        ("http://[::1]:1420", 200),
        ("https://tauri.localhost", 200),
        ("tauri://localhost", 200),
        ("http://localhost.example.invalid", 403),
        ("null", 403),
    ] {
        let status = client
            .post(format!("http://{addr}/"))
            .header("origin", origin)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), expected, "{origin}");
    }
}

#[tokio::test]
async fn failed_configuration_stops_dependent_mutations_in_same_batch() {
    let st = fixture().await;
    let count = model(
        &st,
        vec![vec![
            call(
                "cfg",
                "dsh_configure_session",
                json!({"permission":"read-only"}),
            ),
            call(
                "later",
                "memory_store",
                json!({"key":"later","content":"forbidden"}),
            ),
        ]],
    )
    .await;
    let result = server::handle_master_message(st.clone(), input("安排下一步")).await;
    assert!(result.reply.contains("后续工具已停止"), "{}", result.reply);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(st.memory.stats().await.unwrap().total_entries, 0);
    let state = disk(&st);
    let steps = state.messages["chaobot"]
        .last()
        .unwrap()
        .steps
        .as_ref()
        .unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].status, "error");
}
