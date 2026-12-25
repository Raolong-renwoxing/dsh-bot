//! Bridge-layer routing: decide *where* a message goes before any harness
//! session sees it.
//!
//! Why this lives in the bridge and not in a prompt: the session that
//! would receive "switch to the camera project and fix the bug" is exactly
//! the session being switched away from. Letting that session's model call
//! a switch tool loses the task half of the sentence (the old
//! `dsh_switch_workspace` receipt literally said "the next message will
//! enter the new directory"). Here the bridge parses intent, moves the
//! chat binding pointer, and only then delivers the remaining task text
//! to the target session.
//!
//! This module is pure logic: no I/O, no model calls. The small-model
//! translator (see `translator.rs`) may *propose* a command, but it is
//! validated into the same [`RouteDecision`] shape, and any API failure
//! falls back to [`parse_route`].

use serde::{Deserialize, Serialize};

/// Intent vocabulary shared by the rule router and the model translator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteIntent {
    ListCapabilities,
    QueryCurrent,
    SearchSessions,
    StopCurrent,
    CompactCurrent,
    ListWorkspaces,
    ListSessions,
    ListModels,
    ListEfforts,
    ListRunning,
    SwitchWorkspace,
    SwitchSession,
    SwitchModel,
    NewSession,
    Control,
    SwitchAndTask,
    SelectCandidate,
    CancelPending,
    OrphanOption,
    Passthrough,
}

/// A workspace the bridge may route to. `key` is the stable identifier the
/// model is allowed to echo back (workspace id when known, else path);
/// the model never invents targets, it only picks from this list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRef {
    pub key: String,
    pub id: Option<String>,
    pub name: String,
    pub path: String,
    pub aliases: Vec<String>,
}

impl WorkspaceRef {
    pub fn new(id: Option<String>, name: String, path: String) -> Self {
        let key = id.clone().unwrap_or_else(|| path.clone());
        let mut aliases = Vec::new();
        if let Some(base) = path.rsplit(['/', '\\']).find(|s| !s.is_empty()) {
            if base != name {
                aliases.push(base.to_string());
            }
        }
        Self { key, id, name, path, aliases }
    }

    fn match_names(&self) -> Vec<(&str, u8)> {
        // Human-readable names only (aliases/name/path). Opaque ids are
        // matched strictly by exact equality in score_workspace_query so
        // a query like "7" never substring-matches random UUIDs.
        let mut out: Vec<(&str, u8)> = Vec::new();
        for alias in &self.aliases {
            out.push((alias.as_str(), 96));
        }
        out.push((self.name.as_str(), 95));
        out.push((self.path.as_str(), 92));
        out
    }
}

/// Normalize a workspace query or display name for separator-insensitive
/// matching: WeCom markdown strips underscores (e.g. `dsh_tmp` displays as
/// `dshtmp` and `LumePlex_绿色无卡密版_v2.1.1` as `LumePlex绿色无卡密版v2.1.1`).
fn normalize_target_key(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '_' | '-' | ' ' | '　' | '.' | '/' | '\\'))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub id: String,
    pub title: String,
    pub cwd: Option<String>,
}

/// An execution model offered by the connected harness (DSH).
/// `key` is `"{provider}/{model}"` — the only identifier the translator
/// is allowed to echo back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub key: String,
    pub provider: String,
    pub model: String,
    pub name: String,
}

impl ModelRef {
    pub fn new(provider: String, model: String, name: String) -> Self {
        let key = format!("{provider}/{model}");
        Self { key, provider, model, name }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScoredWorkspace {
    pub workspace: WorkspaceRef,
    pub score: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScoredSession {
    pub session: SessionRef,
    pub score: u8,
}

/// Structured control operations parsed from one compound instruction,
/// e.g. "新建会话，当前目录，模型切换到 X，强度切换到 max". Model and
/// effort changes are bridge control operations executed through the
/// harness API — never task text delivered into a session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ControlOps {
    pub new_session: bool,
    pub current_dir: bool,
    /// Raw model target as spoken ("16", a model id, a name). Resolution
    /// against the real catalog happens in the service; an ambiguous
    /// reference must be clarified, never guessed.
    pub model_query: Option<String>,
    pub effort: Option<String>,
}

/// What the bridge should do with one inbound message.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteDecision {
    /// Ordinary task: deliver to the currently bound session unchanged.
    Passthrough,
    ListCapabilities,
    QueryCurrent,
    SearchSessions { query: String },
    StopCurrent,
    CompactCurrent,
    ListWorkspaces,
    ListSessions,
    ListModels,
    ListEfforts,
    /// Sessions/tasks DSH is executing right now (bridge answers from
    /// session/list active flags + dispatched-awaiting-reply records).
    ListRunning,
    SwitchWorkspace { workspace: WorkspaceRef, task: Option<String> },
    SwitchSession { session: SessionRef, task: Option<String> },
    SwitchModel { model: ModelRef },
    NewSession { task: Option<String> },
    /// Compound control instruction; `task` only when the user also gave
    /// real work beyond the control operations themselves.
    Control { ops: ControlOps, task: Option<String> },
    /// Several plausible targets; ask with a numbered list and hold the
    /// task until the user replies with a number.
    AmbiguousWorkspace { candidates: Vec<ScoredWorkspace>, task: Option<String> },
    AmbiguousSession { candidates: Vec<ScoredSession>, task: Option<String> },
    /// A single model-proposed target below the confidence threshold.
    ConfirmWorkspace { workspace: WorkspaceRef, task: Option<String> },
    ConfirmSession { session: SessionRef, task: Option<String> },
    /// The user clearly asked to switch, but no such target exists.
    /// Never create a session and never drop the task silently.
    TargetNotFound { query: String, task: Option<String> },
    /// User chose an item from the currently active numbered pending list
    /// (0-based index, validated against the list length).
    SelectCandidate { index: usize },
    /// User cancelled the currently active pending confirmation.
    CancelPending,
    /// A bare option reply ("3", "第2个", "默认", "确认") with no
    /// active numbered list to consume it. Bridge answers and stops;
    /// an option word is NEVER task text for DSH.
    OrphanOption,
}

impl RouteDecision {
    pub fn intent(&self) -> RouteIntent {
        match self {
            RouteDecision::Passthrough => RouteIntent::Passthrough,
            RouteDecision::ListCapabilities => RouteIntent::ListCapabilities,
            RouteDecision::QueryCurrent => RouteIntent::QueryCurrent,
            RouteDecision::SearchSessions { .. } => RouteIntent::SearchSessions,
            RouteDecision::StopCurrent => RouteIntent::StopCurrent,
            RouteDecision::CompactCurrent => RouteIntent::CompactCurrent,
            RouteDecision::ListWorkspaces => RouteIntent::ListWorkspaces,
            RouteDecision::ListSessions => RouteIntent::ListSessions,
            RouteDecision::ListModels => RouteIntent::ListModels,
            RouteDecision::ListEfforts => RouteIntent::ListEfforts,
            RouteDecision::ListRunning => RouteIntent::ListRunning,
            RouteDecision::SwitchModel { .. } => RouteIntent::SwitchModel,
            RouteDecision::SwitchWorkspace { task, .. }
            | RouteDecision::SwitchSession { task, .. } => {
                if task.is_some() {
                    RouteIntent::SwitchAndTask
                } else {
                    match self {
                        RouteDecision::SwitchSession { .. } => RouteIntent::SwitchSession,
                        _ => RouteIntent::SwitchWorkspace,
                    }
                }
            }
            RouteDecision::NewSession { .. } => RouteIntent::NewSession,
            RouteDecision::Control { .. } => RouteIntent::Control,
            RouteDecision::AmbiguousWorkspace { .. }
            | RouteDecision::ConfirmWorkspace { .. }
            | RouteDecision::TargetNotFound { .. } => RouteIntent::SwitchWorkspace,
            RouteDecision::AmbiguousSession { .. } | RouteDecision::ConfirmSession { .. } => {
                RouteIntent::SwitchSession
            }
            RouteDecision::SelectCandidate { .. } => RouteIntent::SelectCandidate,
            RouteDecision::CancelPending => RouteIntent::CancelPending,
            RouteDecision::OrphanOption => RouteIntent::OrphanOption,
        }
    }

