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
    pub(super) fn compute_hash(&self) -> String {
        let payload = serde_json::json!({
            "raw_request": self.raw_request,
            "prompt": self.prompt,
            "plan_summary": self.plan_summary,
            "choices": self.choices,
            "options": self.options,
            "proposal": self.proposal,
            "deliver_files": self.deliver_files,
        });
        sha256_hex(&serde_json::to_vec(&payload).unwrap_or_default())
    }
}

/// Pure-Rust FIPS 180-4 SHA-256 hex digest for tamper-evident plan binding.
pub(super) fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in w[..16].iter_mut().enumerate() {
            *word = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (dst, src) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(src);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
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
