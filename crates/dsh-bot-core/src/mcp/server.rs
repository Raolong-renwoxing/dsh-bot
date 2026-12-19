use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

use crate::gateway::GatewayService;
use crate::mcp::tools::{call_mcp_tool, list_mcp_tools};

#[derive(Clone)]
struct McpAppState {
    gw: Arc<GatewayService>,
}

/// Start the built-in Streamable-HTTP MCP server on `127.0.0.1:<port>` (falls back to random port if busy).
pub async fn start_mcp_server(gw: Arc<GatewayService>) -> anyhow::Result<u16> {
    let cfg = gw.config.read().await.mcp.clone();
    if !cfg.enabled {
        gw.set_mcp_runtime(false, cfg.port, false);
        return Ok(cfg.port);
    }

    let listener = match TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], cfg.port))).await {
        Ok(l) => l,
        Err(_) => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?,
    };
    let bound_port = listener.local_addr()?.port();
    gw.set_mcp_runtime(true, bound_port, false);

    let state = McpAppState { gw: gw.clone() };
    let app = Router::new()
        .route("/mcp", post(handle_mcp_post).get(handle_mcp_get))
        .route("/bridge", get(handle_bridge_ws))
        .route("/health", get(handle_health))
        .with_state(state);

    tokio::spawn(async move {
        tracing::info!("[dsh-bot][mcp] Streamable HTTP MCP listening on http://127.0.0.1:{bound_port}/mcp");
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!("[dsh-bot][mcp] server exited with error: {err}");
        }
    });

    Ok(bound_port)
}

async fn handle_health() -> impl IntoResponse {
    Json(json!({ "ok": true, "service": "dsh-bot-mcp" }))
}

async fn handle_mcp_get() -> impl IntoResponse {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        "DSH Bot MCP uses Streamable HTTP POST /mcp",
    )
}

async fn handle_bridge_ws(
    State(state): State<McpAppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    ws: WebSocketUpgrade,
) -> Response {
    let expected = state.gw.config.read().await.mcp.token.clone();
    if !expected.is_empty() {
        let header_ok = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.strip_prefix("Bearer ").or_else(|| raw.strip_prefix("bearer ")))
            .map(|tok| tok.trim() == expected)
            .unwrap_or(false);
        let query_ok = params
            .get("token")
            .map(|tok| tok.trim() == expected)
            .unwrap_or(false);
        if !header_ok && !query_ok {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "ok": false, "error": "Invalid or missing bridge token" })),
            )
                .into_response();
        }
    }

    let gw = state.gw.clone();
    ws.on_upgrade(move |socket| async move {
        gw.accept_desktop_bridge(socket).await;
    })
}

async fn handle_mcp_post(
    State(state): State<McpAppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let expected = state.gw.config.read().await.mcp.token.clone();
    if !expected.is_empty() {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let ok = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .map(|tok| tok.trim() == expected)
            .unwrap_or(false);
        if !ok {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({
                    "jsonrpc": "2.0",
                    "error": { "code": -32001, "message": "Invalid or missing MCP Bearer token" },
                    "id": body.get("id").cloned().unwrap_or(Value::Null)
                })),
            )
                .into_response();
        }
    }

    let reply = handle_jsonrpc(&state.gw, &body).await;
    match reply {
        Some(val) => (StatusCode::OK, Json(val)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

pub async fn handle_jsonrpc(gw: &Arc<GatewayService>, body: &Value) -> Option<Value> {
    let id = body.get("id").cloned();
    let method = body["method"].as_str().unwrap_or("");
    let params = &body["params"];

    // Notifications carry no id
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id = id.unwrap_or(Value::Null);

    let result = match method {
        "initialize" => {
            let client_ver = params["protocolVersion"]
                .as_str()
                .unwrap_or("2025-03-26");
            Ok(json!({
                "protocolVersion": client_ver,
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "dsh-bot",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": list_mcp_tools() })),
        "tools/call" => {
            let tool_name = params["name"].as_str().unwrap_or("");
            let args = params.get("arguments").unwrap_or(&Value::Null);
            match call_mcp_tool(gw, tool_name, args).await {
                Ok(val) => {
                    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }))
                }
                Err(err) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("错误：{err}") }],
                    "isError": true
                })),
            }
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };

    match result {
        Ok(res) => Some(json!({ "jsonrpc": "2.0", "id": id, "result": res })),
        Err((code, msg)) => Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn mcp_jsonrpc_lists_and_calls_tools() {
        let dir = tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().to_path_buf())).unwrap();

        let init = handle_jsonrpc(
            &gw,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } }),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "dsh-bot");

        let list = handle_jsonrpc(
            &gw,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
        )
        .await
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 25);

        let call = handle_jsonrpc(
            &gw,
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "dsh_status", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        assert_eq!(call["result"]["isError"], false);
        assert!(call["result"]["content"][0]["text"].as_str().unwrap().contains("main"));
    }
}
