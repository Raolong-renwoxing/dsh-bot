//! SSE transport for the supervisor. Only visible text is provisional. The
//! caller gets executable tool calls only after a complete, validated turn.
use super::{
    extract_tool_calls, split_thinking_and_content, ChatRequest, ChatResponse, HttpModelProvider,
    ToolCall,
};
use anyhow::{anyhow, bail, ensure, Result};
use serde_json::Value;
use std::collections::BTreeMap;

impl HttpModelProvider {
    /// Never retry a partial response. Some compatible endpoints ignore the
    /// stream flag and return a regular JSON completion to the same request.
    pub async fn chat_stream(
        &self,
        request: &ChatRequest,
        mut visible: impl FnMut(&str) + Send,
    ) -> Result<ChatResponse> {
        let mut response = self.send_chat(request, true).await?;
        let sse = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/event-stream"));
        if !sse {
            return self.read_json(response).await;
        }
        let mut stream = Completion::default();
        let mut parser = Events::default();
        let mut size = 0;
        while let Some(bytes) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("大模型流式连接中断。"))?
        {
            size += bytes.len();
            ensure!(size <= 16 * 1024 * 1024, "大模型流式响应过大。");
            for line in bytes.split_inclusive(|&b| b == b'\n') {
                if let Some(event) = parser.push(line)? {
                    if stream.event(&event, self.is_anthropic(), &mut visible)? {
                        return stream.finish();
                    }
                }
            }
        }
        bail!("大模型流式输出提前中断，请核对后再试。")
    }
}

#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: String,
}

impl Events {
    fn push(&mut self, part: &[u8]) -> Result<Option<String>> {
        self.line.extend_from_slice(part);
        if !part.ends_with(b"\n") {
            return Ok(None);
        }
        let line = std::str::from_utf8(&self.line)
            .map_err(|_| anyhow!("大模型流式响应编码异常。"))?
            .trim_end_matches(['\r', '\n']);
        let end = line.is_empty();
        if let Some(data) = line.strip_prefix("data:") {
            self.data.push_str(data.trim_start());
            self.data.push('\n');
        }
        self.line.clear();
        Ok((end && !self.data.is_empty()).then(|| std::mem::take(&mut self.data)))
    }
}

#[derive(Default)]
struct Function {
    id: String,
    name: String,
    args: String,
}

#[derive(Default)]
struct Completion {
    content: String,
    thinking: String,
    calls: BTreeMap<u64, Function>,
    active_tool: Option<u64>,
    preview: Preview,
    finish_reason: Option<String>,
}

impl Completion {
    fn event(
        &mut self,
        event: &str,
        anthropic: bool,
        visible: &mut impl FnMut(&str),
    ) -> Result<bool> {
        if !anthropic && event.trim() == "[DONE]" {
            return Ok(true);
        }
        let data: Value =
            serde_json::from_str(event).map_err(|_| anyhow!("大模型流式响应格式异常。"))?;
        ensure!(data["error"].is_null(), "大模型返回流式错误。");
        let before = self.content.len();
        if anthropic {
            if data["type"] == "message_stop" {
                return Ok(true);
            }
            self.anthropic(&data)?;
        } else if let Some(choice) = data["choices"].get(0) {
            ensure!(data["choices"].as_array().is_some_and(|a|a.len()==1) &&
                choice["index"].as_u64().unwrap_or(0)==0 && choice["delta"]["refusal"].is_null(),
                "模型返回了多个候选或拒绝执行。");
            self.openai(choice)?;
        }
        if self.calls.is_empty() && before < self.content.len() {
            self.preview.push(&self.content[before..], visible);
        }
        Ok(false)
    }

    fn openai(&mut self, choice: &Value) -> Result<()> {
        ensure!(self.finish_reason.is_none(), "大模型结束后仍返回内容。");
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str() {
            self.content.push_str(text);
        } else if let Some(parts) = delta["content"].as_array() {
            for part in parts {
                if let Some(text) = part.as_str() {
                    self.content.push_str(text);
                } else if part["type"] == "text" {
                    self.content
                        .push_str(part["text"].as_str().unwrap_or_default());
                }
            }
        }
        if let Some(reasoning) = ["reasoning_content", "reasoning", "thinking"]
            .iter()
            .find_map(|key| delta[*key].as_str())
        {
            self.thinking.push_str(reasoning);
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for call in calls {
                ensure!(call["type"].is_null() || call["type"]=="function","未知的工具调用类型。");
                let idx = call["index"]
                    .as_u64()
                    .ok_or_else(|| anyhow!("工具调用缺少序号。"))?;
                ensure!(idx < 128, "工具调用序号越界。");
                let function = self.calls.entry(idx).or_default();
                function
                    .id
                    .push_str(call["id"].as_str().unwrap_or_default());
                function
                    .name
                    .push_str(call["function"]["name"].as_str().unwrap_or_default());
                function
                    .args
                    .push_str(call["function"]["arguments"].as_str().unwrap_or_default());
            }
        }
        self.finish_reason = choice["finish_reason"].as_str().map(str::to_owned);
        Ok(())
    }

