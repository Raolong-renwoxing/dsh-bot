use crate::backend::models::{ChatMessage, ConnectivityTestResult, StoredConfig};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const SUPERVISOR_SYSTEM_PROMPT: &str = r#"你是 ChaoBot，运行在用户本机开发机上的 AI 工程主管，当前专注于协同与调度本机的 DSH 桌面端（DeepSeek Harness Desktop）。
回答要求：
1. 结论先行、简洁清晰、中文大白话，绝不输出冗长套话。
2. 当用户询问当前 DSH 桌面端连接状态、运行中的会话、工作区、任务进展或一般开发问题时，直接基于提供的实时本机上下文给出准确回答，绝不要编造不存在的会话或日志。
3. 绝不要在正文里输出你的内部思考过程或自我提醒（例如“The user is asking...”“Keep it short”等）；正文只给面向用户的最终回答。
4. 提醒用户涉及 git push、删除文件/分支、合并分支、git reset --hard 等高风险操作时会自动触发审批拦截。"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmReply {
    pub content: String,
    pub thinking: Option<String>,
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

/// Split inline `<think>...</think>`, `<thinking>...</thinking>`, `<thought>...</thought>`,
/// or `<|thought|>...<|/thought|>` blocks out of model output and merge with any structured
/// reasoning content returned by the provider.
pub fn split_thinking_and_content(
    raw_content: &str,
    structured_thinking: Option<&str>,
) -> (String, Option<String>) {
    let mut thinking_parts: Vec<String> = Vec::new();
    if let Some(st) = structured_thinking.map(str::trim).filter(|s| !s.is_empty()) {
        thinking_parts.push(st.to_string());
    }

    const TAG_PAIRS: &[(&str, &str)] = &[
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("<thought>", "</thought>"),
        ("<|thought|>", "<|/thought|>"),
        ("<|think|>", "<|/think|>"),
    ];

    let mut remaining = raw_content.to_string();
    loop {
        let lower = remaining.to_ascii_lowercase();
        let mut earliest: Option<(usize, &str, &str)> = None;
        for &(open_tag, close_tag) in TAG_PAIRS {
            if let Some(idx) = lower.find(open_tag) {
                if earliest.map_or(true, |(best, _, _)| idx < best) {
                    earliest = Some((idx, open_tag, close_tag));
                }
            }
        }
        let Some((start_idx, open_tag, close_tag)) = earliest else {
            break;
        };

        let after_open = start_idx + open_tag.len();
        let rest_lower = &lower[after_open..];
        if let Some(rel_end) = rest_lower.find(close_tag) {
            let close_start = after_open + rel_end;
            let close_end = close_start + close_tag.len();
            let inner = remaining[after_open..close_start].trim();
            if !inner.is_empty() {
                thinking_parts.push(inner.to_string());
            }
            let mut next = String::with_capacity(remaining.len());
            next.push_str(&remaining[..start_idx]);
            next.push_str(&remaining[close_end..]);
            remaining = next;
        } else {
            // Unclosed thinking tag (e.g. model truncated inside thinking block)
            let inner = remaining[after_open..].trim();
            if !inner.is_empty() {
                thinking_parts.push(inner.to_string());
            }
            remaining.truncate(start_idx);
            break;
        }
    }

    // Strip any stray closing tags left over by malformed proxies
    for &(_, close_tag) in TAG_PAIRS {
        let lower = remaining.to_ascii_lowercase();
        if let Some(idx) = lower.find(close_tag) {
            let mut next = String::with_capacity(remaining.len());
            next.push_str(&remaining[..idx]);
            next.push_str(&remaining[idx + close_tag.len()..]);
            remaining = next;
        }
    }

    let clean_content = remaining.trim().to_string();
    let thinking = if thinking_parts.is_empty() {
        None
    } else {
        Some(thinking_parts.join("\n\n"))
    };
    (clean_content, thinking)
}

