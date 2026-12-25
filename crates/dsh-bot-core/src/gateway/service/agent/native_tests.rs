use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn notes_are_bounded_and_scoped_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open =
        || GatewayService::from_dirs(dir.path().join("app"), dir.path().join("dsh")).unwrap();
    let g = open();
    for i in 0..16 {
        g.desktop_input(
            ASSISTANT,
            &format!("/记住 偏好{i}{}", "鲸".repeat(250)),
            None,
        )
        .await
        .unwrap();
    }
    drop(g);
    let g = open();
    let list = g.agent.memory_list(MAIN_CHAT, "desktop", "").unwrap();
    assert_eq!(list.len(), 16);
    assert_eq!(list.last().unwrap()["essential"], false);
    let essential: Vec<_> = list
        .iter()
        .filter(|n| n["essential"] == true)
        .map(|n| &n["body"])
        .collect();
    assert!(serde_json::to_vec(&essential).unwrap().len() <= 8192);
    assert!(g
        .agent
        .memory_list(MAIN_CHAT, "other", "")
        .unwrap()
        .is_empty());
    assert!(g
        .agent
        .memory_list("other", "desktop", "")
        .unwrap()
        .is_empty());
    g.desktop_input(ASSISTANT, "/记忆 偏好0", None)
        .await
        .unwrap();
    assert!(g.audit.list_recent(1, Some("timeline-control"))[0]
        .summary
        .contains("偏好0"));
    let mut binding = g.desktop_binding(ASSISTANT).unwrap();
    binding.workspace_path = Some("project-a".into());
    g.bots.lock().unwrap().upsert_binding(binding).unwrap();
    g.desktop_input(ASSISTANT, "/项目记住 甲项目约定", None)
        .await
        .unwrap();
    assert_eq!(
        g.agent
            .memory_list(MAIN_CHAT, "desktop", "project-a")
            .unwrap()
            .len(),
        17
    );
    assert_eq!(
        g.agent
            .memory_list(MAIN_CHAT, "desktop", "project-b")
            .unwrap()
            .len(),
        16
    );
}
#[tokio::test]
async fn native_root_stays_separate_and_resumes_across_prompts() {
    let tmp = tempfile::tempdir().unwrap();
    let g = GatewayService::from_dirs(tmp.path().join("app"), tmp.path().join("dsh")).unwrap();
    g.agent.set("chat_mode",&json!("native")).unwrap();
    {
        let mut cfg = g.config.write().await;
        cfg.dsh.mode = DshConnectionMode::DesktopBridge;
        cfg.dsh.auto_register_mcp = false;
        cfg.mcp.port = 0;
        cfg.mcp.enabled = true;
    }
    g.spawn_dsh_event_loop();
    let port = crate::mcp::start_mcp_server(g.clone()).await.unwrap();
    let token = g.mcp_status().await.token;
    let (ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/bridge?token={token}"))
            .await
            .unwrap();
    let (mut tx, mut rx) = ws.split();
    tx.send(Message::Text(
        json!({"type":"hello","clientId":"native","hostHome":"test"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let (send, mut prompts) = tokio::sync::mpsc::unbounded_channel();
    let bridge = tokio::spawn(async move {
        let mut stream = String::new();
        let mut count = 0;
        while let Some(Ok(Message::Text(text))) = rx.next().await {
            let r: Value = serde_json::from_str(&text).unwrap();
            if r["type"] == "stream-open" && r["endpoint"] == "session/follow" {
                stream = r["streamId"].as_str().unwrap().into();
            }
            if r["type"] != "rpc" {
                continue;
            }
            let request = &r["args"]["request"];
            let result = match r["endpoint"].as_str().unwrap() {
                "session/create" => {
                    count += 1;
                    json!({"agentPreset":request["agentPreset"],"sessionId":format!("root-{count}")})
                }
                "session/list" => json!({"items":[{"id":"root-1","cwd":"E:/demo"}]}),
                "session/prompt" => {
                    send.send(request.clone()).unwrap();
                    json!({})
                }
                _ => json!({}),
            };
            tx.send(Message::Text(
                json!({"type":"rpc-result","id":r["id"],"ok":true,"value":result})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
            if r["endpoint"] == "session/prompt" {
                for event in [
                    json!({"type":"assistant/message","text":"已经收到"}),
                    json!({"type":"turn/end","reason":"completed"}),
                ] {
                    tx.send(Message::Text(json!({"type":"stream-item","streamId":stream,"value":{"type":"event","event":event}}).to_string().into())).await.unwrap();
                }
            }
        }
    });
    tokio::time::timeout(Duration::from_secs(8), async {
        while !g.dsh.is_connected() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        g.desktop_input(ASSISTANT, "/记住 喜欢短句", None)
            .await
            .unwrap();
        for (n, expected) in ["root-1", "root-1", "root-2"].into_iter().enumerate() {
            if n == 2 {
                g.desktop_input(ASSISTANT, "/忘记 1", None).await.unwrap();
            }
            g.desktop_input(ASSISTANT, "请解释春天为什么会下雨", None)
                .await
                .unwrap();
            let req = prompts.recv().await.unwrap();
            assert_eq!(req["sessionId"], expected);
            assert_eq!(
                req["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("喜欢短句"),
                n != 2
            );
            while g.agent.main_busy(MAIN_CHAT, "desktop") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let data = g.agent_tasks().unwrap();
            assert_eq!(
                data["messages"].as_array().unwrap().last().unwrap()["text"],
                "已经收到"
            );
            assert!(!g.session_available(MAIN_CHAT, expected));
            assert!(g.desktop_binding(ASSISTANT).unwrap().session_id.is_none());
        }
        g.desktop_input(ASSISTANT, "/回忆 春天", None)
            .await
            .unwrap();
        assert!(g.audit.list_recent(1, Some("timeline-control"))[0]
            .summary
            .contains("为什么会下雨"));
        assert!(prompts.try_recv().is_err());
    })
    .await
    .unwrap();
    bridge.abort();
}
