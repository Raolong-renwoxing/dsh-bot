//! Message cursors count messages. GPUI scroll anchors count individual blocks.
use crate::feed::Message;
use gpui::{ListOffset, ListState, SharedString, px};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

const CHUNK: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Body,
    Heading(u8),
    Quote,
    Bullet,
    Order(u32),
    Check(bool),
    Divider,
    Table(bool),
    Code,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Strong,
    Em,
    Strike,
    Link(SharedString),
    Code,
}

pub struct Fence {
    pub language: SharedString,
    pieces: Vec<(SharedString, bool)>,
}

impl Fence {
    pub fn copy_text(&self) -> String {
        let mut text = String::new();
        for (piece, newline) in &self.pieces {
            if *newline {
                text.push('\n')
            }
            text.push_str(piece);
        }
        text
    }
}

pub struct Block {
    pub kind: Kind,
    pub text: SharedString,
    pub marks: Vec<(Range<usize>, Mark)>,
    pub continuation: bool,
    pub indent: u8,
    pub fence: Option<Rc<Fence>>,
    pub cells: Vec<Block>,
    pub last: bool,
}

impl Block {
    fn new(kind: Kind, text: &str, continuation: bool) -> Self {
        let mut marks = Vec::new();
        let text = if kind == Kind::Code || !text.contains(['*', '`', '~', '[', '<', '_']) {
            text.to_string()
        } else {
            inline(text, &mut marks)
        };
        Self {
            kind,
            text: text.into(),
            marks,
            continuation,
            indent: 0,
            fence: None,
            cells: Vec::new(),
            last: true,
        }
    }
}

const THINKING_OPEN: [&str; 10] = ["<think>", "<thinking>", "<thought>", "<|thought|>", "<|think|>", "<reasoning>", "<analysis>", "<tool_call>", "<tool_calls>", "<function_call>"];
const THINKING_CLOSE: [&str; 10] = [
    "</think>",
    "</thinking>",
    "</thought>",
    "</|thought|>",
    "</|think|>",
    "</reasoning>",
    "</analysis>",
    "</tool_call>",
    "</tool_calls>",
    "</function_call>",
];

fn thinking_tag(lower: &str, at: usize) -> Option<(bool, usize)> {
    for (open, close) in THINKING_OPEN.iter().zip(THINKING_CLOSE) {
        if lower[at..].starts_with(open) {
            return Some((false, open.len()));
        }
        if lower[at..].starts_with(close) {
            return Some((true, close.len()));
        }
    }
    None
}

// Carry only an incomplete tag across deltas. Hidden content never enters
// the preview, Markdown blocks, code fences or copy buffer.
#[derive(Default)]
struct VisibleText {
    pending: String,
    depth: usize,
}

impl VisibleText {
    fn push(&mut self, chunk: &str) -> String {
        if self.pending.is_empty() && !chunk.contains('<') {
            return if self.depth == 0 { chunk.to_owned() } else { String::new() };
        }
        let mut raw = std::mem::take(&mut self.pending);
        raw.push_str(chunk);
        let lower = raw.to_ascii_lowercase();
        let mut visible = String::new();
        let mut cursor = 0;
        while let Some(offset) = raw[cursor..].find('<') {
            let at = cursor + offset;
            if self.depth == 0 {
                visible.push_str(&raw[cursor..at]);
            }
            if let Some((closing, len)) = thinking_tag(&lower, at) {
                if closing {
                    self.depth = self.depth.saturating_sub(1);
                } else {
                    self.depth += 1;
                }
                cursor = at + len;
            } else if THINKING_OPEN.iter().chain(&THINKING_CLOSE).any(|tag| tag.starts_with(&lower[at..])) {
                self.pending.push_str(&raw[at..]);
                return visible;
            } else {
                if self.depth == 0 { visible.push('<'); }
                cursor = at + 1;
            }
        }
        if self.depth == 0 {
            visible.push_str(&raw[cursor..]);
        }
        visible
    }
}

pub fn visible_reply(raw: &str) -> String {
    let mut filter = VisibleText::default();
    let mut text = filter.push(raw);
    // A complete message may end with a literal less-than sign.
    if filter.depth == 0 { text.push_str(&filter.pending); }
    text
}

fn public_content(msg: &Message) -> String {
    if msg.is_receipt() {
        return "已接手任务".into();
    }
    let text = visible_reply(&msg.content);
    if let Some(steps) = msg.steps.as_deref().filter(|steps| !steps.is_empty()) {
        // Older interruption notices also embedded the tool log in the answer.
        if text.starts_with("主控执行中断（") || text.starts_with("主控执行中断。") {
            return "上次处理被中断，操作没有自动重试。请先核对结果再继续。".into();
        }
        if let Some((answer, log)) = text.rsplit_once("\n\n") {
            if log.starts_with(&format!("{} · ", steps[0].tool)) {
                return answer.into();
            }
        }
    }
    // Strip only the resident's generated envelope, never arbitrary Markdown.
    if let Some(id) = &msg.dispatch_task_id {
        if let Some(rest) = text.strip_prefix(&format!("任务 `{id}`（工作区 `")) {
            if let Some((_, body)) = rest.split_once("`）") {
                if let Some(("已完成。", reply)) = body.split_once("\n\n") {
                    return reply.to_string();
                }
                return body.to_owned();
            }
        }
    }
    text
}

