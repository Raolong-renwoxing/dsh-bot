//! Source labeling + quoted-message routing.
//!
//! Every WeCom reply says who sent it: the bot control layer, or a
//! specific DSH session (project directory + session + model/effort).
//! When the user quotes a message, the bridge resolves which
//! conversation it belonged to: by outbound message id when WeCom
//! gives one back, otherwise by matching the quoted text against
//! recently sent messages / the conversation timeline. Ambiguous or
//! unmatched quotes are reported as uncertain, never guessed.

use std::collections::VecDeque;

pub const CONTROL_LABEL: &str = "【主助理】";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageSource {
    Control,
    Dsh {
        workspace_path: Option<String>,
        session_id: String,
        session_title: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    },
}

impl MessageSource {
    pub fn label(&self) -> String {
        match self {
            MessageSource::Control => CONTROL_LABEL.to_string(),
            MessageSource::Dsh {
                workspace_path,
                session_id,
                session_title,
                model,
                effort,
            } => {
                let mut parts = vec!["DSH 会话".to_string()];
                if let Some(path) = workspace_path.as_deref().filter(|p| !p.trim().is_empty()) {
                    parts.push(path.to_string());
                }
                let title = session_title
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| t.trim().to_string())
                    .unwrap_or_else(|| {
                        let short: String = session_id.chars().take(8).collect();
                        format!("会话 {short}")
                    });
                parts.push(title);
                if let Some(m) = model.as_deref().filter(|m| !m.trim().is_empty()) {
                    parts.push(match effort.as_deref().filter(|e| !e.trim().is_empty()) {
                        Some(e) => format!("{m} · 强度 {e}"),
                        None => m.to_string(),
                    });
                } else if let Some(e) = effort.as_deref().filter(|e| !e.trim().is_empty()) {
                    parts.push(format!("强度 {e}"));
                }
                format!("\u{3010}{}\u{3011}", parts.join(" · "))
            }
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            MessageSource::Dsh { session_id, .. } => Some(session_id),
            MessageSource::Control => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SentMessage {
    pub chat_key: String,
    pub msg_id: Option<String>,
    pub text: String,
    pub source: MessageSource,
}

#[derive(Debug, Default, Clone)]
pub struct SentRegistry {
    entries: VecDeque<SentMessage>,
    cap: usize,
}

pub fn normalize_quote(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    if lines.first().is_some_and(|l| {
        let line = l.trim();
        line.starts_with("【DSH】")
            || line.starts_with("【DSH 会话")
            || line == CONTROL_LABEL
            || line == "【桌面端】"
    }) && lines.len() > 1
    {
        lines.remove(0);
    }
    lines
        .join("\n")
        .chars()
        .filter(|c| {
            !c.is_whitespace() && !matches!(c, '*' | '`' | '#' | '>' | '\u{3010}' | '\u{3011}')
        })
        .collect::<String>()
        .to_lowercase()
}

#[derive(Debug, Clone, PartialEq)]
pub enum QuoteResolution {
    Found(MessageSource),
    /// Several different sources match; do not guess.
    Ambiguous(Vec<MessageSource>),
    NotFound,
}

impl SentRegistry {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            cap: cap.max(10),
        }
    }

    pub fn record(&mut self, msg: SentMessage) {
        self.entries.push_back(msg);
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
    }

