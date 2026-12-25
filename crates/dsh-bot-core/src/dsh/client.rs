use anyhow::{bail, Result};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{COOKIE, HOST, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::config::parse_dsh_launch_url;
use crate::dsh::protocol::{
    ClientRequestEnvelope, RemoteEventFrame, RemoteEventOutcome, ServerResponseEnvelope,
    StreamClientMessage, StreamServerMessage,
};
use crate::dsh::types::{
    DirectoryEntryView, DirectoryListingView, DshInboundEvent, DshModelInfo,
    DshPermissionPresetInfo, DshSessionSummary, DshSkill, DshWorkspaceInfo,
};

struct ActiveSession {
    base_url: String,
    authority: String,
    cookie_header: String,
    client_id: String,
    host_home: String,
    mux_tx: mpsc::UnboundedSender<String>,
    stop_tx: Option<oneshot::Sender<()>>,
}

struct BridgeSession {
    id: u64,
    base_url: String,
    client_id: Arc<RwLock<String>>,
    host_home: Arc<RwLock<String>>,
    tx: mpsc::UnboundedSender<String>,
    pending_rpcs: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value>>>>>,
    stop_tx: Option<oneshot::Sender<()>>,
}

enum ActiveTransport {
    Http(ActiveSession),
    Bridge(BridgeSession),
}

/// Official DSH Web Remote API client using `/connect`, `POST /api/*`, and `WS /api/remote.mux`,
/// or a reverse WebSocket bridge hosted by the thin DSH Desktop Cordis plugin.
pub struct DshWebClient {
    http: reqwest::Client,
    http_local: reqwest::Client,
    session: Arc<RwLock<Option<ActiveTransport>>>,
    connected: Arc<AtomicBool>,
    events_tx: broadcast::Sender<DshInboundEvent>,
    stream_seq: AtomicU64,
    bridge_seq: AtomicU64,
    follow_streams: Arc<Mutex<HashMap<String, String>>>, // session_id -> stream_id
    workspaces_cache: Arc<RwLock<Vec<DshWorkspaceInfo>>>,
    desired_target: Arc<RwLock<Option<(String, String)>>>, // (base_url, launch_token)
    reconnect_stop: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

impl Default for DshWebClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DshWebClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        let http_local = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_default();
        let (events_tx, _) = broadcast::channel(512);
        Self {
            http,
            http_local,
            session: Arc::new(RwLock::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
            events_tx,
            stream_seq: AtomicU64::new(1),
            bridge_seq: AtomicU64::new(1),
            follow_streams: Arc::new(Mutex::new(HashMap::new())),
            workspaces_cache: Arc::new(RwLock::new(Vec::new())),
            desired_target: Arc::new(RwLock::new(None)),
            reconnect_stop: Arc::new(Mutex::new(None)),
        }
    }

    fn http_for(&self, url: &str) -> &reqwest::Client {
        if crate::config::is_loopback_url(url) {
            &self.http_local
        } else {
            &self.http
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DshInboundEvent> {
        self.events_tx.subscribe()
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub async fn connection_info(&self) -> Option<(String, String, String)> {
        let s = self.session.read().await;
        match s.as_ref()? {
            ActiveTransport::Http(a) => {
                Some((a.base_url.clone(), a.client_id.clone(), a.host_home.clone()))
            }
            ActiveTransport::Bridge(b) => {
                let cid = b.client_id.read().await.clone();
                let home = b.host_home.read().await.clone();
                Some((b.base_url.clone(), cid, home))
            }
        }
    }

    pub async fn workspaces_snapshot(&self) -> Vec<DshWorkspaceInfo> {
        self.workspaces_cache.read().await.clone()
    }

    /// Connect to a running `dsh web` instance using either `(base_url, token)` or a full launch URL.
    pub async fn connect(self: &Arc<Self>, raw_url: &str, raw_token: Option<&str>) -> Result<(String, String)> {
        let (base_url, extracted_tok) = parse_dsh_launch_url(raw_url);
        if base_url.is_empty() {
            bail!("DSH Web 地址不能为空");
        }
        let token = raw_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(extracted_tok)
            .ok_or_else(|| anyhow::anyhow!("缺少 DSH 启动 Token，请粘贴完整启动链接或填写 Token"))?;

        *self.desired_target.write().await = Some((base_url.clone(), token.clone()));
        self.disconnect_inner(false).await;
        self.establish_once(&base_url, &token).await
    }

    pub async fn disconnect(&self) {
        *self.desired_target.write().await = None;
        self.disconnect_inner(true).await;
    }

    async fn disconnect_inner(&self, stop_reconnector: bool) {
        if stop_reconnector {
            if let Some(tx) = self.reconnect_stop.lock().unwrap().take() {
                let _ = tx.send(());
            }
        }
        self.connected.store(false, Ordering::SeqCst);
        self.follow_streams.lock().unwrap().clear();
        if let Some(transport) = self.session.write().await.take() {
            match transport {
                ActiveTransport::Http(mut s) => {
                    if let Some(stop) = s.stop_tx.take() {
                        let _ = stop.send(());
                    }
                }
                ActiveTransport::Bridge(mut b) => {
                    if let Some(stop) = b.stop_tx.take() {
                        let _ = stop.send(());
                    }
                    let mut pending = b.pending_rpcs.lock().unwrap();
                    for (_, tx) in pending.drain() {
                        let _ = tx.send(Err(anyhow::anyhow!("DSH Desktop 桥接连接已断开")));
                    }
                }
            }
        }
    }

    /// Attach a reverse WebSocket connection opened by the thin `dsh-bot-desktop-bridge` Cordis plugin.
    pub async fn attach_bridge(
        self: &Arc<Self>,
        socket: axum::extract::ws::WebSocket,
    ) -> Result<(String, String)> {
        use axum::extract::ws::Message as AxumWsMsg;

        self.disconnect().await;

        let bridge_id = self.bridge_seq.fetch_add(1, Ordering::Relaxed);
        let default_home = dirs::home_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let client_id = Arc::new(RwLock::new("desktop-bridge".to_string()));
        let host_home = Arc::new(RwLock::new(default_home.clone()));
        let pending_rpcs: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        let (hello_tx, hello_rx) = oneshot::channel::<(String, String)>();
        let hello_tx = Arc::new(Mutex::new(Some(hello_tx)));

        *self.session.write().await = Some(ActiveTransport::Bridge(BridgeSession {
            id: bridge_id,
            base_url: "bridge://dsh-desktop".to_string(),
            client_id: client_id.clone(),
            host_home: host_home.clone(),
            tx: out_tx.clone(),
            pending_rpcs: pending_rpcs.clone(),
            stop_tx: Some(stop_tx),
        }));
        self.connected.store(true, Ordering::SeqCst);

        let (mut ws_tx, mut ws_rx) = socket.split();
        let me = self.clone();
        let cid_arc = client_id.clone();
        let home_arc = host_home.clone();
        let pending_arc = pending_rpcs.clone();
        let hello_arc = hello_tx.clone();

        tokio::spawn(async move {
            let mut ping_interval = tokio::time::interval(Duration::from_secs(25));
            ping_interval.tick().await;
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
                                        let home = frame["hostHome"]
                                            .as_str()
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or(&default_home)
                                            .to_string();
                                        *cid_arc.write().await = cid.clone();
                                        *home_arc.write().await = home.clone();
                                        let _ = me.events_tx.send(DshInboundEvent::Ready {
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
                                                        .unwrap_or("bridge RPC failed")
                                                        .to_string();
                                                    let _ = tx.send(Err(anyhow::anyhow!(msg)));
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
                                                        *cid_arc.write().await = cid.clone();
                                                        *home_arc.write().await = host.home.clone();
                                                        let _ = me.events_tx.send(DshInboundEvent::Ready {
                                                            client_id: cid.clone(),
                                                            host_home: host.home.clone(),
                                                        });
                                                        if let Some(tx) = hello_arc.lock().unwrap().take() {
                                                            let _ = tx.send((cid, host.home));
                                                        }
                                                    }
                                                    RemoteEventFrame::Emit { event, args } => {
                                                        let _ = me.events_tx.send(DshInboundEvent::Emit { event, args });
                                                    }
                                                    RemoteEventFrame::Waterfall { event, event_id, agent_id, request } => {
                                                        let _ = me.events_tx.send(DshInboundEvent::Waterfall { event, event_id, agent_id, request });
                                                    }
                                                    RemoteEventFrame::Cancel { event_id } => {
                                                        let _ = me.events_tx.send(DshInboundEvent::CancelWaterfall { event_id });
                                                    }
                                                }
                                            }
                                        } else if stream_id == "$workspaces" {
                                            me.update_workspaces_from_frame(&value).await;
                                        } else if !stream_id.is_empty() {
                                            let _ = me.events_tx.send(DshInboundEvent::StreamItem {
                                                stream_id: stream_id.to_string(),
                                                value,
                                            });
                                        }
                                    }
                                    "stream-end" => {
                                        if let Some(sid) = frame["streamId"].as_str() {
                                            let _ = me.events_tx.send(DshInboundEvent::StreamEnded {
                                                stream_id: sid.to_string(),
                                                error: None,
                                            });
                                        }
                                    }
                                    "stream-error" => {
                                        if let Some(sid) = frame["streamId"].as_str() {
                                            let err_msg = frame["error"]
                                                .as_str()
                                                .map(str::to_string)
                                                .unwrap_or_else(|| frame["error"].to_string());
                                            let _ = me.events_tx.send(DshInboundEvent::StreamEnded {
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
                    let _ = tx.send(Err(anyhow::anyhow!("DSH Desktop 桥接连接已断开")));
                }
            }

            let is_still_active = {
                let mut guard = me.session.write().await;
                if matches!(guard.as_ref(), Some(ActiveTransport::Bridge(b)) if b.id == bridge_id) {
                    *guard = None;
                    true
                } else {
                    false
                }
            };
            if is_still_active {
                me.connected.store(false, Ordering::SeqCst);
                me.follow_streams.lock().unwrap().clear();
                let _ = me.events_tx.send(DshInboundEvent::Disconnected {
                    reason: disconnect_reason,
                });
            }
        });

        match tokio::time::timeout(Duration::from_secs(10), hello_rx).await {
            Ok(Ok(pair)) => Ok(pair),
            _ => Ok((
                client_id.read().await.clone(),
                host_home.read().await.clone(),
            )),
        }
    }

    async fn establish_once(self: &Arc<Self>, base_url: &str, token: &str) -> Result<(String, String)> {
        let parsed = url::Url::parse(base_url)?;
        let scheme = parsed.scheme();
        let host = parsed.host_str().ok_or_else(|| anyhow::anyhow!("无效主机名"))?;
        let authority = match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        };
        let connect_url = format!(
            "{base_url}/connect?token={}&interactions=answer",
            url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
        );

        let res = self
            .http_for(&connect_url)
            .get(&connect_url)
            .header(HOST, &authority)
            .send()
            .await?;

        if res.status().as_u16() != 302 && !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            bail!("DSH /connect 鉴权失败 (HTTP {status}): {}", text.trim());
        }

        let cookie_pair = res
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .filter_map(|raw| raw.split(';').next().map(str::trim))
            .find(|pair| pair.starts_with("dsh-auth-"))
            .ok_or_else(|| anyhow::anyhow!("DSH /connect 未返回 dsh-auth Cookie"))?
            .to_string();

        let ws_scheme = if scheme == "https" { "wss" } else { "ws" };
        let path_prefix = parsed.path().trim_end_matches('/');
        let mux_url = format!("{ws_scheme}://{authority}{path_prefix}/api/remote.mux");

        let mut ws_req = mux_url.as_str().into_client_request()?;
        ws_req
            .headers_mut()
            .insert(COOKIE, HeaderValue::from_str(&cookie_pair)?);
        ws_req
            .headers_mut()
            .insert(HOST, HeaderValue::from_str(&authority)?);

        let (ws_stream, _) = tokio_tungstenite::connect_async(ws_req).await?;
        let (mut write, mut read) = ws_stream.split();

        let events_stream_id = "events-1".to_string();
        let open_events = StreamClientMessage::Open {
            stream_id: events_stream_id.clone(),
            endpoint: "$events".into(),
            payload: json!({ "args": {} }),
        };
        write
            .send(Message::Text(serde_json::to_string(&open_events)?.into()))
            .await?;

        // Wait up to 15s for `$events` ready frame
        let (client_id, host_home) = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(msg) = read.next().await {
                match msg? {
                    Message::Text(text) => {
                        let parsed_frame: StreamServerMessage = serde_json::from_str(&text)?;
                        match parsed_frame {
                            StreamServerMessage::Item { stream_id, value }
                                if stream_id == events_stream_id =>
                            {
                                let ev: RemoteEventFrame = serde_json::from_value(value)?;
                                if let RemoteEventFrame::Ready { client_id, host } = ev {
                                    return Ok::<(String, String), anyhow::Error>((client_id, host.home));
                                }
                            }
                            StreamServerMessage::Error { stream_id, error }
                                if stream_id == events_stream_id =>
                            {
                                bail!("$events 打开失败: {error}");
                            }
                            _ => {}
                        }
                    }
                    Message::Ping(p) => {
                        let _ = write.send(Message::Pong(p)).await;
                    }
                    Message::Close(_) => bail!("WS 在 ready 前关闭"),
                    _ => {}
                }
            }
            bail!("WS 流提前结束")
        })
        .await??;

        let (mux_tx, mut mux_rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        // Also open `workspace/follow` quietly to keep workspaces cache fresh
        let ws_follow_id = format!("ws-follow-{}", self.stream_seq.fetch_add(1, Ordering::Relaxed));
        let open_ws_follow = StreamClientMessage::Open {
            stream_id: ws_follow_id.clone(),
            endpoint: "workspace/follow".into(),
            payload: json!({ "args": {} }),
        };
        let _ = mux_tx.send(serde_json::to_string(&open_ws_follow)?);

        *self.session.write().await = Some(ActiveTransport::Http(ActiveSession {
            base_url: base_url.to_string(),
            authority,
            cookie_header: cookie_pair,
            client_id: client_id.clone(),
            host_home: host_home.clone(),
            mux_tx,
            stop_tx: Some(stop_tx),
        }));
        self.connected.store(true, Ordering::SeqCst);

        let _ = self.events_tx.send(DshInboundEvent::Ready {
            client_id: client_id.clone(),
            host_home: host_home.clone(),
        });

        let me = self.clone();
        tokio::spawn(async move {
            let disconnect_reason: String;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = write.close().await;
                        return;
                    }
                    Some(out) = mux_rx.recv() => {
                        if let Err(err) = write.send(Message::Text(out.into())).await {
                            disconnect_reason = format!("write error: {err}");
                            break;
                        }
                    }
                    incoming = read.next() => {
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                if let Ok(frame) = serde_json::from_str::<StreamServerMessage>(&text) {
                                    match frame {
                                        StreamServerMessage::Item { stream_id, value } => {
                                            if stream_id == events_stream_id {
                                                if let Ok(ev) = serde_json::from_value::<RemoteEventFrame>(value) {
                                                    match ev {
                                                        RemoteEventFrame::Ready { client_id, host } => {
                                                            let _ = me.events_tx.send(DshInboundEvent::Ready { client_id, host_home: host.home });
                                                        }
                                                        RemoteEventFrame::Emit { event, args } => {
                                                            let _ = me.events_tx.send(DshInboundEvent::Emit { event, args });
                                                        }
                                                        RemoteEventFrame::Waterfall { event, event_id, agent_id, request } => {
                                                            let _ = me.events_tx.send(DshInboundEvent::Waterfall { event, event_id, agent_id, request });
                                                        }
                                                        RemoteEventFrame::Cancel { event_id } => {
                                                            let _ = me.events_tx.send(DshInboundEvent::CancelWaterfall { event_id });
                                                        }
                                                    }
                                                }
                                            } else if stream_id == ws_follow_id {
                                                me.update_workspaces_from_frame(&value).await;
                                            } else {
                                                let _ = me.events_tx.send(DshInboundEvent::StreamItem { stream_id, value });
                                            }
                                        }
                                        StreamServerMessage::Error { stream_id, error } => {
                                            if stream_id == events_stream_id {
                                                disconnect_reason = format!("$events error: {error}");
                                                break;
                                            }
                                            let _ = me.events_tx.send(DshInboundEvent::StreamEnded {
                                                stream_id,
                                                error: Some(error.to_string()),
                                            });
                                        }
                                        StreamServerMessage::End { stream_id } => {
                                            if stream_id == events_stream_id {
                                                disconnect_reason = "$events ended".into();
                                                break;
                                            }
                                            let _ = me.events_tx.send(DshInboundEvent::StreamEnded { stream_id, error: None });
                                        }
                                    }
                                }
                            }
                            Some(Ok(Message::Ping(p))) => {
                                let _ = write.send(Message::Pong(p)).await;
                            }
                            Some(Ok(Message::Close(c))) => {
                                disconnect_reason = c
                                    .map(|f| f.reason.to_string())
                                    .unwrap_or_else(|| "ws closed".into());
                                break;
                            }
                            None => {
                                disconnect_reason = "ws stream eof".into();
                                break;
                            }
                            Some(Err(err)) => {
                                disconnect_reason = format!("ws error: {err}");
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }

            me.connected.store(false, Ordering::SeqCst);
            me.follow_streams.lock().unwrap().clear();
            let _ = me.session.write().await.take();
            let _ = me.events_tx.send(DshInboundEvent::Disconnected {
                reason: disconnect_reason,
            });
            me.spawn_reconnect_loop();
        });

        Ok((client_id, host_home))
    }

    fn spawn_reconnect_loop(self: &Arc<Self>) {
        let mut slot = self.reconnect_stop.lock().unwrap();
        if slot.is_some() {
            return;
        }
        let (stop_tx, mut stop_rx) = oneshot::channel();
        *slot = Some(stop_tx);
        drop(slot);

        let me = self.clone();
        tokio::spawn(async move {
            let delays = [1000u64, 2000, 4000, 8000, 10000];
            let mut attempt = 0usize;
            loop {
                let target = me.desired_target.read().await.clone();
                let Some((base_url, token)) = target else {
                    break;
                };
                if me.is_connected() {
                    break;
                }
                let wait = Duration::from_millis(delays[attempt.min(delays.len() - 1)]);
                attempt += 1;
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = tokio::time::sleep(wait) => {}
                }
                if me.establish_once(&base_url, &token).await.is_ok() {
                    break;
                }
            }
            let _ = me.reconnect_stop.lock().unwrap().take();
        });
    }

    async fn update_workspaces_from_frame(&self, frame: &Value) {
        let mut guard = self.workspaces_cache.write().await;
        apply_workspace_follow_frame(&mut guard, frame);
    }

    /// Call any unary DSH Remote endpoint (`POST /api/<endpoint>` or Desktop bridge RPC).
    pub async fn call_unary(&self, endpoint: &str, args: Value) -> Result<Value> {
        enum UnaryDispatch {
            Http(String, String, String),
            Bridge(
                String,
                Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value>>>>>,
                oneshot::Receiver<Result<Value>>,
            ),
        }

        let dispatch = {
            let guard = self.session.read().await;
            match guard.as_ref() {
                Some(ActiveTransport::Http(s)) => UnaryDispatch::Http(
                    s.base_url.clone(),
                    s.authority.clone(),
                    s.cookie_header.clone(),
                ),
                Some(ActiveTransport::Bridge(b)) => {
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
                        bail!("DSH Desktop 桥接通道已关闭");
                    }
                    UnaryDispatch::Bridge(rpc_id, pending, resp_rx)
                }
                None => bail!("DSH 未连接，请先在「DSH 连接」页启动、接入或连接桥接插件"),
            }
        };

        let (base_url, authority, cookie) = match dispatch {
            UnaryDispatch::Http(base, auth, cookie) => (base, auth, cookie),
            UnaryDispatch::Bridge(rpc_id, pending, resp_rx) => {
                return match tokio::time::timeout(Duration::from_secs(60), resp_rx).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(_)) => {
                        pending.lock().unwrap().remove(&rpc_id);
                        bail!("DSH Desktop 桥接 RPC {endpoint} 被取消")
                    }
                    Err(_) => {
                        pending.lock().unwrap().remove(&rpc_id);
                        bail!("DSH Desktop 桥接 RPC {endpoint} 超时")
                    }
                };
            }
        };

        let rpc_id = Uuid::new_v4().to_string();
        let url = format!("{base_url}/api/{endpoint}");
        let req_body = ClientRequestEnvelope {
            kind: "client-request",
            rpc_id: &rpc_id,
            method: endpoint,
            payload: json!({ "args": args }),
        };

        let res = self
            .http_for(&url)
            .post(&url)
            .header(HOST, &authority)
            .header(COOKIE, &cookie)
            .json(&req_body)
            .send()
            .await?;

        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            bail!("DSH RPC {endpoint} HTTP {status}: {}", body.trim());
        }

        let env: ServerResponseEnvelope = res.json().await?;
        match env.result {
            crate::dsh::protocol::RemoteResultEnvelope::Ok { ok: true, value } => Ok(value),
            crate::dsh::protocol::RemoteResultEnvelope::Err { error, .. } => {
                bail!("DSH RPC {endpoint} 失败: {error}")
            }
            crate::dsh::protocol::RemoteResultEnvelope::Ok { value, .. } => {
                bail!("DSH RPC {endpoint} 返回异常: {value}")
            }
        }
    }

    /// Open a logical stream over `/api/remote.mux` or Desktop bridge WebSocket.
    pub async fn open_stream(&self, endpoint: &str, args: Value) -> Result<String> {
        let stream_id = format!(
            "s-{}-{}",
            endpoint.replace('/', "_"),
            self.stream_seq.fetch_add(1, Ordering::Relaxed)
        );
        let guard = self.session.read().await;
        match guard.as_ref() {
            Some(ActiveTransport::Http(s)) => {
                let msg = StreamClientMessage::Open {
                    stream_id: stream_id.clone(),
                    endpoint: endpoint.to_string(),
                    payload: json!({ "args": args }),
                };
                s.mux_tx
                    .send(serde_json::to_string(&msg)?)
                    .map_err(|_| anyhow::anyhow!("DSH mux channel closed"))?;
                Ok(stream_id)
            }
            Some(ActiveTransport::Bridge(b)) => {
                let msg = json!({
                    "type": "stream-open",
                    "streamId": stream_id,
                    "endpoint": endpoint,
                    "args": args,
                })
                .to_string();
                b.tx.send(msg)
                    .map_err(|_| anyhow::anyhow!("DSH Desktop 桥接通道已关闭"))?;
                Ok(stream_id)
            }
            None => bail!("DSH 未连接"),
        }
    }

    pub async fn cancel_stream(&self, stream_id: &str) {
        let guard = self.session.read().await;
        match guard.as_ref() {
            Some(ActiveTransport::Http(s)) => {
                let msg = StreamClientMessage::Cancel {
                    stream_id: stream_id.to_string(),
                };
                if let Ok(text) = serde_json::to_string(&msg) {
                    let _ = s.mux_tx.send(text);
                }
            }
            Some(ActiveTransport::Bridge(b)) => {
                let msg = json!({
                    "type": "stream-cancel",
                    "streamId": stream_id,
                })
                .to_string();
                let _ = b.tx.send(msg);
            }
            None => {}
        }
    }

    /// Ensure a `session/follow` stream (with `assistantStream: true`) is active for `session_id`.
    pub async fn ensure_follow_session(&self, session_id: &str) -> Result<String> {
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

    pub fn lookup_session_for_stream(&self, stream_id: &str) -> Option<String> {
        self.follow_streams
            .lock()
            .unwrap()
            .iter()
            .find(|(_, sid)| sid.as_str() == stream_id)
            .map(|(session_id, _)| session_id.clone())
    }

    pub fn forget_follow_stream(&self, stream_id: &str) {
        self.follow_streams.lock().unwrap().retain(|_, v| v != stream_id);
    }

    pub async fn reply_remote_event(&self, event_id: &str, outcome: RemoteEventOutcome) -> Result<()> {
        let client_id = {
            let g = self.session.read().await;
            match g.as_ref() {
                Some(ActiveTransport::Http(s)) => s.client_id.clone(),
                Some(ActiveTransport::Bridge(b)) => b.client_id.read().await.clone(),
                None => bail!("DSH 未连接"),
            }
        };
        let _ = self
            .call_unary(
                "$events/result",
                json!({
                    "clientId": client_id,
                    "eventId": event_id,
                    "outcome": outcome,
                }),
            )
            .await?;
        Ok(())
    }

    // ---- Typed convenience RPCs ----

    /// A root chat must never silently fall back to a coding preset.
    pub(crate) async fn create_main_chat(&self) -> Result<String> {
        let request = json!({"agentPreset":"chat"});
        let val = self.call_unary("session/create", json!({"request":request})).await?;
        anyhow::ensure!(val["agentPreset"] == "chat", "DSH 未确认 chat 预设，请检查连接器版本和预设。");
        let id = val["sessionId"].as_str().filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("DSH 未返回主会话 ID"))?;
        Ok(id.to_owned())
    }

    pub async fn session_create(
        &self,
        workspace_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<String> {
        let req = if let Some(wid) = workspace_id.filter(|s| !s.trim().is_empty()) {
            json!({ "workspaceId": wid.trim() })
        } else if let Some(c) = cwd.filter(|s| !s.trim().is_empty()) {
            json!({ "cwd": c.trim() })
        } else {
            json!({})
        };
        let val = self.call_unary("session/create", json!({ "request": req })).await?;
        let id = val["sessionId"]
            .as_str()
            .or_else(|| val["id"].as_str())
            .ok_or_else(|| anyhow::anyhow!("session/create 未返回 sessionId: {val}"))?;
        Ok(id.to_string())
    }

    pub async fn session_prompt(&self, session_id: &str, text: &str, time_zone: Option<&str>) -> Result<Value> {
        let request_id = format!("dshbot-{}", Uuid::new_v4().simple());
        self.session_prompt_with_id(session_id,text,time_zone,&request_id).await
    }

    pub(crate) async fn session_prompt_with_id(&self, session_id:&str, text:&str, time_zone:Option<&str>,request_id:&str)->Result<Value>{
        let mut req = json!({
            "requestId": request_id,
            "sessionId": session_id,
            "mode": "queue",
            "content": [{ "type": "text", "text": text }]
        });
        if let Some(tz) = time_zone.filter(|s| !s.is_empty()) {
            req["clientTimeZone"] = json!(tz);
        }
        self.call_unary("session/prompt", json!({ "request": req })).await
    }

    pub async fn session_cancel(&self, session_id: &str) -> Result<Value> {
        self.call_unary("session/cancel", json!({ "request": { "sessionId": session_id } })).await
    }

    pub async fn session_rename(&self, session_id: &str, title: &str) -> Result<()> {
        self.call_unary(
            "session/rename",
            json!({ "request": { "sessionId": session_id, "title": title } }),
        ).await?;
        Ok(())
    }

    pub async fn session_select_model(
        &self,
        session_id: &str,
        provider: &str,
        model: &str,
        reasoning_effort: Option<&str>,
    ) -> Result<()> {
        let mut req = json!({
            "sessionId": session_id,
            "provider": provider,
            "model": model,
        });
        if let Some(re) = reasoning_effort.filter(|s| !s.is_empty()) {
            req["reasoningEffort"] = json!(re);
        }
        let _ = self.call_unary("session/selectModel", json!({ "request": req })).await?;
        Ok(())
    }

    // Child sessions cannot be resumed as ordinary chats.
    pub async fn session_list(&self, limit: usize) -> Result<Vec<DshSessionSummary>> {
        Ok(self.session_activity().await?.into_iter()
            .filter(|s| !s.is_subagent).take(limit).collect())
    }

    pub async fn session_activity(&self) -> Result<Vec<DshSessionSummary>> {
        let val = self.call_unary("session/list", json!({ "_request": {} })).await?;
        anyhow::ensure!(val.is_array() || val["sessions"].is_array() || val["items"].is_array(),
            "DSH 未返回有效的会话列表");
        Ok(parse_session_list(&val, usize::MAX))
    }

    pub async fn session_skills(&self, session_id: &str) -> Result<Vec<DshSkill>> {
        let val = self.call_unary("skills/list", json!({ "request": { "sessionId": session_id } })).await?;
        let items = val["skills"].as_array().ok_or_else(|| anyhow::anyhow!("无法读取这个对话的技能列表"))?;
        Ok(items.iter().filter_map(|s| serde_json::from_value::<DshSkill>(s.clone()).ok())
            .filter(|s| !s.name.is_empty() && !s.name.contains(char::is_whitespace)).collect())
    }

    pub async fn session_search(&self, query: &str) -> Result<Value> {
        self.call_unary("session/search", json!({ "request": { "query": query } })).await
    }

    pub async fn session_wait(&self, session_id: &str, timeout_ms: u64) -> Result<Value> {
        self.call_unary(
            "session/wait",
            json!({ "request": { "sessionId": session_id, "timeoutMs": timeout_ms } }),
        )
        .await
    }

    pub async fn permission_presets_catalog(&self) -> Result<Vec<DshPermissionPresetInfo>> {
        let val = self.call_unary("permissionPresets/catalog", json!({})).await?;
        let arr = val["options"]
            .as_array()
            .or_else(|| val["presets"].as_array())
            .cloned()
            .unwrap_or_default();
        Ok(arr
            .into_iter()
            .filter_map(|p| {
                let id = p["value"]
                    .as_str()
                    .or_else(|| p["id"].as_str())?
                    .to_string();
                let name = p["name"].as_str().unwrap_or(&id).to_string();
                Some(DshPermissionPresetInfo {
                    id,
                    name,
                    description: p["description"].as_str().map(str::to_string),
                })
            })
            .collect())
    }

    pub async fn permission_presets_set(&self, session_id: &str, preset: &str) -> Result<()> {
        let _ = self
            .call_unary(
                "permissionPresets/set",
                json!({ "request": { "sessionId": session_id, "preset": preset } }),
            )
            .await?;
        Ok(())
    }

    pub async fn models_catalog(&self) -> Result<Vec<DshModelInfo>> {
        let val = self.call_unary("models/catalog", json!({})).await?;
        Ok(parse_models_catalog(&val))
    }

    pub async fn commands_execute(&self, session_id: &str, line: &str) -> Result<Value> {
        self.call_unary(
            "commands/execute",
            json!({ "agent": session_id, "line": line, "submittedAttachments": [] }),
        )
        .await
        .and_then(|value| match value["result"]["kind"].as_str() {
            Some("success") => Ok(value),
            Some("error") => bail!("{}", value["result"]["text"].as_str().unwrap_or("DSH 未执行此操作")),
            _ => bail!("当前 DSH 不支持这个命令，请检查会话状态和插件"),
        })
    }

    pub async fn directory_picker_list(&self, path: Option<&str>) -> Result<DirectoryListingView> {
        let args = match path.filter(|s| !s.trim().is_empty()) {
            Some(p) => json!({ "path": p }),
            None => json!({}),
        };
        let val = self.call_unary("directoryPicker/list", args).await?;
        let crumbs = val["crumbs"].as_array().cloned().unwrap_or_default();
        let parent = if crumbs.len() >= 2 {
            crumbs[crumbs.len() - 2]["path"].as_str().map(str::to_string)
        } else {
            None
        };
        let entries = val["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e["isDirectory"].as_bool().unwrap_or(true))
            .filter_map(|e| {
                Some(DirectoryEntryView {
                    name: e["name"].as_str()?.to_string(),
                    path: e["path"].as_str()?.to_string(),
                })
            })
            .collect();
        Ok(DirectoryListingView {
            path: val["path"].as_str().unwrap_or("").to_string(),
            parent,
            entries,
        })
    }

    /// Register this Bot App's built-in Streamable-HTTP MCP server into a running external `dsh web`
    /// via `settings/describe` + `settings/mutate` (namespace `mcp-manager` / `mcp`).
    pub async fn register_mcp_server(&self, mcp_url: &str, token: &str) -> Result<String> {
        let desc = self.call_unary("settings/describe", json!({})).await?;
        let ns = desc["namespaces"]
            .as_array()
            .and_then(|arr| {
                arr.iter().find_map(|n| {
                    let key = n["ns"].as_str()?;
                    if key.contains("mcp") { Some(key.to_string()) } else { None }
                })
            })
            .unwrap_or_else(|| "mcp-manager".to_string());

        let server_entry = json!({
            "transport": "streamable-http",
            "url": mcp_url,
            "headers": {
                "Authorization": format!("Bearer {token}")
            },
            "enabled": true
        });
        let ops = json!([
            {
                "op": "set",
                "path": ["servers", "dsh-bot"],
                "value": server_entry
            }
        ]);
        let _ = self.call_unary("settings/mutate", json!({ "ns": ns, "ops": ops })).await?;
        Ok(ns)
    }

    pub async fn schedule_catalog(&self) -> Result<Vec<Value>> {
        let val = self.call_unary("schedule/catalog", json!({})).await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn schedule_create(&self, request: Value) -> Result<Value> {
        self.call_unary("schedule/create", json!({ "request": request })).await
    }

    pub async fn schedule_edit(&self, request: Value) -> Result<Value> {
        self.call_unary("schedule/edit", json!({ "request": request })).await
    }

    pub async fn schedule_run(&self, id: &str) -> Result<Value> {
        self.call_unary("schedule/run", json!({ "request": { "id": id } })).await
    }
}

/// Parse `models/catalog` responses from DSH 0.3.x (`groups` + `default`) and legacy `providers` shapes.
pub fn parse_models_catalog(val: &Value) -> Vec<DshModelInfo> {
    let mut out = Vec::new();
    let groups = val["groups"]
        .as_array()
        .or_else(|| val["providers"].as_array())
        .or_else(|| val.as_array());

    if let Some(providers) = groups {
        for p in providers {
            let pid = p["id"]
                .as_str()
                .or_else(|| p["provider"].as_str())
                .unwrap_or("");
            if let Some(models) = p["models"].as_array() {
                for m in models {
                    let mid = m["id"]
                        .as_str()
                        .or_else(|| m["model"].as_str())
                        .unwrap_or("");
                    if mid.is_empty() {
                        continue;
                    }
                    let name = m["name"].as_str().unwrap_or(mid).to_string();
                    out.push(DshModelInfo {
                        provider: pid.to_string(),
                        model: mid.to_string(),
                        name,
                    });
                }
            } else if let Some(mid) = p["model"].as_str() {
                let name = p["name"].as_str().unwrap_or(mid).to_string();
                out.push(DshModelInfo {
                    provider: pid.to_string(),
                    model: mid.to_string(),
                    name,
                });
            }
        }
    }

    if let Some(def) = val.get("default") {
        let pid = def["provider"].as_str().unwrap_or("").trim();
        let mid = def["model"].as_str().unwrap_or("").trim();
        if !pid.is_empty()
            && !mid.is_empty()
            && !out.iter().any(|m| m.provider == pid && m.model == mid)
        {
            out.push(DshModelInfo {
                provider: pid.to_string(),
                model: mid.to_string(),
                name: format!("{mid} (默认)"),
            });
        }
    }

    out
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
            std::path::Path::new(path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
                .to_string()
        });
    Some(DshWorkspaceInfo {
        id,
        name,
        path: path.to_string(),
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

fn session_id(value: &Value) -> Option<&str> {
    value["sessionId"].as_str().or_else(|| value["id"].as_str()).filter(|id| !id.is_empty())
}

/// DSH stores child task names separately from ordinary conversation titles.
pub fn parse_session_list(val: &Value, limit: usize) -> Vec<DshSessionSummary> {
    let arr = val["sessions"].as_array().or_else(|| val["items"].as_array())
        .or_else(|| val.as_array()).map(Vec::as_slice).unwrap_or_default();
    let mut catalog = HashMap::new();
    for parent in arr {
        let Some(parent_id) = session_id(parent) else { continue };
        if let Some(items) = parent["projections"]["values"]["subagentCatalog"].as_array() {
            for child in items {
                if let Some(id) = session_id(child) {
                    catalog.insert(id, (parent_id, child["label"].as_str()));
                }
            }
        }
    }
    arr.iter().filter_map(|s| {
        let id = session_id(s)?;
        let values = &s["projections"]["values"];
        let parent = catalog.get(id);
        // Forked sessions may inherit a descriptor. Explicit origin wins.
        let is_subagent = match s["origin"].as_str() {
            Some(origin) => origin == "subagent",
            None => parent.is_some() || values["subagent"].is_object(),
        };
        let parent_session_id = if is_subagent {
            s["parentSessionId"].as_str().or_else(|| parent.map(|p| p.0)).map(str::to_owned)
        } else { None };
        let label = if is_subagent {
            [parent.and_then(|p| p.1), values["subagent"]["label"].as_str()]
                .into_iter().flatten().find(|v| !v.trim().is_empty())
        } else { None };
        let title = [label, values["title"].as_str(), s["title"].as_str()]
            .into_iter().flatten().map(str::trim)
            .find(|v| !matches!(*v, "" | "（无标题）" | "无标题"))
            .unwrap_or(if is_subagent { "协作任务" } else { "新对话" }).to_string();
        let updated_at = s["updatedAt"].as_str().or_else(|| s["lastActivityAt"].as_str())
            .map(str::to_owned).or_else(|| s["updatedAt"].as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis).map(|dt| dt.to_rfc3339()));
        Some(DshSessionSummary {
            id: id.to_string(),
            title,
            is_subagent,
            parent_session_id,
            permission_preset: values["permissions"]["currentValue"].as_str().map(str::to_string),
            plan_mode: values["plan"]["active"].as_bool(),
            plan_pending: values["plan"]["pending"].as_bool().unwrap_or(false),
            cwd: values["workingDirectory"].as_str().filter(|v| !v.is_empty())
                .or_else(|| s["cwd"].as_str()).or_else(|| s["projectPath"].as_str()).map(str::to_string),
            updated_at,
            active: s["running"].as_bool().or_else(|| s["active"].as_bool()).unwrap_or(false),
        })
    }).take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dsh_030_session_list_summary() {
        let sample = json!({
            "items": [
                {
                    "sessionId": "session-abc",
                    "cwd": "E:\\dsh-bot",
                    "updatedAt": 1797692631000i64,
                    "running": true,
                    "projections": {
                        "kind": "cached",
                        "asOfSeq": 5,
                        "values": {
                            "title": "修复切换工作目录的 bug"
                        }
                    }
                },
                {
                    "sessionId": "session-legacy",
                    "title": "旧版标题",
                    "updatedAt": "2026-12-19T10:00:00Z",
                    "active": false
                }
            ]
        });
        let list = parse_session_list(&sample, 10);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "session-abc");
        assert_eq!(list[0].title, "修复切换工作目录的 bug");
        assert_eq!(list[0].cwd.as_deref(), Some("E:\\dsh-bot"));
        assert!(list[0].active);
        assert!(list[0].updated_at.as_deref().unwrap_or("").starts_with("2026-"));
        assert_eq!(list[1].title, "旧版标题");
    }

    #[test]
    fn child_names_and_session_controls_come_from_dsh_projections() {
        let sample = json!({"items": [
            {"sessionId":"a","origin":"subagent","parentSessionId":"root","running":true},
            {"sessionId":"b","origin":"subagent","parentSessionId":"root",
                "projections":{"values":{"subagent":{"label":"调研发布日历"},"title":"继承的主标题"}}},
            {"sessionId":"root","cwd":"old","projections":{"values":{
                "title":"调研模型发布计划","workingDirectory":"effective","plan":{"active":true,"pending":false},
                "permissions":{"currentValue":"workspace-write"},
                "subagentCatalog":[{"id":"a","label":"调研美国模型发布计划"}]}}},
            {"sessionId":"side","origin":"side","parentSessionId":"root","title":"旁支对话",
                "projections":{"values":{"title":"","subagent":{"label":"继承的子任务"}}}}
        ]});
        let list = parse_session_list(&sample, 10);
        assert_eq!(parse_session_list(&sample, 1)[0].title, "调研美国模型发布计划");
        assert_eq!(list[0].parent_session_id.as_deref(), Some("root"));
        assert!(list[0].active && list[0].is_subagent);
        assert_eq!(list[1].title, "调研发布日历");
        assert_eq!(list[2].permission_preset.as_deref(), Some("workspace-write"));
        assert_eq!(list[2].plan_mode, Some(true));
        assert_eq!(list[2].cwd.as_deref(), Some("effective"));
        assert!(!list[3].is_subagent);
        assert_eq!(list[3].title, "旁支对话");
    }

    #[test]
    fn applies_dsh_030_workspace_follow_frames() {
        let mut list = Vec::new();
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "baseline",
                "value": {
                    "items": [
                        { "workspaceId": "ws-1", "path": "E:\\dsh-bot", "title": "dsh-bot", "sessionIds": [] },
                        { "workspaceId": "ws-2", "path": "E:\\projects\\alpha", "title": "alpha", "sessionIds": [] }
                    ],
                    "archivedSessionIds": [],
                    "pinnedSessionIds": []
                }
            }),
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "ws-1");
        assert_eq!(list[0].name, "dsh-bot");
        assert_eq!(list[1].id, "ws-2");

        // upsert update existing & insert new
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "upsert",
                "workspace": { "workspaceId": "ws-2", "path": "E:\\projects\\alpha", "title": "alpha-renamed" }
            }),
        );
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "upsert",
                "workspace": { "workspaceId": "ws-3", "path": "E:\\projects\\temp", "title": "temp" }
            }),
        );
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].name, "alpha-renamed");
        assert_eq!(list[2].id, "ws-3");

        // order
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "order",
                "workspaceIds": ["ws-3", "ws-1"]
            }),
        );
        assert_eq!(list[0].id, "ws-3");
        assert_eq!(list[1].id, "ws-1");
        assert_eq!(list[2].id, "ws-2");

        // remove
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "remove",
                "workspaceId": "ws-1"
            }),
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "ws-3");
        assert_eq!(list[1].id, "ws-2");

        // replace
        apply_workspace_follow_frame(
            &mut list,
            &json!({
                "type": "replace",
                "value": {
                    "items": [
                        { "workspaceId": "ws-9", "path": "E:\\projects\\gamma", "title": "gamma" }
                    ],
                    "archivedSessionIds": [],
                    "pinnedSessionIds": []
                }
            }),
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "ws-9");
        assert_eq!(list[0].name, "gamma");
    }

    #[test]
    fn parses_dsh_030_models_catalog_groups_and_default() {
        let sample = json!({
            "default": { "provider": "deepseek-official", "model": "deepseek-flash" },
            "routableProviders": ["deepseek-official"],
            "groups": [
                {
                    "id": "deepseek-official",
                    "name": "DeepSeek",
                    "models": [
                        { "id": "deepseek-chat", "name": "DeepSeek Chat" }
                    ]
                }
            ],
            "failures": []
        });
        let parsed = parse_models_catalog(&sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].provider, "deepseek-official");
        assert_eq!(parsed[0].model, "deepseek-chat");
        assert_eq!(parsed[0].name, "DeepSeek Chat");
        assert_eq!(parsed[1].model, "deepseek-flash");

        let empty_groups = json!({
            "default": { "provider": "deepseek-official", "model": "deepseek-flash" },
            "routableProviders": [],
            "groups": [],
            "failures": []
        });
        let parsed_empty = parse_models_catalog(&empty_groups);
        assert_eq!(parsed_empty.len(), 1);
        assert_eq!(parsed_empty[0].provider, "deepseek-official");
        assert_eq!(parsed_empty[0].model, "deepseek-flash");
    }
}