    /// True when the bridge fully handles the message itself.
    pub fn is_bridge_handled(&self) -> bool {
        !matches!(self, RouteDecision::Passthrough)
    }
}

const POLITE_PREFIXES: &[&str] = &[
    "麻烦你", "麻烦", "请帮我", "帮我", "帮忙", "请", "我想", "我要", "能不能", "可以",
];

const QUERY_CURRENT: &[&str] = &[
    "当前在哪个项目",
    "现在在哪个项目",
    "当前是哪个项目",
    "现在是哪个项目",
    "在哪个项目",
    "当前项目",
    "现在在哪个目录",
    "当前目录",
    "当前工作区",
    "现在是哪个会话",
    "当前是哪个会话",
    "在哪个会话",
    "当前会话",
    "当前绑定",
    "现在绑定",
    "现在用的是什么模型",
    "现在用什么模型",
    "当前用的是什么模型",
    "当前用什么模型",
    "当前模型",
    "我现在在哪",
    "现在在哪",
    "where am i",
    "current workspace",
    "current project",
];

const LIST_WORKSPACES: &[&str] = &[
    "有哪些项目",
    "有什么项目",
    "项目列表",
    "列出项目",
    "列一下项目",
    "有哪些工作区",
    "工作区列表",
    "工作目录列表",
    "有哪些工作目录",
    "工作目录有哪些",
    "list workspaces",
    "list projects",
];

const LIST_SESSIONS: &[&str] = &[
    "有哪些会话",
    "会话列表",
    "列出会话",
    "列一下会话",
    "有哪些对话",
    "list sessions",
];

const LIST_MODELS: &[&str] = &[
    "有哪些模型",
    "有什么模型",
    "模型列表",
    "列出模型",
    "列一下模型",
    "可用模型",
    "可选模型",
    "能用哪些模型",
    "有哪些可用模型",
    "list models",
];

const NEW_SESSION: &[&str] = &[
    "新开一个会话",
    "新开会话",
    "新建一个会话",
    "新建会话",
    "开个新会话",
    "开一个新会话",
    "重新开一个会话",
    "新开一个对话",
    "新建对话",
    "new session",
    "开会话",
    "开始会话",
    "开启会话",
    "开个会话",
    "开始干活",
];

/// Strong switch triggers: the user is unambiguously asking to move.
const STRONG_TRIGGERS: &[&str] = &[
    "切换到", "切换至", "切到", "切至", "换到", "转到", "switch to", "switch", "go to",
    "goto",
];

/// Weak triggers: only a switch when a known target (or 项目/目录 marker)
/// follows, so "去吃饭" stays an ordinary message.
const WEAK_TRIGGERS: &[&str] = &["打开", "进入", "去", "到", "open"];

const SESSION_TRIGGERS: &[&str] = &[
    "切换到会话",
    "切到会话",
    "接管会话",
    "恢复会话",
    "打开会话",
    "继续会话",
    "切回会话",
    "switch session",
    "resume session",
];

const TARGET_SUFFIXES: &[&str] = &["项目里", "目录里", "工作区里", "项目", "目录", "工作区", "repo", "仓库"];

const TASK_STARTERS: &[&str] = &[
    "然后", "接着", "顺便", "再", "并", "把", "帮我", "帮忙", "做", "修", "看", "查", "写",
    "改", "跑", "执行", "处理", "完成", "实现", "添加", "删除", "检查", "分析", "生成",
    "创建", "更新", "运行", "测试", "部署", "提交", "回复", "告诉", "找", "搜", "读",
    "打开", "继续", "开始", "fix", "run", "check", "add", "update", "create",
];

fn normalize(text: &str) -> String {
    text.trim()
        .trim_matches(|c: char| matches!(c, '。' | '！' | '!' | '？' | '?' | '～' | '~'))
        .trim()
        .to_string()
}

fn strip_polite(text: &str) -> &str {
    let mut rest = text.trim();
    loop {
        let mut stripped = false;
        for prefix in POLITE_PREFIXES {
            if let Some(next) = rest.strip_prefix(prefix) {
                rest = next.trim_start();
                stripped = true;
            }
        }
        if !stripped {
            return rest;
        }
    }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    let lower = haystack.to_lowercase();
    needles.iter().any(|n| lower.contains(&n.to_lowercase()))
}

/// Verbs that ask the bridge to enumerate its own pointer table
/// (projects / sessions). Before a task is confirmed, these are
/// answered by the bridge itself — they must never be routed into a
/// harness session, where answering them costs a full model turn.
const LIST_VERBS: &[&str] = &[
    "列出", "列一下", "列举", "罗列", "查看", "看看", "显示", "展示", "有哪些", "有什么",
    "都有什么", "都有啥", "给我看", "发给我", "告诉我", "可选", "能用", "可用", "支持哪些",
    "可以选择", "能选", "list", "show",
];

const WORKSPACE_OBJECTS: &[&str] = &["工作项目", "工作目录", "项目", "工作区", "仓库"];
const SESSION_OBJECTS: &[&str] = &["会话", "对话"];
const MODEL_OBJECTS: &[&str] = &["模型"];

/// Words that turn an enumeration-looking sentence into real work on
/// contents ("列出项目里的文件", "查看会话里的报错", "总结所有会话").
/// Those are determined tasks and belong in the harness session.
const CONTENT_TASK_MARKERS: &[&str] = &[
    "文件", "代码", "bug", "报错", "日志", "总结", "原因", "内容", "改动", "diff",
    "提交记录", "分支", "修", "改一下", "删除", "分析",
    "编译", "构建", "打包", "测试", "运行", "跑", "部署", "提交", "发布",
    "依赖", "接口", "路由", "导出", "readme", "git", "状态", "配置",
    "添加", "新增", "实现", "重构", "优化", "翻译", "解释", "介绍",
    "创建", "新建", "窗口", "记录", "组件", "函数", "模块", "功能",
];

/// News about models is a task for the current executor. The word "模型"
/// alone must not let the translator reopen the executor's model picker.
fn is_model_news_task(body: &str) -> bool {
    contains_any(body, &["模型", "model"])
        && (contains_any(body, &[
            "发布", "推出", "上线", "面世", "问世", "开源", "新出", "新发", "上新",
            "新闻", "最新动态", "release", "launch", "announced",
        ]) || (contains_any(body, &["新模型", "new models"])
            && contains_any(body, &["今天", "今日", "昨天", "昨日", "本周", "这周", "最近", "近期", "today", "this week"])))
}

fn has_path_or_file_hint(body: &str) -> bool {
    body.contains('/') || body.contains('\\') || {
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '.' && chars.peek().is_some_and(|n| n.is_ascii_alphabetic()) {
                return true;
            }
        }
        false
    }
}

/// Compositional list-query detection: a list verb (or 所有/全部
/// quantifier, or a 列表 suffix) plus the object being enumerated,
/// in any order with filler words between — "列出所有的工作项目",
/// "这个项目下都有哪些会话", "项目有哪些" all count. Contiguous
/// phrase matching missed exactly those natural phrasings, which is
/// how they used to leak into DSH.
fn is_enumeration_query(body: &str, objects: &[&str]) -> bool {
    if contains_any(body, CONTENT_TASK_MARKERS) || has_path_or_file_hint(body) {
        return false;
    }
    if !contains_any(body, objects) {
        return false;
    }
    contains_any(body, LIST_VERBS)
        || contains_any(body, &["所有", "全部", "列表"])
}

