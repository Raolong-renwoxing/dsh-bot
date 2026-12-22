use dsh_bot_core::config::DshConnectionMode;
use dsh_bot_core::gateway::GatewayService;
use dsh_bot_core::mcp::start_mcp_server;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tempfile::tempdir;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn bridge_ws_auth_workspace_baseline_and_rpc_roundtrip() {
    let dir = tempdir().unwrap();
    let gw = GatewayService::new(Some(dir.path().to_path_buf())).unwrap();
    {
        let mut cfg = gw.config.write().await;
        cfg.dsh.mode = DshConnectionMode::DesktopBridge;
        cfg.dsh.auto_register_mcp = false;
        cfg.mcp.enabled = true;
        cfg.mcp.port = 0;
    }

    let port = start_mcp_server(gw.clone()).await.unwrap();
    let token = gw.mcp_status().await.token;

    // 1. Missing token must be rejected with HTTP 401
    let unauth_url = format!("ws://127.0.0.1:{port}/bridge");
    let unauth_err = tokio_tungstenite::connect_async(&unauth_url).await;
    match unauth_err {
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            assert_eq!(resp.status().as_u16(), 401);
        }
        other => panic!("expected HTTP 401 on unauthenticated /bridge, got {other:?}"),
    }

    // 2. Connect with ?token=<token>
    let auth_url = format!("ws://127.0.0.1:{port}/bridge?token={token}");
    let (ws, _) = tokio_tungstenite::connect_async(&auth_url).await.unwrap();
    let (mut tx, mut rx) = ws.split();

    // Send hello + $workspaces baseline
    tx.send(Message::Text(
        json!({
            "type": "hello",
            "clientId": "bridge-test-1",
            "hostHome": "C:\\Users\\demo"
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    tx.send(Message::Text(
        json!({
            "type": "stream-item",
            "streamId": "$workspaces",
            "value": {
                "type": "baseline",
                "value": {
                    "items": [
                        {
                            "workspaceId": "ws-1",
                            "path": "E:\\dsh-bot",
                            "title": "dsh-bot",
                            "sessionIds": []
                        }
                    ],
                    "archivedSessionIds": [],
                    "pinnedSessionIds": []
                }
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    // Wait briefly for bridge attach + baseline processing
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(gw.dsh.is_connected());
    let ws_list = gw.dsh.workspaces_snapshot().await;
    assert_eq!(ws_list.len(), 1);
    assert_eq!(ws_list[0].id, "ws-1");
    assert_eq!(ws_list[0].name, "dsh-bot");

    // 3. Mock bridge RPC responder in background
    let responder = tokio::spawn(async move {
        let mut saw_session_create = false;
        let mut saw_models_catalog = false;
        while let Some(Ok(Message::Text(text))) = rx.next().await {
            let req: Value = serde_json::from_str(&text).unwrap();
            if req["type"].as_str() != Some("rpc") {
                continue;
            }
            let id = req["id"].as_str().unwrap().to_string();
            let endpoint = req["endpoint"].as_str().unwrap();
            let reply_val = match endpoint {
                "session/create" => {
                    assert_eq!(req["args"]["request"]["workspaceId"], "ws-1");
                    assert!(req["args"]["request"].get("cwd").is_none());
                    saw_session_create = true;
                    json!({ "sessionId": "session-from-bridge" })
                }
                "models/catalog" => {
                    saw_models_catalog = true;
                    json!({
                        "default": { "provider": "magpie", "model": "trae-cn/glm-5.3-flash" },
                        "routableProviders": ["magpie"],
                        "groups": [],
                        "failures": []
                    })
                }
                _ => json!({}),
            };
            tx.send(Message::Text(
                json!({
                    "type": "rpc-result",
                    "id": id,
                    "ok": true,
                    "value": reply_val
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
            if saw_session_create && saw_models_catalog {
                break;
            }
        }
        assert!(saw_session_create);
        assert!(saw_models_catalog);
    });

    let sid = gw.dsh.session_create(Some("ws-1"), None).await.unwrap();
    assert_eq!(sid, "session-from-bridge");

    let models = gw.dsh.models_catalog().await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].provider, "magpie");
    assert_eq!(models[0].model, "trae-cn/glm-5.3-flash");

    responder.await.unwrap();
    gw.stop().await;
}

#[tokio::test]
async fn only_assistant_can_dispatch_confirmed_tasks_and_choose_dsh_settings() {
    let dir = tempdir().unwrap();
    let gw = GatewayService::new(Some(dir.path().into())).unwrap();
    {
        let mut cfg = gw.config.write().await;
        cfg.dsh.mode = DshConnectionMode::DesktopBridge;
        cfg.dsh.auto_register_mcp = false;
        cfg.mcp.enabled = true;
        cfg.mcp.port = 0;
        cfg.translator.enabled = false;
    }
    let port = start_mcp_server(gw.clone()).await.unwrap();
    let token = gw.mcp_status().await.token;
    let (ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/bridge?token={token}"))
            .await
            .unwrap();
    let (mut tx, mut rx) = ws.split();
    for body in [
        json!({"type":"hello","clientId":"simulator","hostHome":"demo"}),
        json!({"type":"stream-item","streamId":"$workspaces","value":{"type":"baseline","value":{
            "items":[{"workspaceId":"id-1","path":"E:/playground/mock-shop","title":"青柠商城","sessionIds":[]}],
            "archivedSessionIds":[],"pinnedSessionIds":[]
        }}}),
    ] {
        tx.send(Message::Text(body.to_string().into()))
            .await
            .unwrap();
    }
    let (calls, mut recorded) = tokio::sync::mpsc::unbounded_channel();
    let bridge = tokio::spawn(async move {
        let mut seq = 0;
        while let Some(Ok(Message::Text(text))) = rx.next().await {
            let req: Value = serde_json::from_str(&text).unwrap();
            if req["type"] != "rpc" {
                continue;
            }
            let endpoint = req["endpoint"].as_str().unwrap();
            let reply = match endpoint {
                "models/catalog" => {
                    json!({"groups":[{"id":"provider","models":(0..26).map(|i|json!({"id":format!("m{i}")})).collect::<Vec<_>>()}]})
                }
                "session/create" => {
                    seq += 1;
                    json!({"sessionId":format!("s{seq}")})
                }
                "session/list" if seq == 2 => json!({"items":[{
                    "id":"s2", "title":"模型调研", "cwd":"E:/playground/mock-shop"
                }]}),
                "session/list" => json!({"items":[]}),
                _ => json!({}),
            };
            if !matches!(
                endpoint,
                "models/catalog" | "session/list" | "schedule/catalog"
            ) {
                calls
                    .send((endpoint.to_owned(), req["args"]["request"].clone()))
                    .unwrap();
            }
            tx.send(Message::Text(
                json!({"type":"rpc-result","id":req["id"],"ok":true,"value":reply})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while gw.dsh.workspaces_snapshot().await.is_empty() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    let assistant = "__assistant__";
    let task = "修复青柠商城的登录按钮";
    gw.desktop_input(assistant, task, None).await.unwrap();
    let step = gw.get_overview().await.desktop_guides.pop().unwrap();
    assert_eq!(step.bot_id, assistant);
    assert_eq!(step.options[1].0, "新建对话");
    gw.desktop_input(assistant, "2", Some(&step.id))
        .await
        .unwrap();
    let confirm = gw.pending_route_views().pop().unwrap();
    assert!(confirm.heading.contains(task));
    assert!(recorded.try_recv().is_err());
    gw.resolve_route_confirmation(&confirm.confirm_id, true)
        .await
        .unwrap();
    assert!(gw
        .resolve_route_confirmation(&confirm.confirm_id, true)
        .await
        .is_err());
    assert_eq!(recorded.try_recv().unwrap().1["workspaceId"], "id-1");
    assert_eq!(recorded.try_recv().unwrap().0, "permissionPresets/set");
    let (action, request) = recorded.try_recv().unwrap();
    assert_eq!(action, "session/prompt");
    assert_eq!(request["sessionId"], "s1");
    assert_eq!(request["content"][0]["text"], task);
    assert!(recorded.try_recv().is_err());

    let timeline = gw.audit.list_recent(10, Some("timeline-control"));
    assert_eq!(timeline.iter().filter(|e| e.summary.contains("@DSH")).count(), 1);
    gw.desktop_input(assistant, "@DSH 继续检查登录页面", None).await.unwrap();
    let follow_up = gw.pending_route_views().pop().unwrap();
    assert!(follow_up.heading.contains("青柠商城"));
    assert!(follow_up.heading.contains("继续检查登录页面"));
    assert!(recorded.try_recv().is_err());
    gw.resolve_route_confirmation(&follow_up.confirm_id, false).await.unwrap();
    assert!(recorded.try_recv().is_err());

    assert!(gw.desktop_input("main", "选择项目", None).await.is_err());
    gw.desktop_input(assistant, "选择项目", None).await.unwrap();
    for pick in ["1", "2", "23", "3"] {
        let step = gw.get_overview().await.desktop_guides.pop().unwrap();
        assert_eq!(step.bot_id, assistant);
        if pick == "23" {
            assert_eq!(step.options[22].0, "m21");
        }
        gw.desktop_input(assistant, pick, Some(&step.id))
            .await
            .unwrap();
    }
    let confirm = gw.pending_route_views().pop().unwrap();
    gw.resolve_route_confirmation(&confirm.confirm_id, true)
        .await
        .unwrap();
    assert_eq!(recorded.try_recv().unwrap().0, "session/create");
    assert_eq!(recorded.try_recv().unwrap().0, "permissionPresets/set");
    let (action, settings) = recorded.try_recv().unwrap();
    assert_eq!(action, "session/selectModel");
    assert_eq!(settings["sessionId"], "s2");
    assert_eq!(settings["model"], "m21");
    assert_eq!(settings["reasoningEffort"], "high");
    assert!(recorded.try_recv().is_err());
    let sessions = gw.desktop_sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].bot_id, assistant);
    assert_eq!(sessions[0].session_id, "s2");

    // A translator that mistakes model news for a local catalog request
    // must not cause a second model picker after the user has selected m21.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(|| async {
            axum::Json(json!({"choices":[{"message":{"content":r#"{"intent":"list_models","confidence":0.99}"#}}]}))
        }),
    );
    let translator = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    {
        let mut cfg = gw.config.write().await;
        cfg.translator.enabled = true;
        cfg.translator.base_url = format!("http://{addr}/v1");
        cfg.translator.model = "mock".into();
    }
    assert!(gw.translator_client().await.is_ready());
    let news = "看下今天发布了哪些模型";
    gw.desktop_input(assistant, news, None).await.unwrap();
    let overview = gw.get_overview().await;
    assert!(overview.desktop_guides.is_empty(), "unexpected picker: {:?}", overview.desktop_guides);
    assert_eq!(overview.pending_route_confirmations.len(), 1);
    let confirm = &overview.pending_route_confirmations[0];
    assert!(confirm.heading.contains(news));
    assert!(confirm.heading.contains("青柠商城"));
    assert!(recorded.try_recv().is_err());
    gw.resolve_route_confirmation(&confirm.confirm_id, true).await.unwrap();
    let (action, request) = recorded.try_recv().unwrap();
    assert_eq!(action, "session/prompt");
    assert_eq!(request["sessionId"], "s2");
    assert_eq!(request["content"][0]["text"], news);
    assert!(recorded.try_recv().is_err());
    translator.abort();
    bridge.abort();
    gw.stop().await;
}
