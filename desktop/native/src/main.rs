#![windows_subsystem = "windows"]

mod actions;
mod api;
mod bench;
#[path = "../../native-common/client.rs"]
mod client;
#[path = "../../native-common/editor.rs"]
mod editor;
mod feed;
mod history;
mod input;
#[path = "../../native-common/instance.rs"]
mod instance;
mod pages;
#[path = "../../native-common/probe.rs"]
mod probe;
mod prose;
mod scrollbar;
mod selection;
mod settings;
#[path = "../../native-common/snapshot.rs"]
mod snapshot;
mod view;

use actions::{Command, Overlay};
use feed::{Approval, Connection, Cursor, Event, Frame, Task};
use gpui::{
    App, Bounds, Context, ListAlignment, ListState, Window, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc, thread};
use view::Theme;

pub const MASTER_SESSION: &str = "chaobot";

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Page {
    Chat,
    Settings,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SendState {
    #[default]
    Idle,
    Sending,
    Received(String),
    Started(String),
    Blocked(String),
    Rejected(String),
    Unknown(String),
}

struct Chat {
    input: Rc<input::Input>,
    pending: std::path::PathBuf,
    draft: String,
    draft_version: u64,
    snapshot_link: std::sync::Arc<std::sync::Mutex<Option<snapshot::Link>>>,
    closing: bool,
    messages: history::History,
    selection: selection::Selection,
    gap: bool,
    tasks: Vec<Task>,
    approvals: HashMap<String, Approval>,
    approval_notes: HashMap<String, String>,
    editing_note: Option<String>,
    list: ListState,
    arrival: Option<(String, std::time::Instant)>,
    cursor: Option<Cursor>,
    loading: bool,
    connected: bool,
    sending: bool,
    send_state: SendState,
    status: String,
    generation: usize,
    tx: async_channel::Sender<Event>,
    connection: Connection,
    measured: bool,
    theme: Theme,
    page: Page,
    overlay: Option<Overlay>,
    settings: settings::Settings,
    fields: HashMap<String, String>,
    edit: Rc<input::Input>,
    focus: gpui::FocusHandle,
    selected: usize,
    menu_scroll: gpui::ScrollHandle,
    busy: bool,
    health: Value,
    config: Value,
    bridge: Value,
    expanded: std::collections::HashSet<String>,
    failures: u32,
}

impl Chat {
    fn new(window: &mut Window, cx: &mut Context<Self>, pending: std::path::PathBuf) -> Self {
        bench::stage("window");
        let (tx, rx) = async_channel::bounded(32);
        instance::clear_pending(&pending);
        let snapshot_link = std::sync::Arc::new(std::sync::Mutex::new(None));
        {
            let slot = snapshot_link.clone();
            let restore_tx = tx.clone();
            thread::spawn(move || {
                if let Some((link, restored)) = snapshot::connect_attach(
                    &snapshot::candidate_dirs(),
                    std::time::Duration::from_secs(10),
                ) {
                    *slot.lock().unwrap() = Some(link);
                    let _ = restore_tx.send_blocking(Event::Restore(restored));
                }
            });
        }
        let input = input::Input::new(window, tx.clone(), false);
        let edit = input::Input::new(window, tx.clone(), true);
        edit.visible(false);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        if bench::active() {
            let field = input.clone();
            window.on_next_frame(move |_, _| field.focus());
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update_in(cx, |chat, window, cx| chat.apply(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let list = ListState::new(0, ListAlignment::Top, px(180.));
        list.set_follow_mode(gpui::FollowMode::Tail);
        Self {
            connection: Connection::open(MASTER_SESSION.into(), 1, tx.clone()),
            input,
            pending,
            edit,
            focus,
            theme: Theme::load(window),
            page: Page::Chat,
            overlay: None,
            settings: Default::default(),
            selected: 0,
            menu_scroll: Default::default(),
            fields: Default::default(),
            busy: false,
            health: Value::Null,
            config: Value::Null,
            bridge: Value::Null,
            expanded: Default::default(),
            failures: 0,
            tx,
            snapshot_link,
            closing: false,
            draft: String::new(),
            draft_version: 0,
            messages: history::History::default(),
            selection: selection::Selection::default(),
            tasks: Vec::new(),
            approvals: HashMap::new(),
            approval_notes: HashMap::new(),
            editing_note: None,
            gap: false,
            list,
            arrival: None,
            cursor: None,
            loading: false,
            connected: false,
            sending: false,
            send_state: SendState::Idle,
            generation: 1,
            measured: false,
            status: "正在连接本机后台…".into(),
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.sending || editor::composing(self.input.hwnd) {
            return;
        }
        self.generation += 1;
        self.connected = false;
        self.loading = false;
        self.selection.clear();
        self.messages = history::History::default();
        self.gap = false;
        self.list.reset(0);
        self.arrival = None;
        self.cursor = None;
        self.status = "正在同步…".into();
        self.connection =
            Connection::open(MASTER_SESSION.into(), self.generation, self.tx.clone());
        self.input.focus();
        cx.notify();
    }

    fn snapshot_value(&mut self) -> Value {
        let mut drafts = HashMap::new();
        let current = editor::text(self.input.hwnd);
        if !current.is_empty() || !self.draft.is_empty() {
            self.draft_version += 1;
            self.draft = current.clone();
            drafts.insert(
                MASTER_SESSION.to_string(),
                snapshot::Draft {
                    text: current,
                    version: self.draft_version,
                },
            );
        }
        serde_json::to_value(snapshot::Snapshot {
            session_id: MASTER_SESSION.to_string(),
            drafts,
        })
        .unwrap_or(Value::Null)
    }

    pub fn request_close(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        let value = self.snapshot_value();
        let slot = self.snapshot_link.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            snapshot::save_snapshot(&slot, &value);
            let _ = tx.send_blocking(Event::CloseAfterSave);
        });
        let timer_tx = self.tx.clone();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = timer_tx.send(Event::CloseAfterSave).await;
        })
        .detach();
    }

    fn earlier(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.connected {
            return;
        }
        let Some(cursor) = self.cursor.clone() else {
            return;
        };
        self.loading = true;
        let (generation, tx) = (self.generation, self.tx.clone());
        thread::spawn(move || {
            let result = feed::older(MASTER_SESSION, &cursor);
            let _ = tx.send_blocking(Event::Older(generation, cursor, result));
        });
        cx.notify();
    }

    fn apply(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Frame(seq, frame) if seq == self.generation => match frame {
                Frame::ExecutionSnapshot {
                    tasks,
                    approvals,
                    mut messages,
                    mut history_cursors,
                } => {
                    self.tasks = tasks;
                    self.approvals = approvals;
                    if self.config.is_null() {
                        self.request("config", "GET", "/api/config", Value::Null);
                    }
                    self.failures = 0;
                    self.cursor = history_cursors.remove(MASTER_SESSION);
                    let expanded = probe::enabled() && bench::flag("CHAOBOT_LONG");
                    self.selection.clear();
                    self.messages.reset(
                        messages.remove(MASTER_SESSION).unwrap_or_default(),
                        expanded,
                        &self.list,
                    );
                    self.list.set_follow_mode(gpui::FollowMode::Tail);
                    self.connected = true;
                    self.status.clear();
                    if probe::enabled() && !self.measured {
                        self.measured = true;
                        bench::measure(window, cx);
                    }
                }
                Frame::MessageAdded { message } => {
                    if self.gap || message.session_id != MASTER_SESSION {
                        return;
                    }
                    self.selection.clear();
                    let bottom = self.messages.at_bottom(&self.list);
                    let len = self.messages.len();
                    if !bottom && len >= 100 {
                        self.messages.stream("", "", true, &self.list);
                        self.gap = true;
                        return cx.notify();
                    }
                    self.arrival =
                        bottom.then(|| (message.id.clone(), std::time::Instant::now()));
                    self.messages.append(message, &self.list);
                    if self.messages.len() > 100 && bottom {
                        let removed = self.messages.len() - 50;
                        self.messages.discard(removed, &self.list);
                        self.cursor = Some(Cursor {
                            offset: self.cursor.as_ref().map_or(0, |c| c.offset) + removed,
                            before_id: self.messages.first_id(),
                        });
                    }
                    if bottom {
                        self.list.scroll_to_end();
                    }
                }
                Frame::MessageDelta {
                    session_id,
                    turn_id,
                    delta,
                    done,
                } => {
                    if session_id == MASTER_SESSION && !self.gap {
                        self.selection.clear();
                        self.messages.stream(&turn_id, &delta, done, &self.list);
                    }
                }
                Frame::HealthUpdate { health } => self.health = health,
                Frame::DshBridgeUpdate { dsh_bridge } => self.bridge = dsh_bridge,
                Frame::Alert { title, message } => self.status = format!("{title} · {message}"),
                Frame::ApprovalRequested { approval } | Frame::ApprovalResolved { approval } => {
                    self.messages.refresh_approval(&approval.id, &self.list);
                    self.approvals.insert(approval.id.clone(), approval);
                }
                Frame::TaskUpdated { task } => {
                    self.tasks.retain(|t| t.id != task.id);
                    self.tasks.insert(0, task);
                }
                Frame::Ignore => return,
            },
            Event::Failed(seq, error) if seq == self.generation => {
                self.connected = false;
                self.messages.stream("", "", true, &self.list);
                self.status = error;
                if !probe::enabled() {
                    let tx = self.tx.clone();
                    let secs = 1 << self.failures.min(3);
                    self.failures += 1;
                    cx.spawn(async move |_, cx| {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(secs))
                            .await;
                        let _ = tx.send(Event::Reconnect(seq)).await;
                    })
                    .detach();
                }
                if probe::enabled() {
                    eprintln!("{}", self.status);
                    window.remove_window();
                }
            }
            Event::Older(seq, cursor, page) if seq == self.generation => {
                self.loading = false;
                if self.cursor.as_ref() != Some(&cursor) {
                    return cx.notify();
                }
                match page {
                    Ok(page) => {
                        self.cursor = page.cursor;
                        self.messages.prepend(page.messages, &self.list);
                    }
                    Err(error) => self.status = error,
                }
            }
            Event::Restore(restored) => {
                let snapshot = restored.snapshot;
                if let Some(draft) = snapshot.drafts.get(MASTER_SESSION) {
                    self.draft_version = draft.version;
                    self.draft = draft.text.clone();
                    if editor::text(self.input.hwnd).is_empty() && !draft.text.is_empty() {
                        editor::set_text(self.input.hwnd, &draft.text);
                    }
                }
                if restored.tray_unavailable
                    && (self.status.is_empty() || self.status == "正在连接本机后台…")
                {
                    self.status = "托盘暂不可用，关窗后后台仍会运行".into();
                }
            }
            Event::CloseAfterSave => {
                window.remove_window();
                return;
            }
            Event::Submit => return self.submit(cx),
            Event::Key(key) => self.key(key, window, cx),
            Event::Edited => {
                if matches!(self.overlay, Some(Overlay::Search)) {
                    self.selected = 0;
                    self.menu_scroll.scroll_to_item(0);
                }
                let has_text = !editor::text(self.input.hwnd).is_empty();
                if has_text
                    && matches!(
                        self.send_state,
                        SendState::Received(_) | SendState::Started(_) | SendState::Blocked(_)
                    )
                {
                    self.send_state = SendState::Idle;
                }
            }
            Event::Response(tag, write, result) => {
                if write {
                    self.busy = false;
                }
                self.response(&tag, result, cx)
            }
            Event::Reconnect(seq) if seq == self.generation && !self.connected => {
                self.generation += 1;
                self.connection =
                    Connection::open(MASTER_SESSION.into(), self.generation, self.tx.clone());
            }
            Event::Receipt(id, result) if id == MASTER_SESSION => {
                self.expanded.remove("send-details");
                self.input.read_only(false);
                self.sending = false;
                match result {
                    Ok(result) if result["intercepted"] == true => {
                        editor::set_text(self.input.hwnd, "");
                        self.draft.clear();
                        self.status.clear();
                        let label = result["message"]
                            .as_str()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .unwrap_or("触发高风险保护规则，请在审批卡片确认")
                            .to_string();
                        self.send_state = SendState::Blocked(label);
                    }
                    Ok(_) => {
                        editor::set_text(self.input.hwnd, "");
                        self.draft.clear();
                        self.status.clear();
                        self.list.scroll_to_end();
                        self.send_state = SendState::Received("消息已收".to_string());
                    }
                    Err(error) => {
                        self.send_state = if api::receipt_is_unknown(&error) {
                            SendState::Unknown(error)
                        } else {
                            SendState::Rejected(error)
                        };
                        self.status.clear();
                    }
                }
                if self.overlay.is_none() && self.page == Page::Chat {
                    self.input.focus();
                }
            }
            _ => return,
        }
        cx.notify();
    }
}

