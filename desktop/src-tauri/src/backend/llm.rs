//! Supervisor LLM gateway powered by the trimmed ZeroClaw core
//! (`zeroclaw-providers`, `zeroclaw-memory`, `zeroclaw-session`, `zeroclaw-api`)
//! with full native tool calling for DSH control, WeCom file delivery, long-term memory, and session search.

use crate::backend::models::{ChatMessage, ConnectivityTestResult, ExecutionStep, StoredConfig};
use crate::backend::server::execute_supervisor_tool;
use crate::backend::state::BackendState;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use zeroclaw_api::{ChatMessage as CoreMessage, ChatRequest, ModelProvider, ToolSpec};
use zeroclaw_providers::{HttpModelProvider, ProviderConfig, ReliableProvider};
use zeroclaw_session::{build_context_window, maybe_compact_session, CompactionOutcome, SessionStore};

pub use zeroclaw_api::split_thinking_and_content;

const SUPERVISOR_SYSTEM_PROMPT: &str = r#"你是 ChaoBot，运行在用户本机开发机上的 AI 主管家（基于精简 ZeroClaw 底座），核心职责是让用户在桌面端或企业微信里全程通过自然语言直接操控本机 DSH 桌面端（DeepSeek Harness Desktop）。

你手头直接配备了完整的实时可执行工具（当 DSH 桌面端已连接时，绝不要说“改不了 DSH 模型/权限配置”或“只能查状态”）：
1. `dsh_list_workspaces`：查询默认工作目录、已同步工作区与会话所在目录。
2. `dsh_list_sessions`：查询 DSH 会话列表，支持按 `workspace` 目录过滤与 `running_only` 过滤。
3. `dsh_read_session`：读取指定 DSH 会话或历史任务的真实对话正文。
4. `dsh_list_options`：实时拉取 DSH 当前全部可选模型 ID、推理强度、文件权限预设（read-only / workspace-write / danger-full-access / auto）和智能体团队开关。
5. `dsh_configure_session`：直接修改目标 DSH 会话的模型、推理强度、文件权限或智能体团队开关。
6. `dsh_dispatch_or_resume`：润色指令并真正向 DSH 派发新任务或续跑已有会话（可同时指定目录、会话、模型、推理强度、权限、智能体团队，以及 `deliver_files_to_wecom` 让 ChaoBot 原生回传产出文件到企微）。
7. `wecom_send_file`：把本机已有文件原生上传并发送到当前企业微信会话。
8. `memory_store` / `memory_recall` / `session_search`：ZeroClaw 长期记忆与历史对话全文检索。

关键执行原则：
- 当用户提到模糊或语音转文字错字的模型名（如“HY4.1worker布那个”），先调用 `dsh_list_options` 查看真实模型清单（例如 `workbuddy-ai/hy4.1-flash`），能唯一定位就直接执行修改或派单，不要让用户去点设置页面。
- 当用户在多轮对话中发出简短补充（例如上一轮问到工作区或配置，这一轮只回复“WANGZI”或“发吧”），必须结合对话历史直接调用对应的 DSH 工具落地执行，不要只口头答应。
- 严格防幻觉：只有在本轮真正调用了对应工具并收到成功结果后，才能告诉用户“已修改/已派发/已续跑/已发送”；绝不要在未调用工具的情况下编造已执行。
- 结论先行、简洁清晰、中文大白话，正文绝不输出内部思考过程。"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmReply {
    pub content: String,
    pub intercepted: bool,
    pub thinking: Option<String>,
    pub dispatched_task_ids: Vec<String>,
    pub outbound_files: Vec<PathBuf>,
}

