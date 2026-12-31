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
            .dispatched_task_id()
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
async fn damaged_config_restores_the_backup_and_never_overwrites_it() {
    let st = fixture().await;
    let dir = st.data_dir.clone();
    drop(st);
    let mut good = crate::backend::models::StoredConfig::default();
    good.model.model_name = "from-backup".into();
    let good = serde_json::to_vec(&good).unwrap();
    let broken = br#"{"model":{"apiKey":"private-key""#;
    std::fs::write(dir.join("config.prev.json"), &good).unwrap();
    std::fs::write(dir.join("config.json"), broken).unwrap();

    let st = BackendState::init_at(dir.clone()).await;
    assert_eq!(st.config.read().await.model.model_name, "from-backup");
    assert_eq!(std::fs::read(dir.join("config.json")).unwrap(), good);
    assert_eq!(std::fs::read(dir.join("config.damaged.json")).unwrap(), broken);
    let notice = st.state.read().await.messages["chaobot"][0].content.clone();
    assert!(notice.contains("已恢复为上一份备份") && !notice.contains("private-key"), "{notice}");

    // Even if the live file is damaged again, saving keeps the good backup.
    std::fs::write(dir.join("config.json"), broken).unwrap();
    let mut next = st.config.read().await.clone();
    next.model.model_name = "saved".into();
    st.save_config_atomic(next).await.unwrap();
    assert_eq!(std::fs::read(dir.join("config.prev.json")).unwrap(), good);
    let st = reopen(st).await;
    assert_eq!(st.config.read().await.model.model_name, "saved");
    assert!(!st.state.read().await.messages.contains_key("chaobot"));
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
    assert!(blocked.dispatched_task_id().is_none());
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
async fn archiving_needs_review_task_is_rejected_and_cancel_requires_attempt_id() {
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
    assert_eq!(
        control(&st, "t-review", "archive", Some("att-review"))
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert!(!disk(&st).tasks[0].archived);
    assert_eq!(
        control(&st, "t-live", "cancel", None).await.status(),
        StatusCode::CONFLICT
    );
    assert!(control(&st, "t-live", "cancel", Some("att-live"))
        .await
        .status()
        .is_success());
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
async fn post_session_message_returns_started_task_and_keeps_desktop_errors_off_master() {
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
    let rejected: Value = client
        .post(format!("http://{addr}/api/sessions/t-review/messages"))
        .json(&json!({"content": "继续"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rejected["ok"], false);
    assert_eq!(
        disk(&st).messages.get("chaobot").map_or(0, Vec::len),
        master_before
    );

    let started: Value = client
        .post(format!("http://{addr}/api/sessions/t-ok/messages"))
        .json(&json!({"content": "跑剩余测试"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(started["ok"], true);
    assert_eq!(started["task"]["id"], "t-ok");
    assert_eq!(started["task"]["status"], "running");
}
