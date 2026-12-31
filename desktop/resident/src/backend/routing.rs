//! Only whole control commands bypass the agent. Natural-language intent comes
//! from the model's native tool calls. These checks never initiate a tool call.
use crate::backend::models::DshOptions;

tokio::task_local! { pub(super) static CONVERSATION: String; }

pub(super) fn scope() -> String {
    CONVERSATION
        .try_with(Clone::clone)
        .unwrap_or_else(|_| "master/desktop".into())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(super) struct Focus {
    pub workspace: String,
    pub path: String,
    pub session: Option<String>,
    pub task: Option<String>,
}

// Explicit opt-in only. Changing the bot or member starts a separate history.
impl super::models::StoredWeComConfig {
    pub(super) fn shared_scope(&self) -> Option<String> {
        let user = self.allowed_user_id.trim();
        (self.enabled
            && self.share_desktop
            && !self.bot_id.trim().is_empty()
            && !matches!(user, "" | "*"))
        .then(|| format!("master/paired/{}", serde_json::json!([self.bot_id, user])))
    }

    pub(super) fn desktop_scope(&self) -> String {
        self.shared_scope()
            .unwrap_or_else(|| "master/desktop".into())
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct PendingDispatch {
    pub code: String,
    pub created: i64,
    #[serde(default)]
    pub raw_request: String,
    pub prompt: String,
    #[serde(default)]
    pub plan_summary: String,
    #[serde(default)]
    pub plan_hash: String,
    pub options: Option<super::models::DshOptions>,
    pub choices: Vec<Focus>,
    pub proposal: bool,
    pub deliver_files: bool,
}

impl PendingDispatch {
    pub(super) fn compute_hash(&self, scope: &str) -> String {
        use sha2::{Digest, Sha256};
        let payload = (
            "chaobot/dispatch/v2",
            scope,
            &self.code,
            self.created,
            &self.raw_request,
            &self.prompt,
            &self.plan_summary,
            &self.choices,
            &self.options,
            self.proposal,
            self.deliver_files,
        );
        let bytes = serde_json::to_vec(&payload).expect("dispatch contains only JSON values");
        format!("{:x}", Sha256::digest(bytes))
    }
}

pub enum Command<'a> {
    Workspaces,
    Sessions(Option<&'a str>, bool),
    Status,
    Options,
    Transcript(&'a str),
    Dispatch,
    Confirm,
    Cancel,
}

pub fn command(text: &str) -> Option<Command<'_>> {
    let text = text.trim();
    if matches!(
        text.trim_end_matches(['。', '！', '!']),
        "确认" | "确认派单" | "确认派发" | "/confirm"
    ) {
        return Some(Command::Confirm);
    }
    match text {
        "取消" | "算了" | "不用了" | "/cancel" => Some(Command::Cancel),
        "/workspaces" | "工作区列表" | "当前有哪些工作目录？" => {
            Some(Command::Workspaces)
        }
        "/sessions" | "会话列表" => Some(Command::Sessions(None, false)),
        "/running" | "运行中的会话" => Some(Command::Sessions(None, true)),
        "/status" | "DSH 状态" => Some(Command::Status),
        "/options" | "DSH 设置列表" => Some(Command::Options),
        _ => {
            if let Some(query) = text
                .strip_prefix("查看 DSH 对话 ")
                .or_else(|| text.strip_prefix("/read "))
            {
                return token(query).then_some(Command::Transcript(query));
            }
            if let Some(path) = text.strip_prefix("/sessions ").or_else(|| {
                text.strip_prefix("我只看")?
                    .strip_suffix("目录下的会话")
                    .map(|s| s.trim().trim_end_matches("那个").trim())
            }) {
                return token(path).then_some(Command::Sessions(Some(path), false));
            }
            ["派单：", "派单:", "/new "]
                .iter()
                .any(|p| text.strip_prefix(p).is_some_and(|s| !s.trim().is_empty()))
                .then_some(Command::Dispatch)
        }
    }
}

fn token(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.:/\\".contains(c))
}

pub fn denied(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let t = lower.trim();
    t.contains(['“', '”', '「', '」', '『', '』', '"', '\'', '\x60'])
        || [
            "不要",
            "请勿",
            "不用",
            "别在",
            "别建",
            "别执行",
            "先别",
            "禁止",
            "取消",
            "暂停",
            "停止",
            "无需",
            "不执行",
            "不创建",
            "不新建",
            "不继续",
            "不派",
            "do not ",
            "don't ",
        ]
        .iter()
        .any(|v| t.contains(v))
        || t.starts_with(['别', '不'])
}

pub fn non_execution(text: &str) -> bool {
    let t = text.trim();
    let head = t.split(['，', ',', '。', '\n']).next().unwrap_or(t);
    denied(t)
        || t.ends_with(['?', '？', '吗', '么'])
        || [
            "如果",
            "假设",
            "示例",
            "意思",
            "解释",
            "引用",
            "怎么",
            "如何",
            "为什么",
            "是否",
            "能不能",
            "只想知道",
        ]
        .iter()
        .any(|v| head.contains(v))
}

/// Whether the user refuses the dispatch itself. `directive` is the text without
/// workspace names. Every dispatch still waits for a confirmation, so limits and
/// quotations inside the task ("不要改测试") do not count as a refusal.
pub fn declined(text: &str, directive: &str) -> bool {
    let lead = |text: &str| {
        let mut rest = text.trim().to_owned();
        for prefix in ["请", "你", "在", "到"] {
            if let Some(tail) = rest.strip_prefix(prefix) {
                rest = tail.trim_start().to_owned();
            }
        }
        rest
    };
    let head = lead(directive);
    let refuses = [
        "不要", "不用", "不必", "不执行", "不创建", "不新建", "不继续", "不派", "请勿", "先别",
        "先不", "禁止", "无需", "do not ", "don't ",
    ]
    .iter()
    .any(|p| head.starts_with(p))
        || head.starts_with('别') && !["别名", "别的"].iter().any(|p| head.starts_with(p));
    // "取消 demo 的任务" is a refusal. "在 demo 给取消按钮加单测" is work.
    refuses || ["取消", "停止", "暂停"].iter().any(|p| lead(text).starts_with(p))
}

pub fn options(args: &serde_json::Value) -> DshOptions {
    let field = |name: &str| args[name].as_str().map(str::to_owned);
    DshOptions {
        provider: None,
        model: field("model"),
        reasoning_effort: field("reasoning_effort"),
        permission: field("permission"),
        agent_teams: args["agent_teams"].as_bool(),
    }
}

pub fn wants_wecom_file_delivery(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let mentions_file = text.contains("文件")
        || text.contains("文档")
        || text.contains("妈当")
        || text.contains("报告")
        || lower.contains("markdown")
        || lower.contains(".md")
        || lower.contains(".pdf")
        || lower.contains(".txt")
        || lower.contains(".csv")
        || lower.contains(".docx")
        || lower.contains(".xlsx")
        || lower.contains(".zip")
        || lower.contains(".png")
        || lower.contains(".jpg");
    let mentions_send = text.contains("发给我")
        || text.contains("发我")
        || text.contains("发到企")
        || text.contains("发送到企")
        || text.contains("发给企")
        || text.contains("企业微信")
        || text.contains("企微")
        || text.contains("传给我")
        || text.contains("回传");
    mentions_file && mentions_send
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn natural_language_never_becomes_a_command() {
        for text in [
            "你在这个目录 新建一个会话任务，去看看最近代码有没有更新",
            "目录 rods-etl 新建一个会话任务，去看看最近代码有没有更新",
            "请解释目录和新建会话",
            "我说的是“派单：整理”",
            "继续讨论这个目录",
            "派单是什么意思",
        ] {
            assert!(command(text).is_none(), "{text}");
        }
        assert!(matches!(command("派单：整理清单"), Some(Command::Dispatch)));
        assert!(matches!(command("确认。"), Some(Command::Confirm)));
        assert!(command("确认一下测试结果").is_none());
    }

    #[test]
    fn only_a_refusal_of_the_dispatch_itself_counts_as_declined() {
        for (text, expected) in [
            ("不要在 demo 新建会话，检查测试", true),
            ("请不要在 demo 新建会话", true),
            ("在 demo 先别跑测试", true),
            ("你别在 demo 新建会话", true),
            ("取消 demo 的任务", true),
            ("在 demo 给取消按钮加单测", false),
            ("demo 取消按钮加单测", false),
            ("demo 新建任务，不要改测试，只修 bug", false),
            ("在 demo 修复 “登录失败” 的提示", false),
            ("demo 检查服务停止后会不会丢数据", false),
            ("demo 别名解析有问题，修一下", false),
        ] {
            assert_eq!(declined(text, &text.replace("demo", " ")), expected, "{text}");
        }
    }
}
