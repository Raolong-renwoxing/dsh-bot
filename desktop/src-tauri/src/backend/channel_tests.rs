//! Loopback integration tests. No production credentials, user data or network services.
use super::{server, state::BackendState, wecom};
use axum::{
    routing::{get, post},
    Json, Router,
};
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

#[tokio::test]
async fn wecom_subscribes_deduplicates_and_replies_in_separate_threads() {
    let st = fixture().await;
    let mock_model=Router::new().route("/chat/completions",post(|Json(body):Json<Value>|async move {
        let count=body["messages"].as_array().unwrap().len();
        Json(json!({"choices":[{"message":{"content":format!("<think>internal</think>第{count}条")}}]}))
    }));
    let addr = serve(mock_model).await;
    {
        let mut cfg = st.config.write().await;
        cfg.model.base_url = format!("http://{addr}");
        cfg.model.api_key = "test".into();
        cfg.wecom.bot_id = "testbot".into();
        cfg.wecom.allowed_user_id = "alice".into();
    }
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
            .send(frame(
                json!({"cmd":"aibot_msg_callback","headers":{"req_id":id},
            "body":{"msgid":id,"from":{"userid":who},"chattype":chat,"chatid":"group1",
            "msgtype":"text","text":{"content":format!("hello {id}")}}}),
            ))
            .await
            .unwrap();
        if count == 0 {
            continue;
        }
        let opening = receive(&mut socket).await;
        assert_eq!(opening["cmd"], "aibot_respond_msg");
        assert_eq!(opening["headers"]["req_id"], id);
        assert_eq!(opening["body"]["stream"]["finish"], false);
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
    assert_eq!(st.state.read().await.messages.len(), 2);
    handle.abort();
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
        .send(frame(
            json!({"type":"rpc-result","ok":true,"id":list["id"],"value":{"items":[
                {"sessionId":"test-id","projections":{"values":{"title":"测试会话"}}}
            ]}}),
        ))
        .await
        .unwrap();
    let page = receive(&mut socket).await;
    assert_eq!(page["endpoint"], "session/events");
    assert_eq!(page["args"]["request"]["address"]["sessionId"], "test-id");
    socket.send(frame(json!({"type":"rpc-result","ok":true,"id":page["id"],"value":{"records":[
        {"type":"event","event":{"type":"user/message","seq":1,"data":{"source":{"kind":"user"},"content":[{"type":"text","text":"你好"}]}}},
        {"type":"event","event":{"type":"tool/result","seq":2,"data":{"message":{"content":"private"}}}},
        {"type":"event","event":{"type":"assistant/message","seq":3,"data":{"message":{"content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"已完成"}]}}}}
    ]}}))).await.unwrap();
    let reply = reader.await.unwrap().unwrap();
    assert!(reply.contains("测试会话") && reply.contains("你好") && reply.contains("已完成"));
    assert!(!reply.contains("private"));
    std::fs::remove_dir_all(&st.data_dir).unwrap();
}
