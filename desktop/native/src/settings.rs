use crate::{
    Chat, Page,
    scrollbar::Scrollable,
    view::{Theme, avatar, icon},
};
use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, ElementId, FontWeight,
    SpringAnimation, SpringConfig, Stateful, div, ease_out_quint, prelude::*, px, relative, rgb,
    rgba,
};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

type Fields = HashMap<String, String>;
const TOGGLE_MOTION: SpringConfig = SpringConfig::new(1024., 64., 1.);
const TABS: [(&str, &str, &str); 4] = [
    ("model", "大模型", "bot"),
    ("wecom", "企业微信", "message-circle"),
    ("tools", "DSH 桌面端", "wrench"),
    ("safety", "安全审批", "shield-check"),
];
const RISKS: [(&str, &str, &str); 5] = [
    (
        "git_push",
        "推送远端 (git push)",
        "推送或强推本地提交至远端仓库",
    ),
    (
        "delete_files",
        "删除文件 / 目录",
        "rm、del、Remove-Item 或 git rm",
    ),
    (
        "delete_branch_or_tag",
        "删除分支 / 标签",
        "删除本地或远端 Git 分支与标签",
    ),
    (
        "merge_branch_or_pr",
        "合并分支 / PR",
        "git merge、rebase 或 gh pr merge",
    ),
    (
        "destructive_git_reset",
        "破坏性重置",
        "git reset --hard 与 git clean -f",
    ),
];
const PROVIDERS: [(&str, &str); 4] = [
    ("openai-compatible", "OpenAI 兼容（DeepSeek / 自建）"),
    ("anthropic", "Anthropic (Claude)"),
    ("openai", "OpenAI 官方"),
    ("openrouter", "OpenRouter"),
];

#[derive(Default)]
pub struct Settings {
    pub tab: String,
    wizard: bool,
    generation: u64,
    options: Option<Options>,
    providers_open: bool,
    details_open: Option<bool>,
    logs: Option<String>,
    adding: bool,
    reveal: Option<&'static str>,
    sessions: Option<SessionPreview>,
}

// The navigation list hides subagents and linked tasks. Diagnostics count all
// bridge sessions and only render the first eight entries, like the web UI.
struct SessionPreview {
    count: usize,
    running: usize,
    entries: Vec<(String, bool)>,
}
impl SessionPreview {
    fn from_rows(rows: &[Value]) -> Self {
        Self {
            count: rows.len(),
            running: rows.iter().filter(|s| s["active"] == true).count(),
            entries: rows
                .iter()
                .take(8)
                .map(|s| {
                    (
                        s["title"].as_str().unwrap_or_default().into(),
                        s["active"] == true,
                    )
                })
                .collect(),
        }
    }
}

struct Options {
    provider: String,
    masked_key: String,
    has_secret: bool,
    wecom: bool,
    share_desktop: bool,
    approval: bool,
    isolate: bool,
    risks: Vec<String>,
}

impl Chat {
    fn select_tab(&mut self, tab: &str) {
        self.settings.tab = tab.to_string();
        self.settings.providers_open = false;
        self.settings.reveal = None;
        if tab == "tools" && self.bridge["connected"] == true && self.settings.sessions.is_none() {
            self.settings_request("preview", "GET", "/api/dsh/sessions", Value::Null);
        }
    }
}

// Never initialize a partial form with defaults that could erase stored credentials
// or change approval rules on the next save.
fn read_config(data: &Value) -> Option<(Options, Fields)> {
    let (model, wecom, tools, safety) = (
        &data["model"],
        &data["wecom"],
        &data["tools"],
        &data["safety"],
    );
    let options = Options {
        provider: model["provider"].as_str()?.to_string(),
        masked_key: model["maskedApiKey"].as_str()?.to_string(),
        has_secret: wecom["hasSecret"].as_bool()?,
        wecom: wecom["enabled"].as_bool()?,
        share_desktop: wecom["shareDesktop"].as_bool().unwrap_or(false),
        approval: safety["requireHighRiskApproval"].as_bool()?,
        isolate: safety["isolateWorktreesByDefault"].as_bool()?,
        risks: serde_json::from_value(safety["highRiskActions"].clone()).ok()?,
    };
    let mut fields = Fields::new();
    for (key, value) in [
        ("cfg.url", &model["baseUrl"]),
        ("cfg.model", &model["modelName"]),
        ("cfg.bot", &wecom["botId"]),
        ("cfg.user", &wecom["allowedUserId"]),
        ("cfg.repo", &tools["defaultRepoRoot"]),
        ("cfg.token", &tools["dshBridgeToken"]),
    ] {
        fields.insert(key.into(), value.as_str()?.to_string());
    }
    for (key, value) in [
        ("cfg.port", &tools["dshBridgePort"]),
        ("cfg.stall", &safety["stallTimeoutSecs"]),
        ("cfg.turn", &safety["turnTimeoutSecs"]),
        ("cfg.max", &safety["maxConcurrentTasks"]),
    ] {
        fields.insert(key.into(), value.as_u64()?.to_string());
    }
    Some((options, fields))
}