/// Build LLM conversation turns from persisted history without duplicating the current user message
/// and without feeding any reasoning/thinking text back into subsequent turns.
pub fn build_conversation_messages(
    history: &[ChatMessage],
    current_user_msg_id: Option<&str>,
    user_input: &str,
) -> Vec<Value> {
    let mut recent: Vec<Value> = Vec::new();
    let tail_start = history.len().saturating_sub(12);

    for msg in &history[tail_start..] {
        if current_user_msg_id.is_some_and(|cid| msg.id == cid) {
            continue;
        }
        if msg.role != "user" && msg.role != "assistant" {
            continue;
        }
        let cleaned = if msg.role == "assistant" {
            split_thinking_and_content(&msg.content, None).0
        } else {
            msg.content.trim().to_string()
        };
        if cleaned.is_empty() {
            continue;
        }
        // Collapse consecutive identical messages with the same role as an extra safety guard.
        if let Some(last) = recent.last() {
            if last["role"].as_str() == Some(msg.role.as_str())
                && last["content"].as_str() == Some(cleaned.as_str())
            {
                continue;
            }
        }
        recent.push(json!({ "role": msg.role, "content": cleaned }));
    }

    let trimmed_input = user_input.trim();
    if !trimmed_input.is_empty() {
        let already_trailing = recent.last().is_some_and(|last| {
            last["role"].as_str() == Some("user")
                && last["content"].as_str() == Some(trimmed_input)
        });
        if !already_trailing {
            recent.push(json!({ "role": "user", "content": trimmed_input }));
        }
    }

    recent
}

fn parse_anthropic_reply(body: &Value) -> LlmReply {
    let mut text_parts: Vec<String> = Vec::new();
    let mut thinking_parts: Vec<String> = Vec::new();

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
                _ => {}
            }
        }
    } else if let Some(s) = body["content"].as_str() {
        text_parts.push(s.to_string());
    }

    let raw_text = text_parts.join("\n");
    let structured_thinking = if thinking_parts.is_empty() {
        None
    } else {
        Some(thinking_parts.join("\n\n"))
    };
    let (clean, thinking) =
        split_thinking_and_content(&raw_text, structured_thinking.as_deref());
    LlmReply {
        content: if clean.is_empty() {
            "已收到。".to_string()
        } else {
            clean
        },
        thinking,
    }
}

fn parse_openai_reply(body: &Value) -> LlmReply {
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
                if let Some(s) = part.as_str() {
                    Some(s)
                } else if part["type"].as_str() == Some("text") {
                    part["text"].as_str()
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("")
    } else {
        String::new()
    };

    let (clean, thinking) = split_thinking_and_content(&raw_text, structured_thinking);
    LlmReply {
        content: if clean.is_empty() {
            "已收到。".to_string()
        } else {
            clean
        },
        thinking,
    }
}