/// Split the text after a matched target into (task). Leading separators,
/// target suffixes （项目/目录/…) and connectors are consumed; the task
/// itself is preserved verbatim from its first meaningful character.
fn extract_task(after_target: &str) -> Option<String> {
    let mut rest = after_target.trim_start();
    loop {
        let before = rest;
        rest = rest.trim_start_matches(|c: char| {
            matches!(c, '，' | ',' | '。' | '；' | ';' | '：' | ':' | '、' | ' ' | '　')
        });
        for suffix in TARGET_SUFFIXES {
            if let Some(next) = rest.strip_prefix(suffix) {
                // Only consume a suffix when what follows looks like a
                // task or nothing; "项目管理" is a name, not a suffix.
                let next = next.trim_start();
                if next.is_empty()
                    || next.starts_with(|c: char| matches!(c, '，' | ',' | '。' | '；' | ';' | '：' | ':'))
                    || TASK_STARTERS.iter().any(|t| next.starts_with(t))
                {
                    rest = next;
                }
                break;
            }
        }
        for connector in ["然后", "接着", "顺便", "再"] {
            if let Some(next) = rest.strip_prefix(connector) {
                rest = next.trim_start();
                break;
            }
        }
        if rest == before {
            break;
        }
    }
    sanitize_task(Some(rest.trim().to_string()))
}

/// Score a free-text query against one workspace: exact id (100) >
/// alias (96) > name (95) > normalized name/path (92) > prefix (80) > contains (70).
/// Opaque workspace ids are never fuzzy-matched (so "7" never matches UUIDs).
pub fn score_workspace_query(query: &str, workspace: &WorkspaceRef) -> u8 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0;
    }
    let q_norm = normalize_target_key(&q);
    let mut best = 0u8;
    if let Some(id) = &workspace.id {
        if q == id.trim().to_lowercase() {
            best = 100;
        }
    }
    let allow_fuzzy = q_norm.chars().count() >= 2;
    for (name, base) in workspace.match_names() {
        let n = name.trim().to_lowercase();
        if n.is_empty() {
            continue;
        }
        let n_norm = normalize_target_key(&n);
        let score = if q == n {
            base
        } else if !q_norm.is_empty() && q_norm == n_norm {
            // Handles WeCom dropping underscores: "DSHTMP" == "dsh_tmp".
            92
        } else if allow_fuzzy && (n.starts_with(&q) || q.starts_with(&n) || (!n_norm.is_empty() && (n_norm.starts_with(&q_norm) || q_norm.starts_with(&n_norm)))) {
            80
        } else if allow_fuzzy && (n.contains(&q) || (!n_norm.is_empty() && n_norm.contains(&q_norm))) {
            70
        } else {
            0
        };
        best = best.max(score);
    }
    best
}

pub fn rank_workspaces(query: &str, workspaces: &[WorkspaceRef]) -> Vec<ScoredWorkspace> {
    let mut scored: Vec<ScoredWorkspace> = workspaces
        .iter()
        .map(|w| ScoredWorkspace { workspace: w.clone(), score: score_workspace_query(query, w) })
        .filter(|s| s.score >= 70)
        .collect();
    scored.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.workspace.name.cmp(&b.workspace.name)));
    scored
}

fn rank_sessions(query: &str, sessions: &[SessionRef]) -> Vec<ScoredSession> {
    let q = query.trim().to_lowercase();
    let mut scored: Vec<ScoredSession> = sessions
        .iter()
        .map(|s| {
            let title = s.title.trim().to_lowercase();
            let score = if q == s.id.to_lowercase() {
                100
            } else if !q.is_empty() && q == title {
                95
            } else if !q.is_empty() && (title.starts_with(&q) || q.starts_with(&title)) && !title.is_empty() {
                80
            } else if !q.is_empty() && (title.contains(&q) || q.contains(&title)) && !title.is_empty() {
                70
            } else {
                0
            };
            ScoredSession { session: s.clone(), score }
        })
        .filter(|s| s.score >= 70)
        .collect();
    scored.sort_by(|a, b| b.score.cmp(&a.score));
    scored
}

/// Decide from ranked candidates: a clear winner switches, near-ties ask.
fn decide_workspaces(ranked: Vec<ScoredWorkspace>, task: Option<String>) -> RouteDecision {
    match ranked.len() {
        0 => RouteDecision::Passthrough,
        1 => RouteDecision::SwitchWorkspace { workspace: ranked[0].workspace.clone(), task },
        _ => {
            let top = ranked[0].score;
            let second = ranked[1].score;
            if top >= 90 && top.saturating_sub(second) >= 10 {
                RouteDecision::SwitchWorkspace { workspace: ranked[0].workspace.clone(), task }
            } else {
                RouteDecision::AmbiguousWorkspace {
                    candidates: ranked,
                    task,
                }
            }
        }
    }
}

fn decide_sessions(ranked: Vec<ScoredSession>, task: Option<String>) -> RouteDecision {
    match ranked.len() {
        0 => RouteDecision::Passthrough,
        1 => RouteDecision::SwitchSession { session: ranked[0].session.clone(), task },
        _ => {
            let top = ranked[0].score;
            let second = ranked[1].score;
            if top >= 90 && top.saturating_sub(second) >= 10 {
                RouteDecision::SwitchSession { session: ranked[0].session.clone(), task }
            } else {
                RouteDecision::AmbiguousSession {
                    candidates: ranked,
                    task,
                }
            }
        }
    }
}

/// Find a known workspace name occurring right after the trigger. Returns
/// ranked matches plus the text following the best match (for task split).
fn match_workspace_occurrence<'a>(
    after_trigger: &'a str,
    workspaces: &[WorkspaceRef],
) -> Option<(Vec<ScoredWorkspace>, &'a str)> {
    let lower = after_trigger.to_lowercase();
    let mut hits: Vec<(ScoredWorkspace, usize, usize)> = Vec::new(); // (scored, start, end)
    for workspace in workspaces {
        let mut best: Option<(u8, usize, usize)> = None;
        for (name, base) in workspace.match_names() {
            let needle = name.trim().to_lowercase();
            if needle.chars().count() < 2 {
                continue;
            }
            if let Some(start) = lower.find(&needle) {
                // The target must be near the front; a project mentioned
                // deep inside a task sentence is not a switch target.
                if start > 24 {
                    continue;
                }
                let end = start + needle.len();
                let candidate = (base, start, end);
                if best.map(|b| candidate.0 > b.0).unwrap_or(true) {
                    best = Some(candidate);
                }
            }
        }
        if let Some((score, start, end)) = best {
            hits.push((ScoredWorkspace { workspace: workspace.clone(), score }, start, end));
        }
    }
    if hits.is_empty() {
        return None;
    }
    hits.sort_by(|a, b| b.0.score.cmp(&a.0.score).then_with(|| a.1.cmp(&b.1)));
    let end = hits[0].2;
    // Byte offsets come from the lowercased copy; for the ASCII/CJK names
    // we match, lowercasing preserves byte length. Guard anyway.
    let rest = after_trigger.get(end..).unwrap_or("");
    Some((hits.into_iter().map(|h| h.0).collect(), rest))
}

/// Extract the would-be target phrase when no known name matched, e.g.
/// "切到 foobar 项目把 bug 修了" -> ("foobar", Some("把 bug 修了")).
fn extract_query_and_task(after_trigger: &str) -> (String, Option<String>) {
    let mut cut = after_trigger.len();
    for sep in ['，', ',', '。', '；', ';', '：', ':'] {
        if let Some(idx) = after_trigger.find(sep) {
            cut = cut.min(idx);
        }
    }
    for suffix in TARGET_SUFFIXES {
        if let Some(idx) = after_trigger.find(suffix) {
            cut = cut.min(idx);
        }
    }
    for starter in TASK_STARTERS {
        if let Some(idx) = after_trigger.find(starter) {
            if idx > 0 {
                cut = cut.min(idx);
            }
        }
    }
    let query = after_trigger[..cut].trim().to_string();
    let rest = &after_trigger[cut..];
    (query, extract_task(rest))
}

