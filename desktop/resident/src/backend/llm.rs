//! Supervisor LLM gateway powered by the trimmed ZeroClaw core
//! (`zeroclaw-providers`, `zeroclaw-memory`, `zeroclaw-session`, `zeroclaw-api`)
//! with full native tool calling for DSH control, WeCom file delivery, long-term memory, and session search.

use crate::backend::models::{ConnectivityTestResult, ExecutionStep, StoredConfig, WsServerEvent};
use crate::backend::server::execute_supervisor_tool;
use crate::backend::state::BackendState;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zeroclaw_api::{ChatMessage as CoreMessage, ChatRequest, ChatResponse, ModelProvider, ToolSpec};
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
    Ok(Arc::new(ReliableProvider::new(http_provider(cfg, timeout_secs)?, 1)))
}

fn http_provider(cfg: &StoredConfig, timeout_secs: u64) -> Result<Arc<HttpModelProvider>, String> {
    HttpModelProvider::new(ProviderConfig {
        provider: cfg.model.provider.clone(),
        base_url: cfg.model.base_url.clone(),
        model_name: cfg.model.model_name.clone(),
        api_key: cfg.model.api_key.clone(),
        timeout_secs,
    })
    .map(Arc::new)
    .map_err(|e| e.to_string())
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

#[derive(Clone, Copy)]
pub(super) struct SupervisorTurn<'a> {
    pub state: &'a Arc<BackendState>,
    pub source: &'static str,
    pub id: &'a str,
    pub stream: bool,
}

impl SupervisorTurn<'_> {
    async fn stream_round(
        self,
        http: &HttpModelProvider,
        request: &ChatRequest,
    ) -> Result<ChatResponse, String> {
        let publish = |delta, done| {
            let _ = self.state.events_tx.send(WsServerEvent::MessageDelta {
                session_id: "chaobot",
                turn_id: self.id.to_owned(),
                delta,
                done,
            });
        };
        // Deliver the first glyph immediately. Bound temporary output and
        // coalesce subsequent chunks to avoid flooding the shared WS queue.
        let mut budget: usize = 64 * 1024;
        let mut pending = String::new();
        let mut last: Option<Instant> = None;
        let result = http
            .chat_stream(request, |text| {
                let end = text.floor_char_boundary(budget.min(text.len()));
                budget = budget.saturating_sub(text.len());
                if end == 0 {
                    return;
                }
                pending.push_str(&text[..end]);
                if last.is_none_or(|time| time.elapsed() >= Duration::from_millis(32)) {
                    publish(std::mem::take(&mut pending), false);
                    last = Some(Instant::now());
                }
            })
            .await;
        if last.is_some() {
            if result.is_ok() && !pending.is_empty() {
                publish(pending, false);
            }
            publish(String::new(), true);
        }
        result.map_err(|err| err.to_string())
    }
}

