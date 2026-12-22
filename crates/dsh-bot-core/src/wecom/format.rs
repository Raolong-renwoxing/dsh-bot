use regex::Regex;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::LazyLock;

use crate::wecom::types::SimpleTemplateCardSpec;

pub const PLACEHOLDER_THINKING: &str = "⏳ 正在处理…";
pub const EMPTY_REPLY_TEXT: &str = "（这一轮没有产生文本输出）";

pub struct CardLimits;
impl CardLimits {
    pub const TITLE: usize = 26;
    pub const SUBTITLE: usize = 30;
    pub const BODY: usize = 112;
    pub const SOURCE_DESC: usize = 13;
    pub const FIELD_KEY: usize = 5;
    pub const FIELD_VALUE: usize = 26;
    pub const BUTTON_TEXT: usize = 10;
    pub const BUTTONS: usize = 6;
    pub const PAGE: usize = 10;
    pub const FIELDS: usize = 6;
    pub const LINKS: usize = 3;
}
pub const CARD_LIMITS: CardLimits = CardLimits;

static RE_RESTORE_CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("\u{0000}[FI](\\d+)\u{0000}").unwrap());
static RE_HTML_TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<(/?)([a-zA-Z][a-zA-Z0-9-]*)((?:[^<>\n]|"[^"\n]*"|'[^'\n]*'){0,200})>"#).unwrap()
});
static RE_FONT_COLOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)color\s*=\s*["']?(info|comment|warning)["']?"#).unwrap());
static RE_TABLE_SEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\|[\s:|-]+\|$").unwrap());
static RE_HEADING_SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^(#{1,6})([^\s#])").unwrap());
static RE_HEADING_CLAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^#{4,6}\s+(.*)$").unwrap());
static RE_LIST_NORM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^([ \t]*)([*+]|(\d+)[.)])\s+(.*)$").unwrap());
static RE_MULTI_NL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());
static RE_TRAILING_WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)[ \t]+$").unwrap());

static KNOWN_HTML_TAGS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "a", "b", "big", "blockquote", "br", "code", "dd", "del", "div", "dl", "dt", "em", "font",
        "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img", "ins", "li", "mark", "ol", "p",
        "pre", "s", "small", "span", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th",
        "thead", "tr", "u", "ul",
    ]
    .into_iter()
    .collect()
});

static BLOCK_HTML_TAGS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    ["p", "div", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote"]
        .into_iter()
        .collect()
});

/// Truncate by Unicode scalar value so emojis are never split.
pub fn clip_text(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let prefix: String = chars[..max - 1].iter().collect();
    format!("{prefix}…")
}

/// Idempotent Markdown sanitizer for WeCom smart-bot subset (tables -> lists, headings clamped, safe HTML only).
pub fn polish_markdown(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let (guarded, blocks) = guard_code(&normalized);

    let mut body = strip_unsupported_html(&guarded);
    body = convert_tables(&body);
    body = RE_HEADING_SPACE.replace_all(&body, "$1 $2").into_owned();
    body = RE_HEADING_CLAMP.replace_all(&body, "### $1").into_owned();
    body = normalize_lists(&body);
    body = RE_MULTI_NL.replace_all(&body, "\n\n").into_owned();
    body = RE_TRAILING_WS.replace_all(&body, "").into_owned();

    restore_code(&body, &blocks).trim().to_string()
}

fn guard_code(text: &str) -> (String, Vec<String>) {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        let leading = lines[i].len() - trimmed.len();
        if leading <= 3 && trimmed.starts_with("```") {
            let start = i;
            i += 1;
            while i < lines.len() {
                let lt = lines[i].trim_start();
                let lead = lines[i].len() - lt.len();
                if lead <= 3 && lt.starts_with("```") && lt[3..].trim().is_empty() {
                    i += 1;
                    break;
                }
                i += 1;
            }
            let idx = blocks.len();
            blocks.push(lines[start..i].join("\n"));
            out.push(format!("\u{0000}F{idx}\u{0000}"));
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }

    let joined = out.join("\n");
    let replaced = guard_inline_code(&joined, &mut blocks);
    (replaced, blocks)
}

