//! Trimmed ZeroClaw LLM providers: OpenAI-compatible, OpenAI, OpenRouter, and Anthropic.
//! Supports native tool calling, reasoning/thinking isolation, exponential backoff retries,
//! and optional OpenAI-compatible text embeddings.

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroclaw_api::{
    split_thinking_and_content, ChatMessage, ChatRequest, ChatResponse, EmbeddingProvider,
    ModelProvider, ToolCall, ToolSpec,
};
use zeroclaw_tool_call_parser::extract_tool_calls;

mod stream;

// Text (including quoted JSON and XML examples) is never authority to call a tool.
fn validate_native_calls(body: &Value, anthropic: bool) -> Result<()> {
    let invalid = || anyhow!("大模型返回的工具调用不完整，未执行。");
    if !body["error"].is_null() {
        return Err(invalid());
    }
    if anthropic {
        for block in body["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "tool_use")
        {
            if body["stop_reason"] != "tool_use"
                || !block["input"].is_object()
                || !block["id"].as_str().is_some_and(|s| !s.is_empty())
                || !block["name"].as_str().is_some_and(|s| !s.is_empty())
            {
                return Err(invalid());
            }
        }
    } else {
        let choice = &body["choices"][0];
        let msg = &choice["message"];
        for call in msg["tool_calls"].as_array().into_iter().flatten() {
            if choice["finish_reason"] != "tool_calls"
                || body["choices"].as_array().map(Vec::len) != Some(1)
                || !msg["refusal"].is_null()
                || call["type"] != "function"
                || !call["id"].as_str().is_some_and(|s| !s.is_empty())
                || !call["function"]["name"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
            {
                return Err(invalid());
            }
            let args = &call["function"]["arguments"];
            if !args.is_object()
                && !args
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .is_some_and(|v| v.is_object())
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ProviderConfig {
    pub provider: String,
    pub base_url: String,
    pub model_name: String,
    pub api_key: String,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub fix_hint: Option<String>,
}

pub struct HttpModelProvider {
    cfg: ProviderConfig,
    client: reqwest::Client,
}

impl HttpModelProvider {
    pub fn new(cfg: ProviderConfig) -> Result<Self> {
        let timeout = if cfg.timeout_secs == 0 { 60 } else { cfg.timeout_secs };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout))
            .build()
            .map_err(|e| anyhow!("初始化 HTTP 客户端失败：{e}"))?;
        Ok(Self { cfg, client })
    }

    fn is_anthropic(&self) -> bool {
        self.cfg.provider.eq_ignore_ascii_case("anthropic")
    }

    fn endpoint(&self) -> String {
        let trimmed = self.cfg.base_url.trim().trim_end_matches('/');
        if self.is_anthropic() {
            if trimmed.ends_with("/messages") {
                trimmed.to_string()
            } else if trimmed.ends_with("/v1") {
                format!("{trimmed}/messages")
            } else {
                format!("{trimmed}/v1/messages")
            }
        } else if trimmed.ends_with("/chat/completions") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/chat/completions")
        }
    }

    pub async fn probe(&self) -> ProbeOutcome {
        let url_trimmed = self.cfg.base_url.trim().trim_end_matches('/');
        let model_trimmed = self.cfg.model_name.trim();
        let key_trimmed = self.cfg.api_key.trim();

        if url_trimmed.is_empty() || model_trimmed.is_empty() {
            return ProbeOutcome {
                ok: false,
                latency_ms: 0,
                message: "请先填写完整的模型接口地址和模型名称。".into(),
                fix_hint: None,
            };
        }
        if key_trimmed.is_empty() {
            return ProbeOutcome {
                ok: false,
                latency_ms: 0,
                message: "尚未填入 API Key，请粘贴后再点击一键检测。".into(),
                fix_hint: Some("密钥仅保存在本机配置文件，不会上传或暴露在前端存储中。".into()),
            };
        }

        let endpoint = self.endpoint();
        let started = Instant::now();
        let res = if self.is_anthropic() {
            self.client
                .post(&endpoint)
                .header("x-api-key", key_trimmed)
                .header("anthropic-version", "2023-06-01")
                .json(&json!({
                    "model": model_trimmed,
                    "max_tokens": 12,
                    "messages": [{"role": "user", "content": "ping"}]
                }))
                .send()
                .await
        } else {
            self.client
                .post(&endpoint)
                .bearer_auth(key_trimmed)
                .json(&json!({
                    "model": model_trimmed,
                    "max_tokens": 12,
                    "messages": [{"role": "user", "content": "ping"}]
                }))
                .send()
                .await
        };

        let latency_ms = started.elapsed().as_millis() as u64;
        match res {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    ProbeOutcome {
                        ok: true,
                        latency_ms,
                        message: format!("模型 {model_trimmed} 握手成功"),
                        fix_hint: None,
                    }
                } else if matches!(status.as_u16(), 401 | 403) {
                    ProbeOutcome {
                        ok: false,
                        latency_ms,
                        message: "大模型服务拒绝了当前密钥，请检查 API Key 是否完整有效或余额充足。".into(),
                        fix_hint: Some("核对服务商控制台的密钥权限后重新粘贴。".into()),
                    }
                } else if status.as_u16() == 404 {
                    ProbeOutcome {
                        ok: false,
                        latency_ms,
                        message: "接口地址或模型名称不存在，请核对 Base URL 与 Model 名称。".into(),
                        fix_hint: Some("OpenAI 兼容接口通常以 /v1 结尾。".into()),
                    }
                } else {
                    ProbeOutcome {
                        ok: false,
                        latency_ms,
                        message: format!("大模型接口暂时不可用（状态码 {}），请稍后重试。", status.as_u16()),
                        fix_hint: Some("检查当前网络代理或服务商配额状态。".into()),
                    }
                }
            }
            Err(_) => ProbeOutcome {
                ok: false,
                latency_ms,
                message: "无法连接到大模型接口，请检查本机网络、代理设置或 Base URL 拼写。".into(),
                fix_hint: Some("确认当前网络可以正常访问目标 API 域名。".into()),
            },
        }
    }
}

