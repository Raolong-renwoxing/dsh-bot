//! Bind a tool request to user-provided evidence and the current DSH connection.
//! This module never initiates a natural-language action or chooses a default.
use super::*;
use crate::backend::models::PersistedState;

impl Focus {
    pub(super) fn workspace(w: &DshWorkspaceInfo) -> Self {
        Self {
            workspace: w.id.clone(),
            path: w.path.clone(),
            session: None,
            task: None,
        }
    }
    pub(super) fn matches(&self, w: &DshWorkspaceInfo) -> bool {
        self.workspace == w.id && super::super::dsh_bridge::same_path(&self.path, &w.path)
    }
}

pub(super) async fn remember(st: &BackendState, next: Option<Focus>) {
    let key = routing::scope();
    if st.state.read().await.focus.get(&key) == next.as_ref() {
        return;
    }
    if let Err(err) = st
        .commit(|s, _| {
            if let Some(f) = next {
                s.focus.insert(key, f);
            } else {
                s.focus.remove(&key);
            }
            Ok(())
        })
        .await
    {
        st.push_log(format!("WARN 保存会话目标失败 {err}")).await;
    }
}

#[derive(Clone)]
pub(crate) struct Targets {
    pub(super) next: Option<Focus>,
    connection: Option<u64>,
    spaces: Vec<DshWorkspaceInfo>,
    pub(super) sessions: Vec<DshSessionSummary>,
    pub(super) named: bool,
    ambiguous: bool,
    session_named: bool,
    resume_ref: Option<ResumeRef>,
    task_status: Option<Value>,
    recent_tasks: Vec<Value>,
}

// A split instruction must start with an explicit title. Only the host's
// matching read can carry that reference across one turn.
#[derive(Clone)]
enum ResumeKind {
    Named,
    Question,
    Reply { user_id: String },
}

#[derive(Clone)]
struct ResumeRef {
    hint: String,
    body: String,
    kind: ResumeKind,
}

impl ResumeRef {
    fn question(text: &str) -> Option<Self> {
        let text = text.strip_prefix('请').unwrap_or(text).trim_start();
        let name = ["续跑", "续接", "继续"]
            .iter()
            .find_map(|verb| text.strip_prefix(verb))?
            .trim();
        let name = name.strip_suffix("会话").unwrap_or(name).trim_end();
        let title = [('“', '”'), ('「', '」'), ('『', '』'), ('"', '"')]
            .into_iter()
            .find_map(|(open, close)| name.strip_prefix(open)?.strip_suffix(close))?
            .trim();
        if title.is_empty() || title.contains(['“', '”', '「', '」', '『', '』', '"', '\n'])
        {
            return None;
        }
        Some(Self {
            hint: title.to_ascii_lowercase(),
            body: String::new(),
            kind: ResumeKind::Question,
        })
    }

    fn parse(text: &str, selected: Option<&DshWorkspaceInfo>) -> Option<Self> {
        let (head, body) = text.split_once(['，', ',', '：', '\n'])?;
        let normalized = normalize_workspace_key(head);
        let mut head = normalized.as_str();
        for prefix in ["请", "你", "帮我"] {
            if let Some(tail) = head.strip_prefix(prefix) {
                head = tail.trim_start();
            }
        }
        if let (Some(w), Some(path)) = (selected, head.strip_prefix('在')) {
            let key = [&w.path, &w.id, &w.name, &workspace_basename(&w.path)]
                .into_iter()
                .map(|part| normalize_workspace_key(part))
                .filter(|part| !part.is_empty() && path.trim_start().starts_with(part))
                .max_by_key(String::len)?;
            head = path.trim_start()[key.len()..].trim_start();
            for prefix in ["工作区", "目录", "里", "下"] {
                head = head.strip_prefix(prefix).unwrap_or(head).trim_start();
            }
        }
        head = head
            .strip_prefix(['把', '将', '给'])
            .unwrap_or(head)
            .trim_start();
        let verbs = ["继续", "续接", "续跑", "续上", "接着跑"];
        let reference = verbs
            .iter()
            .find_map(|verb| head.strip_suffix(verb).or_else(|| head.strip_prefix(verb)))?
            .trim();
        let hint = ["那个会话", "这个会话", "的会话", "会话"]
            .iter()
            .find_map(|suffix| reference.strip_suffix(suffix))?
            .trim();
        if hint.is_empty()
            || matches!(hint, "原" | "当前" | "上个" | "这个" | "那个")
            || hint
                .strip_prefix("t-")
                .is_some_and(|id| id.parse::<u64>().is_ok())
        {
            return None;
        }
        Some(Self {
            hint: hint.into(),
            body: body.trim().into(),
            kind: ResumeKind::Named,
        })
    }

