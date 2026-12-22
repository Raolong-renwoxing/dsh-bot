use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

use crate::wecom::format::is_dangerous_tool;
use crate::wecom::types::{SimpleTemplateCardSpec, TemplateCardAction, TemplateCardField};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalDecision {
    AllowedOnce,
    Rejected,
    Timeout,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalView {
    pub id: String,
    pub chat_key: String,
    pub title: String,
    pub reason: String,
    pub created_at: String,
}

struct PendingApproval {
    id: String,
    chat_key: String,
    title: String,
    reason: String,
    created_at_ms: i64,
    tx: Option<oneshot::Sender<ApprovalDecision>>,
}

pub fn parse_approval_text(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "批准" | "同意" | "允许" | "确认" | "通过" | "yes" | "y" | "ok" | "allow" | "approve" => {
            Some(true)
        }
        "拒绝" | "不同意" | "不允许" | "取消" | "驳回" | "no" | "n" | "deny" | "reject" | "cancel" => {
            Some(false)
        }
        _ => None,
    }
}

pub struct ApprovalRequest {
    pub id: Option<String>,
    pub chat_key: String,
    pub channel_id: String,
    pub chat_id: String,
    pub title: String,
    pub reason: String,
    pub tool_name: Option<String>,
    pub danger: Option<bool>,
    pub fields: Vec<TemplateCardField>,
}

pub struct ApprovalBroker {
    pending: Arc<Mutex<HashMap<String, PendingApproval>>>,
    seq: AtomicU64,
    timeout_secs: Arc<dyn Fn() -> u64 + Send + Sync>,
    send_card: Arc<dyn Fn(String, String, SimpleTemplateCardSpec) + Send + Sync>,
}