pub fn build_provider(cfg: &StoredConfig, timeout_secs: u64) -> Result<Arc<dyn ModelProvider>, String> {
    let http = HttpModelProvider::new(ProviderConfig {
        provider: cfg.model.provider.clone(),
        base_url: cfg.model.base_url.clone(),
        model_name: cfg.model.model_name.clone(),
        api_key: cfg.model.api_key.clone(),
        timeout_secs,
    })
    .map_err(|e| e.to_string())?;
    Ok(Arc::new(ReliableProvider::new(Arc::new(http), 1)))
}

pub async fn probe_model(
    provider: &str,
    base_url: &str,
    model_name: &str,
    api_key: &str,
) -> ConnectivityTestResult {
    let Ok(http) = HttpModelProvider::new(ProviderConfig {
        provider: provider.into(),
        base_url: base_url.into(),
        model_name: model_name.into(),
        api_key: api_key.into(),
        timeout_secs: 15,
    }) else {
        return ConnectivityTestResult {
            ok: false,
            latency_ms: 0,
            message: "初始化 HTTP 客户端失败".into(),
            fix_hint: None,
        };
    };
    let res = http.probe().await;
    ConnectivityTestResult {
        ok: res.ok,
        latency_ms: res.latency_ms,
        message: res.message,
        fix_hint: res.fix_hint,
    }
}

pub fn supervisor_tools_spec() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "dsh_list_workspaces".into(),
            description: "查看设置中的默认工作目录、DSH 同步工作区以及会话所在目录。".into(),
            parameters: json!({ "type": "object", "properties": {} }),
        },
        ToolSpec {
            name: "dsh_list_sessions".into(),
            description: "列出 DSH 会话，支持按目录/工作区过滤和仅看运行中会话。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "workspace": { "type": "string", "description": "可选，目录或工作区名称（如 wangzi、Downloads）" },
                    "running_only": { "type": "boolean", "description": "可选，true 时只列运行中会话" }
                }
            }),
        },
        ToolSpec {
            name: "dsh_read_session".into(),
            description: "读取指定 DSH 会话或 ChaoBot 任务（如 t-106）的真实对话正文。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "会话 ID、会话标题关键词或任务 ID（如 t-106）" },
                    "workspace": { "type": "string", "description": "可选，所属工作区或目录名" }
                },
                "required": ["session"]
            }),
        },
        ToolSpec {
            name: "dsh_list_options".into(),
            description: "实时查询 DSH 桌面端全部可用模型 ID、推理强度、文件权限预设与智能体团队开关。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "session": { "type": "string", "description": "可选，同时查看指定会话当前权限预设" }
                }
            }),
        },
        ToolSpec {
            name: "dsh_configure_session".into(),
            description: "直接修改某个 DSH 会话的模型、推理强度、文件/工作区权限预设或智能体团队开关。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "workspace": { "type": "string", "description": "可选，目标工作区或目录名（如 wangzi）" },
                    "session": { "type": "string", "description": "可选，目标会话 ID、标题关键词或任务 ID；留空时取该目录最新会话" },
                    "model": { "type": "string", "description": "可选，模型 ID 或名称片段（如 workbuddy-ai/hy4.1-flash、auto/gpt-6-luna）" },
                    "reasoning_effort": { "type": "string", "description": "可选，off | minimal | low | medium | high | xhigh | max" },
                    "permission": { "type": "string", "description": "可选，read-only | workspace-write | danger-full-access | auto" },
                    "agent_teams": { "type": "boolean", "description": "可选，是否开启智能体团队" }
                }
            }),
        },
        ToolSpec {
            name: "dsh_dispatch_or_resume".into(),
            description: "向 DSH 桌面端真正派发新任务或续跑已有会话，并可同步应用模型/强度/权限/智能体团队设置与自动回传产出文件到企微。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "发给 DSH 的具体执行指令（不要包含“发送到企业微信”和 ChaoBot 内部 t-xxx 编号）" },
                    "workspace": { "type": "string", "description": "可选，目标目录或工作区名（如 wangzi）" },
                    "session": { "type": "string", "description": "可选，要续跑的已有 DSH 会话 ID、标题关键词或任务 ID" },
                    "model": { "type": "string", "description": "可选，模型 ID 或名称片段" },
                    "reasoning_effort": { "type": "string", "description": "可选，off | minimal | low | medium | high | xhigh | max" },
                    "permission": { "type": "string", "description": "可选，read-only | workspace-write | danger-full-access | auto" },
                    "agent_teams": { "type": "boolean", "description": "可选，是否开启智能体团队" },
                    "deliver_files_to_wecom": { "type": "boolean", "description": "可选，用户要求把生成的文件发到企业微信时填 true" }
                },
                "required": ["prompt"]
            }),
        },
        ToolSpec {
            name: "wecom_send_file".into(),
            description: "把本机已经存在的文件原生上传并发送到当前企业微信会话。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "文件绝对路径或工作区内的文件名" },
                    "workspace": { "type": "string", "description": "可选，文件所在工作区或目录名" }
                },
                "required": ["file_path"]
            }),
        },
        ToolSpec {
            name: "memory_store".into(),
            description: "保存一条长期记忆（用户偏好、默认目录习惯、重要项目事实等），后续对话可自动召回。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string", "description": "简短记忆键名，如 default_research_dir" },
                    "content": { "type": "string", "description": "要持久化的事实内容" },
                    "category": { "type": "string", "enum": ["core", "daily", "conversation"] }
                },
                "required": ["key", "content"]
            }),
        },
        ToolSpec {
            name: "memory_recall".into(),
            description: "按关键词检索长期记忆库中保存的用户偏好与历史重要事实。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "检索关键词" },
                    "limit": { "type": "integer", "description": "最多返回条数，默认 5" }
                },
                "required": ["query"]
            }),
        },
        ToolSpec {
            name: "session_search".into(),
            description: "在 ZeroClaw 本地历史对话库中全文检索以往讨论过的内容。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "检索关键词" },
                    "limit": { "type": "integer", "description": "最多返回条数，默认 6" }
                },
                "required": ["query"]
            }),
        },
    ]
}

