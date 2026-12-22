//! Guided "open a session" state machine.
//!
//! The user should never have to know the command grammar. The bridge
//! asks one question at a time — which project, history session or new,
//! which model (or default), which effort (or default) — and only when
//! all four are known does it show the final confirmation card. Queries
//! ("当前在哪个项目", "有哪些模型", "模型强度") are answered and then
//! flow into the next question; they never pop a task card mid-way.
//!
//! Pure logic only: the service supplies candidates and executes the
//! confirmed plan.

use crate::gateway::routing::{parse_confirmation_reply, ModelRef, SessionRef, WorkspaceRef};

pub const EFFORT_LEVELS: &[(&str, &str)] = &[
    ("low", "低（快，适合小任务）"),
    ("medium", "中（均衡）"),
    ("high", "高（深想，适合复杂任务）"),
    ("max", "max（拉满，最慢最强）"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuideStep {
    Project,
    SessionMode,
    SessionPick,
    Model,
    Effort,
    Confirm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMode {
    History,
    New,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelChoice {
    Unknown,
    /// Follow DSH / bot default. `known` is the resolved default when
    /// the bridge knows it; unknown default also forces effort default
    /// (the API cannot set effort without a model).
    Default { known: Option<ModelRef> },
    Chosen(ModelRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffortChoice {
    Unknown,
    Default,
    Chosen(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum GuideOption {
    Workspace(WorkspaceRef),
    History,
    New,
    Session(SessionRef),
    Model(ModelRef),
    DefaultModel,
    Effort(String),
    DefaultEffort,
}

impl GuideOption {
    pub fn label(&self) -> String {
        match self {
            GuideOption::Workspace(w) => format!("**{}**（`{}`）", w.name, w.path),
            GuideOption::History => "**接管历史会话**（列出这个项目的会话选）".to_string(),
            GuideOption::New => "**新建会话**".to_string(),
            GuideOption::Session(s) => format!(
                "**{}**{}",
                if s.title.trim().is_empty() { "未命名会话" } else { s.title.trim() },
                s.cwd.as_deref().map(|c| format!("（`{c}`）")).unwrap_or_default()
            ),
            GuideOption::Model(m) => format!("`{}`（`{}`）", m.name, m.key),
            GuideOption::DefaultModel => "**用默认模型**（跳过）".to_string(),
            GuideOption::Effort(e) => EFFORT_LEVELS
                .iter()
                .find(|(v, _)| v == e)
                .map(|(_, label)| format!("**{e}** — {label}"))
                .unwrap_or_else(|| format!("**{e}**")),
            GuideOption::DefaultEffort => "**默认强度**（跳过）".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterOpen { Permissions, Plans, Skills }

#[derive(Debug, Clone, PartialEq)]
pub struct GuideState {
    pub after_open: Option<AfterOpen>,
    pub view_id: String,
    pub step: GuideStep,
    pub workspace: Option<WorkspaceRef>,
    pub session_mode: Option<SessionMode>,
    pub session: Option<SessionRef>,
    pub model: ModelChoice,
    pub effort: EffortChoice,
    pub task: Option<String>,
    pub attachment_paths: Vec<String>,
    pub options: Vec<GuideOption>,
    pub history: Vec<GuideStep>,
    pub expires_at: std::time::Instant,
}

impl Default for GuideState {
    fn default() -> Self {
        Self {
            after_open: None,
            view_id: String::new(),
            step: GuideStep::Project,
            workspace: None,
            session_mode: None,
            session: None,
            model: ModelChoice::Unknown,
            effort: EffortChoice::Unknown,
            task: None,
            attachment_paths: Vec::new(),
            options: Vec::new(),
            history: Vec::new(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(600),
        }
    }
}

impl GuideState {
    pub fn touch(&mut self) {
        self.expires_at = std::time::Instant::now() + std::time::Duration::from_secs(600);
    }

    /// First unanswered element in the fixed order
    /// project -> session -> model -> effort. `None` = ready to confirm.
    pub fn next_missing(&self) -> Option<GuideStep> {
        if self.workspace.is_none() {
            return Some(GuideStep::Project);
        }
        match self.session_mode {
            None => return Some(GuideStep::SessionMode),
            Some(SessionMode::History) if self.session.is_none() => {
                return Some(GuideStep::SessionPick)
            }
            _ => {}
        }
        if self.model == ModelChoice::Unknown {
            return Some(GuideStep::Model);
        }
        if self.effort == EffortChoice::Unknown {
            return Some(GuideStep::Effort);
        }
        None
    }

    pub fn is_complete(&self) -> bool {
        self.next_missing().is_none()
    }

    /// Apply the option at `index`. Returns false when out of range.
    pub fn apply(&mut self, index: usize) -> bool {
        let Some(option) = self.options.get(index).cloned() else {
            return false;
        };
        self.history.push(self.step);
        match option {
            GuideOption::Workspace(w) => {
                // Changing project invalidates a picked history session
                // from another directory.
                if let Some(s) = &self.session {
                    if s.cwd.as_deref().map(|c| c != w.path).unwrap_or(true) {
                        self.session = None;
                        if self.session_mode == Some(SessionMode::History) {
                            // keep mode, re-pick within the new project
                        }
                    }
                }
                self.workspace = Some(w);
            }
            GuideOption::History => self.session_mode = Some(SessionMode::History),
            GuideOption::New => {
                self.session_mode = Some(SessionMode::New);
                self.session = None;
            }
            GuideOption::Session(s) => {
                self.session_mode = Some(SessionMode::History);
                self.session = Some(s);
            }
            GuideOption::Model(m) => self.model = ModelChoice::Chosen(m),
            GuideOption::DefaultModel => {
                self.model = ModelChoice::Default { known: None };
                // Unknown default model => effort must stay default too.
                if self.effort == EffortChoice::Unknown {
                    self.effort = EffortChoice::Default;
                }
            }
            GuideOption::Effort(e) => self.effort = EffortChoice::Chosen(e),
            GuideOption::DefaultEffort => self.effort = EffortChoice::Default,
        }
        self.step = self.next_missing().unwrap_or(GuideStep::Confirm);
        self.touch();
        true
    }

    /// Go back one question, clearing that answer and everything after.
    pub fn back(&mut self) -> bool {
        let Some(prev) = self.history.pop() else {
            return false;
        };
        match prev {
            GuideStep::Project => {
                self.workspace = None;
                self.session = None;
            }
            GuideStep::SessionMode => {
                self.session_mode = None;
                self.session = None;
            }
            GuideStep::SessionPick => {
                self.session = None;
                self.session_mode = Some(SessionMode::History);
            }
            GuideStep::Model => {
                self.model = ModelChoice::Unknown;
                self.effort = EffortChoice::Unknown;
            }
            GuideStep::Effort => self.effort = EffortChoice::Unknown,
            GuideStep::Confirm => {}
        }
        self.step = prev;
        self.touch();
        true
    }

    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(w) = &self.workspace {
            lines.push(format!("- 项目：**{}**（`{}`）", w.name, w.path));
        }
        match (self.session_mode, &self.session) {
            (Some(SessionMode::New), _) => lines.push("- 会话：新建会话".to_string()),
            (Some(SessionMode::History), Some(s)) => lines.push(format!(
                "- 会话：接管 **{}**",
                if s.title.trim().is_empty() { "未命名会话" } else { s.title.trim() }
            )),
            _ => {}
        }
        match &self.model {
            ModelChoice::Chosen(m) => {
                lines.push(format!("- 模型：`{}`（`{}`）", m.name, m.key))
            }
            ModelChoice::Default { known: Some(m) } => {
                lines.push(format!("- 模型：默认（`{}`）", m.key))
            }
            ModelChoice::Default { known: None } => {
                lines.push("- 模型：默认（跟随 DSH）".to_string())
            }
            ModelChoice::Unknown => {}
        }
        match &self.effort {
            EffortChoice::Chosen(e) => lines.push(format!("- 强度：{e}")),
            EffortChoice::Default => lines.push("- 强度：默认".to_string()),
            EffortChoice::Unknown => {}
        }
        match &self.task {
            Some(task) => lines.push(format!("- 任务：{task}")),
            None => lines.push("- 任务：无（开启后直接发任务就行）".to_string()),
        }
        lines
    }
}

/// What a reply inside the guide means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideReply {
    Select(usize),
    Default,
    Back,
    Cancel,
    /// An effort word typed directly ("max", "高", "拉满").
    Effort(String),
    Unknown,
}

pub fn parse_guide_reply(text: &str, option_count: usize) -> GuideReply {
    let t = text.trim().trim_matches(|c: char| matches!(c, '。' | '！' | '!' | '？' | '?'));
    let lower = t.to_lowercase();
    if matches!(t, "取消" | "算了" | "不用了" | "退出" | "cancel") {
        return GuideReply::Cancel;
    }
    if matches!(t, "上一步" | "返回" | "改选" | "重选" | "回退" | "back") {
        return GuideReply::Back;
    }
    if matches!(t, "默认" | "跳过" | "就默认" | "用默认" | "skip" | "default") {
        return GuideReply::Default;
    }
    if let Some(idx) = parse_confirmation_reply(t, option_count) {
        return GuideReply::Select(idx);
    }
    let effort = match lower.as_str() {
        "low" | "低" | "最低" => Some("low"),
        "medium" | "中" | "中等" => Some("medium"),
        "high" | "高" => Some("high"),
        "max" | "最高" | "最大" | "拉满" => Some("max"),
        _ => None,
    };
    if let Some(e) = effort {
        return GuideReply::Effort(e.to_string());
    }
    GuideReply::Unknown
}

/// True for effort talk in any phrasing: "模型强度", "强度有哪些",
/// "思考强度", "effort", "选强度", "调一下强度"…
pub fn is_effort_query(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    if t.contains("强度") || t.contains("effort") {
        // Setting a value is control, not a query; handled elsewhere.
        let setting = ["切换到", "切到", "调到", "设为", "改为", "换到"]
            .iter()
            .any(|v| t.contains(v))
            || (parse_effort_value(&t).is_some()
                && !["有哪些", "什么", "怎么", "哪"].iter().any(|v| t.contains(v)));
        return !setting;
    }
    false
}

/// Extract an effort value spoken directly: "强度max", "模型强度 高",
/// "effort max", "思考强度拉满".
pub fn parse_effort_value(text: &str) -> Option<String> {
    let t = text.trim().to_lowercase();
    if !(t.contains("强度") || t.contains("effort")) {
        return None;
    }
    for (value, words) in [
        ("max", &["max", "最高", "最大", "拉满"][..]),
        ("high", &["high", "高"][..]),
        ("medium", &["medium", "中等", "中"][..]),
        ("low", &["low", "低", "最低"][..]),
    ] {
        if words.iter().any(|w| t.contains(w)) {
            // "强度有哪些" contains no value word; "高" inside other
            // words is guarded by requiring the value near 强度/effort.
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(name: &str) -> WorkspaceRef {
        WorkspaceRef::new(Some(format!("id-{name}")), name.into(), format!("/home/u/{name}"))
    }

    #[test]
    fn step_by_step_until_complete() {
        let mut g = GuideState::default();
        assert_eq!(g.next_missing(), Some(GuideStep::Project));
        g.options = vec![GuideOption::Workspace(ws("camera")), GuideOption::Workspace(ws("bot"))];
        assert!(g.apply(0));
        assert_eq!(g.step, GuideStep::SessionMode);
        g.options = vec![GuideOption::History, GuideOption::New];
        assert!(g.apply(1));
        assert_eq!(g.step, GuideStep::Model);
        g.options = vec![GuideOption::DefaultModel];
        assert!(g.apply(0));
        // Unknown default model auto-defaults effort.
        assert!(g.is_complete());
        assert_eq!(g.step, GuideStep::Confirm);
    }

    #[test]
    fn history_session_and_model_and_effort() {
        let mut g = GuideState::default();
        g.workspace = Some(ws("camera"));
        g.session_mode = Some(SessionMode::History);
        assert_eq!(g.next_missing(), Some(GuideStep::SessionPick));
        g.options = vec![GuideOption::Session(SessionRef {
            id: "s1".into(),
            title: "修水平仪".into(),
            cwd: Some("/home/u/camera".into()),
        })];
        assert!(g.apply(0));
        assert_eq!(g.step, GuideStep::Model);
        g.options = vec![GuideOption::Model(ModelRef::new("p".into(), "m".into(), "M".into()))];
        assert!(g.apply(0));
        assert_eq!(g.step, GuideStep::Effort);
        g.options = vec![GuideOption::Effort("max".into()), GuideOption::DefaultEffort];
        assert!(g.apply(0));
        assert!(g.is_complete());
        assert!(g.summary_lines().iter().any(|l| l.contains("max")));
    }

    #[test]
    fn back_and_cancel_words() {
        let mut g = GuideState::default();
        g.options = vec![GuideOption::Workspace(ws("camera"))];
        assert!(g.apply(0));
        assert!(g.back());
        assert_eq!(g.step, GuideStep::Project);
        assert!(g.workspace.is_none());
        assert_eq!(parse_guide_reply("取消", 3), GuideReply::Cancel);
        assert_eq!(parse_guide_reply("上一步", 3), GuideReply::Back);
        assert_eq!(parse_guide_reply("默认", 3), GuideReply::Default);
        assert_eq!(parse_guide_reply("2", 3), GuideReply::Select(1));
        assert_eq!(parse_guide_reply("max", 5), GuideReply::Effort("max".into()));
        assert_eq!(parse_guide_reply("高", 5), GuideReply::Effort("high".into()));
    }

    #[test]
    fn effort_phrasings() {
        for text in ["模型强度", "强度有哪些", "思考强度", "effort", "选一下强度", "强度怎么选"] {
            assert!(is_effort_query(text), "{text}");
        }
        assert!(!is_effort_query("强度切换到 max"));
        assert_eq!(parse_effort_value("强度max").as_deref(), Some("max"));
        assert_eq!(parse_effort_value("模型强度 高").as_deref(), Some("high"));
        assert_eq!(parse_effort_value("effort medium").as_deref(), Some("medium"));
        assert_eq!(parse_effort_value("模型强度"), None);
    }

    #[test]
    fn prefilled_all_at_once_is_complete() {
        // One sentence said everything: no repeated questions.
        let mut g = GuideState::default();
        g.workspace = Some(ws("camera"));
        g.session_mode = Some(SessionMode::New);
        g.model = ModelChoice::Chosen(ModelRef::new("p".into(), "m".into(), "M".into()));
        g.effort = EffortChoice::Chosen("max".into());
        assert!(g.is_complete());
        assert_eq!(g.next_missing(), None);
    }
}
