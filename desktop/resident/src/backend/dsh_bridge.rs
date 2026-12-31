use super::models::TaskStatus;
use super::question_form::QuestionForm;
use super::questions::{EventKey, Route};
use axum::extract::ws::{Message as AxumWsMsg, WebSocket};
use chrono::DateTime;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DshWorkspaceInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    session_ids: Vec<String>,
    #[serde(default, skip_serializing)]
    archived: bool,
}

impl DshWorkspaceInfo {
    pub(super) fn owner<'a>(workspaces: &'a [Self], session_id: &str) -> Option<&'a str> {
        workspaces.iter().find(|w| w.session_ids.iter().any(|id| id == session_id))
            .map(|w| w.path.as_str())
    }

    pub fn from_path(id: String, name: String, path: String) -> Self {
        Self {
            id,
            name,
            path,
            session_ids: Vec::new(),
            archived: false,
        }
    }
}

#[derive(Default)]
struct WorkspaceCache {
    items: Vec<DshWorkspaceInfo>,
    archived: HashSet<String>,
    archived_workspaces: HashSet<String>,
}

impl WorkspaceCache {
    fn apply(&mut self, frame: &Value) {
        if frame["type"] == "baseline" {
            self.archived.clear();
            self.archived_workspaces.clear();
        }
        let baseline = matches!(frame["type"].as_str(), Some("baseline" | "replace") | None);
        if baseline || frame["type"] == "archived" {
            if let Some(arr) = frame["value"]["archivedSessionIds"]
                .as_array()
                .or_else(|| frame["archivedSessionIds"].as_array())
                .or_else(|| (frame["type"] == "archived").then(|| frame["value"]["sessionIds"].as_array().or_else(|| frame["sessionIds"].as_array())).flatten())
            {
                self.archived = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
            }
            if let Some(arr) = frame["value"]["archivedWorkspaceIds"]
                .as_array()
                .or_else(|| frame["archivedWorkspaceIds"].as_array())
            {
                self.archived_workspaces = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
            }
        }
        apply_workspace_follow_frame(&mut self.items, frame);
    }

    fn visible(&self) -> Vec<DshWorkspaceInfo> {
        self.items
            .iter()
            .filter(|w| !w.archived && !self.archived_workspaces.contains(&w.id))
            .cloned()
            .collect()
    }

    fn archived_ids(&self) -> HashSet<String> {
        let mut ids = self.archived.clone();
        for workspace in self
            .items
            .iter()
            .filter(|w| w.archived || self.archived_workspaces.contains(&w.id))
        {
            ids.extend(workspace.session_ids.iter().cloned());
        }
        ids
    }

