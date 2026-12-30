use crate::client;
use async_channel::Sender;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::Read,
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Deserialize, Default)]
#[serde(default, rename_all="camelCase")]
pub struct Message {
    pub session_id:String,
    pub created_at:String,
    pub source:Option<String>,
    // The conversation surface only needs the public step metadata.
    pub steps:Option<Vec<Step>>,
    pub dispatch_task_id:Option<String>,
    pub approval_id:Option<String>,
    pub error_card:Option<serde_json::Value>,
    pub id: String,
    pub role: String,
    pub content: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all="camelCase")]
pub struct Step {
    pub tool: String,
    pub status: String,
    pub duration_ms: Option<u64>,
}

impl Step {
    pub fn label(&self) -> &'static str {
        match self.tool.as_str() {
            "dsh_list_workspaces" => "核对工作区",
            "dsh_list_sessions" => "查看会话列表",
            "dsh_read_session" => "读取会话记录",
            "dsh_list_options" => "查看可用设置",
            "dsh_configure_session" => "更新会话设置",
            "dsh_dispatch_or_resume" => "安排任务",
            _ => "执行操作",
        }
    }
}

impl Message {
    /// The resident also writes a durable audit message after resolving a card.
    /// Only fold its generated header if that card is present and agrees.
    pub fn approval_notice(&self) -> Option<(&str, &'static str, bool)> {
        if self.role != "assistant" || self.approval_id.is_some() { return None; }
        let notice=self.content.strip_prefix("审批 ")?;
        if let Some(id)=notice.strip_suffix(" 已拒绝，未执行命令。") {
            return Some((id,"rejected",false));
        }
        let (id,output)=notice.split_once(" · 命令执行成功。\n\n")?;
        Some((id,"approved",!matches!(output.trim(),""|"命令已成功执行。")))
    }

    pub fn is_receipt(&self) -> bool {
        self.role == "assistant" && self.dispatch_task_id.is_some() && self.id.starts_with("ack-")
    }

    pub fn display(&self, expanded: bool) -> (&str, bool) {
        if expanded || self.content.len() <= 4096 {
            return (&self.content, false);
        }
        let limit = self.content.floor_char_boundary(4096);
        let prefix = &self.content[..limit];
        // Prefer a complete paragraph, then a complete line. A long unbroken line
        // must not leave half a ZWJ emoji or combining sequence in the preview.
        let end = prefix
            .rfind("\n\n")
            .filter(|&i| i >= 3072)
            .or_else(|| prefix.rfind('\n').filter(|&i| i >= 3072))
            .unwrap_or_else(|| {
                self.content
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .take_while(|&i| i <= limit)
                    .last()
                    .unwrap_or(0)
            });
        (&self.content[..end], true)
    }
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all="camelCase")]
pub struct Task {
    pub project_name:String,
    pub repo_root:String,
    pub working_dir:String,
    pub native_session_id:Option<String>,
    pub attempt_id:Option<String>,
    pub last_prompt:String,
    pub last_output_preview:String,
    pub updated_at:String,
    pub diff_summary:Option<String>,
    pub diff_patch:Option<String>,
    pub diff_deferred:bool,
    pub branch_name:Option<String>,
    pub worktree_path:Option<String>,
    pub terminal_tail:Option<Vec<String>>,
    pub output_files:Vec<String>,
    pub error_message:Option<String>,
    pub needs_review:bool,
    pub dsh_receipt:Option<serde_json::Value>,
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Deserialize,Default,Clone)]
#[serde(default,rename_all="camelCase")]
pub struct Approval {
    pub action_label:String,
    pub command_preview:String,
    pub impact_summary:String,
    pub target_path:String,
    pub branch_name:Option<String>,
    pub execution:Option<String>,
    pub note:Option<String>,
    pub created_at:Option<String>,
    pub id: String,
    pub status: String,
    #[serde(rename = "taskId")]
    pub task: String,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub offset: usize,
    pub before_id: String,
}

#[derive(Deserialize)]
pub struct Page {
    pub messages: Vec<Message>,
    pub cursor: Option<Cursor>,
}

// Diff patches and transcripts are loaded on demand.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Frame {
    ExecutionSnapshot {
        #[serde(default)] routines:Vec<serde_json::Value>,
        #[serde(default)] activities:Vec<serde_json::Value>,
        tasks: Vec<Task>,
        approvals: HashMap<String, Approval>,
        messages: HashMap<String, Vec<Message>>,
        history_cursors: HashMap<String, Cursor>,
    },
    MessageDelta {session_id:String, turn_id:String, delta:String, done:bool},
    HealthUpdate {health:serde_json::Value},
    DshBridgeUpdate {dsh_bridge:serde_json::Value},
    RoutineUpdated {routine:serde_json::Value},
    ActivityAdded {activity:serde_json::Value},
    Alert {title:String,message:String},
    MessageAdded {
        message: Message,
    },
    TaskUpdated {
        task: Task,
    },
    ApprovalRequested {
        approval: Approval,
    },
    ApprovalResolved {
        approval: Approval,
    },
    #[serde(other)]
    Ignore,
}