impl ApprovalBroker {
    pub fn new(
        timeout_secs: impl Fn() -> u64 + Send + Sync + 'static,
        send_card: impl Fn(String, String, SimpleTemplateCardSpec) + Send + Sync + 'static,
    ) -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            seq: AtomicU64::new(1),
            timeout_secs: Arc::new(timeout_secs),
            send_card: Arc::new(send_card),
        }
    }

    pub fn pending_count(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    pub fn list_pending(&self) -> Vec<PendingApprovalView> {
        self.pending
            .lock()
            .unwrap()
            .values()
            .map(|p| PendingApprovalView {
                id: p.id.clone(),
                chat_key: p.chat_key.clone(),
                title: p.title.clone(),
                reason: p.reason.clone(),
                created_at: chrono::DateTime::from_timestamp_millis(p.created_at_ms)
                    .unwrap_or_else(Utc::now)
                    .to_rfc3339(),
            })
            .collect()
    }

    pub fn has_pending_for_chat(&self, chat_key: &str) -> bool {
        self.pending
            .lock()
            .unwrap()
            .values()
            .any(|p| p.chat_key == chat_key)
    }

    pub fn next_id(&self) -> String {
        format!(
            "appr-{}-{}",
            Utc::now().timestamp_millis(),
            self.seq.fetch_add(1, Ordering::Relaxed)
        )
    }

    pub async fn request(&self, req: ApprovalRequest) -> (String, ApprovalDecision) {
        let id = req
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.next_id());
        let timeout_s = (self.timeout_secs)().max(10);
        let danger = req
            .danger
            .unwrap_or_else(|| req.tool_name.as_deref().map(is_dangerous_tool).unwrap_or(false));

        let (tx, rx) = oneshot::channel();
        {
            self.pending.lock().unwrap().insert(
                id.clone(),
                PendingApproval {
                    id: id.clone(),
                    chat_key: req.chat_key,
                    title: req.title.clone(),
                    reason: req.reason.clone(),
                    created_at_ms: Utc::now().timestamp_millis(),
                    tx: Some(tx),
                },
            );
        }

        let card = SimpleTemplateCardSpec {
            title: req.title,
            subtitle: Some(if danger {
                "高危操作 · 需要你确认".into()
            } else {
                "需要你确认".into()
            }),
            body: Some(req.reason),
            task_id: id.clone(),
            selection: Vec::new(),
            actions: vec![
                TemplateCardAction {
                    key: format!("approval:allow:{id}"),
                    text: if danger { "仍然批准".into() } else { "批准".into() },
                    style: "primary".into(),
                },
                TemplateCardAction {
                    key: format!("approval:deny:{id}"),
                    text: "拒绝".into(),
                    style: if danger { "danger".into() } else { "default".into() },
                },
            ],
            source_desc: Some(if danger {
                "高危操作审批".into()
            } else {
                "工具审批".into()
            }),
            source_desc_color: Some(if danger { 2 } else { 1 }),
            danger,
            fields: req.fields,
            links: Vec::new(),
            footer: Some(format!("⌛ {timeout_s} 秒内未处理将转回 DSH 网页端审批")),
        };
        (self.send_card)(req.channel_id, req.chat_id, card);

        let decision = match tokio::time::timeout(Duration::from_secs(timeout_s), rx).await {
            Ok(Ok(d)) => d,
            Ok(Err(_)) => ApprovalDecision::Cancelled,
            Err(_) => {
                self.settle(&id, ApprovalDecision::Timeout);
                ApprovalDecision::Timeout
            }
        };
        (id, decision)
    }

    pub fn try_handle_card_key(&self, key: &str, event_key: &str) -> (bool, Option<String>) {
        let trimmed = event_key.trim();
        let Some(rest) = trimmed.strip_prefix("approval:") else {
            return (false, None);
        };
        let mut parts = rest.splitn(2, ':');
        let (Some(verb), Some(id)) = (parts.next(), parts.next()) else {
            return (false, None);
        };
        let decision = match verb {
            "allow" => ApprovalDecision::AllowedOnce,
            "deny" => ApprovalDecision::Rejected,
            _ => return (false, None),
        };
        if !self.pending.lock().unwrap().get(id).is_some_and(|q| q.chat_key == key) {
            return (true,Some("审批已处理或不属于当前对话。".into()));
        }
        let ok = self.settle(id, decision);
        let msg = if ok {
            if decision == ApprovalDecision::AllowedOnce {
                "✅ 已批准该操作，正在继续执行。"
            } else {
                "🚫 已拒绝该操作，本轮不会执行。"
            }
        } else {
            "⌛ 该确认请求已过期或已处理。"
        };
        (true, Some(msg.to_string()))
    }

    pub fn try_handle_text(&self, chat_key: &str, text: &str) -> (bool, Option<String>) {
        let Some(allow) = parse_approval_text(text) else {
            return (false, None);
        };
        let target = {
            let map = self.pending.lock().unwrap();
            map.values()
                .filter(|p| p.chat_key == chat_key)
                .max_by_key(|p| p.created_at_ms)
                .map(|p| (p.id.clone(), p.title.clone()))
        };
        let Some((id, title)) = target else {
            return (false, None);
        };
        let decision = if allow {
            ApprovalDecision::AllowedOnce
        } else {
            ApprovalDecision::Rejected
        };
        self.settle(&id, decision);
        let msg = if allow {
            format!("✅ 已批准：{title}")
        } else {
            format!("❌ 已拒绝：{title}")
        };
        (true, Some(msg))
    }

    pub fn cancel_by_id(&self, id: &str) {
        self.settle(id, ApprovalDecision::Cancelled);
    }

    fn settle(&self, id: &str, decision: ApprovalDecision) -> bool {
        let entry = self.pending.lock().unwrap().remove(id);
        if let Some(mut p) = entry {
            if let Some(tx) = p.tx.take() {
                let _ = tx.send(decision);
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
    async fn settles_approval_by_card_key_and_text() {
        let broker = Arc::new(ApprovalBroker::new(|| 30, |_, _, _| {}));
        let b2 = broker.clone();
        let h = tokio::spawn(async move {
            b2.request(ApprovalRequest {
                id: None,
                chat_key: "ch1:single:u1".into(),
                channel_id: "ch1".into(),
                chat_id: "u1".into(),
                title: "执行命令".into(),
                reason: "ls".into(),
                tool_name: Some("bash".into()),
                danger: None,
                fields: Vec::new(),
            })
            .await
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(broker.has_pending_for_chat("ch1:single:u1"));
        let (handled, _) = broker.try_handle_text("ch1:single:u1", "批准");
        assert!(handled);
        let (_, decision) = h.await.unwrap();
        assert_eq!(decision, ApprovalDecision::AllowedOnce);
    }
}