    fn matches(&self, s: &DshSessionSummary, scoped: bool) -> bool {
        if s.is_subagent || s.id.is_empty() {
            return false;
        }
        let title = s.title.trim().to_ascii_lowercase();
        if !matches!(self.kind, ResumeKind::Named) {
            return title == self.hint;
        }
        s.id.eq_ignore_ascii_case(&self.hint)
            || title == self.hint
            || scoped
                && self.hint.chars().count() >= 2
                && contains_workspace_token(&title, &self.hint)
    }

    fn unique_idle<'a>(
        &self,
        focus: &Focus,
        spaces: &[DshWorkspaceInfo],
        sessions: &'a [DshSessionSummary],
    ) -> Option<&'a DshSessionSummary> {
        let sid = focus.session.as_deref()?;
        let ws = match_workspace(spaces, &focus.workspace).filter(|w| focus.matches(w))?;
        // Count busy matches too. Neither a same-title replacement nor a
        // duplicate id with a different title can stand in for the original.
        let mut found = sessions
            .iter()
            .filter(|s| s.id == sid || session_in_workspace(s, ws) && self.matches(s, true));
        let s = found.next()?;
        (found.next().is_none()
            && s.id == sid
            && !s.active
            && session_in_workspace(s, ws)
            && self.matches(s, true))
        .then_some(s)
    }
}

const DISPATCH_VERBS: &[&str] = &["新建", "创建", "新开", "换一个", "继续", "续接", "续跑"];

fn has_dispatch_verb(text: &str) -> bool {
    DISPATCH_VERBS.iter().any(|verb| text.contains(verb))
}

// An explicit but unresolved destination must not inherit the last workspace.
// This guard only removes a fallback, it never authorizes a new target.
fn unresolved_destination(subject: &str) -> bool {
    let Some(at) = DISPATCH_VERBS.iter().filter_map(|verb| subject.find(verb)).min() else {
        return false;
    };
    let Some((_, place)) = subject[..at].rsplit_once(['在', '到']) else {
        return false;
    };
    let place = place.trim().trim_end_matches(['里', '下']).trim();
    !matches!(place, "" | "这里" | "这" | "当前" | "这个" | "这个目录" | "当前目录"
        | "原目录" | "该目录" | "这个工作区" | "当前工作区" | "原工作区" | "原会话" | "当前会话")
}

fn previous_question<'a>(
    state: &'a PersistedState,
    scope: &'a str,
    user_id: &str,
) -> Option<&'a ResumeQuestion> {
    let mut recent = state.recent_master(scope);
    let user = recent.next()?;
    if user.id != user_id || user.role != "user" {
        return None;
    }
    let reply = recent.next()?;
    if reply.role != "assistant" || reply.error_card.is_some() {
        return None;
    }
    reply.steps.as_ref()?.last()?.resume_question.as_deref()
}

fn mentions(text: &str, w: &DshWorkspaceInfo) -> bool {
    [&w.path, &w.id, &w.name, &workspace_basename(&w.path)]
        .iter()
        .any(|word| {
            let word = normalize_workspace_key(word);
            !word.is_empty() && contains_workspace_token(text, &word)
        })
}

