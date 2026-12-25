use crate::backend::models::{ChatMessage, ConnectivityTestResult, StoredConfig};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const SUPERVISOR_SYSTEM_PROMPT: &str = r#"你是 ChaoBot，运行在用户本机开发机上的 AI 工程主管，统筹本机的 Claude Code、Codex 与 DSH 三个编码 Worker。
回答要求：
1. 结论先行、简洁清晰、中文大白话，绝不输出冗长套话。
2. 当用户询问当前任务状态、架构建议或一般开发问题时直接给出高质量解答。
3. 提醒用户涉及 git push、删除文件/分支、合并分支、git reset --hard 等高风险操作时会自动触发审批拦截。"#;

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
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
    user_input: &str,
    task_summary: &str,
) -> Result<String, String> {
    let key = cfg.model.api_key.trim();
    if key.is_empty() {
        return Err("尚未配置主控大模型 API Key，请先在「设置 → 大模型」填入并检测通过。".into());
    }

    let client = build_http_client(45)?;
    let url_trimmed = cfg.model.base_url.trim().trim_end_matches('/');
    let model = cfg.model.model_name.trim();

    let mut recent: Vec<Value> = Vec::new();
    let tail_start = history.len().saturating_sub(8);
    for msg in &history[tail_start..] {
        if msg.role == "user" || msg.role == "assistant" {
            if !msg.content.trim().is_empty() {
                recent.push(json!({ "role": msg.role, "content": msg.content }));
            }
        }
    }
    recent.push(json!({ "role": "user", "content": user_input }));

    let sys_prompt = format!("{SUPERVISOR_SYSTEM_PROMPT}\n\n当前本机任务摘要：\n{task_summary}");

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
                "max_tokens": 1024,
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
        let text = body["content"][0]["text"]
            .as_str()
            .unwrap_or("已收到指令。")
            .to_string();
        Ok(text)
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
        let text = body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("已收到指令。")
            .to_string();
        Ok(text)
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
