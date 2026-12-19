use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use thiserror::Error;

use crate::bots::types::BotActor;
use crate::fs_util::{atomic_write_text, is_path_inside_root, safe_chat_dir_key, sanitize_slug};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemoryScope {
    Team,
    Bot,
    Chat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryAddress {
    pub scope: MemoryScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFrontmatter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntryMeta {
    pub id: String,
    pub scope: MemoryScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub updated_at: String,
    pub chars: usize,
    pub estimated_tokens: usize,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearchHit {
    pub entry: MemoryEntryMeta,
    pub snippet: String,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReadResult {
    pub meta: MemoryEntryMeta,
    pub body: String,
    pub raw: String,
}

#[derive(Debug, Error)]
#[error("{0}")]
pub struct MemoryAccessError(pub String);

struct CachedFile {
    mtime: SystemTime,
    raw: String,
    frontmatter: MemoryFrontmatter,
    body: String,
}

/// Orca-style human-readable layered Markdown memory store.
pub struct MemoryStore {
    pub memory_root: PathBuf,
    cache: HashMap<PathBuf, CachedFile>,
}

impl MemoryStore {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            memory_root: data_dir.join("memory"),
            cache: HashMap::new(),
        }
    }

    pub fn ensure_layout(&self) -> Result<()> {
        fs::create_dir_all(self.memory_root.join("bots"))?;
        fs::create_dir_all(self.memory_root.join("chats"))?;
        let team = self.memory_root.join("TEAM.md");
        if !team.exists() {
            let content = format_markdown(
                &MemoryFrontmatter {
                    summary: Some("团队共享偏好、通用约定与跨 Bot 知识".into()),
                    tags: vec!["team".into()],
                    updated_at: Some(Utc::now().to_rfc3339()),
                },
                "# 团队共享记忆\n\n这里保存所有 Bot 都会读取的长期事实、项目约定和协作偏好。\n",
            );
            atomic_write_text(&team, &content)?;
        }
        Ok(())
    }

    pub fn resolve_path(&self, addr: &MemoryAddress) -> Result<PathBuf> {
        let candidate = match addr.scope {
            MemoryScope::Team => self.memory_root.join("TEAM.md"),
            MemoryScope::Bot => {
                let bot_id = addr
                    .bot_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("botId is required for bot memory scope"))?;
                let safe_bot = sanitize_slug(bot_id, "bot");
                if let Some(topic) = addr.topic.as_deref().filter(|s| !s.is_empty()) {
                    let safe_topic = sanitize_slug(topic, "topic");
                    self.memory_root
                        .join("bots")
                        .join(safe_bot)
                        .join("topics")
                        .join(format!("{safe_topic}.md"))
                } else {
                    self.memory_root.join("bots").join(safe_bot).join("MEMORY.md")
                }
            }
            MemoryScope::Chat => {
                let chat_key = addr
                    .chat_key
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("chatKey is required for chat memory scope"))?;
                let safe_chat = safe_chat_dir_key(chat_key);
                self.memory_root.join("chats").join(safe_chat).join("MEMORY.md")
            }
        };
        if !is_path_inside_root(&candidate, &self.memory_root) {
            return Err(MemoryAccessError("非法记忆路径（越界访问已拒绝）".into()).into());
        }
        Ok(candidate)
    }

    pub fn assert_can_read(
        &self,
        actor: &BotActor,
        addr: &MemoryAddress,
        current_chat_key: Option<&str>,
    ) -> Result<()> {
        if matches!(actor, BotActor::Human) {
            return Ok(());
        }
        match addr.scope {
            MemoryScope::Team => Ok(()),
            MemoryScope::Bot => {
                if let BotActor::Bot { bot_id, is_main } = actor {
                    if *is_main || addr.bot_id.as_deref() == Some(bot_id.as_str()) {
                        return Ok(());
                    }
                }
                Err(MemoryAccessError(format!(
                    "无权读取其他 Bot ({}) 的私有记忆",
                    addr.bot_id.as_deref().unwrap_or("")
                ))
                .into())
            }
            MemoryScope::Chat => {
                if let Some(cur) = current_chat_key {
                    if addr.chat_key.as_deref() == Some(cur) {
                        return Ok(());
                    }
                }
                Err(MemoryAccessError("群聊/会话记忆已隔离，禁止跨聊天读取".into()).into())
            }
        }
    }

    pub fn assert_can_write(
        &self,
        actor: &BotActor,
        addr: &MemoryAddress,
        current_chat_key: Option<&str>,
    ) -> Result<()> {
        if matches!(actor, BotActor::Human) {
            return Ok(());
        }
        match addr.scope {
            MemoryScope::Team => {
                if matches!(actor, BotActor::Bot { is_main: true, .. }) {
                    return Ok(());
                }
                Err(MemoryAccessError("仅 Main Bot 或人类管理员可以修改 TEAM.md 团队记忆".into()).into())
            }
            MemoryScope::Bot => {
                if let BotActor::Bot { bot_id, is_main } = actor {
                    if *is_main || addr.bot_id.as_deref() == Some(bot_id.as_str()) {
                        return Ok(());
                    }
                }
                Err(MemoryAccessError(format!(
                    "无权修改其他 Bot ({}) 的私有记忆",
                    addr.bot_id.as_deref().unwrap_or("")
                ))
                .into())
            }
            MemoryScope::Chat => {
                if let Some(cur) = current_chat_key {
                    if addr.chat_key.as_deref() == Some(cur) {
                        return Ok(());
                    }
                }
                Err(MemoryAccessError("禁止跨聊天写入其他会话/群的记忆".into()).into())
            }
        }
    }

    pub fn read(
        &mut self,
        addr: &MemoryAddress,
        actor: &BotActor,
        current_chat_key: Option<&str>,
    ) -> Result<Option<MemoryReadResult>> {
        self.assert_can_read(actor, addr, current_chat_key)?;
        let path = self.resolve_path(addr)?;
        let Some((raw, fm, body)) = self.read_cached(&path) else {
            return Ok(None);
        };
        let meta = build_meta(addr, &path, &raw, &fm, &body);
        Ok(Some(MemoryReadResult { meta, body, raw }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save(
        &mut self,
        addr: &MemoryAddress,
        content: &str,
        actor: &BotActor,
        summary: Option<String>,
        tags: Option<Vec<String>>,
        raw_mode: bool,
        current_chat_key: Option<&str>,
    ) -> Result<MemoryEntryMeta> {
        self.assert_can_write(actor, addr, current_chat_key)?;
        let path = self.resolve_path(addr)?;
        let now = Utc::now().to_rfc3339();
        let final_raw = if raw_mode {
            content.to_string()
        } else {
            let (parsed_fm, parsed_body) = parse_frontmatter(content);
            let fm = MemoryFrontmatter {
                summary: summary.or(parsed_fm.summary),
                tags: tags.unwrap_or(parsed_fm.tags),
                updated_at: Some(now),
            };
            format_markdown(&fm, &parsed_body)
        };
        atomic_write_text(&path, &final_raw)?;
        self.cache.remove(&path);
        let (raw, fm, body) = self
            .read_cached(&path)
            .ok_or_else(|| anyhow::anyhow!("failed to reload saved memory"))?;
        Ok(build_meta(addr, &path, &raw, &fm, &body))
    }

    pub fn append(
        &mut self,
        addr: &MemoryAddress,
        note: &str,
        actor: &BotActor,
        tag: Option<&str>,
        current_chat_key: Option<&str>,
    ) -> Result<MemoryEntryMeta> {
        self.assert_can_write(actor, addr, current_chat_key)?;
        let trimmed = note.trim();
        if trimmed.is_empty() {
            anyhow::bail!("Memory entry cannot be empty");
        }
        let existing = self.read(addr, actor, current_chat_key)?;
        let date = Utc::now().format("%Y-%m-%d").to_string();
        let bullet = match tag.filter(|t| !t.trim().is_empty()) {
            Some(t) => format!("- [{date}] #{} {trimmed}", t.trim()),
            None => format!("- [{date}] {trimmed}"),
        };
        let prev_body = existing
            .as_ref()
            .map(|e| e.body.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_heading(addr));
        let next_body = format!("{prev_body}\n{bullet}\n");
        let summary = existing.as_ref().and_then(|e| e.meta.summary.clone());
        let tags = existing.as_ref().map(|e| e.meta.tags.clone());
        self.save(addr, &next_body, actor, summary, tags, false, current_chat_key)
    }

    pub fn remove(
        &mut self,
        addr: &MemoryAddress,
        actor: &BotActor,
        current_chat_key: Option<&str>,
    ) -> Result<bool> {
        self.assert_can_write(actor, addr, current_chat_key)?;
        if addr.scope == MemoryScope::Team {
            return Err(
                MemoryAccessError("TEAM.md 为团队根记忆文件，不支持删除（可清空内容）".into()).into(),
            );
        }
        let path = self.resolve_path(addr)?;
        if !path.exists() {
            return Ok(false);
        }
        fs::remove_file(&path)?;
        self.cache.remove(&path);
        Ok(true)
    }

    pub fn list_visible(
        &mut self,
        actor: &BotActor,
        current_chat_key: Option<&str>,
    ) -> Vec<MemoryEntryMeta> {
        let mut results = Vec::new();
        self.push_if_exists(
            &mut results,
            &MemoryAddress {
                scope: MemoryScope::Team,
                bot_id: None,
                chat_key: None,
                topic: None,
            },
        );

        let bots_root = self.memory_root.join("bots");
        if let Ok(entries) = fs::read_dir(&bots_root) {
            let mut dirs: Vec<_> = entries.flatten().filter(|e| e.path().is_dir()).collect();
            dirs.sort_by_key(|e| e.file_name());
            for dir in dirs {
                let bot_id = dir.file_name().to_string_lossy().to_string();
                if let BotActor::Bot {
                    bot_id: my_id,
                    is_main,
                } = actor
                {
                    if !is_main && my_id != &bot_id {
                        continue;
                    }
                }
                self.push_if_exists(
                    &mut results,
                    &MemoryAddress {
                        scope: MemoryScope::Bot,
                        bot_id: Some(bot_id.clone()),
                        chat_key: None,
                        topic: None,
                    },
                );
                let topics_dir = dir.path().join("topics");
                if let Ok(t_entries) = fs::read_dir(&topics_dir) {
                    let mut files: Vec<_> = t_entries
                        .flatten()
                        .filter(|e| e.path().is_file())
                        .collect();
                    files.sort_by_key(|e| e.file_name());
                    for f in files {
                        let name = f.file_name().to_string_lossy().to_string();
                        if let Some(topic) = name.strip_suffix(".md") {
                            self.push_if_exists(
                                &mut results,
                                &MemoryAddress {
                                    scope: MemoryScope::Bot,
                                    bot_id: Some(bot_id.clone()),
                                    chat_key: None,
                                    topic: Some(topic.to_string()),
                                },
                            );
                        }
                    }
                }
            }
        }

        match actor {
            BotActor::Human => {
                let chats_root = self.memory_root.join("chats");
                if let Ok(entries) = fs::read_dir(&chats_root) {
                    let mut dirs: Vec<_> = entries.flatten().filter(|e| e.path().is_dir()).collect();
                    dirs.sort_by_key(|e| e.file_name());
                    for dir in dirs {
                        let chat_dir = dir.file_name().to_string_lossy().to_string();
                        let path = dir.path().join("MEMORY.md");
                        if let Some((raw, fm, body)) = self.read_cached(&path) {
                            let addr = MemoryAddress {
                                scope: MemoryScope::Chat,
                                bot_id: None,
                                chat_key: Some(chat_dir),
                                topic: None,
                            };
                            results.push(build_meta(&addr, &path, &raw, &fm, &body));
                        }
                    }
                }
            }
            BotActor::Bot { .. } => {
                if let Some(cur) = current_chat_key {
                    self.push_if_exists(
                        &mut results,
                        &MemoryAddress {
                            scope: MemoryScope::Chat,
                            bot_id: None,
                            chat_key: Some(cur.to_string()),
                            topic: None,
                        },
                    );
                }
            }
        }

        results
    }

    pub fn search(
        &mut self,
        query: &str,
        actor: &BotActor,
        current_chat_key: Option<&str>,
        limit: usize,
    ) -> Vec<MemorySearchHit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        let visible = self.list_visible(actor, current_chat_key);
        let mut hits = Vec::new();

        for entry in visible {
            let path = PathBuf::from(&entry.file_path);
            let Some((_, _, body)) = self.read_cached(&path) else {
                continue;
            };
            let hay_title = entry.title.to_lowercase();
            let hay_summary = entry.summary.clone().unwrap_or_default().to_lowercase();
            let hay_tags = entry.tags.join(" ").to_lowercase();
            let hay_body = body.to_lowercase();

            let mut score = 0.0;
            for term in &terms {
                if hay_title.contains(term) { score += 5.0; }
                if hay_tags.contains(term) { score += 4.0; }
                if hay_summary.contains(term) { score += 3.0; }
                if hay_body.contains(term) { score += 1.5; }
            }
            if score > 0.0 {
                let snippet = extract_snippet(&body, terms[0]);
                hits.push(MemorySearchHit {
                    entry,
                    snippet,
                    score,
                });
            }
        }

        hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        hits.truncate(limit);
        hits
    }

    pub fn build_prompt_index(
        &mut self,
        bot_id: &str,
        chat_key: Option<&str>,
        max_chars: usize,
    ) -> String {
        let actor = BotActor::Bot {
            bot_id: bot_id.to_string(),
            is_main: false,
        };
        let entries = self.list_visible(&actor, chat_key);
        if entries.is_empty() {
            return String::new();
        }
        let mut lines = Vec::new();
        let mut total = 0usize;

        for e in entries {
            let line = match e.scope {
                MemoryScope::Team => format!(
                    "- `[TEAM]` {} ({})",
                    e.title,
                    e.summary.as_deref().unwrap_or("团队共享记忆")
                ),
                MemoryScope::Bot if e.topic.is_some() => format!(
                    "- `[TOPIC:{}/{}]` {} ({})",
                    e.bot_id.as_deref().unwrap_or(""),
                    e.topic.as_deref().unwrap_or(""),
                    e.title,
                    e.summary.as_deref().unwrap_or("专题记忆")
                ),
                MemoryScope::Bot => format!(
                    "- `[BOT:{}]` {} ({})",
                    e.bot_id.as_deref().unwrap_or(""),
                    e.title,
                    e.summary.as_deref().unwrap_or("Bot 长期记忆")
                ),
                MemoryScope::Chat => format!(
                    "- `[CHAT]` {} ({})",
                    e.title,
                    e.summary.as_deref().unwrap_or("当前聊天隔离记忆")
                ),
            };
            if total + line.len() + 1 > max_chars {
                lines.push("- …（更多记忆请调 `memory_list` / `memory_search`）".to_string());
                break;
            }
            total += line.len() + 1;
            lines.push(line);
        }

        // Inline short TEAM.md & Bot MEMORY.md body excerpt if budget allows
        let mut out = lines.join("\n");
        let team_addr = MemoryAddress {
            scope: MemoryScope::Team,
            bot_id: None,
            chat_key: None,
            topic: None,
        };
        if let Ok(Some(team)) = self.read(&team_addr, &actor, chat_key) {
            let excerpt: String = team.body.trim().chars().take(600).collect();
            if !excerpt.is_empty() && out.len() + excerpt.len() + 32 <= max_chars {
                out.push_str(&format!("\n\n### TEAM.md 摘要\n{excerpt}"));
            }
        }
        out
    }

    fn push_if_exists(&mut self, out: &mut Vec<MemoryEntryMeta>, addr: &MemoryAddress) {
        let Ok(path) = self.resolve_path(addr) else {
            return;
        };
        if let Some((raw, fm, body)) = self.read_cached(&path) {
            out.push(build_meta(addr, &path, &raw, &fm, &body));
        }
    }

    fn read_cached(&mut self, path: &Path) -> Option<(String, MemoryFrontmatter, String)> {
        let meta = fs::metadata(path).ok()?;
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some(hit) = self.cache.get(path) {
            if hit.mtime == mtime {
                return Some((hit.raw.clone(), hit.frontmatter.clone(), hit.body.clone()));
            }
        }
        let raw = fs::read_to_string(path).ok()?;
        let (frontmatter, body) = parse_frontmatter(&raw);
        self.cache.insert(
            path.to_path_buf(),
            CachedFile {
                mtime,
                raw: raw.clone(),
                frontmatter: frontmatter.clone(),
                body: body.clone(),
            },
        );
        Some((raw, frontmatter, body))
    }
}

fn build_meta(
    addr: &MemoryAddress,
    path: &Path,
    raw: &str,
    fm: &MemoryFrontmatter,
    body: &str,
) -> MemoryEntryMeta {
    let id = match addr.scope {
        MemoryScope::Team => "team".to_string(),
        MemoryScope::Bot => match &addr.topic {
            Some(t) => format!("bot:{}:topic:{t}", addr.bot_id.as_deref().unwrap_or("")),
            None => format!("bot:{}", addr.bot_id.as_deref().unwrap_or("")),
        },
        MemoryScope::Chat => format!("chat:{}", addr.chat_key.as_deref().unwrap_or("")),
    };
    let heading = body
        .lines()
        .find_map(|l| l.trim().strip_prefix("# "))
        .map(|s| s.trim().to_string());
    let title = heading.unwrap_or_else(|| match addr.scope {
        MemoryScope::Team => "团队共享记忆 (TEAM.md)".into(),
        MemoryScope::Bot => match &addr.topic {
            Some(t) => format!("专题：{t}"),
            None => format!("{} 的长期记忆", addr.bot_id.as_deref().unwrap_or("Bot")),
        },
        MemoryScope::Chat => format!("会话记忆 ({})", addr.chat_key.as_deref().unwrap_or("")),
    });
    let chars = raw.chars().count();
    let updated_at = fm
        .updated_at
        .clone()
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    MemoryEntryMeta {
        id,
        scope: addr.scope,
        bot_id: addr.bot_id.clone(),
        chat_key: addr.chat_key.clone(),
        topic: addr.topic.clone(),
        title,
        summary: fm.summary.clone(),
        tags: fm.tags.clone(),
        updated_at,
        chars,
        estimated_tokens: (chars + 2) / 3,
        file_path: path.to_string_lossy().to_string(),
    }
}

fn default_heading(addr: &MemoryAddress) -> String {
    match addr.scope {
        MemoryScope::Team => "# 团队共享记忆".to_string(),
        MemoryScope::Bot => match &addr.topic {
            Some(t) => format!("# {t}"),
            None => format!("# {} 长期记忆", addr.bot_id.as_deref().unwrap_or("Bot")),
        },
        MemoryScope::Chat => "# 会话隔离记忆".to_string(),
    }
}

pub fn parse_frontmatter(raw: &str) -> (MemoryFrontmatter, String) {
    let normalized = raw.replace("\r\n", "\n");
    if let Some(rest) = normalized.strip_prefix("---\n") {
        if let Some(end_idx) = rest.find("\n---") {
            let yaml_part = &rest[..end_idx];
            let body_part = rest[end_idx + 4..].trim_start_matches('\n').to_string();
            let mut fm = MemoryFrontmatter::default();
            for line in yaml_part.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("summary:") {
                    fm.summary = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
                } else if let Some(v) = t.strip_prefix("updatedAt:") {
                    fm.updated_at = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
                } else if let Some(v) = t.strip_prefix("tags:") {
                    let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
                    fm.tags = inner
                        .split(',')
                        .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
            }
            return (fm, body_part);
        }
    }
    (MemoryFrontmatter::default(), normalized)
}

pub fn format_markdown(fm: &MemoryFrontmatter, body: &str) -> String {
    let mut header = Vec::new();
    if let Some(s) = &fm.summary {
        if !s.is_empty() {
            header.push(format!("summary: \"{}\"", s.replace('"', "\\\"")));
        }
    }
    if !fm.tags.is_empty() {
        let joined = fm
            .tags
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "")))
            .collect::<Vec<_>>()
            .join(", ");
        header.push(format!("tags: [{joined}]"));
    }
    if let Some(u) = &fm.updated_at {
        header.push(format!("updatedAt: \"{u}\""));
    }
    if header.is_empty() {
        return format!("{}\n", body.trim_end());
    }
    format!("---\n{}\n---\n\n{}\n", header.join("\n"), body.trim_end())
}

