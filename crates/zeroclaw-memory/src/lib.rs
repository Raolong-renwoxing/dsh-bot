//! Trimmed ZeroClaw memory engine:
//! - Keyword search that also matches Chinese text (works out of the box with zero API cost)
//! - Optional semantic vector cosine similarity hybrid merge (reusing ZeroClaw vector fusion)
//! - Exponential time decay (Core memories are evergreen, conversation memories decay with 7d half-life)
//! - Content hash deduplication, secret redaction, and token-budgeted prompt injection.

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use regex::Regex;
use rusqlite::{params, Connection, ToSql};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use uuid::Uuid;
use zeroclaw_api::{
    estimate_tokens, search_terms, EmbeddingProvider, Memory, MemoryCategory, MemoryEntry,
    MemoryStats, NoopEmbedding,
};

pub const DEFAULT_HALF_LIFE_DAYS: f64 = 7.0;

static SECRET_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(sk-[a-z0-9_-]{12,}|bearer\s+[a-z0-9._-]{16,}|ghp_[a-z0-9]{20,})")
        .expect("valid secret redaction regex")
});

/// Redact obvious API keys or bearer tokens before persisting long-term memory.
pub fn redact_secrets(raw: &str) -> String {
    SECRET_RE.replace_all(raw, "[REDACTED]").into_owned()
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (&x, &y) in a.iter().zip(b.iter()) {
        let (x, y) = (f64::from(x), f64::from(y));
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if !denom.is_finite() || denom < f64::EPSILON {
        return 0.0;
    }
    (dot / denom).clamp(0.0, 1.0) as f32
}

pub fn vec_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for &f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

pub fn bytes_to_vec(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Apply ZeroClaw's exponential time decay. Core memories never decay.
pub fn apply_time_decay(entries: &mut [MemoryEntry], half_life_days: f64) {
    let half_life = if half_life_days <= 0.0 {
        DEFAULT_HALF_LIFE_DAYS
    } else {
        half_life_days
    };
    let now = Utc::now();
    for entry in entries.iter_mut() {
        if entry.category == MemoryCategory::Core {
            continue;
        }
        let Some(score) = entry.score else { continue };
        let Ok(dt) = DateTime::parse_from_rfc3339(&entry.timestamp) else {
            continue;
        };
        let age_days = now
            .signed_duration_since(dt.with_timezone(&Utc))
            .num_seconds()
            .max(0) as f64
            / 86_400.0;
        let factor = (-age_days / half_life * std::f64::consts::LN_2).exp();
        entry.score = Some(score * factor);
    }
}

fn content_hash(key: &str, content: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"::");
    hasher.update(content.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

#[derive(Clone)]
pub struct SqliteMemory {
    conn: Arc<Mutex<Connection>>,
    embedder: Arc<dyn EmbeddingProvider>,
    vector_weight: f32,
    keyword_weight: f32,
}

impl SqliteMemory {
    pub fn open(db_path: &Path) -> Result<Self> {
        Self::open_with_embedder(db_path, Arc::new(NoopEmbedding))
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn, Arc::new(NoopEmbedding))
    }

    pub fn open_with_embedder(
        db_path: &Path,
        embedder: Arc<dyn EmbeddingProvider>,
    ) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open memory db at {}", db_path.display()))?;
        Self::init_conn(conn, embedder)
    }

    fn init_conn(conn: Connection, embedder: Arc<dyn EmbeddingProvider>) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS memories (
                 id TEXT PRIMARY KEY,
                 key TEXT NOT NULL,
                 content TEXT NOT NULL,
                 category TEXT NOT NULL,
                 session_id TEXT,
                 content_hash TEXT NOT NULL UNIQUE,
                 embedding BLOB,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             -- Recall no longer reads this index. Keep it in sync for older builds
             -- that may reopen the same database after a rollback.
             CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
                 key,
                 content,
                 content='memories',
                 content_rowid='rowid',
                 tokenize='unicode61'
             );
             CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
                 INSERT INTO memories_fts(rowid, key, content) VALUES (new.rowid, new.key, new.content);
             END;
             CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
                 INSERT INTO memories_fts(memories_fts, rowid, key, content) VALUES ('delete', old.rowid, old.key, old.content);
             END;
             CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
                 INSERT INTO memories_fts(memories_fts, rowid, key, content) VALUES ('delete', old.rowid, old.key, old.content);
                 INSERT INTO memories_fts(rowid, key, content) VALUES (new.rowid, new.key, new.content);
             END;",
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            embedder,
            vector_weight: 0.7,
            keyword_weight: 0.3,
        })
    }

    /// Recall relevant memories and format them into a prompt block strictly within `max_tokens`.
    pub async fn recall_for_prompt(
        &self,
        query: &str,
        max_tokens: usize,
        session_id: Option<&str>,
    ) -> String {
        let Ok(entries) = self.recall(query, 8, session_id).await else {
            return String::new();
        };
        if entries.is_empty() {
            return String::new();
        }
        let mut lines = Vec::new();
        let mut used = 0usize;
        for e in entries {
            let line = format!("- [{}] {}: {}", e.category.as_str(), e.key, e.content);
            let cost = estimate_tokens(&line);
            if used + cost > max_tokens && !lines.is_empty() {
                break;
            }
            used += cost;
            lines.push(line);
        }
        lines.join("\n")
    }

    /// Remove stale non-Core memories older than `keep_days`.
    pub fn prune_expired(&self, keep_days: i64) -> Result<usize> {
        let cutoff = (Utc::now() - chrono::Duration::days(keep_days.max(1))).to_rfc3339();
        let conn = self.conn.lock();
        let removed = conn.execute(
            "DELETE FROM memories WHERE category != 'core' AND updated_at < ?1",
            params![cutoff],
        )?;
        Ok(removed)
    }
}