fn guard_inline_code(text: &str, blocks: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            let mut tick_len = 0;
            while i < bytes.len() && bytes[i] == b'`' {
                tick_len += 1;
                i += 1;
            }
            // Find matching closing run of exact same length on the same line
            let mut j = i;
            let mut found_end = None;
            while j < bytes.len() && bytes[j] != b'\n' {
                if bytes[j] == b'`' {
                    let run_start = j;
                    let mut run_len = 0;
                    while j < bytes.len() && bytes[j] == b'`' {
                        run_len += 1;
                        j += 1;
                    }
                    if run_len == tick_len {
                        found_end = Some(run_start + run_len);
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            if let Some(end) = found_end {
                let idx = blocks.len();
                blocks.push(text[start..end].to_string());
                out.push_str(&format!("\u{0000}I{idx}\u{0000}"));
                i = end;
            } else {
                out.push_str(&text[start..i]);
            }
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn restore_code(text: &str, blocks: &[String]) -> String {
    RE_RESTORE_CODE
        .replace_all(text, |caps: &regex::Captures<'_>| {
            let idx: usize = caps[1].parse().unwrap_or(usize::MAX);
            blocks.get(idx).cloned().unwrap_or_default()
        })
        .into_owned()
}

fn strip_unsupported_html(text: &str) -> String {
    let mut font_depth = 0usize;
    RE_HTML_TAG
        .replace_all(text, |caps: &regex::Captures<'_>| {
            let closing = !caps[1].is_empty();
            let tag = caps[2].to_lowercase();
            let attrs = &caps[3];
            if !KNOWN_HTML_TAGS.contains(tag.as_str()) {
                return caps[0].to_string();
            }
            if tag == "br" {
                return "\n".to_string();
            }
            if tag == "hr" {
                return "\n---\n".to_string();
            }
            if tag == "font" {
                if closing {
                    if font_depth > 0 {
                        font_depth -= 1;
                        return "</font>".to_string();
                    }
                    return String::new();
                }
                if let Some(cm) = RE_FONT_COLOR.captures(attrs) {
                    font_depth += 1;
                    return format!("<font color=\"{}\">", cm[1].to_lowercase());
                }
                return String::new();
            }
            if BLOCK_HTML_TAGS.contains(tag.as_str()) {
                return "\n".to_string();
            }
            String::new()
        })
        .into_owned()
}

fn convert_tables(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if is_table_row(lines[i]) && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let header = parse_table_row(lines[i]);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && is_table_row(lines[i]) {
                rows.push(parse_table_row(lines[i]));
                i += 1;
            }
            let list = table_to_list(&header, &rows);
            if !list.is_empty() {
                out.push(list);
            }
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }
    out.join("\n")
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 2 && t.starts_with('|') && t.ends_with('|') && t.split('|').count() >= 3
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.ends_with('|') && RE_TABLE_SEP.is_match(t) && t.contains('-')
}

fn parse_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed
        .strip_prefix('|')
        .unwrap_or(trimmed)
        .strip_suffix('|')
        .unwrap_or(trimmed);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek() == Some(&'|') {
            cur.push('|');
            chars.next();
            continue;
        }
        if ch == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
            continue;
        }
        cur.push(ch);
    }
    cells.push(cur.trim().to_string());
    cells
}

fn table_to_list(header: &[String], rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0).max(header.len());
    let heads: Vec<String> = (0..cols)
        .map(|i| {
            header
                .get(i)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("第 {} 列", i + 1))
        })
        .collect();
    let mut lines = Vec::new();
    for row in rows {
        let cells: Vec<String> = (0..cols)
            .map(|i| row.get(i).map(|s| s.trim().to_string()).unwrap_or_default())
            .collect();
        if cells.iter().all(|c| c.is_empty()) {
            continue;
        }
        if cols <= 3 {
            let joined = cells
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    format!("**{}**：{}", heads[i], if c.is_empty() { "—" } else { c })
                })
                .collect::<Vec<_>>()
                .join(" ｜ ");
            lines.push(format!("- {joined}"));
        } else {
            let title = if cells[0].is_empty() { "—" } else { &cells[0] };
            lines.push(format!("- **{title}**"));
            for i in 1..cols {
                let v = if cells[i].is_empty() { "—" } else { &cells[i] };
                lines.push(format!("  - {}：{v}", heads[i]));
            }
        }
    }
    lines.join("\n")
}