fn extract_snippet(body: &str, first_term: &str) -> String {
    for line in body.lines() {
        if line.to_lowercase().contains(first_term) {
            return line.trim().chars().take(120).collect();
        }
    }
    body.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(120)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn enforces_layered_isolation_and_search() {
        let dir = tempdir().unwrap();
        let mut store = MemoryStore::new(dir.path());
        store.ensure_layout().unwrap();

        let main_bot = BotActor::Bot {
            bot_id: "main".into(),
            is_main: true,
        };
        let worker_a = BotActor::Bot {
            bot_id: "alpha".into(),
            is_main: false,
        };
        let worker_b = BotActor::Bot {
            bot_id: "beta".into(),
            is_main: false,
        };

        let team = MemoryAddress {
            scope: MemoryScope::Team,
            bot_id: None,
            chat_key: None,
            topic: None,
        };
        assert!(store.append(&team, "统一使用 pnpm", &worker_a, None, None).is_err());
        store.append(&team, "统一使用 pnpm", &main_bot, Some("rule"), None).unwrap();

        let alpha_mem = MemoryAddress {
            scope: MemoryScope::Bot,
            bot_id: Some("alpha".into()),
            chat_key: None,
            topic: Some("rust".into()),
        };
        store
            .save(&alpha_mem, "# Rust\nCargo workspace 优先", &worker_a, Some("Rust 习惯".into()), Some(vec!["rust".into()]), false, None)
            .unwrap();
        assert!(store.read(&alpha_mem, &worker_b, None).is_err());
        assert!(store.read(&alpha_mem, &main_bot, None).unwrap().is_some());

        let hits = store.search("pnpm", &worker_b, None, 10);
        assert!(!hits.is_empty());
        assert_eq!(hits[0].entry.scope, MemoryScope::Team);
    }
}
