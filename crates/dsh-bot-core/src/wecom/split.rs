use crate::wecom::types::WECOM_MAX_MESSAGE_CHARS;

/// Split long Markdown replies into WeCom-safe chunks while preserving fenced code blocks.
pub fn split_text(text: &str, max_chars: usize) -> Vec<String> {
    let normalized = text.trim();
    if normalized.is_empty() {
        return Vec::new();
    }
    let limit = max_chars.max(200);
    if normalized.chars().count() <= limit {
        return vec![normalized.to_string()];
    }

    let prefix_reserve = 14usize;
    let body_limit = limit.saturating_sub(prefix_reserve).max(120);

    let mut raw_chunks = Vec::new();
    let mut remaining = normalized.to_string();
    let mut open_fence_lang: Option<String> = None;

    while !remaining.is_empty() {
        let reopen = match &open_fence_lang {
            Some(lang) => format!("```{lang}\n"),
            None => String::new(),
        };
        let reopen_chars = reopen.chars().count();
        let close_reserve = 5usize;
        let max_slice = body_limit
            .saturating_sub(reopen_chars)
            .saturating_sub(close_reserve)
            .max(60);

        if reopen_chars + remaining.chars().count() <= body_limit {
            raw_chunks.push(format!("{reopen}{remaining}"));
            break;
        }

        let cut_byte = find_split_byte(&remaining, max_slice);
        let piece = remaining[..cut_byte].trim_end().to_string();
        remaining = remaining[cut_byte..].trim_start_matches('\n').to_string();

        let next_open = scan_fence_state(&piece, open_fence_lang.clone());
        let closed = if next_open.is_some() {
            format!("{piece}\n```")
        } else {
            piece
        };
        raw_chunks.push(format!("{reopen}{closed}"));
        open_fence_lang = next_open;
    }

    if raw_chunks.len() <= 1 {
        return raw_chunks;
    }
    let total = raw_chunks.len();
    raw_chunks
        .into_iter()
        .enumerate()
        .map(|(i, c)| format!("（{}/{}）\n{c}", i + 1, total))
        .collect()
}

pub fn split_default(text: &str) -> Vec<String> {
    split_text(text, WECOM_MAX_MESSAGE_CHARS)
}

fn find_split_byte(text: &str, max_chars: usize) -> usize {
    let end_byte = text
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(text.len());
    let candidate = &text[..end_byte];
    let min_prefer_chars = (max_chars * 4) / 10;
    let min_prefer_byte = text
        .char_indices()
        .nth(min_prefer_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);

    if let Some(pos) = candidate.rfind("\n\n") {
        if pos >= min_prefer_byte {
            return pos + 2;
        }
    }
    if let Some(pos) = candidate.rfind('\n') {
        if pos >= min_prefer_byte {
            return pos + 1;
        }
    }
    for (idx, ch) in candidate.char_indices().rev() {
        if idx < min_prefer_byte {
            break;
        }
        if matches!(ch, '。' | '！' | '？' | '；' | '.' | '!' | '?') {
            return idx + ch.len_utf8();
        }
    }
    if let Some(pos) = candidate.rfind(' ') {
        if pos >= min_prefer_byte {
            return pos + 1;
        }
    }
    end_byte
}

fn scan_fence_state(text: &str, initial_open: Option<String>) -> Option<String> {
    let mut open = initial_open;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("```") {
            let lang = rest.trim();
            if open.is_none() {
                open = Some(lang.to_string());
            } else if lang.is_empty() {
                open = None;
            }
        }
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_code_fences_across_split() {
        let body = format!(
            "```rust\n{}\n```",
            (0..80).map(|i| format!("let line_{i} = \"abcdef\";")).collect::<Vec<_>>().join("\n")
        );
        let chunks = split_text(&body, 300);
        assert!(chunks.len() > 1);
        assert!(chunks[0].contains("（1/"));
        assert!(chunks[0].ends_with("```"));
        assert!(chunks[1].contains("```rust\n"));
    }
}