#[async_trait]
impl Memory for SqliteMemory {
    async fn store(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
    ) -> Result<String> {
        let clean_key = key.trim();
        let clean_content = redact_secrets(content.trim());
        if clean_content.is_empty() {
            return Ok(String::new());
        }
        let hash = match session_id {
            Some(scope) => content_hash(clean_key, &format!("{scope}\0{clean_content}")),
            None => content_hash(clean_key, &clean_content),
        };
        let embedding_bytes = self
            .embedder
            .embed(&format!("{clean_key}\n{clean_content}"))
            .await
            .ok()
            .flatten()
            .map(|v| vec_to_bytes(&v));
        let now = Utc::now().to_rfc3339();
        let id = format!("mem-{}", &Uuid::new_v4().simple().to_string()[..10]);
        let conn = self.conn.lock();
        let stored_id: String = conn.query_row(
            "INSERT INTO memories (id, key, content, category, session_id, content_hash, embedding, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(content_hash) DO UPDATE SET
                updated_at = excluded.updated_at,
                category = excluded.category,
                embedding = COALESCE(excluded.embedding, memories.embedding)
             RETURNING id",
            params![
                id,
                clean_key,
                clean_content,
                category.as_str(),
                session_id,
                hash,
                embedding_bytes,
                now,
                now,
            ],
            |row| row.get(0),
        )?;
        Ok(stored_id)
    }