fn parse_workspace_switch(
    after_trigger: &str,
    strong: bool,
    workspaces: &[WorkspaceRef],
) -> RouteDecision {
    let after = after_trigger.trim_start();
    if let Some((ranked, rest)) = match_workspace_occurrence(after, workspaces) {
        // Weak trigger + a name buried after other words is a mention,
        // not a switch ("去看看 camera 的代码" still routes: name is
        // right after the trigger; "去吃饭顺便看 camera" does not).
        return decide_workspaces(ranked, extract_task(rest));
    }
    let (query, task) = extract_query_and_task(after);
    if query.is_empty() {
        return RouteDecision::Passthrough;
    }
    let ranked = rank_workspaces(&query, workspaces);
    if !ranked.is_empty() {
        return decide_workspaces(ranked, task);
    }
    let has_project_marker = TARGET_SUFFIXES.iter().any(|s| after.contains(s));
    if strong || has_project_marker {
        RouteDecision::TargetNotFound { query, task }
    } else {
        RouteDecision::Passthrough
    }
}

fn parse_session_switch(after_trigger: &str, sessions: &[SessionRef]) -> RouteDecision {
    let after = after_trigger.trim_start();
    // Title occurrence near the front.
    let lower = after.to_lowercase();
    let mut hits: Vec<(ScoredSession, usize)> = Vec::new();
    for session in sessions {
        let title = session.title.trim().to_lowercase();
        if title.chars().count() >= 2 {
            if let Some(start) = lower.find(&title) {
                if start <= 24 {
                    hits.push((
                        ScoredSession { session: session.clone(), score: 95 },
                        start + title.len(),
                    ));
                }
            }
        }
        if lower.starts_with(&session.id.to_lowercase()) {
            hits.push((
                ScoredSession { session: session.clone(), score: 100 },
                session.id.len(),
            ));
        }
    }
    if !hits.is_empty() {
        hits.sort_by(|a, b| b.0.score.cmp(&a.0.score));
        let end = hits[0].1;
        let rest = after.get(end..).unwrap_or("");
        return decide_sessions(hits.into_iter().map(|h| h.0).collect(), extract_task(rest));
    }
    let (query, task) = extract_query_and_task(after);
    if query.is_empty() {
        return RouteDecision::ListSessions;
    }
    let ranked = rank_sessions(&query, sessions);
    if ranked.is_empty() {
        RouteDecision::TargetNotFound { query, task }
    } else {
        decide_sessions(ranked, task)
    }
}

fn is_current_query(body: &str) -> bool {
    if contains_any(
        body,
        &["修", "改", "删除", "创建", "跑", "执行", "bug", "功能", "模块", "位置", "配置"],
    ) {
        return false;
    }
    if contains_any(body, QUERY_CURRENT) {
        return true;
    }
    let has_object = contains_any(
        body,
        &["工作目录", "工作项目", "工作区", "项目", "目录", "仓库", "会话", "对话", "模型"],
    );
    let has_which = contains_any(body, &["哪个", "哪一个", "哪儿", "哪里", "什么"]);
    let has_now = contains_any(body, &["当前", "现在", "目前", "我们", "我"]);
    has_object && has_which && has_now
}

fn find_after_ci<'a>(body: &'a str, trigger: &str) -> Option<&'a str> {
    if let Some(idx) = body.find(trigger) {
        return body.get(idx + trigger.len()..);
    }
    let needle = trigger.to_lowercase();
    for (byte_idx, _) in body.char_indices() {
        let candidate = &body[byte_idx..];
        let lower = candidate.to_lowercase();
        if lower.starts_with(&needle) {
            let matched_chars = trigger.chars().count();
            let end_offset = candidate
                .char_indices()
                .nth(matched_chars)
                .map(|(i, _)| i)
                .unwrap_or(candidate.len());
            return candidate.get(end_offset..);
        }
    }
    None
}


/// "哪些任务在跑 / 正在执行的会话 / 任务起了没" style status asks.
/// Narrow: must mention running/executing plus a task/session object,
/// or be an exact short phrase, so real work is never hijacked.
pub fn is_running_query(text: &str) -> bool {
    let t = text.trim().trim_matches(|c: char| "？?。！! ".contains(c));
    if matches!(
        t,
        "任务起了没" | "任务起来没" | "起了没" | "跑起来没" | "在跑吗" | "正在跑吗"
            | "running" | "list running"
    ) {
        return true;
    }
    // Action verbs mean determined work, not a status query.
    if ["修", "重启", "改", "写", "实现", "优化", "停", "取消", "杀"].iter().any(|v| t.contains(v)) {
        return false;
    }
    let running = ["正在执行", "正在运行", "在跑", "运行中", "执行中", "跑着", "running"];
    if ["端口","进程","服务","部署","服务器"].iter().any(|s|t.contains(s)) {return false;}
    let object = ["任务", "会话", "对话", "项目", "工作区", "session", "task"];
    t.chars().count() <= 24
        && running.iter().any(|r| t.to_lowercase().contains(r))
        && object.iter().any(|o| t.to_lowercase().contains(o))
}

/// Rule-based parse. Ordinary tasks return [`RouteDecision::Passthrough`]
/// untouched — mentioning a project mid-task never hijacks the message.
pub fn parse_route(
    text: &str,
    workspaces: &[WorkspaceRef],
    sessions: &[SessionRef],
) -> RouteDecision {
    let normalized = normalize(text);
    if normalized.is_empty() {
        return RouteDecision::Passthrough;
    }
    let body = strip_polite(&normalized);

    // Bare option replies belong to a numbered list; with no list
    // active (the service consumes those first) they are never work.
    if is_option_reply(body) || is_filler_only(body) {
        return RouteDecision::OrphanOption;
    }
    if crate::gateway::capabilities::is_capability_query(body) {
        return RouteDecision::ListCapabilities;
    }
    // Session search / stop / compact are bridge control operations
    // backed by real DSH APIs; they never become prompt text.
    for trigger in ["搜索会话", "搜一下会话", "查找会话", "找一下会话", "search sessions"] {
        if let Some(rest) = find_after_ci(body, trigger) {
            let query = rest.trim().trim_start_matches(['：', ':', ' ']).trim();
            if !query.is_empty() {
                return RouteDecision::SearchSessions { query: query.to_string() };
            }
        }
    }
    if matches!(
        body,
        "停一下" | "停止" | "停止当前任务" | "停掉当前任务" | "中止当前任务" | "取消当前任务" | "别做了" | "stop"
    ) {
        return RouteDecision::StopCurrent;
    }
    if matches!(
        body,
        "压缩上下文" | "压缩一下上下文" | "压缩会话" | "压缩一下会话" | "compact" | "/compact"
    ) {
        return RouteDecision::CompactCurrent;
    }

    // Exact pointer-table queries stay high priority unless content markers
    // veto them ("列出项目里的文件" is determined work, not a list query).
    let model_news = is_model_news_task(body);
    let content_task = model_news || contains_any(body, CONTENT_TASK_MARKERS) || has_path_or_file_hint(body);
    // Running sessions/tasks: bridge answers from DSH session state,
    // never dispatched as work ("哪些任务在跑" is a status query).
    if is_running_query(body) {
        return RouteDecision::ListRunning;
    }
    // Effort talk in any phrasing ("模型强度", "强度有哪些", "effort")
    // is a bridge query with options — never a task, never a card.
    if crate::gateway::guide::is_effort_query(body) {
        return RouteDecision::ListEfforts;
    }
    if !content_task && contains_any(body, LIST_MODELS) {
        return RouteDecision::ListModels;
    }
    if !content_task && contains_any(body, LIST_SESSIONS) {
        return RouteDecision::ListSessions;
    }
    if !content_task && contains_any(body, LIST_WORKSPACES) {
        return RouteDecision::ListWorkspaces;
    }
    if let Some(decision) = parse_control_ops(body) {
        return decision;
    }
    for trigger in NEW_SESSION {
        if let Some(rest) = find_after_ci(body, trigger) {
            return RouteDecision::NewSession { task: extract_task(rest) };
        }
    }
    for trigger in SESSION_TRIGGERS {
        if let Some(rest) = strip_trigger(body, trigger) {
            return parse_session_switch(rest, sessions);
        }
    }
    // "在 camera 项目里把 bug 修了" — location-first phrasing.
    if let Some(rest) = body.strip_prefix('在') {
        if TARGET_SUFFIXES.iter().any(|s| rest.contains(s)) {
            if let Some((ranked, after)) = match_workspace_occurrence(rest, workspaces) {
                return decide_workspaces(ranked, extract_task(after));
            }
        }
    }
    for trigger in STRONG_TRIGGERS {
        if let Some(rest) = strip_trigger(body, trigger) {
            return parse_workspace_switch(rest, true, workspaces);
        }
    }
    // Compositional list queries run after explicit switch/new-session
    // triggers (so "切到 camera 后列出所有会话" preserves the switch)
    // and before QUERY_CURRENT (so "当前项目下的对话有哪些" lists
    // sessions rather than answering only "当前项目").
    if !content_task && is_enumeration_query(body, MODEL_OBJECTS) {
        return RouteDecision::ListModels;
    }
    if !content_task && is_enumeration_query(body, SESSION_OBJECTS) {
        return RouteDecision::ListSessions;
    }
    if !content_task && is_enumeration_query(body, WORKSPACE_OBJECTS) {
        return RouteDecision::ListWorkspaces;
    }
    if !model_news && is_current_query(body) {
        return RouteDecision::QueryCurrent;
    }
    for trigger in WEAK_TRIGGERS {
        if let Some(rest) = strip_trigger(body, trigger) {
            return parse_workspace_switch(rest, false, workspaces);
        }
    }
    RouteDecision::Passthrough
}