fn link(rest: &str) -> Option<(usize, &str, Mark)> {
    let (end, label, href) = if rest.starts_with('<') {
        let end = rest.find('>')?;
        let url = &rest[1..end];
        (end + 1, url, url)
    } else {
        let mid = rest.find("](")?;
        let href = &rest[mid + 2..];
        let mut depth = 0;
        let end = href.find(|ch| match ch {
            '(' => {
                depth += 1;
                false
            }
            ')' if depth > 0 => {
                depth -= 1;
                false
            }
            ')' => true,
            _ => false,
        })?;
        (mid + 3 + end, &rest[1..mid], &href[..end])
    };
    if label.is_empty()
        || href.contains(|c: char| c.is_control() || c.is_whitespace())
        || !href.starts_with("https://") && !href.starts_with("http://")
    {
        return None;
    }
    let url = reqwest::Url::parse(href).ok()?;
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some((end, label, Mark::Link(url.to_string().into())))
}

// Keep unfinished syntax literal while a reply is streaming.
fn inline(mut rest: &str, marks: &mut Vec<(Range<usize>, Mark)>) -> String {
    let mut output = String::with_capacity(rest.len());
    while let Some(i) = rest.find(['\\', '*', '`', '~', '[', '<', '_']) {
        output.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(next) = rest.strip_prefix('\\') {
            let mut chars = next.chars();
            if let Some(escaped) = chars.next().filter(|ch| ch.is_ascii_punctuation()) {
                output.push(escaped);
                rest = chars.as_str();
                continue;
            }
            output.push('\\');
            rest = next;
            continue;
        }
        if rest.starts_with(['[', '<'])
            && let Some((end, label, mark)) = link(rest)
        {
            let start = output.len();
            output.push_str(label);
            marks.push((start..output.len(), mark));
            rest = &rest[end..];
            continue;
        }
        let (token, mark) = if rest.starts_with("**") {
            ("**", Mark::Strong)
        } else if rest.starts_with("__") && !output.ends_with(char::is_alphanumeric) {
            ("__", Mark::Strong)
        } else if rest.starts_with("~~") {
            ("~~", Mark::Strike)
        } else if rest.starts_with('*') {
            ("*", Mark::Em)
        } else if rest.starts_with('_') && !output.ends_with(char::is_alphanumeric) {
            ("_", Mark::Em)
        } else if rest.starts_with('`') {
            ("`", Mark::Code)
        } else {
            output.push(rest.as_bytes()[0] as char);
            rest = &rest[1..];
            continue;
        };
        rest = &rest[token.len()..];
        if let Some(end) = rest.find(token).filter(|&end| {
            end > 0
                && !rest[..end].contains('\n')
                && (mark == Mark::Code || rest[..end].trim() == &rest[..end])
        }) {
            let start = output.len();
            output.push_str(&rest[..end]);
            marks.push((start..output.len(), mark));
            rest = &rest[end + token.len()..];
        } else {
            output.push_str(token);
        }
    }
    output.push_str(rest);
    output
}

fn classify(line: &str) -> (Kind, &str) {
    let line = line.trim_start();
    if line.len() >= 3
        && line.starts_with(['-', '*', '_'])
        && line.bytes().all(|b| b == line.as_bytes()[0])
    {
        return (Kind::Divider, "");
    }
    let level = line.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&level) && line[level..].starts_with(' ') {
        return (Kind::Heading(level as u8), &line[level + 1..]);
    }
    if let Some(rest) = line.strip_prefix("> ") {
        return (Kind::Quote, rest);
    }
    if let Some(rest) = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .or_else(|| line.strip_prefix("+ "))
    {
        if let Some(body) = rest.strip_prefix("[ ] ") {
            return (Kind::Check(false), body);
        }
        if let Some(body) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            return (Kind::Check(true), body);
        }
        return (Kind::Bullet, rest);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some(body) = line[digits..]
            .strip_prefix(". ")
            .or_else(|| line[digits..].strip_prefix(") "))
    {
        return (Kind::Order(line[..digits].parse().unwrap()), body);
    }
    (Kind::Body, line)
}

fn split(blocks: &mut Vec<Block>, kind: Kind, line: &str) -> usize {
    let mut start = 0;
    if line.len() > CHUNK {
        for (i, cluster) in line.grapheme_indices(true) {
            if i > start && i + cluster.len() - start > CHUNK {
                blocks.push(Block::new(kind, &line[start..i], start > 0));
                start = i;
            }
        }
    }
    blocks.push(Block::new(kind, &line[start..], start > 0));
    start
}

