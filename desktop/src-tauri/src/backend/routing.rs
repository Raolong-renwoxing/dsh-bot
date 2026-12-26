use crate::backend::llm::call_router_json;
use crate::backend::models::{StoredConfig, WorkerKind};
use serde::Deserialize;
use serde_json::Value;

/// Structured routing outcome for user messages sent to the ChaoBot master stream.
/// Inspired by the `taimei/natural-language-routing` control-plane architecture:
/// queries, status checks, and ordinary conversation NEVER spawn a DSH worker task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MasterIntent {
    ListRunningSessions,
    ListAllSessions,
    ListWorkspaces,
    DshStatus,
    ReadWorkspaceContext {
        workspace_hint: Option<String>,
        session_hint: Option<String>,
        question: String,
    },
    DispatchDshTask {
        task_prompt: String,
        workspace_hint: Option<String>,
        session_hint: Option<String>,
    },
    Chat,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RouterModelCommand {
    intent: String,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    confidence: f64,
}

const ROUTER_SYSTEM_PROMPT: &str = r#"你是 ChaoBot 的意图路由器，只负责把用户发给主管家的一句话分类为控制面查询、工作区/会话上下文读取、普通对话，还是派发给本机 DSH 桌面端执行的具体工程任务。
只输出一个 JSON 对象，不要任何解释。字段：
- intent: "list_running" | "list_sessions" | "list_workspaces" | "dsh_status" | "read_workspace_context" | "dispatch_task" | "chat"
- task: 仅当 intent 为 "dispatch_task" 时填写具体任务内容，否则为 null
- workspace: 可选，仅当消息中明确提到工作区名称或路径片段时填写，否则为 null
- session: 可选，仅当消息中明确提到 DSH 会话 ID 或标题关键词时填写，否则为 null
- confidence: 0 到 1 之间的小数

严格规则：
1. 询问“当前有哪些运行的会话/正在跑什么任务/哪些会话在执行/任务起了没” -> "list_running"，绝不能用 "dispatch_task"。
2. 询问“有哪些会话/历史会话/对话列表” -> "list_sessions"，绝不能用 "dispatch_task"。
3. 询问“有哪些工作区/项目目录/仓库列表” -> "list_workspaces"，绝不能用 "dispatch_task"。
4. 询问“DSH 连上了吗/DSH 状态/桥接是否正常/怎么连接 DSH” -> "dsh_status" 或 "chat"，绝不能用 "dispatch_task"。
5. 询问某个工作区或 DSH 对话里“最近聊了什么/对话内容/会话进展/做了什么/总结一下某个会话”或“查看 DSH 对话 xxx” -> "read_workspace_context"（尽量提取 workspace 和 session），绝不能用 "dispatch_task"。
6. 简短回复、确认、否定、寒暄、追问上一条状态、提问原理或咨询建议（如“不用了”“失败了吗”“我说了两次吗”“怎么做更好”） -> "chat"，绝不能用 "dispatch_task"。
7. 只有当用户明确下达要在本地代码库/终端里动手执行的工程指令（如改代码、修复 bug、补单测、重构、排查具体日志/报错、生成脚本、执行代码审查）时才用 "dispatch_task"（如指定了工作区或会话请一并填入 workspace / session）。拿不准时一律用 "chat"。"#;

const DISPATCH_MIN_CONFIDENCE: f64 = 0.78;