fn value<'a>(fields: &'a Fields, key: &str, fallback: &'a str) -> &'a str {
    fields
        .get(key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

impl Options {
    fn model(&self, fields: &Fields) -> Result<Value, &'static str> {
        let base = value(fields, "cfg.url", "");
        if !reqwest::Url::parse(base)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
        {
            return Err("请填写以 http:// 或 https:// 开头的有效模型接口地址");
        }
        let model = value(fields, "cfg.model", "");
        if model.is_empty() {
            return Err("请填写默认模型名称");
        }
        let mut payload = json!({"provider":self.provider,"baseUrl":base,"modelName":model});
        let key = value(fields, "cfg.key", "");
        if !key.is_empty() {
            payload["apiKey"] = json!(key);
        }
        Ok(payload)
    }

    fn wecom(&self, fields: &Fields, testing: bool) -> Result<Value, &'static str> {
        let id = value(fields, "cfg.bot", "");
        let secret = value(fields, "cfg.secret", "");
        if (testing || self.wecom) && (id.is_empty() || (!self.has_secret && secret.is_empty())) {
            return Err("启用企业微信需要填写 Bot ID 和 Secret ID");
        }
        let mut payload = json!({"botId":id});
        if !secret.is_empty() {
            payload["secret"] = json!(secret);
        }
        if !testing {
            if self.share_desktop {
                if value(fields, "cfg.user", "*") == "*" {
                    return Err("跨端共享需要填写你自己的企微 UserID，不能允许所有人");
                }
                payload["shareDesktop"] = json!(true);
            }
            payload["enabled"] = json!(self.wecom);
            payload["allowedUserId"] = json!(value(fields, "cfg.user", "*"));
        }
        Ok(payload)
    }

    fn payload(&self, fields: &Fields) -> Result<Value, (&'static str, &'static str)> {
        let model = self.model(fields).map_err(|msg| ("model", msg))?;
        let wecom = self.wecom(fields, false).map_err(|msg| ("wecom", msg))?;
        let number = |name: &str, min: u64, max: u64| {
            value(fields, name, "")
                .parse::<u64>()
                .ok()
                .filter(|n| (min..=max).contains(n))
        };
        let port = number("cfg.port", 1024, 65535)
            .ok_or(("tools", "DSH 桥接端口应为 1024 至 65535 的整数"))?;
        let token = fields
            .get("cfg.token")
            .ok_or(("tools", "请重新载入桥接配置"))?;
        let stall =
            number("cfg.stall", 30, u64::MAX).ok_or(("safety", "静默提醒阈值至少为 30 秒"))?;
        let turn = number("cfg.turn", 0, u64::MAX).ok_or(("safety", "单轮超时上限应为非负整数"))?;
        let max = number("cfg.max", 1, 8).ok_or(("safety", "最大并发任务数应为 1 至 8 的整数"))?;
        Ok(json!({
            "model":model,
            "wecom":wecom,
            "tools":{
                "defaultWorker":"dsh","defaultRepoRoot": value(fields,"cfg.repo",""),
                "dshBridgePort":port,"dshBridgeToken":token.trim()
            },
            "safety":{
                "requireHighRiskApproval":self.approval,"isolateWorktreesByDefault":self.isolate,
                "stallTimeoutSecs":stall,"turnTimeoutSecs":turn,
                "maxConcurrentTasks":max,"highRiskActions":self.risks
            }
        }))
    }
}

fn routine_payload(fields: &Fields, default_repo: &str) -> Option<Value> {
    let name = value(fields, "rt.name", "");
    if name.is_empty() {
        return None;
    }
    let cron = value(fields, "rt.cron", "0 9 * * 1-5");
    Some(json!({
        "name":name,"description":value(fields,"rt.desc","检查仓库与运行状态并生成摘要。"),
        "cron":cron, "cronLabel":value(fields,"rt.label",cron),
        "worker":"dsh","repoRoot":value(fields,"rt.repo",default_repo)
    }))
}

pub fn relative_time(iso: &str) -> String {
    let Ok(stamp) = OffsetDateTime::parse(iso, &Rfc3339) else {
        return String::new();
    };
    let elapsed = (OffsetDateTime::now_utc() - stamp).whole_seconds();
    match elapsed {
        ..45 => "刚刚".into(),
        45..3600 => format!("{} 分钟前", (elapsed / 60).max(1)),
        3600..86400 => format!("{} 小时前", elapsed / 3600),
        _ => {
            let offset = UtcOffset::local_offset_at(stamp).unwrap_or(stamp.offset());
            let d = stamp.checked_to_offset(offset).unwrap_or(stamp);
            format!(
                "{}/{} {:02}:{:02}",
                d.month() as u8,
                d.day(),
                d.hour(),
                d.minute()
            )
        }
    }
}

impl Chat {
    pub fn clear_settings(&mut self) {
        self.fields.retain(|key, _| !key.starts_with("cfg."));
        self.settings.options = None;
        self.settings.logs = None;
        self.settings.providers_open = false;
        self.settings.details_open = None;
        self.settings.reveal = None;
        self.settings.sessions = None;
        self.settings.generation += 1;
    }

    pub fn open_settings(&mut self, tab: &str, cx: &mut Context<Self>) {
        self.clear_settings();
        self.settings.wizard = tab == "wizard" || tab.starts_with("wizard:");
        let target = tab.strip_prefix("wizard:").unwrap_or(tab);
        let tab = TABS.iter().find(|t| t.0 == target).unwrap_or(&TABS[0]).0;
        self.select_tab(tab);
        self.page = Page::Settings;
        self.status.clear();
        self.settings_request("config", "GET", "/api/config", Value::Null);
        cx.notify();
    }

    fn settings_request(&mut self, action: &str, method: &str, path: &str, body: Value) {
        let tag = format!("settings.{}.{}", self.settings.generation, action);
        self.request(&tag, method, path, body);
    }

    pub fn open_routines(&mut self, cx: &mut Context<Self>) {
        self.clear_settings();
        self.page = Page::Routines;
        self.settings.adding = false;
        self.status.clear();
        if self.config.is_null() {
            self.request("config", "GET", "/api/config", Value::Null);
        }
        cx.notify();
    }