pub async fn probe_model(
    provider: &str,
    base_url: &str,
    model_name: &str,
    api_key: &str,
) -> ConnectivityTestResult {
    let url_trimmed = base_url.trim().trim_end_matches('/');
    let model_trimmed = model_name.trim();
    let key_trimmed = api_key.trim();

    if url_trimmed.is_empty() || model_trimmed.is_empty() {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: 0,
            message: "请先填写完整的模型接口地址和模型名称。".into(),
            fix_hint: None,
        };
    }
    if key_trimmed.is_empty() {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: 0,
            message: "尚未填入 API Key，请粘贴后再点击一键检测。".into(),
            fix_hint: Some("密钥仅保存在本机配置文件，不会上传或暴露在前端存储中。".into()),
        };
    }

    let client = match build_http_client(15) {
        Ok(c) => c,
        Err(msg) => {
            return ConnectivityTestResult {
                ok: false,
                latency_ms: 0,
                message: msg,
                fix_hint: None,
            }
        }
    };

    let started = Instant::now();
    let res = if provider == "anthropic" {
        let endpoint = if url_trimmed.ends_with("/messages") {
            url_trimmed.to_string()
        } else if url_trimmed.ends_with("/v1") {
            format!("{url_trimmed}/messages")
        } else {
            format!("{url_trimmed}/v1/messages")
        };
        client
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
        let endpoint = if url_trimmed.ends_with("/chat/completions") {
            url_trimmed.to_string()
        } else {
            format!("{url_trimmed}/chat/completions")
        };
        client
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
                ConnectivityTestResult {
                    ok: true,
                    latency_ms,
                    message: format!("模型 {model_trimmed} 握手成功"),
                    fix_hint: None,
                }
            } else if status.as_u16() == 401 || status.as_u16() == 403 {
                ConnectivityTestResult {
                    ok: false,
                    latency_ms,
                    message: "大模型服务拒绝了当前密钥，请检查 API Key 是否完整有效或余额充足。".into(),
                    fix_hint: Some("核对服务商控制台的密钥权限后重新粘贴。".into()),
                }
            } else if status.as_u16() == 404 {
                ConnectivityTestResult {
                    ok: false,
                    latency_ms,
                    message: "接口地址或模型名称不存在，请核对 Base URL 与 Model 名称。".into(),
                    fix_hint: Some("OpenAI 兼容接口通常以 /v1 结尾。".into()),
                }
            } else {
                ConnectivityTestResult {
                    ok: false,
                    latency_ms,
                    message: format!("大模型接口暂时不可用（状态码 {}），请稍后重试。", status.as_u16()),
                    fix_hint: Some("检查当前网络代理或服务商配额状态。".into()),
                }
            }
        }
        Err(_) => ConnectivityTestResult {
            ok: false,
            latency_ms,
            message: "无法连接到大模型接口，请检查本机网络、代理设置或 Base URL 拼写。".into(),
            fix_hint: Some("确认当前网络可以正常访问目标 API 域名。".into()),
        },
    }
}

pub async fn chat_with_supervisor(
    cfg: &StoredConfig,
    history: &[ChatMessage],
    current_user_msg_id: Option<&str>,
    user_input: &str,
    live_context: &str,
) -> Result<LlmReply, String> {
    let key = cfg.model.api_key.trim();
    if key.is_empty() {
        return Err("尚未配置主控大模型 API Key，请先在「设置 → 大模型」填入并检测通过。".into());
    }

    let client = build_http_client(60)?;
    let url_trimmed = cfg.model.base_url.trim().trim_end_matches('/');
    let model = cfg.model.model_name.trim();

    let recent = build_conversation_messages(history, current_user_msg_id, user_input);
    let sys_prompt = format!("{SUPERVISOR_SYSTEM_PROMPT}\n\n当前本机实时状态：\n{live_context}");

    if cfg.model.provider == "anthropic" {
        let endpoint = if url_trimmed.ends_with("/messages") {
            url_trimmed.to_string()
        } else if url_trimmed.ends_with("/v1") {
            format!("{url_trimmed}/messages")
        } else {
            format!("{url_trimmed}/v1/messages")
        };

        let resp = client
            .post(&endpoint)
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": model,
                "max_tokens": 1536,
                "system": sys_prompt,
                "messages": recent
            }))
            .send()
            .await
            .map_err(|_| "连接大模型超时或网络不可达，请检查网络或代理设置。".to_string())?;

        if !resp.status().is_success() {
            return Err("大模型鉴权失败或配额不足，请打开设置检查 API Key。".into());
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|_| "大模型响应格式异常，请稍后重试。".to_string())?;
        Ok(parse_anthropic_reply(&body))
    } else {
        let endpoint = if url_trimmed.ends_with("/chat/completions") {
            url_trimmed.to_string()
        } else {
            format!("{url_trimmed}/chat/completions")
        };

        let mut msgs = vec![json!({ "role": "system", "content": sys_prompt })];
        msgs.extend(recent);

        let resp = client
            .post(&endpoint)
            .bearer_auth(key)
            .json(&json!({
                "model": model,
                "messages": msgs
            }))
            .send()
            .await
            .map_err(|_| "连接大模型超时或网络不可达，请检查网络或代理设置。".to_string())?;

        if !resp.status().is_success() {
            return Err("大模型鉴权失败或配额不足，请打开设置检查 API Key。".into());
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|_| "大模型响应格式异常，请稍后重试。".to_string())?;
        Ok(parse_openai_reply(&body))
    }
}