/// Layer 1: deterministic rules for clear control-plane queries and short conversational replies.
/// Returns `Some(intent)` when the intent is unambiguous without needing an LLM roundtrip.
pub fn classify_deterministic(text: &str) -> Option<MasterIntent> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(MasterIntent::Chat);
    }

    let lower = trimmed.to_ascii_lowercase();
    let normalized = trimmed
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(c, '。' | '！' | '!' | '？' | '?' | '，' | ',' | '～' | '~')
        })
        .to_ascii_lowercase();

    // 1. Short conversational replies / acknowledgements / rejections never dispatch tasks.
    const NEVER_DISPATCH_EXACT: &[&str] = &[
        "不用了",
        "不用",
        "算了",
        "取消",
        "好的",
        "好",
        "行",
        "ok",
        "okay",
        "嗯",
        "嗯嗯",
        "收到",
        "明白",
        "知道了",
        "谢谢",
        "感谢",
        "你好",
        "hi",
        "hello",
        "在吗",
        "失败了吗",
        "成功了吗",
        "完成了吗",
        "好了吗",
    ];
    if NEVER_DISPATCH_EXACT.contains(&normalized.as_str()) {
        return Some(MasterIntent::Chat);
    }

    // 2. Explicit transcript read commands (take priority even when a session title has action verbs).
    if let Some(session_hint) = extract_explicit_transcript_query(trimmed) {
        return Some(MasterIntent::ReadWorkspaceContext {
            workspace_hint: extract_workspace_hint(trimmed),
            session_hint,
            question: trimmed.to_string(),
        });
    }

    // Explicit dispatch prefix (e.g. "派单给 DSH：..." or "让 DSH 帮我...").
    if is_explicit_dispatch_directive(trimmed) {
        return Some(MasterIntent::DispatchDshTask {
            task_prompt: trimmed.to_string(),
            workspace_hint: extract_workspace_hint(trimmed),
            session_hint: None,
        });
    }

    // 3. Control-plane queries about running DSH sessions/tasks.
    let asks_running = (trimmed.contains("运行")
        || trimmed.contains("在跑")
        || trimmed.contains("正在执行")
        || trimmed.contains("进行中")
        || trimmed.contains("活跃")
        || lower.contains("running"))
        && (trimmed.contains("会话")
            || trimmed.contains("任务")
            || trimmed.contains("对话")
            || lower.contains("session")
            || lower.contains("dsh"));
    let has_query_tone = trimmed.contains("哪些")
        || trimmed.contains("什么")
        || trimmed.contains("多少")
        || trimmed.contains("查看")
        || trimmed.contains("看看")
        || trimmed.contains("列出")
        || trimmed.contains("列表")
        || trimmed.contains("查一下")
        || trimmed.contains("查下")
        || trimmed.contains("有没有")
        || trimmed.contains("有哪")
        || trimmed.contains("吗")
        || trimmed.ends_with('?')
        || trimmed.ends_with('？')
        || lower.starts_with("list ")
        || lower.starts_with("show ");

    if asks_running && (has_query_tone || trimmed.chars().count() <= 24) {
        return Some(MasterIntent::ListRunningSessions);
    }

    // 4. Natural workspace/DSH conversation content & progress queries (read-only).
    if is_workspace_context_query(trimmed) && !is_explicit_dispatch_directive(trimmed) {
        return Some(MasterIntent::ReadWorkspaceContext {
            workspace_hint: extract_workspace_hint(trimmed),
            session_hint: None,
            question: trimmed.to_string(),
        });
    }

    // 5. Control-plane queries about all DSH sessions.
    let asks_sessions = (trimmed.contains("会话") || trimmed.contains("对话") || lower.contains("session"))
        && (lower.contains("dsh") || trimmed.contains("历史") || trimmed.contains("所有") || trimmed.contains("全部"));
    if asks_sessions && has_query_tone && !has_explicit_engineering_action(trimmed) {
        return Some(MasterIntent::ListAllSessions);
    }

    // 6. Control-plane queries about DSH workspaces.
    let asks_workspaces = (trimmed.contains("工作区")
        || trimmed.contains("工作目录")
        || trimmed.contains("项目列表")
        || lower.contains("workspace"))
        && has_query_tone
        && !has_explicit_engineering_action(trimmed);
    if asks_workspaces {
        return Some(MasterIntent::ListWorkspaces);
    }

    // 7. Control-plane queries about DSH Desktop connection status.
    let asks_dsh_status = lower.contains("dsh")
        && (trimmed.contains("连上了吗")
            || trimmed.contains("连接状态")
            || trimmed.contains("桥接状态")
            || trimmed.contains("在线吗")
            || trimmed.contains("状态")
            || trimmed.contains("连上没"))
        && !has_explicit_engineering_action(trimmed);
    if asks_dsh_status {
        return Some(MasterIntent::DshStatus);
    }

    None
}

