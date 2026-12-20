//! The bot's own small model: a translator, not an executor.
//!
//! Input side: user language -> one structured routing command. The model
//! may only *pick* a workspace/session id from the candidate list the
//! bridge sends; [`validate_model_command`] rejects anything else, and
//! low confidence becomes a numbered confirmation instead of a switch.
//! Output side: replies are humanized in the bot's voice by default
//! (de-AI flavour, compressed), but only when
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
use crate::gateway::routing::{sanitize_task, ModelRef, RouteDecision, SessionRef, WorkspaceRef};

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
    pub model_id: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    /// 1-based index chosen from the active pending confirmation list.
    #[serde(default)]
    pub candidate_index: Option<usize>,
    #[serde(default)]
    pub confidence: f64,
    /// Echo of the user's sentence; the bridge always keeps its own copy
    /// and never trusts this field for task delivery.
    #[serde(default)]
    pub original_text: Option<String>,
}

/// One numbered item currently waiting for the user's pick (sent to the
/// small model only when a confirmation list is active).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingCandidateRef {
    pub index: usize,
    pub kind: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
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
    models: &[ModelRef],
    pending_candidates: &[PendingCandidateRef],
    min_confidence: f64,
) -> Result<RouteDecision, String> {
    // The translator only classifies; a bare option word it echoes
    // back as "task" is not work and must never reach DSH.
    let task = sanitize_task(command.task.clone());
    let confident = command.confidence.is_finite() && command.confidence >= min_confidence;
    match command.intent.trim() {
        "passthrough" => Ok(RouteDecision::Passthrough),
        "list_capabilities" => Ok(RouteDecision::ListCapabilities),
        "query_current" => Ok(RouteDecision::QueryCurrent),
        "search_sessions" => {
            let query = task.ok_or_else(|| "模型没有给出搜索关键词".to_string())?;
            Ok(RouteDecision::SearchSessions { query })
        }
        "stop_current" => Ok(RouteDecision::StopCurrent),
        "compact_current" => Ok(RouteDecision::CompactCurrent),
        "list_workspaces" => Ok(RouteDecision::ListWorkspaces),
        "list_sessions" => Ok(RouteDecision::ListSessions),
        "list_models" => Ok(RouteDecision::ListModels),
        "list_efforts" => Ok(RouteDecision::ListEfforts),
        "list_running" => Ok(RouteDecision::ListRunning),
        "new_session" => Ok(RouteDecision::NewSession { task }),
        "switch_model" => {
            let wanted = command
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "模型没有给出 modelId".to_string())?;
            let model = models
                .iter()
                .find(|m| {
                    m.key.eq_ignore_ascii_case(wanted)
                        || m.model.eq_ignore_ascii_case(wanted)
                        || m.name.eq_ignore_ascii_case(wanted)
                })
                .cloned()
                .ok_or_else(|| format!("模型给出的执行模型不在候选列表里: {wanted}"))?;
            Ok(RouteDecision::SwitchModel { model })
        }
        "select_candidate" => {
            if pending_candidates.is_empty() {
                return Err("当前没有待确认列表，不能选择编号".to_string());
            }
            let idx = command
                .candidate_index
                .ok_or_else(|| "模型没有给出 candidateIndex".to_string())?;
            if idx < 1 || idx > pending_candidates.len() {
                return Err(format!("模型给出的编号超出范围: {idx}"));
            }
            if !confident {
                return Err("模型对待选编号的置信度不足".to_string());
            }
            Ok(RouteDecision::SelectCandidate { index: idx - 1 })
        }
        "cancel_pending" => {
            if pending_candidates.is_empty() {
                return Err("当前没有待确认列表可取消".to_string());
            }
            Ok(RouteDecision::CancelPending)
        }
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
    parse_model_reply_with_pending(content, workspaces, sessions, &[], min_confidence)
}

/// Parse + validate one raw model reply with optional models and active pending list.
pub fn parse_model_reply_with_pending(
    content: &str,
    workspaces: &[WorkspaceRef],
    sessions: &[SessionRef],
    pending_candidates: &[PendingCandidateRef],
    min_confidence: f64,
) -> Result<RouteDecision, String> {
    parse_model_reply_with_context(content, workspaces, sessions, &[], pending_candidates, min_confidence)
}