    async fn recall(
        &self,
        query: &str,
        limit: usize,
        session_id: Option<&str>,
    ) -> Result<Vec<MemoryEntry>> {
        let limit = limit.clamp(1, 32);
        let q_vec = self.embedder.embed(query).await.ok().flatten();
        let terms = search_terms(query);

        let conn = self.conn.lock();
        let mut by_id: HashMap<String, (MemoryEntry, Option<f32>, Option<f32>)> = HashMap::new();

        // 1) Keyword search, scored by the share of query terms found in the entry.
        if !terms.is_empty() {
            let hits = (0..terms.len())
                .map(|i| format!("(instr(lower(key || char(10) || content), ?{}) > 0)", i + 3))
                .collect::<Vec<_>>()
                .join(" + ");
            let mut stmt = conn.prepare(&format!(
                "SELECT * FROM (
                     SELECT id, key, content, category, updated_at, session_id, {hits} AS hits
                     FROM memories
                     WHERE ?1 IS NULL OR session_id = ?1)
                 WHERE hits > 0
                 ORDER BY hits DESC, updated_at DESC
                 LIMIT ?2"
            ))?;
            let fetch = (limit * 3) as i64;
            let mut values: Vec<&dyn ToSql> = vec![&session_id, &fetch];
            values.extend(terms.iter().map(|term| term as &dyn ToSql));
            let rows = stmt.query_map(values.as_slice(), |row| {
                let hits: i64 = row.get(6)?;
                Ok((
                    MemoryEntry {
                        id: row.get(0)?,
                        key: row.get(1)?,
                        content: row.get(2)?,
                        category: MemoryCategory::parse(&row.get::<_, String>(3)?),
                        timestamp: row.get(4)?,
                        session_id: row.get(5)?,
                        score: None,
                    },
                    0.5 + 0.5 * hits as f32 / terms.len() as f32,
                ))
            })?;
            for (entry, score) in rows.flatten() {
                by_id.insert(entry.id.clone(), (entry, None, Some(score)));
            }
        }

        // 2) Optional semantic vector scan & hybrid fusion
        if let Some(ref qv) = q_vec {
            let mut stmt = conn.prepare(
                "SELECT id, key, content, category, updated_at, session_id, embedding
                 FROM memories
                 WHERE embedding IS NOT NULL
                   AND (?1 IS NULL OR session_id = ?1)
                 ORDER BY updated_at DESC
                 LIMIT 500",
            )?;
            let rows = stmt.query_map(params![session_id], |row| {
                let blob: Vec<u8> = row.get(6)?;
                Ok((
                    MemoryEntry {
                        id: row.get(0)?,
                        key: row.get(1)?,
                        content: row.get(2)?,
                        category: MemoryCategory::parse(&row.get::<_, String>(3)?),
                        timestamp: row.get(4)?,
                        session_id: row.get(5)?,
                        score: None,
                    },
                    blob,
                ))
            })?;
            for (entry, blob) in rows.flatten() {
                let sim = cosine_similarity(qv, &bytes_to_vec(&blob));
                if sim > 0.2 {
                    by_id
                        .entry(entry.id.clone())
                        .and_modify(|item| item.1 = Some(sim))
                        .or_insert((entry, Some(sim), None));
                }
            }
        }

        let mut results: Vec<MemoryEntry> = by_id
            .into_values()
            .map(|(mut entry, vec_s, kw_s)| {
                let mut weighted = 0.0_f32;
                let mut weight_sum = 0.0_f32;
                if let Some(v) = vec_s {
                    weighted += self.vector_weight * v;
                    weight_sum += self.vector_weight;
                }
                if let Some(k) = kw_s {
                    weighted += self.keyword_weight * k;
                    weight_sum += self.keyword_weight;
                }
                let final_score = if weight_sum > 0.0 {
                    weighted / weight_sum
                } else {
                    0.5
                };
                entry.score = Some(f64::from(final_score));
                entry
            })
            .collect();