fn clean_hint(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Returns `true` when the user issued a rigid verbatim transcript command such as
/// `"查看 DSH 对话 <id>"` so the handler can return the raw transcript directly.
pub fn is_raw_transcript_command(text: &str) -> bool {
    matches!(extract_explicit_transcript_query(text.trim()), Some(Some(_)))
}

fn extract_explicit_transcript_query(trimmed: &str) -> Option<Option<String>> {
    let stripped = trimmed.trim_end_matches(['？', '?', '。', '!', '！']);
    let lower = stripped.to_ascii_lowercase();
    for prefix in [
        "查看 dsh 对话",
        "读取 dsh 对话",
        "查看 dsh 会话",
        "打开 dsh 对话",
        "查看dsh对话",
        "查看dsh会话",
        "读取dsh对话",
        "打开dsh对话",
    ] {
        if lower.starts_with(prefix) {
            let tail = stripped
                .chars()
                .skip(prefix.chars().count())
                .collect::<String>();
            let query = tail.trim_matches(|c: char| {
                c.is_whitespace() || matches!(c, '：' | ':' | '《' | '》' | '`' | '"' | '\'')
            });
            if query.is_empty() || query == "列表" {
                return None;
            }
            if matches!(query, "最近一条" | "最新一条" | "最后一条" | "最近" | "最新") {
                return Some(None);
            }
            return Some(Some(query.to_string()));
        }
    }
    None
}

fn is_workspace_context_query(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    let mentions_scope = trimmed.contains("工作区")
        || trimmed.contains("工作目录")
        || lower.contains("workspace")
        || lower.contains("dsh");
    if !mentions_scope {
        return false;
    }

    const CONTENT_KEYWORDS: &[&str] = &[
        "聊了什么",
        "聊了啥",
        "在聊什么",
        "在聊啥",
        "说了什么",
        "说了啥",
        "讨论了什么",
        "对话内容",
        "聊天记录",
        "聊天内容",
        "会话内容",
        "会话进展",
        "进展怎么样",
        "进展如何",
        "进度怎么样",
        "进度如何",
        "最近做了什么",
        "最近在做什么",
        "做了啥",
        "干了什么",
        "干了啥",
        "总结一下",
        "回顾一下",
        "最近的对话",
        "最近一",
        "最新一",
        "最后一",
        "刚才的",
    ];
    if CONTENT_KEYWORDS.iter().any(|kw| trimmed.contains(kw)) {
        return true;
    }
    (trimmed.contains("对话") || trimmed.contains("会话") || lower.contains("session"))
        && (trimmed.contains("进展") || trimmed.contains("内容") || trimmed.contains("总结"))
}

fn extract_workspace_hint(trimmed: &str) -> Option<String> {
    const STOP_WORDS: &[&str] = &[
        "",
        "dsh",
        "codex",
        "deepseekharness",
        "desktop",
        "这个",
        "那个",
        "当前",
        "默认",
        "哪个",
        "哪些",
        "什么",
        "所有",
        "全部",
        "我的",
        "我们",
        "最近",
        "里",
        "中",
        "内",
        "的",
        "在",
        "到",
        "给",
        "把",
        "让",
        "用",
        "看看",
        "查看",
        "查一下",
        "查下",
        "帮我",
        "请",
        "一下",
        "有",
        "有没有",
        "看看当前",
    ];
    const VERB_PREFIXES: &[&str] = &[
        "帮我查看",
        "帮我看看",
        "帮我查一下",
        "帮我查下",
        "帮我查",
        "帮我",
        "查一下",
        "查下",
        "查看",
        "看看",
        "读取",
        "打开",
        "进入",
        "切换到",
        "切换",
        "总结",
        "回顾",
        "请",
        "在",
        "到",
        "给",
        "把",
        "去",
    ];

    let marker = if trimmed.contains("工作区") {
        "工作区"
    } else if trimmed.contains("工作目录") {
        "工作目录"
    } else {
        return None;
    };

    let (before, after) = trimmed.split_once(marker)?;
    if let Some(mut cand) = before
        .trim()
        .split_whitespace()
        .last()
        .map(|s| s.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '「' | '」' | '《' | '》')))
    {
        for prefix in VERB_PREFIXES {
            if let Some(rest) = cand.strip_prefix(prefix) {
                let r = rest.trim();
                if !r.is_empty() {
                    cand = r;
                    break;
                }
            }
        }
        cand = cand.trim_end_matches(['的', '里', '中', '内']);
        let lower_cand = cand.to_ascii_lowercase();
        if !cand.is_empty() && !STOP_WORDS.contains(&lower_cand.as_str()) {
            return Some(cand.to_string());
        }
    }

    // Handle `"工作区 dsh-bot"` / `"工作区：my-app"` while ignoring `"工作区里的..."`.
    let after_trimmed = after.trim_start();
    if after_trimmed.starts_with([' ', '\t', ':', '：']) || after.starts_with([' ', '\t', ':', '：']) {
        let cleaned = after_trimmed.trim_start_matches([':', '：', ' ', '\t']);
        if let Some(tok) = cleaned.split(|c: char| {
            c.is_whitespace() || matches!(c, '，' | ',' | '。' | '？' | '?' | '！' | '!' | '：' | ':')
        }).next() {
            let tok = tok
                .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | '「' | '」' | '《' | '》'))
                .trim_end_matches(['的', '里', '中', '内']);
            let lower_tok = tok.to_ascii_lowercase();
            let starts_with_particle = tok.starts_with([
                '里', '的', '中', '内', '有', '哪', '最', '怎', '会', '对', '聊', '进', '目', '现',
                '都', '全', '刚', '之', '已', '正', '还', '是',
            ]);
            if !tok.is_empty() && !starts_with_particle && !STOP_WORDS.contains(&lower_tok.as_str()) {
                return Some(tok.to_string());
            }
        }
    }

    None
}

