//! ChaoBot-specific execution boundaries. The session index is a projection, never a
//! source of authority for replaying an external operation.
use super::dsh_bridge::same_path;
use super::models::{
    ActivityEvent, ApprovalExecution, ChatMessage, ExecutionStep, PersistedState, TaskStatus,
    WorkerKind, WorkerTask, WsServerEvent,
};
use super::state::BackendState;
use chrono::Utc;
use uuid::Uuid;

impl ChatMessage {
    pub(super) fn assistant(session: &str, content: String) -> Self {
        Self {
            id: format!("a-{}", Uuid::new_v4().simple()),
            session_id: session.into(),
            content,
            role: "assistant".into(),
            created_at: Utc::now().to_rfc3339(),
            source: None,
            thinking: None,
            streaming: None,
            steps: None,
            dispatch_task_id: None,
            approval_id: None,
            error_card: None,
        }
    }
}

impl WorkerTask {
    pub(super) fn active(&self) -> bool {
        matches!(
            self.status,
            TaskStatus::Running
                | TaskStatus::Queued
                | TaskStatus::WaitingApproval
                | TaskStatus::WaitingInput
        )
    }

    pub(super) fn check_start(&self) -> Result<(), String> {
        if self.needs_review {
            return Err(format!(
                "任务 {} 的结果待核对，请在 ChaoBot 桌面端核对后确认。未重复派单。",
                self.id
            ));
        }
        if self.archived || self.active() {
            return Err(format!(
                "任务 {} 已归档或尚未结束，未重复派单。{}",
                self.id, self.last_output_preview
            ));
        }
        Ok(())
    }

    pub(super) fn begin_attempt(&mut self) {
        self.dsh_receipt = None;
        self.attempt_id = Uuid::new_v4().to_string();
        self.status = TaskStatus::Running;
        self.diff_summary = None;
        self.diff_patch = None;
        self.terminal_tail = None;
        self.output_files.clear();
        self.error_message = None;
        self.updated_at = Utc::now().to_rfc3339();
    }

    pub(super) fn interrupt(&mut self, reason: &str) {
        self.status = TaskStatus::Failed;
        self.needs_review = true;
        self.unread = true;
        self.updated_at = Utc::now().to_rfc3339();
        self.last_output_preview =
            format!("{reason}。执行结果待核对，请检查原会话和工作区。未自动重试。");
        self.error_message = Some(self.last_output_preview.clone());
    }
}

