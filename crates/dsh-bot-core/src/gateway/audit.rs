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