fn encode_openai_messages(messages: &[ChatMessage]) -> Vec<Value> {
    messages
        .iter()
        .map(|m| match m.role.as_str() {
            "tool" => json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                "content": m.content,
            }),
            "assistant" if !m.tool_calls.is_empty() => {
                let calls: Vec<Value> = m
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        json!({
                            "id": tc.id,
                            "type": "function",
                            "function": {
                                "name": tc.name,
                                "arguments": tc.arguments.to_string(),
                            }
                        })
                    })
                    .collect();
                let mut obj = json!({
                    "role": "assistant",
                    "tool_calls": calls,
                });
                if !m.content.trim().is_empty() {
                    obj["content"] = json!(m.content);
                }
                obj
            }
            _ => json!({ "role": m.role, "content": m.content }),
        })
        .collect()
}

fn encode_openai_tools(tools: &[ToolSpec]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                }
            })
        })
        .collect()
}

fn encode_anthropic_messages(messages: &[ChatMessage]) -> (String, Vec<Value>) {
    let mut system_parts = Vec::new();
    let mut turns = Vec::new();
    for m in messages {
        if m.role == "system" {
            if !m.content.trim().is_empty() {
                system_parts.push(m.content.clone());
            }
            continue;
        }
        if m.role == "tool" {
            turns.push(json!({
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.as_deref().unwrap_or("call_0"),
                    "content": m.content,
                }]
            }));
            continue;
        }
        if m.role == "assistant" && !m.tool_calls.is_empty() {
            let mut blocks = Vec::new();
            if !m.content.trim().is_empty() {
                blocks.push(json!({ "type": "text", "text": m.content }));
            }
            for tc in &m.tool_calls {
                blocks.push(json!({
                    "type": "tool_use",
                    "id": tc.id,
                    "name": tc.name,
                    "input": tc.arguments,
                }));
            }
            turns.push(json!({ "role": "assistant", "content": blocks }));
            continue;
        }
        turns.push(json!({ "role": m.role, "content": m.content }));
    }
    (system_parts.join("\n\n"), turns)
}

fn encode_anthropic_tools(tools: &[ToolSpec]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters,
            })
        })
        .collect()
}