impl PersistedState {
    pub(super) fn recent_master<'a>(
        &'a self,
        scope: &'a str,
    ) -> impl Iterator<Item = &'a ChatMessage> {
        self.messages
            .get("chaobot")
            .into_iter()
            .flatten()
            .rev()
            .filter(move |m| self.master_scopes.get(&m.id).is_some_and(|s| s == scope))
            .map(AsRef::as_ref)
    }

    pub(super) fn record_message(&mut self, message: ChatMessage, events: &mut Vec<WsServerEvent>) {
        if message.session_id == "chaobot" {
            let mut scope = super::routing::scope();
            if let Some(id) = &message.dispatch_task_id {
                scope = self
                    .master_scopes
                    .entry(id.clone())
                    .or_insert(scope)
                    .clone();
            }
            self.master_scopes.insert(message.id.clone(), scope);
        }
        let message = std::sync::Arc::new(message);
        self.messages
            .entry(message.session_id.clone())
            .or_default()
            .push(message.clone());
        events.push(WsServerEvent::MessageAdded { message });
    }

    pub(super) fn record_activity(
        &mut self,
        activity: ActivityEvent,
        events: &mut Vec<WsServerEvent>,
    ) {
        self.activities.insert(0, activity.clone());
        self.activities.truncate(80);
        events.push(WsServerEvent::ActivityAdded { activity });
    }

    pub(super) fn check_session(&self, session: Option<&str>, except: &str) -> Result<(), String> {
        if let Some(task) = self.tasks.iter().find(|t| {
            t.id != except
                && t.worker == WorkerKind::Dsh
                && session.is_some()
                && t.native_session_id.as_deref() == session
                && (t.active() || t.needs_review)
        }) {
            return Err(format!(
                "原会话关联的任务 {} 正在执行或待核对，未重复派单。",
                task.id
            ));
        }
        Ok(())
    }

    pub(super) fn current_attempt(
        &mut self,
        id: &str,
        attempt: &str,
    ) -> Result<&mut WorkerTask, String> {
        self.tasks
            .iter_mut()
            .find(|t| t.id == id && t.attempt_id == attempt && t.active())
            .ok_or_else(|| "任务已取消或此轮已失效。".into())
    }

    /// Reconcile only the records whose in-process owner disappeared. Never infer
    /// success from a session id, a partial transcript, or an approval decision.
    pub(super) fn recover_interrupted(&mut self) -> bool {
        let mut notices = Vec::new();
        let mut recovering = false;
        let mut interrupted = Vec::new();
        for approval in self.approvals.values_mut() {
            if approval.execution == Some(ApprovalExecution::Running) {
                approval.execution = Some(ApprovalExecution::Unknown);
                interrupted.push(approval.clone());
                notices.push((
                    Some(approval.id.clone()),
                    ChatMessage::assistant(
                        &approval.task_id,
                        format!(
                        "审批 {} 已同意，应用在执行期间重启。结果未知，请核对工作区，未重新执行。",
                        approval.id
                    ),
                    ),
                ));
            }
        }
        for a in interrupted {
            self.mobile_approval(&a);
        }
        for task in &mut self.tasks {
            if task.worker != WorkerKind::Dsh || !task.active() {
                continue;
            }
            // A pending local card is durable. DSH waterfall requests belong to a
            // particular bridge generation and cannot be answered after restart.
            if task.status == TaskStatus::WaitingApproval
                && self.approvals.values().any(|a| {
                    a.task_id == task.id
                        && a.status == "pending"
                        && (task.attempt_id.is_empty() || a.id == task.attempt_id)
                        && same_path(&a.target_path, &task.working_dir)
                })
            {
                continue;
            }
            if task.can_reconcile() {
                task.mark_reconciling();
                recovering = true;
                continue;
            }
            task.interrupt("应用重启，本轮连接已结束");
            let mut notice = ChatMessage::assistant(
                "chaobot",
                format!("任务 `{}` · {}", task.id, task.last_output_preview),
            );
            notice.dispatch_task_id = Some(task.id.clone());
            notices.push((Some(task.id.clone()), notice));
        }
        for routine in self.routines.iter_mut().filter(|r| r.running) {
            routine.running = false;
            routine.last_status = "warning".into();
            routine.last_summary = "应用重启，执行结果待核对。未自动重试。".into();
            notices.push((
                None,
                ChatMessage::assistant(
                    "chaobot",
                    format!("{} · {}", routine.name, routine.last_summary),
                ),
            ));
        }
        for (id, mut steps) in std::mem::take(&mut self.active_turns) {
            mark_unknown(&mut steps);
            let mut msg = ChatMessage::assistant(
                "chaobot",
                format!(
                    "主控执行中断（{id}）。{}。请核对后指定剩余步骤，未自动重放工具。",
                    step_summary(&steps)
                ),
            );
            msg.steps = Some(steps);
            notices.push((Some(id), msg));
        }
        if notices.is_empty() {
            return recovering;
        }
        self.daemon_logs.push(format!(
            "WARN chaobot::recovery — 已记录 {} 条中断通知，未重放任务",
            notices.len()
        ));
        let mut events = Vec::new();
        for (owner, msg) in notices {
            if let Some(scope) = owner.and_then(|id| self.master_scopes.get(&id)) {
                self.master_scopes.insert(msg.id.clone(), scope.clone());
            }
            let message = std::sync::Arc::new(msg);
            self.messages
                .entry(message.session_id.clone())
                .or_default()
                .push(message.clone());
            events.push(WsServerEvent::MessageAdded { message });
        }
        self.mobile_events(&events, None);
        true
    }
}

fn mark_unknown(steps: &mut [ExecutionStep]) {
    for step in steps.iter_mut().filter(|s| s.status == "running") {
        step.status = "unknown".into();
        step.summary = "结果未知，请核对".into();
    }
}

pub(super) fn step_summary(steps: &[ExecutionStep]) -> String {
    steps
        .iter()
        .map(|s| s.summary.as_str())
        .collect::<Vec<_>>()
        .join("；")
}

impl BackendState {
    pub(super) async fn update_dsh_progress(
        &self,
        id: &str,
        attempt: &str,
        session: &str,
        status: TaskStatus,
    ) -> Result<(), String> {
        self.commit(|state, events| {
            state.check_session(Some(session), id)?;
            let task = state.current_attempt(id, attempt)?;
            task.native_session_id = Some(session.to_owned());
            task.status = status;
            task.last_output_preview = match status {
                TaskStatus::WaitingApproval => "请在 DSH 桌面端处理审批",
                TaskStatus::WaitingInput => "等待回答，可在 DSH 桌面端查看问题",
                _ => "DSH 执行中",
            }
            .into();
            task.updated_at = Utc::now().to_rfc3339();
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            Ok(())
        })
        .await
    }

    pub(super) async fn finish_turn(&self, id: &str, mut msg: ChatMessage) -> Result<(), String> {
        self.commit(|state, events| {
            if let Some(mut steps) = state.active_turns.remove(id) {
                mark_unknown(&mut steps);
                if msg.error_card.is_some() {
                    msg.role = "assistant".into();
                    msg.content =
                        format!("主控执行中断。{}。请核对后再继续。", step_summary(&steps));
                } else if let Some(step) = steps.last_mut().filter(|s| s.resume_question.is_some())
                {
                    // Publish the validated target and the question in the same commit.
                    // A concurrent turn in the paired chat may have superseded this one.
                    let scope = super::routing::scope();
                    let current = state
                        .recent_master(&scope)
                        .next()
                        .is_some_and(|m| m.id == id);
                    if !current {
                        step.resume_question = None;
                        msg.content = "主对话已更新，请重新指定要续跑的会话。".into();
                    } else if let Some(q) = &step.resume_question {
                        state.focus.insert(scope, q.focus.clone());
                    }
                }
                msg.steps = Some(steps);
            }
            state.record_message(msg, events);
            Ok(())
        })
        .await
    }
}
