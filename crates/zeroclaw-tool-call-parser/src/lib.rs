//! Trimmed ZeroClaw tool-call parser supporting native OpenAI/Anthropic tool calls
//! plus XML (`<tool_call>...</tool_call>`) and fenced fallback blocks for reasoning proxies.

use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use uuid::Uuid;
use zeroclaw_api::{strip_think_tags, ToolCall};

pub const TERMINAL_MARKERS: [&str; 2] = ["<|eom|>", "<eom>"];

static XML_TOOL_CALL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<tool_call>\s*(\{.*?\})\s*</tool_call>").expect("valid tool_call regex")
});

static FENCED_TOOL_CALL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)```(?:tool_call|tool-call)\s*\n(\{.*?\})\s*\n```")
        .expect("valid fenced tool_call regex")
});

/// Strip trailing provider terminal markers (`<eom>`, `<|eom|>`) from response text.
pub fn strip_trailing_terminal_markers(text: &str) -> String {
    let mut result = text.to_string();
    loop {
        let trimmed = result.trim_end();
        let mut stripped = false;
        for marker in TERMINAL_MARKERS {
            if let Some(prefix) = trimmed.strip_suffix(marker) {
                result = prefix.to_string();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    result
}

fn parse_tool_call_json(raw: &str) -> Option<ToolCall> {
    let val: Value = serde_json::from_str(raw.trim()).ok()?;
    let name = val["name"]
        .as_str()
        .or_else(|| val["function"]["name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let args_raw = val.get("arguments").or_else(|| val["function"].get("arguments"));
    let arguments = match args_raw {
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| Value::Object(Default::default())),
        Some(Value::Object(m)) => Value::Object(m.clone()),
        Some(other) => other.clone(),
        None => Value::Object(Default::default()),
    };
    let id = val["id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("call_{}", &Uuid::new_v4().simple().to_string()[..12]));
    Some(ToolCall {
        id,
        name,
        arguments,
    })
}

/// Merge native provider tool calls with any XML or fenced `<tool_call>` fallback blocks
/// embedded in `raw_text`, returning `(clean_visible_text, parsed_tool_calls)`.
pub fn extract_tool_calls(native_calls: Vec<ToolCall>, raw_text: &str) -> (String, Vec<ToolCall>) {
    let cleaned_base = strip_trailing_terminal_markers(&strip_think_tags(raw_text));
    if !native_calls.is_empty() {
        return (cleaned_base.trim().to_string(), native_calls);
    }

    let mut calls = Vec::new();
    for cap in XML_TOOL_CALL_RE.captures_iter(&cleaned_base) {
        if let Some(call) = cap.get(1).and_then(|m| parse_tool_call_json(m.as_str())) {
            calls.push(call);
        }
    }
    let without_xml = XML_TOOL_CALL_RE.replace_all(&cleaned_base, "");
    for cap in FENCED_TOOL_CALL_RE.captures_iter(&without_xml) {
        if let Some(call) = cap.get(1).and_then(|m| parse_tool_call_json(m.as_str())) {
            calls.push(call);
        }
    }
    let final_text = FENCED_TOOL_CALL_RE.replace_all(&without_xml, "");
    (final_text.trim().to_string(), calls)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strips_terminal_markers() {
        assert_eq!(strip_trailing_terminal_markers("Summary<eom><|eom|>  "), "Summary");
    }

    #[test]
    fn parses_xml_and_fenced_fallback_tool_calls() {
        let raw = r#"先查一下目录。<tool_call>{"name":"dsh_list_sessions","arguments":{"workspace":"wangzi"}}</tool_call>"#;
        let (text, calls) = extract_tool_calls(Vec::new(), raw);
        assert_eq!(text, "先查一下目录。");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "dsh_list_sessions");
        assert_eq!(calls[0].arguments, json!({"workspace": "wangzi"}));
    }
}
