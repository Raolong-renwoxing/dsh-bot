use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::wecom::client::WeComChannel;
use crate::wecom::format::{
    format_tool_hint, format_turn_footer, TurnEndReasonLike, EMPTY_REPLY_TEXT, PLACEHOLDER_THINKING,
};
use crate::wecom::types::ReplyFrameRef;

pub struct ActiveStream {
    pub session_id: String,
    pub channel_id: String,
    pub chat_id: String,
    pub stream_id: String,
    pub frame: ReplyFrameRef,
    pub accumulated: String,
    /// Source label prefixed to every bubble of this turn.
    pub source_label: String,
    pub last_push_at: Option<Instant>,
    pub closed: bool,
}

#[derive(Debug, Clone)]
pub struct PendingDelegationReport {
    pub source_channel_id: String,
    pub source_chat_id: String,
    pub target_bot_name: String,
}

/// Optional final-text polisher (the bot's small model). Receives only
/// the finished reply body — never stream deltas, tool hints or the
/// error footer — and must return the original on any failure.
pub type OutputPolisher =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = String> + Send>> + Send + Sync>;

/// Tracks live `session/follow` frames from DSH and drives throttled WeCom streaming bubbles.
pub struct StreamDispatcher {
    active: Mutex<HashMap<String, ActiveStream>>,
    last_assistant_text: Mutex<HashMap<String, String>>,
    delegations: Mutex<HashMap<String, Vec<PendingDelegationReport>>>,
    throttle_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    output_polisher: Mutex<Option<OutputPolisher>>,
}

impl StreamDispatcher {
    pub fn new(throttle_ms: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self {
            active: Mutex::new(HashMap::new()),
            last_assistant_text: Mutex::new(HashMap::new()),
            delegations: Mutex::new(HashMap::new()),
            throttle_ms: Arc::new(throttle_ms),
            output_polisher: Mutex::new(None),
        }
    }

    pub fn set_output_polisher(&self, polisher: OutputPolisher) {
        *self.output_polisher.lock().unwrap() = Some(polisher);
    }