fn normalize_lists(text: &str) -> String {
    RE_LIST_NORM
        .replace_all(text, |caps: &regex::Captures<'_>| {
            let spaces = caps[1].replace('\t', "  ");
            let capped = " ".repeat(spaces.len().min(6));
            let bullet = if let Some(num) = caps.get(3) {
                format!("{}.", num.as_str())
            } else {
                "-".to_string()
            };
            format!("{capped}{bullet} {}", &caps[4])
        })
        .into_owned()
}

pub fn tool_label(name: &str) -> &str {
    match name {
        "read" => "读取文件",
        "write" => "写入文件",
        "edit" => "修改文件",
        "apply_patch" => "打补丁改文件",
        "grep" => "检索代码",
        "glob" => "查找文件",
        "pwsh" => "执行 PowerShell 命令",
        "bash" => "执行 Shell 命令",
        "read_image" => "查看图片",
        "web_search" => "联网搜索",
        "web_fetch" => "抓取网页",
        "present" => "整理交付文件",
        "todo_write" => "更新任务清单",
        "skill" => "加载技能",
        "subagent" | "subagent_fork" => "派发子任务",
        "workflow" => "编排多智能体工作流",
        "ask_user_question" => "征询你的选择",
        "dsh_status" => "查询 DSH 状态",
        "dsh_list_workspaces" => "列出工作区",
        "dsh_switch_workspace" => "切换工作区",
        "dsh_list_models" => "列出可用模型",
        "dsh_switch_model" => "切换模型",
        "dsh_list_sessions" => "列出历史会话",
        "dsh_search_sessions" => "搜索历史会话",
        "dsh_switch_session" => "切换会话",
        "dsh_new_session" => "开启新会话",
        "dsh_compact_session" => "压缩上下文",
        "dsh_stop_session" => "中止会话",
        "dsh_set_permission_preset" => "调整权限预设",
        "dsh_send_file" => "发送文件到企微",
        "memory_append" => "写入记忆",
        "memory_save" => "整理记忆",
        "memory_search" => "检索记忆",
        "memory_read" => "读取记忆",
        "memory_list" => "列出记忆",
        "memory_delete" => "删除记忆",
        "bot_schedule_create" => "创建定时任务",
        "bot_schedule_list" => "列出定时任务",
        "bot_schedule_edit" => "调整定时任务",
        "bot_schedule_run" => "立即执行定时任务",
        "bot_schedule_delete" => "删除定时任务",
        "message_bot" => "委派其他 Bot",
        "create_bot" => "创建成员 Bot",
        "update_bot" => "更新成员 Bot",
        "list_bots" => "列出团队成员",
        other if !other.is_empty() => other,
        _ => "工具",
    }
}

pub fn format_tool_hint(name: &str) -> String {
    let label = tool_label(name);
    if label == name && !name.is_empty() {
        format!("⏳ 正在调用 `{name}`…")
    } else if name.is_empty() {
        "⏳ 正在调用 `工具`…".to_string()
    } else {
        format!("⏳ 正在{label}…")
    }
}

pub fn is_dangerous_tool(name: &str) -> bool {
    matches!(
        name,
        "pwsh"
            | "bash"
            | "write"
            | "edit"
            | "apply_patch"
            | "cua_run_code"
            | "dsh_set_permission_preset"
            | "dsh_stop_session"
            | "job_kill"
    )
}

pub fn format_error_block(title: &str, reason: &str, hint: Option<&str>) -> String {
    let r = one_line(reason);
    let r = if r.is_empty() { "未知错误" } else { r.as_str() };
    let h = hint.map(str::to_string).unwrap_or_else(|| hint_for_error(r));
    let mut lines = vec![format!("❌ **{}**", one_line(title)), format!("原因：{r}")];
    if !h.is_empty() {
        lines.push(format!("👉 {h}"));
    }
    lines.join("\n")
}