pub(super) enum Authorization {
    Execute,
    Confirm(Focus),
}

fn without_workspace(text: &str, w: &DshWorkspaceInfo) -> String {
    let mut directive = normalize_workspace_key(text);
    for word in [&w.path, &w.id, &w.name, &workspace_basename(&w.path)] {
        let word = normalize_workspace_key(word);
        if !word.is_empty() {
            directive = directive.replace(&word, " ");
        }
    }
    directive
}

impl Targets {
    pub(in crate::backend) async fn load(st: &BackendState, text: &str, user_id: &str) -> Self {
        let mut connection = st.dsh_bridge.connection().await.map(|c| c.id);
        let (spaces, sessions) = match live_workspaces(st).await {
            Ok(pair) => pair,
            Err(_) => {
                connection = None;
                (vec![], vec![])
            }
        };
        let state = st.state.read().await;
        let key = routing::scope();
        let old = state.focus.get(&key);
        let lower = normalize_workspace_key(text);
        let subject = lower
            .split(['，', ',', '。', '\n'])
            .next()
            .unwrap_or(&lower);
        let question = ResumeRef::question(text);
        // A workspace name inside a quoted title is part of the title.
        let mut named = spaces
            .iter()
            .filter(|w| question.is_none() && mentions(&lower, w));
        let selected = named.next();
        let mut ambiguous =
            named.next().is_some() || selected.is_some_and(|w| !mentions(subject, w));
        let mut next = selected.map(Focus::workspace).or_else(|| old.cloned());
        if let Some(f) = &mut next {
            if let Some(last) =
                old.filter(|last| last.workspace == f.workspace && last.path == f.path)
            {
                *f = last.clone();
                if let Some(id) = &f.task {
                    f.session = state
                        .tasks
                        .iter()
                        .find(|t| {
                            t.id == *id
                                && !t.archived
                                && !t.needs_review
                                && state.master_scopes.get(id) == Some(&key)
                        })
                        .and_then(|t| t.native_session_id.clone());
                }
            }
        }
        let head = text.split(['，', ',', '：', '\n']).next().unwrap_or(text);
        let mut resume_ref = question
            .or_else(|| ResumeRef::parse(text, selected).filter(|_| !routing::non_execution(head)));
        let scoped = selected.or_else(|| old.and_then(|f| spaces.iter().find(|w| f.matches(w))));
        let mut matching = sessions.iter().filter(|s| {
            if let Some(reference) = &resume_ref {
                return scoped.is_none_or(|w| session_in_workspace(s, w))
                    && reference.matches(s, scoped.is_some());
            }
            (!s.id.is_empty() && contains_workspace_token(&lower, &s.id.to_ascii_lowercase()))
                || (!s.title.is_empty()
                    && contains_workspace_token(subject, &s.title.to_ascii_lowercase()))
                || state.tasks.iter().any(|t| {
                    !t.archived
                        && state.master_scopes.get(&t.id) == Some(&key)
                        && t.native_session_id.as_ref() == Some(&s.id)
                        && contains_workspace_token(&lower, &t.id)
                })
        });
        let session = matching.next();
        if let Some(s) = session {
            ambiguous |= matching.next().is_some();
            let owner = spaces.iter().find(|w| session_in_workspace(s, w));
            ambiguous |= owner.is_none() || selected.is_some_and(|w| !session_in_workspace(s, w));
            next = owner.map(|w| Focus {
                session: Some(s.id.clone()),
                ..Focus::workspace(w)
            });
        }
        if ["这个目录", "当前目录", "这里", "这个工作区", "原会话"]
            .iter()
            .any(|s| subject.contains(s))
            && old.is_some_and(|prior| {
                next.as_ref()
                    .is_some_and(|now| now.workspace != prior.workspace || now.path != prior.path)
            })
        {
            ambiguous = true;
        }
        if ambiguous
            || (resume_ref.is_some() && session.is_none())
            || (selected.is_none()
                && session.is_none()
                && (unresolved_destination(subject)
                    || (text.contains("目录")
                        && !["这个目录", "该目录", "原目录", "当前目录"]
                            .iter()
                            .any(|s| text.contains(s)))))
        {
            next = None;
        }
        let named = selected.is_some();
        let session_named = session.is_some();
        if !named && !session_named && resume_ref.is_none() && !has_dispatch_verb(text) {
            if let Some(q) = previous_question(&state, &key, user_id) {
                let reference = ResumeRef {
                    hint: q.title.to_ascii_lowercase(),
                    body: text.into(),
                    kind: ResumeKind::Reply {
                        user_id: user_id.into(),
                    },
                };
                if connection != Some(q.connection)
                    || next.as_ref() != Some(&q.focus)
                    || reference
                        .unique_idle(&q.focus, &spaces, &sessions)
                        .is_none()
                {
                    next = None;
                }
                resume_ref = Some(reference);
            }
        }
        let task_status = next.as_ref().and_then(|f| f.task.as_ref())
            .filter(|id| state.master_scopes.get(*id)==Some(&key))
            .and_then(|id| state.tasks.iter().find(|t| &t.id==id && !t.archived))
            .map(|t| {
                let ds = t.display_state();
                json!({
                    "id": t.id,
                    "attempt_id": t.attempt_id,
                    "status": t.status,
                    "status_code": ds.code,
                    "status_label": ds.label,
                    "next_step": ds.next_step,
                    "accepted": t.dsh_receipt.as_ref().map(|r| r.accepted),
                    "started": t.dsh_receipt.as_ref().map(|r| r.started),
                    "reconciling": t.reconciling(),
                    "review_required": t.needs_review,
                    "updated": t.updated_at,
                    "summary": t.last_output_preview.chars().take(240).collect::<String>()
                })
            });
        let recent_tasks = state
            .tasks
            .iter()
            .filter(|t| !t.archived && state.master_scopes.get(&t.id) == Some(&key))
            .take(8)
            .map(|t| {
                let ds = t.display_state();
                json!({
                    "id": t.id,
                    "attempt_id": t.attempt_id,
                    "title": t.title,
                    "project": t.project_name,
                    "session_id": t.native_session_id,
                    "status": t.status,
                    "status_code": ds.code,
                    "status_label": ds.label,
                    "next_step": ds.next_step,
                    "accepted": t.dsh_receipt.as_ref().map(|r| r.accepted),
                    "started": t.dsh_receipt.as_ref().map(|r| r.started),
                    "reconciling": t.reconciling(),
                    "review_required": t.needs_review,
                    "updated": t.updated_at,
                    "summary": t.last_output_preview.chars().take(160).collect::<String>()
                })
            })
            .collect();
        Self {
            next,
            connection,
            spaces,
            sessions,
            named,
            ambiguous,
            session_named,
            resume_ref,
            task_status,
            recent_tasks,
        }
    }