/// Parse compound control instructions clause by clause. Returns a
/// decision only when a model and/or effort switch is present — plain
/// "新建会话" keeps the existing NewSession flow. Clauses that are not
/// control operations become the task, verbatim.
fn parse_control_ops(body: &str) -> Option<RouteDecision> {
    let mut ops = ControlOps::default();
    let mut task_clauses: Vec<&str> = Vec::new();
    for clause in body.split(['，', ',', '；', ';', '。']) {
        let clause = clause.trim();
        if clause.is_empty() {
            continue;
        }
        let c = strip_polite(clause).trim_start_matches("然后").trim_start();
        let lower = c.to_lowercase();
        if NEW_SESSION.iter().any(|t| lower.contains(&t.to_lowercase())) {
            ops.new_session = true;
            continue;
        }
        if matches!(c, "在当前工作目录" | "当前工作目录" | "在当前目录" | "当前目录" | "在当前项目" | "当前项目")
        {
            ops.current_dir = true;
            continue;
        }
        if c.contains("强度") || lower.contains("effort") {
            if let Some(value) = crate::gateway::guide::parse_effort_value(c) {
                ops.effort = Some(value);
                continue;
            }
            if ["切换", "切到", "换到", "调到", "设为", "改为"]
                .iter()
                .any(|v| c.contains(v))
            {
                match extract_switch_value(c) {
                    Some(value) => {
                        ops.effort = Some(normalize_effort(&value));
                        continue;
                    }
                    // "切换一下强度" with no value: list the levels.
                    None => return Some(RouteDecision::ListEfforts),
                }
            }
        }
        if c.contains("模型")
            && ["切换", "切到", "换到", "换成", "改用", "换个", "换一个"]
                .iter()
                .any(|v| c.contains(v))
        {
            match extract_switch_value(c) {
                Some(value) => {
                    ops.model_query = Some(value);
                    continue;
                }
                // "你好，切换一下模型": no target named — list models
                // for a numbered pick. The whole message is control;
                // the greeting is consumed here, never a task.
                None => return Some(RouteDecision::ListModels),
            }
        }
        // Only explicit work clauses ride along; greetings/filler and
        // leftover fragments of a control sentence are consumed.
        if is_explicit_work(clause) {
            task_clauses.push(clause);
        }
    }
    if ops.model_query.is_none() && ops.effort.is_none() {
        return None;
    }
    let task = sanitize_task(Some(task_clauses.join("，")));
    Some(RouteDecision::Control { ops, task })
}

/// "模型切换到那个16" -> "16"; "强度切换到 max" -> "max".
fn extract_switch_value(clause: &str) -> Option<String> {
    let mut rest = clause;
    let mut found = false;
    for marker in ["切换到", "切到", "换到", "换成", "调到", "设为", "改为", "改用", "到", "为", "用"] {
        if let Some(idx) = rest.find(marker) {
            rest = &rest[idx + marker.len()..];
            found = true;
            break;
        }
    }
    if !found {
        return None;
    }
    let value = rest
        .trim()
        .trim_start_matches("那个")
        .trim_start_matches("这个")
        .trim()
        .trim_matches(|ch: char| matches!(ch, '。' | '！' | '!' | '？' | '?' | ' ' | '　'))
        .to_string();
    if value.is_empty() { None } else { Some(value) }
}

fn normalize_effort(value: &str) -> String {
    match value.trim().to_lowercase().as_str() {
        "最高" | "最大" | "拉满" => "max".to_string(),
        "高" => "high".to_string(),
        "中" | "中等" => "medium".to_string(),
        "低" => "low".to_string(),
        other => other.to_string(),
    }
}

fn strip_trigger<'a>(body: &'a str, trigger: &str) -> Option<&'a str> {
    if let Some(rest) = body.strip_prefix(trigger) {
        return Some(rest.trim_start());
    }
    let lower = body.to_lowercase();
    let needle = trigger.to_lowercase();
    if lower.starts_with(&needle) {
        return body.get(needle.len()..).map(|s| s.trim_start());
    }
    None
}


/// True for a bare option/confirmation reply: a number ("3", "第2个",
/// "选3", "二号"), or an option word alone （默认/跳过/上一步/取消/
/// 确认/好/是/开始）, or an effort word alone (max/高）. Such text is
/// an answer to a numbered list — once consumed it must never be
/// re-delivered to DSH as a task, and with no list active it is
/// answered by the bridge, never dispatched.
pub fn is_option_reply(text: &str) -> bool {
    let t = text
        .trim()
        .trim_matches(|c: char| matches!(c, '。' | '！' | '!' | '？' | '?' | ' ' | '　'))
        .to_lowercase();
    if t.is_empty() {
        return false;
    }
    if matches!(
        t.as_str(),
        "默认" | "跳过" | "就默认" | "用默认" | "skip" | "default" | "上一步" | "返回"
            | "改选" | "重选" | "回退" | "back" | "取消" | "算了" | "不用了" | "退出"
            | "cancel" | "确认" | "确定" | "好" | "好的" | "是" | "是的" | "可以" | "行"
            | "对" | "就这样" | "开始" | "开始吧" | "yes" | "ok" | "okay" | "yep"
            | "low" | "medium" | "high" | "max" | "低" | "中" | "高" | "最低" | "中等"
            | "最高" | "最大" | "拉满"
    ) {
        return true;
    }
    // Numbered forms only: digits (optionally 第/选 prefix, 个/号 suffix)
    // or a single Chinese numeral. parse_confirmation_reply with a
    // generous count does the shape check.
    parse_confirmation_reply(&t, 999).is_some()
}

/// A task candidate is real work only when it is non-empty and not a
/// bare option reply. Every path that stores or delivers a task runs
/// through here, so a consumed number can never leak into DSH.
pub fn sanitize_task(task: Option<String>) -> Option<String> {
    task.map(|t| {
        t.trim()
            .trim_start_matches("然后")
            .trim_start_matches("接着")
            .trim()
            .to_string()
    })
    .filter(|t| !t.is_empty() && !is_option_reply(t) && !is_filler_only(t))
}