    pub fn include_history(&mut self, history: Vec<SentMessage>) {
        self.entries.extend(history);
    }
    pub fn resolve(
        &self,
        chat_key: &str,
        quote_msg_id: Option<&str>,
        quote_text: Option<&str>,
    ) -> QuoteResolution {
        if let Some(id) = quote_msg_id.filter(|s| !s.trim().is_empty()) {
            if let Some(hit) = self
                .entries
                .iter()
                .rev()
                .find(|e| e.chat_key == chat_key && e.msg_id.as_deref() == Some(id))
            {
                return QuoteResolution::Found(hit.source.clone());
            }
        }
        let Some(quote) = quote_text.filter(|s| !s.trim().is_empty()) else {
            return QuoteResolution::NotFound;
        };
        let needle = normalize_quote(quote.trim_end_matches(['…', '.']));
        if needle.is_empty() {
            return QuoteResolution::NotFound;
        }
        let allow_excerpt = needle.chars().count() >= 4;
        let mut exact = false;
        let mut sources: Vec<MessageSource> = Vec::new();
        for entry in self.entries.iter().rev().filter(|e| e.chat_key == chat_key) {
            let hay = normalize_quote(&entry.text);
            if hay == needle && !exact {
                sources.clear();
                exact = true;
            }
            if hay == needle
                || (!exact
                    && allow_excerpt
                    && (hay.contains(&needle)
                        || (hay.chars().count() >= 4 && needle.contains(&hay))))
            {
                if !sources
                    .iter()
                    .any(|s| s.session_id() == entry.source.session_id())
                {
                    sources.push(entry.source.clone());
                }
            }
        }
        match sources.len() {
            0 => QuoteResolution::NotFound,
            1 => QuoteResolution::Found(sources.remove(0)),
            _ => QuoteResolution::Ambiguous(sources),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dsh(session: &str) -> MessageSource {
        MessageSource::Dsh {
            workspace_path: Some("/home/u/camera".into()),
            session_id: session.into(),
            session_title: Some("修水平仪".into()),
            model: Some("p/m".into()),
            effort: Some("max".into()),
        }
    }

    #[test]
    fn labels_distinguish_control_and_dsh() {
        assert_eq!(MessageSource::Control.label(), CONTROL_LABEL);
        let label = dsh("abcdef123456").label();
        assert!(label.contains("DSH 会话"));
        assert!(label.contains("/home/u/camera"));
        assert!(label.contains("修水平仪"));
        assert!(label.contains("强度 max"));
    }

    #[test]
    fn resolve_by_id_then_text() {
        let mut reg = SentRegistry::new(10);
        reg.record(SentMessage {
            chat_key: "c1".into(),
            msg_id: Some("m1".into()),
            text: "\n先定一下：在哪个项目干活？".into(),
            source: MessageSource::Control,
        });
        reg.record(SentMessage {
            chat_key: "c1".into(),
            msg_id: None,
            text: "水平仪已经修好了，测试通过。".into(),
            source: dsh("s1"),
        });
        assert_eq!(
            reg.resolve("c1", Some("m1"), None),
            QuoteResolution::Found(MessageSource::Control)
        );
        // Quoted text includes our label line; still matches.
        assert_eq!(
            reg.resolve("c1", None, Some(" 先定一下：在哪个项目干活？")),
            QuoteResolution::Found(MessageSource::Control)
        );
        assert_eq!(
            reg.resolve("c1", None, Some("水平仪已经修好了")),
            QuoteResolution::Found(dsh("s1"))
        );
        assert_eq!(
            reg.resolve("c1", None, Some("不存在的内容啊")),
            QuoteResolution::NotFound
        );
        assert_eq!(
            reg.resolve("other", None, Some("水平仪已经修好了")),
            QuoteResolution::NotFound
        );
    }

    #[test]
    fn exact_task_beats_handoff_which_repeats_the_same_words() {
        let mut reg = SentRegistry::new(10);
        reg.record(SentMessage {
            chat_key: "a".into(),
            msg_id: None,
            text: "检查首页".into(),
            source: dsh("sid"),
        });
        reg.record(SentMessage {
            chat_key: "a".into(),
            msg_id: None,
            text: "【主助理】\n@DSH 请执行「检查首页」".into(),
            source: MessageSource::Control,
        });
        assert_eq!(
            reg.resolve("a", None, Some("检查首页")),
            QuoteResolution::Found(dsh("sid"))
        );
    }

    #[test]
    fn ambiguous_quote_is_not_guessed() {
        let mut reg = SentRegistry::new(10);
        for session in ["s1", "s2"] {
            reg.record(SentMessage {
                chat_key: "c1".into(),
                msg_id: None,
                text: "任务完成。".into(),
                source: dsh(session),
            });
        }
        match reg.resolve("c1", None, Some("任务完成")) {
            QuoteResolution::Ambiguous(sources) => assert_eq!(sources.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
    }
}
