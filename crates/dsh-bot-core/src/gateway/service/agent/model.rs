use super::*;
use crate::config::is_loopback_url;
use crate::gateway::translator::{chat_completions_url, extract_json_object};
use reqwest::{Client, RequestBuilder};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Profile {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub key: String,
    pub headers: BTreeMap<String, String>,
    pub timeout: u64,
    pub budget: usize,
    pub tokens: usize,
    pub temperature: f32,
    pub stream: bool,
    pub tools: bool,
    pub active: bool,
}
impl Profile {
    pub(super) fn legacy(c: &TranslatorConfig) -> Self {
        Self {
            id: uid(),
            name: or(&c.provider, "原理解模型").into(),
            base_url: c.base_url.clone(),
            model: c.model.clone(),
            key: c.api_key.clone(),
            // The legacy translator only classified short requests. Agent turns can generate full plans.
            timeout: (c.timeout_ms / 1000).max(45),
            budget: 24000,
            tokens: 8192,
            temperature: 0.2,
            ..Default::default()
        }
    }
    fn view(&self) -> Value {
        let mut p = self.clone();
        p.key.clear();
        p.headers.clear();
        let mut v = json!(p);
        v["hasKey"] = json!(!self.key.is_empty());
        v["headerNames"] = json!(self.headers.keys().collect::<Vec<_>>());
        v
    }
    fn transport_error(&self, err: reqwest::Error, stage: &str) -> anyhow::Error {
        if err.is_timeout() {
            anyhow::anyhow!(
                "{stage}超时（单次请求上限 {} 秒），请重试或在主控 Agent 设置中调高超时",
                self.timeout.clamp(5, 180)
            )
        } else {
            anyhow::anyhow!("{stage}时连接中断，请检查网络或模型服务后重试")
        }
    }
    pub(super) fn client(&self) -> Result<Client> {
        let url = reqwest::Url::parse(&self.base_url)?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "请填写不含凭据的 HTTP(S) 接口地址"
        );
        let mut b = Client::builder()
            .timeout(Duration::from_secs(self.timeout.clamp(5, 180)))
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_url(&self.base_url) {
            b = b.no_proxy();
        }
        Ok(b.build()?)
    }
    pub(super) fn auth(&self, mut r: RequestBuilder) -> Result<RequestBuilder> {
        if !self.key.is_empty() {
            r = r.bearer_auth(&self.key);
        }
        for (k, v) in &self.headers {
            ensure!(
                !matches!(
                    k.to_lowercase().as_str(),
                    "host"
                        | "content-length"
                        | "connection"
                        | "transfer-encoding"
                        | "proxy-authorization"
                ),
                "不支持这个请求头"
            );
            r = r.header(k, v);
        }
        Ok(r)
    }
    pub(super) async fn complete(
        &self,
        messages: &[Value],
        tools: Option<&Value>,
        stream: bool,
    ) -> Result<Value> {
        if let Some(m) = self.complete_once(messages, tools, stream).await? {
            return Ok(m);
        }
        // Discard the entire truncated response, including seemingly valid tool calls.
        let mut retry = messages.to_vec();
        let system = retry
            .first_mut()
            .filter(|m| m["role"] == "system")
            .context("模型测试输出被截断")?;
        system["content"]=json!(format!("{}\n上一轮输出过长。请保留必要字段和验收依据，精简回复，避免重复上下文。调整方案时只提交变更字段。",system["content"].as_str().unwrap_or_default()));
        self.complete_once(&retry,tools,stream).await?.with_context(||format!("精简重试后模型仍返回截断标记。当前上限为 {} tokens，请提高输出上限或缩短上下文",self.tokens.clamp(256,16384)))
    }
    async fn complete_once(
        &self,
        messages: &[Value],
        tools: Option<&Value>,
        stream: bool,
    ) -> Result<Option<Value>> {
        let mut body = json!({"model":self.model,"messages":messages,
           "temperature":self.temperature,"max_tokens":self.tokens.clamp(256,16384),"stream":stream});
        if let Some(schema) = tools {
            body["tools"] = schema.clone();
        }
        let url = chat_completions_url(&self.base_url);
        let client = self.client()?;
        let mut res = self
            .auth(client.post(&url))?
            .json(&body)
            .send()
            .await
            .map_err(|e| self.transport_error(e, "等待模型响应"))?;
        if res.status() == 400 {
            body.as_object_mut().unwrap().remove("temperature");
            body["max_completion_tokens"] =
                body.as_object_mut().unwrap().remove("max_tokens").unwrap();
            res = self
                .auth(client.post(&url))?
                .json(&body)
                .send()
                .await
                .map_err(|e| self.transport_error(e, "等待模型响应"))?;
        }
        res = res.error_for_status().map_err(|e| e.without_url())?;
        let mut data = Vec::new();
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| self.transport_error(e, "读取模型回复"))?
        {
            ensure!(data.len() + chunk.len() < 4_000_000, "模型响应过长");
            data.extend_from_slice(&chunk);
        }
        let raw = String::from_utf8(data).context("模型响应不是有效的 UTF-8 文本")?;
        if stream && raw.lines().any(|s| s.starts_with("data:")) {
            let mut text = String::new();
            let mut done = false;
            for line in raw.lines().filter_map(|l| l.strip_prefix("data:")) {
                if line.trim() == "[DONE]" {
                    done = true;
                    break;
                }
                let item: Value = serde_json::from_str(line)?;
                let choice = &item["choices"][0];
                if choice["finish_reason"] == "length" {
                    return Ok(None);
                }
                done |= choice["finish_reason"] == "stop";
                text.push_str(choice["delta"]["content"].as_str().unwrap_or(""));
            }
            ensure!(done && !text.trim().is_empty(), "流式响应不完整");
            return Ok(Some(json!({"role":"assistant","content":text})));
        }
        let v: Value = serde_json::from_str(&raw).map_err(|e| {
            if e.is_eof() {
                anyhow::anyhow!("模型返回的 JSON 不完整，请重试")
            } else {
                anyhow::anyhow!("模型返回格式异常，请检查 Chat Completions 接口地址")
            }
        })?;
        let c = &v["choices"][0];
        if c["finish_reason"] == "length" {
            return Ok(None);
        }
        let mut m = c["message"].clone();
        ensure!(m.is_object(), "模型没有返回有效消息");
        m["role"] = json!("assistant");
        Ok(Some(m))
    }
    pub(super) async fn ask(&self, system: &str, input: Value) -> Result<Value> {
        let m = self
            .complete(
                &[
                    json!({"role":"system","content":system}),
                    json!({"role":"user","content":input.to_string()}),
                ],
                None,
                self.stream,
            )
            .await?;
        extract_json_object(m["content"].as_str().context("缺少验收结论")?)
            .context("模型没有返回有效验收结果")
    }

    async fn probe(&self, tools: bool, stream: bool) -> Result<()> {
        let schema = json!([{"type":"function","function":{"name":"ping","description":"Check the connection","parameters":{"type":"object","properties":{}}}}]);
        let prompt = if tools {
            "Call ping now."
        } else {
            "Reply with ok."
        };
        let m = self
            .complete(
                &[json!({"role":"user","content":prompt})],
                tools.then_some(&schema),
                stream,
            )
            .await?;
        if tools {
            ensure!(
                m["tool_calls"][0]["function"]["name"] == "ping",
                "未收到工具调用"
            )
        } else {
            ensure!(
                m["content"].as_str().is_some_and(|s| !s.trim().is_empty()),
                "响应为空"
            )
        }
        Ok(())
    }
}
impl AgentStore {
    fn profiles(&self) -> Result<Vec<Profile>> {
        Ok(serde_json::from_value(
            self.get("profiles")?.unwrap_or(json!([])),
        )?)
    }
    pub(super) fn model(&self) -> Option<Profile> {
        self.profiles().ok()?.into_iter().find(|p| p.active)
    }
}
impl GatewayService {
    pub async fn agent_models(&self, action: &str, input: Value) -> Result<Value> {
        let _guard = self.model_edit.lock().await;
        if action == "runtime" {
            let mode=input["mode"].as_str().unwrap_or(if input["native"]==true {"native"} else {"planner"});
            ensure!(matches!(mode,"rig"|"native"|"planner"),"请选择主聊天模式");
            ensure!(self.agent.native_turns.lock().unwrap().is_empty()
                && self.agent.activity.lock().unwrap().is_empty(), "请等待当前回复完成后再切换");
            self.agent.set("chat_mode", &json!(mode))?;
            self.notify_state_changed("task-updated");
            return Ok(json!(mode));
        }
        let mut profiles = self.agent.profiles()?;
        let mut p: Profile = serde_json::from_value(input.clone())?;
        let old = profiles.iter().find(|x| x.id == p.id).cloned();
        match action {
            "list" => (),
            "activate" | "disable" => {
                ensure!(action == "disable" || old.is_some(), "连接不存在");
                for item in &mut profiles {
                    item.active = action == "activate" && item.id == p.id;
                }
            }
            "delete" => profiles.retain(|x| x.id != p.id),
            "copy" => {
                let mut c = old.context("连接不存在")?;
                c.id = uid();
                c.active = false;
                c.name.push_str(" 副本");
                profiles.push(c);
            }
            "save" | "discover" | "test" => {
                p.base_url = crate::config::normalize_base_url(&p.base_url);
                p.model = p.model.trim().to_owned();
                if let Some(prev) = old {
                    p.active = prev.active;
                    if prev.base_url == p.base_url {
                        if p.key.is_empty() && input["clearKey"] != true {
                            p.key = prev.key;
                        }
                        if input["replaceHeaders"] != true {
                            p.headers = prev.headers;
                        }
                    }
                } else {
                    p.id = uid();
                    p.active = false;
                }
                let client = p.client()?;
                if action == "discover" {
                    let endpoint = chat_completions_url(&p.base_url);
                    let url = format!("{}/models", endpoint.trim_end_matches("/chat/completions"));
                    let v: Value = p
                        .auth(client.get(url))?
                        .send()
                        .await?
                        .error_for_status()?
                        .json()
                        .await?;
                    return Ok(json!(v["data"]
                        .as_array()
                        .context("模型列表不可用，请手填模型 ID")?
                        .iter()
                        .filter_map(|m| m["id"].as_str())
                        .collect::<Vec<_>>()));
                }
                ensure!(!p.model.is_empty(), "请填写模型 ID");
                if action == "test" {
                    let (plain, stream, tools) = tokio::join!(
                        p.probe(false, false),
                        p.probe(false, true),
                        p.probe(true, false)
                    );
                    return Ok(
                        json!({"chat":plain.is_ok(),"stream":stream.is_ok(),"tools":tools.is_ok(),"error":plain.err().map(|e|e.to_string())}),
                    );
                }
                ensure!(!p.name.trim().is_empty(), "请填写连接名称");
                profiles.retain(|x| x.id != p.id);
                profiles.push(p);
            }
            _ => bail!("未知连接操作"),
        }
        if action != "list" {
            self.agent.set("profiles", &json!(profiles))?;
            self.notify_state_changed("agent-models");
        }
        Ok(json!(profiles
            .iter()
            .map(Profile::view)
            .collect::<Vec<_>>()))
    }
}
