//! The transport owns SSE framing, reasoning isolation and native finish
//! validation. The kernel owns the request, tool history and scheduling.
use super::{super::SupervisorTurn, Turn};
use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use zc_api::{
    attribution::{Attributable, ModelProviderKind, ProviderKind, Role},
    model_provider::{ChatRequest, ChatResponse, ModelProvider, ProviderCapabilities, ToolCall},
};
use zc_kernel::agent::prompt::strip_user_message_timestamp;
use zeroclaw_api::{self as wire, ModelProvider as _};
use zeroclaw_providers::HttpModelProvider;

pub(super) struct Transport {
    pub ctx: Arc<Turn>,
    pub http: Arc<HttpModelProvider>,
}

impl Attributable for Transport {
    fn alias(&self) -> &str {
        "chaobot"
    }
    fn role(&self) -> Role {
        Role::Provider(ProviderKind::Model(ModelProviderKind::Custom))
    }
}

fn encode(request: ChatRequest<'_>) -> Result<wire::ChatRequest> {
    let mut messages = Vec::with_capacity(request.messages.len());
    let current = request.messages.iter().rposition(|m| m.role == "user");
    for (i, m) in request.messages.iter().enumerate() {
        let content = &m.content;
        messages.push(match m.role.as_str() {
            "system" => wire::ChatMessage::system(content),
            "user" if Some(i) == current => {
                wire::ChatMessage::user(strip_user_message_timestamp(content))
            }
            "user" => wire::ChatMessage::user(content),
            "tool" => {
                let envelope: Value = serde_json::from_str(content)?;
                let id = envelope["tool_call_id"]
                    .as_str()
                    .ok_or_else(|| anyhow!("缺少工具回执 ID"))?;
                let body = zc_api::tool_carrier::parse_native_tool_carrier(content)
                    .ok_or_else(|| anyhow!("工具回执格式异常"))?;
                wire::ChatMessage::tool_result(id, body.text)
            }
            // Never reinterpret an ordinary assistant message containing JSON
            // as an instruction. Only native exchanges have a following tool row.
            "assistant"
                if request
                    .messages
                    .get(i + 1)
                    .is_some_and(|n| n.role == "tool") =>
            {
                let envelope: Value = serde_json::from_str(content)?;
                let calls: Vec<ToolCall> = serde_json::from_value(envelope["tool_calls"].clone())?;
                let calls = calls
                    .into_iter()
                    .map(|c| {
                        Ok(wire::ToolCall {
                            id: c.id,
                            name: c.name,
                            arguments: serde_json::from_str(&c.arguments)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                wire::ChatMessage::assistant_with_calls(
                    envelope["content"].as_str().unwrap_or_default(),
                    calls,
                )
            }
            "assistant" => wire::ChatMessage::assistant(content),
            _ => bail!("不支持的对话角色"),
        });
    }
    let mut out = wire::ChatRequest::new(messages);
    out.tools = request
        .tools
        .unwrap_or_default()
        .iter()
        .map(|s| wire::ToolSpec {
            name: s.name.clone(),
            description: s.description.clone(),
            parameters: (*s.parameters).clone(),
        })
        .collect();
    Ok(out)
}

fn final_text(text: &str) -> ChatResponse {
    ChatResponse {
        text: Some(text.into()),
        tool_calls: vec![],
        reasoning_content: None,
        usage: None,
    }
}

#[async_trait]
impl ModelProvider for Transport {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            native_tool_calling: true,
            ..Default::default()
        }
    }

    async fn chat_with_system(
        &self,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: Option<f64>,
    ) -> Result<String> {
        bail!("主 Agent 仅允许结构化请求")
    }

    async fn chat(
        &self,
        request: ChatRequest<'_>,
        _: &str,
        _: Option<f64>,
    ) -> Result<ChatResponse> {
        let ctx = &self.ctx;
        {
            let journal = ctx.journal.lock().await;
            if let Some(text) = &journal.terminal {
                return Ok(final_text(text));
            }
            if let Some(error) = &journal.failure {
                bail!("{error}")
            }
        }
        let req = encode(request)?;
        let result = if ctx.stream {
            SupervisorTurn {
                state: &ctx.state,
                source: ctx.source,
                id: &ctx.id,
                stream: true,
                targets: ctx.targets.as_ref(),
            }
            .stream_round(&self.http, &req)
            .await
        } else {
            self.http.chat(&req).await.map_err(|e| e.to_string())
        };
        let mut journal = ctx.journal.lock().await;
        let response = match result {
            Ok(r) => r,
            Err(err) => {
                let message = if err.contains("状态码 401") || err.contains("状态码 403") {
                    "大模型鉴权失败或配额不足，请打开设置检查 API Key。".to_owned()
                } else {
                    err.trim_start_matches("transient: ")
                        .trim_start_matches("fatal: ")
                        .to_owned()
                };
                // Never replay a partial stream, malformed call, refusal or
                // failed authorization. ReliableModelProvider may retry 429/5xx.
                if ctx.stream || !err.starts_with("transient:") {
                    journal.failure = Some(message.clone());
                }
                bail!("{message}")
            }
        };
        journal.admit(ctx, &response.tool_calls).await?;
        if let Some(text) = &journal.terminal {
            return Ok(final_text(text));
        }
        Ok(ChatResponse {
            text: Some(response.content),
            tool_calls: response
                .tool_calls
                .into_iter()
                .map(|c| ToolCall {
                    id: c.id,
                    name: c.name,
                    arguments: c.arguments.to_string(),
                    extra_content: None,
                })
                .collect(),
            usage: None,
            reasoning_content: None,
        })
    }
}