/// Supervisor conversation backed by ZeroClaw's `HttpModelProvider` + `SessionStore`
/// (with rolling compaction + whole-turn trimming) + `SqliteMemory` recall + full 10-tool loop.
pub async fn chat_with_supervisor(
    cfg: &StoredConfig,
    tool_ctx: Option<(&Arc<BackendState>, &'static str)>,
    history: &[ChatMessage],
    current_user_msg_id: Option<&str>,
    user_input: &str,
    live_context: &str,
) -> Result<LlmReply, String> {
    if cfg.model.api_key.trim().is_empty() {
        return Err("尚未配置主控大模型 API Key，请先在「设置 → 大模型」填入并检测通过。".into());
    }
    let provider = build_provider(cfg, 60)?;

    let memory_block = if let Some((st, _)) = tool_ctx {
        st.memory
            .recall_for_prompt(user_input, 700, Some("chaobot"))
            .await
    } else {
        String::new()
    };

    let mut sys_prompt =
        format!("{SUPERVISOR_SYSTEM_PROMPT}\n\n当前本机实时状态：\n{live_context}");
    if !memory_block.is_empty() {
        sys_prompt.push_str(&format!(
            "\n\n相关长期记忆（ZeroClaw SqliteMemory）：\n{memory_block}"
        ));
    }

    let mut messages = vec![CoreMessage::system(sys_prompt)];
    if let Some((st, _)) = tool_ctx {
        messages.extend(build_context_window(
            &st.session_store,
            "chaobot",
            current_user_msg_id,
            user_input,
            6000,
        ));
    } else {
        messages.extend(build_conversation_messages_legacy(
            history,
            current_user_msg_id,
            user_input,
        ));
    }

    let tools = if tool_ctx.is_some() {
        supervisor_tools_spec()
    } else {
        Vec::new()
    };

    let mut thinking_parts = Vec::new();
    let mut dispatched_task_ids: Vec<String> = Vec::new();
    let mut outbound_files: Vec<PathBuf> = Vec::new();

    // A model retry can assign a fresh call id to the same mutation. Compare parsed
    // arguments within this user turn, but never deduplicate across explicit new turns.
    let mut mutations = Vec::<zeroclaw_api::ToolCall>::new();
    let mut steps = Vec::<ExecutionStep>::new();
    let mut intercepted = false;
    let mut fallback =
        "已达到本轮工具调用上限，尚未确认任务完成。请核对执行步骤后继续。".to_owned();

    'rounds: for _step in 0..5 {
        let mut req = ChatRequest::new(messages.clone());
        req.tools = tools.clone();
        let response = provider.chat(&req).await.map_err(|e| {
            let msg = e.to_string();
            if msg.contains("状态码 401") || msg.contains("状态码 403") {
                "大模型鉴权失败或配额不足，请打开设置检查 API Key。".to_string()
            } else {
                msg.trim_start_matches("transient: ")
                    .trim_start_matches("fatal: ")
                    .to_string()
            }
        });
        let resp = match response {
            Ok(resp) => resp,
            Err(err) if steps.is_empty() => return Err(err),
            Err(err) => {
                if let Some((st, _)) = tool_ctx {
                    st.push_log(format!("WARN chaobot::llm — 工具后模型调用失败：{err}"))
                        .await;
                }
                let detail: String = err.chars().take(120).collect();
                fallback = format!("模型调用失败（{detail}），已停止本轮。请核对执行步骤后继续。");
                break;
            }
        };
        if let Some(th) = resp.thinking {
            if !th.trim().is_empty() {
                thinking_parts.push(th);
            }
        }
        if resp.tool_calls.is_empty() || tool_ctx.is_none() {
            let content = if resp.content.trim().is_empty() {
                "已收到。".to_string()
            } else {
                resp.content
            };
            let thinking = (!thinking_parts.is_empty()).then(|| thinking_parts.join("\n\n"));
            return Ok(LlmReply {
                content,
                intercepted,
                thinking,
                dispatched_task_ids,
                outbound_files,
            });
        }

        messages.push(CoreMessage::assistant_with_calls(
            resp.content,
            resp.tool_calls.clone(),
        ));
        let (st, source) = tool_ctx.unwrap();
        let turn_id = current_user_msg_id.ok_or("缺少主控消息 ID，未执行工具。")?;
        for tc in &resp.tool_calls {
            let mutation = matches!(
                tc.name.as_str(),
                "dsh_dispatch_or_resume"
                    | "dsh_configure_session"
                    | "memory_store"
                    | "wecom_send_file"
            );
            if mutation
                && mutations.iter().any(|prior| {
                    (!tc.id.is_empty() && prior.id == tc.id)
                        || (prior.name == tc.name && prior.arguments == tc.arguments)
                })
            {
                fallback = format!("检测到重复的 {} 调用，已停止本轮并保留已有结果。", tc.name);
                break 'rounds;
            }
            if mutation {
                mutations.push(tc.clone());
            }
            let mut step = ExecutionStep {
                id: format!("{turn_id}-{}", steps.len() + 1),
                tool: tc.name.clone(),
                summary: "等待工具返回".into(),
                status: "running".into(),
                duration_ms: 0,
                output: None,
            };
            st.commit(|state, _| {
                state
                    .active_turns
                    .entry(turn_id.into())
                    .or_default()
                    .push(step.clone());
                Ok(())
            })
            .await?;

            let started = std::time::Instant::now();
            let result = execute_supervisor_tool(st, source, &tc.name, &tc.arguments).await;
            step.summary = result.summary;
            step.status = result.status.into();
            step.duration_ms = started.elapsed().as_millis() as u64;
            steps.push(step);
            // Do not put raw tool arguments, transcripts or model reasoning in the journal.
            st.commit(|state, _| {
                state.active_turns.insert(turn_id.into(), steps.clone());
                Ok(())
            })
            .await?;
            if let Some(id) = result.dispatched_task_id {
                if !dispatched_task_ids.contains(&id) {
                    dispatched_task_ids.push(id);
                }
            }
            if let Some(path) = result.outbound_file {
                outbound_files.push(path);
            }
            if result.intercepted {
                intercepted = true;
                fallback = format!("{} 本轮后续工具已停止。", result.text);
                break 'rounds;
            }
            if mutation && result.status == "error" {
                fallback = format!("{} 后续工具已停止，请核对后再继续。", result.text);
                break 'rounds;
            }
            messages.push(CoreMessage::tool_result(tc.id.clone(), result.text));
        }
    }

    Ok(LlmReply {
        content: format!("{fallback}\n\n{}", super::execution::step_summary(&steps)),
        intercepted,
        thinking: (!thinking_parts.is_empty()).then(|| thinking_parts.join("\n\n")),
        dispatched_task_ids,
        outbound_files,
    })
}

