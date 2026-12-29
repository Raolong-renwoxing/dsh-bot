use super::models::{
    ActivityEvent, ApprovalRequest, ChatMessage, PersistedState, RoutineItem, WorkerKind,
    WorkerTask, WsServerEvent,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};

const PAGE_SIZE: usize = 50;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryQuery {
    history: Option<String>,
    session_id: Option<String>,
    pub stream: Option<u8>,
}

impl HistoryQuery {
    pub fn selected(&self) -> Option<&str> {
        self.session_id
            .as_deref()
            .filter(|id| self.recent() && !id.is_empty())
    }

    pub fn recent(&self) -> bool {
        self.history.as_deref() == Some("recent")
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Cursor {
    offset: usize,
    before_id: String,
}

#[derive(Serialize)]
pub(super) struct Page {
    messages: Vec<Arc<ChatMessage>>,
    cursor: Option<Cursor>,
}

impl Page {
    pub fn tail(messages: &[Arc<ChatMessage>]) -> Self {
        let offset = messages.len().saturating_sub(PAGE_SIZE);
        Self {
            messages: messages[offset..].to_vec(),
            cursor: (offset > 0).then(|| Cursor {
                offset,
                before_id: messages[offset].id.clone(),
            }),
        }
    }

    pub fn before(messages: &[Arc<ChatMessage>], cursor: Cursor) -> Option<Self> {
        let anchor = messages.get(cursor.offset)?;
        (anchor.id == cursor.before_id).then(|| Self::tail(&messages[..cursor.offset]))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExecutionSnapshot {
    tasks: Vec<WorkerTask>,
    messages: HashMap<String, Vec<Arc<ChatMessage>>>,
    approvals: HashMap<String, ApprovalRequest>,
    routines: Vec<RoutineItem>,
    activities: Vec<ActivityEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    history_cursors: Option<HashMap<String, Cursor>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    deferred_diff_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    history_session_id: Option<String>,
}

impl ExecutionSnapshot {
    pub fn capture(state: &PersistedState, recent: bool, selected: Option<&str>) -> Self {
        let mut cursors = HashMap::new();
        let messages = if recent {
            let mut tails = HashMap::new();
            let mut add = |id: &str, messages: &[Arc<ChatMessage>]| {
                let page = Page::tail(messages);
                if let Some(cursor) = page.cursor {
                    cursors.insert(id.to_owned(), cursor);
                }
                tails.insert(id.to_owned(), page.messages);
            };
            if let Some(id) = selected {
                add(
                    id,
                    state
                        .messages
                        .get(id)
                        .map(Vec::as_slice)
                        .unwrap_or_default(),
                );
            } else {
                for (id, messages) in &state.messages {
                    add(id, messages);
                }
            }
            tails
        } else {
            state.messages.clone()
        };
        let mut deferred_diff_ids = Vec::new();
        let tasks = state
            .tasks
            .iter()
            .filter(|t| t.worker == WorkerKind::Dsh)
            .cloned()
            .map(|mut task| {
                if recent && task.diff_patch.take().is_some() {
                    deferred_diff_ids.push(task.id.clone());
                }
                task
            })
            .collect();
        Self {
            tasks,
            messages,
            approvals: state.approvals.clone(),
            activities: state.activities.clone(),
            routines: state.routines.clone(),
            history_cursors: recent.then_some(cursors),
            deferred_diff_ids,
            history_session_id: selected.map(str::to_owned),
        }
    }

    pub fn encode(&self) -> serde_json::Result<String> {
        #[derive(Serialize)]
        struct Frame<'a> {
            r#type: &'static str,
            #[serde(flatten)]
            snapshot: &'a ExecutionSnapshot,
        }
        serde_json::to_string(&Frame {
            r#type: "execution_snapshot",
            snapshot: self,
        })
    }
}

pub(super) fn encode_event(mut event: WsServerEvent, recent: bool) -> serde_json::Result<String> {
    if let WsServerEvent::TaskUpdated { task } = &mut event {
        // Only mutate this subscriber's copy. Legacy clients still receive the patch.
        if recent && task.worker == WorkerKind::Dsh && task.diff_patch.take().is_some() {
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct DeferredUpdate {
                #[serde(flatten)]
                event: WsServerEvent,
                diff_deferred: bool,
            }
            return serde_json::to_string(&DeferredUpdate {
                event,
                diff_deferred: true,
            });
        }
    }
    serde_json::to_string(&event)
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(super) enum ClientEvent {
    SelectSession { session_id: String },
}

pub(super) fn encode_page(id: &str, page: Page) -> serde_json::Result<String> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Frame<'a> {
        r#type: &'static str,
        session_id: &'a str,
        page: Page,
    }
    serde_json::to_string(&Frame {
        r#type: "history_window",
        session_id: id,
        page,
    })
}