fn cells(line: &str) -> Option<Vec<&str>> {
    if line.len() > CHUNK || !line.contains('|') || line.contains("\\|") {
        return None;
    }
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let cells: Vec<_> = line
        .strip_suffix('|')
        .unwrap_or(line)
        .split('|')
        .map(str::trim)
        .take(13)
        .collect();
    (2..=12).contains(&cells.len()).then_some(cells)
}

fn table_row(cells: Vec<&str>, header: bool) -> Block {
    let mut row = Block::new(Kind::Table(header), "", !header);
    row.cells = cells
        .into_iter()
        .map(|cell| Block::new(Kind::Body, cell, false))
        .collect();
    row
}

pub fn layout(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    // Keep a newline-heavy log from allocating millions of separate list items.
    // Past this point use literal text, still accessible in bounded groups.
    if text.lines().take(8193).count() > 8192 {
        let mut group = String::new();
        for (i, line) in text.lines().enumerate() {
            if i > 0 && i % 24 == 0 {
                split(&mut blocks, Kind::Code, &group);
                group.clear();
            }
            if i % 24 != 0 {
                group.push('\n');
            }
            group.push_str(line);
        }
        split(&mut blocks, Kind::Code, &group);
        return blocks;
    }
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(fence) = ["```", "~~~"].into_iter().find(|s| trimmed.starts_with(s)) {
            let first = blocks.len();
            let mut code = String::new();
            let mut count = 0;
            let mut closed = false;
            for line in lines.by_ref() {
                if line.trim() == fence {
                    closed = true;
                    break;
                }
                if count > 0 && (count == 12 || code.len() + line.len() + 1 > CHUNK) {
                    split(&mut blocks, Kind::Code, &code);
                    count = 0;
                    code.clear();
                }
                if count > 0 {
                    code.push('\n');
                }
                code.push_str(line);
                count += 1;
            }
            if count > 0 || blocks.len() == first {
                split(&mut blocks, Kind::Code, &code);
            }
            let length = blocks.len() - first;
            let pieces = blocks[first..]
                .iter_mut()
                .enumerate()
                .map(|(i, b)| {
                    let newline = i != 0 && !b.continuation;
                    b.continuation = i != 0;
                    b.last = i + 1 == length;
                    (b.text.clone(), newline)
                })
                .collect();
            if closed {
                let language = trimmed[fence.len()..]
                    .split_whitespace()
                    .next()
                    .unwrap_or("code")
                    .chars()
                    .take(24)
                    .collect::<String>()
                    .to_ascii_uppercase();
                blocks[first].fence = Some(Rc::new(Fence {
                    language: language.into(),
                    pieces,
                }));
            }
        } else if let Some(head) = cells(line)
            && let Some(separator) = lines.peek().and_then(|next| cells(next))
            && separator.len() == head.len()
            && separator.iter().all(|s| {
                let s = s.strip_prefix(':').unwrap_or(s);
                let dash = s.strip_suffix(':').unwrap_or(s);
                !dash.is_empty() && dash.bytes().all(|b| b == b'-')
            })
        {
            lines.next();
            let cols = head.len();
            blocks.push(table_row(head, true));
            while let Some(row) = lines.peek().and_then(|line| cells(line)) {
                if row.len() != cols {
                    break;
                }
                lines.next();
                blocks.last_mut().unwrap().last = false;
                blocks.push(table_row(row, false));
            }
        } else if let Some(quoted) = trimmed.strip_prefix("> ") {
            let mut quote = quoted.to_string();
            while let Some(next) = lines.peek() {
                let Some(rest) = next.trim_start().strip_prefix("> ") else {
                    break;
                };
                lines.next();
                quote.push('\n');
                quote.push_str(rest);
            }
            split(&mut blocks, Kind::Quote, &quote);
        } else if !line.trim().is_empty() {
            let (kind, content) = classify(line);
            let leading = line
                .chars()
                .take_while(|ch| *ch == ' ' || *ch == '\t')
                .map(|ch| if ch == '\t' { 2 } else { 1 })
                .sum::<usize>();
            let first = blocks.len();
            if kind == Kind::Body {
                let mut paragraph = content.to_string();
                while let Some(next) = lines.peek() {
                    if next.trim().is_empty() || cells(next).is_some() {
                        break;
                    }
                    let (next_kind, next_content) = classify(next);
                    if next_kind != Kind::Body || paragraph.trim_end().ends_with(['。','！','？','：','!','?']) {
                        break;
                    }
                    lines.next();
                    paragraph.push(' ');
                    paragraph.push_str(next_content);
                }
                split(&mut blocks, Kind::Body, &paragraph);
            } else {
                split(&mut blocks, kind, content);
            }
            if matches!(kind, Kind::Bullet | Kind::Order(_) | Kind::Check(_) | Kind::Quote) {
                // Two spaces (or one tab) make one nesting level. A partial
                // indent such as three spaces still belongs to the first
                // nested level instead of rounding up to the second.
                let indent = (leading / 2).min(6) as u8;
                for block in &mut blocks[first..] {
                    block.indent = indent;
                }
            }
        }
    }
    if blocks.is_empty() {
        split(&mut blocks, Kind::Body, text);
    }
    blocks
}