    pub(in crate::backend) fn needs_instruction(&self) -> bool {
        matches!(
            self.resume_ref.as_ref().map(|r| &r.kind),
            Some(ResumeKind::Question)
        )
    }

    pub(super) fn answering(&self) -> bool {
        matches!(
            self.resume_ref.as_ref().map(|r| &r.kind),
            Some(ResumeKind::Reply { .. })
        )
    }

    pub(super) async fn resume_question(
        &self,
        st: &BackendState,
        read: Option<Focus>,
    ) -> Result<ResumeQuestion, String> {
        let invalid = "未能核实唯一且空闲的目标会话，请提供完整标题或会话 ID。";
        let focus = read
            .filter(|f| self.next.as_ref() == Some(f))
            .ok_or(invalid)?;
        let session = self
            .resume_ref
            .as_ref()
            .and_then(|r| r.unique_idle(&focus, &self.spaces, &self.sessions))
            .ok_or(invalid)?;
        let (_, connection) = self.verify(st).await?;
        Ok(ResumeQuestion {
            focus,
            title: session.title.clone(),
            connection,
        })
    }

    pub(super) fn prompt(&self) -> String {
        let spaces = self
            .spaces
            .iter()
            .map(|w| (&w.id, &w.name, &w.path))
            .collect::<Vec<_>>();
        let sessions = self
            .sessions
            .iter()
            .take(60)
            .map(|s| (&s.id, &s.title, s.directory(), s.active))
            .collect::<Vec<_>>();
        json!({"connected":self.connection.is_some(),"workspaces_id_name_path":spaces,
            "sessions_id_title_directory_running":sessions,"focus":self.next,"current_task":self.task_status,
            "recent_tasks":self.recent_tasks,"ambiguous":self.ambiguous,
            "needs_resume_instruction":self.needs_instruction(),
            "answering_resume_question":self.answering(),
            "resume_user_instruction":self.resume_ref.as_ref().map(|r| &r.body)}).to_string()
    }

