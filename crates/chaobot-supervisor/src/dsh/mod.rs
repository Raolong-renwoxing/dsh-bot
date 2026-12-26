pub(crate) mod activity;

use anyhow::{Result, bail};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use regex::Regex;
use reqwest::header::{COOKIE, HOST, SET_COOKIE};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{RwLock, broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use uuid::Uuid;

static RE_DSH_WEB_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"dsh web:\s+(https?://\S+)").unwrap());

pub fn parse_dsh_launch_url(input: &str) -> (String, Option<String>) {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let token = parsed
            .query_pairs()
            .find(|(k, _)| k == "token")
            .map(|(_, v)| v.to_string())
            .filter(|s| !s.is_empty());
        let mut base = format!(
            "{}://{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or("127.0.0.1")
        );
        if let Some(port) = parsed.port() {
            base.push_str(&format!(":{port}"));
        }
        let path = parsed.path().trim_end_matches('/');
        if !path.is_empty() && path != "/" {
            base.push_str(path);
        }
        return (base, token);
    }
    (trimmed.trim_end_matches('/').to_string(), None)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClientRequestEnvelope<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    rpc_id: &'a str,
    method: &'a str,
    payload: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerResponseEnvelope {
    result: RemoteResultEnvelope,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum RemoteResultEnvelope {
    Ok { ok: bool, value: Value },
    Err { error: RemoteWireError },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RemoteWireError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Value,
}

impl std::fmt::Display for RemoteWireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum StreamClientMessage {
    Open {
        #[serde(rename = "streamId")]
        stream_id: String,
        endpoint: String,
        payload: Value,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum StreamServerMessage {
    Item {
        #[serde(rename = "streamId")]
        stream_id: String,
        #[serde(default)]
        value: Value,
    },
    Error {
        #[serde(rename = "streamId")]
        stream_id: String,
        error: RemoteWireError,
    },
    End {
        #[serde(rename = "streamId")]
        stream_id: String,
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
        event: String,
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

#[derive(Debug, Clone, Deserialize, Serialize)]
struct RemoteHostInfo {
    #[serde(default)]
    home: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RemoteEventOutcome {
    Next,
    Result {
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    Rejected {
        error: RemoteEventRejection,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteEventRejection {
    pub name: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone)]
pub enum DshInboundEvent {
    Ready {
        client_id: String,
        host_home: String,
    },
    Disconnected {
        reason: String,
    },
    Emit {
        event: String,
        args: Vec<Value>,
    },
    Waterfall {
        event: String,
        event_id: String,
        agent_id: String,
        request: Value,
    },
    CancelWaterfall {
        event_id: String,
    },
    StreamItem {
        stream_id: String,
        value: Value,
    },
    StreamEnded {
        stream_id: String,
        error: Option<String>,
    },
}

/// Manages a local `dsh web --no-open --port <port>` child process (Windows-first).
#[derive(Clone)]
pub struct DshProcessManager {
    child: Arc<tokio::sync::Mutex<Option<Child>>>,
}

impl Default for DshProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DshProcessManager {
    pub fn new() -> Self {
        Self {
            child: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub async fn start_managed(&self, dsh_command: &str, port: u16) -> Result<(String, String)> {
        self.stop().await;

        let args = vec![
            "web".to_string(),
            "--no-open".to_string(),
            "--port".to_string(),
            port.to_string(),
        ];

        let mut cmd = build_dsh_command(dsh_command, &args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            anyhow::anyhow!("启动 `{dsh_command} web` 失败（请确认已安装 DSH 且在 PATH 中）: {e}")
        })?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        *self.child.lock().await = Some(child);

        let (found_tx, found_rx) = oneshot::channel::<Result<(String, String)>>();
        let found_tx = Arc::new(Mutex::new(Some(found_tx)));

        if let Some(out) = stdout {
            let tx = found_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(caps) = RE_DSH_WEB_URL.captures(&line) {
                        let (base, tok) = parse_dsh_launch_url(&caps[1]);
                        if let Some(token) = tok {
                            if let Some(sender) = tx.lock().take() {
                                let _ = sender.send(Ok((base, token)));
                            }
                        }
                    }
                }
            });
        }

        if let Some(err) = stderr {
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(_line)) = lines.next_line().await {}
            });
        }

        match tokio::time::timeout(Duration::from_secs(45), found_rx).await {
            Ok(Ok(Ok(pair))) => Ok(pair),
            Ok(Ok(Err(err))) => Err(err),
            _ => bail!("等待 `dsh web` 输出启动链接超时（45s）"),
        }
    }

    pub async fn stop(&self) {
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            #[cfg(windows)]
            if let Some(pid) = child.id() {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut tk = Command::new("taskkill");
                tk.args(["/F", "/T", "/PID", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW);
                let _ = tk.status().await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

#[cfg(windows)]
fn build_dsh_command(command: &str, args: &[String]) -> Command {
    let lower = command.trim().to_ascii_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
        let mut c = Command::new(command);
        c.args(args);
        c
    } else {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command).args(args);
        c
    }
}

#[cfg(not(windows))]
fn build_dsh_command(command: &str, args: &[String]) -> Command {
    let mut c = Command::new(command);
    c.args(args);
    c
}

struct ActiveSession {
    base_url: String,
    authority: String,
    cookie_header: String,
    client_id: String,
    mux_tx: mpsc::UnboundedSender<String>,
    stop_tx: Option<oneshot::Sender<()>>,
}

/// Official DSH Web Remote API client (`/connect`, `POST /api/*`, `WS /api/remote.mux`).
pub struct DshWebClient {
    http: reqwest::Client,
    session: Arc<RwLock<Option<ActiveSession>>>,
    connected: Arc<AtomicBool>,
    events_tx: broadcast::Sender<DshInboundEvent>,
    stream_seq: AtomicU64,
    follow_streams: Arc<Mutex<HashMap<String, String>>>,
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
        let (events_tx, _) = broadcast::channel(512);
        Self {
            http,
            session: Arc::new(RwLock::new(None)),
            connected: Arc::new(AtomicBool::new(false)),
            events_tx,
            stream_seq: AtomicU64::new(1),
            follow_streams: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DshInboundEvent> {
        self.events_tx.subscribe()
    }

    pub async fn connect(
        self: &Arc<Self>,
        raw_url: &str,
        raw_token: Option<&str>,
    ) -> Result<(String, String)> {
        let (base_url, extracted_tok) = parse_dsh_launch_url(raw_url);
        if base_url.is_empty() {
            bail!("DSH Web 地址不能为空");
        }
        let token = raw_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(extracted_tok)
            .ok_or_else(|| anyhow::anyhow!("缺少 DSH 启动 Token"))?;

        self.disconnect().await;
        self.establish_once(&base_url, &token).await
    }

    pub async fn disconnect(&self) {
        self.connected.store(false, Ordering::SeqCst);
        self.follow_streams.lock().clear();
        if let Some(mut s) = self.session.write().await.take() {
            if let Some(stop) = s.stop_tx.take() {
                let _ = stop.send(());
            }
        }
    }

    async fn establish_once(
        self: &Arc<Self>,
        base_url: &str,
        token: &str,
    ) -> Result<(String, String)> {
        let parsed = url::Url::parse(base_url)?;
        let scheme = parsed.scheme();
        let host = parsed
            .host_str()
            .ok_or_else(|| anyhow::anyhow!("无效主机名"))?;
        let authority = match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.to_string(),
        };
        let connect_url = format!(
            "{base_url}/connect?token={}&interactions=answer",
            url::form_urlencoded::byte_serialize(token.as_bytes()).collect::<String>()
        );

        let res = self
            .http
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

        let (client_id, host_home) = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(msg) = read.next().await {
                if let Ok(Message::Text(text)) = msg {
                    if let Ok(StreamServerMessage::Item { stream_id, value }) =
                        serde_json::from_str::<StreamServerMessage>(&text)
                    {
                        if stream_id == events_stream_id {
                            if let Ok(RemoteEventFrame::Ready { client_id, host }) =
                                serde_json::from_value::<RemoteEventFrame>(value)
                            {
                                return Ok::<(String, String), anyhow::Error>((
                                    client_id, host.home,
                                ));
                            }
                        }
                    }
                }
            }
            bail!("DSH $events 连接在收到 ready 帧前已断开")
        })
        .await??;

        let (mux_tx, mut mux_rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        *self.session.write().await = Some(ActiveSession {
            base_url: base_url.to_string(),
            authority,
            cookie_header: cookie_pair,
            client_id: client_id.clone(),
            mux_tx,
            stop_tx: Some(stop_tx),
        });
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
                                disconnect_reason = c.map(|f| f.reason.to_string()).unwrap_or_else(|| "ws closed".into());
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
            me.follow_streams.lock().clear();
            let _ = me.session.write().await.take();
            let _ = me.events_tx.send(DshInboundEvent::Disconnected {
                reason: disconnect_reason,
            });
        });

        Ok((client_id, host_home))
    }

    pub async fn call_unary(&self, endpoint: &str, args: Value) -> Result<Value> {
        let (base_url, authority, cookie) = {
            let guard = self.session.read().await;
            let Some(s) = guard.as_ref() else {
                bail!("DSH 未连接");
            };
            (
                s.base_url.clone(),
                s.authority.clone(),
                s.cookie_header.clone(),
            )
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
            .http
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
            RemoteResultEnvelope::Ok { ok: true, value } => Ok(value),
            RemoteResultEnvelope::Err { error } => bail!("DSH RPC {endpoint} 失败: {error}"),
            RemoteResultEnvelope::Ok { value, .. } => {
                bail!("DSH RPC {endpoint} 返回异常: {value}")
            }
        }
    }

    pub async fn ensure_follow_session(&self, session_id: &str) -> Result<String> {
        if let Some(existing) = self.follow_streams.lock().get(session_id).cloned() {
            return Ok(existing);
        }
        let stream_id = format!(
            "s-session_follow-{}",
            self.stream_seq.fetch_add(1, Ordering::Relaxed)
        );
        let guard = self.session.read().await;
        let Some(s) = guard.as_ref() else {
            bail!("DSH 未连接");
        };
        let msg = StreamClientMessage::Open {
            stream_id: stream_id.clone(),
            endpoint: "session/follow".to_string(),
            payload: json!({
                "args": {
                    "request": {
                        "address": { "kind": "session", "sessionId": session_id },
                        "assistantStream": true,
                        "maxMessages": 2
                    }
                }
            }),
        };
        s.mux_tx
            .send(serde_json::to_string(&msg)?)
            .map_err(|_| anyhow::anyhow!("DSH mux channel closed"))?;
        self.follow_streams
            .lock()
            .insert(session_id.to_string(), stream_id.clone());
        Ok(stream_id)
    }

    pub async fn session_create(&self, cwd: Option<&str>) -> Result<String> {
        let req = match cwd.filter(|s| !s.trim().is_empty()) {
            Some(c) => json!({ "cwd": c.trim() }),
            None => json!({}),
        };
        let val = self
            .call_unary("session/create", json!({ "request": req }))
            .await?;
        let id = val["sessionId"]
            .as_str()
            .or_else(|| val["id"].as_str())
            .ok_or_else(|| anyhow::anyhow!("session/create 未返回 sessionId: {val}"))?;
        Ok(id.to_string())
    }

    pub async fn session_prompt(&self, session_id: &str, text: &str) -> Result<Value> {
        let request_id = format!("chaobot-{}", Uuid::new_v4().simple());
        self.call_unary(
            "session/prompt",
            json!({
                "request": {
                    "requestId": request_id,
                    "sessionId": session_id,
                    "mode": "queue",
                    "content": [{ "type": "text", "text": text }]
                }
            }),
        )
        .await
    }

    pub async fn session_cancel(&self, session_id: &str) -> Result<Value> {
        self.call_unary(
            "session/cancel",
            json!({ "request": { "sessionId": session_id } }),
        )
        .await
    }

    pub async fn reply_remote_event(
        &self,
        event_id: &str,
        outcome: RemoteEventOutcome,
    ) -> Result<()> {
        let client_id = {
            let guard = self.session.read().await;
            let Some(s) = guard.as_ref() else {
                bail!("DSH 未连接");
            };
            s.client_id.clone()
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
}
