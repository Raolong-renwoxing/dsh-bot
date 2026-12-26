use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::adapters::{WorkerAdapter, WorkerHandle, WorkerRunRequest};
use crate::dsh::{DshInboundEvent, DshProcessManager, DshWebClient, RemoteEventOutcome, RemoteEventRejection};
use crate::types::{SupervisorConfig, WorkerEvent, truncate_chars};

/// Async streaming adapter for local DSH (DeepSeek Harness) using the official `dsh web` RPC/mux protocol.
pub struct DshAdapter {
    dsh_bin: String,
    dsh_port: u16,
    configured_url: Option<String>,
    configured_token: Option<String>,
    process: DshProcessManager,
    client: Arc<DshWebClient>,
    connect_lock: Mutex<()>,
}

impl DshAdapter {
    pub fn from_config(cfg: &SupervisorConfig) -> Self {
        Self {
            dsh_bin: cfg.dsh_bin.clone(),
            dsh_port: cfg.dsh_port,
            configured_url: cfg.dsh_url.clone(),
            configured_token: cfg.dsh_token.clone(),
            process: DshProcessManager::new(),
            client: Arc::new(DshWebClient::new()),
            connect_lock: Mutex::new(()),
        }
    }

    /// Ensure we have a live connection to `dsh web` (either configured URL or auto-managed child process).
    async fn ensure_connected(&self) -> Result<()> {
        if self.client.is_connected() {
            return Ok(());
        }
        let _guard = self.connect_lock.lock().await;
        if self.client.is_connected() {
            return Ok(());
        }

        if let Some(url) = self
            .configured_url
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            self.client
                .connect(url, self.configured_token.as_deref())
                .await?;
            return Ok(());
        }

        let (base_url, token) = self
            .process
            .start_managed(&self.dsh_bin, self.dsh_port)
            .await?;
        self.client.connect(&base_url, Some(&token)).await?;
        Ok(())
    }

    /// Reply to a DSH Waterfall approval event (`approval/request`) after user confirms/denies on WeCom.
    pub async fn reply_approval(&self, event_id: &str, approved: bool) -> Result<()> {
        let outcome = if approved {
            RemoteEventOutcome::Result {
                value: Some(serde_json::json!({ "decision": "allow", "approved": true })),
            }
        } else {
            RemoteEventOutcome::Rejected {
                error: RemoteEventRejection {
                    name: "ApprovalDenied".into(),
                    message: "用户在企业微信拒绝了该高风险操作".into(),
                    code: Some("APPROVAL_DENIED".into()),
                },
            }
        };
        self.client.reply_remote_event(event_id, outcome).await
    }
}

#[async_trait]
impl WorkerAdapter for DshAdapter {
    async fn start_or_resume(
        &self,
        req: WorkerRunRequest,
        events: mpsc::UnboundedSender<WorkerEvent>,
    ) -> Result<WorkerHandle> {
        self.ensure_connected().await?;

        let session_id = match req
            .native_session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(existing) => existing.trim().to_string(),
            None => {
                let cwd_str = req.working_dir.to_string_lossy().to_string();
                let created = self.client.session_create(Some(&cwd_str)).await?;
                let _ = events.send(WorkerEvent::SessionBound {
                    native_session_id: created.clone(),
                });
                created
            }
        };

        let follow_stream_id = self.client.ensure_follow_session(&session_id).await?;
        let mut rx = self.client.subscribe();
        self.client.session_prompt(&session_id, &req.prompt).await?;

        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let client = Arc::clone(&self.client);
        let sid_for_task = session_id.clone();

