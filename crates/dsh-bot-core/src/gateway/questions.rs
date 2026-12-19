use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

use crate::wecom::format::clip_text;
use crate::wecom::types::{SimpleTemplateCardSpec, TemplateCardAction, TemplateCardField};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionOption {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionPromptItem {
    pub id: String,
    pub question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionOutcome {
    Answered(HashMap<String, String>),
    Cancelled,
    Timeout,
}

struct PendingQuestion {
    id: String,
    chat_key: String,
    items: Vec<QuestionPromptItem>,
    created_at_ms: i64,
    tx: Option<oneshot::Sender<QuestionOutcome>>,
}

pub fn parse_question_reply(text: &str, item: &QuestionPromptItem) -> String {
    let trimmed = text.trim();
    if item.options.is_empty() {
        return trimmed.to_string();
    }
    if item.multi_select
        && trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ' ' | ',' | '，' | '、' | '\t'))
    {
        let mut seen = HashSet::new();
        let mut picked = Vec::new();
        for tok in trimmed.split(|c: char| matches!(c, ' ' | ',' | '，' | '、' | '\t')) {
            if let Ok(n) = tok.parse::<usize>() {
                if n >= 1 && n <= item.options.len() && seen.insert(n) {
                    picked.push(item.options[n - 1].label.clone());
                }
            }
        }
        if !picked.is_empty() {
            return picked.join(", ");
        }
    }
    if let Ok(n) = trimmed.parse::<usize>() {
        if n >= 1 && n <= item.options.len() {
            return item.options[n - 1].label.clone();
        }
    }
    trimmed.to_string()
}

pub struct QuestionBroker {
    pending: Arc<Mutex<HashMap<String, PendingQuestion>>>,
    by_call_id: Arc<Mutex<HashMap<String, String>>>,
    seq: AtomicU64,
    timeout_secs: Arc<dyn Fn() -> u64 + Send + Sync>,
    send_card: Arc<dyn Fn(String, String, SimpleTemplateCardSpec) + Send + Sync>,
    send_markdown: Arc<dyn Fn(String, String, String) + Send + Sync>,
}