/// Parse + validate one raw model reply with full bridge candidate context.
pub fn parse_model_reply_with_context(
    content: &str,
    workspaces: &[WorkspaceRef],
    sessions: &[SessionRef],
    models: &[ModelRef],
    pending_candidates: &[PendingCandidateRef],
    min_confidence: f64,
) -> Result<RouteDecision, String> {
    let value = extract_json_object(content).ok_or_else(|| "模型回复不是 JSON".to_string())?;
    let command: ModelCommand =
        serde_json::from_value(value).map_err(|e| format!("模型命令字段不合格: {e}"))?;
    validate_model_command(&command, workspaces, sessions, models, pending_candidates, min_confidence)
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
    if trimmed.is_empty() || trimmed.chars().count() > 8000 {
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

/// Critical fragments that must not be smoothed away: negations,
/// failures, warnings, pending user actions — the "hidden" info a
/// casual rewrite tends to drop.
pub fn critical_fragments(text: &str) -> Vec<String> {
    const MARKERS: &[&str] = &[
        "失败", "错误", "报错", "警告", "注意", "风险", "无法", "不能", "不要", "未完成",
        "没通过", "待确认", "需要你", "请确认", "超时", "拒绝", "跳过", "回滚", "未验证",
    ];
    let mut out: Vec<String> = Vec::new();
    for frag in text.split(['。', '；', '\n']) {
        let frag = frag.trim().trim_start_matches(['-', '*', ' ']);
        if frag.chars().count() >= 4
            && frag.chars().count() <= 90
            && MARKERS.iter().any(|m| frag.contains(m))
            && !out.iter().any(|x| x == frag)
        {
            out.push(frag.to_string());
        }
        if out.len() >= 12 {
            break;
        }
    }
    out
}

/// Fenced code blocks, which must survive polishing byte-for-byte.
pub fn code_blocks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        match after.find("```") {
            Some(end) => {
                out.push(after[..end].to_string());
                rest = &after[end + 3..];
            }
            None => break,
        }
    }
    out
}

/// Fact checklist handed to the polisher and re-verified after:
/// fact tokens + critical fragments.
pub fn fact_checklist(text: &str) -> Vec<String> {
    let mut items = fact_tokens(text);
    for frag in critical_fragments(text) {
        if !items.iter().any(|x| x == &frag) {
            items.push(frag);
        }
    }
    items
}