    pub(super) fn authorize(
        &self,
        text: &str,
        name: &str,
        args: &Value,
    ) -> Result<Authorization, String> {
        let reject = "未执行。请明确指定工作目录和新建任务，或指定要继续的会话及指令。";
        if self.connection.is_none() {
            return Err("未执行。当前无法核验 DSH 连接或会话列表，请恢复连接后重试。".into());
        }
        if self.ambiguous {
            return Err("未执行。目标不唯一或相互冲突，请提供完整路径或会话 ID。".into());
        }
        if self.resume_ref.is_some() {
            if (!self.session_named && !self.answering()) || self.next.is_none() {
                return Err(
                    "没有在当前工作区找到唯一匹配的可用会话。请提供完整标题或会话 ID。".into(),
                );
            }
            if self.needs_instruction() {
                return Err("尚未提供续跑指令，请说明要让该会话继续做什么。".into());
            }
            if name != "dsh_dispatch_or_resume" || args["mode"] != "resume" {
                return Err("本轮只允许续接指定会话，未新建或修改会话。".into());
            }
        }
        let f = self.next.as_ref().ok_or(reject)?;
        if self.answering() {
            // "问问他最擅长什么" is a request to relay a question even though
            // the ordinary read-only heuristic treats a final 么 as a question.
            let relay = ["问问", "问一下", "帮我问", "请问问", "让他回答", "让它回答"]
                .iter()
                .any(|p| text.starts_with(p));
            if args["workspace"] != f.workspace
                || routing::denied(text)
                || (routing::non_execution(text) && !relay)
                || !matches!(assess_input(text), RiskAssessment::Routine)
                || !routing::options(args).is_empty()
                || args["deliver_files_to_wecom"] == true
            {
                return Err(reject.into());
            }
        }
        let w = match_workspace(&self.spaces, args["workspace"].as_str().ok_or(reject)?)
            .filter(|w| f.matches(w))
            .ok_or("目标与当前对话不一致或存在同名目录。请提供完整路径。")?;
        let config = name == "dsh_configure_session";
        let mut directive = without_workspace(text, w);
        // Refusing a dispatch is distinct from giving limits inside a task.
        if config && routing::non_execution(text) || !config && routing::declined(text, &directive)
        {
            return Err(reject.into());
        }
        let resume = config || args["mode"] == "resume";
        if !args["confidence"]
            .as_f64()
            .is_some_and(|v| (0.9..=1.0).contains(&v))
        {
            return Err("未执行。请确认目标工作目录和要执行的操作。".into());
        }
        if args.as_object().is_none_or(|obj| {
            obj.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "mode"
                        | "prompt"
                        | "plan_summary"
                        | "confidence"
                        | "workspace"
                        | "session"
                        | "permission"
                        | "reasoning_effort"
                        | "model"
                        | "agent_teams"
                        | "deliver_files_to_wecom"
                )
            })
        }) || args
            .get("deliver_files_to_wecom")
            .is_some_and(|v| !v.is_boolean())
        {
            return Err(reject.into());
        }
        if resume {
            let sid = f.session.as_deref().ok_or(reject)?;
            let live = self
                .sessions
                .iter()
                .find(|s| s.id == sid && !s.active && session_in_workspace(s, w))
                .ok_or("原会话已归档、忙碌或无法核验。请提供可用会话 ID。")?;
            if args["session"].as_str() != Some(sid) {
                return Err("工具选择的会话与本轮指定的会话不一致，未执行。请核对会话 ID。".into());
            }
            for word in [&live.id, &live.title] {
                if !word.is_empty() {
                    directive = directive.replace(&word.to_ascii_lowercase(), " ");
                }
            }
        } else if args["mode"] != "new" || !args["session"].is_null() || self.session_named {
            return Err(reject.into());
        }
        let directive = directive.split_whitespace().collect::<String>();
        let mut rest = directive.as_str();
        for prefix in [
            "请",
            "你",
            "帮我",
            "给",
            "在",
            "到",
            "切到",
            "这个",
            "当前",
            "该",
            "原",
            "工作区",
            "工作目录",
            "目录",
            "这里",
            "下",
            "里",
            "，",
        ] {
            if let Some(r) = rest.strip_prefix(prefix) {
                rest = r;
            }
        }
        if config {
            if args.get("mode").is_some()
                || args.get("prompt").is_some()
                || args.get("plan_summary").is_some()
            {
                return Err(reject.into());
            }
            if !["设置", "修改", "切换"].iter().any(|p| rest.starts_with(p)) {
                return Err(reject.into());
            }
        } else {
            let prompt = args["prompt"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(reject)?;
            if prompt.chars().count() > 2500
                || prompt.contains("```")
                || prompt.contains(['\0', '\r', '\u{202e}'])
            {
                return Err("优化后指令过长或包含非法控制字符/代码围栏，未生成执行方案。".into());
            }
            let head_clause = text
                .split(['，', ',', '。', '：', ':', '\n'])
                .next()
                .unwrap_or(text);
            if !self.answering()
                && (text.trim().ends_with(['?', '？', '吗', '么'])
                    || routing::non_execution(head_clause))
            {
                return Err(reject.into());
            }
            let asks_new = ["新建", "创建", "新开", "换一个"]
                .iter()
                .any(|p| head_clause.contains(p));
            let asks_resume = ["继续", "续接", "续跑", "续上", "接着跑"]
                .iter()
                .any(|p| head_clause.contains(p));
            if resume && asks_new && !asks_resume {
                return Err(reject.into());
            }
            if !resume && asks_resume && !asks_new {
                return Err(reject.into());
            }
        }
        for k in ["model", "permission", "reasoning_effort"] {
            if let Some(v) = args.get(k) {
                if !v
                    .as_str()
                    .is_some_and(|s| !s.is_empty() && text.contains(s))
                {
                    return Err(reject.into());
                }
            }
        }
        if let Some(v) = args.get("agent_teams") {
            if !v.as_bool().is_some_and(|on| {
                text.contains(if on {
                    "开启智能体团队"
                } else {
                    "关闭智能体团队"
                })
            }) {
                return Err(reject.into());
            }
        }
        if args["deliver_files_to_wecom"] == true && !routing::wants_wecom_file_delivery(text) {
            return Err(reject.into());
        }
        if config {
            Ok(Authorization::Execute)
        } else {
            let mut target = f.clone();
            if !resume {
                target.session = None;
            }
            Ok(Authorization::Confirm(target))
        }
    }

    pub(super) async fn verify(&self, st: &BackendState) -> Result<(&Focus, u64), String> {
        let f = self.next.as_ref().ok_or("请指定目标工作目录。")?;
        let id = self.connection.ok_or("DSH 未连接，请连接后重试。")?;
        if let Some(reference) = &self.resume_ref {
            // A read on an earlier tool round may have taken several seconds.
            let (spaces, sessions) = live_workspaces(st).await?;
            let changed = "会话列表已变化，未续接。请重新确认会话 ID。";
            reference
                .unique_idle(f, &spaces, &sessions)
                .ok_or(changed)?;
            if let ResumeKind::Reply { user_id } = &reference.kind {
                let state = st.state.read().await;
                let key = routing::scope();
                if state.focus.get(&key) != Some(f)
                    || previous_question(&state, &key, user_id).is_none()
                {
                    return Err(changed.into());
                }
            }
        }
        let live = st
            .dsh_bridge
            .connection()
            .await
            .ok_or("DSH 已断开，请重试。")?;
        if live.id != id
            || !(f.workspace.starts_with("cwd:")
                && self.sessions.iter().any(|s| {
                    s.directory()
                        .is_some_and(|dir| super::super::dsh_bridge::same_path(dir, &f.path))
                })
                || st
                    .dsh_bridge
                    .workspaces_snapshot()
                    .await
                    .iter()
                    .any(|w| f.matches(w)))
        {
            return Err("DSH 连接或工作区已变化，请重新确认完整路径。".into());
        }
        Ok((f, id))
    }
}

