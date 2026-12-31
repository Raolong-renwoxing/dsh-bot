//! Fault injection uses temporary state, loopback providers and harmless marker files only.
use super::*;
use crate::backend::models::{ApprovalExecution, PersistedState, TaskStatus, WorkerTask};
use crate::backend::routing;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Response,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroclaw_api::Memory as _;

#[tokio::test]
async fn damaged_config_uses_valid_backup_and_preserves_it_on_save() {
    let st = fixture().await;
    let mut cfg = st.config.read().await.clone();
    cfg.model.api_key = "test-key".into();
    cfg.wecom.enabled = true;
    st.save_config_atomic(cfg.clone()).await.unwrap();
    cfg.model.api_key = "second".into();
    st.save_config_atomic(cfg).await.unwrap();
    std::fs::write(st.config_path(), b"{").unwrap();
    let st = reopen(st).await;
    let cfg = st.config.read().await.clone();
    assert_eq!(cfg.model.api_key, "test-key");
    assert!(!cfg.wecom.enabled);
    st.save_config_atomic(cfg).await.unwrap();
    let old: Value = serde_json::from_slice(&std::fs::read(st.config_backup_path()).unwrap()).unwrap();
    assert_eq!(old["model"]["apiKey"], "test-key");
    assert_eq!(old["wecom"]["enabled"], true);
}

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
    let outcome = server::handle_master_message(st.clone(), MasterMessageInput{repo_root:Some(st.data_dir.display().to_string()),..input("git push origin test")}).await;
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
    let cfg = st.config.read().await.clone();
    assert!(crate::backend::approval::maybe_intercept_high_risk(
        &st, &cfg, "local", "git push", None, None
    ).await.is_some());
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
    assert!(disk(&st).check_session(Some("session-running"), "").is_err());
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

