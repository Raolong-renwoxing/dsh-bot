#![windows_subsystem = "windows"]

mod bench;
#[path = "../../native-common/client.rs"]
mod client;
#[path = "../../native-common/editor.rs"]
mod editor;
mod feed;
mod history;
mod workspaces;
mod input;
#[path = "../../native-common/instance.rs"]
mod instance;
#[path = "../../native-common/snapshot.rs"]
mod snapshot;
#[path = "../../native-common/probe.rs"]
mod probe;
mod scrollbar;
mod view;
mod api;
mod actions;
mod pages;
mod settings;
mod prose;
mod selection;
use view::Theme;
use serde_json::Value;
use actions::{Overlay,Command};
#[derive(PartialEq,Clone,Copy,Debug)]
pub enum Page { Chat, Today, Routines, Settings }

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


use feed::{Approval, Connection, Cursor, Event, Frame, Task};
use gpui::{
    App, Bounds, Context, ListAlignment, ListState, Window, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use std::{collections::HashMap, rc::Rc, thread};

struct Chat {
    input: Rc<input::Input>,
    session: String,
    pending: std::path::PathBuf,
    drafts: HashMap<String, String>,
    draft_versions: HashMap<String, u64>,
    snapshot_link: std::sync::Arc<std::sync::Mutex<Option<snapshot::Link>>>,
    closing: bool,
    explicit_session: bool,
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
    send_states: HashMap<String, SendState>,
    status: String,
    generation: usize,
    tx: async_channel::Sender<Event>,
    connection: Connection,
    measured: bool,
    theme:Theme,
    page:Page,
    prev:Page,
    drawer:bool,
    overlay:Option<Overlay>,
    settings:settings::Settings,
    fields:HashMap<String,String>,
    edit:Rc<input::Input>,
    focus:gpui::FocusHandle,
    selected:usize,
    menu_scroll:gpui::ScrollHandle,
    busy:bool,
    health:Value,
    config:Value,
    bridge:Value,
    sessions:Vec<Value>,
    session_request:u64,
    routines:Vec<Value>,
    activities:Vec<Value>,
    workspace:String,
    collapsed:std::collections::HashSet<String>,
    expanded:std::collections::HashSet<String>,
    tab:&'static str,
    detail:String,
    detail_tag:String,
    detail_loading:bool,
    detail_error:String,
    detail_messages:Vec<(String,String,Vec<history::Block>)>,
    options:Value,
    catalog:Value,
    failures:u32,
}

impl Chat {
    fn new(window: &mut Window, cx: &mut Context<Self>, initial: String, pending: std::path::PathBuf) -> Self {
        bench::stage("window");
        let (tx, rx) = async_channel::bounded(32);
        // Drop any wake-up left by a previous run, then forward future
        // wake-ups (tray/notification launches of a second process) here.
        instance::clear_pending(&pending);
        {
            let poll_tx = tx.clone();
            let poll_path = pending.clone();
            thread::spawn(move || loop {
                thread::sleep(std::time::Duration::from_millis(500));
                if let Some(id) = instance::read_pending(&poll_path) {
                    if poll_tx.send_blocking(Event::OpenSession(id)).is_err() {
                        break;
                    }
                }
            });
        }
        // Attach to the resident for the cross-process draft snapshot in
        // the background; the Restore event arrives once the backend is up.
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
        let input = input::Input::new(window, tx.clone(),false);
        let edit=input::Input::new(window,tx.clone(),true);
        edit.visible(false);
        let focus=cx.focus_handle();
        window.focus(&focus,cx);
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
        let explicit_session = instance::valid_session(&initial);
        let session = if explicit_session { initial } else { "chaobot".to_string() };
        let list=ListState::new(0,ListAlignment::Top,px(180.));list.set_follow_mode(gpui::FollowMode::Tail);
        Self {
            connection: Connection::open(session.clone(), 1, tx.clone()),
            input,session,pending,edit,focus,
            theme:Theme::load(window),page:Page::Chat,prev:Page::Chat,drawer:false,overlay:None,settings:Default::default(),
            selected:0,menu_scroll:Default::default(),fields:Default::default(),busy:false,health:Value::Null,config:Value::Null,bridge:Value::Null,sessions:vec![],session_request:0,routines:vec![],activities:vec![],
            workspace:String::new(),collapsed:Default::default(),expanded:Default::default(),tab:"对话",detail:String::new(),detail_tag:String::new(),detail_loading:false,detail_error:String::new(),detail_messages:Vec::new(),options:Value::Null,catalog:Value::Null,failures:0,
            tx,
            snapshot_link,
            closing: false,
            explicit_session,
            draft_versions: HashMap::new(),
            drafts: HashMap::new(),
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
            send_states: HashMap::new(),
            generation: 1,
            measured: false,
            status: "正在连接本机后台…".into(),
        }
    }

    fn switch(&mut self, id: String, cx: &mut Context<Self>) {
        if self.sending || editor::composing(self.input.hwnd) {
            return;
        }
        if id != self.session {
            let text = editor::text(self.input.hwnd);
            if !text.is_empty() {
                self.drafts.insert(self.session.clone(), text);
                *self.draft_versions.entry(self.session.clone()).or_default() += 1;
            }
            editor::set_text(
                self.input.hwnd,
                &self.drafts.remove(&id).unwrap_or_default(),
            );
            self.session = id;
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
        self.connection = Connection::open(self.session.clone(), self.generation, self.tx.clone());
        self.input.focus();
        cx.notify();
    }

    fn snapshot_value(&mut self) -> Value {
        let mut drafts: HashMap<String, snapshot::Draft> = self
            .drafts
            .iter()
            .map(|(id, text)| {
                (
                    id.clone(),
                    snapshot::Draft {
                        text: text.clone(),
                        version: *self.draft_versions.get(id).unwrap_or(&0),
                    },
                )
            })
            .collect();
        let current = editor::text(self.input.hwnd);
        if !current.is_empty() || drafts.contains_key(&self.session) {
            let version = self.draft_versions.entry(self.session.clone()).or_default();
            *version += 1;
            let version = *version;
            drafts.insert(
                self.session.clone(),
                snapshot::Draft { text: current, version },
            );
        }
        serde_json::to_value(snapshot::Snapshot {
            session_id: self.session.clone(),
            drafts,
        })
        .unwrap_or(Value::Null)
    }

    /// Save the draft snapshot through the resident pipe, then close. The
    /// window-close callback and the custom X button both funnel here; a
    /// timer guarantees the close even if the resident never answers.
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
        let (session, generation, tx) = (self.session.clone(), self.generation, self.tx.clone());
        thread::spawn(move || {
            let result = feed::older(&session, &cursor);
            let _ = tx.send_blocking(Event::Older(generation, cursor, result));
        });
        cx.notify();
    }

    pub fn send_state(&self) -> SendState {
        self.send_states
            .get(&self.session)
            .cloned()
            .unwrap_or_default()
    }

    fn apply(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Frame(seq, frame) if seq == self.generation => match frame {
                Frame::ExecutionSnapshot {
                    tasks, routines,activities,
                    approvals,
                    mut messages,
                    mut history_cursors,
                } => {
                    self.tasks=tasks;
                    self.approvals=approvals;
                    self.routines=routines;
                    self.activities=activities;
                    if self.config.is_null(){self.request("config","GET","/api/config",Value::Null);}
                    self.failures=0;
                    self.cursor = history_cursors.remove(&self.session);
                    let expanded = probe::enabled() && bench::flag("CHAOBOT_LONG");
                    self.selection.clear();
                    self.messages.reset(
                        messages.remove(&self.session).unwrap_or_default(),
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
                    if self.gap || message.session_id!=self.session {
                        return;
                    }
                    self.selection.clear();
                    let bottom=self.messages.at_bottom(&self.list);
                    let len = self.messages.len();
                    // Never evict the row being read or grow an unbounded unseen tail.
                    if !bottom && len >= 100 {
                        self.messages.stream("","",true,&self.list);
                        self.gap = true;
                        return cx.notify();
                    }
                    self.arrival = bottom.then(|| (message.id.clone(), std::time::Instant::now()));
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
                Frame::MessageDelta{session_id,turn_id,delta,done}=>{
                    if session_id==self.session && !self.gap{
                        self.selection.clear();
                        self.messages.stream(&turn_id,&delta,done,&self.list);
                    }
                }
                Frame::HealthUpdate{health}=>self.health=health,
                Frame::DshBridgeUpdate{dsh_bridge}=>{
                    let connected=dsh_bridge["connected"]==true;
                    let changed = self.bridge["connected"]!=true
                        || self.bridge["archivedSessionIds"]!=dsh_bridge["archivedSessionIds"]
                        || self.bridge["workspaces"]!=dsh_bridge["workspaces"];
                    self.bridge=dsh_bridge;
                    if !connected {
                        self.session_request+=1;
                        self.sessions.clear();
                    } else if changed || self.sessions.is_empty() {
                        self.refresh_sessions();
                    }
                }
                Frame::RoutineUpdated{routine}=>{
                    self.routines.retain(|r|r["id"]!=routine["id"]);self.routines.insert(0,routine);
                }
                Frame::ActivityAdded{activity}=>{
                    self.activities.insert(0,activity);self.activities.truncate(100);
                }
                Frame::Alert{title,message}=>self.status=format!("{title} · {message}"),
                Frame::ApprovalRequested{approval}|Frame::ApprovalResolved{approval}=>{
                    self.messages.refresh_approval(&approval.id,&self.list);
                    self.approvals.insert(approval.id.clone(),approval);
                }
                Frame::TaskUpdated{task}=>{
                    let reload=task.id==self.session && self.tab=="变更";
                    let id=task.id.clone();
                    let rechecked=self.tasks.iter().find(|old|old.id==task.id).is_some_and(|old|old.status!="completed")
                        && task.status=="completed";
                    self.tasks.retain(|t|t.id!=task.id);self.tasks.insert(0,task);
                    if reload{self.load_detail("变更",&id,cx);}
                    // Recheck success replaces the old review notice on the backend;
                    // reload so the verified answer is not appended below the stale error.
                    if rechecked && id==self.session { self.switch(self.session.clone(),cx); }
                }
                Frame::Ignore => return,
            },
            Event::Failed(seq, error) if seq == self.generation => {
                self.connected = false;
                self.messages.stream("","",true,&self.list);
                self.status=error;
                if !probe::enabled(){
                    let tx=self.tx.clone();let secs=1<<self.failures.min(3);self.failures+=1;
                    cx.spawn(async move |_,cx|{
                        cx.background_executor().timer(std::time::Duration::from_secs(secs)).await;
                        let _=tx.send(Event::Reconnect(seq)).await;
                    }).detach();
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
                for (id, draft) in &snapshot.drafts {
                    self.draft_versions.insert(id.clone(), draft.version);
                    if *id == self.session {
                        self.drafts
                            .entry(id.clone())
                            .or_insert_with(|| draft.text.clone());
                        if editor::text(self.input.hwnd).is_empty() && !draft.text.is_empty() {
                            editor::set_text(self.input.hwnd, &draft.text);
                        }
                    } else {
                        self.drafts
                            .entry(id.clone())
                            .or_insert_with(|| draft.text.clone());
                    }
                }
                if restored.tray_unavailable
                    && (self.status.is_empty() || self.status == "正在连接本机后台…")
                {
                    self.status = "托盘暂不可用，关窗后后台仍会运行".into();
                }
                // An explicit --session launch (tray/notification wake-up)
                // wins over whatever session the snapshot remembers.
                if !self.explicit_session && instance::valid_session(&snapshot.session_id)
                    && snapshot.session_id != self.session
                {
                    self.navigate(&snapshot.session_id, "", cx);
                }
            }
            Event::CloseAfterSave => {
                window.remove_window();
                return;
            }
            Event::OpenSession(id) => {
                // Wake-up from tray/notification: switch only when the editor
                // is idle; while sending/composing the poll thread retries.
                if !instance::valid_session(&id) || id == self.session {
                    instance::clear_pending(&self.pending);
                    return;
                }
                self.navigate(&id, "", cx);
                if self.session == id {
                    instance::clear_pending(&self.pending);
                }
            }
            Event::Submit => return self.submit(cx),
            Event::Key(key)=>self.key(key,window,cx),
            Event::Edited=>{
                if matches!(self.overlay,Some(Overlay::Search)){self.selected=0; self.menu_scroll.scroll_to_item(0);}
                let has_text = !editor::text(self.input.hwnd).is_empty();
                if has_text && matches!(
                    self.send_states.get(&self.session),
                    Some(SendState::Received(_)|SendState::Started(_)|SendState::Blocked(_))
                ) {
                    self.send_states.insert(self.session.clone(), SendState::Idle);
                }
            }
            Event::Response(tag,write,result)=>{
                if write{self.busy=false;}
                self.response(&tag,result,cx)
            }
            Event::Reconnect(seq) if seq==self.generation && !self.connected=>{
                self.generation+=1;
                self.connection=Connection::open(self.session.clone(),self.generation,self.tx.clone());
            }
            Event::Receipt(id, result) if id == self.session => {
                self.expanded.remove("send-details");
                self.input.read_only(false);
                self.sending = false;
                match result {
                    Ok(result) if result["intercepted"] == true => {
                        editor::set_text(self.input.hwnd, "");
                        self.status.clear();
                        let label = result["message"]
                            .as_str()
                            .map(str::trim)
                            .filter(|text| !text.is_empty())
                            .unwrap_or("触发高风险保护规则，请在审批卡片确认")
                            .to_string();
                        self.send_states.insert(id, SendState::Blocked(label));
                    }
                    Ok(result) => {
                        editor::set_text(self.input.hwnd, "");
                        self.status.clear();
                        self.list.scroll_to_end();
                        let task_id = result["task"]["id"]
                            .as_str()
                            .or_else(|| result["id"].as_str())
                            .filter(|task_id| !task_id.is_empty());
                        if let Some(task_id) = task_id {
                            let label = result["message"]
                                .as_str()
                                .map(str::trim)
                                .filter(|text| !text.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| format!("已接单 · {task_id}"));
                            let started = SendState::Started(label);
                            self.send_states.insert(id.clone(), started.clone());
                            self.send_states.insert(task_id.to_string(), started);
                            if id != "chaobot" {
                                self.navigate(task_id, "", cx);
                            }
                        } else {
                            let label = result["message"]
                                .as_str()
                                .map(str::trim)
                                .filter(|text| !text.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    if id == "chaobot" {
                                        "消息已收".to_string()
                                    } else {
                                        "已续接当前会话".to_string()
                                    }
                                });
                            self.send_states
                                .insert(id, SendState::Received(label));
                        }
                    }
                    Err(error) => {
                        let state = if api::receipt_is_unknown(&error) {
                            SendState::Unknown(error)
                        } else {
                            SendState::Rejected(error)
                        };
                        self.status.clear();
                        self.send_states.insert(id, state);
                    }
                }
                if self.overlay.is_none()&&self.page==Page::Chat { self.input.focus(); }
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
    let initial = instance::session_target().unwrap_or_default();
    let pending = instance.pending_path();
    let instance = Rc::new(instance);
    let active = instance.clone();
    gpui_platform::application().with_assets(view::Assets).run(move |cx: &mut App| {
        bench::stage("app");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let dimensions = if !probe::enabled() || bench::flag("CHAOBOT_LARGE") {
            size(px(1320.), px(840.))
        } else {
            size(px(1040.), px(732.))
        };
        let bounds = Bounds::centered(None, dimensions, cx);
        let opts = WindowOptions {
            titlebar:None,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(420.), px(500.))),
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
            let entity = cx.new(|cx| Chat::new(window, cx, initial, pending));
            let closer = entity.clone();
            // OS close (Alt+F4/taskbar) must save the draft snapshot first;
            // request_close removes the window once the save lands.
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
