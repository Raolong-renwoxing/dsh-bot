//! The bot's own small model: a translator, not an executor.
//!
//! Input side: user language -> one structured routing command. The model
//! may only *pick* a workspace/session id from the candidate list the
//! bridge sends; [`validate_model_command`] rejects anything else, and
//! low confidence becomes a numbered confirmation instead of a switch.
//! Output side: the harness result -> a polished reply, but only when
//! every fact token (paths, numbers, `code`, error text) survives
//! verbatim; otherwise the original is sent unchanged.
//!
//! Data minimization: the API sees the user's sentence, candidate
//! id+name pairs and a one-line binding summary — never code, diffs,
//! logs or secrets. Any failure (unconfigured, timeout, rate limit,
//! malformed JSON) returns `Err`/original and the caller falls back to
//! the deterministic rule router. The provider is any OpenAI-compatible
//! chat-completions endpoint; nothing here is tied to one vendor.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::TranslatorConfig;
use crate::gateway::routing::{RouteDecision, SessionRef, WorkspaceRef};

/// Structured command the model must return. Unknown fields are ignored;
/// missing/invalid fields fail validation and trigger rule fallback.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCommand {
    pub intent: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub confidence: f64,
    /// Echo of the user's sentence; the bridge always keeps its own copy
    /// and never trusts this field for task delivery.
    #[serde(default)]
    pub original_text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslatorTestResult {
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Join a user-supplied base URL into a chat-completions endpoint.
/// Accepts a service root, a `/v1` root, or the full endpoint.
pub fn chat_completions_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

/// Pull the first JSON object out of a model reply that may be wrapped in
/// prose or a code fence.
pub fn extract_json_object(content: &str) -> Option<Value> {
    let trimmed = content.trim();
    let unfenced = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|s| s.trim().trim_end_matches("```").trim())
        .unwrap_or(trimmed);
    if let Ok(value) = serde_json::from_str::<Value>(unfenced) {
        return Some(value);
    }
    let start = unfenced.find('{')?;
    let end = unfenced.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&unfenced[start..=end]).ok()
}

/// Validate a model-proposed command into a bridge decision.
///
/// Rules are the referee: target ids must exist in the candidate lists,
/// the task text is taken from the model only as the *remainder* of the
/// user's sentence (the caller keeps `original_text`), and a switch
/// below `min_confidence` becomes a confirmation, never an action.
pub fn validate_model_command(
    command: &ModelCommand,
    workspaces: &[WorkspaceRef],
    sessions: &[SessionRef],
    min_confidence: f64,
) -> Result<RouteDecision, String> {
    let task = command
        .task
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    let confident = command.confidence.is_finite() && command.confidence >= min_confidence;
    match command.intent.trim() {
        "passthrough" => Ok(RouteDecision::Passthrough),
        "query_current" => Ok(RouteDecision::QueryCurrent),
        "list_workspaces" => Ok(RouteDecision::ListWorkspaces),
        "list_sessions" => Ok(RouteDecision::ListSessions),
        "new_session" => Ok(RouteDecision::NewSession { task }),
        "switch_workspace" | "switch_and_task" => {
            let wanted = command
                .workspace_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "模型没有给出工作区 id".to_string())?;
            let workspace = workspaces
                .iter()
                .find(|w| w.key == wanted || w.id.as_deref() == Some(wanted))
                .cloned()
                .ok_or_else(|| format!("模型给出的工作区不在候选列表里: {wanted}"))?;
            if confident {
                Ok(RouteDecision::SwitchWorkspace { workspace, task })
            } else {
                Ok(RouteDecision::ConfirmWorkspace { workspace, task })
            }
        }
        "switch_session" => {
            let wanted = command
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "模型没有给出会话 id".to_string())?;
            let session = sessions
                .iter()
                .find(|s| s.id == wanted)
                .cloned()
                .ok_or_else(|| format!("模型给出的会话不在候选列表里: {wanted}"))?;
            if confident {
                Ok(RouteDecision::SwitchSession { session, task })
            } else {
                Ok(RouteDecision::ConfirmSession { session, task })
            }
        }
        other => Err(format!("模型返回了未知意图: {other}")),
    }
}

/// Parse + validate one raw model reply. Any problem is an `Err`, which
/// the caller treats as "fall back to rules", never as a user error.
pub fn parse_model_reply(
    content: &str,
    workspaces: &[WorkspaceRef],
    sessions: &[SessionRef],
    min_confidence: f64,
) -> Result<RouteDecision, String> {
    let value = extract_json_object(content).ok_or_else(|| "模型回复不是 JSON".to_string())?;
    let command: ModelCommand =
        serde_json::from_value(value).map_err(|e| format!("模型命令字段不合格: {e}"))?;
    validate_model_command(&command, workspaces, sessions, min_confidence)
}