/// Trigger ZeroClaw turn-end rolling summary compaction asynchronously when the master thread grows large.
pub async fn maybe_compact_master_session(
    cfg: &StoredConfig,
    session_store: &SessionStore,
) -> CompactionOutcome {
    if cfg.model.api_key.trim().is_empty() {
        return CompactionOutcome::Skipped;
    }
    let Ok(provider) = build_provider(cfg, 45) else {
        return CompactionOutcome::Failed;
    };
    maybe_compact_session(session_store, provider.as_ref(), "chaobot", 5000, 2200).await
}

/// Lightweight single-turn structured call used by the intent router.
pub async fn call_router_json(
    cfg: &StoredConfig,
    system_prompt: &str,
    user_payload: &str,
) -> Result<String, String> {
    if cfg.model.api_key.trim().is_empty() {
        return Err("no_api_key".into());
    }
    let provider = build_provider(cfg, 45)?;
    let mut req = ChatRequest::new(vec![
        CoreMessage::system(system_prompt),
        CoreMessage::user(user_payload),
    ]);
    req.temperature = Some(0.0);
    if cfg.model.provider.eq_ignore_ascii_case("anthropic") {
        req.max_tokens = Some(2048);
    }
    // Omit max_tokens on OpenAI-compatible so reasoning models never truncate inside <think>.
    provider
        .chat(&req)
        .await
        .map(|r| r.content)
        .map_err(|e| format!("router_error: {e}"))
}