fn has_explicit_engineering_action(text: &str) -> bool {
    const ACTION_KEYWORDS: &[&str] = &[
        "帮我改",
        "修改代码",
        "修复",
        "补全单测",
        "补单测",
        "写单测",
        "单元测试",
        "重构",
        "实现一个",
        "写一个",
        "排查",
        "定位问题",
        "分析日志",
        "代码审查",
        "review",
        "跑测试",
        "运行测试",
        "编译",
        "派单",
        "开个任务",
    ];
    let lower = text.to_ascii_lowercase();
    ACTION_KEYWORDS
        .iter()
        .any(|kw| text.contains(kw) || lower.contains(kw))
}

/// Match the addressee, not tool names or repository names inside the task.
fn addressed_worker(text: &str) -> Option<WorkerKind> {
    let lower = text.trim().to_ascii_lowercase();
    let mut rest = lower.trim_start_matches("请").trim_start_matches("帮我").trim_start();
    for prefix in ["派单给", "派给", "派单", "分配给", "指派给", "指派", "交给", "让", "叫", "用", "给", "请", "安排"] {
        if let Some(tail) = rest.strip_prefix(prefix) {
            rest = tail.trim_start_matches([' ', '：', ':', '@']);
            break;
        }
    }
    let names = [
        ("codex", WorkerKind::Codex),
        ("deepseekharness", WorkerKind::Dsh),
        ("deepseek harness", WorkerKind::Dsh),
        ("dsh", WorkerKind::Dsh),
    ];
    for (name, kind) in names {
        if let Some(tail) = rest.trim_start_matches('@').strip_prefix(name) {
            if tail.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                continue;
            }
            let task = tail.trim_start_matches([' ', ':', '：', '，', ',']);
            if task.is_empty() {
                return None;
            }
            for separator in ["和", "或", "还是", "或者", "、", "/"] {
                if let Some(second) = task.strip_prefix(separator) {
                    if names.iter().any(|(name, _)| second.trim_start().starts_with(*name)) {
                        return None;
                    }
                }
            }
            return Some(kind);
        }
    }
    None
}