    fn sessions(&self, rows: &Value) -> Vec<DshSessionSummary> {
        let mut archived = self.archived_ids();
        for row in activity::session_rows(rows).unwrap_or_default() {
            if is_archived(row) || is_archived(&row["projections"]["values"]) {
                if let Some(id) = session_id(row) {
                    archived.insert(id.to_owned());
                }
            }
        }
        let mut owners=HashMap::new();
        for ws in &self.items {
            for id in &ws.session_ids {
                if owners.insert(id.as_str(),&ws.path).is_some_and(|prev|!same_path(prev,&ws.path)){
                    // Contradictory membership cannot authorize a resume.
                    archived.insert(id.clone());
                }
            }
        }
        let mut sessions = parse_session_list(rows, usize::MAX);
        sessions.retain(|s| !archived.contains(&s.id)
            && !s.parent_session_id.as_ref().is_some_and(|id| archived.contains(id)));
        for session in &mut sessions {
            if let Some(&path) = owners.get(session.id.as_str()) {
                session.workspace_path = Some(path.clone());
                session.cwd.get_or_insert_with(|| path.clone());
            }
        }
        sessions
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DshSessionSummary {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub is_subagent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_mode: Option<bool>,
    #[serde(default)]
    pub plan_pending: bool,
}

impl DshSessionSummary {
    pub fn directory(&self) -> Option<&str> {
        self.workspace_path.as_deref().or(self.cwd.as_deref())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshBridgeStatus {
    pub connected: bool,
    pub state: String, // "connected" | "waiting" | "error"
    pub bridge_url: String,
    pub bridge_port: u16,
    pub has_token: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_home: Option<String>,
    pub dsh_home_detected: bool,
    pub plugin_path_hint: String,
    pub workspace_count: usize,
    pub workspaces: Vec<DshWorkspaceInfo>,
    #[serde(default)]
    pub archived_session_ids: Vec<String>,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum DshBridgeEvent {
    Connected {
        client_id: String,
        host_home: String,
    },
    Disconnected {
        reason: String,
    },
    WorkspacesChanged,
    StreamItem {
        stream_id: String,
        value: Value,
    },
    StreamEnded {
        stream_id: String,
        error: Option<String>,
    },
    Waterfall {
        event: String,
        key: EventKey,
        agent_id: String,
        request: Value,
    },
    CancelWaterfall {
        key: EventKey,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RemoteEventFrame {
    Ready {
        #[serde(rename = "clientId")]
        client_id: String,
        host: RemoteHostInfo,
    },
    Emit {
        #[allow(dead_code)]
        event: String,
        #[allow(dead_code)]
        #[serde(default)]
        args: Vec<Value>,
    },
    Waterfall {
        event: String,
        #[serde(rename = "eventId")]
        event_id: String,
        #[serde(rename = "agentId")]
        agent_id: String,
        #[serde(default)]
        request: Value,
    },
    Cancel {
        #[serde(rename = "eventId")]
        event_id: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
struct RemoteHostInfo {
    #[serde(default)]
    home: String,
}

pub(super) struct Connection {
    pub id: u64,
    pub home: String,
}

struct BridgeSession {
    ready: Arc<AtomicBool>,
    id: u64,
    client_id: Arc<RwLock<String>>,
    host_home: Arc<RwLock<String>>,
    tx: mpsc::UnboundedSender<String>,
    pending_rpcs: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>,
    stop_tx: Option<oneshot::Sender<()>>,
}

/// Reverse WebSocket bridge host for DeepSeek Harness Desktop (`dsh-bot-desktop-bridge` Cordis plugin).
/// Mirrors the `taimei` branch protocol so existing DSH Desktop bridge plugins connect seamlessly.
pub struct DshDesktopBridge {
    session: Arc<RwLock<Option<BridgeSession>>>,
    connected: Arc<AtomicBool>,
    events_tx: broadcast::Sender<DshBridgeEvent>,
    stream_seq: AtomicU64,
    bridge_seq: AtomicU64,
    follow_streams: Arc<Mutex<HashMap<String, String>>>,
    active_turns: Mutex<HashSet<String>>,
    workspaces_cache: Arc<RwLock<WorkspaceCache>>,
    last_error: Arc<RwLock<Option<String>>>,
    watchdog_ms: AtomicU64,
    cancel_timeout_ms: AtomicU64,
}

impl DshDesktopBridge {
    pub fn new() -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(512);
        Arc::new(Self {
            session: Arc::new(RwLock::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
            events_tx,
            stream_seq: AtomicU64::new(1),
            bridge_seq: AtomicU64::new(1),
            follow_streams: Arc::new(Mutex::new(HashMap::new())),
            active_turns: Mutex::new(HashSet::new()),
            workspaces_cache: Arc::new(RwLock::new(WorkspaceCache::default())),
            last_error: Arc::new(RwLock::new(None)),
            watchdog_ms: AtomicU64::new(15_000),
            cancel_timeout_ms: AtomicU64::new(5_000),
        })
    }

    #[cfg(test)]
    pub(super) fn set_watchdog_ms(&self, ms: u64) {
        self.watchdog_ms.store(ms.max(10), Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn set_cancel_timeout_ms(&self, ms: u64) {
        self.cancel_timeout_ms.store(ms.max(10), Ordering::Relaxed);
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DshBridgeEvent> {
        self.events_tx.subscribe()
    }

    pub async fn connection_info(&self) -> Option<(String, String)> {
        let guard = self.session.read().await;
        let b = guard.as_ref()?;
        let cid = b.client_id.read().await.clone();
        let home = b.host_home.read().await.clone();
        Some((cid, home))
    }

    pub async fn workspaces_snapshot(&self) -> Vec<DshWorkspaceInfo> {
        self.workspaces_cache.read().await.visible()
    }

    pub async fn archived_session_ids(&self) -> HashSet<String> {
        self.workspaces_cache.read().await.archived_ids()
    }

    pub async fn status_snapshot(&self, bridge_port: u16, has_token: bool) -> DshBridgeStatus {
        let connected = self.is_connected();
        let info = self.connection_info().await;
        let (workspaces, mut archived_session_ids) = {
            let cache = self.workspaces_cache.read().await;
            (cache.visible(), cache.archived_ids().into_iter().collect::<Vec<_>>())
        };
        archived_session_ids.sort_unstable();
        let last_error = self.last_error.read().await.clone();
        let dsh_home = resolve_dsh_home();
        let dsh_home_detected = dsh_home.exists();

        let (state, detail) = if connected {
            let home_str = info
                .as_ref()
                .map(|(_, h)| h.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("本机");
            (
                "connected".to_string(),
                format!("已桥接 DSH 桌面端（{} · {} 个工作区）", home_str, workspaces.len()),
            )
        } else if last_error.is_some() {
            (
                "error".to_string(),
                format!(
                    "DSH 桌面端桥接断开，等待插件重连 (ws://127.0.0.1:{bridge_port}/bridge)"
                ),
            )
        } else {
            (
                "waiting".to_string(),
                format!("等待 DSH 桌面端桥接插件连入 (127.0.0.1:{bridge_port}/bridge)"),
            )
        };

        DshBridgeStatus {
            connected,
            state,
            bridge_url: format!("ws://127.0.0.1:{bridge_port}/bridge"),
            bridge_port,
            has_token,
            client_id: info.as_ref().map(|(c, _)| c.clone()),
            host_home: info.map(|(_, h)| h),
            dsh_home_detected,
            plugin_path_hint: resolve_bridge_plugin_path_hint(),
            workspace_count: workspaces.len(),
            workspaces,
            archived_session_ids,
            detail,
            last_error,
        }
    }

    pub async fn disconnect(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.follow_streams.lock().unwrap().clear();
        if let Some(mut b) = self.session.write().await.take() {
            let _ = self.events_tx.send(DshBridgeEvent::Disconnected {
                reason: "桥接已关闭或被替换".into(),
            });
            if let Some(stop) = b.stop_tx.take() {
                let _ = stop.send(());
            }
            let mut pending = b.pending_rpcs.lock().unwrap();
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err("DSH 桌面端桥接连接已断开".to_string()));
            }
        }
    }

    /// Attach a reverse WebSocket opened by the `dsh-bot-desktop-bridge` Cordis plugin.
    pub async fn attach_bridge(
        self: &Arc<Self>,
        socket: WebSocket,
    ) -> Result<(String, String), String> {
        self.disconnect().await;
        *self.last_error.write().await = None;
        *self.workspaces_cache.write().await=WorkspaceCache::default();

        let bridge_id = self.bridge_seq.fetch_add(1, Ordering::Relaxed);
        let default_home = resolve_dsh_home().to_string_lossy().to_string();
        let client_id = Arc::new(RwLock::new("desktop-bridge".to_string()));
        let host_home = Arc::new(RwLock::new(default_home.clone()));
        let ready = Arc::new(AtomicBool::new(false));
        let pending_rpcs: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        let (hello_tx, hello_rx) = oneshot::channel::<(String, String)>();
        let hello_tx = Arc::new(Mutex::new(Some(hello_tx)));

        *self.session.write().await = Some(BridgeSession {
            id: bridge_id,
            ready: ready.clone(),
            client_id: client_id.clone(),
            host_home: host_home.clone(),
            tx: out_tx,
            pending_rpcs: pending_rpcs.clone(),
            stop_tx: Some(stop_tx),
        });
        self.connected.store(true, Ordering::SeqCst);

        let (mut ws_tx, mut ws_rx) = socket.split();
        let me = Arc::clone(self);
        let cid_arc = client_id.clone();
        let home_arc = host_home.clone();
        let pending_arc = pending_rpcs.clone();
        let hello_arc = hello_tx.clone();

        tokio::spawn(async move {
            let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
            ping_interval.tick().await;
            let mut home_explicit = false;
            let disconnect_reason: String;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = ws_tx.close().await;
                        return;
                    }
                    _ = ping_interval.tick() => {
                        let ping_json = json!({ "type": "ping" }).to_string();
                        if let Err(err) = ws_tx.send(AxumWsMsg::Text(ping_json.into())).await {
                            disconnect_reason = format!("bridge ping error: {err}");
                            break;
                        }
                    }
                    Some(out) = out_rx.recv() => {
                        if let Err(err) = ws_tx.send(AxumWsMsg::Text(out.into())).await {
                            disconnect_reason = format!("bridge write error: {err}");
                            break;
                        }
                    }
                    incoming = ws_rx.next() => {
                        match incoming {
                            Some(Ok(AxumWsMsg::Text(text))) => {
                                let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else {
                                    continue;
                                };
                                match frame["type"].as_str().unwrap_or("") {
                                    "hello" => {
                                        let cid = frame["clientId"]
                                            .as_str()
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or("desktop-bridge")
                                            .to_string();
                                        let home = if home_explicit {
                                            home_arc.read().await.clone()
                                        } else if let Some(explicit) = frame["hostHome"]
                                            .as_str()
                                            .filter(|s| !s.trim().is_empty())
                                        {
                                            home_explicit = true;
                                            let next = explicit.to_string();
                                            *home_arc.write().await = next.clone();
                                            next
                                        } else {
                                            default_home.clone()
                                        };
                                        *cid_arc.write().await = cid.clone();
                                        ready.store(true, Ordering::Release);
                                        let _ = me.events_tx.send(DshBridgeEvent::Connected {
                                            client_id: cid.clone(),
                                            host_home: home.clone(),
                                        });
                                        if let Some(tx) = hello_arc.lock().unwrap().take() {
                                            let _ = tx.send((cid, home));
                                        }
                                    }
                                    "rpc-result" => {
                                        if let Some(id) = frame["id"].as_str() {
                                            if let Some(tx) = pending_arc.lock().unwrap().remove(id) {
                                                if frame["ok"].as_bool().unwrap_or(false) {
                                                    let _ = tx.send(Ok(frame["value"].clone()));
                                                } else {
                                                    let msg = frame["error"]
                                                        .as_str()
                                                        .or_else(|| frame["error"]["message"].as_str())
                                                        .unwrap_or("DSH 桌面端 RPC 调用失败")
                                                        .to_string();
                                                    let _ = tx.send(Err(msg));
                                                }
                                            }
                                        }
                                    }
                                    "stream-item" => {
                                        let stream_id = frame["streamId"].as_str().unwrap_or("");
                                        let value = frame["value"].clone();
                                        if stream_id == "$events" {
                                            if let Ok(ev) = serde_json::from_value::<RemoteEventFrame>(value) {
                                                match ev {
                                                    RemoteEventFrame::Ready { client_id: cid, host } => {
                                                        if !cid.trim().is_empty() {
                                                            *cid_arc.write().await = cid.clone();
                                                        }
                                                        let home = if home_explicit || host.home.trim().is_empty() {
                                                            home_arc.read().await.clone()
                                                        } else {
                                                            home_explicit = true;
                                                            *home_arc.write().await = host.home.clone();
                                                            host.home
                                                        };
                                                        let client_id = cid_arc.read().await.clone();
                                                        ready.store(true, Ordering::Release);
                                                        let _ = me.events_tx.send(DshBridgeEvent::Connected {
                                                            client_id: client_id.clone(),
                                                            host_home: home.clone(),
                                                        });
                                                        if let Some(tx) = hello_arc.lock().unwrap().take() {
                                                            let _ = tx.send((client_id, home));
                                                        }
                                                    }
                                                    RemoteEventFrame::Emit { .. } => {}
                                                    RemoteEventFrame::Waterfall { event, event_id, agent_id, request } => {
                                                        let _ = me.events_tx.send(DshBridgeEvent::Waterfall {
                                                            event,
                                                            key: EventKey {
                                                                bridge: bridge_id,
                                                                client: cid_arc.read().await.clone(),
                                                                event: event_id,
                                                            },
                                                            agent_id,
                                                            request,
                                                        });
                                                    }
                                                    RemoteEventFrame::Cancel { event_id } => {
                                                        let key = EventKey {
                                                            bridge: bridge_id,
                                                            client: cid_arc.read().await.clone(),
                                                            event: event_id,
                                                        };
                                                        let _ = me.events_tx.send(DshBridgeEvent::CancelWaterfall { key });
                                                    }
                                                }
                                            }
                                        } else if stream_id == "$workspaces" {
                                            {
                                                let current=me.session.read().await;
                                                if !current.as_ref().is_some_and(|s|s.id==bridge_id){continue;}
                                                let mut guard = me.workspaces_cache.write().await;
                                                guard.apply(&value);
                                            }
                                            let _ = me.events_tx.send(DshBridgeEvent::WorkspacesChanged);
                                        } else if !stream_id.is_empty() {
                                            let _ = me.events_tx.send(DshBridgeEvent::StreamItem {
                                                stream_id: stream_id.to_string(),
                                                value,
                                            });
                                        }
                                    }
                                    "stream-end" => {
                                        if let Some(sid) = frame["streamId"].as_str() {
                                            me.follow_streams.lock().unwrap().retain(|_, v| v != sid);
                                            let _ = me.events_tx.send(DshBridgeEvent::StreamEnded {
                                                stream_id: sid.to_string(),
                                                error: None,
                                            });
                                        }
                                    }
                                    "stream-error" => {
                                        if let Some(sid) = frame["streamId"].as_str() {
                                            me.follow_streams.lock().unwrap().retain(|_, v| v != sid);
                                            let err_msg = frame["error"]
                                                .as_str()
                                                .map(str::to_string)
                                                .unwrap_or_else(|| frame["error"].to_string());
                                            let _ = me.events_tx.send(DshBridgeEvent::StreamEnded {
                                                stream_id: sid.to_string(),
                                                error: Some(err_msg),
                                            });
                                        }
                                    }
                                    "pong" => {}
                                    _ => {}
                                }
                            }
                            Some(Ok(AxumWsMsg::Ping(p))) => {
                                let _ = ws_tx.send(AxumWsMsg::Pong(p)).await;
                            }
                            Some(Ok(AxumWsMsg::Close(c))) => {
                                disconnect_reason = c
                                    .map(|f| f.reason.to_string())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| "bridge closed".into());
                                break;
                            }
                            None => {
                                disconnect_reason = "bridge stream eof".into();
                                break;
                            }
                            Some(Err(err)) => {
                                disconnect_reason = format!("bridge ws error: {err}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }

            {
                let mut pending = pending_arc.lock().unwrap();
                for (_, tx) in pending.drain() {
                    let _ = tx.send(Err("DSH 桌面端桥接连接已断开".to_string()));
                }
            }

            let is_still_active = {
                let mut guard = me.session.write().await;
                if matches!(guard.as_ref(), Some(b) if b.id == bridge_id) {
                    *guard = None;
                    true
                } else {
                    false
                }
            };
            if is_still_active {
                me.connected.store(false, Ordering::SeqCst);
                me.follow_streams.lock().unwrap().clear();
                *me.last_error.write().await = Some(disconnect_reason.clone());
                let _ = me.events_tx.send(DshBridgeEvent::Disconnected {
                    reason: disconnect_reason,
                });
            }
        });

        match tokio::time::timeout(Duration::from_secs(8), hello_rx).await {
            Ok(Ok(pair)) => Ok(pair),
            _ => Ok((
                client_id.read().await.clone(),
                host_home.read().await.clone(),
            )),
        }
    }

    pub async fn call_unary(&self, endpoint: &str, args: Value) -> Result<Value, String> {
        self.call_on_connection(endpoint, args, None, None).await
    }

    pub(super) async fn connection(&self) -> Option<Connection> {
        let guard = self.session.read().await;
        let session = guard.as_ref()?;
        if !session.ready.load(Ordering::Acquire) {
            return None;
        }
        let home = session.host_home.read().await.clone();
        Some(Connection { id: session.id, home })
    }

    pub(super) async fn call_bound(
        &self, connection: &Connection, endpoint: &str, args: Value,
    ) -> Result<Value, String> {
        self.call_on_connection(endpoint, args, None, Some(connection)).await
    }

    async fn call_on_connection(
        &self, endpoint: &str, args: Value, key: Option<&EventKey>, connection: Option<&Connection>,
    ) -> Result<Value, String> {
        let (rpc_id, pending, resp_rx) = {
            let guard = self.session.read().await;
            let Some(b) = guard.as_ref() else {
                return Err(
                    "DSH 桌面端尚未连接，请在 DSH Desktop 中启用 `dsh-bot-desktop-bridge` 桥接插件（详见「设置 → DSH 桌面端」）。"
                        .to_string(),
                );
            };
            if let Some(connection) = connection {
                let current_home = b.host_home.read().await.clone();
                if b.id != connection.id || !same_path(&current_home, &connection.home) {
                    return Err("DSH 连接已更换，本轮请求失效。".into());
                }
            }
            if let Some(key) = key {
                if b.id != key.bridge || *b.client_id.read().await != key.client {
                    return Err("DSH 连接已更换，这道题已失效。".into());
                }
            }
            let rpc_id = Uuid::new_v4().to_string();
            let (resp_tx, resp_rx) = oneshot::channel();
            let pending = b.pending_rpcs.clone();
            pending.lock().unwrap().insert(rpc_id.clone(), resp_tx);
            let msg = json!({
                "type": "rpc",
                "id": rpc_id,
                "endpoint": endpoint,
                "args": args,
            })
            .to_string();
            if b.tx.send(msg).is_err() {
                pending.lock().unwrap().remove(&rpc_id);
                return Err("DSH 桌面端桥接通道已关闭，请确认 DSH Desktop 正在运行。".to_string());
            }
            (rpc_id, pending, resp_rx)
        };

        let timeout = if endpoint == "session/cancel" {
            Duration::from_millis(self.cancel_timeout_ms.load(Ordering::Relaxed))
        } else if connection.is_some() && endpoint != "session/prompt" {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(60)
        };
        match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                pending.lock().unwrap().remove(&rpc_id);
                Err(format!("DSH 桌面端 RPC `{endpoint}` 被取消"))
            }
            Err(_) => {
                pending.lock().unwrap().remove(&rpc_id);
                Err(format!("DSH 桌面端 RPC `{endpoint}` 超时"))
            }
        }
    }

    pub async fn open_stream(&self, endpoint: &str, args: Value) -> Result<String, String> {
        let stream_id = format!(
            "s-{}-{}",
            endpoint.replace('/', "_"),
            self.stream_seq.fetch_add(1, Ordering::Relaxed)
        );
        let guard = self.session.read().await;
        let Some(b) = guard.as_ref() else {
            return Err("DSH 桌面端尚未连接。".to_string());
        };
        let msg = json!({
            "type": "stream-open",
            "streamId": stream_id,
            "endpoint": endpoint,
            "args": args,
        })
        .to_string();
        b.tx.send(msg)
            .map_err(|_| "DSH 桌面端桥接通道已关闭".to_string())?;
        Ok(stream_id)
    }

    #[allow(dead_code)]
    pub async fn cancel_stream(&self, stream_id: &str) {
        let guard = self.session.read().await;
        if let Some(b) = guard.as_ref() {
            let msg = json!({
                "type": "stream-cancel",
                "streamId": stream_id,
            })
            .to_string();
            let _ = b.tx.send(msg);
        }
    }

    pub async fn ensure_follow_session(&self, session_id: &str) -> Result<String, String> {
        if let Some(existing) = self.follow_streams.lock().unwrap().get(session_id).cloned() {
            return Ok(existing);
        }
        let stream_id = self
            .open_stream(
                "session/follow",
                json!({
                    "request": {
                        "address": { "kind": "session", "sessionId": session_id },
                        "assistantStream": true,
                        "maxMessages": 2
                    }
                }),
            )
            .await?;
        self.follow_streams
            .lock()
            .unwrap()
            .insert(session_id.to_string(), stream_id.clone());
        Ok(stream_id)
    }

    pub fn forget_follow_session(&self, session_id: &str) {
        self.follow_streams.lock().unwrap().remove(session_id);
    }

    pub(super) async fn apply_options(
        &self,
        connection: &Connection,
        id: &str,
        opts: &crate::backend::models::DshOptions,
    ) -> Result<(), String> {
        if let (Some(provider), Some(model)) = (&opts.provider, &opts.model) {
            let mut request = json!({"sessionId":id, "provider":provider, "model":model});
            if let Some(effort) = &opts.reasoning_effort {
                request["reasoningEffort"] = json!(effort);
            }
            self.call_bound(
                connection,
                "session/selectModel",
                json!({"request":request}),
            )
            .await?;
        }
        if let Some(enabled) = opts.agent_teams {
            self.call_bound(
                connection,
                "agentTeams/setEnabled",
                json!({"agentId":id,"enabled":enabled}),
            )
            .await?;
        }
        if let Some(preset) = &opts.permission {
            self.call_bound(
                connection,
                "permissionPresets/set",
                json!({"request":{"sessionId":id,"preset":preset}}),
            )
            .await?;
        }
        Ok(())
    }

    pub async fn session_activity(&self) -> Result<Vec<DshSessionSummary>, String> {
        let val = self
            .call_unary("session/list", json!({ "_request": {} }))
            .await?;
        if !(val.is_array() || val["sessions"].is_array() || val["items"].is_array()) {
            return Err("DSH 桌面端未返回有效的会话列表".to_string());
        }
        Ok(self.workspaces_cache.read().await.sessions(&val))
    }

    pub async fn transcript(&self, id: &str) -> Result<String, String> {
        Ok(render_transcript(&self.transcript_messages(id).await?))
    }

    pub async fn transcript_messages(&self, id: &str) -> Result<Vec<TranscriptMessage>, String> {
        let mut request = json!({"request": {
            "address": {"kind":"session", "sessionId":id}, "maxMessages":128
        }});
        let mut endpoint = "session/events";
        let mut pages = Vec::new();
        loop {
            let page = match self.call_unary(endpoint, request.clone()).await {
                Ok(page) => page,
                Err(_) if pages.is_empty() => {
                    endpoint = "session/page";
                    self.call_unary(endpoint, request.clone()).await?
                }
                Err(err) => return Err(err),
            };
            let records = page["records"]
                .as_array()
                .ok_or("无法识别 DSH 历史记录格式")?;
            pages.push(transcript_edits(records));
            if page["hasMore"] != true {
                break;
            }
            let first = records.iter().find_map(|r| r["event"]["seq"].as_u64())
                .filter(|seq| request["request"]["beforeSeq"].as_u64().is_none_or(|prev| *seq < prev))
                .ok_or("DSH 未返回更早的历史记录，请重试")?;
            request["request"]["beforeSeq"] = json!(first);
        }
        Ok(replay_transcript(pages))
    }

    #[allow(dead_code)]
    pub async fn session_list(&self, limit: usize) -> Result<Vec<DshSessionSummary>, String> {
        Ok(self
            .session_activity()
            .await?
            .into_iter()
            .filter(|s| !s.is_subagent)
            .take(limit)
            .collect())
    }

    async fn session_create(
        &self,
        connection: &Connection,
        workspace_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<String, String> {
        let req = if let Some(wid) = workspace_id.filter(|s| !s.trim().is_empty()) {
            json!({ "workspaceId": wid.trim() })
        } else if let Some(c) = cwd.filter(|s| !s.trim().is_empty()) {
            json!({ "cwd": c.trim() })
        } else {
            return Err("缺少可验证的目标目录，未创建会话。".into());
        };
        let val = self
            .call_bound(connection, "session/create", json!({ "request": req }))
            .await?;
        val["sessionId"]
            .as_str()
            .or_else(|| val["id"].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("DSH 桌面端 session/create 未返回 sessionId: {val}"))
    }

    /// Live DSH `session/cancel` ignores `requestId` and cancels session-wide,
    /// so request/turn-fenced cancellation is currently unsupported.
    pub(super) const fn supports_fenced_cancel(&self) -> bool {
        false
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) async fn session_cancel(
        &self,
        session_id: &str,
        receipt: &super::models::DshReceipt,
    ) -> Result<Value, String> {
        if !receipt.accepted || receipt.reconciling || receipt.proof.is_some() {
            return Err("未收到可核实的 DSH 受理回执，未发送远端取消。".into());
        }
        let gen = receipt
            .bridge_generation
            .ok_or("原连接已失效，未取消远端任务")?;
        if receipt.session_id != session_id {
            return Err("回执会话与目标会话不一致，未发送远端取消。".into());
        }
        let key = Connection {
            id: gen,
            home: receipt.host_home.clone(),
        };
        let value = self
            .call_bound(
                &key,
                "session/cancel",
                json!({ "request": { "sessionId": session_id, "requestId": receipt.request_id } }),
            )
            .await?;
        if value["ok"] == false || value["cancelled"] == false {
            return Err("DSH 未确认取消该轮次".into());
        }
        Ok(value)
    }

    pub(super) async fn matches_connection(&self, key: &EventKey) -> bool {
        let guard = self.session.read().await;
        let Some(b) = guard.as_ref() else {
            return false;
        };
        b.id == key.bridge && *b.client_id.read().await == key.client
    }

    pub(super) async fn answer_question(&self, key: &EventKey, answers: Value) -> Result<(), String> {
        self.call_on_connection("$events/result", json!({
            "clientId": key.client,
            "eventId": key.event,
            "outcome": {"kind":"result","value":answers},
        }), Some(key), None).await?;
        Ok(())
    }

    pub(super) fn question_submitted(&self, key: EventKey) {
        let _ = self.events_tx.send(DshBridgeEvent::CancelWaterfall { key });
    }
}

pub struct DshTurnOutcome {
    pub session_id: String,
    pub reply: String,
    pub thinking: Option<String>,
    pub terminal_tail: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DshModelEntry {
    pub provider: String,
    pub group: String,
    pub id: String,
    pub name: String,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DshPermissionEntry {
    pub value: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DshOptionsCatalog {
    pub models: Vec<DshModelEntry>,
    pub permissions: Vec<DshPermissionEntry>,
}

impl DshDesktopBridge {
    pub async fn fetch_options_catalog(&self) -> Result<DshOptionsCatalog, String> {
        if !self.is_connected() {
            return Err("DSH 桌面端尚未连接，无法读取模型与设置列表。".into());
        }
        let (models_res, perms_res) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(6), self.call_unary("models/catalog", json!({}))),
            tokio::time::timeout(
                Duration::from_secs(6),
                self.call_unary("permissionPresets/catalog", json!({}))
            ),
        );
        let mut catalog = DshOptionsCatalog::default();
        if let Ok(Ok(val)) = models_res {
            if let Some(groups) = val["groups"].as_array() {
                for g in groups {
                    let provider = g["id"].as_str().unwrap_or("").trim().to_string();
                    let group_name = g["name"]
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&provider)
                        .to_string();
                    if provider.is_empty() {
                        continue;
                    }
                    if let Some(models) = g["models"].as_array() {
                        for m in models {
                            let id = m["id"].as_str().unwrap_or("").trim().to_string();
                            if id.is_empty() {
                                continue;
                            }
                            let name = m["name"]
                                .as_str()
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(&id)
                                .to_string();
                            let efforts = m["reasoning"]["efforts"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|e| e["id"].as_str().map(str::to_string))
                                .collect();
                            catalog.models.push(DshModelEntry {
                                provider: provider.clone(),
                                group: group_name.clone(),
                                id,
                                name,
                                efforts,
                            });
                        }
                    }
                }
            }
        }
        if let Ok(Ok(val)) = perms_res {
            if let Some(opts) = val["options"].as_array() {
                for p in opts {
                    let value = p["value"].as_str().unwrap_or("").trim().to_string();
                    if value.is_empty() {
                        continue;
                    }
                    let description = p["description"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    catalog.permissions.push(DshPermissionEntry {
                        value,
                        description,
                    });
                }
            }
        }
        Ok(catalog)
    }
}

pub fn normalize_reasoning_effort(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "off" | "none" | "关闭" | "不思考" => Some("off".into()),
        "minimal" | "极低" | "最低" => Some("minimal".into()),
        "low" | "低" | "轻" => Some("low".into()),
        "medium" | "med" | "中" | "中等" | "适中" => Some("medium".into()),
        "high" | "高" | "强" => Some("high".into()),
        "xhigh" | "extra-high" | "超高" | "极高" => Some("xhigh".into()),
        "max" | "最大" | "满血" => Some("max".into()),
        "" => None,
        other => Some(other.to_string()),
    }
}

pub fn normalize_permission_preset(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "read-only" | "readonly" | "只读" | "仅读取" => Some("read-only".into()),
        "workspace-write" | "write" | "工作区写入" | "工作区可写" | "可写" => {
            Some("workspace-write".into())
        }
        "danger-full-access" | "full" | "full-access" | "完全权限" | "全部权限" | "最高权限" => {
            Some("danger-full-access".into())
        }
        "auto" | "自动" | "默认" => Some("auto".into()),
        "" => None,
        other => Some(other.to_string()),
    }
}

impl DshOptionsCatalog {
    pub fn resolve_options(
        &self,
        model_hint: Option<&str>,
        effort_hint: Option<&str>,
        permission_hint: Option<&str>,
        agent_teams: Option<bool>,
    ) -> Result<crate::backend::models::DshOptions, String> {
        let mut opts = crate::backend::models::DshOptions {
            provider: None,
            model: None,
            reasoning_effort: None,
            agent_teams,
            permission: None,
        };

        if let Some(mh) = model_hint.map(str::trim).filter(|s| !s.is_empty()) {
            let lower = mh.to_ascii_lowercase();
            let exact = self.models.iter().find(|m| {
                m.id.eq_ignore_ascii_case(mh)
                    || format!("{}/{}", m.provider, m.id).eq_ignore_ascii_case(mh)
                    || m.name.eq_ignore_ascii_case(mh)
            });
            let matched = if let Some(m) = exact {
                Some(m)
            } else {
                let mut candidates: Vec<&DshModelEntry> = self
                    .models
                    .iter()
                    .filter(|m| {
                        m.id.to_ascii_lowercase().contains(&lower)
                            || m.name.to_ascii_lowercase().contains(&lower)
                    })
                    .collect();
                if candidates.is_empty() {
                    // Multi-token exact-substring match (e.g. "workbuddy hy4.1" -> "workbuddy-ai/hy4.1-flash")
                    let tokens: Vec<&str> = lower
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                        .filter(|t| t.len() >= 2)
                        .collect();
                    if !tokens.is_empty() {
                        candidates = self
                            .models
                            .iter()
                            .filter(|m| {
                                let hay = format!("{}/{} {}", m.provider, m.id, m.name)
                                    .to_ascii_lowercase();
                                tokens.iter().all(|tok| hay.contains(tok))
                            })
                            .collect();
                    }
                    // Scored partial/prefix match for voice typos (e.g. "HY4.1 worker" -> "workbuddy-ai/hy4.1-flash")
                    if candidates.is_empty() && !tokens.is_empty() {
                        let mut scored: Vec<(u32, &DshModelEntry)> = self
                            .models
                            .iter()
                            .filter_map(|m| {
                                let hay = format!("{}/{} {}", m.provider, m.id, m.name)
                                    .to_ascii_lowercase();
                                let hay_tokens: Vec<&str> = hay
                                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                                    .filter(|t| t.len() >= 2)
                                    .collect();
                                let mut score = 0u32;
                                let mut matched_strong = false;
                                for tok in &tokens {
                                    if hay.contains(tok) {
                                        let has_digit = tok.chars().any(|c| c.is_ascii_digit());
                                        score += if has_digit { 10 } else { 4 };
                                        if has_digit || tok.len() >= 4 {
                                            matched_strong = true;
                                        }
                                    } else if tok.len() >= 4
                                        && hay_tokens.iter().any(|ht| {
                                            ht.bytes()
                                                .zip(tok.bytes())
                                                .take_while(|(a, b)| a == b)
                                                .count()
                                                >= 4
                                        })
                                    {
                                        score += 3;
                                    }
                                }
                                (matched_strong && score >= 4).then_some((score, m))
                            })
                            .collect();
                        scored.sort_by(|a, b| b.0.cmp(&a.0));
                        if let Some((best_score, _)) = scored.first().copied() {
                            let clear_winner = scored.len() == 1
                                || scored
                                    .get(1)
                                    .is_some_and(|(second, _)| best_score >= second + 3);
                            if clear_winner {
                                candidates = vec![scored[0].1];
                            } else {
                                candidates = scored
                                    .into_iter()
                                    .filter(|(s, _)| *s + 2 >= best_score)
                                    .map(|(_, m)| m)
                                    .collect();
                            }
                        }
                    }
                }
                if candidates.len() == 1 {
                    Some(candidates[0])
                } else if candidates.len() > 1 {
                    let list = candidates
                        .iter()
                        .take(5)
                        .map(|m| format!("`{}` ({})", m.id, m.group))
                        .collect::<Vec<_>>()
                        .join("、");
                    return Err(format!("模型 `{mh}` 匹配到多个可选项，请指明更完整名称：{list}"));
                } else {
                    None
                }
            };
            let Some(m) = matched else {
                let sample = self
                    .models
                    .iter()
                    .take(6)
                    .map(|m| format!("`{}`", m.id))
                    .collect::<Vec<_>>()
                    .join("、");
                return Err(if sample.is_empty() {
                    format!("DSH 桌面端未找到模型 `{mh}`，可先问「DSH 有哪些模型和设置」查看清单。")
                } else {
                    format!("DSH 桌面端未找到模型 `{mh}`。当前部分可用模型：{sample}（可问「DSH 有哪些模型和设置」查看完整清单）。")
                });
            };
            opts.provider = Some(m.provider.clone());
            opts.model = Some(m.id.clone());
            if let Some(eff) = effort_hint.and_then(normalize_reasoning_effort) {
                if !m.efforts.is_empty() && !m.efforts.iter().any(|e| e.eq_ignore_ascii_case(&eff)) {
                    return Err(format!(
                        "模型 `{}` 不支持推理强度 `{eff}`，可选：{}",
                        m.id,
                        m.efforts.join(" / ")
                    ));
                }
                opts.reasoning_effort = Some(eff);
            }
        } else if effort_hint.and_then(normalize_reasoning_effort).is_some() {
            return Err("修改推理强度需要同时指定模型名称（例如：用 gpt-6-luna 推理强度 high）。".into());
        }

        if let Some(ph) = permission_hint.and_then(normalize_permission_preset) {
            if !self.permissions.is_empty()
                && !self.permissions.iter().any(|p| p.value.eq_ignore_ascii_case(&ph))
            {
                let avail = self
                    .permissions
                    .iter()
                    .map(|p| p.value.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                return Err(format!("不支持的权限预设 `{ph}`，可选：{avail}"));
            }
            opts.permission = Some(ph);
        }

        Ok(opts)
    }
}

#[path = "dsh_activity.rs"]
pub(super) mod activity;

struct ActiveTurn<'a> {
    bridge: &'a DshDesktopBridge,
    session: &'a str,
    route: Option<&'a Route>,
    questions: HashSet<EventKey>,
    approvals: HashSet<EventKey>,
}

impl ActiveTurn<'_> {
    fn status(&self) -> TaskStatus {
        if !self.approvals.is_empty() {
            TaskStatus::WaitingApproval
        } else if !self.questions.is_empty() {
            TaskStatus::WaitingInput
        } else {
            TaskStatus::Running
        }
    }
}

impl Drop for ActiveTurn<'_> {
    fn drop(&mut self) {
        if let Some(route) = self.route {
            for event in &self.questions {
                route.remove(event);
            }
        }
        self.bridge.active_turns.lock().unwrap().remove(self.session);
    }
}

pub(super) async fn run_dsh_desktop_turn(
    bridge: &Arc<DshDesktopBridge>,
    prompt: &str,
    working_dir: &str,
    existing_session_id: Option<&str>,
    timeout_secs: u64,
    options: Option<&crate::backend::models::DshOptions>,
    progress: (&super::state::BackendState, &str, &str, Option<&Route>),
    binding: &(u64, super::routing::Focus),
) -> Result<DshTurnOutcome, String> {
    if !bridge.is_connected() {
        return Err(
            "DSH 桌面端尚未连接。请先打开 DSH Desktop 并启用 `dsh-bot-desktop-bridge` 桥接插件（详见「设置 → DSH 桌面端」）。"
                .to_string(),
        );
    }

    let connection = bridge
        .connection()
        .await
        .ok_or("DSH 桌面端握手尚未完成。")?;
    // Match an existing DSH Desktop workspace when possible so DSH Desktop groups the session cleanly.
    let workspaces = bridge.workspaces_snapshot().await;
    let mut candidates = workspaces
        .iter()
        .filter(|w| same_path(&w.path, working_dir));
    let matched_ws_id = candidates.next().map(|w| w.id.clone());
    if candidates.next().is_some() {
        return Err("目标路径对应多个工作区，未执行。".into());
    }

    {
        let (id, focus) = binding;
        let discovered = matched_ws_id.is_none() && focus.workspace.starts_with("cwd:");
        if *id != connection.id
            || focus.session.as_deref() != existing_session_id
            || !same_path(&focus.path, working_dir)
            || (!discovered && matched_ws_id.as_ref() != Some(&focus.workspace))
        {
            return Err("连接或目标目录发生变化，未执行。".into());
        }
        if discovered
            && existing_session_id.is_none()
            && !bridge
                .session_activity()
                .await?
                .iter()
                .any(|s| !s.is_subagent && s.directory().is_some_and(|p| same_path(p, working_dir)))
        {
            return Err("无法再核验目标路径，未创建会话。".into());
        }
    }
    let session_id = match existing_session_id.map(str::trim) {
        Some(existing) if existing.is_empty() || existing.starts_with("dsh_t-") => {
            return Err("无法核验原会话。".into())
        }
        Some(existing) => {
            let list = bridge.session_activity().await?;
            let mut live = list.iter().filter(|s| s.id == existing && !s.is_subagent);
            let s = live.next().ok_or("原会话已归档或不存在。")?;
            if live.next().is_some()
                || s.active
                || !s.directory().is_some_and(|p| same_path(p, working_dir))
            {
                return Err("原会话忙碌或目录不一致，未执行。".into());
            }
            existing.to_string()
        }
        None => {
            let cwd_arg = if !working_dir.trim().is_empty() && Path::new(working_dir).is_dir() {
                Some(working_dir)
            } else {
                None
            };
            bridge
                .session_create(&connection, matched_ws_id.as_deref(), cwd_arg)
                .await?
        }
    };

    if !bridge
        .active_turns
        .lock()
        .unwrap()
        .insert(session_id.clone())
    {
        return Err("该 DSH 会话正在执行另一轮任务，请等待本轮完成。".into());
    }
    let (state, task_id, attempt, route) = progress;
    let mut turn = ActiveTurn {
        bridge,
        session: &session_id,
        route,
        questions: HashSet::new(),
        approvals: HashSet::new(),
    };
    state.update_dsh_progress(task_id, attempt, &session_id, TaskStatus::Running).await?;
    if let Some(options) = options {
        bridge.apply_options(&connection,&session_id, options).await?;
    }
    let mut rx = bridge.subscribe();
    let follow_stream_id = bridge.ensure_follow_session(&session_id).await?;

    let mut tail = vec![format!(
        "[{}] 已连接 DSH 桌面端会话 {}",
        chrono::Local::now().format("%H:%M:%S"),
        session_id
    )];

    let request_id = format!("chaobot-{attempt}");
    state.prepare_dsh_request(task_id, attempt, &session_id, &connection, &request_id).await?;
    let ack = bridge.call_bound(&connection, "session/prompt", json!({
        "request": {
            "requestId": request_id,
            "sessionId": session_id,
            "mode": "queue",
            "content": [{ "type": "text", "text": prompt }]
        }
    })).await?;
    let verified_protocol = ack["accepted"] == true;
    if !verified_protocol && ack != json!({}) && ack != json!({"ok":true}) {
        return Err("DSH 返回了无法识别的回执，请核对原会话状态。".into());
    }
    state.acknowledge_dsh_request(task_id, attempt, verified_protocol).await?;

    let dur = if timeout_secs == 0 {
        Duration::from_secs(1800)
    } else {
        Duration::from_secs(timeout_secs)
    };

    let wait_res = tokio::time::timeout(dur, async {
        let mut in_turn = false;
        let mut accumulated = String::new();
        let mut thinking_chunks = Vec::<String>::new();
        let mut seen = HashSet::new();
        let mut last_final_text = String::new();
        let mut last_final_thinking: Option<String> = None;
        let mut watchdog = tokio::time::interval(Duration::from_millis(
            bridge.watchdog_ms.load(Ordering::Relaxed),
        ));
        watchdog.tick().await;

        loop {
            // A transport may stay connected even after the last event was lost.
            let event = tokio::select! {
                event = rx.recv() => event,
                _ = watchdog.tick(), if verified_protocol => {
                    let sample = bridge.call_bound(&connection, "session/state",
                        json!({"request":{"sessionId":session_id}})).await?;
                    if sample["running"] == true {
                        continue;
                    }
                    return Err("DSH 会话已空闲，正在核对回执。".into());
                }
            };
            match event {
                Ok(DshBridgeEvent::Waterfall { event, agent_id, key, request })
                    if agent_id == session_id && !key.event.is_empty() =>
                {
                    if !seen.insert(key.clone()) {
                        continue;
                    }
                    match event.as_str() {
                        "user-questions/request" => match QuestionForm::parse(&request) {
                            Ok(form) => {
                                turn.questions.insert(key.clone());
                                if let Some(route) = route {
                                    route.insert(task_id, key, form);
                                }
                            }
                            Err(_) => { turn.approvals.insert(key); }
                        },
                        "approval/request" => {
                            turn.approvals.insert(key);
                        }
                        _ => continue,
                    }
                    state.update_dsh_progress(task_id, attempt, &session_id, turn.status()).await?;
                }
                Ok(DshBridgeEvent::CancelWaterfall { key }) => {
                    if turn.questions.remove(&key) {
                        if let Some(route) = turn.route {
                            route.remove(&key);
                        }
                    } else if !turn.approvals.remove(&key) {
                        continue;
                    }
                    state.update_dsh_progress(task_id, attempt, &session_id, turn.status()).await?;
                }
                Ok(DshBridgeEvent::StreamItem { stream_id, value })
                    if stream_id == follow_stream_id =>
                {
                    let rec_type = value["type"].as_str().unwrap_or("");
                    if matches!(rec_type, "baseline" | "snapshot" | "opening") {
                        continue;
                    }
                    let inner = if rec_type == "event" && value["event"].is_object() {
                        &value["event"]
                    } else if value["chunk"].is_object() {
                        &value["chunk"]
                    } else {
                        &value
                    };
                    let kind = inner["type"]
                        .as_str()
                        .or_else(|| inner["kind"].as_str())
                        .unwrap_or("");

                    if verified_protocol && kind != "turn/end" {
                        // A queue ACK or another turn on the same session is not evidence
                        // that DSH has started processing the approved instruction.
                        if kind == "turn/start" {
                            in_turn = inner["data"]["turn"].is_u64();
                        } else if in_turn && kind == "user/message"
                            && inner["surfaceOp"] == "append"
                            && inner["data"]["source"]["kind"] == "user"
                            && inner["data"]["source"]["rpcId"] == request_id
                            && inner["data"]["content"] == json!([{"type":"text","text":prompt}])
                        {
                            state.mark_dsh_started(task_id, attempt, &request_id).await?;
                            in_turn = false;
                        }
                        continue;
                    }
                    match kind {
                        "assistant/live-chunk" | "text-delta" => {
                            if let Some(delta) = extract_delta(inner).or_else(|| extract_delta(&value)) {
                                accumulated.push_str(&delta);
                            } else if let Some(snap) = extract_snapshot(inner) {
                                accumulated = snap;
                            }
                        }
                        "thinking-delta" | "reasoning-delta" => {
                            if let Some(delta) = inner["delta"]
                                .as_str()
                                .or_else(|| inner["text"].as_str())
                                .or_else(|| inner["thinking"].as_str())
                            {
                                thinking_chunks.push(delta.to_string());
                            }
                        }
                        "tool/call" => {
                            let tool_name = inner["name"]
                                .as_str()
                                .or_else(|| inner["toolName"].as_str())
                                .or_else(|| inner["data"]["name"].as_str())
                                .unwrap_or("tool");
                            tail.push(format!(
                                "[{}] dsh> 调用工具: {tool_name}",
                                chrono::Local::now().format("%H:%M:%S")
                            ));
                        }
                        "assistant/message" => {
                            let (txt, thk) = extract_assistant_parts(inner);
                            if !txt.trim().is_empty() {
                                last_final_text = txt;
                            }
                            if let Some(t) = thk {
                                last_final_thinking = Some(t);
                            }
                        }
                        "turn/end" if verified_protocol => {
                            // Do not trust the last text on a session-wide stream.
                            return Err("DSH 已结束一轮，正在核对请求回执。".into());
                        }
                        "turn/end" => {
                            let err_msg = inner["reason"]["error"]["message"]
                                .as_str()
                                .or_else(|| inner["data"]["reason"]["error"]["message"].as_str());
                            if let Some(err) = err_msg {
                                return Err(format!("DSH 桌面端执行中断：{err}"));
                            }
                            if let Some(reason) = inner["data"]["reason"]["kind"].as_str()
                                .or_else(|| inner["reason"]["kind"].as_str())
                            {
                                if reason != "completed" {
                                    return Err(format!("DSH 本轮未正常结束（{reason}）。"));
                                }
                            }
                            let sessions = bridge.call_unary("session/list", json!({"_request": {}})).await?;
                            if activity::has_running_descendants(&sessions, &session_id)? {
                                // DSH wakes the parent for each child result on this same stream.
                                tail.push("子任务仍在运行，等待主智能体汇总。".into());
                                accumulated.clear();
                                thinking_chunks.clear();
                                last_final_text.clear();
                                last_final_thinking = None;
                                continue;
                            }
                            let raw_reply = if !last_final_text.trim().is_empty() {
                                last_final_text
                            } else if !accumulated.trim().is_empty() {
                                accumulated
                            } else {
                                return Err("DSH 主智能体结束本轮但未返回正文。".into());
                            };
                            let combined_thinking = last_final_thinking.or_else(|| {
                                let joined = thinking_chunks.join("");
                                let trimmed = joined.trim();
                                if trimmed.is_empty() {
                                    None
                                } else {
                                    Some(trimmed.to_string())
                                }
                            });
                            tail.push(format!(
                                "[{}] dsh> 本轮执行完成",
                                chrono::Local::now().format("%H:%M:%S")
                            ));
                            return Ok((raw_reply, combined_thinking));
                        }
                        _ => {}
                    }
                }
                Ok(DshBridgeEvent::StreamEnded { stream_id, error })
                    if stream_id == follow_stream_id =>
                {
                    bridge.forget_follow_session(&session_id);
                    if let Some(err) = error {
                        return Err(format!("DSH 桌面端会话流异常结束：{err}"));
                    }
                    return Err("DSH 会话流提前结束，未收到主智能体最终回复。".into());
                }
                Ok(DshBridgeEvent::Disconnected { reason }) => {
                    return Err(format!("DSH 桌面端桥接断开：{reason}"));
                }
                Err(broadcast::error::RecvError::Closed) => {
                    return Err("DSH 桌面端事件流已关闭".to_string());
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    return Err("DSH 事件流有遗漏，请在 DSH 桌面端核实原任务。".into());
                }
                _ => {}
            }
        }
    })
    .await;

    drop(turn);
    match wait_res {
        Ok(Ok((raw_reply, raw_thinking))) => {
            let (clean_reply, extracted_thinking) =
                crate::backend::llm::split_thinking_and_content(&raw_reply, raw_thinking.as_deref());
            if clean_reply.trim().is_empty() {
                return Err("DSH 主智能体结束本轮但未返回正文。".into());
            }
            Ok(DshTurnOutcome {
                session_id,
                reply: clean_reply,
                thinking: extracted_thinking,
                terminal_tail: tail,
            })
        }
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!(
            "DSH 桌面端执行超时（已超过 {} 秒），可在 DSH Desktop 客户端中查看会话 `{session_id}`。",
            dur.as_secs()
        )),
    }
}

pub fn resolve_dsh_home() -> PathBuf {
    if let Ok(env_val) = std::env::var("DSH_HOME") {
        let trimmed = env_val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        return base.home_dir().join(".dsh");
    }
    PathBuf::from(".dsh")
}

/// Read `$DSH_HOME/dsh-bot/app-config.json` (used by `packages/dsh-desktop-bridge`) if present.
pub fn read_dsh_bridge_file_config() -> (u16, String) {
    let cfg_path = resolve_dsh_home().join("dsh-bot").join("app-config.json");
    if let Ok(raw) = std::fs::read_to_string(&cfg_path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            let port = val["mcp"]["port"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0)
                .unwrap_or(3091);
            let token = val["mcp"]["token"]
                .as_str()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            return (port, token);
        }
    }
    (3091, String::new())
}

/// Sync bridge port/token into `$DSH_HOME/dsh-bot/app-config.json` while preserving other fields,
/// so `dsh-bot-desktop-bridge` inside DSH Desktop connects automatically.
pub fn sync_dsh_bridge_file_config(port: u16, token: &str) {
    let dir = resolve_dsh_home().join("dsh-bot");
    let cfg_path = dir.join("app-config.json");
    let _ = std::fs::create_dir_all(&dir);

    let mut root = std::fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));

    if !root["mcp"].is_object() {
        root["mcp"] = json!({});
    }
    root["mcp"]["enabled"] = json!(true);
    root["mcp"]["port"] = json!(port);
    root["mcp"]["token"] = json!(token.trim());

    if let Ok(serialized) = serde_json::to_string_pretty(&root) {
        let tmp = dir.join("app-config.tmp.json");
        if std::fs::write(&tmp, serialized).is_ok() {
            let _ = std::fs::rename(&tmp, &cfg_path);
        }
    }
}

pub fn resolve_bridge_plugin_path_hint() -> String {
    let candidates = [
        std::env::current_dir()
            .ok()
            .map(|d| d.join("packages").join("dsh-desktop-bridge")),
        std::env::current_dir().ok().and_then(|d| {
            d.parent()
                .map(|p| p.join("packages").join("dsh-desktop-bridge"))
        }),
        std::env::current_exe().ok().and_then(|e| {
            e.parent()
                .map(|p| p.join("packages").join("dsh-desktop-bridge"))
        }),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.join("package.json").is_file() {
            return cand.to_string_lossy().to_string();
        }
    }
    #[cfg(test)]
    return "test-plugin".into();
    #[cfg(not(test))]
    bundled_plugin()
}

#[cfg(not(test))]
fn bundled_plugin() -> String {
    // Portable builds have no source checkout. Materialize the bundled plugin once.
    static PLUGIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PLUGIN
        .get_or_init(|| {
            // Keep prior installations intact. Derive the directory from the
            // same manifest shipped in the EXE and the stand-alone package.
            const MANIFEST: &str = include_str!("../../../../packages/dsh-desktop-bridge/package.json");
            let package: Value = serde_json::from_str(MANIFEST).expect("bundled bridge manifest");
            let version = package["version"].as_str().expect("bundled bridge version");
            let dir = super::state::resolve_data_dir().join(format!("chaobot-bridge-{version}"));
            let files = [
                (
                    "index.js",
                    include_str!("../../../../packages/dsh-desktop-bridge/index.js"),
                ),
                ("package.json", MANIFEST),
                (
                    "cordis.patch.yml",
                    include_str!("../../../../packages/dsh-desktop-bridge/cordis.patch.yml"),
                ),
            ];
            if std::fs::create_dir_all(&dir).is_err()
                || files.iter().any(|(name, content)| {
                    let path = dir.join(name);
                    if path.exists() {
                        return std::fs::read_to_string(path).as_deref().ok() != Some(*content);
                    }
                    std::fs::write(path, content).is_err()
                })
            {
                return "无法准备 DSH 插件，请检查本机 ChaoBot 数据目录".into();
            }
            dir.to_string_lossy().into_owned()
        })
        .clone()
}

pub(super) fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let mut cleaned = s.trim().replace('\\', "/");
        if let Some(rest) = cleaned.strip_prefix("//?/UNC/").or_else(|| cleaned.strip_prefix("//?/unc/")) {
            cleaned = format!("//{rest}");
        } else if let Some(rest) = cleaned.strip_prefix("//?/") {
            cleaned = rest.to_string();
        }
        let unc = cleaned.starts_with("//");
        let mut out = String::with_capacity(cleaned.len());
        let mut prev_slash = false;
        for ch in cleaned.chars() {
            if ch == '/' {
                if !prev_slash || (unc && out.len() == 1) {
                    out.push(ch);
                }
                prev_slash = true;
            } else {
                out.push(ch);
                prev_slash = false;
            }
        }
        out.trim_end_matches('/').to_ascii_lowercase()
    };
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

fn extract_delta(v: &Value) -> Option<String> {
    if let Some(s) = v["delta"].as_str() {
        return Some(s.to_string());
    }
    if v["type"].as_str() == Some("text-delta") || v["kind"].as_str() == Some("text-delta") {
        if let Some(s) = v["text"].as_str() {
            return Some(s.to_string());
        }
    }
    if v["event"]["type"].as_str() == Some("text-delta") {
        if let Some(s) = v["event"]["text"].as_str() {
            return Some(s.to_string());
        }
    }
    None
}

fn extract_snapshot(v: &Value) -> Option<String> {
    if let Some(s) = v["text"].as_str() {
        return Some(s.to_string());
    }
    if let Some(s) = v["content"].as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = v["content"].as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|b| {
                if let Some(s) = b.as_str() {
                    Some(s)
                } else if b["type"].as_str() == Some("text") {
                    b["text"].as_str()
                } else {
                    None
                }
            })
            .collect();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

pub fn extract_assistant_parts(event: &Value) -> (String, Option<String>) {
    let msg = if event["message"].is_object() {
        &event["message"]
    } else if event["data"]["message"].is_object() {
        &event["data"]["message"]
    } else {
        event
    };

    let mut thinking_parts: Vec<String> = Vec::new();
    if let Some(r) = msg["reasoning_content"]
        .as_str()
        .or_else(|| msg["reasoning"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        thinking_parts.push(r.to_string());
    }

    if let Some(s) = msg["content"].as_str() {
        let thinking = if thinking_parts.is_empty() {
            None
        } else {
            Some(thinking_parts.join("\n\n"))
        };
        return (s.to_string(), thinking);
    }

    if let Some(arr) = msg["content"].as_array() {
        let mut text_parts: Vec<&str> = Vec::new();
        for b in arr {
            if let Some(s) = b.as_str() {
                text_parts.push(s);
            } else {
                match b["type"].as_str() {
                    Some("text") => {
                        if let Some(s) = b["text"].as_str() {
                            text_parts.push(s);
                        }
                    }
                    Some("thinking") | Some("reasoning") => {
                        if let Some(s) = b["thinking"]
                            .as_str()
                            .or_else(|| b["reasoning"].as_str())
                            .or_else(|| b["text"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            thinking_parts.push(s.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        let thinking = if thinking_parts.is_empty() {
            None
        } else {
            Some(thinking_parts.join("\n\n"))
        };
        return (text_parts.join(""), thinking);
    }

    let text = event["text"].as_str().unwrap_or("").to_string();
    let thinking = if thinking_parts.is_empty() {
        None
    } else {
        Some(thinking_parts.join("\n\n"))
    };
    (text, thinking)
}

fn parse_workspace_entry(w: &Value) -> Option<DshWorkspaceInfo> {
    let path = w["path"]
        .as_str()
        .or_else(|| w["cwd"].as_str())
        .or_else(|| w["root"].as_str())?;
    if path.trim().is_empty() {
        return None;
    }
    let id = w["workspaceId"]
        .as_str()
        .or_else(|| w["id"].as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(path)
        .to_string();
    let name = w["title"]
        .as_str()
        .or_else(|| w["name"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
                .to_string()
        });
    Some(DshWorkspaceInfo {
        id,
        name,
        path: path.to_string(),
        session_ids: w["sessionIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        archived: is_archived(w),
    })
}

/// Apply one DSH 0.3.x `workspace/follow` frame (`baseline`/`replace`/`upsert`/`remove`/`order`).
pub fn apply_workspace_follow_frame(list: &mut Vec<DshWorkspaceInfo>, frame: &Value) {
    match frame["type"].as_str() {
        Some("baseline") | Some("replace") => {
            if let Some(arr) = frame["value"]["items"]
                .as_array()
                .or_else(|| frame["value"]["workspaces"].as_array())
                .or_else(|| frame["items"].as_array())
                .or_else(|| frame["workspaces"].as_array())
            {
                *list = arr.iter().filter_map(parse_workspace_entry).collect();
            }
        }
        Some("upsert") => {
            if let Some(entry) = parse_workspace_entry(&frame["workspace"]) {
                if let Some(existing) = list.iter_mut().find(|w| w.id == entry.id) {
                    *existing = entry;
                } else {
                    list.push(entry);
                }
            }
        }
        Some("remove") => {
            if let Some(wid) = frame["workspaceId"]
                .as_str()
                .or_else(|| frame["id"].as_str())
            {
                list.retain(|w| w.id != wid);
            }
        }
        Some("order") => {
            if let Some(ids) = frame["workspaceIds"].as_array() {
                let mut remaining = std::mem::take(list);
                let mut ordered = Vec::with_capacity(remaining.len());
                for id_val in ids {
                    if let Some(id) = id_val.as_str() {
                        if let Some(pos) = remaining.iter().position(|w| w.id == id) {
                            ordered.push(remaining.remove(pos));
                        }
                    }
                }
                ordered.extend(remaining);
                *list = ordered;
            }
        }
        Some("archived") | Some("pinned") => {}
        None => {
            if let Some(arr) = frame["value"]["items"]
                .as_array()
                .or_else(|| frame["value"]["workspaces"].as_array())
                .or_else(|| frame["items"].as_array())
                .or_else(|| frame["workspaces"].as_array())
            {
                *list = arr.iter().filter_map(parse_workspace_entry).collect();
            }
        }
        _ => {}
    }
}

// Only surface text belongs in the supervisor transcript. Never include tool inputs,
// results, internal reasoning or events replaced by later edits.
#[derive(Debug, Serialize)]
pub struct TranscriptMessage {
    role: &'static str,
    content: String,
}

enum TranscriptEdit {
    Replace(u64, u64),
    Append(u64, TranscriptMessage),
}

fn transcript_edits(records: &[Value]) -> Vec<TranscriptEdit> {
    let mut edits = Vec::new();
    for record in records {
        let e = &record["event"];
        let op = &e["surfaceOp"];
        if op["op"] == "replace" {
            if let (Some(a), Some(b)) = (op["startSeq"].as_u64(), op["endSeq"].as_u64()) {
                edits.push(TranscriptEdit::Replace(a, b));
            }
        }
        let (role, msg) = match e["type"].as_str() {
            Some("user/message")
                if e["data"]["source"]["kind"]
                    .as_str()
                    .is_none_or(|kind| kind == "user") =>
            {
                ("user", &e["data"])
            }
            Some("assistant/message") => ("assistant", e),
            _ => continue,
        };
        let (text, _) = extract_assistant_parts(msg);
        let text = if role == "assistant" {
            super::llm::split_thinking_and_content(&text, None).0
        } else {
            text
        };
        if !text.trim().is_empty() {
            edits.push(TranscriptEdit::Append(
                e["seq"].as_u64().unwrap_or_default(),
                TranscriptMessage {
                    role,
                    content: text,
                },
            ));
        }
    }
    edits
}

fn replay_transcript(pages: Vec<Vec<TranscriptEdit>>) -> Vec<TranscriptMessage> {
    let mut messages = Vec::new();
    for edit in pages.into_iter().rev().flatten() {
        match edit {
            TranscriptEdit::Replace(a, b) => messages.retain(|(n, _)| !(a..=b).contains(n)),
            TranscriptEdit::Append(seq, msg) => messages.push((seq, msg)),
        }
    }
    messages.into_iter().map(|(_, msg)| msg).collect()
}

pub fn render_transcript(messages: &[TranscriptMessage]) -> String {
    if messages.is_empty() {
        return "这段 DSH 历史中没有可显示的文字消息。".into();
    }
    messages
        .iter()
        .map(|msg| {
            let role = if msg.role == "user" { "用户" } else { "DSH" };
            format!("**{role}**\n\n{}", msg.content)
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn is_archived(value: &Value) -> bool {
    value["archived"] == true || value["isArchived"] == true || !value["archivedAt"].is_null()
}

fn is_blank_session(session: &Value, values: &Value) -> bool {
    values["sessionListMetadata"]["blank"] == true || session["blank"] == true
}

fn session_id(value: &Value) -> Option<&str> {
    value["sessionId"]
        .as_str()
        .or_else(|| value["id"].as_str())
        .filter(|id| !id.is_empty())
}

pub fn parse_session_list(val: &Value, limit: usize) -> Vec<DshSessionSummary> {
    let arr = activity::session_rows(val).unwrap_or_default();

    let running_parents = activity::running_parents(arr);
    let mut catalog = HashMap::new();
    for parent in arr {
        let Some(parent_id) = session_id(parent) else {
            continue;
        };
        if let Some(items) = activity::subagent_catalog_items(parent) {
            for child in items {
                if let Some(id) = activity::catalog_child_id(child) {
                    catalog.insert(id, (parent_id, child["label"].as_str()));
                }
            }
        }
    }

    arr.iter()
        .filter_map(|s| {
            let id = session_id(s)?;
            let values = &s["projections"]["values"];
            if is_archived(s) || is_archived(values) {
                return None;
            }
            let active = running_parents.contains(id)
                || s["running"]
                    .as_bool()
                    .or_else(|| s["active"].as_bool())
                    .unwrap_or(false);
            if !active && is_blank_session(s, values) {
                return None;
            }
            let parent = catalog.get(id);
            let is_subagent = match s["origin"].as_str() {
                Some(origin) => origin == "subagent",
                None => parent.is_some() || values["subagent"].is_object(),
            };
            let parent_session_id = if is_subagent {
                s["parentSessionId"]
                    .as_str()
                    .or_else(|| parent.map(|p| p.0))
                    .map(str::to_owned)
            } else {
                None
            };
            let label = if is_subagent {
                [parent.and_then(|p| p.1), values["subagent"]["label"].as_str()]
                    .into_iter()
                    .flatten()
                    .find(|v| !v.trim().is_empty())
            } else {
                None
            };
            let title = [label, values["title"].as_str(), s["title"].as_str()]
                .into_iter()
                .flatten()
                .map(str::trim)
                .find(|v| !matches!(*v, "" | "（无标题）" | "无标题"))
                .unwrap_or(if is_subagent { "协作任务" } else { "新对话" })
                .to_string();
            let updated_at = s["updatedAt"]
                .as_str()
                .or_else(|| s["lastActivityAt"].as_str())
                .map(str::to_owned)
                .or_else(|| {
                    s["updatedAt"]
                        .as_i64()
                        .and_then(DateTime::from_timestamp_millis)
                        .map(|dt| dt.to_rfc3339())
                });
            Some(DshSessionSummary {
                id: id.to_string(),
                title,
                is_subagent,
                parent_session_id,
                permission_preset: values["permissions"]["currentValue"]
                    .as_str()
                    .map(str::to_string),
                plan_mode: values["plan"]["active"].as_bool(),
                plan_pending: values["plan"]["pending"].as_bool().unwrap_or(false),
                cwd: activity::session_cwd(s).map(str::to_string),
                workspace_path: None,
                updated_at,
                active,
            })
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dsh_desktop_session_list_and_subagents() {
        let sample = json!({
            "items": [
                {
                    "sessionId": "session-abc",
                    "cwd": "E:\\dsh-bot",
                    "updatedAt": 1797692631000i64,
                    "running": false,
                    "projections": {
                        "values": {
                            "title": "修复切换工作目录的 bug",
                            "subagentCatalog": [{"id": "child-1", "label": "排查子任务"}]
                        }
                    }
                },
                {
                    "sessionId": "child-1",
                    "origin": "subagent",
                    "parentSessionId": "session-abc",
                    "running": true
                }
            ]
        });
        let list = parse_session_list(&sample, 10);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "修复切换工作目录的 bug");
        assert!(list[0].active);
        assert!(!list[0].is_subagent);
        assert_eq!(list[1].title, "排查子任务");
        assert!(list[1].is_subagent);
        assert_eq!(list[1].parent_session_id.as_deref(), Some("session-abc"));
    }

    #[test]
    fn archive_filters_members_without_removing_the_workspace_or_its_order() {
        let mut cache = WorkspaceCache::default();
        cache.apply(&json!({"type":"baseline","value":{
            "archivedSessionIds":["a"],
            "items":[{"workspaceId":"one","path":"p","sessionIds":["a"]},
                     {"workspaceId":"two","path":"q","sessionIds":["b"]}]
        }}));
        let rows = json!([{"sessionId":"a"},{"sessionId":"b"},
            {"sessionId":"child","origin":"subagent","parentSessionId":"a"}]);
        assert_eq!(cache.visible().len(), 2);
        assert_eq!(cache.sessions(&rows).len(), 1);
        assert_eq!(cache.sessions(&rows)[0].directory(), Some("q"));
        cache.apply(&json!({"type":"archived","archivedSessionIds":["a","b"]}));
        assert_eq!(cache.visible().len(), 2);
        assert!(cache.sessions(&rows).is_empty());
        cache.apply(&json!({"type":"archived","archivedSessionIds":[]}));
        assert_eq!(cache.visible().len(), 2);
        assert_eq!(cache.sessions(&rows).len(), 3);
        assert_eq!(cache.sessions(&rows)[0].directory(), Some("p"));
        cache.apply(&json!({"type":"archived","archivedSessionIds":["b"]}));
        cache.apply(&json!({"type":"baseline","value":{"items":[],"archivedSessionIds":[]}}));
        assert!(cache.archived_ids().is_empty());
        assert_eq!(cache.sessions(&rows)[1].directory(), None);
        let sessions = parse_session_list(
            &json!([
                {"sessionId":"a","archived":true},{"sessionId":"b"}
            ]),
            1,
        );
        assert_eq!(sessions[0].id, "b");
    }

    #[test]
    fn filters_blank_draft_sessions_and_parses_nested_subagent_catalog() {
        let sample = json!({
            "items": [
                {
                    "sessionId": "session-blank-removed-ws",
                    "cwd": "E:\\wechat_data",
                    "running": false,
                    "projections": {
                        "values": {
                            "title": null,
                            "sessionListMetadata": { "blank": true, "lastPromptAt": null }
                        }
                    }
                },
                {
                    "sessionId": "session-real",
                    "cwd": "E:\\wangzi",
                    "running": false,
                    "projections": {
                        "values": {
                            "title": "企业微信无法停止远程dsh",
                            "sessionListMetadata": { "blank": false, "lastPromptAt": 1798282246734i64 },
                            "subagentCatalog": {
                                "head": {
                                    "values": [
                                        { "childId": "child-nested", "label": "调研企微接口" }
                                    ]
                                }
                            }
                        }
                    }
                },
                {
                    "sessionId": "child-nested",
                    "cwd": "E:\\wangzi",
                    "running": false
                }
            ]
        });
        let list = parse_session_list(&sample, 10);
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|s| s.id != "session-blank-removed-ws"));
        assert_eq!(list[0].id, "session-real");
        assert!(!list[0].is_subagent);
        assert_eq!(list[1].id, "child-nested");
        assert!(list[1].is_subagent);
        assert_eq!(list[1].title, "调研企微接口");
        assert_eq!(list[1].parent_session_id.as_deref(), Some("session-real"));
    }

    #[test]
    fn workspace_cache_preserves_archived_across_replace_without_archived_field() {
        let mut cache = WorkspaceCache::default();
        cache.apply(&json!({"type":"baseline","value":{
            "archivedSessionIds":["s1"],
            "archivedWorkspaceIds":["ws-old"],
            "items":[
                {"workspaceId":"ws-old","path":"E:\\wechat_data"},
                {"workspaceId":"ws-live","path":"E:\\wangzi","sessionIds":["s2"]}
            ]
        }}));
        assert_eq!(cache.visible().len(), 1);
        assert_eq!(cache.visible()[0].id, "ws-live");
        cache.apply(&json!({"type":"replace","value":{
            "items":[
                {"workspaceId":"ws-live","path":"E:\\wangzi","sessionIds":["s1","s2"]}
            ]
        }}));
        assert!(cache.archived_ids().contains("s1"));
        assert_eq!(cache.visible().len(), 1);
    }

    #[test]
    fn history_preserves_roles_and_long_messages_across_page_edits() {
        let content = "甲".repeat(10000);
        let earlier = transcript_edits(&[
            json!({"event":{"seq":1,"type":"user/message","data":{"content":content}}}),
            json!({"event":{"seq":2,"type":"assistant/message","message":{"content":"old"}}}),
        ]);
        let latest = transcript_edits(&[json!({"event":{"seq":3,"type":"assistant/message",
                "surfaceOp":{"op":"replace","startSeq":2,"endSeq":2},
                "message":{"content":"new"}}})]);
        let messages = replay_transcript(vec![latest, earlier]);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, content);
        assert_eq!(messages[1].role, "assistant");
        assert_eq!(messages[1].content, "new");
        assert!(render_transcript(&messages).contains(&content));
    }

    #[test]
    fn applies_workspace_follow_frames() {
        let mut list = Vec::new();
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "baseline",
                "value": {
                    "items": [
                        { "workspaceId": "ws-1", "path": "E:\\dsh-bot", "title": "dsh-bot" }
                    ]
                }
            }),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "dsh-bot");
    }

    #[test]
    fn separates_thinking_and_text_in_dsh_assistant_message() {
        let ev = json!({
            "message": {
                "content": [
                    { "type": "thinking", "thinking": "internal plan" },
                    { "type": "text", "text": "最终结果" }
                ]
            }
        });
        let (text, thinking) = extract_assistant_parts(&ev);
        assert_eq!(text, "最终结果");
        assert_eq!(thinking.as_deref(), Some("internal plan"));
    }

    #[test]
    fn resolve_options_matches_voice_garbled_model_and_reports_ambiguous() {
        let catalog = DshOptionsCatalog {
            models: vec![
                DshModelEntry {
                    provider: "workbuddy-ai".into(),
                    group: "WorkBuddy".into(),
                    id: "workbuddy-ai/hy4.1-flash".into(),
                    name: "HY4.1 Flash".into(),
                    efforts: vec!["low".into(), "high".into()],
                },
                DshModelEntry {
                    provider: "other".into(),
                    group: "Other".into(),
                    id: "other/hy4.1-pro".into(),
                    name: "HY4.1 Pro".into(),
                    efforts: vec![],
                },
                DshModelEntry {
                    provider: "auto".into(),
                    group: "Auto".into(),
                    id: "auto/gpt-6-luna".into(),
                    name: "GPT-6 Luna".into(),
                    efforts: vec!["medium".into(), "high".into()],
                },
            ],
            permissions: vec![DshPermissionEntry {
                value: "workspace-write".into(),
                description: None,
            }],
        };

        // ASR garbled "workbuddy" -> "worker" still uniquely selects workbuddy-ai/hy4.1-flash.
        let opts = catalog
            .resolve_options(Some("HY4.1 worker"), None, Some("workspace-write"), None)
            .expect("should resolve voice-garbled workbuddy hy4.1");
        assert_eq!(opts.model.as_deref(), Some("workbuddy-ai/hy4.1-flash"));
        assert_eq!(opts.permission.as_deref(), Some("workspace-write"));

        // Ambiguous "hy4.1" lists both candidates.
        let err = catalog
            .resolve_options(Some("hy4.1"), None, None, None)
            .expect_err("ambiguous model should return candidates");
        assert!(err.contains("workbuddy-ai/hy4.1-flash"));
        assert!(err.contains("other/hy4.1-pro"));
    }
}