pub enum Event {
    Frame(usize, Frame),
    Failed(usize, String),
    Older(usize, Cursor, Result<Page, String>),
    Submit,
    Receipt(String, Result<serde_json::Value, String>),
    Response(String,bool,Result<serde_json::Value,String>),
    Key(u32),
    Edited,
    Reconnect(usize),
    // A second launch (tray/notification wake-up) asked for this session.
    OpenSession(String),
    // Resident window snapshot arrived (drafts + last session to restore).
    Restore(crate::snapshot::Restored),
    // Snapshot save finished (or timed out); the window may close now.
    CloseAfterSave,
}

// Shutting the socket wakes a blocked read on session change without an idle timer.
#[derive(Default)]
pub struct Connection(Arc<Mutex<Option<TcpStream>>>);

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(stream) = self.0.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Connection {
    pub fn open(id: String, generation: usize, tx: Sender<Event>) -> Self {
        let connection = Self::default();
        let handle = Arc::downgrade(&connection.0);
        thread::spawn(move || {
            let run = || -> Result<(), String> {
                client::ensure_background()?;
                let mut url =
                    reqwest::Url::parse("ws://127.0.0.1:8787/ws/events?history=recent&stream=1").unwrap();
                url.query_pairs_mut().append_pair("sessionId", &id);
                let stream = TcpStream::connect_timeout(
                    &([127, 0, 0, 1], 8787).into(),
                    Duration::from_secs(3),
                )
                .map_err(|_| "无法连接后台")?;
                if let Some(cell) = handle.upgrade() {
                    *cell.lock().unwrap() = Some(stream.try_clone().map_err(|e| e.to_string())?);
                } else {
                    return Ok(());
                }
                let (mut socket, _) =
                    tungstenite::client(url.as_str(), stream).map_err(|_| "无法订阅会话")?;
                loop {
                    let frame = match socket.read().map_err(|_| "后台连接已中断")? {
                        tungstenite::Message::Text(bytes) => {
                            serde_json::from_slice::<Frame>(bytes.as_bytes())
                                .map_err(|e| format!("无法读取会话：{e}"))?
                        }
                        tungstenite::Message::Close(_) => return Err("后台连接已关闭".into()),
                        _ => continue,
                    };
                    if !matches!(frame, Frame::Ignore)
                        && tx.send_blocking(Event::Frame(generation, frame)).is_err()
                    {
                        return Ok(());
                    }
                }
            };
            if let Err(message) = run() {
                let _ = tx.send_blocking(Event::Failed(generation, message));
            }
        });
        connection
    }
}

pub fn older(session: &str, cursor: &Cursor) -> Result<Page, String> {
    let mut url = reqwest::Url::parse("http://127.0.0.1:8787/api/sessions").unwrap();
    url.path_segments_mut()
        .unwrap()
        .extend([session, "messages"]);
    let res = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .query(cursor)
        .send()
        .map_err(|_| "无法读取更早的消息")?;
    if !res.status().is_success() {
        return Err("历史记录已变化，请刷新会话。".into());
    }
    serde_json::from_reader(res.take(16 * 1024 * 1024)).map_err(|_| "历史页过大或格式无效。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_markdown_preview_ends_on_a_utf8_boundary() {
        let msg = Message {
            id: "a".into(),
            role: "assistant".into(),
            content: format!("{}🚀\n```rust\nlet value = 1;\n```", "中".repeat(1365)),
            ..Default::default()
        };
        assert_eq!(msg.display(false).0.len(), 4095);
        assert!(msg.display(false).1);
        assert_eq!(msg.display(true), (msg.content.as_str(), false));
    }

    #[test]
    fn preview_prefers_paragraphs_and_never_splits_joined_emoji() {
        let mut msg = Message {
            id: "id".into(),
            role: "assistant".into(),
            content: format!("{}👩‍💻!", "a".repeat(4092)),
            ..Default::default()
        };
        assert_eq!(msg.display(false).0.len(), 4092);
        msg.content = format!("{}\n\n**{}**", "中".repeat(1300), "字".repeat(300));
        assert_eq!(msg.display(false).0.len(), 3900);
    }

    #[test]
    fn snapshot_reads_selected_history_and_ignores_other_state() {
        let data = serde_json::json!({
            "type":"execution_snapshot", "activities":[{}], "tasks":[], "approvals":{},
            "messages":{"chaobot":[{"id":"m","content":"测试","role":"assistant"}]},
            "historyCursors":{"chaobot":{"offset": 55, "beforeId":"m"}}
        });
        let Frame::ExecutionSnapshot {
            messages,
            history_cursors,
            ..
        } = serde_json::from_value(data).unwrap()
        else {
            panic!()
        };
        assert_eq!(
            messages["chaobot"][0].id,
            history_cursors["chaobot"].before_id
        );
        assert_eq!(history_cursors["chaobot"].offset, 55);
    }
}