impl QuestionBroker {
    pub fn new(
        timeout_secs: impl Fn() -> u64 + Send + Sync + 'static,
        send_card: impl Fn(String, String, SimpleTemplateCardSpec) + Send + Sync + 'static,
        send_markdown: impl Fn(String, String, String) + Send + Sync + 'static,
    ) -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            by_call_id: Arc::new(Mutex::new(HashMap::new())),
            seq: AtomicU64::new(1),
            timeout_secs: Arc::new(timeout_secs),
            send_card: Arc::new(send_card),
            send_markdown: Arc::new(send_markdown),
        }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    pub fn has_pending_for_chat(&self, chat_key: &str) -> bool {
        self.pending
            .lock()
            .unwrap()
            .values()
            .any(|q| q.chat_key == chat_key)
    }

    pub async fn ask(
        &self,
        chat_key: String,
        channel_id: String,
        chat_id: String,
        items: Vec<QuestionPromptItem>,
        call_id: Option<String>,
    ) -> QuestionOutcome {
        if items.is_empty() {
            return QuestionOutcome::Answered(HashMap::new());
        }
        let id = format!(
            "q-{}-{}",
            Utc::now().timestamp_millis(),
            self.seq.fetch_add(1, Ordering::Relaxed)
        );
        let timeout_s = (self.timeout_secs)().max(10);
        let (tx, rx) = oneshot::channel();
        {
            self.pending.lock().unwrap().insert(
                id.clone(),
                PendingQuestion {
                    id: id.clone(),
                    chat_key,
                    items: items.clone(),
                    created_at_ms: Utc::now().timestamp_millis(),
                    tx: Some(tx),
                },
            );
            if let Some(cid) = call_id {
                self.by_call_id.lock().unwrap().insert(cid, id.clone());
            }
        }

        let first = &items[0];
        if items.len() == 1
            && !first.multi_select
            && !first.options.is_empty()
            && first.options.len() <= 6
        {
            let card = SimpleTemplateCardSpec {
                title: "需要你选择一个选项".into(),
                subtitle: Some(clip_text(&first.question, 30)),
                body: if first.question.chars().count() > 30 {
                    Some(first.question.clone())
                } else {
                    None
                },
                task_id: id.clone(),
                actions: first
                    .options
                    .iter()
                    .enumerate()
                    .map(|(idx, opt)| TemplateCardAction {
                        key: format!("question:{id}:{idx}"),
                        text: clip_text(&opt.label, 10),
                        style: if idx == 0 { "primary".into() } else { "default".into() },
                    })
                    .collect(),
                source_desc: Some("等待你的回答".into()),
                source_desc_color: Some(3),
                danger: false,
                fields: first
                    .options
                    .iter()
                    .enumerate()
                    .take(6)
                    .map(|(idx, opt)| TemplateCardField {
                        key: (idx + 1).to_string(),
                        value: match &opt.description {
                            Some(d) if !d.is_empty() => format!("{} — {d}", opt.label),
                            _ => opt.label.clone(),
                        },
                    })
                    .collect(),
                links: Vec::new(),
                footer: Some("也可以直接回数字编号或文字".into()),
            };
            (self.send_card)(channel_id, chat_id, card);
        } else {
            let mut blocks = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let head = if items.len() > 1 {
                    format!("**{}. {}**", i + 1, item.question)
                } else {
                    format!("**{}**", item.question)
                };
                let mut lines = vec![head];
                for (j, opt) in item.options.iter().enumerate() {
                    let desc = opt
                        .description
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(|d| format!(" — {d}"))
                        .unwrap_or_default();
                    lines.push(format!("  {}. {}{desc}", j + 1, opt.label));
                }
                blocks.push(lines.join("\n"));
            }
            blocks.push("> 💡 直接回复选项编号或文字即可继续；回「取消」可放弃本次提问。".into());
            (self.send_markdown)(channel_id, chat_id, blocks.join("\n\n"));
        }

        match tokio::time::timeout(Duration::from_secs(timeout_s), rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => QuestionOutcome::Cancelled,
            Err(_) => {
                self.settle(&id, QuestionOutcome::Timeout);
                QuestionOutcome::Timeout
            }
        }
    }

    pub fn try_handle_card_key(&self, event_key: &str) -> (bool, Option<String>) {
        let trimmed = event_key.trim();
        let Some(rest) = trimmed.strip_prefix("question:") else {
            return (false, None);
        };
        let mut parts = rest.splitn(2, ':');
        let (Some(id), Some(idx_raw)) = (parts.next(), parts.next()) else {
            return (false, None);
        };
        let Ok(idx) = idx_raw.parse::<usize>() else {
            return (false, None);
        };
        let entry = {
            let map = self.pending.lock().unwrap();
            map.get(id).map(|q| q.items.first().cloned())
        };
        let Some(Some(item)) = entry else {
            return (true, Some("⌛ 该提问已过期或已回答。".into()));
        };
        let label = item
            .options
            .get(idx)
            .map(|o| o.label.clone())
            .unwrap_or_else(|| idx_raw.to_string());
        let mut answers = HashMap::new();
        answers.insert(item.id, label.clone());
        self.settle(id, QuestionOutcome::Answered(answers));
        (true, Some(format!("✅ 已选择：**{label}**")))
    }

    pub fn try_handle_text(&self, chat_key: &str, text: &str) -> (bool, Option<String>) {
        let found = {
            let map = self.pending.lock().unwrap();
            map.values()
                .filter(|q| q.chat_key == chat_key)
                .max_by_key(|q| q.created_at_ms)
                .map(|q| (q.id.clone(), q.items.clone()))
        };
        let Some((id, items)) = found else {
            return (false, None);
        };
        let t = text.trim();
        if t == "取消" || t.eq_ignore_ascii_case("cancel") {
            self.settle(&id, QuestionOutcome::Cancelled);
            return (true, Some("🚫 已取消本次提问。".into()));
        }
        let mut answers = HashMap::new();
        if items.len() == 1 {
            answers.insert(items[0].id.clone(), parse_question_reply(t, &items[0]));
        } else {
            let parts: Vec<&str> = t
                .split(|c| c == '\n' || c == ';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            for (i, item) in items.iter().enumerate() {
                let raw = parts.get(i).copied().unwrap_or(t);
                answers.insert(item.id.clone(), parse_question_reply(raw, item));
            }
        }
        let summary = answers.values().cloned().collect::<Vec<_>>().join(" / ");
        self.settle(&id, QuestionOutcome::Answered(answers));
        (true, Some(format!("✅ 已收到回答：**{summary}**")))
    }

    pub fn cancel_by_call_id(&self, call_id: &str) -> bool {
        let id = self.by_call_id.lock().unwrap().remove(call_id);
        match id {
            Some(id) => self.settle(&id, QuestionOutcome::Cancelled),
            None => false,
        }
    }

    fn settle(&self, id: &str, outcome: QuestionOutcome) -> bool {
        let entry = self.pending.lock().unwrap().remove(id);
        if let Some(mut q) = entry {
            self.by_call_id.lock().unwrap().retain(|_, v| v != id);
            if let Some(tx) = q.tx.take() {
                let _ = tx.send(outcome);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_and_multi_select_replies() {
        let item = QuestionPromptItem {
            id: "q1".into(),
            question: "选择语言".into(),
            header: None,
            options: vec![
                QuestionOption { label: "Rust".into(), description: None },
                QuestionOption { label: "TS".into(), description: None },
                QuestionOption { label: "Go".into(), description: None },
            ],
            multi_select: true,
        };
        assert_eq!(parse_question_reply("1, 3", &item), "Rust, Go");
        assert_eq!(parse_question_reply("2", &item), "TS");
    }
}
