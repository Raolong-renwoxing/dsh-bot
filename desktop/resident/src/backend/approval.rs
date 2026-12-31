//! Local shell approvals are independent of DSH's connection-bound waterfall requests.
use super::dsh_bridge::same_path;
use super::models::{
    ApprovalExecution, ApprovalRequest, ChatMessage, StoredConfig, TaskStatus, WorkerKind,
    WsServerEvent,
};
use super::risk::{assess_input, RiskAssessment};
use super::state::BackendState;
use super::tools::{run_approved_shell_command, CommandError};
use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

pub(super) async fn maybe_intercept_high_risk(
    st: &Arc<BackendState>,
    cfg: &StoredConfig,
    session_id: &str,
    content: &str,
    repo_root: Option<&str>,
    request: Option<&ChatMessage>,
) -> Option<String> {
    if !cfg.safety.require_high_risk_approval {
        return None;
    }
    let RiskAssessment::HighRisk {
        category,
        command_preview,
        reason,
    } = assess_input(content)
    else {
        return None;
    };
    if !cfg.safety.high_risk_actions.contains(&category) {
        return None;
    }

    if command_preview.is_empty() || command_preview.contains(['\0', '\r', '\n']) {
        let note = "已停止。请提供一条完整的单行命令和目标目录，再核对审批单。";
        st.append_message(ChatMessage::assistant(session_id, note.into()))
            .await;
        return Some(note.into());
    }
    let id = format!("apr-{}", Uuid::new_v4().simple());
    let reply = format!(
        "检测到高风险操作 **{}**，已暂停。请在 ChaoBot 桌面端核对审批单 `{id}` 的命令和目录。",
        category.label_zh()
    );
    let result = st
        .commit(|state, events| {
            let (target_path, branch_name) = if session_id == "chaobot" {
                (repo_root.ok_or("审批缺少工作目录。")?.to_string(), None)
            } else {
                let native = state
                    .tasks
                    .iter()
                    .find(|t| t.id == session_id)
                    .and_then(|t| t.native_session_id.as_deref());
                state.check_session(native, session_id)?;
                let task = state
                    .tasks
                    .iter_mut()
                    .find(|t| t.id == session_id && t.worker == WorkerKind::Dsh)
                    .ok_or("原任务不存在，未申请审批。")?;
                task.check_start()?;
                task.status = TaskStatus::WaitingApproval;
                task.dsh_receipt = None;
                task.attempt_id = id.clone();
                task.unread = true;
                task.updated_at = Utc::now().to_rfc3339();
                task.last_output_preview = format!("等待审批：{}", category.label_zh());
                events.push(WsServerEvent::TaskUpdated { task: task.clone() });
                (task.working_dir.clone(), task.branch_name.clone())
            };
            let approval = ApprovalRequest {
                id: id.clone(),
                task_id: session_id.into(),
                worker: WorkerKind::Dsh,
                category,
                action_label: category.label_zh().into(),
                target_path,
                branch_name,
                command_preview,
                impact_summary: reason,
                status: "pending".into(),
                decided_at: None,
                note: None,
                created_at: Utc::now().to_rfc3339(),
                execution: None,
            };
            let scope = super::routing::scope();
            if session_id == "chaobot" || state.master_scopes.get(session_id) == Some(&scope) {
                state.master_scopes.insert(id.clone(), scope);
            }
            state.approvals.insert(id.clone(), approval.clone());
            events.push(WsServerEvent::ApprovalRequested { approval });
            if let Some(msg) = request {
                state.record_message(msg.clone(), events);
            }
            let mut card = ChatMessage::assistant(session_id, reply.clone());
            card.approval_id = Some(id.clone());
            state.record_message(card, events);
            Ok(())
        })
        .await;
    Some(match result {
        Ok(()) => reply,
        Err(err) => format!("高风险操作已停止，未执行。{err}"),
    })
}