pub(super) fn unsupported_target(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    addressed_worker(text) == Some(WorkerKind::Codex)
        || ["dsh 或 codex", "dsh 和 codex", "dsh/codex", "codex 或 dsh", "codex 和 dsh", "codex/dsh"]
            .iter().any(|pair| lower.contains(pair))
}

fn is_explicit_dispatch_directive(text: &str) -> bool {
    let t = text.trim_start_matches("请").trim_start_matches("帮我").trim_start();
    if ["派单", "开个任务", "新建任务", "指派给", "分配给", "派给"].iter().any(|v| t.starts_with(v)) {
        return true;
    }
    addressed_worker(t).is_some() && (has_explicit_engineering_action(t)
        || t.starts_with('@')
        || ["让", "叫", "交给", "安排", "给"].iter().any(|v| t.starts_with(v))
        || ["codex", "dsh", "deepseekharness", "deepseek harness"].iter().any(|n| {
            t.to_ascii_lowercase().strip_prefix(*n).is_some_and(|s| s.trim_start().starts_with([':', '：']))
        }))
}

/// Conservative rule-only fallback used when the main LLM is not configured or router call fails.
pub fn classify_rule_fallback(text: &str) -> MasterIntent {
    if let Some(det) = classify_deterministic(text) {
        return det;
    }
    let trimmed = text.trim();
    // Never auto-dispatch short questions or pure interrogatives without a clear action verb.
    let ends_with_question = trimmed.ends_with('?') || trimmed.ends_with('？') || trimmed.ends_with('吗');
    if ends_with_question && !is_explicit_dispatch_directive(trimmed) {
        return MasterIntent::Chat;
    }
    if has_explicit_engineering_action(trimmed) && trimmed.chars().count() >= 6 {
        return MasterIntent::DispatchDshTask {
            task_prompt: trimmed.to_string(),
            workspace_hint: extract_workspace_hint(trimmed),
            session_hint: None,
        };
    }
    MasterIntent::Chat
}

fn extract_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&trimmed[start..=end])
        .ok()
        .filter(|v| v.is_object())
}

fn parse_router_reply(raw: &str, original_text: &str) -> Option<MasterIntent> {
    let val = extract_json_object(raw)?;
    let cmd: RouterModelCommand = serde_json::from_value(val).ok()?;
    let conf = if cmd.confidence.is_finite() {
        cmd.confidence
    } else {
        0.0
    };
    let workspace_hint = clean_hint(cmd.workspace);
    let session_hint = clean_hint(cmd.session);
    match cmd.intent.trim() {
        "list_running" => Some(MasterIntent::ListRunningSessions),
        "list_sessions" => Some(MasterIntent::ListAllSessions),
        "list_workspaces" => Some(MasterIntent::ListWorkspaces),
        "dsh_status" => Some(MasterIntent::DshStatus),
        "read_workspace_context" => Some(MasterIntent::ReadWorkspaceContext {
            workspace_hint,
            session_hint,
            question: original_text.trim().to_string(),
        }),
        "dispatch_task" => {
            if conf < DISPATCH_MIN_CONFIDENCE {
                return Some(MasterIntent::Chat);
            }
            let prompt = cmd
                .task
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| original_text.trim().to_string());
            Some(MasterIntent::DispatchDshTask {
                task_prompt: prompt,
                workspace_hint,
                session_hint,
            })
        }
        "chat" => Some(MasterIntent::Chat),
        _ => None,
    }
}

