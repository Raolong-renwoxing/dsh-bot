//! The model proposes a target. Only an explicit reply to a durable, complete
//! preview can authorize an otherwise ambiguous instruction.
use super::*;
use crate::backend::{mobile::NOTICE_BYTES, models::PersistedState};
use routing::PendingDispatch;

const PLAN_LIFETIME: i64 = 300;

impl PendingDispatch {
    fn preview(&self) -> Result<String, String> {
        let mut lines = Vec::new();
        let mut target_lines = Vec::with_capacity(self.choices.len());
        for (i, f) in self.choices.iter().enumerate() {
            let mode = f
                .session
                .as_ref()
                .map_or_else(|| "新建会话".into(), |id| format!("续接会话 {id}"));
            target_lines.push(format!("{}. {} · {} · {mode}", i + 1, f.workspace, f.path));
        }
        lines.push(format!("目标：\n{}", target_lines.join("\n")));
        if !self.plan_summary.trim().is_empty() {
            lines.push(format!("方案摘要：{}", self.plan_summary.trim()));
        }
        lines.push(format!("优化后指令：\n{}", self.prompt));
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
                lines.push(format!("执行参数：{settings}"));
            }
        }
        if self.deliver_files {
            lines.push("产出回传：完成后将文件发送到原企微聊天。".into());
        }
        // Render every user/model-controlled field literally, including the target.
        let detail = lines.join("\n\n");
        let lower = detail.to_ascii_lowercase();
        let hidden_tag = [
            "think",
            "thinking",
            "thought",
            "|thought|",
            "|think|",
            "reasoning",
            "analysis",
            "tool_call",
            "tool_calls",
            "function_call",
        ]
        .iter()
        .any(|tag| lower.contains(&format!("<{tag}>")) || lower.contains(&format!("</{tag}>")));
        if detail.contains("```")
            || hidden_tag
            || detail.chars().any(|c| {
                (c.is_control() && !matches!(c, '\n' | '\t'))
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' |
                    '\u{2060}'..='\u{2069}' | '\u{feff}')
            })
        {
            return Err(
                "无法完整显示确认内容。请去除代码围栏、隐藏标记或控制字符后重新提交。".into(),
            );
        }
        let suffix = if self.proposal { "" } else { " 序号" };
        let text = format!(
            "执行方案（尚未派单，请核对后确认）\n\n```\n{detail}\n```\n\n请在 5 分钟内回复「确认 {}{suffix}」同意执行，或回复「取消」放弃（直接提出修改意见将作废原方案）。",
            self.code
        );
        if text.len() > NOTICE_BYTES {
            return Err(
                "方案过长，无法完整显示，未派单。请缩短任务并明确工作目录后重新确认。".into(),
            );
        }
        Ok(text)
    }

    fn expired(&self) -> bool {
        !(0..PLAN_LIFETIME).contains(&Utc::now().timestamp().saturating_sub(self.created))
    }

    // A crash between preparing the plan and publishing its card cannot leave
    // an executable offer. Never authorize a truncated or rewritten card.
    pub(super) fn published(&self, state: &PersistedState, scope: &str) -> bool {
        if self.plan_hash != self.compute_hash(scope) {
            return false;
        }
        let Ok(preview) = self.preview() else {
            return false;
        };
        state.messages.get("chaobot").is_some_and(|messages| {
            messages.iter().rev().any(|msg| {
                msg.role == "assistant"
                    && msg.content == preview
                    && state
                        .master_scopes
                        .get(&msg.id)
                        .is_some_and(|owner| owner == scope)
            })
        })
    }

    pub(super) fn consume(&self, state: &mut PersistedState, scope: &str) -> Result<(), String> {
        if !state.pending_dispatches.get(scope).is_some_and(|current| {
            current.code == self.code
                && current.plan_hash == self.plan_hash
                && !current.expired()
                && current.published(state, scope)
        }) {
            return Err("确认已处理、方案已变更或已过期，未重复派单。".into());
        }
        state.pending_dispatches.remove(scope);
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::backend) async fn offer(
    st: &BackendState,
    raw_request: String,
    prompt: String,
    plan_summary: String,
    choices: Vec<Focus>,
    options: Option<DshOptions>,
    proposal: bool,
    deliver_files: bool,
) -> Result<String, String> {
    let scope = routing::scope();
    let mut pending = PendingDispatch {
        created: Utc::now().timestamp(),
        code: Uuid::new_v4().simple().to_string()[..16].into(),
        raw_request,
        prompt,
        plan_summary,
        plan_hash: String::new(),
        options,
        choices,
        proposal,
        deliver_files,
    };
    pending.plan_hash = pending.compute_hash(&scope);
    let preview = if pending.choices.is_empty() || (proposal && pending.choices.len() != 1) {
        Err("没有唯一可用的目标，未派单。".into())
    } else if pending.prompt.trim().is_empty() || pending.prompt.chars().count() > 2500 {
        Err("优化后指令为空或过长，未生成确认方案。".into())
    } else {
        pending.preview()
    };
    st.commit(|state, _| {
        state
            .pending_dispatches
            .retain(|key, p| key != &scope && !p.expired());
        if preview.is_ok() {
            state.pending_dispatches.insert(scope, pending);
        }
        Ok(())
    })
    .await?;
    preview
}