pub(super) async fn chat_with_supervisor(
    cfg: &StoredConfig,
    turn: Option<SupervisorTurn<'_>>,
    user_input: &str,
    live_context: &str,
) -> Result<LlmReply, String> {
    if cfg.model.api_key.trim().is_empty() {
        return Err("尚未配置主控大模型 API Key，请先在「设置 → 大模型」填入并检测通过。".into());
    }
    let http = http_provider(cfg, 60)?;
    let provider = ReliableProvider::new(http.clone(), 1);

    let mut sys_prompt =
        format!("{SUPERVISOR_SYSTEM_PROMPT}\n\n当前本机实时状态：\n{live_context}");
    if let Some(turn) = turn {
        let memory_block = turn
            .state
            .memory
            .recall_for_prompt(user_input, 700, Some("chaobot"))
            .await;
        if !memory_block.is_empty() {
            sys_prompt.push_str("\n\n相关长期记忆（ZeroClaw SqliteMemory）：\n");
            sys_prompt.push_str(&memory_block);
        }
    }

    let mut req = ChatRequest::new(vec![CoreMessage::system(sys_prompt)]);
    if let Some(turn) = turn {
        req.messages.extend(build_context_window(
            &turn.state.session_store,
            "chaobot",
            Some(turn.id),
            user_input,
            6000,
        ));
        req.tools = supervisor_tools_spec();
    } else if !user_input.trim().is_empty() {
        req.messages.push(CoreMessage::user(user_input.trim()));
    }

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
        let response = if let Some(turn) = turn.filter(|t| t.stream) {
            turn.stream_round(&http, &req).await
        } else {
            provider.chat(&req).await.map_err(|err| err.to_string())
        };
        let response = response.map_err(|msg| {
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
                if let Some(turn) = turn {
                    turn.state
                        .push_log(format!("WARN chaobot::llm — 工具后模型调用失败：{err}"))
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
        let Some(turn) = turn.filter(|_| !resp.tool_calls.is_empty()) else {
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
        };

        req.messages.push(CoreMessage::assistant_with_calls(
            resp.content,
            resp.tool_calls.clone(),
        ));
        let st = turn.state;
        let turn_id = turn.id;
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
            let result = execute_supervisor_tool(st, turn.source, &tc.name, &tc.arguments).await;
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
            req.messages
                .push(CoreMessage::tool_result(tc.id.clone(), result.text));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::models::ChatMessage;
    use axum::{response::IntoResponse, routing::post, Json, Router};
    use serde_json::Value;

    #[tokio::test]
    async fn only_supervisor_turns_send_indexed_history_and_tools() {
        let (send, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let app = Router::new().route(
            "/chat/completions",
            post(move |Json(body): Json<Value>| async move {
                let interrupted = body["model"] == "interrupted";
                send.send(body).unwrap();
                if interrupted {
                    return (
                        [("content-type", "text/event-stream")],
                        "data: {\"choices\":[{\"delta\":{\"content\":\"未完成\"}}]}\n\n",
                    ).into_response();
                }
                Json(json!({"choices": [{"message": {"content": "ok"}}]})).into_response()
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("chaobot-context-{}", uuid::Uuid::new_v4()));
        let st = BackendState::init_at(dir.clone()).await;
        let mut cfg = st.config.read().await.clone();
        cfg.model.base_url = format!("http://{addr}");
        cfg.model.api_key = "test".into();
        let append = |id, text| {
            st.session_store
                .append(id, "chaobot", "user", text, None, "2026-12-25T00:00:00Z")
                .unwrap();
        };
        append("u1", "失败了吗？");
        st.save_message(ChatMessage::assistant(
            "chaobot",
            "<think>内部思考</think>是的。".into(),
        ))
        .await
        .unwrap();
        append("u2", "  不用了  ");

        let turn = SupervisorTurn {
            state: &st,
            source: "desktop",
            id: "u2",
            stream: false,
        };
        chat_with_supervisor(&cfg, Some(turn), "不用了", "主控状态")
            .await
            .unwrap();
        let chat = requests.try_recv().unwrap();
        assert!(chat.get("stream").is_none());
        assert!(!chat["tools"].as_array().unwrap().is_empty());
        let messages = chat["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(
            &messages[1..],
            &[
                json!({"role":"user","content":"失败了吗？"}),
                json!({"role":"assistant","content":"是的。"}),
                json!({"role":"user","content":"不用了"}),
            ]
        );

        chat_with_supervisor(&cfg, None, "  总结  ", "独立会话正文")
            .await
            .unwrap();
        let summary = requests.try_recv().unwrap();
        assert!(summary.get("tools").is_none());
        let messages = summary["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert!(messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("独立会话正文"));
        assert_eq!(messages[1], json!({"role":"user","content":"总结"}));

        let turn = SupervisorTurn { stream: true, ..turn };
        let mut events = st.events_tx.subscribe();
        let fallback = chat_with_supervisor(&cfg, Some(turn), "你好", "").await.unwrap();
        assert_eq!(fallback.content, "ok");
        assert_eq!(requests.try_recv().unwrap()["stream"], true);
        assert!(events.try_recv().is_err());

        cfg.model.model_name = "interrupted".into();
        let error = chat_with_supervisor(&cfg, Some(turn), "你好", "").await.unwrap_err();
        assert!(error.contains("中断"));
        assert_eq!(requests.try_recv().unwrap()["stream"], true);
        assert!(requests.try_recv().is_err());
        assert!(matches!(events.try_recv().unwrap(), WsServerEvent::MessageDelta { done: false, .. }));
        assert!(matches!(events.try_recv().unwrap(), WsServerEvent::MessageDelta { done: true, .. }));
        assert!(events.try_recv().is_err());
        server.abort();
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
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