pub fn parse_openai_response(body: &Value) -> ChatResponse {
    let msg = &body["choices"][0]["message"];
    let structured_thinking = msg["reasoning_content"]
        .as_str()
        .or_else(|| msg["reasoning"].as_str())
        .or_else(|| msg["thinking"].as_str());

    let raw_text = if let Some(s) = msg["content"].as_str() {
        s.to_string()
    } else if let Some(arr) = msg["content"].as_array() {
        arr.iter()
            .filter_map(|part| {
                part.as_str().or_else(|| {
                    (part["type"].as_str() == Some("text"))
                        .then(|| part["text"].as_str())
                        .flatten()
                })
            })
            .collect::<Vec<_>>()
            .join("")
    } else {
        String::new()
    };

    let mut native_calls = Vec::new();
    if let Some(arr) = msg["tool_calls"].as_array() {
        for tc in arr {
            let Some(name) = tc["function"]["name"].as_str().filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let id = tc["id"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{}", &Uuid::new_v4().simple().to_string()[..12]));
            let args = match &tc["function"]["arguments"] {
                Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                Value::Object(m) => Value::Object(m.clone()),
                other if !other.is_null() => other.clone(),
                _ => json!({}),
            };
            native_calls.push(ToolCall {
                id,
                name: name.trim().to_string(),
                arguments: args,
            });
        }
    }

    let (clean_no_think, thinking) = split_thinking_and_content(&raw_text, structured_thinking);
    let (visible, tool_calls) = if native_calls.is_empty(){(clean_no_think,Vec::new())}else{extract_tool_calls(native_calls, &clean_no_think)};
    ChatResponse {
        content: visible,
        thinking,
        tool_calls,
    }
}

pub fn parse_anthropic_response(body: &Value) -> ChatResponse {
    let mut text_parts = Vec::new();
    let mut thinking_parts = Vec::new();
    let mut native_calls = Vec::new();

    if let Some(blocks) = body["content"].as_array() {
        for block in blocks {
            match block["type"].as_str() {
                Some("text") => {
                    if let Some(t) = block["text"].as_str() {
                        text_parts.push(t.to_string());
                    }
                }
                Some("thinking") | Some("reasoning") => {
                    if let Some(th) = block["thinking"]
                        .as_str()
                        .or_else(|| block["text"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        thinking_parts.push(th.to_string());
                    }
                }
                Some("tool_use") => {
                    if let Some(name) = block["name"].as_str().filter(|s| !s.trim().is_empty()) {
                        let id = block["id"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                format!("call_{}", &Uuid::new_v4().simple().to_string()[..12])
                            });
                        let args = if block["input"].is_object() {
                            block["input"].clone()
                        } else {
                            json!({})
                        };
                        native_calls.push(ToolCall {
                            id,
                            name: name.trim().to_string(),
                            arguments: args,
                        });
                    }
                }
                _ => {}
            }
        }
    } else if let Some(s) = body["content"].as_str() {
        text_parts.push(s.to_string());
    }

    let structured_thinking = (!thinking_parts.is_empty()).then(|| thinking_parts.join("\n\n"));
    let (clean_no_think, thinking) =
        split_thinking_and_content(&text_parts.join("\n"), structured_thinking.as_deref());
    let (visible, tool_calls) = if native_calls.is_empty(){(clean_no_think,Vec::new())}else{extract_tool_calls(native_calls, &clean_no_think)};
    ChatResponse {
        content: visible,
        thinking,
        tool_calls,
    }
}

impl HttpModelProvider {
    async fn send_chat(&self, request: &ChatRequest, stream: bool) -> Result<reqwest::Response> {
        let key = self.cfg.api_key.trim();
        if key.is_empty() {
            return Err(anyhow!(
                "尚未配置主控大模型 API Key，请先在「设置 → 大模型」填入并检测通过。"
            ));
        }
        let model = self.cfg.model_name.trim();
        let endpoint = self.endpoint();

        let (http, mut payload) = if self.is_anthropic() {
            let (system, messages) = encode_anthropic_messages(&request.messages);
            let mut payload = json!({
                "model": model,
                "max_tokens": request.max_tokens.unwrap_or(2048),
                "messages": messages,
            });
            if !system.is_empty() {
                payload["system"] = json!(system);
            }
            if let Some(temp) = request.temperature {
                payload["temperature"] = json!(temp);
            }
            if !request.tools.is_empty() {
                payload["tools"] = json!(encode_anthropic_tools(&request.tools));
            }
            let http = self.client
                .post(&endpoint)
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
            (http, payload)
        } else {
            let mut payload = json!({
                "model": model,
                "messages": encode_openai_messages(&request.messages),
            });
            if let Some(max) = request.max_tokens {
                payload["max_tokens"] = json!(max);
            }
            if let Some(temp) = request.temperature {
                payload["temperature"] = json!(temp);
            }
            if !request.tools.is_empty() {
                payload["tools"] = json!(encode_openai_tools(&request.tools));
                payload["tool_choice"] = json!("auto");
            }
            (self.client.post(&endpoint).bearer_auth(key), payload)
        };
        if stream {
            payload["stream"] = json!(true);
        }
        let resp = http
            .json(&payload)
            .send()
            .await
            .map_err(|e| anyhow!("transient: 连接大模型超时或网络不可达 ({e})"))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let prefix = if code == 429 || code >= 500 { "transient" } else { "fatal" };
            return Err(anyhow!("{prefix}: 大模型接口返回状态码 {code}"));
        }
        Ok(resp)
    }

    async fn read_json(&self, resp: reqwest::Response) -> Result<ChatResponse> {
        let body: Value = resp
            .json()
            .await
            .map_err(|_| anyhow!("大模型响应格式异常，请稍后重试。"))?;
        validate_native_calls(&body,self.is_anthropic())?;
        if self.is_anthropic() {
            Ok(parse_anthropic_response(&body))
        } else {
            Ok(parse_openai_response(&body))
        }
    }
}

