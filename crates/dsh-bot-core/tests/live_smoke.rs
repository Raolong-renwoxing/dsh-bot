use dsh_bot_core::gateway::GatewayService;
use dsh_bot_core::mcp::start_mcp_server;
use serde_json::{json, Value};
use tempfile::tempdir;

#[tokio::test]
#[ignore = "starts a real local `dsh web` process on port 3188 and tests live HTTP MCP + Remote API"]
async fn live_mcp_and_dsh_web_smoke() {
    let dir = tempdir().expect("tempdir");
    // Isolate DSH_HOME so the smoke test does not modify the user's real ~/.dsh profile.
    if std::env::var_os("DSH_SMOKE_USE_REAL_HOME").is_none() {
        let smoke_dsh_home = dir.path().join("dsh-home");
        std::fs::create_dir_all(&smoke_dsh_home).expect("create smoke DSH_HOME");
        std::env::set_var("DSH_HOME", &smoke_dsh_home);
        println!("[smoke] Using isolated DSH_HOME={}", smoke_dsh_home.display());
    }
    let gw = GatewayService::new(Some(dir.path().to_path_buf())).expect("GatewayService::new");

    // Use ephemeral port 0 for the built-in MCP server
    {
        let mut cfg = gw.config.write().await;
        cfg.mcp.enabled = true;
        cfg.mcp.port = 0;
    }

    let result: anyhow::Result<()> = async {
        // 1. Start built-in Streamable-HTTP MCP server
        let bound_port = start_mcp_server(gw.clone()).await?;
        let mcp = gw.mcp_status().await;
        assert!(mcp.running, "MCP server should be running");
        let mcp_url = format!("http://127.0.0.1:{bound_port}/mcp");
        let token = mcp.token.clone();
        println!("[smoke] MCP server listening at {mcp_url}");

        let http = reqwest::Client::new();

        // 1a. /health
        let health = http
            .get(format!("http://127.0.0.1:{bound_port}/health"))
            .send()
            .await?;
        assert_eq!(health.status().as_u16(), 200, "/health should return 200");

        // 1b. POST /mcp without Bearer -> 401
        let unauth = http
            .post(&mcp_url)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping", "params": {} }))
            .send()
            .await?;
        assert_eq!(unauth.status().as_u16(), 401, "POST /mcp without Bearer must return 401");
        println!("[smoke] POST /mcp without Bearer -> 401 OK");

        // 1c. initialize with Bearer
        let init_res = http
            .post(&mcp_url)
            .bearer_auth(&token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" }
            }))
            .send()
            .await?;
        assert_eq!(init_res.status().as_u16(), 200);
        let init_json: Value = init_res.json().await?;
        assert_eq!(init_json["result"]["serverInfo"]["name"], "dsh-bot");
        println!("[smoke] MCP initialize OK: {}", init_json["result"]["serverInfo"]);

        // 1d. tools/list (>= 25 tools)
        let list_res = http
            .post(&mcp_url)
            .bearer_auth(&token)
            .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }))
            .send()
            .await?;
        assert_eq!(list_res.status().as_u16(), 200);
        let list_json: Value = list_res.json().await?;
        let tools = list_json["result"]["tools"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("tools/list missing result.tools: {list_json}"))?;
        assert!(tools.len() >= 25, "expected >= 25 MCP tools, got {}", tools.len());
        println!("[smoke] MCP tools/list OK: {} tools", tools.len());

        // 1e. tools/call("dsh_status")
        let call_res = http
            .post(&mcp_url)
            .bearer_auth(&token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "dsh_status", "arguments": {} }
            }))
            .send()
            .await?;
        assert_eq!(call_res.status().as_u16(), 200);
        let call_json: Value = call_res.json().await?;
        assert_eq!(call_json["result"]["isError"], false, "dsh_status error: {call_json}");
        println!("[smoke] MCP tools/call(dsh_status) OK");

        // 2. Write MCP overlay and start real local `dsh web --no-open --port 3188 --patch <overlay>`
        let overlay = gw.dsh_process.write_mcp_overlay(&mcp_url, &token)?;
        println!("[smoke] Wrote MCP overlay: {}", overlay.display());

        let (base_url, launch_token) = match gw
            .dsh_process
            .start_managed("dsh", 3188, Some(&overlay))
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let logs = gw.dsh_process.recent_logs();
                println!("[smoke] dsh web failed to start. Recent logs:");
                for l in logs {
                    println!("  {l}");
                }
                return Err(err);
            }
        };
        println!("[smoke] dsh web started at {base_url}");

        // 3. Connect DshWebClient
        let (client_id, host_home) = gw.dsh.connect(&base_url, Some(&launch_token)).await?;
        assert!(!client_id.trim().is_empty(), "client_id must be non-empty");
        assert!(!host_home.trim().is_empty(), "host_home must be non-empty");
        println!("[smoke] DshWebClient connected: client_id={client_id}, host_home={host_home}");

        // 4. Exercise typed Remote API calls against live `dsh 0.3.0-rc.3`
        let models = gw.dsh.models_catalog().await?;
        println!("[smoke] models_catalog: {} models", models.len());
        if models.is_empty() {
            let raw = gw.dsh.call_unary("models/catalog", json!({})).await;
            println!("[smoke] raw models/catalog: {raw:?}");
        }

        let presets = gw.dsh.permission_presets_catalog().await?;
        println!("[smoke] permission_presets_catalog: {} presets ({:?})", presets.len(), presets.iter().map(|p| &p.id).collect::<Vec<_>>());
        if presets.is_empty() {
            let raw = gw.dsh.call_unary("permissionPresets/catalog", json!({})).await;
            println!("[smoke] raw permissionPresets/catalog: {raw:?}");
        }

        if std::env::var_os("DSH_SMOKE_USE_REAL_HOME").is_none() {
            let chat = gw.dsh.call_unary("session/create", json!({"request":{"agentPreset":"chat"}})).await?;
            anyhow::ensure!(chat["agentPreset"] == "chat", "DSH did not acknowledge chat preset");
            let sid = chat["sessionId"].as_str().ok_or_else(|| anyhow::anyhow!("missing session ID"))?;
            gw.dsh.ensure_follow_session(sid).await?;
            println!("[smoke] native chat create + follow OK");
        }
        let sessions = gw.dsh.session_list(5).await?;
        println!("[smoke] session_list(5): {} sessions", sessions.len());
        if sessions.is_empty() {
            let raw = gw.dsh.call_unary("session/list", json!({ "_request": {} })).await;
            println!("[smoke] raw session/list: {raw:?}");
        }

        let schedules = gw.dsh.schedule_catalog().await?;
        println!("[smoke] schedule_catalog: {} schedules", schedules.len());
        if schedules.is_empty() {
            let raw = gw.dsh.call_unary("schedule/catalog", json!({})).await;
            println!("[smoke] raw schedule/catalog: {raw:?}");
        }

        Ok(())
    }
    .await;

    // Always tear down managed `dsh web` process tree and connections
    gw.stop().await;
    println!("[smoke] GatewayService stopped cleanly");

    result.expect("live_mcp_and_dsh_web_smoke failed");
}
