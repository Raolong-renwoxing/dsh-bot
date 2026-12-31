//! The model proposes a target. Only an explicit reply to a durable, complete
//! preview can authorize an otherwise ambiguous instruction.
use super::*;
use routing::PendingDispatch;

impl PendingDispatch {
    fn preview(&self) -> Result<String, String> {
        if self.prompt.contains("```") {
            return Err("任务中包含代码块，无法生成完整的确认卡。请明确指定目录和会话。".into());
        }
        let mut lines = vec![format!(
            "还未派单。请核对以下任务。\n\n```\n{}\n```",
            self.prompt
        )];
        for (i, f) in self.choices.iter().enumerate() {
            let mode = f
                .session
                .as_ref()
                .map_or_else(|| "新建会话".into(), |id| format!("续接会话 {id}"));
            lines.push(format!("{}. {} · {} · {mode}", i + 1, f.workspace, f.path));
        }
        if let Some(options) = &self.options {
            let mut settings = format_dsh_options_summary(options);
            if let Some(provider) = &options.provider {
                settings.push_str(&format!(" · 提供方 {provider}"));
            }
            if let Some(effort) = options
                .reasoning_effort
                .as_ref()
                .filter(|_| options.model.is_none())
            {
                settings.push_str(&format!(" · 推理强度 {effort}"));
            }
            if !settings.is_empty() {
                lines.push(settings);
            }
        }
        if self.deliver_files {
            lines.push("完成后将文件发送到原企微聊天。".into());
        }
        let reply = if self.proposal {
            format!("确认 {}", self.code)
        } else if routing::scope().starts_with("master/paired/") {
            format!("确认 {} 序号", self.code)
        } else {
            "工作区 序号".into()
        };
        lines.push(format!("请在 5 分钟内回复「{reply}」或「取消」。"));
        let text = lines.join("\n\n");
        if text.len() > 4000 || text.contains(['\0', '\r', '\u{202e}']) {
            return Err("无法完整显示确认内容。请缩短任务并明确指定工作目录。".into());
        }
        Ok(text)
    }
}

pub(super) async fn offer(
    st: &BackendState,
    prompt: String,
    choices: Vec<Focus>,
    options: Option<DshOptions>,
    proposal: bool,
    deliver_files: bool,
) -> Result<String, String> {
    if choices.is_empty() {
        return Err("没有可用工作目录，未派单。".into());
    }
    let pending = PendingDispatch {
        created: Utc::now().timestamp(),
        code: Uuid::new_v4().simple().to_string()[..10].into(),
        choices,
        prompt,
        options,
        proposal,
        deliver_files,
    };
    let text = pending.preview()?;
    st.commit(|state, _| {
        state
            .pending_dispatches
            .retain(|_, p| (0..300).contains(&(pending.created.saturating_sub(p.created))));
        state.pending_dispatches.insert(routing::scope(), pending);
        Ok(())
    })
    .await?;
    Ok(text)
}

pub(super) async fn answer(
    st: &Arc<BackendState>,
    input: &MasterMessageInput,
) -> Result<Option<MasterMessageOutcome>, String> {
    let text = input.content.trim();
    let key = routing::scope();
    let pending = st.state.read().await.pending_dispatches.get(&key).cloned();
    let tagged = text.strip_prefix("确认 ");
    let number = text.strip_prefix("工作区 ").unwrap_or(text).trim();
    let numeric = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let bare_confirm = matches!(routing::command(text), Some(Command::Confirm));
    let Some(p) = pending else {
        if tagged.is_some() || bare_confirm || (numeric && text.starts_with("工作区 ")) {
            return Err("没有对应的待确认任务，未派单。".into());
        }
        return Ok(None);
    };
    let cancel = matches!(routing::command(text), Some(Command::Cancel));
    let expired = !(0..300).contains(&Utc::now().timestamp().saturating_sub(p.created));
    let choosing = tagged.is_some() || numeric || bare_confirm;
    let mut selected = None;
    if choosing && !expired {
        let index = if let Some(rest) = tagged {
            let (code, n) = rest.split_once(' ').unwrap_or((rest, ""));
            if code != p.code || p.proposal != n.is_empty() {
                return Err("确认码或序号不匹配，未派单。".into());
            }
            if p.proposal {
                "1"
            } else {
                n
            }
        } else if bare_confirm {
            if p.choices.len() == 1 {
                "1"
            } else {
                return Err("有多个可选目录，请按提示回复「工作区 序号」或「确认 码 序号」，未派单。".into());
            }
        } else if !p.proposal && !key.starts_with("master/paired/") {
            number
        } else {
            return Err("请带上本次确认码回复，未派单。".into());
        };
        let f = index
            .parse::<usize>()
            .ok()
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| p.choices.get(i))
            .ok_or("编号不在列表里，请核对编号或回复「取消」。")?;
        let conn = st
            .dsh_bridge
            .connection()
            .await
            .ok_or("DSH 暂未连接，请恢复连接后再确认。")?;
        let spaces = st.dsh_bridge.workspaces_snapshot().await;
        let w = spaces
            .iter()
            .find(|w| w.id == f.workspace && w.path == f.path)
            .ok_or("目录已变化，未派单。请重新发送任务。")?;
        if let Some(sid) = &f.session {
            let (_, sessions) = live_workspaces(st).await?;
            if !sessions
                .iter()
                .any(|s| &s.id == sid && !s.active && session_in_workspace(s, w))
            {
                return Err("会话已归档、繁忙或已变化，未派单。".into());
            }
        }
        if p.deliver_files && input.source != "wecom" {
            return Err("请在原企微私聊确认文件回传。".into());
        }
        selected = Some((conn.id, f.clone()));
    }
    if let Some((bridge, f)) = selected {
        let task = spawn_worker_task(
            st.clone(),
            WorkerKind::Dsh,
            p.prompt,
            f.path.clone(),
            false,
            f.session.clone(),
            input.source,
            p.options,
            p.deliver_files,
            Some((bridge, f)),
            Some(&p.code),
        )
        .await?;
        return Ok(Some(MasterMessageOutcome {
            dispatched_task_ids: vec![task.id.clone()],
            ..MasterMessageOutcome::text(format!(
                "已派单给 DSH · {} · {}",
                task.project_name, task.id
            ))
        }));
    }
    // Cancel, expiry or a new topic invalidates only the preview we saw.
    st.commit(|state, _| {
        if !state
            .pending_dispatches
            .get(&key)
            .is_some_and(|v| v.code == p.code)
        {
            return Err("本次确认已失效，未派单。".into());
        }
        state.pending_dispatches.remove(&key);
        Ok(())
    })
    .await?;
    if cancel {
        return Err("已取消待确认的请求，未发起新任务。".into());
    }
    if choosing && expired {
        return Err("确认已过期，请重新发送任务。".into());
    }
    Ok(None)
}