/// Lightweight single-turn structured call used by the intent router.
pub async fn call_router_json(
    cfg: &StoredConfig,
    system_prompt: &str,
    user_payload: &str,
) -> Result<String, String> {
    let key = cfg.model.api_key.trim();
    if key.is_empty() {
        return Err("no_api_key".into());
    }

    let client = build_http_client(12)?;
    let url_trimmed = cfg.model.base_url.trim().trim_end_matches('/');
    let model = cfg.model.model_name.trim();

    if cfg.model.provider == "anthropic" {
        let endpoint = if url_trimmed.ends_with("/messages") {
            url_trimmed.to_string()
        } else if url_trimmed.ends_with("/v1") {
            format!("{url_trimmed}/messages")
        } else {
            format!("{url_trimmed}/v1/messages")
        };
        let resp = client
            .post(&endpoint)
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": model,
                "max_tokens": 256,
                "system": system_prompt,
                "messages": [{ "role": "user", "content": user_payload }]
            }))
            .send()
            .await
            .map_err(|e| format!("router_http_error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("router_status_{}", resp.status().as_u16()));
        }
        let body: Value = resp.json().await.map_err(|e| format!("router_json: {e}"))?;
        Ok(parse_anthropic_reply(&body).content)
    } else {
        let endpoint = if url_trimmed.ends_with("/chat/completions") {
            url_trimmed.to_string()
        } else {
            format!("{url_trimmed}/chat/completions")
        };
        let resp = client
            .post(&endpoint)
            .bearer_auth(key)
            .json(&json!({
                "model": model,
                "max_tokens": 256,
                "temperature": 0,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_payload }
                ]
            }))
            .send()
            .await
            .map_err(|e| format!("router_http_error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("router_status_{}", resp.status().as_u16()));
        }
        let body: Value = resp.json().await.map_err(|e| format!("router_json: {e}"))?;
        Ok(parse_openai_reply(&body).content)
    }
}

