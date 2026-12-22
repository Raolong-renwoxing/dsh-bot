use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

use super::service::cards;
use crate::wecom::types::{SimpleTemplateCardSpec, TemplateCardAction};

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
    Answered(HashMap<String, Vec<String>>),
    Cancelled,
    Timeout,
}

struct PendingQuestion {
    id: String,
    chat_key: String,
    items: Vec<QuestionPromptItem>,
    index: usize,
    revision: u64,
    selected: Vec<usize>,
    answers: HashMap<String, Vec<String>>,
    channel_id: String,
    chat_id: String,
    created_at_ms: i64,
    tx: Option<oneshot::Sender<QuestionOutcome>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionView {
    pub id: String,
    pub chat_key: String,
    pub question: String,
    pub options: Vec<(String, String)>,
    pub multi_select: bool,
    pub selected: Vec<usize>,
}

impl PendingQuestion {
    fn view(&self) -> QuestionView {
        let item = &self.items[self.index];
        let question = if self.items.len() == 1 {
            item.question.clone()
        } else {
            format!(
                "{} / {} · {}",
                self.index + 1,
                self.items.len(),
                item.question
            )
        };
        QuestionView {
            id: format!("{}-{}", self.id, self.revision),
            chat_key: self.chat_key.clone(),
            question,
            options: item
                .options
                .iter()
                .map(|o| (o.label.clone(), o.description.clone().unwrap_or_default()))
                .collect(),
            multi_select: item.multi_select,
            selected: self.selected.clone(),
        }
    }
}

impl QuestionView {
    pub fn card(&self, page: usize) -> Option<SimpleTemplateCardSpec> {
        let mut options = self.options.clone();
        for i in &self.selected {
            options[*i].0.insert_str(0, "✓ ");
        }
        let hint = if self.multi_select {
            format!("多选 · 已选 {} 项", self.selected.len())
        } else {
            "单选".into()
        };
        // Reserve a slot for submitting the multi-select set.
        let mut card = cards::menu(
            &self.id,
            &self.question,
            &hint,
            &options,
            self.multi_select,
            page,
        )?;
        card.source_desc = Some("主助理 · DSH 需要确认".into());
        if self.question.chars().count() > 26 {
            card.title = "需要你的选择".into();
            card.body = Some(self.question.clone());
        }
        for a in card.actions.iter_mut().chain(&mut card.selection) {
            a.key = a.key.replacen("route:", "question:", 1);
            if a.key.ends_with(":back") {
                *a = TemplateCardAction {
                    key: format!("question:{}:done", self.id),
                    text: "提交多选".into(),
                    style: "primary".into(),
                };
            } else if self.multi_select && a.key.ends_with(":submit") {
                a.text = "勾选或取消".into();
            }
        }
        Some(card)
    }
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
                    items,
                    index: 0,
                    revision: 0,
                    selected: vec![],
                    answers: HashMap::new(),
                    channel_id,
                    chat_id,
                    created_at_ms: Utc::now().timestamp_millis(),
                    tx: Some(tx),
                },
            );
            if let Some(cid) = call_id {
                self.by_call_id.lock().unwrap().insert(cid, id.clone());
            }
        }

        self.show(&id, 0);
        match tokio::time::timeout(Duration::from_secs(timeout_s), rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => QuestionOutcome::Cancelled,
            Err(_) => {
                self.settle(&id, QuestionOutcome::Timeout);
                QuestionOutcome::Timeout
            }
        }
    }

    pub fn list(&self) -> Vec<QuestionView> {
        self.pending
            .lock()
            .unwrap()
            .values()
            .map(PendingQuestion::view)
            .collect()
    }

    fn show(&self, id: &str, page: usize) {
        let data = self
            .pending
            .lock()
            .unwrap()
            .get(id)
            .map(|q| (q.view(), q.channel_id.clone(), q.chat_id.clone()));
        if let Some((view, channel, chat)) = data {
            if let Some(card) = view.card(page) {
                (self.send_card)(channel, chat, card);
            } else {
                (self.send_markdown)(
                    channel,
                    chat,
                    format!("{}\n请直接回复你的答案，或回复「取消」。", view.question),
                );
            }
        }
    }

    pub fn answer(
        &self,
        key: &str,
        view_id: &str,
        value: &str,
        typed: bool,
    ) -> Result<String, String> {
        let mut pending = self.pending.lock().unwrap();
        let q = pending
            .values_mut()
            .find(|q| q.chat_key == key && q.view().id == view_id)
            .ok_or("提问已处理或过期")?;
        let id = q.id.clone();
        let item = &q.items[q.index];
        let value = value.trim();
        if value.is_empty() {
            return Err("请先输入答案".into());
        }
        let (outcome, summary) = if matches!(value, "取消" | "cancel") {
            (QuestionOutcome::Cancelled, "已取消本次提问".to_owned())
        } else {
            let picked = if !typed && value == "done" && item.multi_select {
                if q.selected.is_empty() {
                    return Err("请先选择至少一项".into());
                }
                q.selected.clone()
            } else if !typed
                || (!item.options.is_empty()
                    && value
                        .chars()
                        .all(|c| c.is_ascii_digit() || " ,，、\t".contains(c)))
            {
                let mut indices = vec![];
                for token in value
                    .split([' ', ',', '，', '、', '\t'])
                    .filter(|t| !t.is_empty())
                {
                    let i = token
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| n.checked_sub(1))
                        .filter(|i| *i < item.options.len())
                        .ok_or("选项超出范围，请重新选择")?;
                    if !indices.contains(&i) {
                        indices.push(i);
                    }
                }
                if indices.is_empty() || (!item.multi_select && indices.len() != 1) {
                    return Err("请选择有效选项".into());
                }
                if !typed && item.multi_select {
                    let i = indices[0];
                    if q.selected.contains(&i) {
                        q.selected.retain(|n| *n != i);
                    } else {
                        q.selected.push(i);
                    }
                    q.revision += 1;
                    drop(pending);
                    self.show(&id, i / 10);
                    return Ok("已更新选择".into());
                }
                indices
            } else {
                vec![]
            };
            let answers = if picked.is_empty() {
                vec![value.to_string()]
            } else {
                picked
                    .iter()
                    .map(|i| item.options[*i].label.clone())
                    .collect::<Vec<_>>()
            };
            let summary = format!("已回答 · {}", answers.join("、"));
            q.answers.insert(item.id.clone(), answers);
            if q.index + 1 < q.items.len() {
                q.index += 1;
                q.selected.clear();
                q.revision += 1;
                drop(pending);
                self.show(&id, 0);
                return Ok(summary);
            }
            (
                QuestionOutcome::Answered(std::mem::take(&mut q.answers)),
                summary,
            )
        };
        let mut q = pending.remove(&id).unwrap();
        drop(pending);
        self.by_call_id.lock().unwrap().retain(|_, v| *v != id);
        if let Some(tx) = q.tx.take() {
            let _ = tx.send(outcome);
        }
        Ok(summary)
    }

    pub fn try_handle_text(&self, chat_key: &str, text: &str) -> (bool, Option<String>) {
        let found = self
            .pending
            .lock()
            .unwrap()
            .values()
            .filter(|q| q.chat_key == chat_key)
            .max_by_key(|q| q.created_at_ms)
            .map(|q| (q.id.clone(), q.view()));
        let Some((id, view)) = found else {
            return (false, None);
        };
        if let Some(page) = text
            .trim()
            .strip_prefix('第')
            .and_then(|s| s.strip_suffix('页'))
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
        {
            if view.card(page).is_some() {
                self.show(&id, page);
                return (true, None);
            }
            return (true, Some("没有这一页".into()));
        }
        (
            true,
            Some(
                self.answer(chat_key, &view.id, text, true)
                    .unwrap_or_else(|err| err),
            ),
        )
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

    #[tokio::test]
    async fn multi_page_answers_survive_followup_and_stale_clicks() {
        let broker = Arc::new(QuestionBroker::new(|| 15, |_, _, _| {}, |_, _, _| {}));
        let questions = vec![
            QuestionPromptItem {
                id: "languages".into(),
                question: "选语言".into(),
                header: None,
                multi_select: true,
                options: (0..23)
                    .map(|i| QuestionOption {
                        label: format!("语言,{i}"),
                        description: None,
                    })
                    .collect(),
            },
            QuestionPromptItem {
                id: "name".into(),
                question: "项目名".into(),
                header: None,
                multi_select: false,
                options: vec![],
            },
        ];
        let copy = broker.clone();
        let handle = tokio::spawn(async move {
            copy.ask("k".into(), "c".into(), "u".into(), questions, None)
                .await
        });
        tokio::task::yield_now().await;
        let view = broker.list().pop().unwrap();
        let card = view.card(1).unwrap();
        assert_eq!(card.selection.len(), 10);
        assert!(card.selection[0].key.ends_with(":pick:10"));
        assert!(card.actions.iter().any(|a| a.key.ends_with(":done")));
        assert!(broker.answer("other", &view.id, "11", false).is_err());
        assert!(broker.answer("k", &view.id, "24", false).is_err());
        broker.answer("k", &view.id, "11", false).unwrap();
        assert!(broker.answer("k", &view.id, "11", false).is_err());
        broker
            .answer("k", &broker.list()[0].id, "3", false)
            .unwrap();
        let updated = broker.list().pop().unwrap();
        assert_eq!(updated.selected, vec![10, 2]);
        broker.answer("k", &updated.id, "done", false).unwrap();
        assert!(broker.list()[0].options.is_empty());
        broker.try_handle_text("k", "a,b");
        let QuestionOutcome::Answered(map) = handle.await.unwrap() else {
            panic!()
        };
        assert_eq!(map["languages"], ["语言,10", "语言,2"]);
        assert_eq!(map["name"], ["a,b"]);
        assert_eq!(broker.pending_count(), 0);
    }

    #[test]
    fn parses_single_and_multi_select_replies() {
        let item = QuestionPromptItem {
            id: "q1".into(),
            question: "选择语言".into(),
            header: None,
            options: vec![
                QuestionOption {
                    label: "Rust".into(),
                    description: None,
                },
                QuestionOption {
                    label: "TS".into(),
                    description: None,
                },
                QuestionOption {
                    label: "Go".into(),
                    description: None,
                },
            ],
            multi_select: true,
        };
        assert_eq!(parse_question_reply("1, 3", &item), "Rust, Go");
        assert_eq!(parse_question_reply("2", &item), "TS");
    }
}