pub fn hint_for_error(reason: &str) -> String {
    let lower = reason.to_lowercase();
    if lower.contains("超时") || lower.contains("timeout") || lower.contains("timed out") {
        "可以重发一次，或让我换个更快的做法。".into()
    } else if lower.contains("permission")
        || lower.contains("eacces")
        || lower.contains("权限")
        || lower.contains("sandbox")
    {
        "当前权限预设可能不够，需要我提权或换个目录再试吗？".into()
    } else if lower.contains("enoent") || lower.contains("not found") || lower.contains("未找到") {
        "路径或名称可能不对，把准确的位置发我，我再试一次。".into()
    } else if lower.contains("econn") || lower.contains("network") || lower.contains("socket") {
        "网络看起来不通，稍后重试或检查 DSH 连接。".into()
    } else if lower.contains("rate limit") || lower.contains("频率") {
        "触发了频率限制，等一分钟再继续。".into()
    } else if lower.contains("abort") || lower.contains("cancel") || lower.contains("中止") {
        "任务已被中止，需要的话我重新开始。".into()
    } else {
        "把上面的原因发我，或者直接说「重试」，我再走一遍。".into()
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Debug, Default)]
pub struct TurnEndReasonLike {
    pub kind: Option<String>,
    pub error_message: Option<String>,
}

pub fn format_turn_footer(reason: Option<&TurnEndReasonLike>) -> String {
    let Some(r) = reason else {
        return String::new();
    };
    match r.kind.as_deref().unwrap_or("") {
        "aborted" => "⏸ 本轮已中止，以上为中断前的内容。".into(),
        "interrupted" => "⚠️ 本轮异常中断（进程重启），以上为已落盘的内容。".into(),
        "blocked" => "🚫 本轮被策略阻止，未执行任何操作。".into(),
        "max-tokens" => "✂️ 输出达到长度上限，回「继续」我就接着写。".into(),
        "error" => format!(
            "❌ 本轮执行失败：{}",
            one_line(r.error_message.as_deref().unwrap_or("未知错误"))
        ),
        _ => String::new(),
    }
}

pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        let total = (ms + 500) / 1000;
        format!("{}m{:02}s", total / 60, total % 60)
    }
}

pub fn format_count(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else if n < 1_000_000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    }
}

pub fn format_usage_footer(input_tokens: u64, output_tokens: u64) -> String {
    if input_tokens == 0 && output_tokens == 0 {
        return String::new();
    }
    format!(
        "📊 tokens：输入 {} · 输出 {}",
        format_count(input_tokens),
        format_count(output_tokens)
    )
}

