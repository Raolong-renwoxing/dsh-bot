use super::{ws_events, ExecutionSnapshot};
use crate::backend::{
    models::{ChatMessage, ExecutionStep, PersistedState, WorkerKind},
    state::BackendState,
};
use axum::{routing::get, Router};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio_tungstenite::connect_async;
use uuid::Uuid;

fn mixed_history(count: usize) -> PersistedState {
    let mut state: PersistedState = serde_json::from_value(json!({
        "taskCounter": 9, "tasks": [], "messages": {},
        "approvals": {"ap": {
            "id": "ap", "taskId": "t-0", "worker": "dsh", "category": "git_push",
            "actionLabel": "待审批", "targetPath": "a", "commandPreview": "preview",
            "impactSummary": "abc", "status": "pending", "createdAt": "x"
        }},
        "activities": [], "routines": [], "daemonLogs": ["private"]
    }))
    .unwrap();
    for i in 0..9 {
        state.tasks.push(
            serde_json::from_value(json!({
                "id": format!("t-{i}"), "title": "任务",
                "worker": if i == 8 { "codex" } else { "dsh" },
                "projectName": "test", "repoRoot": "a", "workingDir": "a", "status": "running",
                "archived": false, "unread": false, "lastPrompt": "q", "lastOutputPreview": "a",
                "diffPatch": "p".repeat(16000), "createdAt": "x", "updatedAt": "x"
            }))
            .unwrap(),
        );
    }
    let messages = (0..count)
        .map(|i| ChatMessage {
            id: format!("m-{i:08}"),
            session_id: "chaobot".into(),
            role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
            content: "看一下这次更新的内存和延迟。".repeat(24),
            created_at: "2026-12-26T00:00:00Z".into(),
            source: None,
            thinking: (i % 4 == 1).then(|| "推理记录".repeat(80)),
            streaming: None,
            steps: (i % 10 == 1).then(|| {
                vec![ExecutionStep {
                    id: i.to_string(),
                    tool: "test".into(),
                    summary: "工具".into(),
                    duration_ms: 1,
                    status: "ok".into(),
                    output: Some("z".repeat(2048)),
                    resume_question: None,
                }]
            }),
            dispatch_task_id: None,
            approval_id: None,
            error_card: None,
        })
        .map(std::sync::Arc::new)
        .collect();
    state.messages.insert("chaobot".into(), messages);
    state
}

fn original_snapshot(state: &PersistedState) -> Value {
    json!({
        "type":"execution_snapshot",
        "tasks": state.tasks.iter().filter(|t| t.worker == WorkerKind::Dsh).collect::<Vec<_>>(),
        "approvals": state.approvals, "messages": state.messages,
        "activities": state.activities, "routines": state.routines,
    })
}