fn build_conversation_messages_legacy(
    history: &[ChatMessage],
    current_user_msg_id: Option<&str>,
    user_input: &str,
) -> Vec<CoreMessage> {
    let mut recent = Vec::new();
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
        if let Some(last) = recent.last() {
            let last: &CoreMessage = last;
            if last.role == msg.role && last.content == cleaned {
                continue;
            }
        }
        recent.push(CoreMessage {
            role: msg.role.clone(),
            content: cleaned,
            tool_call_id: None,
            tool_calls: Vec::new(),
        });
    }
    let trimmed_input = user_input.trim();
    if !trimmed_input.is_empty()
        && !recent
            .last()
            .is_some_and(|m| m.role == "user" && m.content == trimmed_input)
    {
        recent.push(CoreMessage::user(trimmed_input));
    }
    recent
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
        let msgs = build_conversation_messages_legacy(&history, Some("u-2"), "不用了");
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[1].content, "是的，失败了。");
        assert_eq!(msgs[2].content, "不用了");
    }

    #[test]
    fn isolates_think_tags_and_reasoning_content() {
        let (clean, thinking) = split_thinking_and_content(
            "<think>Keep it short, 结论先行.</think>好，那就先放着。",
            None,
        );
        assert_eq!(clean, "好，那就先放着。");
        assert_eq!(thinking.as_deref(), Some("Keep it short, 结论先行."));
    }
}