    pub fn register_turn_target(
        &self,
        session_id: &str,
        channel: &Arc<WeComChannel>,
        chat_id: &str,
        frame: ReplyFrameRef,
        source_label: String,
    ) {
        let stream_id = format!(
            "s-{}-{}",
            chrono::Utc::now().timestamp_millis(),
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        let st = ActiveStream {
            session_id: session_id.to_string(),
            channel_id: channel.id().to_string(),
            chat_id: chat_id.to_string(),
            stream_id: stream_id.clone(),
            frame: frame.clone(),
            accumulated: String::new(),
            source_label,
            last_push_at: Some(Instant::now()),
            closed: false,
        };
        self.active.lock().unwrap().insert(session_id.to_string(), st);

        // Immediately send thinking placeholder so the user sees feedback right away.
        let ch = channel.clone();
        tokio::spawn(async move {
            let _ = ch.stream_delta(&frame, &stream_id, PLACEHOLDER_THINKING).await;
        });
    }

    pub fn register_delegation(&self, session_id: &str, report: PendingDelegationReport) {
        self.delegations
            .lock()
            .unwrap()
            .entry(session_id.to_string())
            .or_default()
            .push(report);
    }

    /// Sessions with a dispatched turn still awaiting/streaming a DSH
    /// reply — the bridge-side "已投递待回复" view of running work.
    pub fn active_session_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .active
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, a)| !a.closed)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    pub fn abort_stream(&self, session_id: &str) {
        self.active.lock().unwrap().remove(session_id);
        self.last_assistant_text.lock().unwrap().remove(session_id);
    }

    /// Process one `session/follow` frame value emitted by DSH over `/api/remote.mux`.
    pub async fn handle_follow_item<F>(
        &self,
        session_id: &str,
        value: &Value,
        allow_polish: bool,
        get_channel: F,
    ) -> Option<(String, String, Vec<String>)>
    where
        F: Fn(&str) -> Option<Arc<WeComChannel>>,
    {
        // DSH session/follow emits opening snapshot (`baseline`/`opening`) and live records.
        let rec_type = value["type"].as_str().unwrap_or("");
        if rec_type == "baseline" || rec_type == "snapshot" || rec_type == "opening" {
            // Skip historical events on initial attach.
            return None;
        }

        // Unwrap `{ type: "event", event: { ... } }` or `{ type: "live", chunk: { ... } }`
        let inner = if rec_type == "event" && value["event"].is_object() {
            &value["event"]
        } else if value["chunk"].is_object() {
            &value["chunk"]
        } else {
            value
        };

        let kind = inner["type"]
            .as_str()
            .or_else(|| inner["kind"].as_str())
            .unwrap_or("");

        // Live assistant streaming chunks
        if kind == "assistant/live-chunk" || kind == "text-delta" || rec_type == "assistant/live-chunk" {
            let delta = extract_delta(inner).or_else(|| extract_delta(value));
            let maybe_push = {
                let mut map = self.active.lock().unwrap();
                let active = map.get_mut(session_id)?;
                if active.closed {
                    return None;
                }
                if let Some(d) = delta {
                    active.accumulated.push_str(&d);
                } else if let Some(full) = extract_snapshot(inner) {
                    active.accumulated = full;
                } else {
                    return None;
                }
                let throttle = Duration::from_millis((self.throttle_ms)().max(100));
                let should_push = active
                    .last_push_at
                    .map(|t| t.elapsed() >= throttle)
                    .unwrap_or(true);
                if should_push && !active.accumulated.trim().is_empty() {
                    active.last_push_at = Some(Instant::now());
                    Some((
                        active.channel_id.clone(),
                        active.frame.clone(),
                        active.stream_id.clone(),
                        format!("{}\n\n{}", active.source_label, active.accumulated),
                    ))
                } else {
                    None
                }
            };
            if let Some((ch_id, frame, sid, text)) = maybe_push {
                if let Some(ch) = get_channel(&ch_id) {
                    let _ = ch.stream_delta(&frame, &sid, &text).await;
                }
            }
            return None;
        }

        // Tool call hint while no body text has streamed yet
        if kind == "tool/call" {
            let maybe_push = {
                let map = self.active.lock().unwrap();
                let active = map.get(session_id)?;
                if active.closed || !active.accumulated.trim().is_empty() {
                    return None;
                }
                let tool = inner["name"]
                    .as_str()
                    .or_else(|| inner["data"]["name"].as_str())
                    .or_else(|| inner["toolName"].as_str())
                    .unwrap_or("工具");
                Some((
                    active.channel_id.clone(),
                    active.frame.clone(),
                    active.stream_id.clone(),
                    format_tool_hint(tool),
                ))
            };
            if let Some((ch_id, frame, sid, hint)) = maybe_push {
                if let Some(ch) = get_channel(&ch_id) {
                    let _ = ch.stream_delta(&frame, &sid, &hint).await;
                }
            }
            return None;
        }

        // Finalized assistant message
        if kind == "assistant/message" {
            let text = extract_assistant_text(inner);
            if !text.is_empty() {
                self.last_assistant_text
                    .lock()
                    .unwrap()
                    .insert(session_id.to_string(), text.clone());
                if let Some(active) = self.active.lock().unwrap().get_mut(session_id) {
                    if !active.closed {
                        active.accumulated = text;
                    }
                }
            }
            return None;
        }

        // Turn end
        if kind == "turn/end" {
            let final_text = self
                .last_assistant_text
                .lock()
                .unwrap()
                .remove(session_id)
                .unwrap_or_default();

            let active = self.active.lock().unwrap().remove(session_id);
            let reason = TurnEndReasonLike {
                kind: inner["reason"]["kind"]
                    .as_str()
                    .or_else(|| inner["data"]["reason"]["kind"].as_str())
                    .or_else(|| inner["reason"].as_str())
                    .map(str::to_string),
                error_message: inner["reason"]["error"]["message"]
                    .as_str()
                    .or_else(|| inner["data"]["reason"]["error"]["message"].as_str())
                    .or_else(|| inner["reason"]["error"]["code"].as_str())
                    .map(str::to_string),
            };
            let footer = format_turn_footer(Some(&reason));

            let raw_body = if !final_text.trim().is_empty() {
                final_text.clone()
            } else {
                active
                    .as_ref()
                    .map(|a| a.accumulated.clone())
                    .unwrap_or_default()
            };
            // Polish only a clean final reply: aborted/blocked/error
            // turns keep their original text and footer untouched.
            let body = if allow_polish && footer.is_empty() && !raw_body.trim().is_empty() {
                let polisher = self.output_polisher.lock().unwrap().clone();
                match polisher {
                    Some(polish) => polish(raw_body).await,
                    None => raw_body,
                }
            } else {
                raw_body
            };

            let visible_body = if !body.trim().is_empty() {
                if footer.is_empty() {
                    body.clone()
                } else {
                    format!("{body}\n\n---\n{footer}")
                }
            } else if !footer.is_empty() {
                footer.clone()
            } else if active.is_some() {
                EMPTY_REPLY_TEXT.to_string()
            } else {
                String::new()
            };

            let mut message_ids = Vec::new();
            if let Some(a) = active {
                if !a.closed {
                    let composed = format!("{}\n\n{}", a.source_label, visible_body);
                    if let Some(ch) = get_channel(&a.channel_id) {
                        match ch.end_stream(&a.frame, &a.stream_id, &a.chat_id, &composed).await {
                            Ok(ids) => message_ids = ids,
                            Err(err) => {
                                tracing::warn!("[stream] end_stream failed: {err}");
                                if !err.is::<crate::wecom::client::MissingAck>() {
                                    message_ids = ch.send_tracked_markdown(&a.chat_id, &composed).await.unwrap_or_default();
                                }
                            }
                        }
                    }
                }
            }

            // Async bot delegation report push
            let report = {
                let mut dmap = self.delegations.lock().unwrap();
                let list = dmap.get_mut(session_id);
                if let Some(q) = list {
                    let item = if q.is_empty() { None } else { Some(q.remove(0)) };
                    if q.is_empty() {
                        dmap.remove(session_id);
                    }
                    item
                } else {
                    None
                }
            };
            if let Some(r) = report {
                if let Some(ch) = get_channel(&r.source_channel_id) {
                    let payload = format!(
                        "### 🤖 {} 已完成协作任务\n> 多 Bot 协作 · 异步委派结果\n\n{}",
                        r.target_bot_name,
                        if visible_body.trim().is_empty() { EMPTY_REPLY_TEXT } else { visible_body.trim() }
                    );
                    let _ = ch.proactive_send_markdown(&r.source_chat_id, &payload).await;
                }
            }

            return Some((session_id.to_string(), visible_body, message_ids));
        }

        None
    }
}

