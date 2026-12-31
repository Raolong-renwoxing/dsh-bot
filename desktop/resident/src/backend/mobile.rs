//! Private notices are committed with the state transition. The WebSocket
//! only acknowledges a particular revision, never a newer replacement.
use super::models::{
    ApprovalExecution, ApprovalRequest, PersistedState, TaskStatus, WorkerTask, WsServerEvent,
};
use super::routing;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// Shared with dispatch previews. An executable plan must fit in a single notice.
pub(super) const NOTICE_BYTES: usize = 3600;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Notice {
    pub scope: String,
    pub id: String,
    pub body: String,
    #[serde(default)]
    pub seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Card {
    pub scope: String,
    pub code: String,
    pub preview: String,
}

impl Card {
    pub fn render(&self) -> String {
        format!(
            "{}\n\n请逐项核对，回复「批准 {}」或「拒绝 {}」。",
            self.preview, self.code, self.code
        )
    }

    pub fn matches(&self, item: &ApprovalRequest) -> bool {
        self.scope == routing::scope() && preview(item).as_ref() == Some(&self.preview)
    }
}

// Do not allow Markdown to hide parts of a command or split it across pushes.
fn preview(a: &ApprovalRequest) -> Option<String> {
    let detail = format!(
        "审批单 {}\n任务 {} · {}\n目录 {}\n分支 {}\n命令 {}\n影响 {}",
        a.id,
        a.task_id,
        a.action_label,
        a.target_path,
        a.branch_name.as_deref().unwrap_or("未指定"),
        a.command_preview,
        a.impact_summary
    );
    if detail.len() > 3300
        || detail.contains(['`', '\r', '\0', '\u{200b}', '\u{feff}'])
        || detail
            .chars()
            .any(|c| matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        || a.command_preview.contains('\n')
        || a.target_path.contains('\n')
    {
        return None;
    }
    Some(format!("请确认本机命令\n\n```\n{detail}\n```"))
}

impl PersistedState {
    pub(super) fn queue_mobile(&mut self, key: &str, scope: String, mut body: String) {
        if body.len() > NOTICE_BYTES {
            body.truncate(body.floor_char_boundary(NOTICE_BYTES - "…\n完整内容已保存在电脑端。".len()));
            body.push_str("…\n完整内容已保存在电脑端。");
        }
        let seq = self.mobile_outbox.values().map(|n| n.seq).max().unwrap_or(0) + 1;
        self.mobile_outbox.insert(
            key.to_owned(),
            Notice {
                scope,
                id: Uuid::new_v4().simple().to_string(),
                body,
                seq,
            },
        );
    }

    pub(super) fn mobile_approval(&mut self, a: &ApprovalRequest) {
        let Some(scope) = self
            .master_scopes
            .get(&a.id)
            .filter(|s| s.starts_with("master/paired/"))
            .cloned()
        else {
            return;
        };
        let body = if a.status == "pending" {
            if let Some(preview) = preview(a) {
                let card = Card {
                    scope: scope.clone(),
                    preview,
                    code: Uuid::new_v4().simple().to_string()[..12].into(),
                };
                let body = card.render();
                self.mobile_cards.insert(a.id.clone(), card);
                body
            } else {
                "无法在手机完整显示命令，请到 ChaoBot 桌面核对审批单。".into()
            }
        } else {
            self.mobile_cards.remove(&a.id);
            self.mobile_outbox.remove(&a.id);
            let status = match a.execution {
                Some(ApprovalExecution::Running) => return,
                Some(ApprovalExecution::Succeeded) => "执行成功",
                Some(ApprovalExecution::Failed) => "执行失败，请在桌面查看详情",
                Some(ApprovalExecution::Unknown) => "结果待核对，未重新执行",
                None => "已拒绝，未执行",
            };
            format!("{} · {} · {status}", a.action_label, a.task_id)
        };
        self.queue_mobile(&a.id, scope, body);
    }

    fn mobile_task(&mut self, task: &WorkerTask) {
        let Some(scope) = self
            .master_scopes
            .get(&task.id)
            .filter(|s| s.starts_with("master/paired/"))
            .cloned()
        else {
            return;
        };
        if task.attempt_id.starts_with("apr-") {
            return;
        }
        let key = format!("{}:{}", task.id, task.attempt_id);
        let note = match task.status {
            TaskStatus::WaitingApproval | TaskStatus::WaitingInput | TaskStatus::Paused | TaskStatus::Cancelled => {
                let ds = task.display_state();
                if ds.next_step.is_empty() {
                    ds.label.to_owned()
                } else {
                    format!("{} · {}", ds.label, ds.next_step)
                }
            }
            TaskStatus::Completed | TaskStatus::Failed => {
                // A durable report follows in this same transaction.
                return;
            }
            _ => {
                self.mobile_outbox.remove(&key);
                return;
            }
        };
        self.queue_mobile(
            &key,
            scope,
            format!("{} · {} · {note}", task.project_name, task.id),
        );
    }

    pub(super) fn mobile_events(&mut self, events: &[WsServerEvent], before: Option<&Self>) {
        for event in events {
            match event {
                WsServerEvent::ApprovalRequested { approval }
                | WsServerEvent::ApprovalResolved { approval } => self.mobile_approval(approval),
                WsServerEvent::TaskUpdated { task }
                    if !before.is_some_and(|s| {
                        s.tasks.iter().any(|t| {
                            t.id == task.id
                                && t.attempt_id == task.attempt_id
                                && t.status == task.status
                        })
                    }) =>
                {
                    self.mobile_task(task)
                }
                WsServerEvent::MessageAdded { message } => {
                    if let Some(id) = message
                        .dispatch_task_id
                        .as_deref()
                        .filter(|_| !message.id.starts_with("ack-"))
                    {
                        let Some(scope) = self
                            .master_scopes
                            .get(id)
                            .filter(|s| s.starts_with("master/paired/"))
                            .cloned()
                        else {
                            continue;
                        };
                        let Some(task) = self.tasks.iter().find(|t| t.id == id) else {
                            continue;
                        };
                        self.queue_mobile(
                            &format!("{id}:{}", task.attempt_id),
                            scope,
                            message.content.clone(),
                        );
                    } else if message.session_id == "chaobot"
                        && message.approval_id.is_none()
                        && message.source.as_deref() == Some("desktop")
                        && matches!(message.role.as_str(), "user" | "assistant")
                        && !message.content.trim().is_empty()
                    {
                        let Some(scope) = self
                            .master_scopes
                            .get(&message.id)
                            .filter(|s| s.starts_with("master/paired/"))
                            .cloned()
                        else {
                            continue;
                        };
                        let body = if message.role == "user" {
                            format!("【桌面】{}", message.content)
                        } else {
                            message.content.clone()
                        };
                        self.queue_mobile(&format!("chat:{}", message.id), scope, body);
                    }
                }
                _ => {}
            }
        }
    }
}