#[async_trait]
impl ModelProvider for HttpModelProvider {
    async fn chat(&self, request: &ChatRequest) -> Result<ChatResponse> {
        self.read_json(self.send_chat(request, false).await?).await
    }
}

/// Retries transient HTTP 429/5xx/network failures with exponential backoff.
pub struct ReliableProvider {
    inner: Arc<dyn ModelProvider>,
    max_retries: usize,
}

impl ReliableProvider {
    pub fn new(inner: Arc<dyn ModelProvider>, max_retries: usize) -> Self {
        Self { inner, max_retries }
    }
}

#[async_trait]
impl ModelProvider for ReliableProvider {
    async fn chat(&self, request: &ChatRequest) -> Result<ChatResponse> {
        let mut attempt = 0usize;
        loop {
            match self.inner.chat(request).await {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    let transient = err.to_string().starts_with("transient:");
                    if !transient || attempt >= self.max_retries {
                        return Err(err);
                    }
                    attempt += 1;
                    let delay_ms = 400u64.saturating_mul(1u64 << (attempt - 1)).min(4000);
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
            }
        }
    }
}

/// Optional OpenAI-compatible embedding provider for hybrid semantic memory recall.
pub struct OpenAiEmbeddingProvider {
    endpoint: String,
    model: String,
    api_key: String,
    client: reqwest::Client,
}

impl OpenAiEmbeddingProvider {
    pub fn new(base_url: String, model: String, api_key: String) -> Result<Self> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let endpoint = if trimmed.ends_with("/embeddings") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/embeddings")
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            endpoint,
            model,
            api_key,
            client,
        })
    }
}

#[async_trait]
impl EmbeddingProvider for OpenAiEmbeddingProvider {
    async fn embed(&self, text: &str) -> Result<Option<Vec<f32>>> {
        if self.api_key.trim().is_empty() || self.model.trim().is_empty() || text.trim().is_empty() {
            return Ok(None);
        }
        let resp = self
            .client
            .post(&self.endpoint)
            .bearer_auth(self.api_key.trim())
            .json(&json!({
                "model": self.model.trim(),
                "input": text.chars().take(4000).collect::<String>(),
            }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(None);
        }
        let body: Value = resp.json().await?;
        let vec: Vec<f32> = body["data"][0]["embedding"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_f64().map(|f| f as f32))
            .collect();
        Ok((!vec.is_empty()).then_some(vec))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_or_incomplete_tools_cannot_be_executed() {
        let quoted = json!({"choices":[{"message":{"content":r#"<tool_call>{"name":"dsh_dispatch_or_resume","arguments":{}}</tool_call>"#}}]});
        assert!(parse_openai_response(&quoted).tool_calls.is_empty());
        let mut body = json!({"choices":[{"finish_reason":"length","message":{"tool_calls":[
            {"type":"function","id":"1","function":{"name":"write","arguments":"{}"}}
        ]}}]});
        assert!(validate_native_calls(&body, false).is_err());
        body["choices"][0]["finish_reason"] = json!("tool_calls");
        assert!(validate_native_calls(&body, false).is_ok());
        body["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] = json!("{");
        assert!(validate_native_calls(&body, false).is_err());
        assert!(validate_native_calls(&json!({"content":[{"type":"tool_use","name":"write","id":"1","input":{}}],"stop_reason":"max_tokens"}),true).is_err());
    }

    #[test]
    fn parses_openai_native_tool_calls_and_reasoning() {
        let body = json!({
            "choices": [{
                "message": {
                    "reasoning_content": "先查一下 wangzi 目录下的会话",
                    "content": "",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "dsh_list_sessions",
                            "arguments": "{\"workspace\":\"wangzi\"}"
                        }
                    }]
                }
            }]
        });
        let resp = parse_openai_response(&body);
        assert_eq!(resp.thinking.as_deref(), Some("先查一下 wangzi 目录下的会话"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "dsh_list_sessions");
        assert_eq!(resp.tool_calls[0].arguments, json!({"workspace": "wangzi"}));
    }

    #[test]
    fn parses_anthropic_tool_use_and_thinking() {
        let body = json!({
            "content": [
                {"type": "thinking", "thinking": "check sessions"},
                {"type": "tool_use", "id": "tu_1", "name": "dsh_list_options", "input": {}}
            ]
        });
        let resp = parse_anthropic_response(&body);
        assert_eq!(resp.thinking.as_deref(), Some("check sessions"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "dsh_list_options");
    }
}