pub fn to_wecom_template_card(card: &SimpleTemplateCardSpec) -> Value {
    let mut fields: Vec<Value> = card
        .fields
        .iter()
        .take(CardLimits::FIELDS)
        .filter(|f| !f.key.is_empty())
        .map(|f| {
            json!({
                "keyname": clip_text(&f.key, CardLimits::FIELD_KEY),
                "value": clip_text(&f.value, CardLimits::FIELD_VALUE),
            })
        })
        .collect();

    if let Some(footer) = &card.footer {
        if fields.len() < CardLimits::FIELDS {
            fields.push(json!({
                "keyname": "提示",
                "value": clip_text(footer, CardLimits::FIELD_VALUE),
            }));
        }
    }

    let links: Vec<Value> = card
        .links
        .iter()
        .take(CardLimits::LINKS)
        .filter(|l| !l.title.is_empty() && !l.url.is_empty())
        .map(|l| {
            json!({
                "type": 1,
                "title": clip_text(&l.title, CardLimits::SOURCE_DESC),
                "url": l.url,
            })
        })
        .collect();

    let buttons: Vec<Value> = card
        .actions
        .iter()
        .take(CardLimits::BUTTONS)
        .map(|a| {
            let style = match a.style.as_str() {
                "primary" => 1,
                "danger" => 4,
                _ => 3,
            };
            json!({
                "text": clip_text(&a.text, CardLimits::BUTTON_TEXT),
                "style": style,
                "key": a.key,
            })
        })
        .collect();

    let mut obj = serde_json::Map::new();
    // Completed cards are notices. WeCom expects real buttons on interaction cards.
    if buttons.is_empty() {
        obj.insert("card_type".into(), json!("text_notice"));
        // WeCom requires a URL or mini-program action on a text notice.
        // Never put a local workspace, session or account identifier in the URL.
        obj.insert("card_action".into(), json!({"type": 1, "url": "https://work.weixin.qq.com/"}));
    } else {
        obj.insert("card_type".into(), json!("button_interaction"));
        obj.insert("button_list".into(), Value::Array(buttons));
        if !card.selection.is_empty() {
            let options: Vec<_> = card.selection.iter().map(|option| json!({
                "id": option.key, "text": clip_text(&option.text, 16)
            })).collect();
            obj.insert("button_selection".into(), json!({
                "title": "选择一项", "question_key": card.task_id, "option_list": options
            }));
        }
    }
    if card.source_desc.is_some() || card.danger {
        obj.insert(
            "source".into(),
            json!({
                "desc": clip_text(card.source_desc.as_deref().unwrap_or("需要你确认"), CardLimits::SOURCE_DESC),
                "desc_color": if card.danger { 2 } else { card.source_desc_color.unwrap_or(0) },
            }),
        );
    }
    let title_str = if card.danger {
        format!("⚠️ {}", card.title)
    } else {
        card.title.clone()
    };
    obj.insert(
        "main_title".into(),
        json!({
            "title": clip_text(&title_str, CardLimits::TITLE),
            "desc": clip_text(card.subtitle.as_deref().unwrap_or(""), CardLimits::SUBTITLE),
        }),
    );
    if let Some(body) = &card.body {
        obj.insert("sub_title_text".into(), json!(clip_text(body, CardLimits::BODY)));
    }
    if !fields.is_empty() {
        obj.insert("horizontal_content_list".into(), Value::Array(fields));
    }
    if !links.is_empty() {
        obj.insert("jump_list".into(), Value::Array(links));
    }
    obj.insert("task_id".into(), json!(card.task_id));
    Value::Object(obj)
}

pub fn build_card_fallback_markdown(card: &SimpleTemplateCardSpec) -> String {
    let mut lines = vec![format!(
        "{}**{}**",
        if card.danger { "⚠️ " } else { "" },
        card.title
    )];
    if let Some(sub) = &card.subtitle {
        if !sub.is_empty() {
            lines.push(sub.clone());
        }
    }
    if let Some(body) = &card.body {
        if !body.is_empty() {
            lines.push(format!("\n{body}"));
        }
    }
    if let Some(footer) = &card.footer {
        if !footer.is_empty() {
            lines.push(format!("\n> {footer}"));
        }
    }
    lines.push(String::new());
    if card.actions.first().is_some_and(|a| a.key.starts_with("question:")) {
        for (i, action) in card.actions.iter().enumerate() {
            let number = (i + 1).to_string();
            let label = card.fields.iter().find(|f| f.key == number)
                .map(|f| &f.value).unwrap_or(&action.text);
            lines.push(format!("{number}. {label}"));
        }
        lines.push("回复编号选择，或回复「取消」。".into());
        return lines.join("\n");
    }
    if card.actions.first().is_some_and(|a| a.key.starts_with("approval:")) {
        lines.push("回复「批准」或「拒绝」。".into());
        return lines.join("\n");
    }
    for (i, a) in card.actions.iter().enumerate() {
        lines.push(format!("{}. 回复「{}」", i + 1, a.text));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polish_is_idempotent_and_converts_tables() {
        let md = "#### 小标题\n\n| 名称 | 状态 |\n|---|---|\n| 服务A | 在线 |\n\n`Array<string>`\n";
        let once = polish_markdown(md);
        let twice = polish_markdown(&once);
        assert_eq!(once, twice);
        assert!(once.contains("### 小标题"));
        assert!(once.contains("**名称**：服务A ｜ **状态**：在线"));
        assert!(once.contains("`Array<string>`"));
    }

    #[test]
    fn preserves_font_color_and_strips_div() {
        let md = "<div><font color=\"warning\">注意</font></div>";
        assert_eq!(polish_markdown(md), "<font color=\"warning\">注意</font>");
    }

    #[test]
    fn clips_unicode_without_panic() {
        assert_eq!(clip_text("🤖🎉🚀✅", 3), "🤖🎉…");
    }
}