#[tokio::test]
async fn websocket_sends_filtered_history_then_committed_message() {
    let dir = std::env::temp_dir().join(format!("chaobot-snapshot-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir.clone()).await;
    let expected = {
        let mut state = st.state.write().await;
        let fixture = mixed_history(2);
        state.tasks = fixture.tasks;
        state.messages = fixture.messages;
        state.approvals = fixture.approvals;
        original_snapshot(&state)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/ws/events", get(ws_events))
        .with_state(st.clone());
    let server = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });
    let (ws, _) = connect_async(format!("ws://{addr}/ws/events"))
        .await
        .unwrap();
    let mut frames =
        ws.map(|result| serde_json::from_str::<Value>(result.unwrap().to_text().unwrap()).unwrap());

    tokio::time::timeout(Duration::from_secs(8), async {
        let first = frames.next().await.unwrap();
        assert_eq!(first, expected);
        assert_eq!(first["tasks"].as_array().unwrap().len(), 8);
        assert_eq!(first["approvals"]["ap"]["status"], "pending");
        assert_eq!(first["messages"]["chaobot"][1]["steps"][0]["tool"], "test");
        assert!(first.get("daemonLogs").is_none());

        let (mut recent, _) = connect_async(format!("ws://{addr}/ws/events?history=recent"))
            .await
            .unwrap();
        for kind in ["execution_snapshot", "health_update", "dsh_bridge_update"] {
            let msg = recent.next().await.unwrap().unwrap();
            let frame: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            assert_eq!(frame["type"], kind);
        }
        let task = st.state.read().await.tasks[0].clone();
        st.events_tx
            .send(super::WsServerEvent::TaskUpdated { task: task.clone() })
            .unwrap();
        let msg = recent.next().await.unwrap().unwrap();
        let update: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        assert_eq!(update["type"], "task_updated");
        assert_eq!(update["diffDeferred"], true);
        assert!(update["task"]["diffPatch"].is_null());
        assert_eq!(update["task"]["id"], task.id);

        let message = ChatMessage::assistant("chaobot", "已完成".into());
        st.save_message(message.clone()).await.unwrap();
        assert_eq!(frames.next().await.unwrap()["type"], "health_update");
        assert_eq!(frames.next().await.unwrap()["type"], "dsh_bridge_update");
        assert_eq!(
            frames.next().await.unwrap(),
            json!({"type":"task_updated","task":task})
        );
        assert_eq!(
            frames.next().await.unwrap(),
            json!({"type":"message_added","message":message})
        );
    })
    .await
    .unwrap();
    drop(frames);
    server.abort();
    let _ = server.await;
    drop(st);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore = "release benchmark with 10,000 synthetic messages"]
fn benchmark_execution_snapshot() {
    let state = mixed_history(10_000);
    let expected = original_snapshot(&state);
    let encoded = ExecutionSnapshot::capture(&state, false, None)
        .encode()
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), expected);
    let bytes = expected.to_string().len();
    assert_eq!(encoded.len(), bytes);
    let recent = ExecutionSnapshot::capture(&state, true, None)
        .encode()
        .unwrap();
    let frame: Value = serde_json::from_str(&recent).unwrap();
    assert_eq!(
        frame["messages"]["chaobot"].as_array().unwrap(),
        &expected["messages"]["chaobot"].as_array().unwrap()[9950..]
    );
    assert_eq!(frame["approvals"], expected["approvals"]);
    assert_eq!(frame["deferredDiffIds"].as_array().unwrap().len(), 8);
    let sizes = [bytes, bytes, recent.len()];
    drop((encoded, expected, recent, frame));
    let names = [
        "old_capture",
        "old_total",
        "full_capture",
        "full_total",
        "recent_capture",
        "recent_total",
    ];
    let mut p95 = names.map(|_| Vec::new());
    for round in 0..5 {
        let mut samples = names.map(|_| Vec::new());
        for i in 0..104 {
            for j in 0..3 {
                let side = (i + j + round) % 3;
                let start = Instant::now();
                let (capture, total, len) = if side == 0 {
                    let snapshot = original_snapshot(&state);
                    let capture = start.elapsed();
                    let payload = std::hint::black_box(snapshot.to_string());
                    (capture, start.elapsed(), payload.len())
                } else {
                    let snapshot = ExecutionSnapshot::capture(&state, side == 2, None);
                    let capture = start.elapsed();
                    let payload = std::hint::black_box(snapshot.encode().unwrap());
                    (capture, start.elapsed(), payload.len())
                };
                assert_eq!(len, sizes[side]);
                if i >= 4 {
                    samples[2 * side].push(capture);
                    samples[2 * side + 1].push(total);
                }
            }
        }
        for (times, series) in samples.iter_mut().zip(&mut p95) {
            times.sort_unstable();
            assert_eq!(times.len(), 100);
            series.push(times[94]);
        }
    }
    println!("bytes={sizes:?}");
    for (name, mut series) in names.into_iter().zip(p95) {
        series.sort_unstable();
        println!(
            "{name} p95 median={:?} min={:?} max={:?}",
            series[2], series[0], series[4]
        );
    }
}

#[test]
fn earlier_page_is_stable_after_append_and_rejects_a_shifted_anchor() {
    use crate::backend::history::{Cursor, Page};
    let mut state = mixed_history(105);
    let recent = ExecutionSnapshot::capture(&state, true, None);
    let frame = serde_json::to_value(&recent).unwrap();
    let cursor: Cursor =
        serde_json::from_value(frame["historyCursors"]["chaobot"].clone()).unwrap();
    let messages = state.messages.get_mut("chaobot").unwrap();
    messages.push(ChatMessage::assistant("chaobot", "new".into()).into());
    let previous = Page::before(messages, cursor.clone()).unwrap();
    let page = serde_json::to_value(previous).unwrap();
    assert_eq!(page["messages"], json!(&messages[5..55]));
    assert_eq!(frame["messages"]["chaobot"], json!(&messages[55..105]));
    messages.remove(0);
    assert!(Page::before(messages, cursor).is_none());
}