/// Greetings / politeness / filler with no work content: "你好",
/// "您好呀", "谢谢", "麻烦了", "请", "帮我" alone. A control message
/// carrying only filler besides the control words is consumed whole
/// by the control layer; the filler never becomes a task prompt.
pub fn is_filler_only(text: &str) -> bool {
    let mut t = text.trim().to_lowercase();
    loop {
        let before = t.clone();
        for w in [
            "你好", "您好", "哈喽", "hello", "hi", "谢谢", "感谢", "麻烦了", "麻烦",
            "辛苦了", "请", "帮我", "帮忙", "一下", "一下子", "呀", "啊", "呢", "哦",
            "嗯", "好的", "好", "ok",
        ] {
            if let Some(rest) = t.strip_prefix(w) {
                t = rest.trim_start_matches(|c: char| {
                    matches!(c, '，' | ',' | '。' | '！' | '!' | '？' | '?' | ' ' | '　' | '～' | '~')
                }).to_string();
            }
        }
        if t == before {
            break;
        }
    }
    t.is_empty()
}

/// Explicit work content: a clause the user clearly gave as work
/// (work verb or content object), not leftover filler from a control
/// sentence. Only such clauses may ride along as a task, and only
/// after the confirmation card shows them verbatim.
fn is_explicit_work(clause: &str) -> bool {
    if is_filler_only(clause) || is_option_reply(clause) {
        return false;
    }
    let lower = clause.to_lowercase();
    contains_any(&lower, CONTENT_TASK_MARKERS)
        || [
            "把", "修", "改", "写", "跑", "查", "看", "做", "实现", "添加", "删除",
            "检查", "分析", "生成", "创建", "更新", "运行", "测试", "部署", "提交",
            "找", "搜", "读", "打开", "继续", "聊聊", "讨论", "整理", "导出",
            "fix", "run", "check", "add", "update", "create",
        ]
        .iter()
        .any(|v| lower.contains(v))
}

/// Parse a numbered confirmation reply: "2", "第2个", "选2", "二号",
/// "切换到7", "切到第 7 个", "换到 3". Returns a 0-based index within `count`.
pub fn parse_confirmation_reply(text: &str, count: usize) -> Option<usize> {
    let normalized = normalize(text);
    let mut t = strip_polite(&normalized).trim();
    for prefix in [
        "切换到", "切换至", "切到", "切至", "换到", "转到", "进入", "打开", "接管", "恢复", "选择",
        "去", "选",
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest.trim_start();
            break;
        }
    }
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    let n: Option<usize> = if !digits.is_empty()
        && t.chars().all(|c| c.is_ascii_digit() || "第个号选 ".contains(c))
    {
        digits.parse().ok()
    } else {
        let stripped = t
            .strip_prefix('第')
            .unwrap_or(t)
            .trim_end_matches(|c| matches!(c, '个' | '号' | ' '))
            .trim();
        match stripped {
            "一" => Some(1),
            "二" => Some(2),
            "三" => Some(3),
            "四" => Some(4),
            "五" => Some(5),
            "六" => Some(6),
            "七" => Some(7),
            "八" => Some(8),
            "九" => Some(9),
            "十" => Some(10),
            _ => None,
        }
    };
    match n {
        Some(n) if n >= 1 && n <= count => Some(n - 1),
        _ => None,
    }
}

/// Affirmative reply to a pre-dispatch confirmation ("确认"/"好"/"是").
/// Exact-match only: "好，帮我改一下" is a new task, not a confirmation.
pub fn parse_dispatch_confirmation(text: &str) -> bool {
    matches!(
        normalize(text).trim().to_lowercase().as_str(),
        "确认" | "确定" | "好" | "好的" | "是" | "是的" | "可以" | "行" | "对" | "就这样"
            | "开始" | "开始吧" | "yes" | "ok" | "okay" | "yep"
    )
}

/// Stricter confirmation for high-impact actions (e.g. switching outside
/// registered/allowed workspace roots).
pub fn parse_strict_confirmation(text: &str) -> bool {
    matches!(
        normalize(text).trim().to_lowercase().as_str(),
        "确认" | "确定" | "是" | "是的" | "好的" | "yes" | "ok" | "okay"
    )
}

/// True when a message inside an already-bound session is clearly a large
/// task/code/log dump where skipping the small-model router saves latency
/// without risking missed natural-language routing commands.
pub fn is_obvious_task_for_model_skip(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.contains("```") || trimmed.chars().count() > 240 || trimmed.lines().count() >= 5
}