pub(super) fn extract_delta(v: &Value) -> Option<String> {
    if let Some(s) = v["delta"].as_str() {
        return Some(s.to_string());
    }
    if v["type"].as_str() == Some("text-delta") || v["kind"].as_str() == Some("text-delta") {
        if let Some(s) = v["text"].as_str() {
            return Some(s.to_string());
        }
    }
    if v["event"]["type"].as_str() == Some("text-delta") {
        if let Some(s) = v["event"]["text"].as_str() {
            return Some(s.to_string());
        }
    }
    None
}

pub(super) fn extract_snapshot(v: &Value) -> Option<String> {
    if let Some(s) = v["text"].as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = v["content"].as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = v["content"].as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|b| {
                if let Some(s) = b.as_str() {
                    Some(s)
                } else if b["type"].as_str() == Some("text") {
                    b["text"].as_str()
                } else {
                    None
                }
            })
            .collect();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

pub(super) fn extract_assistant_text(event: &Value) -> String {
    let msg = if event["message"].is_object() {
        &event["message"]
    } else if event["data"]["message"].is_object() {
        &event["data"]["message"]
    } else {
        event
    };
    if let Some(s) = msg["content"].as_str() {
        return s.to_string();
    }
    if let Some(arr) = msg["content"].as_array() {
        return arr
            .iter()
            .filter_map(|b| {
                if let Some(s) = b.as_str() {
                    Some(s)
                } else if b["type"].as_str() == Some("text") {
                    b["text"].as_str()
                } else {
                    None
                }
            })
            .collect();
    }
    event["text"].as_str().unwrap_or("").to_string()
}