    pub fn settings_response(&mut self, tag: &str, data: Value, cx: &mut Context<Self>) {
        let Some(action) = tag.strip_prefix(&format!("settings.{}.", self.settings.generation))
        else {
            return;
        };
        let msg = data["message"].as_str().unwrap_or_default();
        match action {
            "created" => {
                self.settings.adding = false;
                self.fields.retain(|key, _| !key.starts_with("rt."));
                self.status = "例行任务已创建".into();
            }
            "toggle" => {
                self.status = if data["routine"]["enabled"] == true {
                    "已启用"
                } else {
                    "已暂停"
                }
                .into()
            }
            "run" => self.status = "已提交例行任务，请查看执行结果".into(),
            _ if self.page != Page::Settings => return,
            "preview" => {
                if data["ok"] == true && self.bridge["connected"] == true {
                    self.settings.sessions = data["sessions"]
                        .as_array()
                        .map(|s| SessionPreview::from_rows(s));
                } else if let Some(error) = data["error"].as_str() {
                    self.status = error.to_string();
                }
            }
            "config" | "save" => {
                if action == "save" && data["ok"] == true && data["config"]["tools"].is_object() {
                    self.config = data["config"].clone();
                    self.config["tools"]["dshBridgeToken"] = Value::Null;
                }
                if action == "save" && data["ok"] != true {
                    self.status = msg.into();
                } else if action == "save" && self.settings.wizard {
                    self.close(cx);
                    self.status = msg.into();
                } else {
                    let config = if action == "save" {
                        &data["config"]
                    } else {
                        &data
                    };
                    if let Some((options, fields)) = read_config(config) {
                        self.fields.retain(|key, _| !key.starts_with("cfg."));
                        self.fields.extend(fields);
                        self.settings.options = Some(options);
                        self.settings.reveal = None;
                        self.status = msg.into();
                    } else {
                        self.status = "配置字段不完整，请重新加载。".into();
                    }
                }
            }
            "model" | "wecom" => {
                let service = if action == "model" {
                    "大模型"
                } else {
                    "企业微信"
                };
                self.status = if data["ok"] == true {
                    format!(
                        "{service}已连通 · {} ms  {msg}",
                        data["latencyMs"].as_u64().unwrap_or(0)
                    )
                } else {
                    format!(
                        "{service} · {msg} {}",
                        data["fixHint"].as_str().unwrap_or("")
                    )
                };
            }
            "logs" => {
                if self.settings.logs.is_some() {
                    self.settings.logs = Some(
                        data.as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
            }
            "scan" | "disconnect" | "restart" => {
                self.settings.sessions = None;
                if action != "disconnect" && self.bridge["connected"] == true {
                    self.settings_request("preview", "GET", "/api/dsh/sessions", Value::Null);
                }
                self.status = if !msg.is_empty() {
                    msg.into()
                } else if action == "disconnect" {
                    "已断开 DSH 桌面端".into()
                } else {
                    "已刷新 DSH 桌面端桥接状态".into()
                };
                if self.settings.logs.is_some() {
                    self.settings_request("logs", "GET", "/api/daemon/logs", Value::Null);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn save_or_test(&mut self, action: &'static str, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(options) = self.settings.options.as_ref() else {
            return;
        };
        let (method, path, payload) = match action {
            "model" => (
                "POST",
                "/api/test/model",
                options.model(&self.fields).map_err(|msg| ("model", msg)),
            ),
            "wecom" => (
                "POST",
                "/api/test/wecom",
                options
                    .wecom(&self.fields, true)
                    .map_err(|msg| ("wecom", msg)),
            ),
            _ => ("PUT", "/api/config", options.payload(&self.fields)),
        };
        match payload {
            Ok(data) => {
                self.status.clear();
                self.settings.reveal = None;
                self.settings_request(action, method, path, data);
            }
            Err((tab, msg)) => {
                self.select_tab(tab);
                self.status = msg.into();
            }
        }
        cx.notify();
    }
}

fn row(gap: f32) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(gap))
        .min_w_0()
        .flex_shrink_0()
}
fn col(gap: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .min_w_0()
        .flex_shrink_0()
}
fn caption(text: impl Into<String>, color: u32) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(rgb(color))
        .child(text.into())
}
fn heading(title: impl Into<String>, description: impl Into<String>, t: Theme) -> Div {
    col(3.)
        .flex_1()
        .child(div().font_weight(FontWeight::MEDIUM).child(title.into()))
        .child(caption(description, t.muted))
}
fn card(t: Theme) -> Div {
    div()
        .px(px(16.))
        .py(px(13.))
        .rounded(px(12.))
        .bg(rgb(t.glass_strong()))
        .border_1()
        .border_color(rgb(t.line))
        .flex_shrink_0()
}
fn button(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<String>,
    t: Theme,
) -> Stateful<Div> {
    let label = label.into();
    let small = label.is_empty();
    row(6.)
        .id(id)
        .justify_center()
        .cursor_pointer()
        .h(px(32.))
        .px(px(if small { 0. } else { 12. }))
        .min_w(px(32.))
        .rounded_full()
        .text_size(px(12.))
        .text_color(rgb(t.body()))
        .bg(rgb(t.paper))
        .border_1()
        .border_color(rgb(t.line))
        .hover(move |s| s.bg(rgb(t.hover)).border_color(rgb(t.bubble_border())).text_color(rgb(t.ink)))
        .active(move |s| s.bg(rgb(t.active)))
        .when(!glyph.is_empty(), |b| b.child(icon(glyph, 14., t.muted)))
        .when(!small, |b| b.child(label))
}
fn primary(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<String>,
    t: Theme,
) -> Stateful<Div> {
    row(6.)
        .id(id)
        .justify_center()
        .cursor_pointer()
        .h(px(34.))
        .px(px(16.))
        .rounded_full()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(t.fg))
        .bg(rgb(t.accent))
        .hover(move |s| s.bg(rgb(t.action_hover())))
        .active(|s| s.opacity(0.84))
        .when(!glyph.is_empty(), |b| b.child(icon(glyph, 14., t.fg)))
        .child(label.into())
}
fn switch(id: impl Into<ElementId>, enabled: bool, t: Theme) -> Stateful<Div> {
    row(0.)
        .id(id)
        .w(px(42.))
        .h(px(24.))
        .px(px(2.))
        .rounded_full()
        .border_1()
        .cursor_pointer()
        .bg(rgb(if enabled { t.accent } else { t.card }))
        .border_color(rgb(if enabled { t.accent } else { t.line }))
        .hover(move |s| s.border_color(rgb(t.action_hover())))
        .child(
            div()
                .size(px(18.))
                .rounded_full()
                .bg(rgb(if enabled { t.fg } else { t.muted }))
                .shadow_sm()
                .with_spring(
                    "thumb",
                    SpringAnimation::new(TOGGLE_MOTION)
                        .to(px(if enabled { 18. } else { 0. }))
                        .with_epsilon(0.25),
                    |knob, x| knob.ml(x),
                ),
        )
}

impl Chat {
    fn labeled_field(
        &self,
        label: &str,
        key: &str,
        hint: &str,
        secret: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        col(6.)
            .flex_1()
            .child(caption(label, self.theme.muted))
            .child(self.field(key, hint, secret, None, cx))
    }
    fn new_secret(
        &self,
        title: &str,
        key: &'static str,
        hint: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let visible = self.settings.reveal == Some(key);
        let glyph = if visible { "eye-off" } else { "eye" };
        let reveal = button("reveal", glyph, "", self.theme)
            .size(px(26.))
            .min_w(px(26.))
            .flex_shrink_0()
            .bg(rgba(0x00000000))
            .border_color(rgba(0x00000000))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.settings.reveal = (!visible).then_some(key);
                if let Some(crate::Overlay::Field(current, masked)) = &mut this.overlay {
                    if current == key {
                        *masked = visible;
                        this.edit.password(*masked);
                        this.edit.focus();
                    }
                }
                cx.notify();
            }));
        col(6.)
            .child(caption(title, self.theme.muted))
            .child(self.field(key, hint, !visible, Some(reveal), cx))
    }

    pub fn settings_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let dark = t.dark();
        let wizard = self.settings.wizard;
        let step = TABS
            .iter()
            .position(|tab| tab.0 == self.settings.tab)
            .unwrap_or(0);
        let header = row(8.)
            .px(px(24.))
            .py(px(16.))
            .border_b_1()
            .border_color(rgb(t.line))
            .child(div().flex_1().min_w_0().text_size(px(15.)).child(heading(
                if wizard {
                    format!("欢迎使用 ChaoBot · 4 步开箱向导 ({}/4)", step + 1)
                } else {
                    "ChaoBot 设置".into()
                },
                if wizard {
                    "配置模型、企业微信与本机 DSH 桌面端桥接，所有密钥仅保存在本地。"
                } else {
                    "更换模型密钥时自动执行探活校验，异常将自动回滚至上一可用版本。"
                },
                t,
            )))
            .child(
                button(
                    "theme",
                    if dark { "sun" } else { "moon" },
                    if dark { "全息浅色" } else { "全息深色" },
                    t,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
            )
            .child(
                button("settings-close", "x", "", t)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let mut tabs = row(4.)
            .rounded(px(12.))
            .p(px(4.))
            .bg(rgb(t.card))
            .border_1()
            .border_color(rgb(t.line));
        for (i, (tab, label, glyph)) in TABS.into_iter().enumerate() {
            let selected = i == step;
            let color = if selected { t.accent } else { t.muted };
            tabs = tabs.child(
                row(6.)
                    .id(("settings-tab", i))
                    .flex_1()
                    .h(px(36.))
                    .justify_center()
                    .cursor_pointer()
                    .rounded(px(8.))
                    .text_color(rgb(color))
                    .when(selected, |d| d.bg(rgb(t.active)).font_weight(FontWeight::MEDIUM))
                    .when(!selected, |d| d.hover(move |s| s.bg(rgb(t.hover)).text_color(rgb(t.ink))))
                    .child(icon(glyph, 14., color))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_tab(tab);
                        cx.notify();
                    })),
            );
        }
        let mut actions = row(8.)
            .px(px(24.))
            .py(px(14.))
            .border_t_1()
            .border_color(rgb(t.line));
        if wizard && step > 0 {
            actions = actions.child(button("prev", "arrow-left", "上一步", t).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.select_tab(TABS[step - 1].0);
                    cx.notify();
                }),
            ));
        }
        actions = actions.child(
            caption(
                if wizard {
                    ""
                } else {
                    "仅连接 127.0.0.1 本机回环"
                },
                t.dim,
            )
            .flex_1()
            .truncate(),
        );
        if !wizard {
            actions = actions.child(
                button("settings-cancel", "", "取消", t)
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        }
        if wizard && step + 1 < TABS.len() {
            let next = TABS[step + 1];
            actions = actions.child(
                primary("next", "arrow-right", format!("下一步 · {}", next.1), t).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.select_tab(next.0);
                        cx.notify();
                    }),
                ),
            );
        } else {
            let disabled = self.busy || self.settings.options.is_none();
            actions = actions.child(
                primary(
                    "save",
                    "",
                    if self.busy {
                        "正在处理…"
                    } else if wizard {
                        "完成配置并启动 ChaoBot"
                    } else {
                        "保存并热生效"
                    },
                    t,
                )
                .when(disabled, |d| d.opacity(0.5).cursor_default())
                .when(!disabled, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.save_or_test("save", cx)))
                }),
            );
        }
        let pane = match &self.settings.options {
            Some(opts) => match self.settings.tab.as_str() {
                "wecom" => self.wecom_tab(opts, cx),
                "tools" => self.tools_tab(cx),
                "safety" => self.safety_tab(opts, cx),
                _ => self.model_tab(opts, cx),
            },
            None => row(12.).child(caption("正在读取本机设置…", t.muted)).child(
                button("reload", "refresh-cw", "重新加载", t).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.clear_settings();
                        this.settings_request("config", "GET", "/api/config", Value::Null);
                        cx.notify();
                    },
                )),
            ),
        };
        let modal = div()
            .id("settings-panel")
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(720.))
            .h(relative(0.9))
            .max_h(px(if self.settings.tab=="model" && !wizard {592.}else{730.}))
            .overflow_hidden()
            .rounded(px(14.))
            .bg(rgb(t.glass))
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(rgb(t.ink))
            .border_1()
            .border_color(rgb(t.line))
            .shadow(t.modal_shadow())
            .on_click(|_, _, cx| cx.stop_propagation())
            .when(wizard, |d| {
                d.child(div().bg(rgb(t.hover)).h(px(3.)).flex_shrink_0().child(
                    div().h_full().bg(rgb(t.accent)).with_spring(
                        "progress",
                        SpringAnimation::new(TOGGLE_MOTION).to((step + 1) as f32 / 4.),
                        |bar, x| bar.w(relative(x)),
                    ),
                ))
            })
            .child(header)
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(24.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .child(tabs),
            )
            .child(
                div()
                    .id(("tab-scroll", step))
                    .min_h_0()
                    .flex_1()
                    .child(
                        div()
                            .px(px(24.))
                            .py(px(20.))
                            .relative()
                            .child(pane)
                            .when(self.busy, |d| {
                                d.child(div().absolute().inset_0().occlude().bg(rgba(0x00000014)))
                            }),
                    )
                    .scrollbar(t),
            )
            .when(!self.status.is_empty(), |d| {
                d.child(
                    row(8.)
                        .px(px(24.))
                        .py(px(8.))
                        .bg(rgb(t.accent_bg()))
                        .child(
                            div()
                                .id("settings-message")
                                .max_h(px(72.))
                                .min_w_0()
                                .flex_1()
                                .child(caption(&self.status, t.ink))
                                .scrollbar(t),
                        )
                        .child(button("dismiss-message", "x", "", t).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.status.clear();
                                cx.notify();
                            },
                        ))),
                )
            })
            .child(actions);
        div()
            .id("settings-overlay")
            .size_full()
            .bg(t.scrim())
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(modal.with_animation(
                "settings-enter",
                Animation::new(Duration::from_millis(210)).with_easing(ease_out_quint()),
                |panel, amount| {
                    panel
                        .opacity(0.68 + 0.32 * amount)
                        .relative()
                        .top(px((1. - amount) * 6.))
                },
            ))
            .into_any_element()
    }

    fn model_tab(&self, opts: &Options, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let current = PROVIDERS
            .iter()
            .find(|p| p.0 == opts.provider)
            .map(|p| p.1)
            .unwrap_or(&opts.provider);
        let mut providers = col(6.)
            .flex_1()
            .child(caption("服务商协议", t.muted))
            .child(
                row(4.)
                    .id("provider")
                    .rounded(px(8.))
                    .px(px(12.))
                    .h(px(38.))
                    .bg(rgb(t.paper))
                    .border_1()
                    .border_color(rgb(if self.settings.providers_open { t.accent } else { t.line }))
                    .cursor_pointer()
                    .hover(move |s| s.border_color(rgb(t.accent)))
                    .child(div().flex_1().truncate().child(current.to_string()))
                    .child(if self.settings.providers_open {
                        "▴"
                    } else {
                        "▾"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.providers_open = !this.settings.providers_open;
                        cx.notify();
                    })),
            );
        if self.settings.providers_open {
            for (key, label) in PROVIDERS {
                providers = providers.child(
                    row(6.)
                        .id(key)
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .child(label)
                        .when(key == opts.provider, |d| {
                            d.bg(rgb(t.active)).text_color(rgb(t.accent)).child(icon("check", 14., t.accent))
                        })
                        .when(key != opts.provider, |d| d.hover(move |s| s.bg(rgb(t.hover))))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(opts) = this.settings.options.as_mut() {
                                opts.provider = key.into();
                            }
                            this.settings.providers_open = false;
                            cx.notify();
                        })),
                );
            }
        }
        let key_hint = if opts.masked_key.is_empty() {
            "粘贴你的模型 API Key".into()
        } else {
            format!("已保存 {}，留空则保留原密钥", opts.masked_key)
        };
        col(16.)
            .child(
                card(t)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(heading(
                        "主控模型连通性",
                        "负责理解你的中文意图、区分会话查询与任务派发，并协同本机 DSH 桌面端",
                        t,
                    ))
                    .child(
                        button("test-model", "refresh-cw", "一键检测", t)
                            .on_click(cx.listener(|this, _, _, cx| this.save_or_test("model", cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(providers)
                    .child(self.labeled_field(
                        "默认模型名称",
                        "cfg.model",
                        "deepseek-chat",
                        false,
                        cx,
                    )),
            )
            .child(self.labeled_field(
                "API 接口地址 (Base URL)",
                "cfg.url",
                "https://api.deepseek.com/v1",
                false,
                cx,
            ))
            .child(self.new_secret(
                "API Key（留空保持当前已保存密钥）",
                "cfg.key",
                &key_hint,
                cx,
            ))
    }

    fn wecom_tab(&self, opts: &Options, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        col(16.)
            .child(
                card(t)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(switch("wecom-enabled", opts.wecom, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(o) = this.settings.options.as_mut() {
                                o.wecom = !o.wecom;
                            }
                            cx.notify();
                        },
                    )))
                    .child(heading(
                        "企业微信智能机器人（按需启用）",
                        "未启用不影响桌面端使用。启用后私聊与群聊各自保持上下文。",
                        t,
                    ))
                    .child(
                        button("test-wecom", "refresh-cw", "测试连接", t)
                            .on_click(cx.listener(|this, _, _, cx| this.save_or_test("wecom", cx))),
                    ),
            )
            .child(self.labeled_field("Bot ID", "cfg.bot", "chaobot_ws_prod", false, cx))
            .child(self.new_secret(
                "Secret ID",
                "cfg.secret",
                if opts.has_secret {
                    "已保存在本机，留空保留原值"
                } else {
                    "粘贴机器人 Secret ID"
                },
                cx,
            ))
            .child(self.labeled_field(
                "企业白名单 · 微信 UserID",
                "cfg.user",
                "留空允许所有人，填写 UserID 可限制为指定成员",
                false,
                cx,
            ))
            .child(card(t).flex().items_center().gap(px(12.))
                .child(switch("wecom-share", opts.share_desktop, t).on_click(cx.listener(
                    |this, _, _, cx| {
                        if let Some(o) = this.settings.options.as_mut() {
                            o.share_desktop = !o.share_desktop;
                        }
                        cx.notify();
                    },
                )))
                .child(heading(
                    "与我的企微私聊共享主对话",
                    "仅填写本人的 UserID。启用后新对话、记忆和任务同步，可在手机审批本机命令并接收提醒。群聊保持独立。",
                    t,
                )))
    }

    fn tools_tab(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let connected = self.bridge["connected"] == true;
        let detail = self.bridge["detail"].as_str().unwrap_or("等待连入");
        let color = if connected { t.green } else { t.amber };
        let mut area = col(16.).child(
            card(t)
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
                .child(heading(
                    if connected {
                        "DSH 桌面端桥接 · 已桥接"
                    } else {
                        "DSH 桌面端桥接 · 等待连入"
                    },
                    detail,
                    t,
                ))
                .child(
                    button("scan", "refresh-cw", "刷新状态", t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.settings_request("scan", "POST", "/api/tools/scan", Value::Null);
                            cx.notify();
                        },
                    )),
                )
                .when(connected, |d| {
                    d.child(
                        button("disconnect", "unplug", "断开", t)
                            .text_color(rgb(t.red))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_request(
                                    "disconnect",
                                    "POST",
                                    "/api/dsh/disconnect",
                                    Value::Null,
                                );
                                cx.notify();
                            })),
                    )
                }),
        );
        let mut guide = card(t)
            .flex()
            .flex_col()
            .gap(px(9.))
            .child("连接本机 DSH Desktop（Cordis 薄桥接插件）");
        for (key, title) in [("bridgeUrl", "桥接地址"), ("pluginPathHint", "插件路径")] {
            let text = self.bridge[key].as_str().unwrap_or("").to_string();
            guide = guide.child(
                row(8.)
                    .child(caption(title, t.dim).w(px(64.)))
                    .child(
                        caption(&text, t.muted)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(key == "pluginPathHint", |d| d.text_ellipsis_middle())
                            .font_family("Consolas")
                            .p(px(8.))
                            .bg(rgb(t.bg))
                            .rounded(px(8.)),
                    )
                    .child(button(key, "copy", "复制", t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if !text.is_empty() {
                                this.status = if crate::selection::copy_text(cx, &text) {
                                    format!("{title}已复制")
                                } else {
                                    "复制失败，请重试".into()
                                };
                                cx.notify();
                            }
                        },
                    ))),
            );
        }
        area=area.child(guide.child(caption("在 DSH Desktop 的「插件」中添加上面的本地目录，安装并启用。连接后即可在侧栏查看工作区与会话。",t.dim)));
        if connected {
            let spaces = self.bridge["workspaces"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default();
            let fallback;
            let preview = if let Some(preview) = self.settings.sessions.as_ref() {
                preview
            } else {
                fallback = SessionPreview::from_rows(&self.sessions);
                &fallback
            };
            let mut workspaces = col(6.);
            for ws in spaces {
                workspaces = workspaces.child(
                    col(1.)
                        .child(caption(ws["name"].as_str().unwrap_or(""), t.ink).truncate())
                        .child(caption(ws["path"].as_str().unwrap_or(""), t.dim).truncate().text_ellipsis_middle()),
                );
            }
            let mut sessions = col(6.);
            if preview.count == 0 {
                sessions = sessions.child(caption("暂无活跃会话", t.dim));
            }
            for (title, active) in &preview.entries {
                sessions = sessions.child(
                    row(5.)
                        .child(caption(title, t.ink).flex_1().truncate())
                        .child(caption(
                            if *active { "运行中" } else { "空闲" },
                            if *active { t.green } else { t.dim },
                        )),
                );
            }
            area = area.child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        card(t)
                            .flex_1()
                            .min_w_0()
                            .child(
                                row(6.)
                                    .child(icon("folder-open", 14., t.accent))
                                    .child(format!("已同步工作区 ({})", spaces.len())),
                            )
                            .child(
                                div()
                                    .id("cfg-workspaces")
                                    .mt(px(8.))
                                    .max_h(px(112.))
                                    .child(workspaces)
                                    .scrollbar(t),
                            ),
                    )
                    .child(
                        card(t)
                            .flex_1()
                            .min_w_0()
                            .child(format!(
                                "DSH 会话 ({} 运行中 / {})",
                                preview.running, preview.count
                            ))
                            .child(
                                div()
                                    .id("cfg-sessions")
                                    .mt(px(8.))
                                    .max_h(px(112.))
                                    .child(sessions)
                                    .scrollbar(t),
                            ),
                    ),
            );
        }
        area = area.child(self.labeled_field(
            "默认工作目录",
            "cfg.repo",
            r"例如 E:\dsh-bot",
            false,
            cx,
        ));
        let opened = self.settings.details_open.unwrap_or(!connected);
        let mut details = card(t).flex().flex_col().gap(px(12.)).child(
            row(8.)
                .id("diagnostics")
                .cursor_pointer()
                .child(if opened { "▾" } else { "▸" })
                .child("连接详情、端口配置与本机诊断")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.details_open = Some(!opened);
                    cx.notify();
                })),
        );
        if opened {
            details = details
                .child(
                    row(12.)
                        .child(self.labeled_field("DSH 桥接端口", "cfg.port", "3091", false, cx))
                        .child(self.labeled_field(
                            "桥接 Token（可选，留空免鉴权）",
                            "cfg.token",
                            "与 app-config.json 保持一致",
                            true,
                            cx,
                        )),
                )
                .child(
                    row(8.)
                        .child(icon("terminal", 14., t.accent))
                        .child(caption("ChaoBot 本机后端服务日志", t.muted).flex_1())
                        .child(
                            button(
                                "logs",
                                "",
                                if self.settings.logs.is_some() {
                                    "隐藏日志"
                                } else {
                                    "查看最近日志"
                                },
                                t,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.settings.logs.take().is_none() {
                                    this.settings.logs = Some("正在载入日志…".into());
                                    this.settings_request(
                                        "logs",
                                        "GET",
                                        "/api/daemon/logs",
                                        Value::Null,
                                    );
                                }
                                cx.notify();
                            })),
                        )
                        .child(button("restart", "rotate-cw", "刷新服务", t).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.settings_request(
                                    "restart",
                                    "POST",
                                    "/api/daemon/restart",
                                    Value::Null,
                                );
                                cx.notify();
                            }),
                        )),
                );
            if let Some(logs) = &self.settings.logs {
                details = details.child(
                    div()
                        .id("log-content")
                        .p(px(12.))
                        .bg(rgb(t.code))
                        .rounded(px(8.))
                        .max_h(px(144.))
                        .font_family("Consolas")
                        .child(caption(logs, t.muted))
                        .scrollbar(t),
                );
            }
        }
        area.child(details)
    }

    fn safety_tab(&self, opts: &Options, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let mut entries = card(t).flex().flex_col().gap(px(8.)).child("拦截动作清单");
        for (key, title, desc) in RISKS {
            let checked = opts.risks.iter().any(|r| r == key);
            entries = entries.child(
                row(10.)
                    .id(key)
                    .cursor_pointer()
                    .rounded(px(8.))
                    .p(px(8.))
                    .hover(move |s| s.bg(rgb(t.hover)))
                    .child(
                        div()
                            .size(px(18.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(rgb(if checked { t.accent } else { t.dim }))
                            .when(checked, |d| {
                                d.bg(rgb(t.accent)).child(icon("check", 14., t.fg))
                            }),
                    )
                    .child(heading(title, desc, t))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(opts) = this.settings.options.as_mut() {
                            if opts.risks.iter().any(|r| r == key) {
                                opts.risks.retain(|r| r != key);
                            } else {
                                opts.risks.push(key.into());
                            }
                            cx.notify();
                        }
                    })),
            );
        }
        col(16.)
            .child(
                card(t)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .bg(rgb(t.amber_bg()))
                    .border_color(rgb(t.amber_border()))
                    .child(heading(
                        "高风险操作强制二次审批",
                        "常规编码、读代码、跑测试自动执行。下方高风险动作须由你确认放行。",
                        t,
                    ))
                    .child(switch("approval", opts.approval, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(o) = this.settings.options.as_mut() {
                                o.approval = !o.approval;
                            }
                            cx.notify();
                        },
                    ))),
            )
            .child(
                card(t)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(heading(
                        "并发任务默认启用 Git Worktree 隔离",
                        "为每个派发给 DSH 桌面端的编码任务创建独立分支目录，避免改动互相干扰。",
                        t,
                    ))
                    .child(switch("worktrees", opts.isolate, t).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(o) = this.settings.options.as_mut() {
                                o.isolate = !o.isolate;
                            }
                            cx.notify();
                        },
                    ))),
            )
            .child(entries)
            .child(
                row(12.)
                    .child(self.labeled_field(
                        "卡死静默提醒阈值 (秒)",
                        "cfg.stall",
                        "180",
                        false,
                        cx,
                    ))
                    .child(self.labeled_field(
                        "单轮超时上限 (秒，0 不限)",
                        "cfg.turn",
                        "1800",
                        false,
                        cx,
                    ))
                    .child(self.labeled_field("最大并发任务上限", "cfg.max", "3", false, cx)),
            )
    }

    fn routine_form(&self, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let hint = self.config["tools"]["defaultRepoRoot"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("默认工作目录");
        card(t)
            .flex()
            .flex_col()
            .gap(px(14.))
            .bg(rgb(t.glass))
            .p(px(20.))
            .child(
                row(12.)
                    .child(self.labeled_field(
                        "任务名称",
                        "rt.name",
                        "例如：每日构建产物与缓存体检",
                        false,
                        cx,
                    ))
                    .child(self.labeled_field(
                        "执行时间说明",
                        "rt.label",
                        "工作日 09:00",
                        false,
                        cx,
                    )),
            )
            .child(
                row(12.)
                    .child(self.labeled_field("Cron 表达式", "rt.cron", "0 9 * * 1-5", false, cx))
                    .child(
                        col(6.).flex_1().child(caption("执行引擎", t.muted)).child(
                            row(6.)
                                .h(px(38.))
                                .px(px(12.))
                                .bg(rgb(t.bg))
                                .rounded(px(8.))
                                .child("DSH 桌面端"),
                        ),
                    )
                    .child(self.labeled_field("目标仓库路径", "rt.repo", hint, false, cx)),
            )
            .child(self.labeled_field(
                "例行检查指令",
                "rt.desc",
                "描述检查内容与汇报要求…",
                false,
                cx,
            ))
            .child(
                row(8.)
                    .justify_end()
                    .child(button("cancel-new", "", "取消", t).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.settings.adding = false;
                            cx.notify();
                        },
                    )))
                    .child(
                        primary("save-new", "", "保存并启用", t)
                            .when(self.busy, |b| b.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.busy {
                                    return;
                                }
                                if let Some(payload) = routine_payload(
                                    &this.fields,
                                    this.config["tools"]["defaultRepoRoot"]
                                        .as_str()
                                        .unwrap_or_default(),
                                ) {
                                    this.settings_request(
                                        "created",
                                        "POST",
                                        "/api/routines",
                                        payload,
                                    );
                                } else {
                                    this.status = "请填写任务名称".into();
                                }
                                cx.notify();
                            })),
                    ),
            )
    }

    pub fn routines_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let adding = self.settings.adding;
        let mut content = col(20.)
            .w_full()
            .max_w(px(832.))
            .pt(px(12.))
            .pb(px(56.))
            .child(
            row(12.)
                .child(
                    col(4.)
                        .flex_1()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .line_height(px(28.))
                                .text_size(px(20.))
                                .child("例行维护"),
                        )
                        .child(caption(
                            "保存 DSH 桌面端的仓库巡检、日志分析与环境自检计划。当前可手动执行。",
                            t.muted,
                        )),
                )
                .child(
                    primary(
                        "new-routine",
                        if adding { "x" } else { "plus" },
                        if adding {
                            "收起表单"
                        } else {
                            "新建例行任务"
                        },
                        t,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.adding = !this.settings.adding;
                        this.fields
                            .entry("rt.cron".into())
                            .or_insert_with(|| "0 9 * * 1-5".into());
                        this.fields
                            .entry("rt.label".into())
                            .or_insert_with(|| "工作日 09:00".into());
                        cx.notify();
                    })),
                ),
        );
        if adding {
            content = content.child(self.routine_form(cx).with_animation(
                "routine-enter",
                Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                |form, amount| form.opacity(0.65 + 0.35 * amount),
            ));
        }
        let mut cards = col(12.);
        for item in &self.routines {
            let enabled = item["enabled"] == true;
            let running = item["running"] == true;
            let status = if running || item["lastStatus"] == "success" {
                t.green
            } else if item["lastStatus"] == "warning" {
                t.amber
            } else {
                t.dim
            };
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let toggle = id.to_string();
            let run = id.to_string();
            let controls = row(10.)
                .child(
                    button(
                        format!("run-{id}"),
                        "play",
                        if running {
                            "执行中…"
                        } else {
                            "立即执行"
                        },
                        t,
                    )
                    .when(running || self.busy, |b| b.opacity(0.5))
                    .when(!running && !self.busy, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            this.settings_request(
                                "run",
                                "POST",
                                &crate::api::path("routines", &run, "run"),
                                Value::Null,
                            );
                            cx.notify();
                        }))
                    }),
                )
                .child(
                    switch(format!("toggle-{id}"), enabled, t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.settings_request(
                                "toggle",
                                "POST",
                                &crate::api::path("routines", &toggle, "toggle"),
                                json!({"enabled":!enabled}),
                            );
                            cx.notify();
                        },
                    )),
                );
            let worker = if item["worker"] == "codex" {
                "Codex"
            } else {
                "DSH 桌面端"
            };
            let label = item["cronLabel"].as_str().unwrap_or_default();
            let title = row(8.)
                .flex_wrap()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(item["name"].as_str().unwrap_or("").to_string()),
                )
                .child(
                    caption(worker, t.violet)
                        .rounded_full()
                        .bg(rgb(t.accent_bg()))
                        .px(px(8.))
                        .py(px(2.)),
                )
                .child(
                    row(4.)
                        .rounded_full()
                        .bg(rgb(t.hover))
                        .px(px(8.))
                        .py(px(2.))
                        .child(icon("calendar-clock", 12., t.muted))
                        .child(caption(label, t.muted)),
                );
            let top = div()
                .flex()
                .gap(px(12.))
                .child(avatar(true, 28., t))
                .child(
                    col(4.)
                        .flex_1()
                        .child(title)
                        .child(caption(item["description"].as_str().unwrap_or(""), t.muted)),
                )
                .child(controls);
            let bottom = row(8.)
                .pt(px(10.))
                .border_t_1()
                .border_color(rgb(t.line))
                .child(div().size(px(7.)).rounded_full().bg(rgb(status)))
                .child(
                    caption(item["lastSummary"].as_str().unwrap_or_default(), t.muted)
                        .min_w_0()
                        .flex_1()
                        .truncate(),
                )
                .child(
                    caption(item["cron"].as_str().unwrap_or_default(), t.dim)
                        .font_family("Consolas"),
                )
                .when_some(item["lastRunAt"].as_str(), |d, stamp| {
                    d.child(icon("check", 12., t.green))
                        .child(caption(format!("上次 {}", relative_time(stamp)), t.dim))
                });
            cards = cards.child(
                card(t)
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .p(px(16.))
                    .when(!enabled, |d| d.opacity(0.65))
                    .child(top)
                    .child(bottom),
            );
        }
        if self.routines.is_empty() {
            cards = cards.child(caption("暂无例行任务", t.dim));
        }
        div()
            .id("routines")
            .min_h_0()
            .flex_1()
            .w_full()
            .child(
                div()
                    .flex()
                    .justify_center()
                    .px(px(24.))
                    .child(content.child(cards)),
            )
            .scrollbar(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        json!({
            "model":{"provider":"openai-compatible","modelName":"alpha","baseUrl":"http://127.0.0.1:3456/v1","hasApiKey":true,"maskedApiKey":"sk-••••"},
            "wecom":{"enabled":true,"botId":"bot","hasSecret":true,"maskedSecret":"••••","allowedUserId":"operator"},
            "tools":{"defaultWorker":"dsh","defaultRepoRoot":"E:/work","dshBridgePort":3091,"dshBridgeToken":"fixture-token"},
            "safety":{"requireHighRiskApproval":true,"isolateWorktreesByDefault":true,"stallTimeoutSecs":180,
                "turnTimeoutSecs":0,"maxConcurrentTasks":3,"highRiskActions":["delete_files","git_push"]}
        })
    }

    #[test]
    fn round_trip_keeps_rules_token_and_zero_timeout_without_resubmitting_masks() {
        let old = fixture();
        let (opts, fields) = read_config(&old).unwrap();
        let data = opts.payload(&fields).unwrap();
        assert_eq!(data["safety"], old["safety"]);
        assert_eq!(data["tools"], old["tools"]);
        assert_eq!(
            data["wecom"],
            json!({"botId":"bot","enabled":true,"allowedUserId":"operator"})
        );
        assert!(data["model"].get("apiKey").is_none());
        assert!(opts.wecom(&fields, true).unwrap().get("secret").is_none());
        assert!(!data.to_string().contains("••"));
    }

    #[test]
    fn edited_secrets_and_probes_are_scoped_to_their_service() {
        let (opts, mut fields) = read_config(&fixture()).unwrap();
        fields.insert("cfg.key".into(), " new-key ".into());
        fields.insert("cfg.secret".into(), " new-secret ".into());
        fields.insert("cfg.user".into(), "".into());
        let data = opts.payload(&fields).unwrap();
        assert_eq!(data["model"]["apiKey"], "new-key");
        assert_eq!(data["wecom"]["secret"], "new-secret");
        assert_eq!(data["wecom"]["allowedUserId"], "*");
        assert_eq!(
            opts.wecom(&fields, true).unwrap(),
            json!({"botId":"bot","secret":"new-secret"})
        );
        assert!(
            !opts
                .model(&fields)
                .unwrap()
                .to_string()
                .contains("new-secret")
        );
    }

    #[test]
    fn invalid_input_targets_the_right_tab_before_a_write() {
        let (mut opts, mut fields) = read_config(&fixture()).unwrap();
        for (key, bad, tab) in [
            ("cfg.url", "file:///tmp", "model"),
            ("cfg.model", " ", "model"),
            ("cfg.bot", "", "wecom"),
            ("cfg.port", "65536", "tools"),
            ("cfg.stall", "29", "safety"),
            ("cfg.turn", "-1", "safety"),
            ("cfg.max", "9", "safety"),
        ] {
            let old = fields.insert(key.into(), bad.into()).unwrap();
            assert_eq!(opts.payload(&fields).unwrap_err().0, tab);
            fields.insert(key.into(), old);
        }
        opts.has_secret = false;
        assert_eq!(opts.payload(&fields).unwrap_err().0, "wecom");
        opts.wecom = false;
        assert!(opts.payload(&fields).is_ok());
    }

    #[test]
    fn incomplete_config_cannot_be_saved() {
        let mut data = fixture();
        data["tools"]["dshBridgeToken"] = Value::Null;
        assert!(read_config(&data).is_none());
        let mut data = fixture();
        data["safety"]["highRiskActions"] = Value::Null;
        assert!(read_config(&data).is_none());
    }

    #[test]
    fn bridge_preview_counts_all_sessions_and_bounds_list_size() {
        let rows = (0..13)
            .map(|i| json!({"title":format!("会话 {i}"),"active":i>=7}))
            .collect::<Vec<_>>();
        let preview = SessionPreview::from_rows(&rows);
        assert_eq!(preview.count, 13);
        assert_eq!(preview.running, 6);
        assert_eq!(preview.entries.len(), 8);
        assert_eq!(preview.entries.last(), Some(&("会话 7".to_string(), true)));
    }

    #[test]
    fn relative_timestamp_handles_clock_skew_and_invalid_input() {
        assert_eq!(relative_time(""), "");
        assert_eq!(relative_time("2099-01-01T00:00:00Z"), "刚刚");
    }

    #[test]
    fn routine_requires_a_title_and_uses_default_repo_and_schedule() {
        let mut fields = Fields::new();
        fields.insert("rt.name".into(), "   ".into());
        assert!(routine_payload(&fields, "").is_none());
        fields.insert("rt.name".into(), "  自检 ".into());
        let data = routine_payload(&fields, "E:/test").unwrap();
        assert_eq!(data["name"], "自检");
        assert_eq!(data["worker"], "dsh");
        assert_eq!(data["repoRoot"], "E:/test");
        assert_eq!(data["cron"], "0 9 * * 1-5");
        fields.insert("rt.repo".into(), "D:/custom".into());
        fields.insert("rt.cron".into(), "* * * * *".into());
        let data = routine_payload(&fields, "E:/test").unwrap();
        assert_eq!(data["repoRoot"], "D:/custom");
        assert_eq!(data["cronLabel"], "* * * * *");
    }
}