        apply_time_decay(&mut results, DEFAULT_HALF_LIFE_DAYS);
        results.sort_by(|a, b| {
            b.score
                .unwrap_or(0.0)
                .partial_cmp(&a.score.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.timestamp.cmp(&a.timestamp))
        });
        results.truncate(limit);
        Ok(results)
    }

    async fn forget(&self, key_or_id: &str) -> Result<usize> {
        let conn = self.conn.lock();
        let count = conn.execute(
            "DELETE FROM memories WHERE id = ?1 OR key = ?1",
            params![key_or_id.trim()],
        )?;
        Ok(count)
    }

    async fn stats(&self) -> Result<MemoryStats> {
        let conn = self.conn.lock();
        let total: i64 = conn.query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))?;
        let core: i64 = conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE category = 'core'",
            [],
            |r| r.get(0),
        )?;
        let conv: i64 = conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE category = 'conversation'",
            [],
            |r| r.get(0),
        )?;
        Ok(MemoryStats {
            total_entries: total as usize,
            core_entries: core as usize,
            conversation_entries: conv as usize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_memories_do_not_share_content_hashes_or_recall_unowned_entries() {
        let dir=std::env::temp_dir().join(format!("zc-mem-{}",Uuid::new_v4()));
        let mem=SqliteMemory::open(&dir.join("brain.db")).unwrap();
        for scope in [None,Some("Chat/A"),Some("Chat/a")] {
            mem.store("pref","rods-etl",MemoryCategory::Core,scope).await.unwrap();
        }
        assert_eq!(mem.stats().await.unwrap().total_entries,3);
        for scope in ["Chat/A","Chat/a"] {
            let hits=mem.recall("rods",5,Some(scope)).await.unwrap();
            assert_eq!(hits.len(),1);
            assert_eq!(hits[0].session_id.as_deref(),Some(scope));
        }
        assert!(mem.recall("rods",5,Some("desktop")).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn chinese_questions_recall_entries_and_rank_the_closest_first() {
        let mem = SqliteMemory::open_in_memory().unwrap();
        for (key, content) in [
            ("default_dir", "默认首选工作目录是 rods-etl 仓库"),
            ("report_style", "汇报要简短，先说结论"),
            ("old_dir", "旧目录已经停用"),
        ] {
            mem.store(key, content, MemoryCategory::Core, Some("chat"))
                .await
                .unwrap();
        }
        let hits = mem.recall("我的默认工作目录是哪个", 5, Some("chat")).await.unwrap();
        assert_eq!(hits[0].key, "default_dir");
        assert_eq!(hits.last().unwrap().key, "old_dir");
        assert!(hits[0].score > hits.last().unwrap().score);
        let hits = mem.recall("汇报用什么风格", 5, Some("chat")).await.unwrap();
        assert_eq!(hits.iter().map(|m| m.key.as_str()).collect::<Vec<_>>(), ["report_style"]);
        assert!(mem.recall("明天下雨吗", 5, Some("chat")).await.unwrap().is_empty());
        assert!(mem.recall("默认工作目录", 5, Some("other")).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn chinese_substring_is_not_lost_when_fts_also_matches() {
        let db = SqliteMemory::open_in_memory().unwrap();
        for (scope, text) in [("a", "修复配置恢复边界"), ("a", "配置恢复"), ("b", "配置恢复")] {
            db.store("item", text, MemoryCategory::Core, Some(scope)).await.unwrap();
        }
        assert_eq!(db.recall("配置恢复", 8, Some("a")).await.unwrap().len(), 2);
        assert!(db.recall("_", 8, Some("a")).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn sqlite_memory_stores_dedups_redacts_and_recalls_fts_and_cjk() {
        let dir = std::env::temp_dir().join(format!("zc-mem-{}", Uuid::new_v4()));
        let mem = SqliteMemory::open(&dir.join("brain.db")).unwrap();

        let first_id = mem.store(
            "workspace_pref",
            "默认首选工作目录是 E:\\wangzi，绝不要把 sk-secret1234567890abcd 写入日志",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();
        // Duplicate store should not increase total count.
        let repeated_id = mem.store(
            "workspace_pref",
            "默认首选工作目录是 E:\\wangzi，绝不要把 sk-secret1234567890abcd 写入日志",
            MemoryCategory::Core,
            None,
        )
        .await
        .unwrap();

        assert_eq!(first_id, repeated_id);
        assert_eq!(mem.stats().await.unwrap().total_entries, 1);
        let hits = mem.recall("wangzi", 5, None).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, repeated_id);
        assert!(hits[0].content.contains("E:\\wangzi"));
        assert!(!hits[0].content.contains("sk-secret1234567890abcd"));
        assert!(hits[0].content.contains("[REDACTED]"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
