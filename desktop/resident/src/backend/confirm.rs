//! A chat message can only prepare a dispatch. Nothing reaches DSH until the
//! same conversation confirms the content it was shown.
use super::*;

const EXPIRES: Duration = Duration::from_secs(600);
/// Appended for DSH by `polish_dsh_prompt`. It is not part of the user's task.
pub(super) const DELIVERY_TERMS: &str = "\n\n[执行约定]";

/// Kept in memory only: after a restart the user has to state the task again.
pub(in crate::backend) struct Draft {
    pub(super) source: &'static str,
    pub(super) prompt: String,
    pub(super) work: Work,
    pub(super) created: Instant,
}

pub(super) enum Work {
    Task {
        focus: Focus,
        /// ID and title of the session to resume. `None` starts a new one.
        session: Option<(String, String)>,
        options: Option<DshOptions>,
        deliver_files: bool,
    },
    FollowUp {
        task: String,
        title: String,
        directory: String,
    },
}

impl Draft {
    fn describe(&self) -> String {
        let mut lines = vec!["还未派单，请先确认：\n".to_owned()];
        match &self.work {
            Work::Task {
                focus,
                session,
                options,
                deliver_files,
            } => {
                lines.push(format!("- 工作目录：`{}`", focus.path));
                lines.push(match session {
                    Some((id, title)) => format!("- 会话：续接「{title}」（`{id}`）"),
                    None => "- 会话：新建".into(),
                });
                let options = options.as_ref().map(format_dsh_options_summary);
                if let Some(options) = options.filter(|text| !text.is_empty()) {
                    lines.push(format!("- 设置：{options}"));
                }
                if *deliver_files {
                    lines.push("- 完成后：把产出文件发到当前企业微信会话".into());
                }
            }
            Work::FollowUp {
                task,
                title,
                directory,
            } => {
                lines.push(format!("- 工作目录：`{directory}`"));
                lines.push(format!("- 会话：续接任务 `{task}`「{title}」"));
            }
        }
        let task = self.prompt.split(DELIVERY_TERMS).next().unwrap_or_default();
        let total = task.chars().count();
        let shown: String = task.chars().take(1500).collect();
        let more = if total > 1500 {
            format!("…（共 {total} 字）")
        } else {
            String::new()
        };
        lines.push(format!("- 任务：{shown}{more}"));
        lines.push(
            "\n回复「确认」开始执行，回复「取消」放弃。10 分钟内有效，发送其他消息后作废。".into(),
        );
        lines.join("\n")
    }
}

/// Replace this conversation's draft and return the text to show the user.
pub(super) fn propose(st: &BackendState, draft: Draft) -> String {
    let text = draft.describe();
    let mut drafts = st.pending_dispatch.lock().unwrap();
    drafts.retain(|_, draft| draft.created.elapsed() < EXPIRES);
    drafts.insert(routing::scope(), draft);
    text
}

pub(in crate::backend) async fn propose_follow_up(
    st: &Arc<BackendState>,
    id: &str,
    prompt: String,
) -> MasterMessageOutcome {
    let task = st
        .state
        .read()
        .await
        .tasks
        .iter()
        .find(|t| t.id == id && !t.archived)
        .cloned();
    let Some(task) = task else {
        return clarify_dispatch(st, "上次任务已归档或不存在。".into()).await;
    };
    if let Err(reason) = task.check_start() {
        return clarify_dispatch(st, reason).await;
    }
    let text = propose(
        st,
        Draft {
            source: "wecom",
            prompt,
            work: Work::FollowUp {
                task: task.id,
                title: task.title,
                directory: task.working_dir,
            },
            created: Instant::now(),
        },
    );
    clarify_dispatch(st, text).await
}

pub(in crate::backend) fn pending(st: &BackendState) -> bool {
    st.pending_dispatch
        .lock()
        .unwrap()
        .get(&routing::scope())
        .is_some_and(|draft| draft.created.elapsed() < EXPIRES)
}

pub(super) fn discard(st: &BackendState) {
    st.pending_dispatch
        .lock()
        .unwrap()
        .remove(&routing::scope());
}

/// Taking the draft first makes a repeated confirmation dispatch only once.
pub(super) async fn confirm(st: &Arc<BackendState>) -> MasterMessageOutcome {
    let draft = st
        .pending_dispatch
        .lock()
        .unwrap()
        .remove(&routing::scope())
        .filter(|draft| draft.created.elapsed() < EXPIRES);
    let Some(draft) = draft else {
        return clarify_dispatch(
            st,
            "没有待确认的派单，可能已过期、已处理或被新消息替换。请重新说明任务。".into(),
        )
        .await;
    };
    let Some(connection) = st.dsh_bridge.connection().await else {
        st.pending_dispatch
            .lock()
            .unwrap()
            .insert(routing::scope(), draft);
        return clarify_dispatch(
            st,
            "还未派单。DSH 桌面端未连接，连接后请再次回复「确认」。".into(),
        )
        .await;
    };
    let (focus, session, options, deliver_files) = match draft.work {
        Work::FollowUp { task, .. } => {
            return continue_dsh_task(st, &task, draft.prompt, draft.source, None).await;
        }
        Work::Task {
            focus,
            session,
            options,
            deliver_files,
        } => (focus, session.map(|(id, _)| id), options, deliver_files),
    };
    if let Err(reason) = recheck(st, &focus, session.as_deref()).await {
        return clarify_dispatch(st, reason).await;
    }
    let session_note = if session.is_some() {
        "，续接原会话"
    } else {
        ""
    };
    let options_note = options
        .as_ref()
        .map(format_dsh_options_summary)
        .filter(|text| !text.is_empty())
        .map(|text| format!("，配置：{text}"))
        .unwrap_or_default();
    let file_note = if deliver_files {
        "，完成后自动回传文件"
    } else {
        ""
    };
    let started = spawn_worker_task(
        Arc::clone(st),
        WorkerKind::Dsh,
        draft.prompt,
        focus.path.clone(),
        false,
        session,
        draft.source,
        options,
        deliver_files,
        Some((connection.id, focus)),
    )
    .await;
    match started {
        Ok(task) => MasterMessageOutcome {
            dispatched_task_ids: vec![task.id.clone()],
            task: Some(task.clone()),
            ..MasterMessageOutcome::text(format!(
                "已真实派发给 DSH 桌面端：任务 `{}` · 工作区 `{}`{session_note}{options_note}{file_note}。",
                task.id, task.project_name
            ))
        },
        Err(reason) => clarify_dispatch(st, reason).await,
    }
}

/// The workspace or session may have changed while the user was deciding.
async fn recheck(st: &BackendState, focus: &Focus, session: Option<&str>) -> Result<(), String> {
    if let Some(id) = session {
        let (_, sessions) = live_workspaces(st).await?;
        let available = sessions.iter().any(|s| {
            s.id == id
                && !s.active
                && s.directory()
                    .is_some_and(|dir| super::super::dsh_bridge::same_path(dir, &focus.path))
        });
        return if available {
            Ok(())
        } else {
            Err("未派单。原会话已归档、正在执行或目录已变化，请重新确认会话。".into())
        };
    }
    // Directories found through past sessions are verified again by the turn itself.
    let known = focus.workspace.starts_with("cwd:")
        || st
            .dsh_bridge
            .workspaces_snapshot()
            .await
            .iter()
            .any(|w| focus.matches(w));
    if known {
        Ok(())
    } else {
        Err("未派单。工作区已变化，请重新说明工作目录和任务。".into())
    }
}