    fn anthropic(&mut self, data: &Value) -> Result<()> {
        let block = &data["content_block"];
        let delta = &data["delta"];
        let index = data["index"].as_u64();
        let index = || {
            index
                .filter(|&n| n < 256)
                .ok_or_else(|| anyhow!("工具调用序号异常。"))
        };
        match data["type"].as_str() {
            Some("content_block_start") if block["type"] == "tool_use" => {
                ensure!(self.active_tool.is_none(), "上一个工具调用尚未结束。");
                let index = index()?;
                self.active_tool = Some(index);
                let input = block["input"]
                    .as_object()
                    .ok_or_else(|| anyhow!("工具参数格式异常。"))?;
                let call = Function {
                    id: block["id"].as_str().unwrap_or_default().into(),
                    name: block["name"].as_str().unwrap_or_default().into(),
                    args: if input.is_empty() {
                        String::new()
                    } else {
                        block["input"].to_string()
                    },
                };
                ensure!(
                    self.calls.insert(index, call).is_none(),
                    "工具调用序号重复。"
                );
            }
            Some("content_block_stop") if self.active_tool.is_some() => {
                let index = index()?;
                ensure!(
                    self.active_tool.take() == Some(index),
                    "工具调用序号不匹配。"
                );
                // A no-argument tool can have only the initial empty input
                // object with no JSON deltas before the explicit block stop.
                let call = self
                    .calls
                    .get_mut(&index)
                    .ok_or_else(|| anyhow!("工具调用缺少起始信息。"))?;
                if call.args.is_empty() {
                    call.args.push_str("{}");
                }
            }
            Some("content_block_start") if block["type"] == "text" => {
                if !self.content.is_empty() {
                    self.content.push('\n');
                }
                self.content
                    .push_str(block["text"].as_str().unwrap_or_default());
            }
            Some("content_block_delta") => match delta["type"].as_str() {
                Some("text_delta") => self
                    .content
                    .push_str(delta["text"].as_str().unwrap_or_default()),
                Some("thinking_delta") => self
                    .thinking
                    .push_str(delta["thinking"].as_str().unwrap_or_default()),
                Some("input_json_delta") => {
                    let index = index()?;
                    ensure!(Some(index) == self.active_tool, "工具调用序号不匹配。");
                    let call = self
                        .calls
                        .get_mut(&index)
                        .ok_or_else(|| anyhow!("工具调用缺少起始信息。"))?;
                    call.args.push_str(
                        delta["partial_json"]
                            .as_str()
                            .ok_or_else(|| anyhow!("工具参数格式异常。"))?,
                    );
                }
                _ => {}
            },
            Some("message_delta") => {
                self.finish_reason = delta["stop_reason"].as_str().map(str::to_owned)
            }
            Some("error") => bail!("大模型返回流式错误。"),
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<ChatResponse> {
        ensure!(self.active_tool.is_none(), "工具参数传输中断。");
        match self.finish_reason.as_deref() {
            Some("stop" | "end_turn" | "stop_sequence") if self.calls.is_empty() => {}
            Some("tool_calls" | "tool_use") if !self.calls.is_empty() => {}
            _ => bail!("大模型流式响应不完整，本轮未执行后续操作。"),
        }
        let mut native = Vec::new();
        for call in self.calls.into_values() {
            ensure!(
                !call.name.trim().is_empty() && !call.id.trim().is_empty(),
                "工具调用缺少名称或标识。"
            );
            let args: Value =
                serde_json::from_str(&call.args).map_err(|_| anyhow!("工具参数不完整。"))?;
            ensure!(args.is_object(), "工具参数格式异常。");
            native.push(ToolCall {
                id: call.id,
                name: call.name,
                arguments: args,
            });
        }
        let (clean, thinking) = split_thinking_and_content(&self.content, Some(&self.thinking));
        let (content, tool_calls) = if native.is_empty(){(clean,Vec::new())}else{extract_tool_calls(native, &clean)};
        Ok(ChatResponse {
            content,
            thinking,
            tool_calls,
        })
    }
}

// A tag may straddle any number of events. Keep only a potential tag prefix
// between chunks and leave fallback tool blocks to the final parser.
#[derive(Default)]
struct Preview {
    prefix: String,
    hidden: Option<&'static str>,
    stopped: bool,
}

impl Preview {
    fn push(&mut self, delta: &str, visible: &mut impl FnMut(&str)) {
        if self.stopped {
            return;
        }
        let mut text = String::new();
        const TAGS: &[(&str, &str)] = &[
            ("<think>", "</think>"),
            ("<thought>", "</thought>"),
            ("<thinking>", "</thinking>"),
            ("<reasoning>", "</reasoning>"),
            ("<analysis>", "</analysis>"),
            ("<tool_calls>", ""),
            ("<function_call>", ""),
            ("<|think|>", "<|/think|>"),
            ("<|thought|>", "<|/thought|>"),
            ("<tool_call>", ""),
            ("```tool_call", ""),
            ("```tool-call", ""),
            ("<eom>", ""),
            ("<|eom|>", ""),
        ];
        'input: for ch in delta.chars() {
            if self.prefix.is_empty() && !matches!(ch, '<' | '`') {
                if self.hidden.is_none() {
                    text.push(ch);
                }
                continue;
            }
            self.prefix.push(ch);
            while !self.prefix.is_empty() {
                let lower = self.prefix.to_ascii_lowercase();
                if let Some(close) = self.hidden {
                    if close == lower {
                        self.hidden = None;
                        self.prefix.clear();
                    } else if close.starts_with(&lower) {
                        break;
                    } else {
                        self.prefix.remove(0);
                    }
                } else if let Some((open, close)) =
                    TAGS.iter().find(|(open, _)| open.starts_with(&lower))
                {
                    if *open != lower {
                        break;
                    }
                    if close.is_empty() {
                        self.stopped = true;
                        break 'input;
                    }
                    self.hidden = Some(close);
                    self.prefix.clear();
                } else {
                    // Backticks can overlap, e.g. an inline snippet just
                    // before a fenced fallback. Recheck every suffix.
                    text.push(self.prefix.remove(0));
                }
            }
        }
        if !text.is_empty() {
            visible(&text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sse_handles_data_lines_comments_and_every_byte_boundary() {
        let bytes =
            ": comment\r\n\r\nevent: message\r\ndata: 中文\r\ndata: 第二行\r\n\r\ndata:[DONE]\n\n";
        let mut parser = Events::default();
        let events = bytes
            .as_bytes()
            .chunks(1)
            .filter_map(|part| parser.push(part).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(events, ["中文\n第二行\n", "[DONE]\n"]);
    }

    #[test]
    fn hidden_tags_and_tool_blocks_never_leak_to_preview() {
        for marker in ["<tool_call>", "```tool-call", "```tool_call", "<|eom|>"] {
            let mut preview = Preview::default();
            let mut output = String::new();
            let input = format!(
                "前<ThiNk>内部\n1 < 2</think>后<|thought|>私密<|/thought|>`ok`{marker}机密"
            );
            for ch in input.chars() {
                preview.push(&ch.to_string(), &mut |v| output.push_str(v));
            }
            assert_eq!(output, "前后`ok`");
        }
    }

    #[test]
    fn openai_tool_calls_require_a_complete_stop_and_valid_json() {
        let mut stream = Completion::default();
        let mut text = String::new();
        for (delta, reason) in [
            (json!({"reasoning_content":"内部"}), Value::Null),
            (json!({"content":"回答"}), Value::Null),
            (
                json!({"tool_calls":[{"index":0,"id":"call1","function":{"name":"test","arguments":"{\"count\":"}}]}),
                Value::Null,
            ),
            (
                json!({"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}),
                json!("tool_calls"),
            ),
        ] {
            let frame = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
            assert!(!stream
                .event(&frame.to_string(), false, &mut |v| text.push_str(v))
                .unwrap());
        }
        let result = stream.finish().unwrap();
        assert_eq!(result.thinking.as_deref(), Some("内部"));
        assert_eq!(text, "回答");
        assert_eq!(result.tool_calls[0].arguments, json!({"count":1}));
        for (args, reason) in [("{", "tool_calls"), ("{}", "length"), ("{}", "stop")] {
            let mut incomplete = Completion::default();
            incomplete.calls.insert(
                0,
                Function {
                    id: "call".into(),
                    name: "test".into(),
                    args: args.into(),
                },
            );
            incomplete.finish_reason = Some(reason.into());
            assert!(incomplete.finish().is_err());
        }
    }

    #[test]
    fn anthropic_text_thinking_and_tools_are_separate() {
        let mut stream = Completion::default();
        let mut text = String::new();
        for event in [
            json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"私密"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"正文"}}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"a","name":"list","input":{}}}),
            json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{}"}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"b","name":"status","input":{}}}),
            json!({"type":"content_block_stop","index":3}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
        ] {
            stream
                .event(&event.to_string(), true, &mut |v| text.push_str(v))
                .unwrap();
        }
        let result = stream.finish().unwrap();
        assert_eq!(text, "正文");
        assert_eq!(result.content, text);
        assert_eq!(result.thinking.as_deref(), Some("私密"));
        assert_eq!(result.tool_calls[0].name, "list");
        assert_eq!(result.tool_calls[1].arguments, json!({}));
    }
}