/// Accepted only if every fact token, every critical marker and
/// every code block survives. Anything less -> verbatim original.
pub fn polish_is_faithful(original: &str, polished: &str) -> bool {
    let polished = polished.trim();
    if polished.is_empty() {
        return false;
    }
    if !fact_tokens(original).iter().all(|t| polished.contains(t.as_str())) {
        return false;
    }
    if !code_blocks(original).iter().all(|b| polished.contains(b.trim())) {
        return false;
    }
    // Each critical fragment's marker must still be present so a
    // failure/warning/pending item cannot be polished away.
    critical_fragments(original).iter().all(|frag| {
        ["失败", "错误", "报错", "警告", "注意", "风险", "无法", "不能", "不要", "未完成",
         "没通过", "待确认", "需要你", "请确认", "超时", "拒绝", "跳过", "回滚", "未验证"]
            .iter()
            .filter(|m| frag.contains(**m))
            .all(|m| polished.contains(m))
    })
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
    /// (workspace/session names only — no code, no secrets). When a numbered
    /// confirmation list is waiting, `pending_candidates` lets the model
    /// resolve natural replies like "我要最后一个" or "切到刚才那个 tmp".
    pub async fn translate_input(
        &self,
        original_text: &str,
        workspaces: &[WorkspaceRef],
        sessions: &[SessionRef],
        models: &[ModelRef],
        pending_candidates: &[PendingCandidateRef],
        current_summary: &str,
        habits: &str,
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
        let model_list: Vec<Value> = models
            .iter()
            .take(30)
            .map(|m| json!({ "id": m.key, "name": m.name }))
            .collect();
        let system = "你是企业微信机器人自己的语义理解与路由模型，只负责把用户的话翻译成结构化控制命令，不执行任务。\
只输出一个 JSON 对象，不要解释。字段：intent（list_capabilities/query_current/search_sessions/stop_current/compact_current/list_workspaces/list_sessions/list_models/list_efforts/list_running/switch_workspace/switch_session/switch_model/new_session/switch_and_task/select_candidate/cancel_pending/passthrough）、workspaceId、sessionId、modelId、candidateIndex（1-based 整数）、task、confidence（0到1）、originalText。\
规则：\
1) workspaceId/sessionId/modelId 只能从候选列表里选，不要编造 id；允许容错大小写、缺下划线/短横线或简称（如 DSHTMP 对应 dsh_tmp）。\
2) 当 pendingCandidates 非空且用户在选其中一项（编号、序数、“最后一个”、简称、确认词），用 select_candidate 并填 candidateIndex；如果用户要放弃本次切换/确认，用 cancel_pending；如果用户换了新话题或发了新任务，按新意图或 passthrough 处理。\
3) 问有哪些功能/你能做什么/帮助用 list_capabilities；搜索历史会话用 search_sessions 并把关键词填 task；停止当前任务用 stop_current；压缩上下文用 compact_current。问当前在哪个工作目录/项目/工作区/会话/用什么模型用 query_current；列出/查看所有工作项目/工作目录/工作区用 list_workspaces；列出某个或当前项目下的所有会话/对话用 list_sessions；列出/询问有哪些可选或可用的模型用 list_models；问模型强度/思考强度/强度有哪些/effort 用 list_efforts；问哪些任务在跑/正在执行的会话/任务起了没用 list_running；要求切换执行模型用 switch_model 并填 modelId。这些控制面查询绝不能用 passthrough。\
4) 切换工作区/会话并带任务时 intent 用 switch_and_task，task 只写切换之后要做的事，保留原意。\
5) 普通任务/问答/改代码/查 bug/编译测试等具体工作用 passthrough；拿不准是不是切换时用 passthrough 并降低 confidence。\
6) userHabits 是用户操作习惯（常用说法→意图、常选项目/模型/强度），只辅助理解通俗说法；当前明确指令与习惯冲突时以当前指令为准；习惯本身绝不触发执行，切换/分发仍走确认。";
        let user = json!({
            "originalText": original_text,
            "current": current_summary,
            "workspaces": workspace_list,
            "sessions": session_list,
            "models": model_list,
            "pendingCandidates": pending_candidates,
            "userHabits": habits,
        })
        .to_string();
        let content = self.chat(system, &user, 400).await?;
        parse_model_reply_with_context(
            &content,
            workspaces,
            sessions,
            models,
            pending_candidates,
            self.config.clamped_min_confidence(),
        )
    }

    /// Humanize a final reply in the bot's voice: extract the fact
    /// checklist first, restate like a person chatting (short =
    /// light touch, long = compress), then verify every fact
    /// survived; otherwise return the verbatim original.
    pub async fn polish_output(&self, original: &str, persona: &str) -> String {
        if !self.polish_enabled() || !should_polish(original) {
            return original.to_string();
        }
        let long = original.chars().count() > 600;
        let system = "你是这个 bot 本人，正在企业微信里把编程工具 DSH 的执行结果转述给主人。\
目标：去 AI 味，像真人聊天，带你的人设口吻。回复简短有力度：第一句说清结果，之后分块短句说干了啥、还剩啥；后台做了很多也不堆解释。\
硬约束（违反任何一条都不行）：\
1) factChecklist 里的每一项都必须保留，路径、数字、报错、代码、测试结果、退出码原样，一个字不改；代码块整块原样保留。\
2) 不曲解、不遗漏重要或隐藏信息：失败、警告、未完成、待确认、需要主人决定的事必须明说，不许美化成成功。\
3) 不添加原文没有的事实，不承诺原文没承诺的事。\
4) 禁用 AI 腔套话：不要用“综上所述/值得注意的是/总的来说/希望对你有帮助/如有需要”这类话；不要分点列一二三，除非原文就是清单。\
短回复只轻润色、别扩写；长回复压缩成结论加两三块短句，关键细节不丢。只输出转述后的消息本身。";
        let user = json!({
            "persona": persona,
            "mode": if long { "long: compress, keep key details" } else { "short: light touch only" },
            "factChecklist": fact_checklist(original),
            "original": original,
        })
        .to_string();
        match self.chat(system, &user, if long { 1200 } else { 600 }).await {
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
                message,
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
    fn select_candidate_and_cancel_validation() {
        let pending = vec![
            PendingCandidateRef {
                index: 1,
                kind: "workspace".into(),
                label: "dsh-bot".into(),
                detail: Some(r"E:\dsh-bot".into()),
            },
            PendingCandidateRef {
                index: 2,
                kind: "workspace".into(),
                label: "dsh_tmp".into(),
                detail: Some(r"E:\dsh_tmp".into()),
            },
        ];
        let picked = parse_model_reply_with_pending(
            r#"{"intent":"select_candidate","candidateIndex":2,"confidence":0.95}"#,
            &workspaces(),
            &[],
            &pending,
            0.72,
        )
        .unwrap();
        assert_eq!(picked, RouteDecision::SelectCandidate { index: 1 });

        assert!(parse_model_reply_with_pending(
            r#"{"intent":"select_candidate","candidateIndex":9,"confidence":0.99}"#,
            &workspaces(),
            &[],
            &pending,
            0.72,
        )
        .is_err());

        assert!(parse_model_reply_with_pending(
            r#"{"intent":"select_candidate","candidateIndex":1,"confidence":0.99}"#,
            &workspaces(),
            &[],
            &[],
            0.72,
        )
        .is_err());

        let cancel = parse_model_reply_with_pending(
            r#"{"intent":"cancel_pending","confidence":0.9}"#,
            &workspaces(),
            &[],
            &pending,
            0.72,
        )
        .unwrap();
        assert_eq!(cancel, RouteDecision::CancelPending);
    }

    #[test]
    fn list_and_switch_model_validation() {
        let models = vec![
            ModelRef::new("deepseek".into(), "deepseek-chat".into(), "DeepSeek Chat".into()),
            ModelRef::new("openai".into(), "gpt-4o".into(), "GPT-4o".into()),
        ];
        assert_eq!(
            parse_model_reply_with_context(
                r#"{"intent":"list_models","confidence":0.95}"#,
                &workspaces(),
                &[],
                &models,
                &[],
                0.72,
            )
            .unwrap(),
            RouteDecision::ListModels
        );
        match parse_model_reply_with_context(
            r#"{"intent":"switch_model","modelId":"openai/gpt-4o","confidence":0.9}"#,
            &workspaces(),
            &[],
            &models,
            &[],
            0.72,
        )
        .unwrap()
        {
            RouteDecision::SwitchModel { model } => assert_eq!(model.key, "openai/gpt-4o"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(parse_model_reply_with_context(
            r#"{"intent":"switch_model","modelId":"fake/model","confidence":0.99}"#,
            &workspaces(),
            &[],
            &models,
            &[],
            0.72,
        )
        .is_err());
    }

    #[test]
    fn polish_keeps_facts() {
        let original = "改好了 `src/main.rs`，测试 42 passed，退出码 0";
        assert!(polish_is_faithful(original, "已完成：`src/main.rs` 修改完毕，42 passed，退出码 0。"));
        assert!(!polish_is_faithful(original, "已完成，测试都通过了。"));
        // Code blocks may be humanized around, but must survive verbatim.
        assert!(should_polish("改好了\n```rust\nfn main() {}\n```"));
        assert!(polish_is_faithful(
            "改好了\n```rust\nfn main() {}\n```",
            "好啦，改完了：\n```rust\nfn main() {}\n```"
        ));
        assert!(!polish_is_faithful(
            "改好了\n```rust\nfn main() {}\n```",
            "好啦，改完了，代码就不贴了"
        ));
        // Critical info cannot be polished away.
        assert!(!polish_is_faithful(
            "测试 42 passed，但部署失败，需要你确认是否回滚。",
            "测试 42 passed，都搞定啦"
        ));
        assert!(polish_is_faithful(
            "测试 42 passed，但部署失败，需要你确认是否回滚。",
            "测试 42 passed，不过部署失败了，要不要回滚需要你确认一下"
        ));
        assert!(!fact_checklist("部署失败，需要你确认").is_empty());
        assert!(should_polish("任务完成了，结果在报告里。"));
    }
}
