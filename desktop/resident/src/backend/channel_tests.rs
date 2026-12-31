//! Loopback integration tests. No production credentials, user data or network services.
use super::{
    models::ChatMessage,
    server::{self, MasterMessageInput},
    state::BackendState,
    wecom,
};
use axum::{
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::{net::TcpListener, time::timeout};
use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};
use uuid::Uuid;

#[path = "recovery_tests.rs"]
mod recovery_tests;
#[path = "receipt_tests.rs"]
mod receipt_tests;
#[path="master_tests.rs"]
mod master_tests;

async fn fixture() -> Arc<BackendState> {
    let dir = std::env::temp_dir().join(format!("chaobot-test-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir).await;
    st.config.write().await.tools.dsh_bridge_token.clear();
    st
}

/// Every dispatch from a chat waits for this reply.
async fn confirm(st: &Arc<BackendState>, source: &'static str) -> server::MasterMessageOutcome {
    server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "确认".into(),
            source,
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await
}

fn native_call(name:&str,args:Value)->Json<Value>{
    Json(json!({"choices":[{"finish_reason":"tool_calls","message":{"role":"assistant","tool_calls":[
        {"id":"call-native","type":"function","function":{"name":name,"arguments":args.to_string()}}
    ]}}]}))
}

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    addr.to_string()
}

async fn receive<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    ws: &mut tokio_tungstenite::WebSocketStream<S>,
) -> Value {
    let msg = timeout(Duration::from_secs(8), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

fn frame(value: Value) -> Message {
    Message::Text(value.to_string().into())
}

async fn wait_for_workspace(st: &BackendState, expected_count: usize) {
    timeout(Duration::from_secs(4), async {
        while st.dsh_bridge.workspaces_snapshot().await.len() < expected_count {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn wecom_subscribes_deduplicates_and_shares_master_thread() {
    let st = fixture().await;
    let mock_model = Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            if body["temperature"].as_f64() == Some(0.0) {
                return Json(json!({
                    "choices": [{"message": {"content": r#"{"intent":"chat","confidence":0.99}"#}}]
                }));
            }
            let count = body["messages"].as_array().unwrap().len();
            Json(json!({
                "choices": [{"message": {"content": format!("<think>internal</think>第{count}条")}}]
            }))
        }),
    );
    let addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{addr}");
        cfg.model.api_key = "test".into();
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }

    // Seed an existing Desktop turn in the shared "chaobot" master conversation.
    st.append_message(ChatMessage {
        id: "u-desk".into(),
        session_id: "chaobot".into(),
        role: "user".into(),
        source: Some("desktop".into()),
        content: "桌面端之前的提问".into(),
        thinking: None,
        created_at: Utc::now().to_rfc3339(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;
    st.append_message(ChatMessage {
        id: "a-desk".into(),
        session_id: "chaobot".into(),
        role: "assistant".into(),
        source: None,
        content: "桌面端已回答".into(),
        thinking: None,
        created_at: Utc::now().to_rfc3339(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = st.clone();
    let handle = tokio::spawn(async move {
        let ws = wecom::connect(&url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut socket = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut socket).await;
    assert_eq!(auth["cmd"], "aibot_subscribe");
    assert_eq!(auth["body"]["bot_id"], "testbot");
    socket
        .send(frame(json!({"headers":auth["headers"],"errcode":0})))
        .await
        .unwrap();

    for (id, who, chat, count) in [
        ("bad", "bob", "single", 0),
        ("a", "alice", "single", 2),
        ("a", "alice", "single", 0),
        ("b", "alice", "single", 4),
        ("c", "alice", "group", 2),
    ] {
        socket
            .send(frame(json!({
                "cmd": "aibot_msg_callback",
                "headers": {"req_id": id},
                "body": {
                    "msgid": id,
                    "from": {"userid": who},
                    "chattype": chat,
                    "chatid": "group1",
                    "msgtype": "text",
                    "text": {"content": format!("hello {id}")}
                }
            })))
            .await
            .unwrap();
        if count == 0 {
            continue;
        }
        let opening = receive(&mut socket).await;
        assert_eq!(opening["cmd"], "aibot_respond_msg");
        assert_eq!(opening["headers"]["req_id"], id);
        assert_eq!(opening["body"]["stream"]["finish"], false);
        assert_eq!(opening["body"]["stream"]["content"], "正在处理…");
        socket
            .send(frame(json!({"headers":opening["headers"],"errcode":0})))
            .await
            .unwrap();
        let reply = receive(&mut socket).await;
        assert_eq!(reply["headers"], opening["headers"]);
        assert_eq!(
            reply["body"]["stream"]["id"],
            opening["body"]["stream"]["id"]
        );
        assert_eq!(reply["body"]["stream"]["finish"], true);
        assert_eq!(reply["body"]["stream"]["content"], format!("第{count}条"));
    }

    let messages = st.state.read().await.messages.clone();
    assert_eq!(messages.len(), 1);
    let master = messages.get("chaobot").unwrap();
    assert!(master.iter().any(|m| m.source.as_deref() == Some("desktop")));
    assert!(master.iter().any(|m| m.source.as_deref() == Some("wecom")));
    assert_eq!(master.len(), 8);
    handle.abort();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn ambiguous_dispatch_asks_before_starting_a_worker() {
    let st = fixture().await;
    for (content, worker) in [
        ("派单给 Codex：补单测", None),
        ("让 Codex 补单测", Some(super::models::WorkerKind::Dsh)),
        ("让 DSH 在 unknown-ws 工作区补单测", None),
    ] {
        let result = server::handle_master_message(
            st.clone(),
            MasterMessageInput {
                content: content.into(),
                source: "wecom",
                repo_root: None,
                force_dispatch: false,
                dsh_options: None,
                worker,
            },
        ).await;
        assert!(result.reply.contains("还未派单"), "{}", result.reply);
        assert!(result.dispatched_task_id().is_none());
        assert!(st.state.read().await.tasks.is_empty());
    }
}

#[tokio::test]
async fn wecom_dispatches_dsh_task_and_reports_completion_to_master() {
    run_wecom_dispatch(QuestionScenario::None).await;
}

#[tokio::test]
async fn wecom_answers_dsh_question_and_receives_original_task_result() {
    run_wecom_dispatch(QuestionScenario::Phone).await;
}

#[tokio::test]
async fn wecom_leaves_permission_questions_on_desktop() {
    run_wecom_dispatch(QuestionScenario::Permission).await;
}

#[derive(Clone, Copy, PartialEq)]
enum QuestionScenario {
    None,
    Phone,
    Permission,
}

fn wecom_text(id: &str, who: &str, chat: &str, text: &str) -> Message {
    let mut msg = json!({
        "cmd":"aibot_msg_callback","headers":{"req_id":id},
        "body":{"msgid":id,"from":{"userid":who},"chattype":chat,
                "msgtype":"text","text":{"content":text}}
    });
    if chat == "group" {
        msg["body"]["chatid"] = json!("group-1");
    }
    frame(msg)
}

type WeComSocket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

async fn wecom_reply(ws: &mut WeComSocket, id: &str, who: &str, chat: &str, text: &str) -> String {
    ws.send(wecom_text(id, who, chat, text)).await.unwrap();
    let opening = receive(ws).await;
    assert_eq!(opening["headers"]["req_id"], id);
    assert_eq!(opening["body"]["stream"]["finish"], false);
    ws.send(frame(json!({"headers":opening["headers"],"errcode":0}))).await.unwrap();
    let reply = receive(ws).await;
    assert_eq!(reply["headers"], opening["headers"]);
    assert_eq!(reply["body"]["stream"]["finish"], true);
    reply["body"]["stream"]["content"].as_str().unwrap().to_owned()
}

async fn receive_alice_push(ws: &mut WeComSocket) -> String {
    let msg = receive(ws).await;
    assert_eq!(msg["cmd"], "aibot_send_msg");
    assert_eq!(msg["body"]["chatid"], "alice");
    assert_eq!(msg["body"]["chat_type"], 1);
    ws.send(frame(json!({"headers":msg["headers"],"errcode":0}))).await.unwrap();
    msg["body"]["markdown"]["content"].as_str().unwrap().to_owned()
}

async fn run_wecom_dispatch(scenario: QuestionScenario) {
    let st = fixture().await;
    let demo_repo = st.data_dir.join("demo-ws");
    std::fs::create_dir_all(&demo_repo).unwrap();
    let demo_repo_str = demo_repo.to_string_lossy().replace('\\', "/");

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {
                    "items": [{"workspaceId": "ws-dsh", "path": demo_repo_str, "title": "demo-ws"}, {"workspaceId":"ws-2","path":"E:/other","title":"other"}]
                }
            }
        })))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    wait_for_workspace(&st, 2).await;
    st.config.write().await.tools.default_repo_root.clear();

    let (resume, mut resumed) = tokio::sync::oneshot::channel::<()>();
    let dsh_mock = tokio::spawn(async move {
        if scenario != QuestionScenario::None {
            dsh_ws.send(frame(json!({
                "type":"stream-item","streamId":"$events",
                "value":{"type":"ready","clientId":"active-client","host":{"home":"D:/test"}}
            }))).await.unwrap();
        }
        let mut follow_id = String::new();
        loop {
            let msg = receive(&mut dsh_ws).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "session/create" => {
                    assert_eq!(msg["args"]["request"]["workspaceId"], "ws-dsh");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"sessionId": "dsh-sess-1"}
                        })))
                        .await
                        .unwrap();
                }
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    assert_eq!(msg["args"]["request"]["sessionId"], "dsh-sess-1");
                    assert_eq!(msg["args"]["request"]["content"][0]["text"], "派单：补单测");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"ok": true}
                        })))
                        .await
                        .unwrap();
                    if scenario != QuestionScenario::None {
                        let question = if scenario == QuestionScenario::Permission {
                            json!({
                                "id":"access","question":"共享敏感工作区？","detail":"private-data",
                                "options":[{"label":"允许"},{"label":"拒绝"}],
                                "intent":{"kind":"approval","approve":"允许","reject":"拒绝"}
                            })
                        } else {
                            json!({"id":"format","question":"报告用哪种格式？",
                                "options":[{"label":"PDF"},{"label":"Markdown"}]})
                        };
                        dsh_ws.send(frame(json!({
                            "type":"stream-item","streamId":"$events",
                            "value":{"type":"waterfall","event":"user-questions/request",
                                "agentId":"dsh-sess-1","eventId":"question-1",
                                "request":{"questions":[question]}}
                        }))).await.unwrap();
                    }
                    if scenario == QuestionScenario::Phone {
                        let answer = receive(&mut dsh_ws).await;
                        assert_eq!(answer["endpoint"], "$events/result");
                        assert_eq!(answer["args"], json!({
                            "clientId":"active-client","eventId":"question-1",
                            "outcome":{"kind":"result","value":{"answers":[
                                {"id":"format","selected":["Markdown"]}
                            ]}}
                        }));
                        dsh_ws.send(frame(json!({
                            "type":"rpc-result","ok":true,"id":answer["id"],"value":null
                        }))).await.unwrap();
                    }
                    if scenario != QuestionScenario::None {
                        (&mut resumed).await.unwrap();
                    }
                    if scenario == QuestionScenario::Permission {
                        dsh_ws.send(frame(json!({
                            "type":"stream-item","streamId":"$events",
                            "value":{"type":"cancel","eventId":"question-1"}
                        }))).await.unwrap();
                    }
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": follow_id,
                            "value": {
                                "type": "event",
                                "event": {
                                    "type": "assistant/message",
                                    "message": {"content": [{"type": "text", "text": "已经分工，等待结果"}]}
                                }
                            }
                        })))
                        .await
                        .unwrap();
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": follow_id,
                            "value": {"type": "event", "event": {"type": "turn/end"}}
                        })))
                        .await
                        .unwrap();
                    for running in [true, false] {
                        let list = receive(&mut dsh_ws).await;
                        assert_eq!(list["endpoint"], "session/list");
                        dsh_ws.send(frame(json!({
                            "type":"rpc-result", "id":list["id"], "ok":true,
                            "value":{"items":[
                                {"sessionId":"dsh-sess-1","projections":{"values":{"subagentCatalog":[{"id":"child"}]}}},
                                {"sessionId":"child","running":running}
                            ]}
                        }))).await.unwrap();
                        if running {
                            for event in [
                                json!({"type":"assistant/message","message":{"content":[{"type":"text","text":"单测已补全"}]}}),
                                json!({"type":"turn/end"}),
                            ] {
                                dsh_ws.send(frame(json!({
                                    "type":"stream-item","streamId":follow_id,
                                    "value":{"type":"event","event":event}
                                }))).await.unwrap();
                            }
                        }
                    }
                    let probe=receive(&mut dsh_ws).await;
                    assert_eq!(probe["endpoint"], "session/list");
                    dsh_ws.send(frame(json!({"type":"rpc-result","id":probe["id"],"ok":true,
                        "value":{"items":[{"sessionId":"dsh-sess-1","cwd":demo_repo_str,"running":false}]}
                    }))).await.unwrap();
                    let followup = receive(&mut dsh_ws).await;
                    assert_eq!(followup["endpoint"], "session/prompt");
                    assert_eq!(followup["args"]["request"]["sessionId"], "dsh-sess-1");
                    assert_eq!(followup["args"]["request"]["content"][0]["text"], "列出测试结果");
                    dsh_ws.send(frame(json!({
                        "type":"rpc-result","id":followup["id"],"ok":true,"value":{}
                    }))).await.unwrap();
                    for event in [
                        json!({"type":"assistant/message","message":{"content":[{"type":"text","text":"第二轮结果：全部通过"}]}}),
                        json!({"type":"turn/end"}),
                    ] {
                        dsh_ws.send(frame(json!({
                            "type":"stream-item","streamId":follow_id,"value":{"type":"event","event":event}
                        }))).await.unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws.send(frame(json!({
                        "type":"rpc-result","id":list["id"],"ok":true,
                        "value":{"items":[{"sessionId":"dsh-sess-1","running":false}]}
                    }))).await.unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    {
        let mut cfg = st.config.write().await;
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = if scenario == QuestionScenario::Phone { "*" } else { "alice" }.into();
    }
    let wecom_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wecom_url = format!("ws://{}", wecom_listener.local_addr().unwrap());
    let state = st.clone();
    let wecom_handle = tokio::spawn(async move {
        let ws = wecom::connect(&wecom_url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut wecom_ws = accept_async(wecom_listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut wecom_ws).await;
    wecom_ws
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();

    for (id, text, expected) in [
        ("choose", "派单：补单测", "demo-ws"),
        ("invalid", "0", "编号不在列表里"),
        ("select", "1", "回复「确认」"),
    ] {
        let body = wecom_reply(&mut wecom_ws, id, "alice", "single", text).await;
        assert!(body.contains(expected), "{body}");
        assert!(st.state.read().await.tasks.is_empty());
    }

    let ack_text = wecom_reply(&mut wecom_ws, "d1", "alice", "single", "确认").await;
    assert!(ack_text.contains("demo-ws") && ack_text.contains("t-101"));

    if scenario != QuestionScenario::None {
        let question = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
            .await.expect("DSH question was not delivered to the WeCom sender");
        if scenario == QuestionScenario::Permission {
            assert!(question.contains("桌面"), "{question}");
            assert!(!question.contains("共享敏感工作区") && !question.contains("private-data"));
            let mobile = wecom_reply(&mut wecom_ws, "mobile", "alice", "single", "1").await;
            assert!(!mobile.contains("private-data"), "{mobile}");
        } else {
            assert!(question.contains("报告用哪种格式") && question.contains("PDF") && question.contains("Markdown"), "{question}");
            for (id, who, chat, text) in [
                ("other-progress", "bob", "single", "进度"),
                ("other-choice", "bob", "single", "1"),
                ("group-progress", "alice", "group", "进度"),
                ("group-choice", "alice", "group", "1"),
            ] {
                let reply = wecom_reply(&mut wecom_ws, id, who, chat, text).await;
                assert!(!reply.contains("报告用哪种格式") && !reply.contains("Markdown"), "{reply}");
            }
            let invalid = wecom_reply(&mut wecom_ws, "invalid-answer", "alice", "single", "3").await;
            assert!(invalid.contains("编号") || invalid.contains("选项"), "{invalid}");
            let progress = wecom_reply(&mut wecom_ws, "recover", "alice", "single", "进度").await;
            assert!(progress.contains("报告用哪种格式") && progress.contains("Markdown"), "{progress}");
            let accepted = wecom_reply(&mut wecom_ws, "answer", "alice", "single", "2").await;
            assert!(accepted.contains("已提交"), "{accepted}");
            wecom_ws.send(wecom_text("answer", "alice", "single", "2")).await.unwrap();
            let late = wecom_reply(&mut wecom_ws, "late", "alice", "single", "2").await;
            assert!(late.contains("已结束") || late.contains("已处理"), "{late}");
        }
        resume.send(()).unwrap();
    }

    let content = receive_alice_push(&mut wecom_ws).await;
    assert!(content.contains("单测已补全") && content.contains("t-101"));
    if scenario == QuestionScenario::Phone {
        for (id, text) in [("read", "结果"), ("resume", "继续：追加内容")] {
            let reply = wecom_reply(&mut wecom_ws, id, "bob", "single", text).await;
            assert!(reply.contains("还没有你的 DSH 任务"), "{reply}");
        }
    }
    for (id, chat, text, expected) in [
        ("d2", "group", "进度", "还没有你的 DSH 任务"),
        ("d3", "single", "进度", "已完成"),
        ("result", "single", "结果", "单测已补全"),
        ("d4", "single", "继续：列出测试结果", "回复「确认」"),
        ("d5", "single", "确认", "已续接"),
    ] {
        let body = wecom_reply(&mut wecom_ws, id, "alice", chat, text).await;
        assert!(body.contains(expected), "{body}");
    }
    let result = receive_alice_push(&mut wecom_ws).await;
    assert!(result.contains("第二轮结果：全部通过") && !result.contains("单测已补全"), "{result}");
    assert_eq!(st.state.read().await.tasks.len(), 1);
    dsh_mock.await.unwrap();
    timeout(Duration::from_secs(4), async {
        loop {
            let done = st
                .state
                .read()
                .await
                .messages
                .get("chaobot")
                .is_some_and(|msgs| {
                    msgs.iter().any(|m| {
                        m.dispatch_task_id.as_deref() == Some("t-101")
                            && m.content.contains("已完成")
                            && m.content.contains("单测已补全")
                    })
                });
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let task = st.state.read().await.tasks[0].clone();
    assert_eq!(task.native_session_id.as_deref(), Some("dsh-sess-1"));
    assert_eq!(task.project_name, "demo-ws");
    wecom_handle.abort();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn dsh_reads_selected_session_without_starting_an_agent() {
    let st = fixture().await;
    let app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let addr = serve(app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut socket, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    socket
        .send(frame(json!({"type":"hello","clientId":"test"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    let state = st.clone();
    let reader = tokio::spawn(async move { server::read_transcript(&state, "test-id").await });
    let list = receive(&mut socket).await;
    assert_eq!(list["endpoint"], "session/list");
    socket
        .send(frame(json!({
            "type": "rpc-result",
            "ok": true,
            "id": list["id"],
            "value": {
                "items": [{"sessionId": "test-id", "projections": {"values": {"title": "测试会话"}}}]
            }
        })))
        .await
        .unwrap();
    let page = receive(&mut socket).await;
    assert_eq!(page["endpoint"], "session/events");
    assert_eq!(page["args"]["request"]["address"]["sessionId"], "test-id");
    socket
        .send(frame(json!({
            "type": "rpc-result",
            "ok": true,
            "id": page["id"],
            "value": {
                "hasMore": true,
                "records": [
                    {"type": "event", "event": {"type": "user/message", "seq": 4, "data": {"content": "追问"}}}
                ]
            }
        })))
        .await
        .unwrap();
    let page = receive(&mut socket).await;
    assert_eq!(page["args"]["request"]["beforeSeq"], 4);
    socket
        .send(frame(json!({
            "type": "rpc-result",
            "ok": true,
            "id": page["id"],
            "value": {
                "records": [
                    {"type": "event", "event": {"type": "user/message", "seq": 1, "data": {"source": {"kind": "user"}, "content": [{"type": "text", "text": "你好"}]}}},
                    {"type": "event", "event": {"type": "tool/result", "seq": 2, "data": {"message": {"content": "private"}}}},
                    {"type": "event", "event": {"type": "assistant/message", "seq": 3, "data": {"message": {"content": [{"type": "thinking", "thinking": "private"}, {"type": "text", "text": "已完成"}]}}}}
                ]
            }
        })))
        .await
        .unwrap();
    let reply = reader.await.unwrap().unwrap();
    assert!(reply.contains("测试会话") && reply.contains("你好") && reply.contains("已完成"));
    assert!(reply.find("已完成").unwrap() < reply.find("追问").unwrap());
    assert!(!reply.contains("private"));
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn workspace_context_query_reads_transcript_and_synthesizes_with_llm() {
    let st = fixture().await;
    let app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let addr = serve(app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut socket, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    socket
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {
                    "items": [
                        {"workspaceId": "ws-1", "path": "E:\\dsh-bot", "title": "dsh-bot"},
                        {"workspaceId": "ws-2", "path": "E:\\other", "title": "other"}
                    ]
                }
            }
        })))
        .await
        .unwrap();
    socket
        .send(frame(json!({"type": "hello", "clientId": "test"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    wait_for_workspace(&st, 2).await;

    let dsh_responder = tokio::spawn(async move {
        for n in 0..3 {
            let list = receive(&mut socket).await;
            assert_eq!(list["endpoint"], "session/list");
            socket
                .send(frame(json!({
                    "type": "rpc-result",
                    "ok": true,
                    "id": list["id"],
                    "value": {
                        "items": [
                            {
                                "sessionId": "ws-session-1",
                                "cwd": "E:/dsh-bot",
                                "updatedAt": 2000i64,
                                "projections": {"values": {"title": "统一会话架构"}}
                            },
                            {
                                "sessionId": "other-session",
                                "cwd": "E:/other",
                                "updatedAt": 9000i64,
                                "projections": {"values": {"title": "无关工作区"}}
                            }
                        ]
                    }
                })))
                .await
                .unwrap();
            if n==1 {continue;}
            let page = receive(&mut socket).await;
            assert_eq!(page["endpoint"], "session/events");
            assert_eq!(
                page["args"]["request"]["address"]["sessionId"],
                "ws-session-1"
            );
            socket
                .send(frame(json!({
                    "type": "rpc-result",
                    "ok": true,
                    "id": page["id"],
                    "value": {
                        "records": [
                            {"type": "event", "event": {"type": "user/message", "seq": 1, "data": {"source": {"kind": "user"}, "content": [{"type": "text", "text": "推进桌面端和企微合并"}]}}},
                            {"type": "event", "event": {"type": "tool/result", "seq": 2, "data": {"message": {"content": "private"}}}},
                            {"type": "event", "event": {"type": "assistant/message", "seq": 3, "data": {"message": {"content": [{"type": "text", "text": "已经完成路由方案"}]}}}}
                        ]
                    }
                })))
                .await
                .unwrap();
        }
        // Keep this connection alive through the final ownership check.
        socket
    });

    // Without API key: returns clean Markdown summary with matched workspace transcript.
    let raw_outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "/read ws-session-1".into(),
            source: "wecom",
            repo_root: None,
            worker: None,
            force_dispatch: false,
            dsh_options: None,
        },
    )
    .await;
    let focus=st.state.read().await.focus["master/wecom"].clone();
    assert_eq!(focus.workspace,"ws-1");
    assert_eq!(focus.session.as_deref(),Some("ws-session-1"));
    assert!(raw_outcome.reply.contains("dsh-bot"));
    assert!(raw_outcome.reply.contains("统一会话架构"));
    assert!(raw_outcome.reply.contains("推进桌面端和企微合并"));
    assert!(raw_outcome.reply.contains("已经完成路由方案"));
    assert!(!raw_outcome.reply.contains("private"));
    assert!(!raw_outcome.reply.contains("无关工作区"));

    // With API key: synthesizes answer via supervisor LLM grounded on fetched transcript.
    let mock_llm = Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let last=body["messages"].as_array().unwrap().last().unwrap();
            if last["role"]!="tool" {
                return native_call("dsh_read_session",json!({"workspace":"ws-1","session":"ws-session-1"}));
            }
            let sys=last["content"].as_str().unwrap();
            assert!(sys.contains("已经完成路由方案"));
            assert!(!sys.contains("private"));
            Json(json!({
                "choices": [{"message": {"content": "dsh-bot 工作区正在推进桌面端和企微合并，已完成路由方案。"}}]
            }))
        }),
    );
    let llm_addr = serve(mock_llm).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{llm_addr}");
        cfg.model.api_key = "test".into();
    }
    let synth_outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "dsh-bot 工作区的对话内容".into(),
            source: "desktop",
            repo_root: None,
            worker: None,
            force_dispatch: false,
            dsh_options: None,
        },
    )
    .await;
    assert_eq!(
        synth_outcome.reply,
        "dsh-bot 工作区正在推进桌面端和企微合并，已完成路由方案。"
    );

    dsh_responder.await.unwrap();
    assert!(st.state.read().await.tasks.is_empty());
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn http_dsh_transcript_endpoint_and_dispatch_with_native_session_id() {
    let st = fixture().await;
    let demo_repo = st.data_dir.join("repo");
    std::fs::create_dir_all(&demo_repo).unwrap();

    let api_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .route(
            "/api/dsh/sessions/{id}/transcript",
            get(server::get_dsh_session_transcript),
        )
        .route("/api/tasks", post(server::post_dispatch_task))
        .with_state(st.clone());
    let addr = serve(api_app).await;
    let client = reqwest::Client::new();

    // Disconnected transcript query returns structured ok: false error.
    let offline: Value = client
        .get(format!("http://{addr}/api/dsh/sessions/s-1/transcript"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(offline["ok"], false);
    assert_eq!(offline["sessionId"], "s-1");

    // Connect mock DSH bridge.
    let mut events = st.dsh_bridge.subscribe();
    let (mut socket, _) = connect_async(format!("ws://{addr}/bridge")).await.unwrap();
    socket
        .send(frame(json!({"type": "hello", "clientId": "test"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let repo_path=demo_repo.to_string_lossy().to_string();
    let mut task_events = st.events_tx.subscribe();
    let bridge_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        let mut prompted = false;
        let mut configured = Vec::new();
        while !prompted {
            let msg = receive(&mut socket).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "session/list" => {
                    socket
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {
                                "items": [{"sessionId":"existing-sess-42","cwd":repo_path},{
                                    "sessionId": "test-id",
                                    "cwd": "E:/dsh-bot",
                                    "projections": {"values": {"title": "测试会话"}}
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/events" => {
                    socket
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {
                                "records": [
                                    {"type": "event", "event": {"type": "assistant/message", "seq": 1, "data": {"message": {"content": [{"type": "text", "text": "正文内容"}]}}}}
                                ]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/selectModel" | "agentTeams/setEnabled" | "permissionPresets/set" => {
                    let endpoint = msg["endpoint"].as_str().unwrap();
                    let expected = match endpoint {
                        "session/selectModel" => json!({"request":{"sessionId":"existing-sess-42","provider":"deepseek","model":"v4","reasoningEffort":"high"}}),
                        "agentTeams/setEnabled" => json!({"agentId":"existing-sess-42","enabled":false}),
                        _ => json!({"request":{"sessionId":"existing-sess-42","preset":"ask"}}),
                    };
                    assert_eq!(msg["args"], expected);
                    configured.push(endpoint.to_owned());
                    socket.send(frame(json!({"type":"rpc-result","ok":true,"id":msg["id"],"value":{}}))).await.unwrap();
                }
                "session/create" => panic!("must reuse nativeSessionId instead of calling session/create"),
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    assert_eq!(configured, ["session/selectModel", "agentTeams/setEnabled", "permissionPresets/set"]);
                    assert_eq!(msg["args"]["request"]["sessionId"], "existing-sess-42");
                    socket
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"ok": true}
                        })))
                        .await
                        .unwrap();
                    socket.send(frame(json!({
                        "type":"stream-item","streamId":"$events",
                        "value":{"type":"waterfall","event":"approval/request","agentId":"existing-sess-42","eventId":"approval-1"}
                    }))).await.unwrap();
                    timeout(Duration::from_secs(3), async {
                        loop {
                            if let super::models::WsServerEvent::TaskUpdated { task } = task_events.recv().await.unwrap() {
                                if task.status == super::models::TaskStatus::WaitingApproval {
                                    assert_eq!(task.native_session_id.as_deref(), Some("existing-sess-42"));
                                    break;
                                }
                            }
                        }
                    }).await.unwrap();
                    socket.send(frame(json!({
                        "type":"stream-item","streamId":"$events",
                        "value":{"type":"cancel","eventId":"approval-1"}
                    }))).await.unwrap();
                    socket
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": follow_id,
                            "value": {
                                "type": "event",
                                "event": {
                                    "type": "assistant/message",
                                    "message": {"content": [{"type": "text", "text": "续接执行完成"}]}
                                }
                            }
                        })))
                        .await
                        .unwrap();
                    socket
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": follow_id,
                            "value": {"type": "event", "event": {"type": "turn/end"}}
                        })))
                        .await
                        .unwrap();
                    let list = receive(&mut socket).await;
                    assert_eq!(list["endpoint"], "session/list");
                    socket.send(frame(json!({
                        "type":"rpc-result", "id":list["id"], "ok":true,
                        "value":{"items":[{"sessionId":"existing-sess-42","running":false}]}
                    }))).await.unwrap();
                    prompted = true;
                }
                _ => {}
            }
        }
    });

    let online: Value = client
        .get(format!("http://{addr}/api/dsh/sessions/test-id/transcript"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(online["ok"], true);
    assert_eq!(online["sessionId"], "test-id");
    assert_eq!(online["title"], "测试会话");
    assert_eq!(online["cwd"], "E:/dsh-bot");
    assert!(online["transcript"].as_str().unwrap().contains("正文内容"));

    let created: Value = client
        .post(format!("http://{addr}/api/tasks"))
        .json(&json!({
            "prompt": "继续检查",
            "repoRoot": demo_repo.to_string_lossy(),
            "dshOptions":{"provider":"deepseek","model":"v4","reasoningEffort":"high","agentTeams":false,"permission":"ask"},
            "nativeSessionId": "existing-sess-42"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created["nativeSessionId"], "existing-sess-42");
    let task_id = created["id"].as_str().unwrap().to_string();

    bridge_mock.await.unwrap();
    timeout(Duration::from_secs(4), async {
        loop {
            let done = st
                .state
                .read()
                .await
                .messages
                .get("chaobot")
                .is_some_and(|msgs| {
                    msgs.iter().any(|m| {
                        m.dispatch_task_id.as_deref() == Some(task_id.as_str())
                            && m.content.contains("续接执行完成")
                    })
                });
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn list_workspaces_discovers_session_cwds_and_default_repo_when_follow_empty() {
    let st = fixture().await;
    st.config.write().await.tools.default_repo_root = "E:/dsh-bot".into();

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-empty-ws"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let dsh_mock = tokio::spawn(async move {
        let msg = receive(&mut dsh_ws).await;
        assert_eq!(msg["endpoint"], "session/list");
        dsh_ws
            .send(frame(json!({
                "type": "rpc-result",
                "id": msg["id"],
                "ok": true,
                "value": {
                    "items": [
                        {"sessionId": "s-1", "cwd": "E:\\wangzi", "running": false, "projections": {"values": {"title": "调研本周末体育比赛"}}},
                        {"sessionId": "s-2", "cwd": "C:\\Users\\raolong\\Downloads", "running": false, "projections": {"values": {"title": "整理下载目录"}}}
                    ]
                }
            })))
            .await
            .unwrap();
    });

    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "当前有哪些工作目录？".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    dsh_mock.await.unwrap();

    assert!(outcome.reply.contains("E:/dsh-bot"), "{}", outcome.reply);
    assert!(outcome.reply.contains("E:\\wangzi"), "{}", outcome.reply);
    assert!(
        outcome.reply.contains("C:\\Users\\raolong\\Downloads"),
        "{}",
        outcome.reply
    );
    assert!(
        !outcome.reply.contains("尚未同步到已打开的工作区目录"),
        "{}",
        outcome.reply
    );
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn wecom_resumes_existing_dsh_session_by_title_with_agent_context() {
    let st = fixture().await;
    st.config.write().await.tools.default_repo_root.clear();

    let mock_model = Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let system=body["messages"][0]["content"].as_str().unwrap();
            assert!(system.contains("调研本周末体育比赛") && system.contains("E:/wangzi"));
            native_call("dsh_dispatch_or_resume",json!({"mode":"resume","workspace":"E:/wangzi","session":"sess-sports",
                "prompt":"问一下明天的赛程","confidence":0.95}))
        }),
    );
    let model_addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{model_addr}");
        cfg.model.api_key = "test".into();
    }

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-resume"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let dsh_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        loop {
            let msg = receive(&mut dsh_ws).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "session/list" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "items": [{
                                    "sessionId": "sess-sports",
                                    "cwd": "E:/wangzi",
                                    "running": false,
                                    "projections": {"values": {"title": "调研本周末体育比赛"}}
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/create" => panic!("should resume existing session, not create a new one"),
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    assert_eq!(msg["args"]["request"]["sessionId"], "sess-sports");
                    assert_eq!(msg["args"]["request"]["content"][0]["text"], "问一下明天的赛程");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {"ok": true}
                        })))
                        .await
                        .unwrap();
                    for event in [
                        json!({"type": "assistant/message", "message": {"content": [{"type": "text", "text": "明天共有 3 场焦点赛程"}]}}),
                        json!({"type": "turn/end"}),
                    ] {
                        dsh_ws
                            .send(frame(json!({
                                "type": "stream-item",
                                "streamId": follow_id,
                                "value": {"type": "event", "event": event}
                            })))
                            .await
                            .unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": list["id"],
                            "ok": true,
                            "value": {"items": [{"sessionId": "sess-sports", "running": false}]}
                        })))
                        .await
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "给调研本周末体育比赛继续问一下明天的赛程".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(outcome.dispatched_task_id().is_none(), "{}", outcome.reply);
    assert!(outcome.reply.contains("续接「调研本周末体育比赛」"), "{}", outcome.reply);
    let outcome = confirm(&st, "wecom").await;
    assert!(outcome.dispatched_task_id().is_some(), "{}", outcome.reply);
    assert!(outcome.reply.contains("续接原会话"), "{}", outcome.reply);
    let task_id = outcome.dispatched_task_id().unwrap().to_string();

    dsh_mock.await.unwrap();
    timeout(Duration::from_secs(4), async {
        loop {
            let done = st
                .state
                .read()
                .await
                .messages
                .get("chaobot")
                .is_some_and(|msgs| {
                    msgs.iter().any(|m| {
                        m.dispatch_task_id.as_deref() == Some(task_id.as_str())
                            && m.content.contains("明天共有 3 场焦点赛程")
                    })
                });
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn conversational_dsh_options_query_and_dispatch_apply_options() {
    let st = fixture().await;
    st.config.write().await.tools.default_repo_root = "E:/wangzi".into();

    let mock_model = Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            assert!(body.get("max_tokens").is_none());
            let last=body["messages"].as_array().unwrap().last().unwrap();
            if last["role"]=="tool" {return Json(json!({"choices":[{"message":{"content":last["content"]}}]}));}
            if last["content"].as_str().unwrap().contains("有哪些模型"){return native_call("dsh_list_options",json!({}));}
            native_call("dsh_dispatch_or_resume",json!({"mode":"resume","workspace":"E:/wangzi","session":"sess-sports",
                "prompt":"调研今天天气","model":"gpt-6-luna","reasoning_effort":"high","permission":"workspace-write",
                "agent_teams":true,"confidence":0.96}))
        }),
    );
    let model_addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{model_addr}");
        cfg.model.api_key = "test".into();
    }

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-opts"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let dsh_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        let mut selected_model = false;
        let mut set_teams = false;
        let mut set_perm = false;
        loop {
            let msg = receive(&mut dsh_ws).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "models/catalog" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "groups": [{
                                    "id": "magpie",
                                    "name": "Magpie",
                                    "models": [{
                                        "id": "auto/gpt-6-luna",
                                        "name": "GPT-6 Luna",
                                        "reasoning": {"efforts": [{"id": "low"}, {"id": "high"}]}
                                    }]
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "permissionPresets/catalog" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "options": [
                                    {"name": "read-only", "value": "read-only"},
                                    {"name": "workspace-write", "value": "workspace-write"}
                                ]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/list" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "items": [{
                                    "sessionId": "sess-sports",
                                    "cwd": "E:/wangzi",
                                    "running": false,
                                    "projections": {"values": {"title": "调研本周末体育比赛"}}
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/selectModel" => {
                    assert_eq!(msg["args"]["request"]["provider"], "magpie");
                    assert_eq!(msg["args"]["request"]["model"], "auto/gpt-6-luna");
                    assert_eq!(msg["args"]["request"]["reasoningEffort"], "high");
                    selected_model = true;
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {}})))
                        .await
                        .unwrap();
                }
                "agentTeams/setEnabled" => {
                    assert_eq!(msg["args"]["agentId"], "sess-sports");
                    assert_eq!(msg["args"]["enabled"], true);
                    set_teams = true;
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {}})))
                        .await
                        .unwrap();
                }
                "permissionPresets/set" => {
                    assert_eq!(msg["args"]["request"]["preset"], "workspace-write");
                    set_perm = true;
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {}})))
                        .await
                        .unwrap();
                }
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    assert!(selected_model && set_teams && set_perm, "options must be applied before prompt");
                    assert_eq!(msg["args"]["request"]["sessionId"], "sess-sports");
                    assert_eq!(msg["args"]["request"]["content"][0]["text"], "调研今天天气");
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {"ok": true}})))
                        .await
                        .unwrap();
                    for event in [
                        json!({"type": "assistant/message", "message": {"content": [{"type": "text", "text": "今日晴，18-25度"}]}}),
                        json!({"type": "turn/end"}),
                    ] {
                        dsh_ws
                            .send(frame(json!({
                                "type": "stream-item",
                                "streamId": follow_id,
                                "value": {"type": "event", "event": event}
                            })))
                            .await
                            .unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": list["id"],
                            "ok": true,
                            "value": {"items": [{"sessionId": "sess-sports", "running": false}]}
                        })))
                        .await
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    // 1) Query available DSH models and settings
    let opts_reply = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "OK，你看一下有哪些模型可以选择，还有哪些设置我可以选择。".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(opts_reply.reply.contains("auto/gpt-6-luna"), "{}", opts_reply.reply);
    assert!(opts_reply.reply.contains("workspace-write"), "{}", opts_reply.reply);
    assert!(opts_reply.reply.contains("智能体团队"), "{}", opts_reply.reply);

    // 2) Dispatch with model, reasoning effort, permission, and agent teams
    let dispatch = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "继续 sess-sports，用 gpt-6-luna 推理强度 high 权限 workspace-write 开启智能体团队，调研今天天气".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(dispatch.dispatched_task_id().is_none(), "{}", dispatch.reply);
    assert!(dispatch.reply.contains("auto/gpt-6-luna"), "{}", dispatch.reply);
    let dispatch = confirm(&st, "wecom").await;
    assert!(dispatch.dispatched_task_id().is_some(), "{}", dispatch.reply);
    assert!(dispatch.reply.contains("auto/gpt-6-luna"), "{}", dispatch.reply);
    assert!(dispatch.reply.contains("workspace-write"), "{}", dispatch.reply);
    let task_id = dispatch.dispatched_task_id().unwrap().to_string();

    dsh_mock.await.unwrap();
    timeout(Duration::from_secs(4), async {
        loop {
            let done = st
                .state
                .read()
                .await
                .messages
                .get("chaobot")
                .is_some_and(|msgs| {
                    msgs.iter().any(|m| {
                        m.dispatch_task_id.as_deref() == Some(task_id.as_str())
                            && m.content.contains("今日晴，18-25度")
                    })
                });
            if done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn desktop_and_wecom_share_dsh_archive_and_directory_scope() {
    let st = fixture().await;
    {
        let mut cfg = st.config.write().await;
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }
    let bridge = serve(Router::new().route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone())).await;
    let (mut dsh, _) = connect_async(format!("ws://{bridge}/bridge")).await.unwrap();
    dsh.send(frame(json!({"type":"hello","clientId":"scope-test"}))).await.unwrap();
    dsh.send(frame(json!({"type":"stream-item","streamId":"$workspaces","value":{
        "type":"baseline","value":{"items":[
            {"workspaceId":"north","path":"C:/North/Downloads","sessionIds":["a"]},
            {"workspaceId":"south","path":"D:/South/Downloads","sessionIds":["b","arch"]},
            {"workspaceId":"docs","path":"D:/South/Downloads/docs","sessionIds":["c"]}
        ],"archivedSessionIds":["arch"]}
    }}))).await.unwrap();
    wait_for_workspace(&st, 3).await;
    let responder = tokio::spawn(async move {
        for _ in 0..2 {
            let req = receive(&mut dsh).await;
            assert_eq!(req["endpoint"], "session/list");
            dsh.send(frame(json!({"type":"rpc-result","id":req["id"],"ok":true,"value":{"items":[
                {"sessionId":"a","title":"北区清单","cwd":"C:/North/Downloads"},
                {"sessionId":"b","title":"南区清单","cwd":"D:/runtime/tmp"},
                {"sessionId":"arch","title":"归档内容","cwd":"D:/South/Downloads"},
                {"sessionId":"c","title":"子目录清单","cwd":"D:/South/Downloads/docs"}
            ]}}))).await.unwrap();
        }
    });
    let query = "我只看 D:/South/Downloads 目录下的会话";
    let desktop = server::handle_master_message(st.clone(), MasterMessageInput {
        content: query.into(), source:"desktop", repo_root:None, force_dispatch:false,
        dsh_options:None, worker:None,
    }).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let state = st.clone();
    let channel = tokio::spawn(async move {
        let ws = wecom::connect(&url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut socket = accept_async(listener.accept().await.unwrap().0).await.unwrap();
    let auth = receive(&mut socket).await;
    socket.send(frame(json!({"headers":auth["headers"],"errcode":0}))).await.unwrap();
    socket.send(frame(json!({"cmd":"aibot_msg_callback","headers":{"req_id":"scope"},
        "body":{"msgid":"scope","from":{"userid":"alice"},"chattype":"single",
                "msgtype":"text","text":{"content":query}}
    }))).await.unwrap();
    let opening = receive(&mut socket).await;
    socket.send(frame(json!({"headers":opening["headers"],"errcode":0}))).await.unwrap();
    let reply = receive(&mut socket).await;
    assert_eq!(reply["body"]["stream"]["finish"], true);
    for text in [desktop.reply.as_str(), reply["body"]["stream"]["content"].as_str().unwrap()] {
        assert!(text.contains("南区清单") && text.contains("D:/South/Downloads"), "{text}");
        for excluded in ["北区清单", "子目录清单", "归档内容", "runtime/tmp"] {
            assert!(!text.contains(excluded), "{text}");
        }
    }
    responder.await.unwrap();
    channel.abort();
    let _ = channel.await;
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn list_sessions_filters_by_directory_hint() {
    let st = fixture().await;
    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-filter"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let dsh_mock = tokio::spawn(async move {
        let msg = receive(&mut dsh_ws).await;
        assert_eq!(msg["endpoint"], "session/list");
        dsh_ws
            .send(frame(json!({
                "type": "rpc-result",
                "id": msg["id"],
                "ok": true,
                "value": {
                    "items": [
                        {"sessionId": "s-wangzi", "cwd": "E:\\wangzi", "running": false, "projections": {"values": {"title": "调研本周末体育比赛"}}},
                        {"sessionId": "s-dl", "cwd": "C:\\Users\\raolong\\Downloads", "running": false, "projections": {"values": {"title": "今日体育比赛查询"}}}
                    ]
                }
            })))
            .await
            .unwrap();
    });

    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "我只看WANGZI那个目录下的会话".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    dsh_mock.await.unwrap();

    assert!(outcome.reply.contains("调研本周末体育比赛"), "{}", outcome.reply);
    assert!(!outcome.reply.contains("今日体育比赛查询"), "{}", outcome.reply);
    assert!(!outcome.reply.contains("Downloads"), "{}", outcome.reply);
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn wecom_polishes_prompt_strips_action_card_and_uploads_file_natively() {
    let st = fixture().await;
    let demo_repo = std::env::temp_dir().join(format!("chaobot-repo-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&demo_repo).unwrap();
    let md_path = demo_repo.join("ai-2027-summary.md");
    let md_bytes = b"# 2027 AI Summary\n\nClean report delivered natively.";
    std::fs::write(&md_path, md_bytes).unwrap();
    let md_path_str = md_path.to_string_lossy().to_string();
    let demo_repo_str = demo_repo.to_string_lossy().to_string();

    let mock_model = Router::new().route(
        "/chat/completions",
        post(|Json(body):Json<Value>| async move {
            // ZeroClaw appends its own tool and time instructions. Locate the
            // live state by its section, independently of the prompt suffix.
            let live = body["messages"][0]["content"].as_str().unwrap()
                .split_once("当前本机实时状态：\n").unwrap().1.lines().next().unwrap();
            let data: Value = serde_json::from_str(live).unwrap();
            assert_eq!(data["focus"]["session"], "sess-ai");
            native_call("dsh_dispatch_or_resume",json!({"mode":"resume","workspace":data["focus"]["workspace"],"session":"sess-ai",
                "prompt":"把 t-106 整理成一份精简版 Markdown 文件并发送到企业微信给我","deliver_files_to_wecom":true,"confidence":0.97}))
        }),
    );
    let model_addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{model_addr}");
        cfg.model.api_key = "test".into();
        cfg.tools.default_repo_root = demo_repo_str.clone();
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-upload"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();

    let md_path_clone = md_path_str.clone();
    let repo_clone = demo_repo_str.clone();
    let dsh_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        loop {
            let msg = receive(&mut dsh_ws).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "session/list" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "items": [{
                                    "sessionId": "sess-ai",
                                    "cwd": repo_clone,
                                    "running": false,
                                    "projections": {"values": {"title": "明年 AI 发展走向调研"}}
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    let sent_prompt = msg["args"]["request"]["content"][0]["text"]
                        .as_str()
                        .unwrap();
                    assert!(!sent_prompt.contains("t-106"), "internal task ID leaked: {sent_prompt}");
                    assert!(sent_prompt.contains("本会话（明年 AI 发展走向调研）"), "{sent_prompt}");
                    assert!(sent_prompt.contains("不要调用任何企业微信"), "{sent_prompt}");
                    assert!(sent_prompt.contains("产出文件："), "{sent_prompt}");
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {"ok": true}})))
                        .await
                        .unwrap();
                    let reply_with_card = format!(
                        "精简版已整理完成。\n\n当前会话尚未安装企业微信连接器，暂时无法直接发送。\n```action-card\n{{\"action\":\"enable_official_plugin\",\"title\":\"WeCom\"}}\n```\n\n产出文件：{md_path_clone}"
                    );
                    for event in [
                        json!({"type": "assistant/message", "message": {"content": [{"type": "text", "text": reply_with_card}]}}),
                        json!({"type": "turn/end"}),
                    ] {
                        dsh_ws
                            .send(frame(json!({
                                "type": "stream-item",
                                "streamId": follow_id,
                                "value": {"type": "event", "event": event}
                            })))
                            .await
                            .unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": list["id"],
                            "ok": true,
                            "value": {"items": [{"sessionId": "sess-ai", "running": false}]}
                        })))
                        .await
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    let wecom_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wecom_url = format!("ws://{}", wecom_listener.local_addr().unwrap());
    let state = st.clone();
    let wecom_handle = tokio::spawn(async move {
        let ws = wecom::connect(&wecom_url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut wecom_ws = accept_async(wecom_listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut wecom_ws).await;
    wecom_ws
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();

    wecom_ws
        .send(frame(json!({
            "cmd": "aibot_msg_callback",
            "headers": {"req_id": "file-req"},
            "body": {
                "msgid": "file-req",
                "from": {"userid": "alice"},
                "chattype": "single",
                "msgtype": "text",
                "text": {"content": "继续 sess-ai，把 t-106 整理成一份精简版 Markdown 文件并发送到企业微信给我"}
            }
        })))
        .await
        .unwrap();

    // Opening stream + final ack stream
    let opening = receive(&mut wecom_ws).await;
    wecom_ws.send(frame(json!({"headers": opening["headers"], "errcode": 0}))).await.unwrap();
    let ack_stream = receive(&mut wecom_ws).await;
    let draft = ack_stream["body"]["stream"]["content"].as_str().unwrap();
    assert!(draft.contains("把产出文件发到当前企业微信会话") && !draft.contains("执行约定"), "{draft}");
    let ack = wecom_reply(&mut wecom_ws, "file-ok", "alice", "single", "确认").await;
    assert!(ack.contains("完成后自动回传文件"), "{ack}");

    let mut saw_markdown = false;
    let mut saw_init = false;
    let mut saw_chunk = false;
    let mut saw_finish = false;
    let mut saw_file_msg = false;

    for _ in 0..8 {
        let f = receive(&mut wecom_ws).await;
        match f["cmd"].as_str().unwrap_or("") {
            "aibot_send_msg" if f["body"]["msgtype"] == "markdown" => {
                let text = f["body"]["markdown"]["content"].as_str().unwrap();
                assert!(text.contains("精简版已整理完成"), "{text}");
                assert!(!text.contains("enable_official_plugin"), "action-card leaked: {text}");
                assert!(!text.contains("尚未安装企业微信连接器"), "nag line leaked: {text}");
                saw_markdown = true;
                wecom_ws.send(frame(json!({"headers": f["headers"], "errcode": 0}))).await.unwrap();
            }
            "aibot_upload_media_init" => {
                assert_eq!(f["body"]["type"], "file");
                assert_eq!(f["body"]["filename"], "ai-2027-summary.md");
                assert_eq!(f["body"]["total_size"], md_bytes.len());
                assert_eq!(f["body"]["total_chunks"], 1);
                saw_init = true;
                wecom_ws.send(frame(json!({
                    "headers": f["headers"],
                    "errcode": 0,
                    "body": {"upload_id": "up-123"}
                }))).await.unwrap();
            }
            "aibot_upload_media_chunk" => {
                assert_eq!(f["body"]["upload_id"], "up-123");
                assert_eq!(f["body"]["chunk_index"], 0);
                let encoded = f["body"]["base64_data"].as_str().unwrap();
                use base64::Engine as _;
                let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
                assert_eq!(decoded, md_bytes);
                saw_chunk = true;
                wecom_ws.send(frame(json!({"headers": f["headers"], "errcode": 0}))).await.unwrap();
            }
            "aibot_upload_media_finish" => {
                assert_eq!(f["body"]["upload_id"], "up-123");
                saw_finish = true;
                wecom_ws.send(frame(json!({
                    "headers": f["headers"],
                    "errcode": 0,
                    "body": {"media_id": "med-999"}
                }))).await.unwrap();
            }
            "aibot_send_msg" if f["body"]["msgtype"] == "file" => {
                assert_eq!(f["body"]["chatid"], "alice");
                assert_eq!(f["body"]["file"]["media_id"], "med-999");
                saw_file_msg = true;
                wecom_ws.send(frame(json!({"headers": f["headers"], "errcode": 0}))).await.unwrap();
            }
            other => panic!("unexpected frame: {other} => {f}"),
        }
        if saw_markdown && saw_init && saw_chunk && saw_finish && saw_file_msg {
            break;
        }
    }
    assert!(
        saw_markdown && saw_init && saw_chunk && saw_finish && saw_file_msg,
        "flags: md={saw_markdown} init={saw_init} chunk={saw_chunk} finish={saw_finish} file={saw_file_msg}"
    );
    dsh_mock.await.unwrap();
    wecom_handle.abort();
    std::fs::remove_dir_all(&demo_repo).unwrap();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn supervisor_uses_zeroclaw_memory_and_session_search_tools() {
    let st = fixture().await;
    // Seed a historical message that FTS5 session_search should retrieve.
    st.append_message(ChatMessage {
        id: "u-old-1".into(),
        session_id: "chaobot".into(),
        role: "user".into(),
        source: Some("wecom".into()),
        content: "上周我们在 E:\\wangzi 做了英超赔率泊松模型对比".into(),
        thinking: None,
        created_at: Utc::now().to_rfc3339(),
        streaming: None,
        steps: None,
        dispatch_task_id: None,
        approval_id: None,
        error_card: None,
    })
    .await;

    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_clone = Arc::clone(&step);
    let mock_model = Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let step = Arc::clone(&step_clone);
            async move {
                if body["temperature"].as_f64() == Some(0.0) {
                    return Json(json!({
                        "choices": [{"message": {"content": r#"{"intent":"chat","confidence":0.99}"#}}]
                    }));
                }
                let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    // First supervisor turn: invoke ZeroClaw native tools (memory_store + session_search)
                    assert!(
                        body["tools"].as_array().is_some_and(|t| t.len() == 10),
                        "expected 10 unified DSH/WeCom/ZeroClaw tools: {body}"
                    );
                    Json(json!({
                        "choices": [{"finish_reason":"tool_calls",
                            "message": {
                                "content": "",
                                "tool_calls": [
                                    {
                                        "id": "call_mem_1",
                                        "type": "function",
                                        "function": {
                                            "name": "memory_store",
                                            "arguments": r#"{"key":"research_dir","content":"调研任务默认放 E:\\wangzi","category":"core"}"#
                                        }
                                    },
                                    {
                                        "id": "call_search_1",
                                        "type": "function",
                                        "function": {
                                            "name": "session_search",
                                            "arguments": r#"{"query":"泊松模型","limit":3}"#
                                        }
                                    }
                                ]
                            }
                        }]
                    }))
                } else {
                    // Second supervisor turn: verify both tool results came back into context!
                    let tool_msgs: Vec<&str> = body["messages"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|m| m["role"] == "tool")
                        .filter_map(|m| m["content"].as_str())
                        .collect();
                    assert_eq!(tool_msgs.len(), 2, "missing tool results: {tool_msgs:?}");
                    assert!(tool_msgs[0].contains("已保存长期记忆"), "{tool_msgs:?}");
                    assert!(tool_msgs[1].contains("泊松模型"), "{tool_msgs:?}");
                    Json(json!({
                        "choices": [{"message": {"content": "已记住偏好，并检出上周英超泊松模型记录。"}}]
                    }))
                }
            }
        }),
    );
    let addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{addr}");
        cfg.model.api_key = "test".into();
    }

    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "记住以后调研默认用 wangzi，另外帮我找一下之前聊过的泊松模型".into(),
            source: "desktop",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(outcome.reply.contains("已记住偏好"), "{}", outcome.reply);

    use zeroclaw_api::Memory as _;
    assert!(st.memory.recall("wangzi",5,Some("master/wecom")).await.unwrap().is_empty());
    let recalled = st.memory.recall("wangzi", 5, Some("master/desktop")).await.unwrap();
    assert_eq!(recalled.len(), 1);
    assert!(recalled[0].content.contains("E:\\wangzi"));
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn supervisor_chat_tool_loop_configures_and_dispatches_dsh_on_followup() {
    let st = fixture().await;
    let demo_repo = std::env::temp_dir().join(format!("chaobot-wangzi-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&demo_repo).unwrap();
    let repo_str = demo_repo.to_string_lossy().to_string();

    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_clone = Arc::clone(&step);
    let mock_model = Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let step = Arc::clone(&step_clone);
            async move {
                if body["temperature"].as_f64() == Some(0.0) {
                    return Json(json!({
                        "choices": [{"message": {"content": r#"{"intent":"chat","confidence":0.95}"#}}]
                    }));
                }
                let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    // Round 1: look up live options so voice-garbled "HY4.1worker布" maps to exact ID.
                    Json(json!({
                        "choices": [{"finish_reason":"tool_calls",
                            "message": {
                                "content": "",
                                "tool_calls": [{
                                    "id": "call_opts",
                                    "type": "function",
                                    "function": {"name": "dsh_list_options", "arguments": "{}"}
                                }]
                            }
                        }]
                    }))
                } else if n == 1 {
                    // Round 2: configure DSH session in wangzi AND dispatch resume.
                    Json(json!({
                        "choices": [{"finish_reason":"tool_calls",
                            "message": {
                                "content": "",
                                "tool_calls": [
                                    {
                                        "id": "call_disp",
                                        "type": "function",
                                        "function": {
                                            "name": "dsh_dispatch_or_resume",
                                            "arguments": r#"{"mode":"resume","confidence":0.98,"workspace":"ws-wz","session":"sess-wangzi","prompt":"检查赛程更新","model":"workbuddy-ai/hy4.1-flash","permission":"workspace-write"}"#
                                        }
                                    }
                                ]
                            }
                        }]
                    }))
                } else {
                    Json(json!({
                        "choices": [{
                            "message": {"content": "已把 wangzi 会话切到 workbuddy-ai/hy4.1-flash（workspace-write）并续跑检查赛程更新。"}
                        }]
                    }))
                }
            }
        }),
    );
    let model_addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{model_addr}");
        cfg.model.api_key = "test".into();
        cfg.tools.default_repo_root = repo_str.clone();
    }

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {"items": [{"workspaceId": "ws-wz", "path": repo_str, "title": "wangzi"}]}
            }
        })))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({"type": "hello", "clientId": "test-followup"})))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    wait_for_workspace(&st, 1).await;

    let repo_clone = repo_str.clone();
    let dsh_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        let mut model_set = false;
        let mut perm_set = false;
        loop {
            let msg = receive(&mut dsh_ws).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "models/catalog" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "groups": [{
                                    "id": "magpie",
                                    "name": "Magpie",
                                    "models": [{
                                        "id": "workbuddy-ai/hy4.1-flash",
                                        "name": "HY 4.1 Flash",
                                        "reasoning": {"efforts": [{"id": "high"}]}
                                    }]
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "permissionPresets/catalog" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {"options": [{"name": "workspace-write", "value": "workspace-write"}]}
                        })))
                        .await
                        .unwrap();
                }
                "session/list" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": msg["id"],
                            "ok": true,
                            "value": {
                                "items": [{
                                    "sessionId": "sess-wangzi",
                                    "cwd": repo_clone,
                                    "running": false,
                                    "projections": {"values": {"title": "调研本周末体育比赛"}}
                                }]
                            }
                        })))
                        .await
                        .unwrap();
                }
                "session/selectModel" => {
                    assert_eq!(msg["args"]["request"]["model"], "workbuddy-ai/hy4.1-flash");
                    model_set = true;
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {}})))
                        .await
                        .unwrap();
                }
                "permissionPresets/set" => {
                    assert_eq!(msg["args"]["request"]["preset"], "workspace-write");
                    perm_set = true;
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {}})))
                        .await
                        .unwrap();
                }
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    assert!(model_set && perm_set, "must configure model and permission first");
                    assert_eq!(msg["args"]["request"]["sessionId"], "sess-wangzi");
                    dsh_ws
                        .send(frame(json!({"type": "rpc-result", "id": msg["id"], "ok": true, "value": {"ok": true}})))
                        .await
                        .unwrap();
                    for event in [
                        json!({"type": "assistant/message", "message": {"content": [{"type": "text", "text": "赛程已核对完毕"}]}}),
                        json!({"type": "turn/end"}),
                    ] {
                        dsh_ws
                            .send(frame(json!({
                                "type": "stream-item",
                                "streamId": follow_id,
                                "value": {"type": "event", "event": event}
                            })))
                            .await
                            .unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": list["id"],
                            "ok": true,
                            "value": {"items": [{"sessionId": "sess-wangzi", "running": false}]}
                        })))
                        .await
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    let outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "在 WANGZI 继续 sess-wangzi，用 workbuddy-ai/hy4.1-flash 权限 workspace-write 检查赛程更新".into(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
            dsh_options: None,
            worker: None,
        },
    )
    .await;
    assert!(outcome.dispatched_task_id().is_none(), "{}", outcome.reply);
    let outcome = confirm(&st, "wecom").await;
    assert!(outcome.dispatched_task_id().is_some(), "{}", outcome.reply);
    assert!(outcome.reply.contains("workbuddy-ai/hy4.1-flash"), "{}", outcome.reply);
    dsh_mock.await.unwrap();
    let _ = std::fs::remove_dir_all(&demo_repo);
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn wecom_timed_question_cancel_race_and_multi_question_batch() {
    let st = fixture().await;
    let demo_repo = st.data_dir.join("timed-ws");
    std::fs::create_dir_all(&demo_repo).unwrap();
    let demo_repo_str = demo_repo.to_string_lossy().replace('\\', "/");

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {
                    "items": [{"workspaceId": "ws-timed", "path": demo_repo_str, "title": "timed-ws"}]
                }
            }
        })))
        .await
        .unwrap();
    dsh_ws
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$events",
            "value": {"type": "ready", "clientId": "timed-client", "host": {"home": "D:/test"}}
        })))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    wait_for_workspace(&st, 1).await;
    st.config.write().await.tools.default_repo_root = demo_repo_str.clone();

    let (cancel_q1_tx, cancel_q1_rx) = tokio::sync::oneshot::channel::<()>();
    let (send_q2_tx, send_q2_rx) = tokio::sync::oneshot::channel::<()>();
    let (send_q3_tx, send_q3_rx) = tokio::sync::oneshot::channel::<()>();

    let dsh_mock = tokio::spawn(async move {
        let mut follow_id = String::new();
        loop {
            let msg = receive(&mut dsh_ws).await;
            let ep = msg["endpoint"].as_str().unwrap_or("");
            assert!(
                !ep.contains("attachWait") && !ep.contains("holdTimeout") && !ep.contains("watchTimeout"),
                "must never auto-extend timed question: {ep}"
            );
            match ep {
                "session/create" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"sessionId": "dsh-timed-1"}
                        })))
                        .await
                        .unwrap();
                }
                "session/follow" => {
                    follow_id = msg["streamId"].as_str().unwrap().to_string();
                }
                "session/prompt" => {
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"ok": true}
                        })))
                        .await
                        .unwrap();
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {
                                "type": "waterfall",
                                "event": "user-questions/request",
                                "agentId": "dsh-timed-1",
                                "eventId": "q-timed-1",
                                "request": {
                                    "wait": {"callId": "call-1", "timed": true},
                                    "questions": [{
                                        "id": "env",
                                        "question": "部署到哪个环境？",
                                        "options": [{"label": "预发"}, {"label": "生产"}]
                                    }]
                                }
                            }
                        })))
                        .await
                        .unwrap();

                    cancel_q1_rx.await.unwrap();
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {"type": "cancel", "eventId": "q-timed-1"}
                        })))
                        .await
                        .unwrap();

                    send_q2_rx.await.unwrap();
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {
                                "type": "waterfall",
                                "event": "user-questions/request",
                                "agentId": "dsh-timed-1",
                                "eventId": "q-batch-2",
                                "request": {
                                    "questions": [
                                        {
                                            "id": "parts",
                                            "question": "包含哪些章节？",
                                            "multiSelect": true,
                                            "options": [{"label": "结论"}, {"label": "风险"}, {"label": "附录"}]
                                        },
                                        {
                                            "id": "note",
                                            "question": "补充一句备注"
                                        }
                                    ]
                                }
                            }
                        })))
                        .await
                        .unwrap();

                    let batch_answer = receive(&mut dsh_ws).await;
                    assert_eq!(batch_answer["endpoint"], "$events/result");
                    assert_eq!(
                        batch_answer["args"],
                        json!({
                            "clientId": "timed-client",
                            "eventId": "q-batch-2",
                            "outcome": {
                                "kind": "result",
                                "value": {
                                    "answers": [
                                        {"id": "parts", "selected": ["结论", "风险"]},
                                        {"id": "note", "selected": [], "custom": "发布前再跑一次"}
                                    ]
                                }
                            }
                        })
                    );
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": batch_answer["id"],
                            "value": null
                        })))
                        .await
                        .unwrap();

                    send_q3_rx.await.unwrap();
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {
                                "type": "waterfall",
                                "event": "user-questions/request",
                                "agentId": "dsh-timed-1",
                                "eventId": "q-race-3",
                                "request": {
                                    "timeout": {"id": "to-3"},
                                    "questions": [{
                                        "id": "branch",
                                        "question": "保留临时分支吗？",
                                        "options": [{"label": "保留"}, {"label": "删除"}]
                                    }]
                                }
                            }
                        })))
                        .await
                        .unwrap();

                    let race_answer = receive(&mut dsh_ws).await;
                    assert_eq!(race_answer["endpoint"], "$events/result");
                    assert_eq!(race_answer["args"]["eventId"], "q-race-3");
                    dsh_ws
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {"type": "cancel", "eventId": "q-race-3"}
                        })))
                        .await
                        .unwrap();
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": race_answer["id"],
                            "value": null
                        })))
                        .await
                        .unwrap();

                    for event in [
                        json!({"type": "assistant/message", "message": {"content": [{"type": "text", "text": "限时与多题流程全部完成"}]}}),
                        json!({"type": "turn/end"}),
                    ] {
                        dsh_ws
                            .send(frame(json!({
                                "type": "stream-item",
                                "streamId": follow_id,
                                "value": {"type": "event", "event": event}
                            })))
                            .await
                            .unwrap();
                    }
                    let list = receive(&mut dsh_ws).await;
                    assert_eq!(list["endpoint"], "session/list");
                    dsh_ws
                        .send(frame(json!({
                            "type": "rpc-result",
                            "id": list["id"],
                            "ok": true,
                            "value": {"items": [{"sessionId": "dsh-timed-1", "running": false}]}
                        })))
                        .await
                        .unwrap();
                    break;
                }
                _ => {}
            }
        }
    });

    {
        let mut cfg = st.config.write().await;
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }
    let wecom_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wecom_url = format!("ws://{}", wecom_listener.local_addr().unwrap());
    let state = st.clone();
    let wecom_handle = tokio::spawn(async move {
        let ws = wecom::connect(&wecom_url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut wecom_ws = accept_async(wecom_listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut wecom_ws).await;
    wecom_ws
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();

    wecom_reply(&mut wecom_ws, "t-draft", "alice", "single", "派单：在 timed-ws 核对发布方案").await;
    let ack = wecom_reply(&mut wecom_ws, "t-dispatch", "alice", "single", "确认").await;
    assert!(ack.contains("t-101"), "{ack}");

    let q1_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(q1_push.contains("部署到哪个环境") && q1_push.contains("有时限"), "{q1_push}");

    cancel_q1_tx.send(()).unwrap();
    timeout(Duration::from_secs(4), async {
        loop {
            if st.state.read().await.tasks.first().map(|t| t.status) == Some(super::models::TaskStatus::Running) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    for (id, text) in [("late-bare", "2"), ("late-tagged", "Q1 2")] {
        let reply = wecom_reply(&mut wecom_ws, id, "alice", "single", text).await;
        assert!(reply.contains("已结束"), "{reply}");
    }
    assert_eq!(st.state.read().await.tasks.len(), 1);

    send_q2_tx.send(()).unwrap();
    let q2_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(q2_push.contains("Q2") && q2_push.contains("第 1/2 题"), "{q2_push}");

    let need_code = wecom_reply(&mut wecom_ws, "bare-q2", "alice", "single", "1,2").await;
    assert!(need_code.contains("Q2"), "{need_code}");
    let step2 = wecom_reply(&mut wecom_ws, "q2-1", "alice", "single", "Q2 1,2").await;
    assert!(step2.contains("第 2/2 题") && step2.contains("补充一句备注"), "{step2}");
    let submitted = wecom_reply(&mut wecom_ws, "q2-2", "alice", "single", "Q2 发布前再跑一次").await;
    assert!(submitted.contains("已提交"), "{submitted}");

    send_q3_tx.send(()).unwrap();
    let q3_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(q3_push.contains("Q3") && q3_push.contains("有时限"), "{q3_push}");

    let raced = wecom_reply(&mut wecom_ws, "q3-race", "alice", "single", "Q3 1").await;
    assert!(raced.contains("已结束") && !raced.contains("已提交"), "{raced}");

    let final_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(final_push.contains("限时与多题流程全部完成"), "{final_push}");
    assert_eq!(st.state.read().await.tasks.len(), 1);
    dsh_mock.await.unwrap();
    wecom_handle.abort();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}

#[tokio::test]
async fn wecom_dsh_reconnect_invalidates_pending_question_without_redispatch() {
    let st = fixture().await;
    let demo_repo = st.data_dir.join("reconnect-ws");
    std::fs::create_dir_all(&demo_repo).unwrap();
    let demo_repo_str = demo_repo.to_string_lossy().replace('\\', "/");

    let bridge_app = Router::new()
        .route("/bridge", get(server::ws_dsh_bridge))
        .with_state(st.clone());
    let bridge_addr = serve(bridge_app).await;
    let mut events = st.dsh_bridge.subscribe();
    let (mut dsh_ws1, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws1
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {
                    "items": [{"workspaceId": "ws-rc", "path": demo_repo_str, "title": "reconnect-ws"}]
                }
            }
        })))
        .await
        .unwrap();
    dsh_ws1
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$events",
            "value": {"type": "ready", "clientId": "bridge-gen-1", "host": {"home": "D:/test"}}
        })))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), events.recv())
        .await
        .unwrap()
        .unwrap();
    wait_for_workspace(&st, 1).await;
    st.config.write().await.tools.default_repo_root = demo_repo_str.clone();

    let (drop_tx, drop_rx) = tokio::sync::oneshot::channel::<()>();
    let dsh_mock1 = tokio::spawn(async move {
        loop {
            let msg = receive(&mut dsh_ws1).await;
            match msg["endpoint"].as_str().unwrap_or("") {
                "session/create" => {
                    dsh_ws1
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"sessionId": "dsh-rc-1"}
                        })))
                        .await
                        .unwrap();
                }
                "session/prompt" => {
                    dsh_ws1
                        .send(frame(json!({
                            "type": "rpc-result",
                            "ok": true,
                            "id": msg["id"],
                            "value": {"ok": true}
                        })))
                        .await
                        .unwrap();
                    dsh_ws1
                        .send(frame(json!({
                            "type": "stream-item",
                            "streamId": "$events",
                            "value": {
                                "type": "waterfall",
                                "event": "user-questions/request",
                                "agentId": "dsh-rc-1",
                                "eventId": "q-rc-1",
                                "request": {
                                    "questions": [{
                                        "id": "choice",
                                        "question": "选择哪套方案？",
                                        "options": [{"label": "A"}, {"label": "B"}]
                                    }]
                                }
                            }
                        })))
                        .await
                        .unwrap();
                    drop_rx.await.unwrap();
                    let _ = dsh_ws1.close(None).await;
                    break;
                }
                _ => {}
            }
        }
    });

    {
        let mut cfg = st.config.write().await;
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }
    let wecom_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wecom_url = format!("ws://{}", wecom_listener.local_addr().unwrap());
    let state = st.clone();
    let wecom_handle = tokio::spawn(async move {
        let ws = wecom::connect(&wecom_url, "testbot", "fake").await.unwrap();
        let cfg = state.config.read().await.wecom.clone();
        wecom::listen(state, ws, &cfg, &mut Default::default()).await
    });
    let mut wecom_ws = accept_async(wecom_listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let auth = receive(&mut wecom_ws).await;
    wecom_ws
        .send(frame(json!({"headers": auth["headers"], "errcode": 0})))
        .await
        .unwrap();

    wecom_reply(&mut wecom_ws, "rc-draft", "alice", "single", "派单：在 reconnect-ws 验证断线重连").await;
    let ack = wecom_reply(&mut wecom_ws, "rc-dispatch", "alice", "single", "确认").await;
    assert!(ack.contains("t-101"), "{ack}");
    let q_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(q_push.contains("选择哪套方案"), "{q_push}");

    drop_tx.send(()).unwrap();
    dsh_mock1.await.unwrap();
    let fail_push = timeout(Duration::from_secs(4), receive_alice_push(&mut wecom_ws))
        .await
        .unwrap();
    assert!(fail_push.contains("执行失败") && fail_push.contains("桥接断开"), "{fail_push}");

    let (mut dsh_ws2, _) = connect_async(format!("ws://{bridge_addr}/bridge"))
        .await
        .unwrap();
    dsh_ws2
        .send(frame(json!({
            "type": "stream-item",
            "streamId": "$events",
            "value": {"type": "ready", "clientId": "bridge-gen-2", "host": {"home": "D:/test"}}
        })))
        .await
        .unwrap();
    timeout(Duration::from_secs(4), async {
        while st.dsh_bridge.connection_info().await.map(|(c, _)| c).as_deref() != Some("bridge-gen-2") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    for (id, text) in [("stale-bare", "1"), ("stale-tagged", "Q1 1")] {
        let reply = wecom_reply(&mut wecom_ws, id, "alice", "single", text).await;
        assert!(reply.contains("已结束"), "{reply}");
    }
    assert_eq!(st.state.read().await.tasks.len(), 1);
    assert_eq!(st.state.read().await.tasks[0].status, super::models::TaskStatus::Failed);
    let unexpected = timeout(Duration::from_millis(250), dsh_ws2.next()).await;
    assert!(unexpected.is_err(), "reconnected bridge must receive no stale RPCs");

    wecom_handle.abort();
    let _ = std::fs::remove_dir_all(&st.data_dir);
}