/// Fact tokens that must survive output polishing byte-for-byte:
/// `backtick` spans, file paths, numbers with units, and error-ish words.
pub fn fact_tokens(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut push = |token: &str| {
        let token = token.trim().trim_matches(|c: char| matches!(c, '，' | ',' | '。' | '；' | ';' | '：' | ':'));
        let keep = token.chars().count() >= 2 || token.chars().all(|c| c.is_ascii_digit());
        if keep && !token.is_empty() && !tokens.iter().any(|t| t == token) {
            tokens.push(token.to_string());
        }
    };
    // Backtick spans.
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        match after.find('`') {
            Some(end) => {
                push(&after[..end]);
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    // Split on whitespace and CJK punctuation so a fact glued to Chinese
    // text ("`src/main.rs`，测试") is extracted as the bare path, not the
    // whole glued chunk.
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, '，' | '。' | '；' | '：' | '、')) {
        let w = word.trim_matches(|c: char| matches!(c, ',' | ';' | ':' | '（' | '）' | '(' | ')' | '“' | '”' | '`'));
        if w.contains('/') || w.contains('\\') {
            push(w);
        } else if w.chars().any(|c| c.is_ascii_digit()) {
            push(w);
        } else if ["error", "Error", "ERROR", "failed", "panic", "exit"].iter().any(|k| w.contains(k)) {
            push(w);
        }
    }
    tokens
}

/// Only plain final text is polished. Code, diffs, logs and long output
/// go to the user exactly as the harness produced them.
pub fn should_polish(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 4000 {
        return false;
    }
    if trimmed.contains("```") {
        return false;
    }
    let diff_lines = trimmed
        .lines()
        .filter(|l| {
            (l.starts_with('+') || l.starts_with('-') || l.starts_with("@@"))
                && !l.starts_with("---")
        })
        .count();
    if diff_lines >= 3 {
        return false;
    }
    // Log-like output: many timestamped / level-prefixed lines.
    let log_lines = trimmed
        .lines()
        .filter(|l| {
            let l = l.trim_start();
            l.starts_with("ERROR") || l.starts_with("WARN") || l.starts_with("INFO")
                || l.starts_with("DEBUG") || l.starts_with("Traceback")
        })
        .count();
    log_lines < 3
}

/// A polished reply is accepted only if every fact token is still there.
pub fn polish_is_faithful(original: &str, polished: &str) -> bool {
    let polished = polished.trim();
    if polished.is_empty() {
        return false;
    }
    fact_tokens(original).iter().all(|token| polished.contains(token.as_str()))
}

pub struct TranslatorClient {
    config: TranslatorConfig,
    http: reqwest::Client,
}

impl TranslatorClient {
    pub fn new(config: TranslatorConfig) -> Self {
        let timeout = Duration::from_millis(config.clamped_timeout_ms());
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { config, http }
    }

    pub fn is_ready(&self) -> bool {
        self.config.is_ready()
    }

    pub fn polish_enabled(&self) -> bool {
        self.config.is_ready() && self.config.polish_output
    }