pub(super) fn explicit_workspace<'a>(
    list: &'a [DshWorkspaceInfo],
    text: &str,
    repo: Option<&str>,
) -> Option<&'a DshWorkspaceInfo> {
    let lower = normalize_workspace_key(text);
    let mut matches = list.iter().filter(|w| mentions(&lower, w));
    let named = matches.next();
    if let Some(w) = named {
        let head = lower.split(['，', ',', '。', '\n']).next()?;
        if !mentions(head, w) {
            return None;
        }
    }
    match repo {
        Some(h) => match_workspace(list, h).filter(|w| named.is_none_or(|other| other.id == w.id)),
        None => named,
    }
    .filter(|_| matches.next().is_none())
}

pub(super) async fn dispatch_command(
    st: &Arc<BackendState>,
    input: &MasterMessageInput,
) -> MasterMessageOutcome {
    let text = input.content.trim();
    if st.dsh_bridge.connection().await.is_none() {
        return clarify_dispatch_from(st, "还未派单。请先连接 DSH 桌面端。".into(), input.source)
            .await;
    }
    let list = st.dsh_bridge.workspaces_snapshot().await;
    let deliver_files = input.source == "wecom" && routing::wants_wecom_file_delivery(text);
    let selected = explicit_workspace(&list, text, input.repo_root.as_deref());
    let Some(w) = selected else {
        remember(st, None).await;
        let note = if input.repo_root.is_none() {
            let choices = list.iter().map(Focus::workspace).collect();
            let optimized = polish_dsh_prompt(text, None, deliver_files);
            confirm::offer(
                st,
                text.into(),
                optimized,
                "待选择目标工作区并确认新建任务".into(),
                choices,
                input.dsh_options.clone(),
                false,
                deliver_files,
            )
            .await
            .unwrap_or_else(|e| e)
        } else {
            "工作目录与本次请求不一致，未派单。".into()
        };
        return clarify_dispatch_from(st, note, input.source).await;
    };
    if routing::declined(text, &without_workspace(text, w)) {
        return clarify_dispatch_from(st, "未派单。请明确要执行的任务。".into(), input.source).await;
    }
    let body = text
        .strip_prefix("派单：")
        .or_else(|| text.strip_prefix("派单:"))
        .or_else(|| text.strip_prefix("/new "))
        .unwrap_or(text)
        .trim();
    let optimized = polish_dsh_prompt(
        &format!(
            "当前已处于目标工作区 {} 的新会话中（勿再新建会话），请执行以下任务：\n{body}",
            w.path
        ),
        None,
        deliver_files,
    );
    let preview = confirm::offer(
        st,
        text.to_owned(),
        optimized,
        format!("在工作区 {} 新建会话执行", w.name),
        vec![Focus::workspace(w)],
        input.dsh_options.clone(),
        true,
        deliver_files,
    )
    .await
    .unwrap_or_else(|e| e);
    clarify_dispatch_from(st, preview, input.source).await
}