        tokio::spawn(async move {
            let mut accumulated = String::new();
            let mut last_final_message = String::new();

            loop {
                tokio::select! {
                    _ = &mut cancel_rx => {
                        let _ = client.session_cancel(&sid_for_task).await;
                        return;
                    }
                    ev = rx.recv() => {
                        match ev {
                            Ok(DshInboundEvent::StreamItem { stream_id, value }) if stream_id == follow_stream_id => {
                                let rec_type = value["type"].as_str().unwrap_or("");
                                if matches!(rec_type, "baseline" | "snapshot" | "opening") {
                                    continue;
                                }
                                let inner = if rec_type == "event" && value["event"].is_object() {
                                    &value["event"]
                                } else if value["chunk"].is_object() {
                                    &value["chunk"]
                                } else {
                                    &value
                                };
                                let kind = inner["type"]
                                    .as_str()
                                    .or_else(|| inner["kind"].as_str())
                                    .unwrap_or("");

                                match kind {
                                    "assistant/live-chunk" | "text-delta" => {
                                        if let Some(delta) = extract_dsh_text(inner) {
                                            accumulated.push_str(&delta);
                                            let _ = events.send(WorkerEvent::Progress {
                                                summary: truncate_chars(&accumulated, 120),
                                            });
                                        }
                                    }
                                    "tool/call" => {
                                        let tool_name = inner["name"]
                                            .as_str()
                                            .or_else(|| inner["toolName"].as_str())
                                            .or_else(|| inner["data"]["name"].as_str())
                                            .unwrap_or("tool");
                                        let _ = events.send(WorkerEvent::Progress {
                                            summary: format!("DSH 正在调用工具: {tool_name}"),
                                        });
                                    }
                                    "assistant/message" => {
                                        if let Some(text) = extract_dsh_text(inner) {
                                            last_final_message = text;
                                        }
                                    }
                                    "turn/end" => {
                                        let err_msg = inner["reason"]["error"]["message"]
                                            .as_str()
                                            .or_else(|| inner["data"]["reason"]["error"]["message"].as_str());
                                        if let Some(err) = err_msg {
                                            let _ = events.send(WorkerEvent::Failed {
                                                error: format!("DSH 执行中断: {err}"),
                                            });
                                        } else {
                                            let activity = client.call_unary("session/list", serde_json::json!({"_request": {}}))
                                                .await.map_err(|e| e.to_string())
                                                .and_then(|list| crate::dsh::activity::has_running_descendants(&list, &sid_for_task));
                                            match activity {
                                                Ok(true) => {
                                                    let _ = events.send(WorkerEvent::Progress {
                                                        summary: "子任务仍在运行，等待主智能体汇总。".into(),
                                                    });
                                                    last_final_message.clear();
                                                    accumulated.clear();
                                                    continue;
                                                }
                                                Err(error) => {
                                                    let _ = events.send(WorkerEvent::Failed { error });
                                                    return;
                                                }
                                                Ok(false) => {}
                                            }
                                            let summary = if !last_final_message.trim().is_empty() {
                                                last_final_message
                                            } else if !accumulated.trim().is_empty() {
                                                accumulated
                                            } else {
                                                let _ = events.send(WorkerEvent::Failed {
                                                    error: "DSH 主智能体结束本轮但未返回正文。".into(),
                                                });
                                                return;
                                            };
                                            let _ = events.send(WorkerEvent::Completed {
                                                summary,
                                                native_session_id: Some(sid_for_task),
                                            });
                                        }
                                        return;
                                    }
                                    _ => {}
                                }
                            }
                            Ok(DshInboundEvent::Waterfall { event, event_id, request, .. })
                                if event == "approval/request" =>
                            {
                                let tool_name = request["toolName"]
                                    .as_str()
                                    .or_else(|| request["tool"].as_str())
                                    .unwrap_or("dsh_action")
                                    .to_string();
                                let reason = request["reason"]
                                    .as_str()
                                    .or_else(|| request["command"].as_str())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| truncate_chars(&request.to_string(), 240));
                                let _ = events.send(WorkerEvent::ApprovalRequested {
                                    event_id,
                                    tool_name,
                                    summary: reason,
                                });
                            }
                            Ok(DshInboundEvent::Disconnected { reason }) => {
                                let _ = events.send(WorkerEvent::Failed {
                                    error: format!("DSH 连接中断: {reason}"),
                                });
                                return;
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                let _ = events.send(WorkerEvent::Failed {
                                    error: "DSH 事件流已关闭".to_string(),
                                });
                                return;
                            }
                            _ => {}
                        }
                    }
                }
            }
        });

        Ok(WorkerHandle::new(cancel_tx))
    }
}

fn extract_dsh_text(val: &Value) -> Option<String> {
    let val = val
        .pointer("/data/message")
        .or_else(|| val.get("message"))
        .filter(|v| v.is_object())
        .unwrap_or(val);
    for key in ["delta", "text", "content"] {
        if let Some(s) = val.get(key).and_then(|v| v.as_str()) {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    if let Some(arr) = val.get("content").and_then(Value::as_array) {
        let joined: Vec<&str> = arr
            .iter()
            .filter(|part| matches!(part["type"].as_str(), None | Some("text")))
            .filter_map(|part| part.as_str().or_else(|| part["text"].as_str()))
            .collect();
        if !joined.is_empty() {
            return Some(joined.concat());
        }
    }
    None
}

#[test]
fn extracts_only_visible_main_agent_text() {
    let event = serde_json::json!({"data":{"message":{"content":[
        {"type":"thinking","text":"internal"},
        {"type":"text","text":"最终"},
        {"type":"text","text":"回复"}
    ]}}});
    assert_eq!(extract_dsh_text(&event).as_deref(), Some("最终回复"));
}