pub(super) async fn answer(
    st: &Arc<BackendState>,
    input: &MasterMessageInput,
) -> Result<Option<MasterMessageOutcome>, String> {
    let text = input.content.trim();
    let key = routing::scope();
    let tagged = text.strip_prefix("确认 ");
    let number = text.strip_prefix("工作区 ").unwrap_or(text).trim();
    let numeric = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    let bare_confirm = matches!(routing::command(text), Some(Command::Confirm));
    let state = st.state.read().await;
    let Some(p) = state.pending_dispatches.get(&key).cloned() else {
        if tagged.is_some() || bare_confirm || (numeric && text.starts_with("工作区 ")) {
            return Err("没有对应的待确认任务，未派单。".into());
        }
        return Ok(None);
    };
    let expired = p.expired();
    let valid = p.published(&state, &key);
    drop(state);
    let choosing = tagged.is_some() || numeric || bare_confirm;
    let cancel = matches!(routing::command(text), Some(Command::Cancel));
    let mut modified = false;
    if choosing && !expired && valid {
        let Some(rest) = tagged else {
            return Err("请带上本次方案的确认码回复，未派单。".into());
        };
        let (code, extra) = rest.split_once(' ').unwrap_or((rest, ""));
        if code != p.code {
            return Err("确认码或序号不匹配，未派单。".into());
        }
        modified = input.dsh_options.is_some()
            || input.repo_root.is_some()
            || input.force_dispatch
            || (!extra.is_empty() && (p.proposal || !extra.bytes().all(|c| c.is_ascii_digit())));
        if !modified {
            let index = if p.proposal { "1" } else { extra };
            let index = index
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .filter(|&i| i < p.choices.len())
                .ok_or("编号不在列表里，请带上确认码和正确编号或回复「取消」。")?;
            let f = &p.choices[index];
            let conn = st
                .dsh_bridge
                .connection()
                .await
                .ok_or("DSH 暂未连接，请恢复连接后再确认。")?;
            let (spaces, sessions) = if f.session.is_some() || f.workspace.starts_with("cwd:") {
                live_workspaces(st).await?
            } else {
                (st.dsh_bridge.workspaces_snapshot().await, Vec::new())
            };
            let w = spaces
                .iter()
                .find(|w| {
                    w.id == f.workspace && crate::backend::dsh_bridge::same_path(&w.path, &f.path)
                })
                .ok_or("目录已变化，未派单。请重新发送任务。")?;
            if let Some(sid) = &f.session {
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
            let task = spawn_worker_task(st.clone(), input.source, conn.id, &p, index).await?;
            let session_note = task
                .native_session_id
                .as_deref()
                .map(|sid| format!("，续接会话 `{sid}`"))
                .unwrap_or_default();
            let reply = format!(
                "已登记任务 `{}` · 工作区 `{}`{session_note}：正在等待 DSH 确认。完成后会在这里汇报。",
                task.id, task.project_name
            );
            return Ok(Some(MasterMessageOutcome {
                dispatched_task_ids: vec![task.id.clone()],
                ..MasterMessageOutcome::text(reply)
            }));
        }
    }
    // Cancel, expiry or a new topic/modification invalidates only the preview we saw.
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
        return Err("确认已过期，原方案未执行，请重新发送任务。".into());
    }
    if choosing && !valid {
        return Err("待确认方案校验不一致，已作废且未派单，请重新发起任务。".into());
    }
    if modified {
        return Err("检测到修改意见，原确认方案已作废（未派单）。请直接说明修改后的要求，我会重新生成执行方案。".into());
    }
    Ok(None)
}