pub struct Entry {
    pub msg: Message,
    pub blocks: Vec<Block>,
    pub truncated: bool,
    pub expanded: bool,
    pub streaming: bool,
    start: usize,
}

impl Entry {
    fn new(msg: Message, expanded: bool) -> Self {
        let mut msg = msg;
        if msg.role != "user" {
            msg.content = public_content(&msg);
        }
        let (text, truncated) = msg.display(expanded);
        let blocks = if msg.role == "user" {
            // A prompt is literal text. Preserve Markdown delimiters, whitespace and URLs.
            // One prompt is one bubble in the original UI, even when it wraps.
            vec![Block::new(Kind::Code, text, false)]
        } else {
            layout(text)
        };
        Self {
            msg,
            blocks,
            truncated,
            expanded,
            streaming: false,
            start: 0,
        }
    }
}

// The durable message replaces this live preview on completion. Only the
// unfinished line is reparsed, even if a provider sends one character at a time.
struct Stream {
    entry: Entry,
    visible: VisibleText,
    line_start: usize,
    settled: usize,
    fence: Option<&'static str>,
    saturated: bool,
}

impl Stream {
    fn new(id: &str) -> Self {
        let mut entry = Entry::new(
            Message {
                id: id.into(),
                role: "assistant".into(),
                ..Default::default()
            },
            false,
        );
        entry.streaming = true;
        Self {
            entry,
            visible: VisibleText::default(),
            line_start: 0,
            settled: 0,
            fence: None,
            saturated: false,
        }
    }

    fn push(&mut self, delta: &str) {
        const LIMIT: usize = 64 * 1024;
        let text = &mut self.entry.msg.content;
        let blocks = &mut self.entry.blocks;
        if self.saturated {
            return;
        }
        let delta = self.visible.push(delta);
        if delta.is_empty() && !text.is_empty() { return; }
        let take = delta.floor_char_boundary((LIMIT - text.len()).min(delta.len()));
        text.push_str(&delta[..take]);
        blocks.truncate(self.settled);
        for segment in text[self.line_start..].split_inclusive('\n') {
            let complete = segment.ends_with('\n');
            let line = segment.trim_end_matches(['\r', '\n']);
            let marker = line.trim_start();
            if !complete && line.len() > 2 * CHUNK {
                // Preserve the final grapheme for a possible combining suffix.
                let kind = if self.fence.is_some() {
                    Kind::Code
                } else {
                    Kind::Body
                };
                self.line_start += split(blocks, kind, line);
                self.settled = blocks.len() - 1;
                break;
            } else if let Some(fence) = self.fence {
                if marker.trim_end() == fence {
                    if complete {
                        self.fence = None
                    }
                } else {
                    split(blocks, Kind::Code, line);
                }
            } else if let Some(fence) = ["```", "~~~"].into_iter().find(|s| marker.starts_with(s)) {
                if complete {
                    self.fence = Some(fence)
                }
            } else if !marker.is_empty() {
                let (kind, body) = classify(line);
                split(blocks, kind, body);
            }
            if complete {
                self.line_start += segment.len();
                self.settled = blocks.len();
            }
            if self.settled >= 8192 {
                break;
            }
        }
        if blocks.is_empty() {
            split(blocks, Kind::Body, "正在整理回复");
        }
        if take < delta.len() || text.len() == LIMIT || self.settled >= 8192 {
            self.saturated = true;
            split(blocks, Kind::Body, "长回复仍在生成，完成后可查看全文…");
        }
    }
}

#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    rows: usize,
    streams: Vec<Stream>,
}

