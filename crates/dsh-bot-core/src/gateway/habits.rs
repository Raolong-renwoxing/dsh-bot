//! User habit memory: what the bot should remember is how the user
//! operates — their colloquial phrasings and what they mean, the
//! projects/models/efforts they usually pick, their operation order
//! and confirmation style — so the small model understands them next
//! time. Extracted deterministically from real audit records (never
//! invented), stored in the bot's own memory under topic `habit`
//! with source + counts, viewable/deletable in the memory UI.
//! Habits only assist classification: rules stay first, an explicit
//! current instruction always wins, and a habit never executes
//! anything by itself.

use std::collections::HashMap;

use crate::gateway::audit::AuditEntry;

pub const HABIT_TOPIC: &str = "habit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Habit {
    pub kind: &'static str,
    pub text: String,
    pub count: usize,
}

fn normalize_phrase(text: &str) -> String {
    let mut s = text.trim().to_string();
    for p in ["你好，", "你好,", "你好", "麻烦你", "麻烦", "请帮我", "帮我", "请"] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest.trim_start_matches(['，', ',', ' ']).to_string();
            break;
        }
    }
    s.trim_end_matches(['。', '！', '!', '？', '?'])
        .chars()
        .take(40)
        .collect()
}

/// Map a colloquial phrase to the control intent it turned out to be.
fn phrase_intent(phrase: &str) -> Option<&'static str> {
    let t = phrase;
    if t.contains("强度") || t.to_lowercase().contains("effort") {
        Some("选/切思考强度")
    } else if t.contains("模型") {
        Some("选/切模型")
    } else if t.contains("新建") && (t.contains("会话") || t.contains("对话")) {
        Some("新建会话")
    } else if (t.contains("切换") || t.contains("切到") || t.contains("换到") || t.contains("去"))
        && (t.contains("项目") || t.contains("目录") || t.contains("工作区"))
    {
        Some("切换项目")
    } else if t.contains("会话") || t.contains("对话") {
        Some("选/接管会话")
    } else if t.contains("项目") || t.contains("目录") {
        Some("看/选项目")
    } else if t.contains("有哪些功能") || t.contains("能做什么") || t == "帮助" {
        Some("看功能清单")
    } else if t.contains("在跑") || t.contains("正在执行") {
        Some("看正在执行的任务")
    } else if t.contains("停") && t.contains("任务") {
        Some("停止任务")
    } else if t.contains("压缩") {
        Some("压缩上下文")
    } else {
        None
    }
}

