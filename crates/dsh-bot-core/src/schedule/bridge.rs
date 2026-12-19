use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::dsh::DshWebClient;
use crate::fs_util::atomic_write_json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SchedulePushMode {
    #[default]
    Summary,
    Full,
    Silent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleWeComBinding {
    pub schedule_id: String,
    pub bot_id: String,
    pub channel_id: String,
    pub chat_id: String,
    pub chat_type: String,
    pub push_mode: SchedulePushMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_push_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_push_ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_push_error: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRuleInput {
    pub kind: String, // after | at | every | daily | weekly | cron
    pub after_seconds: Option<u64>,
    pub at: Option<String>,
    pub every_seconds: Option<u64>,
    pub time: Option<String>,
    pub time_zone: Option<String>,
    pub weekdays: Option<Vec<u8>>,
    pub expression: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleCreateInput {
    pub title: String,
    pub prompt: String,
    pub rule: ScheduleRuleInput,
    pub bot_id: String,
    pub target_session_id: Option<String>,
    pub cwd: Option<String>,
    pub channel_id: Option<String>,
    pub chat_id: Option<String>,
    pub chat_type: Option<String>,
    pub push_mode: Option<SchedulePushMode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleLastDelivery {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedScheduleEntry {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    pub rule_summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_delivery: Option<ScheduleLastDelivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<ScheduleWeComBinding>,
}

pub struct ScheduleBridge {
    bindings_file: PathBuf,
    bindings: HashMap<String, ScheduleWeComBinding>,
    pending_by_session: HashMap<String, Vec<String>>,
}

impl ScheduleBridge {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            bindings_file: data_dir.join("schedule-bindings.json"),
            bindings: HashMap::new(),
            pending_by_session: HashMap::new(),
        }
    }

    pub fn load(&mut self) -> Result<()> {
        if !self.bindings_file.exists() {
            return Ok(());
        }
        if let Ok(raw) = fs::read_to_string(&self.bindings_file) {
            if let Ok(list) = serde_json::from_str::<Vec<ScheduleWeComBinding>>(&raw) {
                self.bindings.clear();
                for item in list {
                    if !item.schedule_id.is_empty() {
                        self.bindings.insert(item.schedule_id.clone(), item);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn get_binding(&self, schedule_id: &str) -> Option<ScheduleWeComBinding> {
        self.bindings.get(schedule_id).cloned()
    }

    pub fn mark_delivery_pending(&mut self, session_id: &str, schedule_id: &str) {
        let q = self
            .pending_by_session
            .entry(session_id.to_string())
            .or_default();
        if !q.iter().any(|s| s == schedule_id) {
            q.push(schedule_id.to_string());
        }
    }

    pub fn pop_pending_for_push(&mut self, session_id: &str) -> Option<ScheduleWeComBinding> {
        let q = self.pending_by_session.get_mut(session_id)?;
        let sid = if q.is_empty() {
            None
        } else {
            Some(q.remove(0))
        };
        if q.is_empty() {
            self.pending_by_session.remove(session_id);
        }
        sid.and_then(|id| self.bindings.get(&id).cloned())
    }

    pub fn record_push_outcome(&mut self, schedule_id: &str, ok: bool, err: Option<String>) {
        if let Some(b) = self.bindings.get_mut(schedule_id) {
            b.last_push_at = Some(Utc::now().to_rfc3339());
            b.last_push_ok = Some(ok);
            b.last_push_error = err;
            let _ = self.save();
        }
    }

    pub fn set_binding(&mut self, binding: ScheduleWeComBinding) -> Result<()> {
        self.bindings.insert(binding.schedule_id.clone(), binding);
        self.save()
    }

    pub fn remove_binding(&mut self, schedule_id: &str) -> Result<()> {
        if self.bindings.remove(schedule_id).is_some() {
            self.save()?;
        }
        Ok(())
    }

    pub fn merge_catalog(&self, items: Vec<Value>, filter_bot_id: Option<&str>) -> Vec<MergedScheduleEntry> {
        let mut out = Vec::new();
        for entry in items {
            let id = entry["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let binding = self.bindings.get(&id).cloned();
            if let Some(bid) = filter_bot_id {
                if binding.as_ref().map(|b| b.bot_id.as_str()) != Some(bid) {
                    continue;
                }
            }
            let last_delivery = if entry["lastDelivery"].is_object() {
                Some(ScheduleLastDelivery {
                    delivered_at: entry["lastDelivery"]["deliveredAt"].as_str().map(str::to_string),
                    target_session_id: entry["lastDelivery"]["targetSessionId"]
                        .as_str()
                        .map(str::to_string),
                })
            } else {
                None
            };
            out.push(MergedScheduleEntry {
                id,
                title: entry["title"].as_str().unwrap_or("").to_string(),
                prompt: entry["prompt"].as_str().unwrap_or("").to_string(),
                kind: entry["kind"].as_str().unwrap_or("").to_string(),
                status: entry["status"].as_str().unwrap_or("active").to_string(),
                scheduled_at: entry["scheduledAt"].as_str().map(str::to_string),
                rule_summary: summarize_rule(&entry),
                target_session_id: entry["target"]["sessionId"].as_str().map(str::to_string),
                last_delivery,
                binding,
            });
        }
        out
    }

    pub async fn create_remote(
        &mut self,
        dsh: &DshWebClient,
        input: ScheduleCreateInput,
    ) -> Result<MergedScheduleEntry> {
        let timing = build_timing_payload(&input.rule);
        let target = match input.target_session_id.as_deref().filter(|s| !s.is_empty()) {
            Some(sid) => json!({ "kind": "session", "sessionId": sid }),
            None => match input.cwd.as_deref().filter(|s| !s.is_empty()) {
                Some(cwd) => json!({ "kind": "new", "create": { "cwd": cwd } }),
                None => json!({ "kind": "new", "create": {} }),
            },
        };
        let created = dsh
            .schedule_create(json!({
                "title": input.title.trim().chars().take(120).collect::<String>(),
                "prompt": input.prompt.trim(),
                "timing": timing,
                "target": target,
            }))
            .await?;

        let id = created["id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("schedule/create 未返回 id: {created}"))?
            .to_string();

        let binding = if let (Some(ch_id), Some(chat_id)) = (
            input.channel_id.filter(|s| !s.is_empty()),
            input.chat_id.filter(|s| !s.is_empty()),
        ) {
            let b = ScheduleWeComBinding {
                schedule_id: id.clone(),
                bot_id: input.bot_id,
                channel_id: ch_id,
                chat_id,
                chat_type: input.chat_type.unwrap_or_else(|| "single".into()),
                push_mode: input.push_mode.unwrap_or(SchedulePushMode::Summary),
                target_session_id: created["target"]["sessionId"]
                    .as_str()
                    .map(str::to_string)
                    .or(input.target_session_id),
                last_push_at: None,
                last_push_ok: None,
                last_push_error: None,
                created_at: Utc::now().to_rfc3339(),
            };
            self.set_binding(b.clone())?;
            Some(b)
        } else {
            None
        };

        Ok(MergedScheduleEntry {
            id,
            title: created["title"].as_str().unwrap_or(&input.title).to_string(),
            prompt: created["prompt"].as_str().unwrap_or(&input.prompt).to_string(),
            kind: created["kind"].as_str().unwrap_or(&input.rule.kind).to_string(),
            status: created["status"].as_str().unwrap_or("active").to_string(),
            scheduled_at: created["scheduledAt"].as_str().map(str::to_string),
            rule_summary: summarize_rule(&created),
            target_session_id: created["target"]["sessionId"].as_str().map(str::to_string),
            last_delivery: None,
            binding,
        })
    }

    pub async fn edit_remote(
        &mut self,
        dsh: &DshWebClient,
        id: &str,
        title: Option<String>,
        prompt: Option<String>,
        paused: Option<bool>,
        rule: Option<ScheduleRuleInput>,
        push_mode: Option<SchedulePushMode>,
        channel_id: Option<String>,
        chat_id: Option<String>,
        chat_type: Option<String>,
    ) -> Result<()> {
        let mut patch = serde_json::Map::new();
        if let Some(t) = title {
            patch.insert("title".into(), json!(t.trim().chars().take(120).collect::<String>()));
        }
        if let Some(p) = prompt {
            patch.insert("prompt".into(), json!(p.trim()));
        }
        if let Some(paused) = paused {
            patch.insert("status".into(), json!(if paused { "paused" } else { "active" }));
        }
        if let Some(r) = rule {
            patch.insert("timing".into(), build_timing_payload(&r));
        }
        if !patch.is_empty() {
            let mut action = serde_json::Map::new();
            action.insert("kind".into(), json!("update"));
            action.insert("patch".into(), Value::Object(patch));
            dsh.schedule_edit(json!({ "id": id, "action": Value::Object(action) }))
                .await?;
        }

        if self.bindings.contains_key(id) || (channel_id.is_some() && chat_id.is_some()) {
            let existing = self.bindings.get(id).cloned();
            let next = ScheduleWeComBinding {
                schedule_id: id.to_string(),
                bot_id: existing.as_ref().map(|e| e.bot_id.clone()).unwrap_or_else(|| "main".into()),
                channel_id: channel_id
                    .or_else(|| existing.as_ref().map(|e| e.channel_id.clone()))
                    .unwrap_or_default(),
                chat_id: chat_id
                    .or_else(|| existing.as_ref().map(|e| e.chat_id.clone()))
                    .unwrap_or_default(),
                chat_type: chat_type
                    .or_else(|| existing.as_ref().map(|e| e.chat_type.clone()))
                    .unwrap_or_else(|| "single".into()),
                push_mode: push_mode
                    .or_else(|| existing.as_ref().map(|e| e.push_mode))
                    .unwrap_or(SchedulePushMode::Summary),
                target_session_id: existing.as_ref().and_then(|e| e.target_session_id.clone()),
                last_push_at: existing.as_ref().and_then(|e| e.last_push_at.clone()),
                last_push_ok: existing.as_ref().and_then(|e| e.last_push_ok),
                last_push_error: existing.as_ref().and_then(|e| e.last_push_error.clone()),
                created_at: existing
                    .map(|e| e.created_at)
                    .unwrap_or_else(|| Utc::now().to_rfc3339()),
            };
            self.set_binding(next)?;
        }
        Ok(())
    }

    pub async fn delete_remote(&mut self, dsh: &DshWebClient, id: &str) -> Result<()> {
        dsh.schedule_edit(json!({ "id": id, "action": { "kind": "delete" } }))
            .await?;
        self.remove_binding(id)?;
        Ok(())
    }

    fn save(&self) -> Result<()> {
        let mut list: Vec<&ScheduleWeComBinding> = self.bindings.values().collect();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        atomic_write_json(&self.bindings_file, &list)
    }
}

pub fn format_schedule_push_markdown(binding: &ScheduleWeComBinding, text: &str) -> String {
    let body = if text.trim().is_empty() {
        "（任务已执行完成，无文本输出）"
    } else {
        text.trim()
    };
    let clipped = if binding.push_mode == SchedulePushMode::Summary && body.chars().count() > 1500 {
        let s: String = body.chars().take(1500).collect();
        format!("{s}\n\n…（摘要截断，完整结果已保存在 DSH 会话中）")
    } else {
        body.to_string()
    };
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let mode_tag = if binding.push_mode == SchedulePushMode::Summary {
        " · 摘要模式"
    } else {
        ""
    };
    format!("### ⏰ 定时任务执行完成\n> 定时任务 · {stamp}{mode_tag}\n\n{clipped}")
}

fn build_timing_payload(rule: &ScheduleRuleInput) -> Value {
    let tz = rule
        .time_zone
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "UTC".to_string());
    match rule.kind.as_str() {
        "after" => json!({
            "kind": "after",
            "after_seconds": rule.after_seconds.unwrap_or(60).max(1),
        }),
        "at" => json!({
            "kind": "at",
            "at": rule.at.clone().unwrap_or_default(),
        }),
        "every" => json!({
            "kind": "every",
            "every_seconds": rule.every_seconds.unwrap_or(3600).max(60),
        }),
        "daily" => json!({
            "kind": "daily",
            "time": normalize_time(rule.time.as_deref().unwrap_or("09:00:00")),
            "time_zone": tz,
        }),
        "weekly" => json!({
            "kind": "weekly",
            "time": normalize_time(rule.time.as_deref().unwrap_or("09:00:00")),
            "time_zone": tz,
            "weekdays": rule.weekdays.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| vec![1,2,3,4,5]),
        }),
        _ => json!({
            "kind": "cron",
            "expression": rule.expression.as_deref().unwrap_or("0 9 * * *").trim(),
            "time_zone": tz,
        }),
    }
}

fn normalize_time(raw: &str) -> String {
    let t = raw.trim();
    if t.len() == 5 && t.chars().nth(2) == Some(':') {
        format!("{t}:00")
    } else {
        t.to_string()
    }
}

pub fn summarize_rule(entry: &Value) -> String {
    let kind = entry["kind"].as_str().unwrap_or("");
    match kind {
        "after" => format!("{} 秒后（单次）", entry["afterSeconds"].as_u64().unwrap_or(0)),
        "at" => format!("指定时间 {}", entry["scheduledAt"].as_str().unwrap_or("")),
        "every" => {
            let s = entry["everySeconds"].as_u64().unwrap_or(0);
            if s % 3600 == 0 && s > 0 {
                format!("每 {} 小时", s / 3600)
            } else if s % 60 == 0 && s > 0 {
                format!("每 {} 分钟", s / 60)
            } else {
                format!("每 {s} 秒")
            }
        }
        "daily" => format!(
            "每天 {} ({})",
            entry["time"].as_str().unwrap_or("").chars().take(8).collect::<String>(),
            entry["timeZone"].as_str().unwrap_or("")
        ),
        "weekly" => {
            let days_map = ["一", "二", "三", "四", "五", "六", "日"];
            let days = entry["weekdays"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64())
                        .map(|d| format!("周{}", days_map.get((d.saturating_sub(1)) as usize).unwrap_or(&"?")))
                        .collect::<Vec<_>>()
                        .join("、")
                })
                .unwrap_or_default();
            format!(
                "每{days} {} ({})",
                entry["time"].as_str().unwrap_or("").chars().take(8).collect::<String>(),
                entry["timeZone"].as_str().unwrap_or("")
            )
        }
        "cron" => format!(
            "cron `{}` ({})",
            entry["expression"].as_str().unwrap_or(""),
            entry["timeZone"].as_str().unwrap_or("")
        ),
        _ => kind.to_string(),
    }
}