#[tokio::test(flavor = "current_thread")]
async fn scoped_switch_and_lag_recover_global_state() {
    use crate::backend::models::{TaskStatus, WsServerEvent};
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;

    let dir = std::env::temp_dir().join(format!("chaobot-lag-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir.clone()).await;
    let mut fixture = mixed_history(105);
    let approval = fixture.approvals.remove("ap").unwrap();
    fixture.messages.insert(
        "t-0".into(),
        vec![ChatMessage::assistant("t-0", "task".into()).into()],
    );
    *st.state.write().await = fixture;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/ws/events?history=recent&sessionId=chaobot",
        listener.local_addr().unwrap()
    );
    let app = Router::new()
        .route("/ws/events", get(ws_events))
        .with_state(st.clone());
    let server = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });
    let parse = |msg: Message| serde_json::from_str::<Value>(msg.to_text().unwrap()).unwrap();
    tokio::time::timeout(Duration::from_secs(8), async {
        let (mut ws, _) = connect_async(&url).await.unwrap();
        let frame = parse(ws.next().await.unwrap().unwrap());
        assert_eq!(frame["messages"].as_object().unwrap().len(), 1);
        assert_eq!(frame["messages"]["chaobot"].as_array().unwrap().len(), 50);
        assert_eq!(frame["historySessionId"], "chaobot");
        assert!(frame["approvals"].as_object().unwrap().is_empty());
        for kind in ["health_update", "dsh_bridge_update"] {
            assert_eq!(parse(ws.next().await.unwrap().unwrap())["type"], kind);
        }
        ws.send(Message::Text(
            json!({"type":"select_session","sessionId":"t-0"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let page = parse(ws.next().await.unwrap().unwrap());
        assert_eq!(page["type"], "history_window");
        assert_eq!(page["sessionId"], "t-0");
        assert_eq!(page["page"]["messages"][0]["content"], "task");
        st.save_message(ChatMessage::assistant("chaobot", "hidden".into()))
            .await
            .unwrap();
        st.save_message(ChatMessage::assistant("t-0", "visible".into()))
            .await
            .unwrap();
        assert_eq!(
            parse(ws.next().await.unwrap().unwrap())["message"]["content"],
            "visible"
        );

        // Single-threaded producer runs without yielding, forcing the 128-slot stream to lag.
        {
            let mut state = st.state.write().await;
            state.tasks[0].status = TaskStatus::Completed;
            state.approvals.insert("ap".into(), approval.clone());
            st.events_tx
                .send(WsServerEvent::ApprovalRequested { approval })
                .unwrap();
            for _ in 0..256 {
                st.events_tx
                    .send(WsServerEvent::TaskUpdated {
                        task: state.tasks[0].clone(),
                    })
                    .unwrap();
            }
        }
        assert!(matches!(
            ws.next().await,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ));
        let (mut recovered, _) = connect_async(url.replace("=chaobot", "=t-0"))
            .await
            .unwrap();
        let frame = parse(recovered.next().await.unwrap().unwrap());
        assert_eq!(frame["tasks"][0]["status"], "completed");
        assert_eq!(frame["approvals"]["ap"]["status"], "pending");
        assert_eq!(frame["messages"]["t-0"][1]["content"], "visible");
        assert!(frame["messages"].get("chaobot").is_none());
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
    drop(st);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn native_feed_tracks_commits_once_without_an_open_window() {
    use crate::backend::{
        models::{TaskStatus, WsServerEvent},
        notifications::Feed,
    };
    let dir = std::env::temp_dir().join(format!("chaobot-feed-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir.clone()).await;
    let mut fixture = mixed_history(0);
    fixture.tasks[0].status = TaskStatus::Completed;
    *st.state.write().await = fixture;
    let (mut feed, initial) = Feed::subscribe(&st).await;
    assert_eq!(initial.pending, 1);
    assert_eq!(initial.target.as_deref(), Some("t-0"));
    assert_eq!(initial.running, 7);
    tokio::time::timeout(Duration::from_secs(5), async {
        st.commit(|state, events| {
            // Replaying the old completion and approval must not generate notices.
            events.push(WsServerEvent::TaskUpdated {
                task: state.tasks[0].clone(),
            });
            events.push(WsServerEvent::ApprovalRequested {
                approval: state.approvals["ap"].clone(),
            });
            let mut second = state.approvals["ap"].clone();
            second.id = "ap2".into();
            second.task_id = "t-1".into();
            second.created_at = "y".into();
            state.approvals.insert(second.id.clone(), second.clone());
            events.push(WsServerEvent::ApprovalRequested { approval: second });
            Ok(())
        })
        .await
        .unwrap();
        let new = feed.next(&st).await.unwrap();
        assert_eq!(new.summary.pending, 2);
        assert_eq!(new.summary.target.as_deref(), Some("t-0"));
        assert_eq!(new.notices.len(), 1);
        assert_eq!(new.notices[0].session, "t-1");
        assert!(new.notices[0].body.contains("preview"));
        st.commit(|state, events| {
            let first = state.approvals.get_mut("ap").unwrap();
            first.status = "rejected".into();
            events.push(WsServerEvent::ApprovalResolved {
                approval: first.clone(),
            });
            let task = &mut state.tasks[0];
            task.attempt_id = "retry".into();
            for _ in 0..2 {
                events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            }
            Ok(())
        })
        .await
        .unwrap();
        let resolved = feed.next(&st).await.unwrap();
        assert_eq!(resolved.summary.target.as_deref(), Some("t-1"));
        assert!(resolved.notices.is_empty());
        let retry = feed.next(&st).await.unwrap();
        assert_eq!(retry.notices.len(), 1);
        assert!(retry.notices[0].title.contains("已完成"));
        assert_eq!(retry.notices[0].session, "t-0");

        // Force a lag. Only the newly completed attempt should be delivered.
        st.commit(|state, events| {
            state.tasks[1].status = TaskStatus::Completed;
            for _ in 0..256 {
                events.push(WsServerEvent::TaskUpdated {
                    task: state.tasks[1].clone(),
                });
            }
            Ok(())
        })
        .await
        .unwrap();
        let recovered = feed.next(&st).await.unwrap();
        assert_eq!(recovered.summary.running, 6);
        assert_eq!(recovered.summary.pending, 1);
        assert_eq!(recovered.notices.len(), 1);
        assert_eq!(recovered.notices[0].session, "t-1");
    })
    .await
    .unwrap();
    drop(feed);
    drop(st);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn native_deltas_arrive_before_completion_and_never_enter_legacy_history() {
    use axum::{body::Body, routing::post, Json};
    use futures_util::stream;
    use std::{convert::Infallible, sync::Arc};
    use tokio::sync::Notify;

    let dir = std::env::temp_dir().join(format!("chaobot-stream-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir.clone()).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    {
        let mut cfg = st.config.write().await;
        cfg.model.provider = "openai-compatible".into();
        cfg.model.api_key = "local-fixture".into();
        cfg.model.base_url = format!("http://{addr}");
    }

    // The model cannot finish until the client acknowledges the first delta.
    let gate = Arc::new(Notify::new());
    let blocked = gate.clone();
    let app = Router::new()
        .route("/ws/events", get(ws_events))
        .route(
            "/api/sessions/{id}/messages",
            post(super::post_session_message),
        )
        .route(
            "/chat/completions",
            post(move |Json(body): Json<Value>| async move {
                assert_eq!(body["stream"], true);
                let event = |delta, reason| {
                    let data = json!({"choices": [{"delta":delta, "finish_reason":reason}]});
                    format!("data: {data}\r\n\r\n")
                };
                let first = event(
                    json!({"reasoning_content":"私密", "content":"<thi"}),
                    Value::Null,
                ) + &event(json!({"content":"nk>内部</think>第一段"}), Value::Null);
                let last = event(json!({"content":"第二段"}), json!("stop")) + "data: [DONE]\n\n";
                let parts =
                    stream::iter([Ok::<_, Infallible>(first)]).chain(stream::once(async move {
                        blocked.notified().await;
                        Ok::<_, Infallible>(last)
                    }));
                (
                    [("content-type", "text/event-stream; charset=utf-8")],
                    Body::from_stream(parts),
                )
            }),
        )
        .with_state(st.clone());
    let server = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });

    tokio::time::timeout(Duration::from_secs(10), async {
        let connect = |query: &'static str| async move {
            let url = format!("ws://{addr}/ws/events?history=recent&sessionId=chaobot{query}");
            let (ws, _) = connect_async(url).await.unwrap();
            let mut frames = ws.map(|result| {
                serde_json::from_str::<Value>(result.unwrap().to_text().unwrap()).unwrap()
            });
            for ty in ["execution_snapshot", "health_update", "dsh_bridge_update"] {
                assert_eq!(frames.next().await.unwrap()["type"], ty);
            }
            frames
        };
        let mut native = connect("&stream=1").await;
        let mut legacy = connect("").await;
        let result = reqwest::Client::new()
            .post(format!("http://{addr}/api/sessions/chaobot/messages"))
            .json(&json!({"stream":true, "content":"你好"}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(result["ok"], true);

        let user = native.next().await.unwrap();
        assert_eq!(user["message"]["role"], "user");
        assert_eq!(legacy.next().await.unwrap(), user);
        let expected = |delta: &str, done: bool| {
            json!({
                "type":"message_delta", "sessionId":"chaobot", "turnId":user["message"]["id"],
                "delta":delta, "done":done
            })
        };
        assert_eq!(native.next().await.unwrap(), expected("第一段", false));
        assert_eq!(st.state.read().await.messages["chaobot"].len(), 1);
        gate.notify_one();
        assert_eq!(native.next().await.unwrap(), expected("第二段", false));
        assert_eq!(native.next().await.unwrap(), expected("", true));
        let final_msg = native.next().await.unwrap();
        assert_eq!(final_msg["type"], "message_added");
        assert_eq!(final_msg["message"]["content"], "第一段第二段");
        assert_eq!(legacy.next().await.unwrap(), final_msg);
        assert_eq!(st.state.read().await.messages["chaobot"].len(), 2);
    })
    .await
    .unwrap();
    server.abort();
    let _ = server.await;
    drop(st);
    let _ = std::fs::remove_dir_all(dir);
}