pub async fn probe_wecom(
    corp_id: &str,
    agent_id: &str,
    secret: &str,
    allowed_user_id: &str,
) -> ConnectivityTestResult {
    if corp_id.trim().is_empty() || agent_id.trim().is_empty() || allowed_user_id.trim().is_empty() {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: 0,
            message: "请先补全 CorpID、AgentId 与本人企微账号白名单。".into(),
            fix_hint: None,
        };
    }
    if secret.trim().is_empty() {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: 0,
            message: "尚未填写企业微信 Secret，补全后再发测试消息。".into(),
            fix_hint: None,
        };
    }

    let client = match build_http_client(12) {
        Ok(c) => c,
        Err(msg) => {
            return ConnectivityTestResult {
                ok: false,
                latency_ms: 0,
                message: msg,
                fix_hint: None,
            }
        }
    };

    let started = Instant::now();
    let token_res = client
        .get("https://qyapi.weixin.qq.com/cgi-bin/gettoken")
        .query(&[("corpid", corp_id.trim()), ("corpsecret", secret.trim())])
        .send()
        .await;

    let token_json: Value = match token_res {
        Ok(resp) => match resp.json().await {
            Ok(v) => v,
            Err(_) => {
                return ConnectivityTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    message: "企业微信接口返回格式异常，请稍后重试。".into(),
                    fix_hint: None,
                }
            }
        },
        Err(_) => {
            return ConnectivityTestResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                message: "无法访问企业微信服务器，请检查本机网络连通性。".into(),
                fix_hint: None,
            }
        }
    };

    let errcode = token_json["errcode"].as_i64().unwrap_or(-1);
    if errcode != 0 {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: "企业微信鉴权未通过，请核对 CorpID 与应用 Secret 是否正确。".into(),
            fix_hint: Some("确认企业微信后台已将本机出口 IP 加入可信 IP 或使用智能机器人模式。".into()),
        };
    }

    let access_token = token_json["access_token"].as_str().unwrap_or_default();
    let agent_num = agent_id.trim().parse::<i64>().unwrap_or(0);
    let send_res = client
        .post("https://qyapi.weixin.qq.com/cgi-bin/message/send")
        .query(&[("access_token", access_token)])
        .json(&json!({
            "touser": allowed_user_id.trim(),
            "msgtype": "text",
            "agentid": agent_num,
            "text": {
                "content": "ChaoBot 桌面端连通性测试成功，本人私聊控制通道已就绪。"
            }
        }))
        .send()
        .await;

    let latency_ms = started.elapsed().as_millis() as u64;
    match send_res {
        Ok(resp) => {
            let body: Value = resp.json().await.unwrap_or_default();
            if body["errcode"].as_i64() == Some(0) {
                ConnectivityTestResult {
                    ok: true,
                    latency_ms,
                    message: format!("已向 {} 发送测试消息，请在手机企微查收", allowed_user_id.trim()),
                    fix_hint: None,
                }
            } else {
                ConnectivityTestResult {
                    ok: false,
                    latency_ms,
                    message: "令牌已获取但测试消息发送失败，请检查 AgentId、本人 UserID 及应用可见范围。".into(),
                    fix_hint: Some("在企业微信应用后台确认该账号位于应用可见范围内。".into()),
                }
            }
        }
        Err(_) => ConnectivityTestResult {
            ok: false,
            latency_ms,
            message: "测试消息发送超时，请稍后重试。".into(),
            fix_hint: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_msg(id: &str, role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            id: id.into(),
            session_id: "chaobot".into(),
            role: role.into(),
            source: None,
            content: content.into(),
            thinking: None,
            created_at: "2026-12-25T00:00:00Z".into(),
            streaming: None,
            steps: None,
            dispatch_task_id: None,
            approval_id: None,
            error_card: None,
        }
    }

    #[test]
    fn does_not_duplicate_current_user_message() {
        let history = vec![
            mk_msg("u-1", "user", "失败了吗？"),
            mk_msg("a-1", "assistant", "<think>内部思考</think>是的，失败了。"),
            mk_msg("u-2", "user", "不用了"),
        ];
        let msgs = build_conversation_messages(&history, Some("u-2"), "不用了");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0], json!({ "role": "user", "content": "失败了吗？" }));
        assert_eq!(msgs[1], json!({ "role": "assistant", "content": "是的，失败了。" }));
        assert_eq!(msgs[2], json!({ "role": "user", "content": "不用了" }));
    }

    #[test]
    fn isolates_think_tags_and_reasoning_content() {
        let (clean, thinking) = split_thinking_and_content(
            "<think>Keep it short, 结论先行.</think>好，那就先放着。",
            None,
        );
        assert_eq!(clean, "好，那就先放着。");
        assert_eq!(thinking.as_deref(), Some("Keep it short, 结论先行."));

        let openai_body = json!({
            "choices": [{
                "message": {
                    "reasoning_content": "先确认用户意图",
                    "content": "当前没有运行中的会话。"
                }
            }]
        });
        let reply = parse_openai_reply(&openai_body);
        assert_eq!(reply.content, "当前没有运行中的会话。");
        assert_eq!(reply.thinking.as_deref(), Some("先确认用户意图"));

        let anthropic_body = json!({
            "content": [
                { "type": "thinking", "thinking": "The user asked about sessions." },
                { "type": "text", "text": "目前有 2 个 DSH 桌面端会话正在运行。" }
            ]
        });
        let a_reply = parse_anthropic_reply(&anthropic_body);
        assert_eq!(a_reply.content, "目前有 2 个 DSH 桌面端会话正在运行。");
        assert_eq!(a_reply.thinking.as_deref(), Some("The user asked about sessions."));
    }
}
