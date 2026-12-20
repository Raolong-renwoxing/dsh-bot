use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub ts: String,
    pub level: String,
    pub category: String,
    pub actor: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

pub struct AuditLog {
    file: PathBuf,
    write_lock: Mutex<()>,
}

impl AuditLog {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join("audit.jsonl"),
            write_lock: Mutex::new(()),
        }
    }

    pub async fn record(
        &self,
        level: &str,
        category: &str,
        actor: &str,
        summary: impl Into<String>,
        detail: Option<serde_json::Value>,
    ) {
        let _guard = self.write_lock.lock().await;
        if let Some(parent) = self.file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let entry = AuditEntry {
            ts: Utc::now().to_rfc3339(),
            level: level.to_string(),
            category: category.to_string(),
            actor: actor.to_string(),
            summary: summary.into(),
            detail,
        };
        if let Ok(line) = serde_json::to_string(&entry) {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.file) {
                let _ = writeln!(f, "{line}");
            }
        }
    }

    pub fn list_recent(&self, limit: usize, category: Option<&str>) -> Vec<AuditEntry> {
        let Ok(content) = fs::read_to_string(&self.file) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for line in content.lines().rev() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if let Ok(entry) = serde_json::from_str::<AuditEntry>(t) {
                if let Some(cat) = category.filter(|c| !c.is_empty() && *c != "all") {
                    if entry.category != cat {
                        continue;
                    }
                }
                entries.push(entry);
                if entries.len() >= limit {
                    break;
                }
            }
        }
        entries
    }
}

/// Extractive conversation compression: decisions, changed files, test
/// results, todos and hard constraints, capped so a new session can
/// inject the summary instead of replaying raw history.
pub fn build_timeline_summary(entries: &[AuditEntry], max_chars: usize) -> String {
    let pick = |markers: &[&str], limit: usize| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for e in entries {
            for line in e.summary.lines() {
                let line = line.trim().trim_start_matches(['-', '*', ' ']);
                if line.chars().count() < 4 || line.chars().count() > 200 {
                    continue;
                }
                if markers.iter().any(|m| line.contains(m)) && !out.iter().any(|x| x == line) {
                    out.push(line.to_string());
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    };
    let mut files: Vec<String> = Vec::new();
    for e in entries {
        for token in e.summary.split(|c: char| c.is_whitespace() || "，。；：、（）「」`".contains(c)) {
            let t = token.trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ',' | '。'));
            if (t.contains('/') && t.contains('.')) && t.len() < 120 && !files.iter().any(|x| x == t) {
                files.push(t.to_string());
                if files.len() >= 15 {
                    break;
                }
            }
        }
    }
    let sections: Vec<(&str, Vec<String>)> = vec![
        ("决策", pick(&["决定", "确认", "选择", "定下", "批准"], 8)),
        ("改动文件", files),
        ("测试结果", pick(&["测试", "通过", "失败", "全绿", "typecheck"], 8)),
        ("待办", pick(&["待办", "下一步", "未完成", "待确认", "等你", "还差"], 8)),
        ("关键约束", pick(&["不要", "不能", "必须", "只能", "绝不", "先确认"], 8)),
    ];
    let mut out = String::new();
    for (title, items) in sections {
        if items.is_empty() {
            continue;
        }
        out.push_str(&format!("### {title}\n"));
        for item in items {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if out.is_empty() {
        out.push_str("（旧对话无可提取的决策/文件/测试/待办条目）\n");
    }
    out.chars().take(max_chars).collect()
}

#[cfg(test)]
mod summary_tests {
    use super::*;

    #[test]
    fn summary_extracts_sections_and_caps() {
        let entries = vec![AuditEntry {
            ts: "2026-12-20T00:00:00Z".into(),
            level: "info".into(),
            category: "timeline-dsh".into(),
            actor: "dsh".into(),
            summary: "决定用桥层路由。\n改了 src/views/BotWorkspaceView.tsx。\n测试全绿。\n下一步等你复测。\n不要直接投递。".into(),
            detail: None,
        }];
        let s = build_timeline_summary(&entries, 3000);
        assert!(s.contains("决策"));
        assert!(s.contains("BotWorkspaceView.tsx"));
        assert!(s.contains("测试结果"));
        assert!(s.contains("待办"));
        assert!(s.contains("关键约束"));
        assert!(build_timeline_summary(&entries, 20).chars().count() <= 20);
    }
}
