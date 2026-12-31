//! Desktop notifications follow committed state, independently of open windows.
use super::models::{
    ApprovalRequest, PersistedState, TaskStatus, WorkerKind, WorkerTask, WsServerEvent,
};
use super::state::BackendState;
use std::collections::{HashMap, HashSet};
use tokio::sync::broadcast::{error::RecvError, Receiver};

#[derive(Default, Debug, PartialEq)]
pub(crate) struct Summary {
    pub pending: usize,
    pub running: usize,
    pub target: Option<String>,
}

pub(crate) struct Notice {
    pub title: String,
    pub body: String,
    pub session: String,
}

pub(crate) struct Update {
    pub summary: Summary,
    pub notices: Vec<Notice>,
}

#[derive(Default)]
struct Projection {
    // Only IDs, routing information and attempt IDs survive event delivery.
    pending: HashMap<String, (String, String)>,
    running: HashSet<String>,
    milestones: HashMap<String, (String, TaskStatus)>,
}

impl Projection {
    fn summary(&self) -> Summary {
        Summary {
            pending: self.pending.len(),
            running: self.running.len(),
            target: self
                .pending
                .iter()
                .min_by_key(|(id, (time, _))| (time, *id))
                .map(|(_, (_, task))| task.clone()),
        }
    }

    fn approval(&mut self, item: &ApprovalRequest) -> bool {
        if item.status != "pending" {
            self.pending.remove(&item.id);
            return false;
        }
        self.pending
            .insert(
                item.id.clone(),
                (item.created_at.clone(), item.task_id.clone()),
            )
            .is_none()
    }

    fn task(&mut self, task: &WorkerTask) -> bool {
        if task.worker != WorkerKind::Dsh {
            return false;
        }
        if !task.archived && matches!(task.status, TaskStatus::Running | TaskStatus::Queued) {
            self.running.insert(task.id.clone());
        } else {
            self.running.remove(&task.id);
        }
        if task.archived
            || task.status == TaskStatus::WaitingApproval && task.attempt_id.starts_with("apr-")
            || !matches!(
                task.status,
                TaskStatus::Completed
                    | TaskStatus::Failed
                    | TaskStatus::WaitingApproval
                    | TaskStatus::WaitingInput
            )
        {
            self.milestones.remove(&task.id);
            return false;
        }
        let mark = (task.attempt_id.clone(), task.status);
        self.milestones
            .insert(task.id.clone(), mark.clone())
            .as_ref()
            != Some(&mark)
    }

    fn snapshot(state: &PersistedState, previous: Option<&Self>) -> (Self, Vec<Notice>) {
        let mut current = Self::default();
        let mut notices = Vec::new();
        for item in state.approvals.values() {
            if current.approval(item) && previous.is_some_and(|p| !p.pending.contains_key(&item.id))
            {
                notices.push(Notice::approval(item));
            }
        }
        for task in &state.tasks {
            if current.task(task)
                && previous
                    .is_some_and(|p| p.milestones.get(&task.id) != current.milestones.get(&task.id))
            {
                notices.push(Notice::milestone(task));
            }
        }
        (current, notices)
    }
}

impl Notice {
    fn approval(item: &ApprovalRequest) -> Self {
        Self {
            title: format!("高风险操作等待审批 ({})", item.task_id),
            body: format!("{} · {}", item.action_label, item.command_preview),
            session: item.task_id.clone(),
        }
    }

    fn milestone(task: &WorkerTask) -> Self {
        let label = match task.status {
            _ if task.needs_review => "结果待核对",
            TaskStatus::Failed => "执行失败",
            TaskStatus::WaitingInput => "等待回答",
            TaskStatus::WaitingApproval => "等待 DSH 审批",
            _ => "已完成",
        };
        Self {
            title: format!("ChaoBot 任务 {} {label}", task.id),
            body: task.title.clone(),
            session: task.id.clone(),
        }
    }
}

pub(crate) struct Feed {
    current: Projection,
    events: Receiver<WsServerEvent>,
}

impl Feed {
    pub async fn subscribe(state: &BackendState) -> (Self, Summary) {
        let guard = state.state.read().await;
        let (current, _) = Projection::snapshot(&guard, None);
        let summary = current.summary();
        (
            Self {
                current,
                events: state.events_tx.subscribe(),
            },
            summary,
        )
    }

    pub async fn next(&mut self, state: &BackendState) -> Option<Update> {
        let before = self.current.summary();
        loop {
            let notices = match self.events.recv().await {
                Ok(WsServerEvent::TaskUpdated { task }) => self
                    .current
                    .task(&task)
                    .then(|| Notice::milestone(&task))
                    .into_iter()
                    .collect::<Vec<_>>(),
                Ok(
                    WsServerEvent::ApprovalRequested { approval }
                    | WsServerEvent::ApprovalResolved { approval },
                ) => self
                    .current
                    .approval(&approval)
                    .then(|| Notice::approval(&approval))
                    .into_iter()
                    .collect(),
                Ok(_) => continue,
                Err(RecvError::Closed) => return None,
                Err(RecvError::Lagged(_)) => {
                    let guard = state.state.read().await;
                    let (current, notices) = Projection::snapshot(&guard, Some(&self.current));
                    self.current = current;
                    self.events = state.events_tx.subscribe();
                    notices
                }
            };
            let summary = self.current.summary();
            if summary != before || !notices.is_empty() {
                return Some(Update { summary, notices });
            }
        }
    }
}
