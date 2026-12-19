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