fn main() {
    match std::env::args_os().nth(1).as_deref().and_then(|s| s.to_str()) {
        Some("--chat-window") => run_chat(),
        Some("--quick-window") => chaobot_quick::run(),
        _ => chaobot_desktop_lib::run(),
    }
}

fn run_chat() {
    bench::stage("entry");
    let Some(instance) = instance::Instance::acquire() else {
        return;
    };
    let pending = instance.pending_path();
    instance::clear_pending(&pending);
    let instance = Rc::new(instance);
    let active = instance.clone();
    gpui_platform::application()
        .with_assets(view::Assets)
        .run(move |cx: &mut App| {
            bench::stage("app");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let dimensions = if !probe::enabled() || bench::flag("CHAOBOT_LARGE") {
                size(px(520.), px(780.))
            } else {
                size(px(480.), px(720.))
            };
            let bounds = Bounds::centered(None, dimensions, cx);
            let opts = WindowOptions {
                titlebar: None,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(380.), px(500.))),
                focus: bench::active(),
                ..Default::default()
            };
            cx.open_window(opts, move |window, cx| {
                window.set_window_title("ChaoBot");
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let RawWindowHandle::Win32(handle) =
                    HasWindowHandle::window_handle(window).unwrap().as_raw()
                {
                    active.register(handle.hwnd.get() as _);
                }
                let entity = cx.new(|cx| Chat::new(window, cx, pending));
                let closer = entity.clone();
                window.on_window_should_close(cx, move |window, app| {
                    let _ = closer.update(app, |this, cx| this.request_close(window, cx));
                    false
                });
                entity
            })
            .detach_and_log_err(cx);
            if bench::active() {
                cx.activate(true);
            }
        });
}