/// True when the message *might* be a routing instruction but the rules
/// could not settle it — the only case worth spending a model call on.
/// Clear rule hits and clear ordinary tasks never call the API.
pub fn looks_like_routing(text: &str, workspaces: &[WorkspaceRef]) -> bool {
    let normalized = normalize(text);
    let body = strip_polite(&normalized);
    if is_model_news_task(body) {
        return false;
    }
    let lower = body.to_lowercase();
    let hints = [
        "切", "换个项目", "换项目", "另一个项目", "别的项目", "项目里", "目录里", "工作区",
        "工作目录", "目录", "文件夹", "哪个目录", "哪个项目", "哪个会话", "哪一个", "模型",
        "会话", "对话", "switch", "workspace", "model",
        // Enumeration queries must reach the bridge even when the rule
        // phrasing is novel; the translator classifies them as
        // list_workspaces/list_sessions instead of passthrough.
        "列出", "列一下", "列举", "有哪些", "所有项目", "全部项目", "工作项目",
        "所有会话", "全部会话", "项目列表", "会话列表", "模型切换", "切换模型", "强度切换", "推理强度", "effort",
        "有哪些功能", "你能做什么", "帮助", "搜索会话", "压缩上下文", "压缩", "停止当前任务", "停一下", "停掉", "在跑", "运行中", "模型强度", "思考强度", "强度", "开会话", "开始会话", "开启会话",
    ];
    if hints.iter().any(|h| lower.contains(h)) {
        return true;
    }
    if !is_obvious_task_for_model_skip(text)
        && contains_any(body, &["上次", "之前", "刚才", "接着", "那个", "继续", "交给", "调一下", "换一下"])
    {
        return true;
    }
    // A known workspace name at the very start, e.g. "camera 那个 bug…"
    // is still probably a task; only treat "camera 项目…" as routing.
    workspaces.iter().any(|w| {
        w.match_names().iter().any(|(name, _)| {
            let n = name.trim().to_lowercase();
            n.chars().count() >= 2
                && lower.starts_with(&n)
                && TARGET_SUFFIXES.iter().any(|s| lower[n.len()..].trim_start().starts_with(s))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspaces() -> Vec<WorkspaceRef> {
        vec![
            WorkspaceRef::new(Some("ws-camera".into()), "camera".into(), "/home/u/camera".into()),
            WorkspaceRef::new(Some("ws-bot".into()), "dsh-bot".into(), "/home/u/dsh-bot".into()),
            WorkspaceRef::new(Some("ws-test-a".into()), "test".into(), "/home/u/a/test".into()),
            WorkspaceRef::new(Some("ws-test-b".into()), "test".into(), "/home/u/b/test".into()),
        ]
    }

    fn sessions() -> Vec<SessionRef> {
        vec![
            SessionRef { id: "s1".into(), title: "修水平仪".into(), cwd: Some("/home/u/camera".into()) },
            SessionRef { id: "s2".into(), title: "写文档".into(), cwd: Some("/home/u/dsh-bot".into()) },
        ]
    }

    #[test]
    fn query_and_list_do_not_switch() {
        assert_eq!(parse_route("当前在哪个项目", &workspaces(), &sessions()), RouteDecision::QueryCurrent);
        assert_eq!(parse_route("有哪些项目", &workspaces(), &sessions()), RouteDecision::ListWorkspaces);
        assert_eq!(parse_route("有哪些会话", &workspaces(), &sessions()), RouteDecision::ListSessions);
        assert_eq!(parse_route("有哪些模型我可以选择", &workspaces(), &sessions()), RouteDecision::ListModels);
        assert_eq!(parse_route("能用哪些模型", &workspaces(), &sessions()), RouteDecision::ListModels);
        assert_eq!(parse_route("查看所有可用模型", &workspaces(), &sessions()), RouteDecision::ListModels);
        assert_eq!(parse_route("现在用的是什么模型", &workspaces(), &sessions()), RouteDecision::QueryCurrent);
        assert_eq!(parse_route("帮我用模型分析这个 bug", &workspaces(), &sessions()), RouteDecision::Passthrough);
        assert_eq!(parse_route("有哪些功能", &workspaces(), &sessions()), RouteDecision::ListCapabilities);
        assert_eq!(parse_route("你能做什么", &workspaces(), &sessions()), RouteDecision::ListCapabilities);
        assert_eq!(parse_route("这个功能怎么做", &workspaces(), &sessions()), RouteDecision::Passthrough);
        assert_eq!(
            parse_route("搜索会话 水平仪", &workspaces(), &sessions()),
            RouteDecision::SearchSessions { query: "水平仪".into() }
        );
        assert_eq!(parse_route("停止当前任务", &workspaces(), &sessions()), RouteDecision::StopCurrent);
        assert_eq!(parse_route("压缩一下上下文", &workspaces(), &sessions()), RouteDecision::CompactCurrent);
    }

    #[test]
    fn natural_list_phrasings_stay_in_bridge() {
        // The exact phrasings a user tried that used to leak into DSH:
        // filler words between the verb and the object broke the old
        // contiguous-phrase matching.
        for text in [
            "列出所有的工作项目",
            "列出所有项目",
            "帮我列一下全部项目",
            "查看所有工作区",
            "项目有哪些",
            "都有哪些项目",
            "给我看看所有项目",
            "所有项目呢",
        ] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::ListWorkspaces,
                "{text}"
            );
            assert!(looks_like_routing(text, &workspaces()), "{text}");
        }
        for text in [
            "列出这个项目下的所有会话",
            "列出这个项目下所有会话",
            "这个项目有哪些会话",
            "当前项目下的对话有哪些",
            "查看全部会话",
            "会话都有哪些",
            "帮我列一下这个项目的会话",
        ] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::ListSessions,
                "{text}"
            );
            assert!(looks_like_routing(text, &workspaces()), "{text}");
        }
        assert_eq!(
            parse_route("现在在哪个会话", &workspaces(), &sessions()),
            RouteDecision::QueryCurrent
        );
        assert_eq!(
            parse_route("当前绑定的是哪个项目", &workspaces(), &sessions()),
            RouteDecision::QueryCurrent
        );
    }

    #[test]
    fn model_news_is_work_but_executor_controls_still_route() {
        let ws = workspaces();
        let sessions = sessions();
        for text in [
            "看下今天发布了哪些模型",
            "帮我看看今天有哪些模型发布了？",
            "查一下刚才上线了什么模型",
            "最近有哪些新模型",
            "列出本周新推出的模型",
            "Which AI models were released today?",
        ] {
            assert_eq!(parse_route(text, &ws, &sessions), RouteDecision::Passthrough, "{text}");
            assert!(!looks_like_routing(text, &ws), "{text}");
        }
        for text in ["有哪些可用模型", "看看可选模型", "切换一下模型"] {
            assert_eq!(parse_route(text, &ws, &sessions), RouteDecision::ListModels, "{text}");
        }
        assert_eq!(parse_route("当前用什么模型", &ws, &sessions), RouteDecision::QueryCurrent);
        assert!(matches!(parse_route("新建会话，然后查下今天发布了哪些模型", &ws, &sessions),
            RouteDecision::NewSession { task: Some(task) } if task.contains("今天发布了哪些模型")));
    }

    #[test]
    fn content_tasks_are_not_list_queries() {
        // Determined work on contents still goes to the harness.
        for text in [
            "列出项目里的文件",
            "查看这个项目的代码结构",
            "看看 camera 项目的 bug 是什么原因",
            "总结一下所有会话的内容",
            "列出会话里的报错",
            "把 camera 项目的水平仪 bug 修了",
            "帮我看看这个 bug",
            "把所有项目都编译一下",
            "帮我跑一下所有项目的测试",
            "查看这个项目的测试结果",
            "查看这个项目的依赖",
            "列出 src 目录",
            "把聊天记录导出来给我看",
            "查看 src/main.rs 的内容",
            "请问这个功能在哪个项目里",
        ] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::Passthrough,
                "{text}"
            );
        }
    }

    #[test]
    fn switch_and_new_session_beat_loose_list_queries() {
        match parse_route("新开一个会话，帮我查看所有项目", &workspaces(), &sessions()) {
            RouteDecision::NewSession { task } => {
                assert_eq!(task.as_deref(), Some("帮我查看所有项目"));
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("切到 camera 项目后列出所有会话", &workspaces(), &sessions()) {
            RouteDecision::SwitchWorkspace { workspace, task } => {
                assert_eq!(workspace.name, "camera");
                assert_eq!(task.as_deref(), Some("项目后列出所有会话"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn unicode_case_fold_prefix_does_not_panic() {
        match parse_route("İ 新开一个会话，聊聊计划", &workspaces(), &sessions()) {
            RouteDecision::NewSession { task } => {
                assert_eq!(task.as_deref(), Some("聊聊计划"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn effort_talk_and_queries_never_become_tasks() {
        // Queries answer in the bridge and flow into the guide; they
        // must never parse as a task/new-session dispatch.
        for text in ["模型强度", "强度有哪些", "思考强度", "effort", "选一下强度"] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::ListEfforts,
                "{text}"
            );
            assert!(looks_like_routing(text, &workspaces()), "{text}");
        }
        assert_eq!(
            parse_route("当前项目是什么", &workspaces(), &sessions()),
            RouteDecision::QueryCurrent
        );
        match parse_route("强度max", &workspaces(), &sessions()) {
            RouteDecision::Control { ops, task } => {
                assert_eq!(ops.effort.as_deref(), Some("max"));
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("开会话", &workspaces(), &sessions()) {
            RouteDecision::NewSession { task } => assert_eq!(task, None),
            other => panic!("unexpected {other:?}"),
        }
        // One sentence with everything: compound control, no task text.
        match parse_route(
            "新建会话，当前目录，模型切换到那个16，强度切换到 max",
            &workspaces(),
            &sessions(),
        ) {
            RouteDecision::Control { ops, task } => {
                assert!(ops.new_session && ops.current_dir);
                assert_eq!(ops.model_query.as_deref(), Some("16"));
                assert_eq!(ops.effort.as_deref(), Some("max"));
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn plain_switch() {
        match parse_route("切到 dsh-bot", &workspaces(), &sessions()) {
            RouteDecision::SwitchWorkspace { workspace, task } => {
                assert_eq!(workspace.name, "dsh-bot");
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn switch_and_task_keeps_the_task() {
        match parse_route("去 camera 项目把水平仪 bug 修了", &workspaces(), &sessions()) {
            RouteDecision::SwitchWorkspace { workspace, task } => {
                assert_eq!(workspace.name, "camera");
                assert_eq!(task.as_deref(), Some("把水平仪 bug 修了"));
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("切到 camera，然后跑一下测试", &workspaces(), &sessions()) {
            RouteDecision::SwitchWorkspace { task, .. } => {
                assert_eq!(task.as_deref(), Some("跑一下测试"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn ambiguous_same_name_asks() {
        match parse_route("切到 test", &workspaces(), &sessions()) {
            RouteDecision::AmbiguousWorkspace { candidates, .. } => {
                assert_eq!(candidates.len(), 2);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn ordinary_tasks_pass_through() {
        for text in [
            "帮我看看这个 bug",
            "把 camera 项目的水平仪 bug 修了",
            "去吃饭",
            "camera 的代码结构讲一下",
        ] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::Passthrough,
                "{text}"
            );
        }
    }

    #[test]
    fn unknown_target_reports_not_found() {
        match parse_route("切到 foobar 项目把 bug 修了", &workspaces(), &sessions()) {
            RouteDecision::TargetNotFound { query, task } => {
                assert_eq!(query, "foobar");
                assert_eq!(task.as_deref(), Some("把 bug 修了"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn new_session_with_task() {
        match parse_route("新开一个会话，聊聊发布计划", &workspaces(), &sessions()) {
            RouteDecision::NewSession { task } => assert_eq!(task.as_deref(), Some("聊聊发布计划")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn session_switch_by_title() {
        match parse_route("接管会话 修水平仪", &workspaces(), &sessions()) {
            RouteDecision::SwitchSession { session, .. } => assert_eq!(session.id, "s1"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn confirmation_numbers() {
        assert_eq!(parse_confirmation_reply("2", 3), Some(1));
        assert_eq!(parse_confirmation_reply("第2个", 3), Some(1));
        assert_eq!(parse_confirmation_reply("选二", 3), Some(1));
        assert_eq!(parse_confirmation_reply("切换到7", 7), Some(6));
        assert_eq!(parse_confirmation_reply("切到第 7 个", 7), Some(6));
        assert_eq!(parse_confirmation_reply("换到七号", 7), Some(6));
        assert_eq!(parse_confirmation_reply("5", 3), None);
        assert_eq!(parse_confirmation_reply("帮我修 bug", 3), None);
    }

    #[test]
    fn real_world_work_dir_uuid_and_underscore_cases() {
        let ws = vec![
            WorkspaceRef::new(
                Some("e23c628f-ac04-491c-aae6-f06828661b8c".into()),
                "dsh-bot".into(),
                r"E:\dsh-bot".into(),
            ),
            WorkspaceRef::new(
                Some("5f62ce37-fd2a-4d89-9e08-9c4eee5bef80".into()),
                "LumePlex_绿色无卡密版_v2.1.1".into(),
                r"E:\po\pluz\LumePlex_绿色无卡密版_v2.1.1".into(),
            ),
            WorkspaceRef::new(
                Some("b74252c7-e034-429b-969b-294ba83a82bd".into()),
                "dsh_tmp".into(),
                r"E:\dsh_tmp".into(),
            ),
        ];

        assert_eq!(
            parse_route("当前我们在哪个工作目录下面", &ws, &[]),
            RouteDecision::QueryCurrent
        );
        assert!(looks_like_routing("当前我们在哪个工作目录下面", &ws));

        // "7" must NOT substring-match UUIDs containing '7'.
        assert!(rank_workspaces("7", &ws).is_empty());

        // WeCom strips underscores, so "DSHTMP" must still resolve to "dsh_tmp".
        match parse_route("切换到DSHTMP", &ws, &[]) {
            RouteDecision::SwitchWorkspace { workspace, task } => {
                assert_eq!(workspace.name, "dsh_tmp");
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("切换到LumePlex绿色无卡密版v2.1.1", &ws, &[]) {
            RouteDecision::SwitchWorkspace { workspace, task } => {
                assert_eq!(workspace.name, "LumePlex_绿色无卡密版_v2.1.1");
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn running_query_phrasings() {
        for t in ["帮我看下有哪些运行中的项目", "哪些任务在跑", "正在执行的会话有哪些", "任务起了没", "列出运行中的任务", "现在有什么会话在跑"] {
            assert_eq!(parse_route(t, &[], &[]), RouteDecision::ListRunning, "{t}");
        }
        for t in ["把正在运行的服务重启一下", "修一下运行中的任务调度 bug"] {
            assert_ne!(parse_route(t, &[], &[]), RouteDecision::ListRunning, "{t}");
        }
    }

    #[test]
    fn dispatch_confirmation_words() {
        for text in ["确认", "确定", "好", "好的", "是", "可以", "行", "开始吧", "ok", "Yes"] {
            assert!(parse_dispatch_confirmation(text), "{text}");
        }
        for text in ["嗯", "好，帮我改一下", "确认一下这个 bug", "取消", "2", ""] {
            assert!(!parse_dispatch_confirmation(text), "{text}");
        }
        for text in ["确认", "确定", "是", "好的", "yes", "ok"] {
            assert!(parse_strict_confirmation(text), "{text}");
        }
        for text in ["行", "嗯", "好", "可以", "开始吧"] {
            assert!(!parse_strict_confirmation(text), "{text}");
        }
    }

    #[test]
    fn scoring_order() {
        let ws = workspaces();
        assert!(score_workspace_query("camera", &ws[0]) >= 95);
        assert_eq!(score_workspace_query("cam", &ws[0]), 80);
        assert_eq!(score_workspace_query("amera", &ws[0]), 70);
        assert_eq!(score_workspace_query("zzz", &ws[0]), 0);
    }
    #[test]
    fn compound_control_ops_are_not_a_task() {
        match parse_route(
            "帮我新建一个会话，然后在当前工作目录，然后你模型切换到那个16，强度切换到 max",
            &workspaces(),
            &sessions(),
        ) {
            RouteDecision::Control { ops, task } => {
                assert!(ops.new_session);
                assert!(ops.current_dir);
                assert_eq!(ops.model_query.as_deref(), Some("16"));
                assert_eq!(ops.effort.as_deref(), Some("max"));
                assert_eq!(task, None);
            }
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("模型切换到 deepseek-chat，强度调到最高，然后跑一下测试", &workspaces(), &sessions()) {
            RouteDecision::Control { ops, task } => {
                assert_eq!(ops.model_query.as_deref(), Some("deepseek-chat"));
                assert_eq!(ops.effort.as_deref(), Some("max"));
                assert_eq!(task.as_deref(), Some("跑一下测试"));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn option_replies_are_never_tasks() {
        // Regression: user picked a model by number; the number itself
        // was then delivered to DSH as a task. Option/confirmation/
        // greeting text must be consumed by the control layer only.
        for text in ["3", "第2个", "选3", "二号", "确认", "好", "是", "默认", "取消", "max", "你好"] {
            assert_eq!(
                parse_route(text, &workspaces(), &sessions()),
                RouteDecision::OrphanOption,
                "{text}"
            );
            assert_eq!(sanitize_task(Some(text.to_string())), None, "{text}");
        }
        assert_eq!(sanitize_task(Some("把水平仪 bug 修了".into())).as_deref(), Some("把水平仪 bug 修了"));
    }

    #[test]
    fn greeting_plus_control_is_consumed_whole() {
        // Regression: "你好，切换一下模型" switched the model, then
        // sent "你好" into the task conversation.
        assert_eq!(
            parse_route("你好，切换一下模型", &workspaces(), &sessions()),
            RouteDecision::ListModels
        );
        assert_eq!(
            parse_route("你好，切换一下强度", &workspaces(), &sessions()),
            RouteDecision::ListEfforts
        );
        match parse_route("谢谢，模型切换到 deepseek-chat", &workspaces(), &sessions()) {
            RouteDecision::Control { task, .. } => assert_eq!(task, None),
            other => panic!("unexpected {other:?}"),
        }
        // Explicit work in the same sentence still rides along verbatim.
        match parse_route("你好，模型切换到 deepseek-chat，然后把测试跑一下", &workspaces(), &sessions()) {
            RouteDecision::Control { task, .. } => {
                assert_eq!(task.as_deref(), Some("把测试跑一下"))
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn switch_without_task_waits_for_next_instruction() {
        // Switching/creating alone carries no task: after confirmation
        // the bot reports where it landed and asks what to do next.
        match parse_route("切到 camera 项目", &workspaces(), &sessions()) {
            RouteDecision::SwitchWorkspace { task, .. } => assert_eq!(task, None),
            other => panic!("unexpected {other:?}"),
        }
        match parse_route("新建一个会话", &workspaces(), &sessions()) {
            RouteDecision::NewSession { task } => assert_eq!(task, None),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn work_directory_list_queries_stay_in_bridge() {
        let ws = workspaces();
        assert_eq!(
            parse_route("当前工作目录有哪些", &ws, &[]),
            RouteDecision::ListWorkspaces
        );
        assert_eq!(
            parse_route("工作目录有哪些", &ws, &[]),
            RouteDecision::ListWorkspaces
        );
        assert_eq!(
            parse_route("列出所有工作目录", &ws, &[]),
            RouteDecision::ListWorkspaces
        );
        assert_eq!(
            parse_route("列出 src 目录", &ws, &[]),
            RouteDecision::Passthrough
        );
        assert!(looks_like_routing("当前工作目录有哪些", &ws));
    }
}
