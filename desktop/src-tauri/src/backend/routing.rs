use crate::backend::llm::call_router_json;
use crate::backend::models::StoredConfig;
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
    DispatchDshTask { task_prompt: String },
    Chat,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RouterModelCommand {
    intent: String,
    #[serde(default)]
    task: Option<String>,
    #[serde(default)]
    confidence: f64,
}

const ROUTER_SYSTEM_PROMPT: &str = r#"你是 ChaoBot 的意图路由器，只负责把用户发给主管家的一句话分类为控制面查询、普通对话，还是派发给本机 DSH 桌面端执行的具体工程任务。
只输出一个 JSON 对象，不要任何解释。字段：
- intent: "list_running" | "list_sessions" | "list_workspaces" | "dsh_status" | "dispatch_task" | "chat"
- task: 仅当 intent 为 "dispatch_task" 时填写具体任务内容，否则为 null
- confidence: 0 到 1 之间的小数

严格规则：
1. 询问“当前有哪些运行的会话/正在跑什么任务/哪些会话在执行/任务起了没” -> "list_running"，绝不能用 "dispatch_task"。
2. 询问“有哪些会话/历史会话/对话列表” -> "list_sessions"，绝不能用 "dispatch_task"。
3. 询问“有哪些工作区/项目目录/仓库列表” -> "list_workspaces"，绝不能用 "dispatch_task"。
4. 询问“DSH 连上了吗/DSH 状态/桥接是否正常/怎么连接 DSH” -> "dsh_status" 或 "chat"，绝不能用 "dispatch_task"。
5. 简短回复、确认、否定、寒暄、追问上一条状态、提问原理或咨询建议（如“不用了”“失败了吗”“我说了两次吗”“怎么做更好”） -> "chat"，绝不能用 "dispatch_task"。
6. 只有当用户明确下达要在本地代码库/终端里动手执行的工程指令（如改代码、修复 bug、补单测、重构、排查具体日志/报错、生成脚本、执行代码审查）时才用 "dispatch_task"。拿不准时一律用 "chat"。"#;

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

    // 2. Control-plane queries about running DSH sessions/tasks.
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

    // 3. Control-plane queries about all DSH sessions.
    let asks_sessions = (trimmed.contains("会话") || trimmed.contains("对话") || lower.contains("session"))
        && (lower.contains("dsh") || trimmed.contains("历史") || trimmed.contains("所有") || trimmed.contains("全部"));
    if asks_sessions && has_query_tone && !has_explicit_engineering_action(trimmed) {
        return Some(MasterIntent::ListAllSessions);
    }

    // 4. Control-plane queries about DSH workspaces.
    let asks_workspaces = (trimmed.contains("工作区")
        || trimmed.contains("工作目录")
        || trimmed.contains("项目列表")
        || lower.contains("workspace"))
        && has_query_tone
        && !has_explicit_engineering_action(trimmed);
    if asks_workspaces {
        return Some(MasterIntent::ListWorkspaces);
    }

    // 5. Control-plane queries about DSH Desktop connection status.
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

    // 6. Explicit dispatch prefix (e.g. "派单给 DSH：..." or "让 DSH 帮我...").
    if is_explicit_dispatch_directive(trimmed) {
        return Some(MasterIntent::DispatchDshTask {
            task_prompt: trimmed.to_string(),
        });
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

fn is_explicit_dispatch_directive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if text.contains("派单") || text.contains("开个任务") || text.contains("新建任务") {
        return true;
    }
    let addresses_dsh = lower.contains("让 dsh")
        || lower.contains("让dsh")
        || lower.contains("叫 dsh")
        || lower.contains("叫dsh")
        || lower.contains("用 dsh")
        || lower.contains("用dsh")
        || lower.contains("交给 dsh")
        || lower.contains("交给dsh");
    if addresses_dsh && has_explicit_engineering_action(text) {
        return true;
    }
    false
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
    match cmd.intent.trim() {
        "list_running" => Some(MasterIntent::ListRunningSessions),
        "list_sessions" => Some(MasterIntent::ListAllSessions),
        "list_workspaces" => Some(MasterIntent::ListWorkspaces),
        "dsh_status" => Some(MasterIntent::DshStatus),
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
    }

    #[test]
    fn low_confidence_model_dispatch_falls_back_to_chat() {
        let raw = r#"{"intent":"dispatch_task","task":"查看会话","confidence":0.52}"#;
        assert_eq!(parse_router_reply(raw, "查看会话"), Some(MasterIntent::Chat));

        let high = r#"{"intent":"list_running","task":null,"confidence":0.95}"#;
        assert_eq!(
            parse_router_reply(high, "我的 dsh 当前有哪些运行的会话"),
            Some(MasterIntent::ListRunningSessions)
        );
    }
}
