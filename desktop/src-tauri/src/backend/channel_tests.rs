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

async fn fixture() -> Arc<BackendState> {
    let dir = std::env::temp_dir().join(format!("chaobot-test-{}", Uuid::new_v4()));
    let st = BackendState::init_at(dir).await;
    st.config.write().await.tools.dsh_bridge_token.clear();
    st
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
            if body["max_tokens"] == 256 {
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
        ("a", "alice", "single", 4),
        ("a", "alice", "single", 0),
        ("b", "alice", "single", 6),
        ("c", "alice", "group", 8),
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
    std::fs::remove_dir_all(&st.data_dir).unwrap();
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
        assert!(result.dispatched_task_id.is_none());
        assert!(st.state.read().await.tasks.is_empty());
    }
}

#[tokio::test]
async fn wecom_dispatches_dsh_task_and_reports_completion_to_master() {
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

    let dsh_mock = tokio::spawn(async move {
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

    for (id, text, expected) in [
        ("choose", "派单：补单测", "demo-ws"),
        ("invalid", "0", "编号不在列表里"),
    ] {
        wecom_ws.send(frame(json!({
            "cmd":"aibot_msg_callback", "headers":{"req_id":id},
            "body":{"msgid":id,"from":{"userid":"alice"},"chattype":"single",
                    "msgtype":"text","text":{"content":text}}
        }))).await.unwrap();
        let opening = receive(&mut wecom_ws).await;
        wecom_ws.send(frame(json!({"headers":opening["headers"],"errcode":0}))).await.unwrap();
        let response = receive(&mut wecom_ws).await;
        let body = response["body"]["stream"]["content"].as_str().unwrap();
        assert!(body.contains(expected), "{body}");
        assert!(st.state.read().await.tasks.is_empty());
    }

    wecom_ws
        .send(frame(json!({
            "cmd": "aibot_msg_callback",
            "headers": {"req_id": "d1"},
            "body": {
                "msgid": "d1",
                "from": {"userid": "alice"},
                "chattype": "single",
                "msgtype": "text",
                "text": {"content": "1"}
            }
        })))
        .await
        .unwrap();
    let opening = receive(&mut wecom_ws).await;
    assert_eq!(opening["body"]["stream"]["finish"], false);
    wecom_ws
        .send(frame(json!({"headers": opening["headers"], "errcode": 0})))
        .await
        .unwrap();
    let ack = receive(&mut wecom_ws).await;
    assert_eq!(ack["body"]["stream"]["finish"], true);
    let ack_text = ack["body"]["stream"]["content"].as_str().unwrap();
    assert!(ack_text.contains("demo-ws") && ack_text.contains("t-101"));

    let pushed = receive(&mut wecom_ws).await;
    assert_eq!(pushed["cmd"], "aibot_send_msg");
    assert_eq!(pushed["body"]["chatid"], "alice");
    assert_eq!(pushed["body"]["chat_type"], 1);
    let content = pushed["body"]["markdown"]["content"].as_str().unwrap();
    assert!(content.contains("单测已补全") && content.contains("t-101"));
    wecom_ws
        .send(frame(json!({"headers": pushed["headers"], "errcode": 0})))
        .await
        .unwrap();
    for (id, chat, text, expected) in [
        ("d2", "group", "进度", "还没有你的 DSH 任务"),
        ("d3", "single", "进度", "已完成"),
        ("result", "single", "结果", "单测已补全"),
        ("d4", "single", "继续：列出测试结果", "已续接"),
    ] {
        wecom_ws.send(frame(json!({
            "cmd":"aibot_msg_callback","headers":{"req_id":id},
            "body":{"msgid":id,"from":{"userid":"alice"},"chattype":chat,"chatid":"group-1",
                    "msgtype":"text","text":{"content":text}}
        }))).await.unwrap();
        let opening = receive(&mut wecom_ws).await;
        wecom_ws.send(frame(json!({"headers":opening["headers"],"errcode":0}))).await.unwrap();
        let response = receive(&mut wecom_ws).await;
        let body = response["body"]["stream"]["content"].as_str().unwrap();
        assert!(body.contains(expected), "{body}");
    }
    let final_turn = receive(&mut wecom_ws).await;
    assert_eq!(final_turn["body"]["chatid"], "alice");
    let result = final_turn["body"]["markdown"]["content"].as_str().unwrap();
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
    std::fs::remove_dir_all(&st.data_dir).unwrap();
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
    std::fs::remove_dir_all(&st.data_dir).unwrap();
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
        for _ in 0..2 {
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
    });

    // Without API key: returns clean Markdown summary with matched workspace transcript.
    let raw_outcome = server::handle_master_message(
        st.clone(),
        MasterMessageInput {
            content: "看看 dsh-bot 工作区最近聊了什么".into(),
            source: "wecom",
            repo_root: None,
            worker: None,
            force_dispatch: false,
            dsh_options: None,
        },
    )
    .await;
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
            let sys = body["messages"][0]["content"].as_str().unwrap_or("");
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
    std::fs::remove_dir_all(&st.data_dir).unwrap();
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
                                "items": [{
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
    std::fs::remove_dir_all(&st.data_dir).unwrap();
}