fn bump(map: &mut HashMap<String, ( &'static str, usize)>, kind: &'static str, text: String) {
    let e = map.entry(text).or_insert((kind, 0));
    e.1 += 1;
}

/// Extract habits from real operation records. `entries` may be in
/// any order; only timeline categories count as user operations.
pub fn extract_habits(entries: &[AuditEntry], bot_id: &str) -> Vec<Habit> {
    let mut map: HashMap<String, (&'static str, usize)> = HashMap::new();
    let mut guide_steps: Vec<&'static str> = Vec::new();
    for e in entries {
        if let Some(b) = e.detail.as_ref().and_then(|d| d.get("botId")).and_then(|v| v.as_str()) {
            if b != bot_id {
                continue;
            }
        }
        match e.category.as_str() {
            "timeline-user" => {
                let phrase = normalize_phrase(&e.summary);
                if phrase.is_empty() || phrase.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if ["确认", "好", "可以", "批准", "是", "开始", "执行"].contains(&phrase.as_str()) {
                    bump(&mut map, "确认习惯", "确认时习惯说「确认/好/可以」后才执行".into());
                    continue;
                }
                if phrase == "取消" {
                    bump(&mut map, "确认习惯", "不想要时习惯说「取消」放弃".into());
                    continue;
                }
                if let Some(intent) = phrase_intent(&phrase) {
                    bump(&mut map, "说法→意图", format!("说「{phrase}」意思是：{intent}"));
                }
            }
            "timeline-control" => {
                let s = &e.summary;
                for tier in ["max", "high", "medium", "low"] {
                    if s.contains("强度") && s.to_lowercase().contains(tier) {
                        bump(&mut map, "常选强度", format!("常选思考强度：{tier}"));
                    }
                }
                if s.contains("已切换到") || s.contains("切换到项目") || s.contains("当前项目") {
                    if let Some(v) = s.split(['：', ':']).nth(1) {
                        let v = v.trim().trim_end_matches('。').chars().take(60).collect::<String>();
                        if !v.is_empty() {
                            bump(&mut map, "常选项目/会话", format!("常去：{v}"));
                        }
                    }
                }
                if s.contains("模型") && (s.contains("切换") || s.contains("已选") || s.contains("使用")) {
                    if let Some(v) = s.split(['：', ':']).nth(1) {
                        let v = v.trim().trim_end_matches('。').chars().take(60).collect::<String>();
                        if !v.is_empty() && !v.contains("强度") {
                            bump(&mut map, "常选模型", format!("常选模型：{v}"));
                        }
                    }
                }
                for (marker, step) in [
                    ("选项目", "先选项目"),
                    ("选会话", "再选会话"),
                    ("选模型", "再选模型"),
                    ("选强度", "再选强度"),
                ] {
                    if s.contains(marker) && !guide_steps.contains(&step) {
                        guide_steps.push(step);
                    }
                }
            }
            _ => {}
        }
    }
    if guide_steps.len() >= 2 {
        bump(
            &mut map,
            "操作顺序",
            format!("开会话习惯顺序：{}", guide_steps.join(" → ")),
        );
    }
    let mut habits: Vec<Habit> = map
        .into_iter()
        .map(|(text, (kind, count))| Habit { kind, text, count })
        .collect();
    habits.sort_by(|a, b| b.count.cmp(&a.count).then(a.text.cmp(&b.text)));
    habits.truncate(40);
    habits
}

pub fn render_habits(habits: &[Habit], source_entries: usize) -> String {
    let mut out = String::from(
        "# 用户操作习惯\n\n从真实操作记录自动提取，可在记忆里查看、编辑或删除（删除后下次操作会重新生成）。\
         习惯只辅助理解说法，当前明确指令优先，习惯本身不触发任何执行。\n\n",
    );
    out.push_str(&format!("来源：审计时间线 {source_entries} 条真实记录\n\n"));
    if habits.is_empty() {
        out.push_str("（还没有足够的操作记录形成习惯）\n");
        return out;
    }
    let mut last_kind = "";
    for h in habits {
        if h.kind != last_kind {
            out.push_str(&format!("## {}\n", h.kind));
            last_kind = h.kind;
        }
        out.push_str(&format!("- {}（{} 次）\n", h.text, h.count));
    }
    out
}

/// Short summary injected into small-model classification.
pub fn habit_summary(body: &str, max_chars: usize) -> String {
    body.lines()
        .filter(|l| l.starts_with("- "))
        .take(20)
        .collect::<Vec<_>>()
        .join("\n")
        .chars()
        .take(max_chars)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(cat: &str, summary: &str) -> AuditEntry {
        AuditEntry {
            ts: "2026-12-20T00:00:00Z".into(),
            level: "info".into(),
            category: cat.into(),
            actor: "u".into(),
            summary: summary.into(),
            detail: Some(json!({ "botId": "bot-1" })),
        }
    }

    #[test]
    fn extracts_phrase_intent_choices_and_confirmation() {
        let entries = vec![
            entry("timeline-user", "你好，切换一下模型"),
            entry("timeline-user", "模型强度"),
            entry("timeline-user", "模型强度"),
            entry("timeline-user", "确认"),
            entry("timeline-user", "3"),
            entry("timeline-control", "已切换到项目：camera"),
            entry("timeline-control", "强度已设为 max"),
            entry("timeline-control", "请选项目"),
            entry("timeline-control", "请选会话"),
        ];
        let habits = extract_habits(&entries, "bot-1");
        let text: Vec<&str> = habits.iter().map(|h| h.text.as_str()).collect();
        assert!(text.iter().any(|t| t.contains("切换一下模型") && t.contains("选/切模型")), "{text:?}");
        assert!(habits.iter().any(|h| h.text.contains("模型强度") && h.count == 2));
        assert!(text.iter().any(|t| t.contains("确认时习惯")));
        assert!(text.iter().any(|t| t.contains("常选思考强度：max")));
        assert!(text.iter().any(|t| t.contains("开会话习惯顺序")));
        assert!(!text.iter().any(|t| t.contains("「3」")));
        let rendered = render_habits(&habits, entries.len());
        assert!(rendered.contains("来源：审计时间线 9 条"));
        assert!(habit_summary(&rendered, 1200).contains("模型强度"));
    }

    #[test]
    fn other_bot_entries_ignored() {
        let mut e = entry("timeline-user", "模型强度");
        e.detail = Some(json!({ "botId": "other" }));
        assert!(extract_habits(&[e], "bot-1").is_empty());
    }
}