/// Full two-layer master intent router:
/// 1) Explicit `force_dispatch` -> `DispatchDshTask`
/// 2) Deterministic control-plane & short-reply guardrails
/// 3) Model-assisted structured JSON classification (when API key is configured)
/// 4) Conservative rule fallback (defaults to `Chat` when uncertain)
pub async fn route_master_message(
    cfg: &StoredConfig,
    text: &str,
    force_dispatch: bool,
) -> MasterIntent {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return MasterIntent::Chat;
    }
    if force_dispatch {
        return MasterIntent::DispatchDshTask {
            task_prompt: trimmed.to_string(),
            workspace_hint: extract_workspace_hint(trimmed),
            session_hint: None,
        };
    }

    if let Some(det) = classify_deterministic(trimmed) {
        return det;
    }

    // If no model API key is configured, fall back cleanly to conservative rules.
    if cfg.model.api_key.trim().is_empty() {
        return classify_rule_fallback(trimmed);
    }

    let user_payload = serde_json::json!({ "message": trimmed }).to_string();
    match call_router_json(cfg, ROUTER_SYSTEM_PROMPT, &user_payload).await {
        Ok(raw) => parse_router_reply(&raw, trimmed).unwrap_or_else(|| classify_rule_fallback(trimmed)),
        Err(_) => classify_rule_fallback(trimmed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_worker_routes_without_a_model() {
        for (prompt, worker) in [
            ("派单给 Codex：检查消息", WorkerKind::Codex),
            ("让 DSH 优化 Codex 接入", WorkerKind::Dsh),
            ("@DeepSeekHarness 整理文档", WorkerKind::Dsh),
            ("Codex：整理文档", WorkerKind::Codex),
            ("DeepSeek Harness：整理文档", WorkerKind::Dsh),
        ] {
            assert_eq!(addressed_worker(prompt), Some(worker));
            assert!(matches!(classify_deterministic(prompt), Some(MasterIntent::DispatchDshTask { .. })));
        }
        assert_eq!(addressed_worker("dsh-bot 工作区"), None);
        assert_eq!(addressed_worker("派单给 Codex"), None);
        assert_eq!(addressed_worker("让 DSH 或 Codex 修复"), None);
        assert!(!is_explicit_dispatch_directive("如何派单给 Codex？"));
    }

    #[test]
    fn running_session_queries_never_dispatch_tasks() {
        assert_eq!(
            classify_rule_fallback("我的 dsh 当前有哪些运行的会话"),
            MasterIntent::ListRunningSessions
        );
        assert_eq!(
            classify_rule_fallback("dsh 现在有哪些在跑的任务？"),
            MasterIntent::ListRunningSessions
        );
        assert_eq!(
            classify_rule_fallback("帮我看看正在执行的会话"),
            MasterIntent::ListRunningSessions
        );
    }

    #[test]
    fn session_workspace_and_status_queries_route_to_control_plane() {
        assert_eq!(
            classify_rule_fallback("看看 dsh 有哪些历史会话"),
            MasterIntent::ListAllSessions
        );
        assert_eq!(
            classify_rule_fallback("dsh 有哪些工作区？"),
            MasterIntent::ListWorkspaces
        );
        assert_eq!(
            classify_rule_fallback("dsh 桌面端连上了吗？"),
            MasterIntent::DshStatus
        );
        assert_eq!(
            classify_rule_fallback("查看 DSH 对话列表"),
            MasterIntent::ListAllSessions
        );
    }

    #[test]
    fn natural_workspace_context_queries_route_without_dispatching() {
        assert_eq!(
            classify_rule_fallback("看看 dsh-bot 工作区最近聊了什么"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: Some("dsh-bot".into()),
                session_hint: None,
                question: "看看 dsh-bot 工作区最近聊了什么".into(),
            }
        );
        assert_eq!(
            classify_rule_fallback("dsh-bot 工作区的对话内容"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: Some("dsh-bot".into()),
                session_hint: None,
                question: "dsh-bot 工作区的对话内容".into(),
            }
        );
        assert_eq!(
            classify_rule_fallback("查看 DSH 对话 ABC"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: None,
                session_hint: Some("ABC".into()),
                question: "查看 DSH 对话 ABC".into(),
            }
        );
        assert!(is_raw_transcript_command("查看 DSH 对话 ABC"));
        assert!(!is_raw_transcript_command("看看 dsh-bot 工作区最近聊了什么"));
        assert_eq!(
            classify_rule_fallback("查看 DSH 对话 修复会话列表"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: None,
                session_hint: Some("修复会话列表".into()),
                question: "查看 DSH 对话 修复会话列表".into(),
            }
        );
        assert_eq!(
            classify_rule_fallback("工作区里的会话进展怎么样"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: None,
                session_hint: None,
                question: "工作区里的会话进展怎么样".into(),
            }
        );
        assert_eq!(
            classify_rule_fallback("DSH 最近在聊什么"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: None,
                session_hint: None,
                question: "DSH 最近在聊什么".into(),
            }
        );
        assert_eq!(
            classify_rule_fallback("DSH 最近一条会话是什么？"),
            MasterIntent::ReadWorkspaceContext {
                workspace_hint: None,
                session_hint: None,
                question: "DSH 最近一条会话是什么？".into(),
            }
        );
    }

    #[test]
    fn conversational_messages_route_to_chat() {
        assert_eq!(classify_rule_fallback("不用了"), MasterIntent::Chat);
        assert_eq!(classify_rule_fallback("失败了吗？"), MasterIntent::Chat);
        assert_eq!(classify_rule_fallback("我说了两次吗?"), MasterIntent::Chat);
        assert_eq!(classify_rule_fallback("dsh 桌面端是怎么工作的？"), MasterIntent::Chat);
    }

    #[test]
    fn concrete_engineering_directives_route_to_dsh_dispatch() {
        assert!(matches!(
            classify_rule_fallback("让 DSH 帮我给缓存模块补齐单元测试"),
            MasterIntent::DispatchDshTask { .. }
        ));
        assert!(matches!(
            classify_rule_fallback("帮我排查登录态 15 分钟过期问题并修复"),
            MasterIntent::DispatchDshTask { .. }
        ));
        assert!(matches!(
            classify_rule_fallback("让 DSH 修复会话列表"),
            MasterIntent::DispatchDshTask { .. }
        ));
        assert_eq!(
            classify_rule_fallback("让 DSH 在 dsh-bot 工作区补单测"),
            MasterIntent::DispatchDshTask {
                task_prompt: "让 DSH 在 dsh-bot 工作区补单测".into(),
                workspace_hint: Some("dsh-bot".into()),
                session_hint: None,
            }
        );
    }

    #[test]
    fn router_json_parses_workspace_context_and_dispatch_fields() {
        let low = r#"{"intent":"dispatch_task","task":"查看会话","confidence":0.52}"#;
        assert_eq!(parse_router_reply(low, "查看会话"), Some(MasterIntent::Chat));

        let high = r#"{"intent":"list_running","task":null,"confidence":0.95}"#;
        assert_eq!(
            parse_router_reply(high, "我的 dsh 当前有哪些运行的会话"),
            Some(MasterIntent::ListRunningSessions)
        );

        let ctx = r#"{"intent":"read_workspace_context","workspace":"dsh-bot","session":"s-1","confidence":0.92}"#;
        assert_eq!(
            parse_router_reply(ctx, "dsh-bot 最近进展如何"),
            Some(MasterIntent::ReadWorkspaceContext {
                workspace_hint: Some("dsh-bot".into()),
                session_hint: Some("s-1".into()),
                question: "dsh-bot 最近进展如何".into(),
            })
        );

        let dispatch = r#"{"intent":"dispatch_task","task":"修复登录","workspace":"dsh-bot","session":"s-9","confidence":0.93}"#;
        assert_eq!(
            parse_router_reply(dispatch, "继续修复登录"),
            Some(MasterIntent::DispatchDshTask {
                task_prompt: "修复登录".into(),
                workspace_hint: Some("dsh-bot".into()),
                session_hint: Some("s-9".into()),
            })
        );
    }
}
