use crate::{Chat, Page, api::path, client, editor};
use gpui::{Context, Window};
use serde_json::{Value, json};

#[derive(Clone)]
pub enum Command {
    Settings(&'static str),
    Theme,
    Refresh,
    Quit,
    Task(String, &'static str, Option<String>),
    Decide(String, &'static str),
}

pub struct Choice(
    pub &'static str,
    pub &'static str,
    pub String,
    pub String,
    pub Command,
);

pub enum Overlay {
    Search,
    Field(String, bool),
    Confirm(String, Command),
}

impl Chat {
    pub fn choices(&self) -> Vec<Choice> {
        let query = editor::text(self.edit.hwnd).trim().to_lowercase();
        use Command::*;
        let mut items = vec![
            Choice(
                "设置与外观",
                "settings",
                "打开设置".into(),
                "大模型 / 企业微信 / DSH 桌面端 / 安全审批与诊断".into(),
                Settings("model"),
            ),
            Choice(
                "设置与外观",
                if self.theme.dark() { "sun" } else { "moon" },
                if self.theme.dark() {
                    "切换为全息浅色".into()
                } else {
                    "切换为全息深色".into()
                },
                "切换配色主题".into(),
                Theme,
            ),
            Choice(
                "设置与外观",
                "sparkles",
                "打开 4 步开箱配置向导".into(),
                "重新检查大模型、企微、DSH 与安全审批".into(),
                Settings("wizard"),
            ),
            Choice(
                "系统",
                "refresh-cw",
                "刷新本机后端连接".into(),
                "重新检查 127.0.0.1 服务状态".into(),
                Refresh,
            ),
            Choice(
                "系统",
                "power",
                "退出 ChaoBot 和后台".into(),
                "停止本机服务并清除未发送的草稿".into(),
                Quit,
            ),
        ];
        items.retain(|item| {
            query.is_empty()
                || format!("{} {} {}", item.0, item.2, item.3)
                    .to_lowercase()
                    .contains(&query)
        });
        items
    }

    pub fn dismiss(&mut self) {
        self.finish_note();
        self.overlay = None;
        self.edit.visible(false);
        editor::set_text(self.edit.hwnd, "");
        self.edit.password(false);
    }

    pub fn finish_note(&mut self) {
        if let Some(id) = self.editing_note.take() {
            let text = editor::text(self.edit.hwnd);
            if text.trim().is_empty() {
                self.approval_notes.remove(&id);
            } else {
                self.approval_notes.insert(id, text);
            }
            self.edit.visible(false);
            editor::set_text(self.edit.hwnd, "");
        }
    }

    pub fn edit_note(&mut self, id: String, cx: &mut Context<Self>) {
        self.finish_note();
        let value = self.approval_notes.get(&id).cloned().unwrap_or_default();
        self.editing_note = Some(id);
        self.edit.password(false);
        editor::set_text(self.edit.hwnd, &value);
        self.edit.visible(true);
        self.edit.focus();
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.editing_note.is_some() {
            self.finish_note();
            if self.page == Page::Chat {
                self.input.visible(true);
                self.input.focus();
            }
            return cx.notify();
        }
        if self.overlay.is_some() {
            self.dismiss();
        } else if self.page == Page::Settings {
            self.clear_settings();
            self.page = Page::Chat;
        }
        if self.page == Page::Chat && self.overlay.is_none() {
            self.input.visible(true);
            self.input.focus();
        }
        cx.notify();
    }

    pub fn prompt(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        self.finish_note();
        self.input.visible(false);
        self.selected = 0;
        self.menu_scroll.scroll_to_item(0);
        let mut value = String::new();
        let editable = matches!(&overlay, Overlay::Search | Overlay::Field(..));
        if let Overlay::Field(key, secret) = &overlay {
            value = self.field_value(key);
            self.edit.password(*secret);
        }
        self.overlay = Some(overlay);
        editor::set_text(self.edit.hwnd, &value);
        self.edit.visible(editable);
        if editable {
            self.edit.focus();
            self.edit.select_all();
        }
        cx.notify();
    }

    pub fn accept_field(&mut self, cx: &mut Context<Self>) {
        if editor::composing(self.edit.hwnd) {
            return;
        }
        if let Some(Overlay::Field(key, _)) = &self.overlay {
            self.fields.insert(key.clone(), editor::text(self.edit.hwnd));
        }
        self.close(cx);
    }

    pub fn key(&mut self, key: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_note.is_some() && matches!(key, 13 | 27) {
            self.finish_note();
            if self.page == Page::Chat {
                self.input.visible(true);
                self.input.focus();
            }
            cx.notify();
            return;
        }
        match key {
            27 => self.close(cx),
            75 if self.overlay.is_none() && self.page != Page::Settings => {
                self.prompt(Overlay::Search, cx)
            }
            13 if matches!(self.overlay, Some(Overlay::Field(..))) => self.accept_field(cx),
            13 | 38 | 40 if matches!(self.overlay, Some(Overlay::Search)) => {
                let items = self.choices();
                let count = items.len();
                if count == 0 {
                    return;
                }
                if key == 13 {
                    if let Some(item) = items.get(self.selected) {
                        self.execute(item.4.clone(), false, window, cx);
                    }
                } else {
                    self.selected = (self.selected + if key == 38 { count - 1 } else { 1 }) % count;
                    self.menu_scroll.scroll_to_item(self.selected);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    pub fn execute(&mut self, cmd: Command, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        self.dismiss();
        self.status.clear();
        match cmd {
            Settings(tab) => self.open_settings(tab, cx),
            Theme => self.toggle_theme(cx),
            Refresh => {
                self.request("config", "GET", "/api/config", Value::Null);
                self.reload(cx);
            }
            Quit if !confirmed => self.prompt(
                Overlay::Confirm("停止本机后台？所有未发送的草稿将丢失。".into(), Quit),
                cx,
            ),
            Quit => {
                if client::desktop()
                    .and_then(|mut c| c.arg("--quit").spawn().map_err(|e| e.to_string()))
                    .is_ok()
                {
                    window.remove_window();
                } else {
                    self.status = "未能启动退出命令".into();
                }
            }
            Task(id, action, attempt) => {
                self.request(
                    "control",
                    "POST",
                    &path("tasks", &id, "control"),
                    json!({"action": action, "attemptId": attempt}),
                );
            }
            Decide(id, decision) => {
                let Some(_) = self.approvals.get(&id).filter(|a| a.status == "pending") else {
                    self.status = "审批状态已变化，请刷新".into();
                    return cx.notify();
                };
                let note = self
                    .approval_notes
                    .get(&id)
                    .map(|note| note.trim())
                    .unwrap_or_default();
                let mut body = json!({"decision": decision});
                if !note.is_empty() {
                    body["note"] = json!(note);
                }
                self.request("decision", "POST", &path("approvals", &id, "decision"), body);
            }
        }
        if self.page == Page::Chat && self.overlay.is_none() {
            self.input.visible(true);
            self.input.focus();
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme = crate::view::Theme::new(!self.theme.dark());
        if self.theme.save().is_err() {
            self.status = "本次已切换，未能储存主题偏好".into();
        }
        cx.notify()
    }
}

impl crate::feed::Task {
    pub fn label(&self) -> &str {
        match self.status.as_str() {
            "queued" => "排队中",
            "running" => "执行中",
            "waiting_input" => "待回答",
            "waiting_approval" => "待审批",
            "paused" => "已暂停",
            "completed" => "已完成",
            "cancelled" => "已取消",
            "failed" => "失败",
            other => other,
        }
    }
}