/// Claim a pending command at most once. The bool indicates an already resolved card.
pub(super) async fn decide(
    st: Arc<BackendState>,
    id: String,
    approved: bool,
    note: Option<String>,
    phone_code: Option<&str>,
) -> Result<bool, String> {
    // Keep the live account stable until the durable claim has committed.
    let account = if phone_code.is_some() {
        Some(st.config.read().await)
    } else {
        None
    };
    let result = st
        .commit(|state, events| {
            let (apr_task_id, apr_target_path) = {
                let apr = state.approvals.get(&id).ok_or("未找到对应的审批记录")?;
                if let Some(code) = phone_code {
                    if account.as_ref().and_then(|c| c.wecom.shared_scope())
                        != Some(super::routing::scope())
                        || !state
                            .mobile_cards
                            .get(&id)
                            .is_some_and(|c| c.code == code && c.matches(apr))
                        || state.master_scopes.get(&id) != Some(&super::routing::scope())
                    {
                        return Err("审批单已变化或不可用，请在电脑端重新核对。".into());
                    }
                }
                if apr.status != "pending" || apr.execution.is_some() {
                    return Ok(None);
                }
                (apr.task_id.clone(), apr.target_path.clone())
            };
            if approved
                && state.approvals.values().any(|other| {
                    other.id != id
                        && other.execution == Some(ApprovalExecution::Running)
                        && same_path(&other.target_path, &apr_target_path)
                })
            {
                return Err("该目录已有本机审批命令正在执行，请等待完成后再操作。".into());
            }
            if apr_task_id != "chaobot" {
                let target = state.tasks.iter_mut().find(|t| {
                    t.id == apr_task_id
                        && !t.archived
                        && t.status == TaskStatus::WaitingApproval
                        && same_path(&t.working_dir, &apr_target_path)
                        && (t.attempt_id.is_empty() || t.attempt_id == id)
                });
                if approved && target.is_none() {
                    return Err("原任务已失效或目录已变化，未执行审批命令。".into());
                }
                if let Some(task) = target {
                    task.dsh_receipt = None;
                    task.attempt_id = id.clone();
                    task.status = if approved {
                        TaskStatus::Running
                    } else {
                        TaskStatus::Paused
                    };
                    task.updated_at = Utc::now().to_rfc3339();
                    task.last_output_preview = if approved {
                        "正在执行本机审批命令"
                    } else {
                        "已拒绝，未执行命令"
                    }
                    .into();
                    events.push(WsServerEvent::TaskUpdated { task: task.clone() });
                }
            }
            let apr = state.approvals.get_mut(&id).ok_or("未找到对应的审批记录")?;
            apr.status = if approved { "approved" } else { "rejected" }.into();
            apr.decided_at = Some(Utc::now().to_rfc3339());
            apr.note = note.filter(|s| !s.trim().is_empty());
            apr.execution = approved.then_some(ApprovalExecution::Running);
            let approval = apr.clone();
            state.daemon_logs.push(format!(
                "INFO chaobot::audit — {} {} {}",
                approval.id, approval.task_id, approval.status
            ));
            events.push(WsServerEvent::ApprovalResolved {
                approval: approval.clone(),
            });
            if !approved {
                let msg = ChatMessage::assistant(
                    &approval.task_id,
                    format!("审批 {} 已拒绝，未执行命令。", approval.id),
                );
                let scope = state
                    .master_scopes
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| "master/legacy-approval".into());
                super::routing::CONVERSATION
                    .sync_scope(scope, || state.record_message(msg, events));
            }
            Ok(Some(approval))
        })
        .await?;
    drop(account);
    let Some(approval) = result else {
        return Ok(true);
    };
    if approved {
        let scope = st
            .state
            .read()
            .await
            .master_scopes
            .get(&approval.id)
            .cloned()
            .unwrap_or_else(|| "master/legacy-approval".into());
        tokio::spawn(super::routing::CONVERSATION.scope(scope, execute_approval(st, approval)));
    }
    Ok(false)
}

async fn execute_approval(st: Arc<BackendState>, approval: ApprovalRequest) {
    let result = run_approved_shell_command(&approval.command_preview, &approval.target_path).await;
    let (execution, summary, detail) = match result {
        Ok(out) => (ApprovalExecution::Succeeded, "执行成功", out),
        Err(CommandError::Failed(err)) => (ApprovalExecution::Failed, "执行失败", err),
        Err(CommandError::Unknown(err)) => {
            (ApprovalExecution::Unknown, "结果未知，请核对后再操作", err)
        }
    };
    let saved = st
        .commit(|state, events| {
            let apr = state
                .approvals
                .get_mut(&approval.id)
                .filter(|a| a.execution == Some(ApprovalExecution::Running))
                .ok_or("审批记录已失效")?;
            apr.execution = Some(execution);
            events.push(WsServerEvent::ApprovalResolved {
                approval: apr.clone(),
            });
            if let Some(task) = state.tasks.iter_mut().find(|t| {
                t.id == approval.task_id
                    && t.attempt_id == approval.id
                    && t.status == TaskStatus::Running
            }) {
                task.status = if execution == ApprovalExecution::Succeeded {
                    TaskStatus::Completed
                } else {
                    TaskStatus::Failed
                };
                task.needs_review = execution == ApprovalExecution::Unknown;
                task.updated_at = Utc::now().to_rfc3339();
                task.last_output_preview = format!("审批命令{summary}");
                task.error_message = (execution != ApprovalExecution::Succeeded)
                    .then(|| task.last_output_preview.clone());
                events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            }
            let message = ChatMessage::assistant(
                &approval.task_id,
                format!(
                    "审批 {} · 命令{summary}。\n\n{}",
                    approval.id,
                    detail.chars().take(600).collect::<String>()
                ),
            );
            state.record_message(message, events);
            Ok(())
        })
        .await;
    if let Err(err) = saved {
        st.push_log(format!(
            "ERROR chaobot::audit — {} 命令结果未保存：{err}",
            approval.id
        ))
        .await;
    }
}