#[cfg(windows)]
#[tokio::test]
async fn state_lock_readonly_hidden_file_still_allows_durable_commits() {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let dir = std::env::temp_dir().join(format!("chaobot-lock-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("state.lock");
    let flags = 0x1 | 0x2; // FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_HIDDEN
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .attributes(flags)
        .open(&path)
        .unwrap();
    let st = BackendState::init_at(dir.clone()).await;
    st.commit(|state, _| {
        state.task_counter = 345;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(disk(&st).task_counter, 345);
    assert_eq!(path.metadata().unwrap().file_attributes() & flags, flags);
    assert!(matches!(
        std::fs::File::open(&path).unwrap().try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(st);
    let mut permissions = path.metadata().unwrap().permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn state_lock_retries_before_reading_the_snapshot() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = std::env::temp_dir().join(format!("chaobot-lock-{}", Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let holder = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(dir.join("state.lock"))
        .unwrap();
    let (st, ()) = tokio::join!(BackendState::init_at(dir.clone()), async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let snapshot = json!({
            "taskCounter": 456, "tasks": [], "messages": {}, "approvals": {},
            "routines": [], "activities": [], "daemonLogs": []
        });
        std::fs::write(dir.join("state.json"), snapshot.to_string()).unwrap();
        drop(holder);
    });
    st.commit(|_, _| Ok(())).await.unwrap();
    assert_eq!(disk(&st).task_counter, 456);
    drop(st);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn corrupt_snapshot_and_second_writer_cannot_overwrite_user_state() {
    let st = fixture().await;
    let id = pending_marker(&st).await;
    let other = BackendState::init_at(st.data_dir.clone()).await;
    let error = other.commit(|_, _| Ok(())).await.unwrap_err();
    assert!(error.contains("任务状态锁已被占用"), "{error}");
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
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let mock_model = Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let calls = calls.clone();
            async move {
                if body["temperature"].as_f64() == Some(0.0) {
                    return Json(json!({
                        "choices": [{"message": {"content": r#"{"intent":"chat","confidence":0.99}"#}}]
                    }));
                }
                let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
                Json(json!({"choices": [{"message": {"content": format!("reply-{n}")}}]}))
            }
        }),
    );
    let model_addr = serve(mock_model).await;
    let configure = |st: Arc<BackendState>| {
        let model_addr = model_addr.clone();
        async move {
            let mut cfg = st.config.write().await;
            cfg.model.base_url = format!("http://{model_addr}");
            cfg.model.api_key = "test".into();
            cfg.wecom.bot_id = "testbot".into();
            cfg.wecom.allowed_user_id = "alice".into();
        }
    };
    configure(st.clone()).await;

    let callback = |req_id: &str, msg_id: &str, text: &str| {
        frame(json!({
            "cmd": "aibot_msg_callback",
            "headers": {"req_id": req_id},
            "body": {
                "msgid": msg_id,
                "chattype": "single",
                "chatid": "alice",
                "from": {"userid": "alice"},
                "msgtype": "text",
                "text": {"content": text}
            }
        }))
    };

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = st.clone();
    let first_handle = tokio::spawn(async move {
        let ws = wecom::connect(&url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut socket).await;
    socket
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();
    socket
        .send(callback("req-1", "msg-1", "你好"))
        .await
        .unwrap();
    let opening = receive(&mut socket).await;
    socket
        .send(frame(json!({"headers": opening["headers"], "errcode": 0})))
        .await
        .unwrap();
    let final_frame = receive(&mut socket).await;
    assert_eq!(final_frame["body"]["stream"]["finish"], true);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    drop(socket);
    let _ = first_handle.await;

    let st = reopen(st).await;
    configure(st.clone()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = st.clone();
    let second_handle = tokio::spawn(async move {
        let ws = wecom::connect(&url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut socket).await;
    socket
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();
    socket
        .send(callback("req-replay", "msg-1", "你好"))
        .await
        .unwrap();
    assert!(timeout(Duration::from_millis(180), socket.next())
        .await
        .is_err());
    assert_eq!(count.load(Ordering::SeqCst), 1);

    socket
        .send(callback("req-2", "msg-2", "下一句"))
        .await
        .unwrap();
    let opening = receive(&mut socket).await;
    socket
        .send(frame(json!({"headers": opening["headers"], "errcode": 0})))
        .await
        .unwrap();
    let final_frame = receive(&mut socket).await;
    assert_eq!(final_frame["body"]["stream"]["finish"], true);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    drop(socket);
    let _ = second_handle.await;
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
                Json(json!({"choices":[{"finish_reason":"tool_calls","message":message}]}))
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
        server::handle_master_message(st.clone(), input("记住 milestone 这个阶段")).await;
    assert!(!result.intercepted && result.dispatched_task_ids.is_empty(), "{}", result.reply);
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
    assert!(state.approvals.is_empty(), "an invented git push must not become executable");
    assert!(state.tasks.is_empty());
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
    // Unique reads exercise the actual upstream iteration budget without
    // tripping its independent repetition detector.
    let limit = zc_config::runtime_defaults::MAX_TOOL_ITERATIONS;
    let count = model(&st, (0..=limit).map(|n| {
        vec![call(&format!("read-{n}"), "memory_recall", json!({"query":format!("same{n}")}))]
    }).collect()).await;
    let result = server::handle_master_message(st.clone(), input("回想偏好")).await;
    assert_eq!(count.load(Ordering::SeqCst), limit, "{}", result.reply);
    assert!(result.reply.contains("上限") && !result.reply.contains("已执行完毕"), "{}", result.reply);
}

pub(super) async fn resume_card(st: &Arc<BackendState>, prompt: &str) -> MasterMessageInput {
    let path = st.data_dir.to_string_lossy().to_string();
    let focus = routing::Focus {
        workspace: format!("cwd:{}", path.replace('\\', "/").to_ascii_lowercase()),
        path,
        task: Some("t-1".into()),
        session: Some("session-t-1".into()),
    };
    let preview = server::confirm::offer(st, prompt.into(), prompt.into(), "续接".into(),
        vec![focus], None, true, false).await.unwrap();
    st.append_message(ChatMessage::assistant("chaobot", preview.clone())).await;
    input(preview.split_once("回复「").unwrap().1.split('」').next().unwrap())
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
    assert!(disk(&st).check_session(Some("session-t-1"), "").is_err());
    assert!(control(&st, "t-1", "acknowledge", Some("old"))
        .await
        .status()
        .is_success());
    assert!(timeout(Duration::from_millis(120), ws.next())
        .await
        .is_err());

    let confirmation = resume_card(&st, "only next step").await;
    let duplicate = input(&confirmation.content);
    let (a, b, _) = tokio::join!(
        server::handle_master_message(st.clone(), confirmation),
        server::handle_master_message(st.clone(), duplicate),
        async {
            for _ in 0..2 {
                let list = receive(&mut ws).await;
                assert_eq!(list["endpoint"], "session/list");
                ws.send(frame(json!({"type":"rpc-result","id":list["id"],"ok":true,
                    "value":{"items":[{"sessionId":"session-t-1","cwd":st.data_dir,"running":false}]}
                }))).await.unwrap();
            }
        }
    );
    assert_ne!(
        a.dispatched_task_id().is_some(),
        b.dispatched_task_id().is_some()
    );
    let list=receive(&mut ws).await;
    assert_eq!(list["endpoint"],"session/list");
    ws.send(frame(json!({"type":"rpc-result","id":list["id"],"ok":true,
        "value":{"items":[{"sessionId":"session-t-1","cwd":st.data_dir,"running":false}]}
    }))).await.unwrap();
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
    assert_eq!(state.messages[&task.id].last().unwrap().content, "new answer");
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
                    resume_question: None,
                },
                ExecutionStep {
                    id: "two".into(),
                    tool: "dsh_dispatch_or_resume".into(),
                    summary: "等待工具返回".into(),
                    status: "running".into(),
                    duration_ms: 0,
                    output: None,
                    resume_question: None,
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
    let st = fixture().await;
    let addr = serve(
        Router::new()
            .route("/api/bootstrap", get(|| async { "ok" }))
            .route(
                "/api/approvals/{id}/decision",
                post(server::post_approval_decision),
            )
            .route("/ws/events", get(server::ws_events))
            .route("/bridge", get(server::ws_dsh_bridge))
            .layer(axum::middleware::from_fn(server::loopback_cors_middleware))
            .with_state(st),
    )
    .await;
    let client = reqwest::Client::new();
    for (origin, expected) in [
        ("http://127.0.0.1:1420", 200),
        ("http://localhost:1420", 200),
        ("http://[::1]:1420", 200),
        ("https://app.localhost", 403),
        ("app://localhost", 403),
        ("http://localhost.example.invalid", 403),
        ("null", 403),
    ] {
        let status = client
            .get(format!("http://{addr}/api/bootstrap"))
            .header("origin", origin)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), expected, "bootstrap {origin}");
    }
    for path in ["/api/approvals/apr-1/decision", "/ws/events", "/bridge"] {
        let req = if path.starts_with("/api/") {
            client
                .post(format!("http://{addr}{path}"))
                .json(&json!({"decision":"approved"}))
        } else {
            client.get(format!("http://{addr}{path}"))
        };
        let status = req
            .header("origin", "http://evil.example.invalid")
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(status.as_u16(), 403, "{path} must reject browser origin");
    }
    // The dedicated bridge port must apply the same check as the main one.
    let bridge = serve(server::bridge_router(fixture().await)).await;
    for path in ["/bridge", "/health"] {
        for (origin, rejected) in [(Some("http://evil.example.invalid"), true), (None, false)] {
            let mut req = client.get(format!("http://{bridge}{path}"));
            if let Some(origin) = origin {
                req = req.header("origin", origin);
            }
            let status = req.send().await.unwrap().status().as_u16();
            assert_eq!(status == 403, rejected, "{path} {origin:?}");
        }
    }
    let bridge_without_origin = client
        .get(format!("http://{addr}/bridge"))
        .send()
        .await
        .unwrap()
        .status();
    assert_ne!(bridge_without_origin.as_u16(), 403);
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
    assert_eq!(steps[0].status, "blocked");
}

#[tokio::test]
async fn control_rejects_removed_actions_and_requires_attempt_id_for_acknowledge() {
    let st = fixture().await;
    st.commit(|s, _| {
        let mut review = legacy_task("t-review", "failed", &st.data_dir);
        review.needs_review = true;
        review.attempt_id = "att-review".into();
        let mut active = legacy_task("t-live", "running", &st.data_dir);
        active.attempt_id = "att-live".into();
        s.tasks.push(review);
        s.tasks.push(active);
        Ok(())
    })
    .await
    .unwrap();
    for action in ["archive", "cancel", "retry", "resume", "pause", "cleanup_worktree"] {
        assert_eq!(
            control(&st, "t-live", action, Some("att-live"))
                .await
                .status(),
            StatusCode::CONFLICT
        );
    }
    assert_eq!(
        control(&st, "t-review", "acknowledge", None).await.status(),
        StatusCode::CONFLICT
    );
    assert!(
        control(&st, "t-review", "acknowledge", Some("att-review"))
            .await
            .status()
            .is_success()
    );
    assert!(!disk(&st).tasks[0].needs_review);
}

#[tokio::test]
async fn master_high_risk_approval_resolves_named_workspace_instead_of_default_repo() {
    let st = fixture().await;
    let default_dir = st.data_dir.join("default-repo");
    let wangzi_dir = st.data_dir.join("wangzi");
    std::fs::create_dir_all(&default_dir).unwrap();
    std::fs::create_dir_all(&wangzi_dir).unwrap();
    st.config.write().await.tools.default_repo_root = default_dir.display().to_string();

    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    ws.send(frame(json!({"type":"hello","clientId":"fixture","hostHome":"D:/host"})))
        .await
        .unwrap();
    ws.send(frame(json!({
        "type": "stream-item",
        "streamId": "$workspaces",
        "value": {
            "type": "baseline",
            "value": {
                "items": [{
                    "id": "ws-wangzi",
                    "name": "wangzi",
                    "path": wangzi_dir.display().to_string()
                }]
            }
        }
    })))
    .await
    .unwrap();
    wait_for_workspace(&st, 1).await;

    let result = server::handle_master_message(
        st.clone(),
        input("在 wangzi 工作区执行 git push origin main"),
    )
    .await;
    assert!(result.intercepted, "{}", result.reply);
    let apr = disk(&st).approvals.into_values().next().unwrap();
    assert_eq!(apr.target_path, wangzi_dir.display().to_string());
}

#[tokio::test]
async fn desktop_wecom_send_file_is_rejected_and_mixed_mutations_are_atomic() {
    let st = fixture().await;
    let workspace_dir = std::env::temp_dir().join(format!("chaobot-ws-{}", Uuid::new_v4()));
    let note_file = workspace_dir.join("report.txt");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    std::fs::write(&note_file, "ok").unwrap();
    st.config.write().await.tools.default_repo_root = workspace_dir.display().to_string();

    let desktop_res = server::execute_supervisor_tool(
        &st,
        "desktop",
        "wecom_send_file",
        &json!({"file_path": note_file.display().to_string()}),None,
    )
    .await;
    assert_eq!(desktop_res.status, "error", "{}", desktop_res.text);
    assert!(desktop_res.outbound_file.is_none());

    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let (mut ws, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    ws.send(frame(json!({"type":"hello","clientId":"fixture","hostHome":"D:/host"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(3), async {
        while st.dsh_bridge.connection().await.is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    model(
        &st,
        vec![vec![
            call(
                "dispatch-safe",
                "dsh_dispatch_or_resume",
                json!({"prompt": "检查测试"}),
            ),
            call(
                "send-file",
                "wecom_send_file",
                json!({"file_path": note_file.display().to_string()}),
            ),
            call(
                "blocked-push",
                "dsh_dispatch_or_resume",
                json!({"prompt": "git push origin main"}),
            ),
        ]],
    )
    .await;
    let probe=tokio::spawn(async move{
        let req=receive(&mut ws).await;
        assert_eq!(req["endpoint"],"session/list");
        ws.send(frame(json!({"type":"rpc-result","id":req["id"],"ok":true,"value":{"items":[]}}))).await.unwrap();
        assert!(timeout(Duration::from_millis(600),ws.next()).await.is_err());
    });
    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "执行检查并回传报告，然后推送".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(!outcome.intercepted && outcome.reply.contains("未执行"), "{}", outcome.reply);
    assert!(outcome.dispatched_task_ids.is_empty() && outcome.outbound_files.is_empty());
    assert!(disk(&st).tasks.is_empty() && disk(&st).approvals.is_empty());
    probe.await.unwrap();
    let _ = std::fs::remove_dir_all(&workspace_dir);
}

#[tokio::test]
async fn non_chaobot_session_message_is_rejected_and_does_not_touch_master() {
    let st = fixture().await;
    st.commit(|s, _| {
        s.tasks.push(legacy_task("t-ok", "completed", &st.data_dir));
        let mut review = legacy_task("t-review", "failed", &st.data_dir);
        review.needs_review = true;
        s.tasks.push(review);
        Ok(())
    })
    .await
    .unwrap();
    let addr = serve(
        Router::new()
            .route(
                "/api/sessions/{id}/messages",
                post(server::post_session_message),
            )
            .with_state(st.clone()),
    )
    .await;
    let client = reqwest::Client::new();

    let master_before = disk(&st).messages.get("chaobot").map_or(0, Vec::len);
    for id in ["t-review", "t-ok"] {
        let resp = client
            .post(format!("http://{addr}/api/sessions/{id}/messages"))
            .json(&json!({"content": "继续"}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], false);
    }
    assert_eq!(
        disk(&st).messages.get("chaobot").map_or(0, Vec::len),
        master_before
    );
}

#[tokio::test]
async fn natural_language_resume_proposes_confirmation_and_keeps_safety_guards() {
    let st = fixture().await;
    let ws_dir = st.data_dir.join("repo");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_path = ws_dir.to_string_lossy().to_string();

    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut socket, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    socket
        .send(frame(json!({"type": "hello", "clientId": "test", "hostHome": ws_path})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    socket
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {"type": "baseline", "value": {"items": [
                {"id": "ws-1", "name": "repo", "path": ws_path, "sessionIds": ["s-1"]}
            ], "archivedSessionIds": []}}
        })))
        .await
        .unwrap();

    let mock_sessions = ws_path.clone();
    let mock = tokio::spawn(async move {
        while let Some(Ok(msg)) = socket.next().await {
            let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) else {
                continue;
            };
            if v["endpoint"] == "session/list" {
                socket
                    .send(frame(json!({
                        "type": "rpc-result", "id": v["id"], "ok": true,
                        "value": {"items": [{
                            "sessionId": "s-1",
                            "cwd": mock_sessions,
                            "running": false,
                            "projections": {"values": {"title": "缓存层单测"}}
                        }]}
                    })))
                    .await
                    .unwrap();
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    let scope = "master/paired/[\"bot\",\"alice\"]".to_string();
    st.commit(|s, _| {
        let mut task = legacy_task("t-prev", "completed", &st.data_dir);
        task.repo_root = ws_path.clone();
        task.working_dir = ws_path.clone();
        task.native_session_id = Some("s-1".into());
        s.tasks.push(task);
        s.master_scopes.insert("t-prev".into(), scope.clone());
        s.focus.insert(
            scope.clone(),
            routing::Focus {
                workspace: "ws-1".into(),
                path: ws_path.clone(),
                session: Some("s-1".into()),
                task: Some("t-prev".into()),
            },
        );
        Ok(())
    })
    .await
    .unwrap();

    routing::CONVERSATION
        .scope(scope.clone(), async {
            let prompt = "让刚才那个会话继续完成测试";
            let targets = server::Targets::load(&st, prompt, "u-1").await;
            let args = json!({
                "mode": "resume",
                "workspace": "ws-1",
                "session": "s-1",
                "confidence": 0.96,
                "prompt": prompt
            });
            let out = server::execute_supervisor_tool(
                &st,
                "wecom",
                "dsh_dispatch_or_resume",
                &args,
                Some((&targets, prompt)),
            )
            .await;
            assert_eq!(out.status, "pending", "{}", out.text);
            assert!(out.text.contains("尚未派单") && out.text.contains("续接会话 s-1"), "{}", out.text);
            assert!(out.dispatched_task_id.is_none());

            // In-task safety constraints in a later clause must still propose confirmation.
            let constrained = "让刚才那个会话继续回复两个字：已续接。不要调用任何工具，不要修改任何文件。";
            let targets = server::Targets::load(&st, constrained, "u-1b").await;
            let c_args = json!({
                "mode": "resume",
                "workspace": "ws-1",
                "session": "s-1",
                "confidence": 0.96,
                "prompt": constrained
            });
            let out = server::execute_supervisor_tool(
                &st,
                "wecom",
                "dsh_dispatch_or_resume",
                &c_args,
                Some((&targets, constrained)),
            )
            .await;
            assert_eq!(out.status, "pending", "{}", out.text);
            assert!(out.dispatched_task_id.is_none());

            // Safety guards must still block negation, questions, and high-risk commands.
            for rejected in [
                "让刚才那个会话不要继续测试",
                "让刚才那个会话继续吗？",
                "让刚才那个会话继续执行 git push",
            ] {
                let targets = server::Targets::load(&st, rejected, "u-2").await;
                let bad_args = json!({
                    "mode": "resume",
                    "workspace": "ws-1",
                    "session": "s-1",
                    "confidence": 0.96,
                    "prompt": rejected
                });
                let out = server::execute_supervisor_tool(
                    &st,
                    "wecom",
                    "dsh_dispatch_or_resume",
                    &bad_args,
                    Some((&targets, rejected)),
                )
                .await;
                if rejected.contains("git push") {
                    assert_eq!(out.status, "blocked", "{rejected}: {}", out.text);
                } else {
                    assert_eq!(out.status, "error", "{rejected}: {}", out.text);
                }
                assert!(out.dispatched_task_id.is_none());
            }
        })
        .await;

    mock.abort();
}

#[tokio::test]
async fn list_tasks_and_stop_task_enforce_scope_and_reconciling_safety() {
    let st = fixture().await;
    let alice = "master/paired/[\"bot\",\"alice\"]".to_string();
    let bob = "master/paired/[\"bot\",\"bob\"]".to_string();
    let mut rec_attempt = String::new();
    let mut bob_attempt = String::new();
    st.commit(|s, _| {
        let mut waiting = legacy_task("t-wait", "running", &st.data_dir);
        waiting.attempt_id = "att-wait".into();
        waiting.dsh_receipt = None;
        s.tasks.push(waiting);
        s.master_scopes.insert("t-wait".into(), alice.clone());

        let mut reconciling = legacy_task("t-3", "running", &st.data_dir);
        reconciling.attempt_id = "att-rec".into();
        rec_attempt = reconciling.attempt_id.clone();
        reconciling.dsh_receipt = Some(crate::backend::models::DshReceipt {
            session_id: "session-t-3".into(),
            request_id: format!("chaobot-{}", reconciling.attempt_id),
            host_home: st.data_dir.to_string_lossy().to_string(),
            submitted_at_ms: 0,
            bridge_generation: None,
            accepted: false,
            started: false,
            reconciling: true,
            proof: None,
        });
        s.tasks.push(reconciling);
        s.master_scopes.insert("t-3".into(), alice.clone());

        let mut bobs = legacy_task("t-99", "running", &st.data_dir);
        bobs.attempt_id = "att-bob".into();
        bob_attempt = bobs.attempt_id.clone();
        s.tasks.push(bobs);
        s.master_scopes.insert("t-99".into(), bob.clone());
        Ok(())
    })
    .await
    .unwrap();

    routing::CONVERSATION
        .scope(alice.clone(), async {
            let list = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_list_tasks",
                &json!({}),
                None,
            )
            .await;
            assert_eq!(list.status, "done");
            assert!(
                list.text.contains("t-wait")
                    && list.text.contains("att-wait")
                    && list.text.contains("本机已登记 · 等待受理"),
                "{}",
                list.text
            );
            assert!(
                list.text.contains("t-3")
                    && list.text.contains("att-rec")
                    && list.text.contains("正在核对 DSH 回执"),
                "{}",
                list.text
            );
            assert!(!list.text.contains("t-99"), "must not leak another chat's task: {}", list.text);

            let dummy = server::Targets::load(&st, "取消", "u-1").await;
            let cross = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-99", "attempt_id": bob_attempt}),
                Some((&dummy, "取消 t-99")),
            )
            .await;
            assert_eq!(cross.status, "error");

            let missing_attempt = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-3"}),
                Some((&dummy, "取消 t-3")),
            )
            .await;
            assert_eq!(missing_attempt.status, "error");

            let negated = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-3", "attempt_id": rec_attempt}),
                Some((&dummy, "不要取消 t-3")),
            )
            .await;
            assert_eq!(negated.status, "error");

            let stopped = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-3", "attempt_id": rec_attempt}),
                Some((&dummy, "取消 t-3")),
            )
            .await;
            assert_eq!(stopped.status, "done", "{}", stopped.text);
            assert!(
                stopped.text.contains("任务正在对账中，未强制取消远端 DSH"),
                "{}",
                stopped.text
            );
        })
        .await;

    let state = disk(&st);
    let rec = state.tasks.iter().find(|t| t.id == "t-3").unwrap();
    assert_eq!(rec.status, TaskStatus::Cancelled);
    assert!(rec.needs_review);
    assert!(!rec.reconciling());
    assert!(state.messages["chaobot"]
        .iter()
        .any(|m| m.content.contains("已停止 `t-3`") && m.content.contains("att-rec")));
    assert!(state.mobile_outbox.contains_key("t-3:att-rec"));
}

async fn connect_cancel_bridge(
    st: &Arc<BackendState>,
    home: &str,
) -> (tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, u64)
{
    let addr = serve(
        Router::new()
            .route("/bridge", get(server::ws_dsh_bridge))
            .with_state(st.clone()),
    )
    .await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut socket, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    socket
        .send(frame(json!({"type": "hello", "clientId": "test", "hostHome": home})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    let conn = st.dsh_bridge.connection().await.unwrap();
    (socket, conn.id)
}

#[tokio::test]
async fn cancel_rejects_wrong_task_id_stale_attempt_and_ambiguous_target() {
    let st = fixture().await;
    let home = st.data_dir.to_string_lossy().to_string();
    let (mut ws, conn_id) = connect_cancel_bridge(&st, &home).await;
    let scope = "master/paired/[\"bot\",\"alice\"]".to_string();
    st.commit(|s, _| {
        for (id, attempt, sid) in [("t-1", "att-1-new", "s-1"), ("t-2", "att-2", "s-2")] {
            let mut t = legacy_task(id, "running", &st.data_dir);
            t.attempt_id = attempt.into();
            t.native_session_id = Some(sid.into());
            t.dsh_receipt = Some(crate::backend::models::DshReceipt {
                session_id: sid.into(),
                request_id: format!("chaobot-{attempt}"),
                host_home: home.clone(),
                submitted_at_ms: 0,
                bridge_generation: Some(conn_id),
                accepted: true,
                started: false,
                reconciling: false,
                proof: None,
            });
            s.tasks.push(t);
            s.master_scopes.insert(id.into(), scope.clone());
        }
        Ok(())
    })
    .await
    .unwrap();

    routing::CONVERSATION
        .scope(scope.clone(), async {
            let targets = server::Targets::load(&st, "取消 t-1", "u-1").await;
            // Wrong task ID: user named t-1, tool targeted t-2.
            let wrong = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-2", "attempt_id": "att-2"}),
                Some((&targets, "取消 t-1")),
            )
            .await;
            assert_eq!(wrong.status, "error");
            assert!(wrong.text.contains("t-1") && wrong.text.contains("t-2"), "{}", wrong.text);

            // Multiple task IDs in one turn must be rejected.
            let multi = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-1", "attempt_id": "att-1-new"}),
                Some((&targets, "取消 t-1 和 t-2")),
            )
            .await;
            assert_eq!(multi.status, "error");

            // No explicit ID and two active tasks without focus must be rejected.
            let ambig = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-1", "attempt_id": "att-1-new"}),
                Some((&targets, "取消刚才那个任务")),
            )
            .await;
            assert_eq!(ambig.status, "error");

            // Stale attempt ID after switching rounds on the same session must be rejected.
            let stale = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-1", "attempt_id": "att-1-old"}),
                Some((&targets, "取消 t-1")),
            )
            .await;
            assert_eq!(stale.status, "error");
            assert!(stale.text.contains("轮次"), "{}", stale.text);
        })
        .await;

    // Zero remote cancel RPCs sent and both active tasks remain untouched.
    while let Ok(Some(Ok(msg))) = timeout(Duration::from_millis(120), ws.next()).await {
        if let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) {
            assert_ne!(v["endpoint"], "session/cancel", "unexpected cancel RPC: {v}");
        }
    }
    let state = disk(&st);
    assert!(state.tasks.iter().all(|t| t.status == TaskStatus::Running && !t.needs_review));
}

#[tokio::test]
async fn cancel_without_ack_or_with_same_session_conflict_stops_local_only() {
    let st = fixture().await;
    let home = st.data_dir.to_string_lossy().to_string();
    let (mut ws, conn_id) = connect_cancel_bridge(&st, &home).await;
    let scope = "master/paired/[\"bot\",\"alice\"]".to_string();
    st.commit(|s, _| {
        // Task 1: submitted on live bridge, never received DSH acceptance ack.
        let mut unacked = legacy_task("t-10", "running", &st.data_dir);
        unacked.attempt_id = "att-10".into();
        unacked.native_session_id = Some("s-unacked".into());
        unacked.dsh_receipt = Some(crate::backend::models::DshReceipt {
            session_id: "s-unacked".into(),
            request_id: "chaobot-att-10".into(),
            host_home: home.clone(),
            submitted_at_ms: 0,
            bridge_generation: Some(conn_id),
            accepted: false,
            started: false,
            reconciling: false,
            proof: None,
        });
        s.tasks.push(unacked);
        s.master_scopes.insert("t-10".into(), scope.clone());

        // Task 2 & Task 3 share the same DSH session (e.g. switched turn/record).
        let mut active = legacy_task("t-11", "running", &st.data_dir);
        active.attempt_id = "att-11".into();
        active.native_session_id = Some("s-shared".into());
        active.dsh_receipt = Some(crate::backend::models::DshReceipt {
            session_id: "s-shared".into(),
            request_id: "chaobot-att-11".into(),
            host_home: home.clone(),
            submitted_at_ms: 0,
            bridge_generation: Some(conn_id),
            accepted: true,
            started: false,
            reconciling: false,
            proof: None,
        });
        s.tasks.push(active);
        s.master_scopes.insert("t-11".into(), scope.clone());

        let mut sibling = legacy_task("t-12", "failed", &st.data_dir);
        sibling.attempt_id = "att-12".into();
        sibling.native_session_id = Some("s-shared".into());
        sibling.needs_review = true;
        s.tasks.push(sibling);
        s.master_scopes.insert("t-12".into(), scope.clone());
        Ok(())
    })
    .await
    .unwrap();

    routing::CONVERSATION
        .scope(scope.clone(), async {
            let targets = server::Targets::load(&st, "取消 t-10", "u-1").await;
            let unacked_res = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-10", "attempt_id": "att-10"}),
                Some((&targets, "取消 t-10")),
            )
            .await;
            assert_eq!(unacked_res.status, "done", "{}", unacked_res.text);
            assert!(unacked_res.text.contains("未收到 DSH 受理回执"), "{}", unacked_res.text);

            let shared_res = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-11", "attempt_id": "att-11"}),
                Some((&targets, "取消 t-11")),
            )
            .await;
            assert_eq!(shared_res.status, "done", "{}", shared_res.text);
            assert!(shared_res.text.contains("同一会话已有其他"), "{}", shared_res.text);
        })
        .await;

    // Neither case may transmit session/cancel to DSH.
    while let Ok(Some(Ok(msg))) = timeout(Duration::from_millis(120), ws.next()).await {
        if let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) {
            assert_ne!(v["endpoint"], "session/cancel", "unexpected cancel RPC: {v}");
        }
    }
    let state = disk(&st);
    for id in ["t-10", "t-11"] {
        let t = state.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(t.status, TaskStatus::Cancelled);
        assert!(t.needs_review);
        assert_eq!(t.display_state().code, "needs_review");
    }
}

#[tokio::test]
async fn cancel_degrades_to_local_only_when_dsh_lacks_fenced_cancel() {
    let st = fixture().await;
    let home = st.data_dir.to_string_lossy().to_string();
    let (mut ws, conn_id) = connect_cancel_bridge(&st, &home).await;
    let scope = "master/paired/[\"bot\",\"alice\"]".to_string();
    st.commit(|s, _| {
        let mut t = legacy_task("t-20", "running", &st.data_dir);
        t.attempt_id = "att-20".into();
        t.native_session_id = Some("s-live".into());
        t.dsh_receipt = Some(crate::backend::models::DshReceipt {
            session_id: "s-live".into(),
            request_id: "chaobot-att-20".into(),
            host_home: home.clone(),
            submitted_at_ms: 0,
            bridge_generation: Some(conn_id),
            accepted: true,
            started: false,
            reconciling: false,
            proof: None,
        });
        s.tasks.push(t);
        s.master_scopes.insert("t-20".into(), scope.clone());
        Ok(())
    })
    .await
    .unwrap();

    routing::CONVERSATION
        .scope(scope.clone(), async {
            let targets = server::Targets::load(&st, "取消 t-20", "u-1").await;
            let out = server::execute_supervisor_tool(
                &st,
                "wecom",
                "chaobot_stop_task",
                &json!({"task_id": "t-20", "attempt_id": "att-20"}),
                Some((&targets, "取消 t-20")),
            )
            .await;
            assert_eq!(out.status, "done", "{}", out.text);
            assert!(
                out.text.contains("session/cancel") && out.text.contains("远端状态未知"),
                "{}",
                out.text
            );
        })
        .await;

    while let Ok(Some(Ok(msg))) = timeout(Duration::from_millis(120), ws.next()).await {
        if let Ok(v) = serde_json::from_str::<Value>(msg.to_text().unwrap_or("")) {
            assert_ne!(v["endpoint"], "session/cancel", "must not send blind cancel RPC: {v}");
        }
    }
    let state = disk(&st);
    let t = state.tasks.iter().find(|t| t.id == "t-20").unwrap();
    assert_eq!(t.status, TaskStatus::Cancelled);
    assert!(t.needs_review);
    assert_eq!(t.display_state().label, "已停止本机跟踪");
    assert!(state.messages["chaobot"]
        .iter()
        .any(|m| m.content.contains("t-20") && m.content.contains("远端状态未知")));
    assert!(state
        .mobile_outbox
        .get("t-20:att-20")
        .is_some_and(|n| n.body.contains("远端状态未知")));
}

#[tokio::test]
async fn cancel_rpc_timeout_cleans_pending_and_never_fakes_success() {
    let st = fixture().await;
    st.dsh_bridge.set_cancel_timeout_ms(80);
    let home = st.data_dir.to_string_lossy().to_string();
    let (mut ws, conn_id) = connect_cancel_bridge(&st, &home).await;
    let receipt = crate::backend::models::DshReceipt {
        session_id: "s-hang".into(),
        request_id: "chaobot-att-21".into(),
        host_home: home,
        submitted_at_ms: 0,
        bridge_generation: Some(conn_id),
        accepted: true,
        started: false,
        reconciling: false,
        proof: None,
    };
    let seen_cancel = tokio::spawn(async move {
        let req = receive(&mut ws).await;
        assert_eq!(req["endpoint"], "session/cancel");
        assert_eq!(req["args"]["request"]["sessionId"], "s-hang");
        assert_eq!(req["args"]["request"]["requestId"], "chaobot-att-21");
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let err = st.dsh_bridge.session_cancel("s-hang", &receipt).await.unwrap_err();
    assert!(err.contains("超时"), "{err}");
    seen_cancel.await.unwrap();
}

#[tokio::test]
async fn hello_host_home_is_not_overwritten_by_later_ready_home() {
    let st = fixture().await;
    let dsh_home = r"C:\Users\demo\.dsh";
    let (mut ws, _) = connect_cancel_bridge(&st, dsh_home).await;
    ws.send(frame(json!({
        "type": "hello",
        "clientId": "desktop-bridge",
        "hostHome": r"C:\Users\demo"
    })))
    .await
    .unwrap();
    ws.send(frame(json!({
        "type": "stream-item",
        "streamId": "$events",
        "value": {"type": "ready", "clientId": "desktop-bridge", "host": {"home": r"C:\Users\demo"}}
    })))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(st.dsh_bridge.connection().await.unwrap().home, dsh_home);
}

#[test]
fn task_display_state_is_consistent_across_receipt_lifecycle() {
    use crate::backend::models::task_display_state;
    let ds = |status, archived, review, attempt, has_r, acc, rec, local| {
        task_display_state(status, archived, review, attempt, has_r, acc, false, rec, local)
    };
    assert_eq!(ds("running", false, false, "a", false, false, false, false).code, "registered");
    assert_eq!(ds("running", false, false, "a", true, false, false, false).code, "awaiting_ack");
    assert_eq!(ds("running", false, false, "a", true, true, false, false).code, "accepted");
    assert_eq!(task_display_state("running", false, false, "a", true, true, true, false, false).code, "executing");
    assert_eq!(ds("running", false, false, "a", true, false, true, false).code, "reconciling");
    assert_eq!(ds("queued", false, false, "a", false, false, false, false).code, "queued");
    assert_eq!(ds("queued", false, false, "a", true, true, false, false).code, "dsh_queued");
    assert_eq!(ds("queued", false, false, "a", true, true, false, false).label, "DSH 排队中");
    assert_eq!(ds("waiting_approval", false, false, "apr-1", false, false, false, false).code, "waiting_local_approval");
    assert_eq!(ds("waiting_approval", false, false, "att-1", true, true, false, true).code, "waiting_local_approval");
    assert_eq!(ds("waiting_approval", false, false, "att-1", true, true, false, false).code, "waiting_dsh_approval");
    assert_eq!(ds("waiting_input", false, false, "att-1", true, true, true, false).code, "waiting_dsh_input");
    assert_eq!(ds("waiting_input", false, false, "att-1", true, true, false, false).code, "waiting_input");
    assert_eq!(ds("cancelled", false, true, "att-1", true, false, false, false).code, "needs_review");
    assert_eq!(ds("cancelled", true, true, "att-1", true, false, false, false).code, "archived");
    assert_eq!(ds("completed", false, false, "att-1", true, true, false, false).code, "completed");
}

#[tokio::test]
async fn acknowledge_syncs_to_master_and_paired_outbox() {
    let st = fixture().await;
    let paired = "master/paired/[\"bot\",\"alice\"]".to_string();
    st.commit(|s, _| {
        let mut review = legacy_task("t-rev", "failed", &st.data_dir);
        review.needs_review = true;
        review.attempt_id = "att-rev".into();
        s.tasks.push(review);
        s.master_scopes.insert("t-rev".into(), paired.clone());


        Ok(())
    })
    .await
    .unwrap();

    assert!(control(&st, "t-rev", "acknowledge", Some("att-rev"))
        .await
        .status()
        .is_success());
    let state = disk(&st);
    assert!(state.messages["chaobot"]
        .iter()
        .any(|m| m.dispatch_task_id.is_none() && m.content.contains("已人工核对")));
    assert!(state
        .mobile_outbox
        .contains_key("ack-review:t-rev:att-rev"));

}

#[tokio::test]
async fn plan_confirmation_binding_rejects_modification_expiry_replay_and_tampering() {
    let st = fixture().await;
    let ws_dir = st.data_dir.join("repo");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_path = ws_dir.to_string_lossy().to_string();
    let (mut ws, _) = connect_cancel_bridge(&st, &ws_path).await;
    ws.send(frame(json!({
        "type": "stream-item",
        "streamId": "$workspaces",
        "value": {"type": "baseline", "value": {"items": [
            {"id": "ws-1", "name": "repo", "path": ws_path, "sessionIds": []}
        ]}}
    })))
    .await
    .unwrap();
    wait_for_workspace(&st, 1).await;

    let focus = routing::Focus {
        workspace: "ws-1".into(),
        path: ws_path.clone(),
        session: None,
        task: None,
    };
    let offer_plan = |summary: &str, opt: &str| {
        let st = st.clone();
        let focus = focus.clone();
        let summary = summary.to_string();
        let opt = opt.to_string();
        async move {
            let preview = server::confirm::offer(
                &st,
                "检查 repo 顶层文件".into(),
                opt,
                summary,
                vec![focus],
                None,
                true,
                false,
            )
            .await
            .unwrap();
            assert!(preview.contains("执行方案") && preview.contains("优化后指令"), "{preview}");
            st.append_message(ChatMessage::assistant("chaobot", preview.clone())).await;
            preview
                .split_once("确认 ")
                .and_then(|(_, rest)| rest.split('」').next())
                .unwrap()
                .to_string()
        }
    };

    // Wrong code never dispatches and leaves plan intact; modification invalidates plan.
    let code1 = offer_plan("只读列出文件", "在当前新会话只读列出顶层文件").await;
    let wrong = server::handle_master_message(st.clone(), input("确认 deadbeef00")).await;
    assert!(wrong.dispatched_task_id().is_none() && wrong.reply.contains("不匹配"), "{}", wrong.reply);
    assert!(disk(&st).pending_dispatches.contains_key("master/desktop"));
    let modified = server::handle_master_message(
        st.clone(),
        input(&format!("确认 {code1} 改成只看 markdown")),
    )
    .await;
    assert!(modified.dispatched_task_id().is_none() && modified.reply.contains("已作废"), "{}", modified.reply);
    assert!(!disk(&st).pending_dispatches.contains_key("master/desktop"));

    // Tampered prompt hash invalidates plan without executing.
    let code2 = offer_plan("只读列出文件", "原始优化指令").await;
    st.commit(|s, _| {
        s.pending_dispatches.get_mut("master/desktop").unwrap().prompt = "被篡改的指令".into();
        Ok(())
    })
    .await
    .unwrap();
    let tampered = server::handle_master_message(st.clone(), input(&format!("确认 {code2}"))).await;
    assert!(tampered.dispatched_task_id().is_none() && tampered.reply.contains("校验不一致"), "{}", tampered.reply);
    assert!(disk(&st).tasks.is_empty());

    // Expired plan never executes.
    let code3 = offer_plan("只读列出文件", "未过期时生成的指令").await;
    st.commit(|s, _| {
        s.pending_dispatches.get_mut("master/desktop").unwrap().created -= 301;
        Ok(())
    })
    .await
    .unwrap();
    let expired = server::handle_master_message(st.clone(), input(&format!("确认 {code3}"))).await;
    assert!(expired.dispatched_task_id().is_none() && expired.reply.contains("已过期"), "{}", expired.reply);
    assert!(disk(&st).tasks.is_empty());

    // A failed replacement must retire the old code. This card fit the previous
    // 4000-byte cap but would be cut short by the paired mobile outbox.
    let old = offer_plan("有效方案", "仅查看目录").await;
    let too_long = server::confirm::offer(
        &st, "大方案".into(), "长".repeat(1120), "列出文件".into(),
        vec![focus.clone()], None, true, false
    ).await.unwrap_err();
    assert!(too_long.contains("缩短"), "{too_long}");
    assert!(disk(&st).pending_dispatches.is_empty());
    assert!(server::handle_master_message(st.clone(), input(&format!("确认 {old}"))).await.dispatched_task_id().is_none());

    // A card absent from history, including one truncated before the code,
    // must never yield executable authority, even for an exact code.
    let unpublished = server::confirm::offer(
        &st, "读取".into(), "检查目录".into(), "".into(), vec![focus.clone()], None, true, false
    ).await.unwrap();
    let (prefix, rest) = unpublished.split_once("回复「").unwrap();
    st.append_message(ChatMessage::assistant("chaobot", prefix.to_owned())).await;
    let denied = server::handle_master_message(st.clone(), input(rest.split('」').next().unwrap())).await;
    assert!(denied.reply.contains("校验不一致") && disk(&st).tasks.is_empty());

    // Valid confirm executes once; replay fails safely.
    let code4 = offer_plan("只读列出文件", "在当前新会话只读列出顶层文件并回复 OK").await;
    for stale in ["确认".to_owned(), "/confirm".into(), "1".into(), "工作区 1".into(), format!("确认 {code1}")] {
        let out = server::handle_master_message(st.clone(), input(&stale)).await;
        assert!(out.dispatched_task_id().is_none(), "{}", out.reply);
        assert_eq!(disk(&st).pending_dispatches["master/desktop"].code, code4);
    }
    let first = server::handle_master_message(st.clone(), input(&format!("确认 {code4}"))).await;
    assert!(first.dispatched_task_id().is_some(), "{}", first.reply);
    assert!(first.reply.contains("已登记任务") && first.reply.contains("等待 DSH 确认"), "{}", first.reply);
    let replay = server::handle_master_message(st.clone(), input(&format!("确认 {code4}"))).await;
    assert!(replay.dispatched_task_id().is_none() && replay.reply.contains("没有对应的待确认任务"), "{}", replay.reply);
    assert_eq!(disk(&st).tasks.len(), 1);
    assert_eq!(disk(&st).tasks[0].last_prompt, "在当前新会话只读列出顶层文件并回复 OK");
}

#[tokio::test]
async fn paired_phone_can_confirm_only_the_complete_current_desktop_plan_once() {
    let st = fixture().await;
    let scope = {
        let mut cfg = st.config.write().await;
        cfg.wecom.enabled = true;
        cfg.wecom.share_desktop = true;
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
        cfg.wecom.desktop_scope()
    };
    let path = st.data_dir.to_string_lossy().to_string();
    let (mut bridge, _) = connect_cancel_bridge(&st, &path).await;
    bridge.send(frame(json!({
        "type":"stream-item","streamId":"$workspaces",
        "value":{"type":"baseline","value":{"items":[
            {"id":"ws-1","name":"demo","path":path,"sessionIds":[]}
        ]}}
    }))).await.unwrap();
    wait_for_workspace(&st, 1).await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = st.clone();
    let listener_job = tokio::spawn(async move {
        let ws = wecom::connect(&url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut phone = accept_async(listener.accept().await.unwrap().0).await.unwrap();
    let auth = receive(&mut phone).await;
    phone.send(frame(json!({"headers":auth["headers"],"errcode":0}))).await.unwrap();

    let mut codes = Vec::new();
    for suffix in ["最初要求", "修改后的要求"] {
        let mut request = input(&format!("派单：在 demo 工作区列出文件，{}，{suffix}", "细".repeat(900)));
        request.repo_root = Some(path.clone());
        let card = server::handle_master_message(st.clone(), request).await;
        assert!(receive_alice_push(&mut phone).await.starts_with("【桌面】"));
        let mobile = receive_alice_push(&mut phone).await;
        assert_eq!(mobile, card.reply);
        assert!(mobile.contains(suffix) && mobile.len() <= crate::backend::mobile::NOTICE_BYTES);
        codes.push(mobile.split_once("回复「").unwrap().1.split('」').next().unwrap().to_owned());
    }
    let plan = disk(&st).pending_dispatches[&scope].clone();
    assert_ne!(plan.compute_hash("master/desktop"), plan.plan_hash);
    let mut changed = plan.clone();
    changed.options = Some(serde_json::from_value(json!({"permission":"other"})).unwrap());
    assert_ne!(plan.plan_hash, changed.compute_hash(&scope));
    for (id, chat, text) in [
        ("bare", "single", "确认"), ("old", "single", &codes[0]), ("other", "group", &codes[1])
    ] {
        let reply = wecom_reply(&mut phone, id, "alice", chat, text).await;
        assert!(reply.contains("未派单"), "{reply}");
        assert!(disk(&st).tasks.is_empty());
    }
    let reply = wecom_reply(&mut phone, "ok", "alice", "single", &codes[1]).await;
    assert!(reply.contains("已登记任务"), "{reply}");
    let replay = server::handle_master_message(st.clone(), input(&codes[1])).await;
    assert!(replay.dispatched_task_id().is_none());
    let state = disk(&st);
    assert_eq!(state.tasks.len(), 1);
    assert_eq!(state.tasks[0].last_prompt, plan.prompt);
    assert_eq!(state.master_scopes[&state.tasks[0].id], scope);
    assert!(state.messages["chaobot"].iter().any(|m|
        m.id.starts_with("ack-") && m.source.as_deref() == Some("wecom")
        && m.content.contains("本机已登记，正在等待 DSH 受理")
    ));
    listener_job.abort();
}

#[tokio::test]
async fn paired_desktop_and_wecom_sync_ordinary_messages_and_plan_cards_in_order() {
    let st = fixture().await;
    let paired = "master/paired/[\"testbot\",\"alice\"]".to_string();
    st.commit(|s, events| {
        for (id, role, source, content) in [
            ("u-d1", "user", "desktop", "帮我看看 wangzi"),
            ("a-d1", "assistant", "desktop", "执行方案（尚未派单）确认 abcdef1234"),
            ("u-w1", "user", "wecom", "手机回复"),
            ("a-w1", "assistant", "wecom", "手机已收到"),
            ("a-d2", "assistant", "desktop", "桌面普通回复"),
        ] {
            let msg = crate::backend::models::ChatMessage {
                id: id.into(),
                session_id: "chaobot".into(),
                role: role.into(),
                source: Some(source.into()),
                content: content.into(),
                thinking: None,
                created_at: Utc::now().to_rfc3339(),
                streaming: None,
                steps: None,
                dispatch_task_id: None,
                approval_id: None,
                error_card: None,
            };
            s.master_scopes.insert(msg.id.clone(), paired.clone());
            let arc = std::sync::Arc::new(msg);
            s.messages.entry("chaobot".into()).or_default().push(arc.clone());
            events.push(crate::backend::models::WsServerEvent::MessageAdded { message: arc });
        }
        Ok(())
    })
    .await
    .unwrap();

    let state = disk(&st);
    let mut entries: Vec<_> = state
        .mobile_outbox
        .iter()
        .filter(|(k, _)| k.starts_with("chat:"))
        .collect();
    entries.sort_by_key(|(_, n)| n.seq);
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert_eq!(entries[0].0, "chat:u-d1");
    assert_eq!(entries[0].1.body, "【桌面】帮我看看 wangzi");
    assert_eq!(entries[1].0, "chat:a-d1");
    assert!(entries[1].1.body.contains("abcdef1234"));
    assert_eq!(entries[2].0, "chat:a-d2");
    assert_eq!(entries[2].1.body, "桌面普通回复");
    assert!(entries[0].1.seq < entries[1].1.seq && entries[1].1.seq < entries[2].1.seq);
}