impl History {
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.streams.is_empty()
    }
    pub fn is_streaming(&self) -> bool {
        !self.streams.is_empty()
    }
    pub fn at_bottom(&self, list: &ListState) -> bool {
        // A bottom-aligned list uses the past-the-end item as its anchor.
        // is_scrolled_to_end() alone returns None while any row is unmeasured.
        list.is_following_tail()
            || list.logical_scroll_top().item_ix == list.item_count()
            || list.is_scrolled_to_end() == Some(true)
    }

    pub fn stream(&mut self, id: &str, delta: &str, done: bool, list: &ListState) {
        let follow = self.at_bottom(list);
        if done && id.is_empty() {
            self.streams.clear();
            list.splice(self.rows..list.item_count(), 0);
            return;
        }
        let mut start = self.rows;
        let index = self.streams.iter().position(|s| {
            if s.entry.msg.id == id {
                return true;
            }
            start += s.entry.blocks.len();
            false
        });
        let old = index.map_or(0, |i| self.streams[i].entry.blocks.len());
        if done {
            if let Some(i) = index {
                self.streams.remove(i);
                list.splice(start..start + old, 0);
            }
        } else {
            let i = index.unwrap_or_else(|| {
                self.streams.push(Stream::new(id));
                self.streams.len() - 1
            });
            let stream = &mut self.streams[i];
            let settled = stream.settled;
            stream.push(delta);
            let new = stream.entry.blocks.len();
            let shared = old.min(new);
            if settled < shared {
                list.remeasure_items(start + settled..start + shared);
            }
            if old != new {
                list.splice(start + shared..start + old, new - shared);
            }
        }
        if follow {
            list.scroll_to_end()
        }
    }
    pub fn first_id(&self) -> String {
        self.entries[0].msg.id.clone()
    }
    pub fn last_start(&self) -> usize {
        self.entries.last().map_or(0, |e| e.start)
    }

    pub fn row(&self, ix: usize) -> Option<(&Entry, usize)> {
        if ix >= self.rows {
            let mut offset = ix - self.rows;
            for stream in &self.streams {
                if offset < stream.entry.blocks.len() {
                    return Some((&stream.entry, offset));
                }
                offset -= stream.entry.blocks.len();
            }
            return None;
        }
        let entry = &self.entries[self.entries.partition_point(|e| e.start <= ix) - 1];
        Some((entry, ix - entry.start))
    }

    fn reindex(&mut self) {
        self.rows = 0;
        for entry in &mut self.entries {
            entry.start = self.rows;
            self.rows += entry.blocks.len();
        }
    }

    pub fn reset(&mut self, messages: Vec<Message>, expand_last: bool, list: &ListState) {
        self.streams.clear();
        let len = messages.len();
        self.entries = messages
            .into_iter()
            .enumerate()
            .map(|(i, msg)| Entry::new(msg, expand_last && i + 1 == len))
            .collect();
        self.reindex();
        list.reset(self.rows);
        list.scroll_to_end();
    }

    pub fn append(&mut self, msg: Message, list: &ListState) {
        let mut entry = Entry::new(msg, false);
        entry.start = self.rows;
        list.splice(self.rows..self.rows, entry.blocks.len());
        self.rows += entry.blocks.len();
        self.entries.push(entry);
    }

    pub fn prepend(&mut self, page: Vec<Message>, list: &ListState) {
        let old = self.rows;
        self.entries
            .splice(0..0, page.into_iter().map(|m| Entry::new(m, false)));
        self.reindex();
        list.splice(0..0, self.rows - old);
    }

    pub fn discard(&mut self, count: usize, list: &ListState) {
        let old = self.rows;
        self.entries.drain(..count);
        self.reindex();
        list.splice(0..old - self.rows, 0);
    }

    pub fn toggle(&mut self, id: &str, list: &ListState) {
        let Some(target) = self.entries.iter().position(|e| e.msg.id == id) else {
            return;
        };
        // Replace from the bottom so earlier ranges keep their original indices.
        for (i, entry) in self.entries.iter_mut().enumerate().rev() {
            if i != target && !entry.expanded {
                continue;
            }
            let old = entry.start..entry.start + entry.blocks.len();
            entry.expanded = i == target && !entry.expanded;
            let (text, truncated) = entry.msg.display(entry.expanded);
            entry.truncated = truncated;
            entry.blocks = if entry.msg.role == "user" {
                vec![Block::new(Kind::Code, text, false)]
            } else {
                layout(text)
            };
            list.splice(old, entry.blocks.len());
        }
        self.reindex();
        list.scroll_to(ListOffset {
            item_ix: self.entries[target].start,
            offset_in_item: px(0.),
        });
    }

    pub fn refresh_approval(&self, id: &str, list: &ListState) {
        let follow = self.at_bottom(list);
        for entry in &self.entries {
            if entry.msg.approval_id.as_deref() == Some(id) {
                let end = entry.start + entry.blocks.len();
                list.remeasure_items(end-1..end);
            }
        }
        if follow { list.scroll_to_end(); }
    }

    pub fn has_approval(&self, id: &str) -> bool {
        self.entries
            .iter()
            .chain(self.streams.iter().map(|stream| &stream.entry))
            .any(|entry| entry.msg.approval_id.as_deref() == Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::ListAlignment;

    fn message(id: &str, text: &str) -> Message {
        Message {
            id: id.to_owned(),
            content: text.to_owned(),
            role: "assistant".into(),
            ..Default::default()
        }
    }

    #[test]
    fn mixed_markdown_has_valid_byte_ranges_and_literal_code() {
        let blocks = layout(
            "## 标题\r\n\r\n中文 **加粗** `abc`\n- 项目\n> 引用\n```rust\n    **a**\n\nfn b() {}\n```",
        );
        assert_eq!(blocks.len(), 5);
        assert_eq!(blocks[0].kind, Kind::Heading(2));
        assert_eq!(blocks[2].kind, Kind::Bullet);
        assert_eq!(blocks[3].kind, Kind::Quote);
        assert_eq!(blocks[4].kind, Kind::Code);
        assert_eq!(&*blocks[4].text, "    **a**\n\nfn b() {}");
        assert!(blocks[4].marks.is_empty());
        let body = &blocks[1];
        assert_eq!(body.marks.len(), 2);
        assert_eq!(&body.text[body.marks[0].0.clone()], "加粗");
        assert_eq!(&body.text[body.marks[1].0.clone()], "abc");
    }

    #[test]
    fn long_line_keeps_clusters_and_all_bytes() {
        let text = "👩‍💻中a\u{301}".repeat(8192);
        let blocks = layout(&text);
        assert!(blocks.len() > 100);
        assert_eq!(blocks.iter().map(|b| &*b.text).collect::<String>(), text);
        for block in blocks {
            assert!(block.text.len() <= CHUNK);
            assert!(
                block
                    .text
                    .graphemes(true)
                    .all(|g| matches!(g, "👩‍💻" | "中" | "a\u{301}"))
            );
        }
    }

    #[test]
    fn paging_and_trimming_count_messages_not_blocks() {
        let mut history = History::default();
        let list = ListState::new(0, ListAlignment::Bottom, px(180.));
        history.reset(
            vec![message("a", "1\n\n2"), message("b", "3")],
            false,
            &list,
        );
        list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(6.),
        });
        history.prepend(vec![message("old", "0\n\n0\n\n0")], &list);
        let offset = list.logical_scroll_top();
        let (entry, part) = history.row(offset.item_ix).unwrap();
        assert_eq!(
            (entry.msg.id.as_str(), part, offset.offset_in_item),
            ("a", 1, px(6.))
        );
        history.append(message("c", "4\n\n5"), &list);
        history.discard(2, &list);
        assert_eq!((history.len(), list.item_count()), (2, 3));
        assert_eq!(history.first_id(), "b");
        assert!(history.row(3).is_none());
    }

    #[test]
    fn one_expansion_keeps_sibling_indices_correct_in_both_directions() {
        let text = "一行文字\n\n".repeat(600);
        let mut history = History::default();
        let list = ListState::new(0, ListAlignment::Bottom, px(180.));
        history.reset(vec![message("a", &text), message("b", &text)], false, &list);
        let initial = list.item_count();
        for id in ["a", "b", "a"] {
            history.toggle(id, &list);
            let (entry, part) = history.row(list.logical_scroll_top().item_ix).unwrap();
            assert_eq!(
                (entry.msg.id.as_str(), part, entry.blocks.len()),
                (id, 0, 600)
            );
            assert_eq!(list.item_count(), 600 + initial / 2);
            assert_eq!(history.entries.iter().filter(|e| e.expanded).count(), 1);
        }
        history.toggle("a", &list);
        assert_eq!(list.item_count(), initial);
        assert!(history.entries.iter().all(|e| e.truncated));
    }

    #[test]
    fn huge_logs_keep_line_order_without_one_list_item_per_line() {
        let log = "line\n".repeat(10000);
        let blocks = layout(&log);
        assert!(blocks.len() < 500);
        assert_eq!(
            blocks.iter().map(|b| b.text.lines().count()).sum::<usize>(),
            10000
        );
    }

    #[test]
    fn lists_table_and_inline_markup_retain_utf8_offsets() {
        let rows = layout(
            "12. 中文\n- [x] 已办\n+ [ ] 未办\n---\n| **标题** | 说明 |\n|:---|---:|\n| *轻* | ~~删~~ |\n普通文字",
        );
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].kind, Kind::Order(12));
        assert_eq!(rows[1].kind, Kind::Check(true));
        assert_eq!(rows[2].kind, Kind::Check(false));
        assert_eq!(rows[3].kind, Kind::Divider);
        assert_eq!(rows[4].kind, Kind::Table(true));
        assert!(!rows[4].last);
        assert_eq!(rows[4].cells[0].marks[0], (0..6, Mark::Strong));
        assert_eq!(rows[5].kind, Kind::Table(false));
        assert!(rows[5].last);
        assert_eq!(rows[5].cells[0].marks[0], (0..3, Mark::Em));
        assert_eq!(rows[5].cells[1].marks[0], (0..3, Mark::Strike));
        assert_eq!(rows[6].text.as_ref(), "普通文字");
        let malformed = layout("标题|列\n---|--|--\n某行|含\\|字符");
        assert!(malformed.iter().all(|b| b.kind == Kind::Body));
    }

    #[test]
    fn opens_only_explicit_web_links_and_keeps_unknown_schemes_literal() {
        let rows = layout("点[示例](https://example.org/ab) 或 <http://example.org/>");
        assert_eq!(rows[0].text.as_ref(), "点示例 或 http://example.org/");
        assert_eq!(
            rows[0].marks[0],
            (3..9, Mark::Link("https://example.org/ab".into()))
        );
        assert_eq!(rows[0].marks.len(), 2);
        for url in [
            "file:///C:/local",
            "javascript:alert(1)",
            "data:text/html",
            "https://user@host",
            "https://site/\t",
            "cmd:run",
            "relative",
        ] {
            let line = format!("[内容]({url})");
            let rows = layout(&line);
            assert!(rows[0].marks.is_empty());
            assert_eq!(&*rows[0].text, line);
        }
    }

    #[test]
    fn one_copy_action_reconstructs_an_entire_chunked_fence() {
        let body = format!("{}\n\n{}", "行\n".repeat(28), "**中文**👩‍💻".repeat(810));
        let rows = layout(&format!("~~~rust\n{body}\n~~~"));
        assert!(rows.len() > 8);
        let fence = rows[0].fence.as_ref().unwrap();
        assert_eq!(fence.language.as_ref(), "RUST");
        assert_eq!(fence.copy_text(), body);
        assert!(
            rows[1..]
                .iter()
                .all(|b| b.fence.is_none() && b.continuation)
        );
        assert!(rows.last().unwrap().last);
        assert!(layout("~~~rs\nx")[0].fence.is_none());
    }

    #[test]
    fn deltas_do_not_count_toward_history_or_move_a_reader() {
        let list = ListState::new(0, ListAlignment::Bottom, px(180.));
        let mut history = History::default();
        history.reset(vec![message("saved", "a\n\nb")], false, &list);
        history.stream("one", "## 标", false, &list);
        assert!(history.at_bottom(&list));
        assert_eq!(history.len(), 1);
        assert!(history.row(2).unwrap().0.streaming);
        list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(5.),
        });
        history.stream("one", "题\n```rs\n行", false, &list);
        history.stream("two", "B", false, &list);
        history.stream("one", "1\n行2\n```\n**总结**", false, &list);
        let first = history.row(2).unwrap().0;
        assert_eq!(first.blocks[0].text.as_ref(), "标题");
        assert_eq!(first.blocks[1].kind, Kind::Code);
        assert_eq!(first.blocks[2].text.as_ref(), "行2");
        assert_eq!(first.blocks[3].marks[0].1, Mark::Strong);
        assert_eq!(history.row(6).unwrap().0.msg.id, "two");
        history.stream("one", "", true, &list);
        assert_eq!(list.item_count(), 3);
        assert_eq!(history.row(2).unwrap().0.msg.id, "two");
        history.append(message("saved2", "Final"), &list);
        history.prepend(vec![message("prev", "Previous")], &list);
        history.stream("", "", true, &list);
        assert_eq!(history.len(), 3);
        assert!(!history.is_streaming());
        assert_eq!(list.item_count(), 4);
        let top = list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (2, px(5.)));
    }

    #[test]
    fn live_tail_stays_bounded_and_layout_survives_split_emoji_and_markup() {
        let mut stream = Stream::new("turn");
        stream.push("");
        assert_eq!(stream.entry.blocks[0].text.as_ref(), "正在整理回复");
        let part = "**段落** 中文👩‍💻";
        for _ in 0..300 {
            stream.push(part);
            assert!(stream.entry.msg.content.len() - stream.line_start <= 2 * CHUNK);
            assert!(stream.entry.msg.content.is_char_boundary(stream.line_start));
        }
        stream.push("\n段尾👩");
        stream.push("‍💻");
        assert_eq!(stream.entry.blocks.last().unwrap().text.as_ref(), "段尾👩‍💻");
        stream.push(&"文".repeat(100000));
        assert!(stream.saturated);
        let size = stream.entry.msg.content.len();
        stream.push("x");
        assert_eq!(stream.entry.msg.content.len(), size);
        assert!(size <= 64 * 1024);
    }

    #[test]
    fn top_aligned_tail_pauses_on_scroll_and_resumes_explicitly() {
        let list = ListState::new(0, ListAlignment::Top, px(180.));
        let mut history = History::default();
        history.reset(vec![message("saved", "a\n\nb")], false, &list);
        list.set_follow_mode(gpui::FollowMode::Tail);
        history.stream("one", "first", false, &list);
        assert!(list.is_following_tail() && history.at_bottom(&list));
        list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(4.),
        });
        assert!(!list.is_following_tail() && !history.at_bottom(&list));
        history.stream("one", "\nsecond", false, &list);
        assert_eq!(list.logical_scroll_top().item_ix, 1);
        assert_eq!(list.logical_scroll_top().offset_in_item, px(4.));
        list.set_follow_mode(gpui::FollowMode::Tail);
        history.stream("one", "", true, &list);
        assert!(list.is_following_tail() && history.at_bottom(&list));
        assert_eq!(list.item_count(), 2);
    }

    #[test]
    fn thinking_tags_are_split_without_leaking_markup() {
        for (open, close) in [
            ("<think>", "</think>"),
            ("<thinking>", "</thinking>"),
            ("<thought>", "</thought>"),
            ("<|think|>", "</|think|>"),
            ("<|thought|>", "</|thought|>"),
        ] {
            let raw = format!("可见答复 {open}内部推理{close} 结尾");
            assert_eq!(visible_reply(&raw), "可见答复  结尾");
        }
        assert_eq!(visible_reply("先给出结论<think>仍在思考"), "先给出结论");
        assert_eq!(visible_reply("残留答案</thinking>"), "残留答案");
        assert_eq!(visible_reply("a < b <"), "a < b <");
    }

    #[test]
    fn streaming_and_copy_do_not_expose_hidden_fields_or_partial_tags() {
        let raw = "开始<ThINk>PRIVATE<reasoning>nested</reasoning>more</THINK>结束";
        let mut stream = Stream::new("one");
        for ch in raw.chars() {
            stream.push(&ch.to_string());
            assert!("开始结束".starts_with(&stream.entry.msg.content));
        }
        let msg: Message = serde_json::from_value(serde_json::json!({
            "role":"assistant","content":raw, "thinking":"PRIVATE",
            "steps":[{"tool":"PRIVATE","summary":"PRIVATE","output":"PRIVATE"}]
        })).unwrap();
        let entry = Entry::new(msg, false);
        assert_eq!(entry.msg.content, "开始结束");
        assert_eq!(stream.entry.msg.content, entry.msg.content);
        assert_eq!(entry.msg.steps.unwrap()[0].label(), "执行操作");
        assert_eq!(entry.blocks[0].text.as_ref(), "开始结束");
    }

    #[test]
    fn receipt_and_answer_are_distinct_and_soft_wraps_stay_together() {
        let mut msg = message("ack-a", "任务信息\n\n重复的摘要");
        msg.dispatch_task_id = Some("t-1".into());
        assert_eq!(public_content(&msg), "已接手任务");
        msg.id = "report".into();
        msg.content = "任务 `t-1`（工作区 `Downloads`）已完成。\n\n已完成。\n第二段\n继续".into();
        let entry = Entry::new(msg, false);
        assert_eq!(entry.msg.content, "已完成。\n第二段\n继续");
        assert_eq!(entry.blocks.len(), 2);
        assert_eq!(entry.blocks[1].text.as_ref(), "第二段 继续");
    }

    #[test]
    fn interrupted_turn_keeps_advice_without_duplicating_private_tool_log() {
        let mut msg = message("result", "请核对结果。\n\ndsh_read_session · PRIVATE");
        msg.steps = Some(vec![crate::feed::Step {tool:"dsh_read_session".into(),..Default::default()}]);
        assert_eq!(public_content(&msg),"请核对结果。");
        msg.content="主控执行中断。dsh_read_session · PRIVATE。请核对后再继续。".into();
        assert!(!public_content(&msg).contains("PRIVATE"));
    }

    #[test]
    fn only_exact_assistant_notices_can_be_folded_and_delivery_is_preserved() {
        let mut msg = message("m","审批 apr-1 已拒绝，未执行命令。");
        assert_eq!(msg.approval_notice(),Some(("apr-1","rejected",false)));
        msg.role = "user".into();
        assert_eq!(msg.approval_notice(),None);
        msg.role = "assistant".into();
        msg.content.push_str("这里还有其他说明。");
        assert_eq!(msg.approval_notice(),None);
        msg.content="审批 apr-2 · 命令执行成功。\n\n清单已生成".into();
        assert_eq!(msg.approval_notice(),Some(("apr-2","approved",true)));
        assert_eq!(Entry::new(msg,false).blocks[1].text.as_ref(),"清单已生成");
    }

    #[test]
    fn user_prompts_stay_one_literal_bubble_past_chunk_size() {
        let text = format!("{}\n- 保留 **原样**", "长提示".repeat(700));
        let entry = Entry::new(
            Message {
                id: "prompt".into(),
                role: "user".into(),
                content: text.clone(),
                ..Default::default()
            },
            false,
        );
        assert_eq!(entry.blocks.len(), 1);
        assert_eq!(entry.blocks[0].kind, Kind::Code);
        assert!(entry.blocks[0].marks.is_empty());
        assert!(entry.truncated);
        assert!(text.starts_with(entry.blocks[0].text.as_ref()));
    }

    #[test]
    fn soft_wraps_quotes_escapes_and_nested_indentation_are_preserved() {
        let rows = layout("第一行\n第二行\n\n> 引一\n> 引二\n   - 二级\n\t\t- 三级\n\\*不是强调\\*");
        assert_eq!(rows[0].kind, Kind::Body);
        assert_eq!(rows[0].text.as_ref(), "第一行 第二行");
        assert_eq!(rows[1].kind, Kind::Quote);
        assert_eq!(rows[1].text.as_ref(), "引一\n引二");
        assert_eq!(rows[2].kind, Kind::Bullet);
        assert_eq!(rows[2].indent, 1);
        assert_eq!(rows[3].kind, Kind::Bullet);
        assert_eq!(rows[3].indent, 2);
        assert_eq!(rows[4].text.as_ref(), "*不是强调*");
        assert!(rows[4].marks.is_empty());
    }
}