    async fn chat(&self, system: &str, user: &str, max_tokens: u32) -> Result<String, String> {
        if !self.config.is_ready() {
            return Err("理解模型还没有配置好".to_string());
        }
        let url = chat_completions_url(&self.config.base_url);
        let body = json!({
            "model": self.config.model,
            "temperature": 0,
            "max_tokens": max_tokens,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ],
        });
        let response = self
            .http
            .post(&url)
            .bearer_auth(self.config.api_key.trim())
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    "理解模型响应超时，已自动改用规则匹配".to_string()
                } else {
                    "连不上理解模型服务，已自动改用规则匹配".to_string()
                }
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(match status.as_u16() {
                401 | 403 => "理解模型的 API Key 不对或没有权限，检查一下 Key 是否粘贴完整".to_string(),
                404 => "理解模型的接口地址或模型名不对，在高级选项里检查一下".to_string(),
                429 => "理解模型被限流了，稍后再试；这期间会自动改用规则匹配".to_string(),
                code => format!("理解模型服务返回了错误（{code}），已自动改用规则匹配"),
            });
        }
        let value: Value = response
            .json()
            .await
            .map_err(|_| "理解模型返回的内容看不懂，已自动改用规则匹配".to_string())?;
        value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "理解模型没有返回内容，已自动改用规则匹配".to_string())
    }

    /// Translate one user sentence into a validated routing decision.
    /// `current_summary` is a one-line description of the current binding
    /// (workspace/session names only — no code, no secrets).
    pub async fn translate_input(
        &self,
        original_text: &str,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        current_summary: &str,
    ) -> Result<RouteDecision, String> {
        let workspace_list: Vec<Value> = workspaces
            .iter()
            .map(|w| json!({ "id": w.key, "name": w.name }))
            .collect();
        let session_list: Vec<Value> = sessions
            .iter()
            .take(20)
            .map(|s| json!({ "id": s.id, "title": s.title }))
            .collect();
        let system = "你是企业微信机器人自己的理解模型，只负责把用户的话翻译成结构化命令，不执行任务。\
只输出一个 JSON 对象，不要解释。字段：intent（query_current/list_workspaces/list_sessions/switch_workspace/switch_session/new_session/switch_and_task/passthrough）、workspaceId、sessionId、task、confidence（0到1）、originalText。\
规则：workspaceId/sessionId 只能从候选列表里选，选不准就降低 confidence，不要编造 id；切换并带任务时 intent 用 switch_and_task，task 只写切换之后要做的事，不要改写任务原意；任务确定之前的主处理归桥层：列出/查看所有项目、工作项目、工作区用 list_workspaces，列出某个或当前项目下的所有会话/对话用 list_sessions，问当前在哪个项目/会话用 query_current，这三类绝不能用 passthrough。只有用户已经确定要开始或接管会话并执行具体任务（改代码、查 bug、写文件等）才用 passthrough 或 switch_and_task；拿不准是不是切换时用 passthrough 并降低 confidence。";
        let user = json!({
            "originalText": original_text,
            "current": current_summary,
            "workspaces": workspace_list,
            "sessions": session_list,
        })
        .to_string();
        let content = self.chat(system, &user, 400).await?;
        parse_model_reply(
            &content,
            workspaces,
            sessions,
            self.config.clamped_min_confidence(),
        )
    }

    /// Polish a final reply. Returns the original on any failure or when
    /// the polished text drops a fact token.
    pub async fn polish_output(&self, original: &str) -> String {
        if !self.polish_enabled() || !should_polish(original) {
            return original.to_string();
        }
        let system = "把执行结果整理成一句结论先行、简洁自然的中文回复。\
文件路径、数字、测试结果、报错、退出码、反引号里的内容必须原样保留，一个字都不能改；不要添加原文没有的事实；不要输出代码块。只输出整理后的回复。";
        match self.chat(system, original, 800).await {
            Ok(polished) if polish_is_faithful(original, &polished) => polished.trim().to_string(),
            _ => original.to_string(),
        }
    }

    /// One tiny round-trip for the settings UI "测试连接" button.
    pub async fn test_connection(&self) -> TranslatorTestResult {
        let started = Instant::now();
        match self.chat("只回复 OK", "ping", 8).await {
            Ok(_) => TranslatorTestResult {
                ok: true,
                message: format!(
                    "连接正常，{} 已响应，用时 {} 毫秒。理解模型已经能用了。",
                    self.config.model,
                    started.elapsed().as_millis()
                ),
                latency_ms: Some(started.elapsed().as_millis() as u64),
                model: Some(self.config.model.clone()),
            },
            Err(message) => TranslatorTestResult {
                ok: false,
                message: format!("没连通：{message}"),
                latency_ms: None,
                model: Some(self.config.model.clone()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspaces() -> Vec<WorkspaceRef> {
        vec![WorkspaceRef::new(Some("ws-camera".into()), "camera".into(), "/home/u/camera".into())]
    }

    #[test]
    fn endpoint_joining() {
        assert_eq!(chat_completions_url("https://api.example.com"), "https://api.example.com/v1/chat/completions");
        assert_eq!(chat_completions_url("https://api.example.com/v1/"), "https://api.example.com/v1/chat/completions");
        assert_eq!(
            chat_completions_url("https://api.example.com/v1/chat/completions"),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn model_reply_validation() {
        let ok = parse_model_reply(
            r#"{"intent":"switch_and_task","workspaceId":"ws-camera","task":"把 bug 修了","confidence":0.9,"originalText":"去 camera 把 bug 修了"}"#,
            &workspaces(),
            &[],
            0.72,
        )
        .unwrap();
        match ok {
            RouteDecision::SwitchWorkspace { task, .. } => {
                assert_eq!(task.as_deref(), Some("把 bug 修了"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn invented_id_and_bad_json_fall_back() {
        assert!(parse_model_reply(
            r#"{"intent":"switch_workspace","workspaceId":"ws-nope","confidence":0.99}"#,
            &workspaces(),
            &[],
            0.72,
        )
        .is_err());
        assert!(parse_model_reply("我觉得应该切到 camera", &workspaces(), &[], 0.72).is_err());
        assert!(parse_model_reply(r#"{"intent":"delete_everything","confidence":1}"#, &workspaces(), &[], 0.72).is_err());
    }

    #[test]
    fn low_confidence_asks_first() {
        let decision = parse_model_reply(
            "```json\n{\"intent\":\"switch_workspace\",\"workspaceId\":\"ws-camera\",\"confidence\":0.4}\n```",
            &workspaces(),
            &[],
            0.72,
        )
        .unwrap();
        assert!(matches!(decision, RouteDecision::ConfirmWorkspace { .. }));
    }

    #[test]
    fn polish_keeps_facts() {
        let original = "改好了 `src/main.rs`，测试 42 passed，退出码 0";
        assert!(polish_is_faithful(original, "已完成：`src/main.rs` 修改完毕，42 passed，退出码 0。"));
        assert!(!polish_is_faithful(original, "已完成，测试都通过了。"));
        assert!(!should_polish("```rust\nfn main() {}\n```"));
        assert!(should_polish("任务完成了，结果在报告里。"));
    }
}
