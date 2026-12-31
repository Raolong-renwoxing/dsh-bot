//! Core contracts for the trimmed ZeroClaw desktop kernel:
//! LLM providers, tool calls, memory storage, and reasoning tag extraction.

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls: Vec::new(),
        }
    }

    pub fn assistant_with_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool_call_id: None,
            tool_calls,
        }
    }

    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool_call_id: Some(tool_call_id.into()),
            tool_calls: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
}

impl ChatRequest {
    pub fn new(messages: Vec<ChatMessage>) -> Self {
        Self {
            messages,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatResponse {
    pub content: String,
    pub thinking: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn chat(&self, request: &ChatRequest) -> Result<ChatResponse>;
}

#[async_trait]
pub trait EmbeddingProvider: Send + Sync {
    async fn embed(&self, text: &str) -> Result<Option<Vec<f32>>>;
}

pub struct NoopEmbedding;

#[async_trait]
impl EmbeddingProvider for NoopEmbedding {
    async fn embed(&self, _text: &str) -> Result<Option<Vec<f32>>> {
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    Core,
    Daily,
    Conversation,
}

impl MemoryCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Daily => "daily",
            Self::Conversation => "conversation",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "core" => Self::Core,
            "daily" => Self::Daily,
            _ => Self::Conversation,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: String,
    pub key: String,
    pub content: String,
    pub category: MemoryCategory,
    pub timestamp: String,
    pub session_id: Option<String>,
    pub score: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryStats {
    pub total_entries: usize,
    pub core_entries: usize,
    pub conversation_entries: usize,
}

#[async_trait]
pub trait Memory: Send + Sync {
    async fn store(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
    ) -> Result<String>;

    async fn recall(
        &self,
        query: &str,
        limit: usize,
        session_id: Option<&str>,
    ) -> Result<Vec<MemoryEntry>>;

    async fn forget(&self, key_or_id: &str) -> Result<usize>;

    async fn stats(&self) -> Result<MemoryStats>;
}

/// Split inline `<think>...</think>`, `<thinking>...</thinking>`, `<thought>...</thought>`,
/// or `<|thought|>...<|/thought|>` blocks out of model output and merge with structured reasoning.
pub fn split_thinking_and_content(
    raw_content: &str,
    structured_thinking: Option<&str>,
) -> (String, Option<String>) {
    let mut thinking_parts: Vec<String> = Vec::new();
    if let Some(st) = structured_thinking.map(str::trim).filter(|s| !s.is_empty()) {
        thinking_parts.push(st.to_string());
    }

    const TAG_PAIRS: &[(&str, &str)] = &[
        ("<think>", "</think>"),
        ("<thinking>", "</thinking>"),
        ("<reasoning>", "</reasoning>"),
        ("<analysis>", "</analysis>"),
        ("<thought>", "</thought>"),
        ("<|thought|>", "<|/thought|>"),
        ("<|think|>", "<|/think|>"),
    ];

    let mut remaining = raw_content.to_string();
    loop {
        let lower = remaining.to_ascii_lowercase();
        let mut earliest: Option<(usize, &str, &str)> = None;
        for &(open_tag, close_tag) in TAG_PAIRS {
            if let Some(idx) = lower.find(open_tag) {
                if earliest.is_none_or(|(best, _, _)| idx < best) {
                    earliest = Some((idx, open_tag, close_tag));
                }
            }
        }
        let Some((start_idx, open_tag, close_tag)) = earliest else {
            break;
        };

        let after_open = start_idx + open_tag.len();
        let rest_lower = &lower[after_open..];
        if let Some(rel_end) = rest_lower.find(close_tag) {
            let close_start = after_open + rel_end;
            let close_end = close_start + close_tag.len();
            let inner = remaining[after_open..close_start].trim();
            if !inner.is_empty() {
                thinking_parts.push(inner.to_string());
            }
            let mut next = String::with_capacity(remaining.len());
            next.push_str(&remaining[..start_idx]);
            next.push_str(&remaining[close_end..]);
            remaining = next;
        } else {
            let inner = remaining[after_open..].trim();
            if !inner.is_empty() {
                thinking_parts.push(inner.to_string());
            }
            remaining.truncate(start_idx);
            break;
        }
    }

    for &(_, close_tag) in TAG_PAIRS {
        let lower = remaining.to_ascii_lowercase();
        if let Some(idx) = lower.find(close_tag) {
            let mut next = String::with_capacity(remaining.len());
            next.push_str(&remaining[..idx]);
            next.push_str(&remaining[idx + close_tag.len()..]);
            remaining = next;
        }
    }

    let clean_content = remaining.trim().to_string();
    let thinking = if thinking_parts.is_empty() {
        None
    } else {
        Some(thinking_parts.join("\n\n"))
    };
    (clean_content, thinking)
}

pub fn strip_think_tags(raw: &str) -> String {
    split_thinking_and_content(raw, None).0
}

pub fn sanitize_session_key(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".into()
    } else {
        cleaned
    }
}

/// Characters that carry no topic. A pair containing one only adds noise.
const CJK_FUNCTION_CHARS: &str = "的了是在我你他她它们这那吗呢吧啊么什哪怎";

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

/// Split a query into the substrings to look for in stored text (ASCII lowercase).
/// SQLite's unicode61 tokenizer keeps an unbroken Chinese sentence as one token,
/// so Chinese runs become two-character terms instead.
pub fn search_terms(query: &str) -> Vec<String> {
    let lower = query.to_ascii_lowercase();
    let (mut topical, mut other) = (Vec::new(), Vec::new());
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        let chars: Vec<char> = word.chars().collect();
        for run in chars.chunk_by(|a, b| is_cjk(*a) == is_cjk(*b)) {
            if run.len() == 1 {
                other.push(run.iter().collect::<String>());
            } else if is_cjk(run[0]) {
                for pair in run.windows(2) {
                    let noise = pair.iter().any(|c| CJK_FUNCTION_CHARS.contains(*c));
                    let list = if noise { &mut other } else { &mut topical };
                    list.push(pair.iter().collect());
                }
            } else {
                topical.push(run.iter().collect());
            }
        }
    }
    let mut terms = if topical.is_empty() { other } else { topical };
    let mut seen = std::collections::HashSet::new();
    terms.retain(|term| seen.insert(term.clone()));
    terms.truncate(24);
    terms
}

/// Rough token estimate (~1.5 chars per token for CJK, ~4 chars for ASCII).
pub fn estimate_tokens(text: &str) -> usize {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    (ascii.div_ceil(4) + non_ascii.saturating_mul(2).div_ceil(3)).max(1)
}
