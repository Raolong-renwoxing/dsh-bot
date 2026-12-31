use super::models::{
    ChatMessage, ConnectivityTestResult, StoredWeComConfig, TaskStatus, WsServerEvent,
};
use super::questions::{Inbox, Response, Route, ORIGIN};
use super::server::{handle_master_message, MasterMessageInput};
use super::state::BackendState;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

const URL: &str = "wss://openws.work.weixin.qq.com";
const UPLOAD_CHUNK_BYTES: usize = 512 * 1024;
const MAX_UPLOAD_BYTES: usize = 20 * 1024 * 1024;
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Result<T> = std::result::Result<T, &'static str>;

/// Pure-Rust RFC 1321 MD5 hex digest for WeCom `aibot_upload_media_init` integrity checks.
fn md5_hex(input: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | (!b & d), i),
                16..=31 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

async fn send(ws: &mut Socket, value: Value) -> Result<()> {
    timeout(
        Duration::from_secs(8),
        ws.send(Message::Text(value.to_string().into())),
    )
    .await
    .map_err(|_| "发送超时")?
    .map_err(|_| "连接已断开")
}

pub(super) async fn connect(url: &str, bot: &str, secret: &str) -> Result<Socket> {
    if bot.trim().is_empty() || secret.trim().is_empty() {
        return Err("请填写 Bot ID 和 Secret ID");
    }
    timeout(Duration::from_secs(12), async {
        let (mut ws, _) = connect_async(url)
            .await
            .map_err(|_| "无法连接企业微信服务器")?;
        let id = Uuid::new_v4().to_string();
        send(
            &mut ws,
            json!({
                "cmd":"aibot_subscribe","headers":{"req_id":id},
                "body":{"bot_id":bot.trim(),"secret":secret.trim()}
            }),
        )
        .await?;
        while let Some(Ok(frame)) = ws.next().await {
            if let Message::Text(text) = frame {
                let Ok(reply) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if !reply["errcode"].is_number()
                    || reply["headers"]["req_id"]
                        .as_str()
                        .is_some_and(|req| req != id)
                {
                    continue;
                }
                if reply["errcode"] != 0 {
                    return Err("鉴权失败，请检查 Bot ID 和 Secret ID");
                }
                return Ok(ws);
            }
        }
        Err("企业微信连接已断开")
    })
    .await
    .map_err(|_| "企业微信鉴权超时")?
}

pub async fn probe_wecom(bot: &str, secret: &str) -> ConnectivityTestResult {
    let start = Instant::now();
    let result = connect(URL, bot, secret).await;
    ConnectivityTestResult {
        ok: result.is_ok(),
        latency_ms: start.elapsed().as_millis() as u64,
        message: match result {
            Ok(mut ws) => {
                let _ = ws.close(None).await;
                "机器人鉴权成功"
            }
            Err(e) => e,
        }
        .into(),
        fix_hint: None,
    }
}

struct Incoming {
    typed: bool,
    sender: String,
    req: String,
    id: String,
    content: String,
    chat_id: String,
    chat_type: u8,
}

fn incoming(frame: &Value, cfg: &StoredWeComConfig) -> Option<Incoming> {
    if frame["cmd"] != "aibot_msg_callback" {
        return None;
    }
    let body = &frame["body"];
    let user = body["from"]["userid"].as_str()?.trim();
    let allowed = cfg.allowed_user_id.trim();
    if user.is_empty() || !matches!(allowed, "" | "*") && user != allowed {
        return None;
    }
    if !matches!(body["chattype"].as_str(), Some("single" | "group")) {
        return None;
    }
    let chat = if body["chattype"] == "group" {
        body["chatid"].as_str()?.trim()
    } else {
        ""
    };
    if body["chattype"] == "group" && chat.is_empty() {
        return None;
    }
    let content = match body["msgtype"].as_str()? {
        "text" => body["text"]["content"].as_str()?,
        "voice" => body["voice"]["content"].as_str()?,
        _ => "",
    };
    let req = frame["headers"]["req_id"].as_str()?.trim();
    if req.is_empty() {
        return None;
    }
    Some(Incoming {
        typed: body["msgtype"] == "text",
        sender: user.into(),
        req: req.into(),
        id: body["msgid"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(req)
            .into(),
        content: content.trim().into(),
        chat_id: if chat.is_empty() { user } else { chat }.into(),
        chat_type: if chat.is_empty() { 1 } else { 2 },
    })
}

fn response(req: &str, stream: &str, content: &str, finish: bool) -> Value {
    let mut bounded = content.to_owned();
    if bounded.len() > 20000 {
        bounded.truncate(bounded.floor_char_boundary(19950));
        bounded.push_str("\n…（回复过长，已截断）");
    }
    json!({"cmd":"aibot_respond_msg","headers":{"req_id":req},
           "body":{"msgtype":"stream","stream":{"id":stream,"content":bounded,"finish":finish}}})
}

struct FileUploadRequest {
    chat_id: String,
    chat_type: u8,
    path: PathBuf,
}

enum UploadPhase {
    Init,
    Chunk { upload_id: String, index: usize },
    Finish { upload_id: String },
    SendMsg { media_id: String },
}

struct FileUploadJob {
    chat_id: String,
    chat_type: u8,
    path: PathBuf,
    filename: String,
    media_type: &'static str,
    total_size: usize,
    md5: String,
    chunks: Vec<String>,
    phase: UploadPhase,
    in_flight: Option<(String, Instant)>,
    attempts: u8,
}

impl FileUploadJob {
    fn from_path(chat_id: String, chat_type: u8, path: &Path) -> std::result::Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
        if bytes.is_empty() {
            return Err("文件内容为空，无法上传企业微信。".into());
        }
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err("文件超过企业微信 20MB 上传上限。".into());
        }
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("attachment.bin")
            .to_string();
        let lower_name = filename.to_ascii_lowercase();
        let media_type = if bytes.len() <= 2 * 1024 * 1024
            && [".png", ".jpg", ".jpeg", ".gif", ".webp"]
                .iter()
                .any(|ext| lower_name.ends_with(ext))
        {
            "image"
        } else {
            "file"
        };
        let md5 = md5_hex(&bytes);
        let chunks: Vec<String> = bytes
            .chunks(UPLOAD_CHUNK_BYTES)
            .map(|c| base64::engine::general_purpose::STANDARD.encode(c))
            .collect();
        if chunks.len() > 100 {
            return Err("文件分片数超过企业微信 100 片限制。".into());
        }
        Ok(Self {
            chat_id,
            chat_type,
            path: path.to_path_buf(),
            filename,
            media_type,
            total_size: bytes.len(),
            md5,
            chunks,
            phase: UploadPhase::Init,
            in_flight: None,
            attempts: 0,
        })
    }

    fn build_frame(&mut self) -> Value {
        let req = Uuid::new_v4().simple().to_string();
        self.in_flight = Some((req.clone(), Instant::now()));
        self.attempts += 1;
        match &self.phase {
            UploadPhase::Init => json!({
                "cmd": "aibot_upload_media_init",
                "headers": { "req_id": req },
                "body": {
                    "type": self.media_type,
                    "filename": self.filename,
                    "total_size": self.total_size,
                    "total_chunks": self.chunks.len(),
                    "md5": self.md5,
                }
            }),
            UploadPhase::Chunk { upload_id, index } => json!({
                "cmd": "aibot_upload_media_chunk",
                "headers": { "req_id": req },
                "body": {
                    "upload_id": upload_id,
                    "chunk_index": *index,
                    "base64_data": self.chunks[*index],
                }
            }),
            UploadPhase::Finish { upload_id } => json!({
                "cmd": "aibot_upload_media_finish",
                "headers": { "req_id": req },
                "body": { "upload_id": upload_id }
            }),
            UploadPhase::SendMsg { media_id } => {
                if self.media_type == "image" {
                    json!({
                        "cmd": "aibot_send_msg",
                        "headers": { "req_id": req },
                        "body": {
                            "chatid": self.chat_id,
                            "chat_type": self.chat_type,
                            "msgtype": "image",
                            "image": { "media_id": media_id }
                        }
                    })
                } else {
                    json!({
                        "cmd": "aibot_send_msg",
                        "headers": { "req_id": req },
                        "body": {
                            "chatid": self.chat_id,
                            "chat_type": self.chat_type,
                            "msgtype": "file",
                            "file": { "media_id": media_id }
                        }
                    })
                }
            }
        }
    }

    fn on_ack(&mut self, frame: &Value) -> std::result::Result<bool, String> {
        self.in_flight = None;
        self.attempts = 0;
        let code = frame["errcode"].as_i64().unwrap_or(-1);
        if code != 0 {
            let errmsg = frame["errmsg"].as_str().unwrap_or("unknown");
            return Err(format!("企微接口返回错误 ({code}: {errmsg})"));
        }
        match &self.phase {
            UploadPhase::Init => {
                let upload_id = frame["body"]["upload_id"]
                    .as_str()
                    .or_else(|| frame["upload_id"].as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "企微未返回 upload_id".to_string())?
                    .to_string();
                self.phase = UploadPhase::Chunk { upload_id, index: 0 };
                Ok(false)
            }
            UploadPhase::Chunk { upload_id, index } => {
                let next = index + 1;
                if next < self.chunks.len() {
                    self.phase = UploadPhase::Chunk {
                        upload_id: upload_id.clone(),
                        index: next,
                    };
                } else {
                    self.phase = UploadPhase::Finish {
                        upload_id: upload_id.clone(),
                    };
                }
                Ok(false)
            }
            UploadPhase::Finish { .. } => {
                let media_id = frame["body"]["media_id"]
                    .as_str()
                    .or_else(|| frame["media_id"].as_str())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "企微未返回 media_id".to_string())?
                    .to_string();
                self.phase = UploadPhase::SendMsg { media_id };
                Ok(false)
            }
            UploadPhase::SendMsg { .. } => Ok(true),
        }
    }
}

// Keep the existing 512-message window across reconnects and app restarts.
// A receipt only proves acceptance. Never infer successful task completion from it.
pub(super) async fn claim_message(st: &BackendState, key: (String, String)) -> std::result::Result<bool, String> {
    st.commit(|state, _| {
        if state.wecom_receipts.contains(&key) {
            return Ok(false);
        }
        state.wecom_receipts.push_back(key);
        if state.wecom_receipts.len() > 512 {
            state.wecom_receipts.pop_front();
        }
        Ok(true)
    }).await
}

#[derive(Default)]
pub(super) struct ConversationState {
    jobs: JoinSet<(Value, Vec<(String, Delivery)>, Vec<FileUploadRequest>)>,
    chats: HashMap<(u8, String, String), Arc<Mutex<ChatContext>>>,
    // Retain destination and unacknowledged chunks across socket reconnects.
    deliveries: HashMap<String, Delivery>,
    file_uploads: VecDeque<FileUploadJob>,
    // Per-revision retry state prevents an unacknowledged push from
    // blocking unrelated approvals or newer results.
    notices: HashMap<String, (String, Instant, u8)>,
}

#[derive(Default)]
struct ChatContext {
    recent: Option<(String, usize)>,
    inbox: Arc<std::sync::Mutex<Inbox>>,
}

struct Delivery {
    task_id: String,
    route: Option<Route>,
    question: Option<String>,
    first_message: usize,
    chat_id: String,
    chat_type: u8,
    chunks: VecDeque<String>,
    in_flight: Option<(String, Instant)>,
    attempts: u8,
    blocker: Option<String>,
    files_queued: bool,
    shared: bool,
}

impl Delivery {
    fn new(msg: &Incoming, task_id: String, first_message: usize) -> Self {
        Self {
            task_id,
            route: None,
            question: None,
            first_message,
            chat_id: msg.chat_id.clone(),
            chat_type: msg.chat_type,
            chunks: VecDeque::new(),
            in_flight: None,
            attempts: 0,
            blocker: None,
            files_queued: false,
            shared: false,
        }
    }

    fn queue(&mut self, mut text: &str) {
        while !text.is_empty() {
            let (chunk, tail) = text.split_at(text.floor_char_boundary(3800.min(text.len())));
            self.chunks.push_back(chunk.to_owned());
            text = tail;
        }
    }

    fn queue_status(&mut self, task: &super::models::WorkerTask) {
        if self.blocker.as_deref() == Some(&task.updated_at)
            || !matches!(task.status, TaskStatus::WaitingApproval | TaskStatus::WaitingInput
                | TaskStatus::Paused | TaskStatus::Cancelled)
        {
            return;
        }
        let ds = task.display_state();
        let note = if ds.next_step.is_empty() {
            ds.label.to_owned()
        } else {
            format!("{} · {}", ds.label, ds.next_step)
        };
        self.blocker = (task.status != TaskStatus::Cancelled).then(|| task.updated_at.clone());
        self.queue(&format!("任务 {} {note}", task.id));
    }

    fn next_frame(&mut self) -> Option<Value> {
        let content = self.chunks.front()?;
        let req = Uuid::new_v4().simple().to_string();
        self.in_flight = Some((req.clone(), Instant::now()));
        self.attempts += 1;
        Some(json!({"cmd":"aibot_send_msg","headers":{"req_id":req},
            "body":{"chatid":self.chat_id,"chat_type":self.chat_type,
                "msgtype":"markdown","markdown":{"content":content}}}))
    }
}

impl ConversationState {
    fn acknowledge(&mut self, req: &str) {
        self.deliveries.retain(|_, delivery| {
            if delivery.in_flight.as_ref().is_some_and(|(id, _)| id == req) {
                delivery.in_flight = None;
                delivery.attempts = 0;
                delivery.chunks.pop_front();
                return delivery.blocker.is_some() || !delivery.chunks.is_empty();
            }
            true
        });
    }

    async fn enqueue_file(&mut self, st: &BackendState, req: FileUploadRequest) {
        match FileUploadJob::from_path(req.chat_id, req.chat_type, &req.path) {
            Ok(job) => self.file_uploads.push_back(job),
            Err(err) => {
                st.push_log(format!(
                    "WARN 企业微信准备上传文件 {} 失败：{err}",
                    req.path.display()
                ))
                .await;
            }
        }
    }

    async fn handle_upload_ack(
        &mut self,
        st: &BackendState,
        ws: &mut Socket,
        req: &str,
        frame: &Value,
    ) -> Result<bool> {
        let matches_front = self
            .file_uploads
            .front()
            .and_then(|j| j.in_flight.as_ref())
            .is_some_and(|(id, _)| id == req);
        if !matches_front {
            return Ok(false);
        }
        let outcome = self.file_uploads.front_mut().unwrap().on_ack(frame);
        match outcome {
            Ok(true) => {
                if let Some(done) = self.file_uploads.pop_front() {
                    st.push_log(format!(
                        "INFO 企业微信原生文件发送成功：{} ({})",
                        done.filename,
                        done.path.display()
                    ))
                    .await;
                }
            }
            Ok(false) => {}
            Err(err) => {
                if let Some(failed) = self.file_uploads.pop_front() {
                    st.push_log(format!(
                        "WARN 企业微信文件 {} 上传失败：{err}",
                        failed.filename
                    ))
                    .await;
                    let notice_req = Uuid::new_v4().simple().to_string();
                    let _ = send(
                        ws,
                        json!({
                            "cmd": "aibot_send_msg",
                            "headers": { "req_id": notice_req },
                            "body": {
                                "chatid": failed.chat_id,
                                "chat_type": failed.chat_type,
                                "msgtype": "markdown",
                                "markdown": {
                                    "content": format!("文件 `{}` 发送到企业微信失败（{err}），本机路径：`{}`", failed.filename, failed.path.display())
                                }
                            }
                        }),
                    )
                    .await;
                }
            }
        }
        self.flush_file_uploads(st, ws).await?;
        Ok(true)
    }

    async fn flush_file_uploads(&mut self, st: &BackendState, ws: &mut Socket) -> Result<()> {
        while let Some(job) = self.file_uploads.front_mut() {
            if job
                .in_flight
                .as_ref()
                .is_some_and(|(_, sent)| sent.elapsed() < Duration::from_secs(20))
            {
                break;
            }
            if job.attempts >= 3 {
                let failed = self.file_uploads.pop_front().unwrap();
                st.push_log(format!(
                    "WARN 企业微信文件 {} 上传超时重试耗尽，已放弃",
                    failed.filename
                ))
                .await;
                continue;
            }
            let frame = job.build_frame();
            send(ws, frame).await?;
            break;
        }
        Ok(())
    }

    async fn notify_owner(
        &mut self,
        st: &BackendState,
        cfg: &StoredWeComConfig,
        ws: &mut Socket,
    ) -> Result<()> {
        let Some(scope) = cfg.shared_scope() else { return Ok(()) };
        let state = st.state.read().await;
        self.notices.retain(|id, (key, _, _)| {
            state.mobile_outbox.get(key).is_some_and(|n| &n.id == id)
        });
        let ready = state.mobile_outbox.iter().filter(|(key, n)| {
            if n.scope != scope { return false; }
            // The live DSH question includes its own reply instructions.
            // After reconnect without the route, the persisted fallback applies.
            if let Some((task, _)) = key.split_once(':') {
                if self.deliveries.get(task).is_some_and(|d| d.question.is_some())
                    && state.tasks.iter().any(|t| t.id == task && t.status == TaskStatus::WaitingInput)
                {
                    return false;
                }
            }
            self.notices.get(&n.id).is_none_or(|(_,at,attempts)| {
                *attempts < 3 && at.elapsed() >= Duration::from_secs(30 * u64::from(*attempts))
            })
        }).min_by_key(|(key, n)| (self.notices.contains_key(&n.id), !key.starts_with("apr-"), n.seq));
        let Some((key, notice)) = ready else {return Ok(())};
        let key = key.clone();
        let notice = notice.clone();
        drop(state);
        if st.config.read().await.wecom != *cfg {return Ok(())}
        let frame = json!({"cmd":"aibot_send_msg","headers":{"req_id":notice.id},
            "body":{"chatid":cfg.allowed_user_id.trim(),"chat_type":1,
                "msgtype":"markdown","markdown":{"content":notice.body}}});
        send(ws,frame).await?;
        let attempts = self.notices.get(&notice.id).map_or(1, |(_,_,count)| count + 1);
        self.notices.insert(notice.id,(key,Instant::now(),attempts));
        if attempts == 3 {
            st.push_log("WARN 企业微信通知已尝试三次，未确认的提醒保留到重连。").await;
        }
        Ok(())
    }

    async fn flush(&mut self, st: &BackendState, ws: &mut Socket) -> Result<()> {
        let mut failed = Vec::new();
        let mut finished = Vec::new();
        let mut newly_queued_files: Vec<FileUploadRequest> = Vec::new();
        for (key, delivery) in &mut self.deliveries {
            let task = delivery.task_id.clone();
            let question = delivery.route.as_ref().and_then(|route| route.notice(&task));
            let current_alive = delivery.question.as_deref().is_some_and(|code| {
                delivery
                    .route
                    .as_ref()
                    .is_some_and(|route| route.is_alive(&task, code))
            });
            if delivery.question.is_some() && !current_alive {
                delivery.chunks.clear();
                delivery.in_flight = None;
                delivery.attempts = 0;
                delivery.question = None;
                delivery.blocker = None;
            }
            if delivery
                .in_flight
                .as_ref()
                .is_some_and(|(_, sent)| sent.elapsed() < Duration::from_secs(15))
            {
                continue;
            }
            if delivery.attempts >= 3 {
                if delivery.blocker.is_some() {
                    delivery.in_flight = None;
                    delivery.attempts = 0;
                    delivery.chunks.clear();
                    st.push_log(format!(
                        "WARN 企业微信任务 {task} 阻塞提醒未获确认，继续等待最终回复"
                    ))
                    .await;
                } else {
                    failed.push(key.clone());
                    continue;
                }
            }
            if delivery.chunks.is_empty() {
                let state = st.state.read().await;
                if let Some(reply) = state
                    .messages
                    .get("chaobot")
                    .and_then(|messages| task_replies(messages, &task, delivery.first_message).next())
                {
                    delivery.blocker = None;
                    if !delivery.shared { delivery.queue(reply); }
                    if !delivery.files_queued {
                        if let Some(active) = state.tasks.iter().find(|t| t.id == task) {
                            if active.deliver_files_to_wecom && !active.output_files.is_empty() {
                                delivery.files_queued = true;
                                for p in &active.output_files {
                                    newly_queued_files.push(FileUploadRequest {
                                        chat_id: delivery.chat_id.clone(),
                                        chat_type: delivery.chat_type,
                                        path: PathBuf::from(p),
                                    });
                                }
                            }
                        }
                    }
                    if delivery.shared { finished.push(key.clone()); continue; }
                } else if let Some(active) = state.tasks.iter().find(|t| t.id == task) {
                    if let Some((code, prompt)) = question.filter(|_| active.status == TaskStatus::WaitingInput) {
                        if delivery.question.as_ref() != Some(&code) {
                            delivery.blocker = Some(code.clone());
                            delivery.question = Some(code);
                            delivery.queue(&prompt);
                        }
                    } else if active.status != TaskStatus::WaitingInput || delivery.route.is_none() || active.reconciling() {
                        if !delivery.shared { delivery.queue_status(active); }
                        else if !active.active() { finished.push(key.clone()); }
                    }
                }
            }
            if let Some(frame) = delivery.next_frame() {
                send(ws, frame).await?;
            }
        }
        for key in finished { self.deliveries.remove(&key); }
        for key in failed {
            let Some(Delivery { task_id: task, .. }) = self.deliveries.remove(&key) else {
                continue;
            };
            st.push_log(format!(
                "WARN 企业微信任务 {task} 回传未获确认，请在主会话查看结果"
            ))
            .await;
        }
        for req in newly_queued_files {
            self.enqueue_file(st, req).await;
        }
        self.flush_file_uploads(st, ws).await?;
        Ok(())
    }
}

// A task can have many turns. Never deliver a prior answer or the dispatch card.
fn task_replies<'a>(messages: &'a [Arc<ChatMessage>], task: &'a str, first: usize)
    -> impl DoubleEndedIterator<Item = &'a str>
{
    messages.get(first..).unwrap_or_default().iter()
        .filter(move |msg| {
            msg.dispatch_task_id.as_deref() == Some(task)
                && msg.role == "assistant"
                && !msg.id.starts_with("ack-")
        })
        .map(|msg| msg.content.as_str())
}

fn result_page(mut text: &str, page: usize) -> String {
    let mut current = 1;
    while text.len() > 19000 {
        let (chunk, remaining) = text.split_at(text.floor_char_boundary(19000));
        if page == current {
            return format!("{chunk}\n\n发送「结果 {}」查看下一页。", current + 1);
        }
        current += 1;
        text = remaining;
    }
    if page == current {
        text.to_owned()
    } else {
        format!("共 {current} 页，请发送「结果 1」查看第一页。")
    }
}

async fn mobile_decision(st: &Arc<BackendState>, msg: &Incoming) -> Option<String> {
    let text = msg.content.as_str();
    let list = matches!(text,"审批"|"待审批");
    let (approve,code) = if list { (false,"") }
        else if let Some(c) = text.strip_prefix("批准 ") { (true,c) }
        else if let Some(c) = text.strip_prefix("拒绝 ") { (false,c) }
        else if matches!(text,"批准"|"同意"|"拒绝") { (false,"") }
        else {return None};
    let scope = super::routing::scope();
    if !msg.typed || msg.chat_type != 1 || !scope.starts_with("master/paired/") {
        return Some("审批仅支持已绑定的企微私聊文字回复，或在电脑端操作。".into());
    }
    let state = st.state.read().await;
    let mut cards = state.mobile_cards.iter().filter(|(id,card)| {
        state.approvals.get(*id).is_some_and(|a| a.status=="pending" && card.matches(a))
    });
    if list {
        let mut body = String::new();
        for (_,card) in cards {
            let part = card.render();
            if body.len()+part.len()>18000 {body.push_str("还有更多，请在电脑端查看。");break}
            body.push_str(&part);
            body.push_str("\n\n");
        }
        return Some(if body.is_empty() {"暂无可在手机处理的审批。".into()} else {body});
    }
    let Some((id,_)) = cards.find(|(_,card)|card.code==code) else {
        return Some("没有匹配的待审批单。请回复「待审批」核对完整命令和确认码。".into());
    };
    let id = id.clone();
    drop(state);
    Some(match super::approval::decide(st.clone(),id,approve,Some("企微私聊".into()),Some(code)).await {
        Ok(true) => "该审批已处理，未重复执行。".into(),
        Ok(false) if approve => "已批准，执行结束后会通知你。".into(),
        Ok(false) => "已拒绝，未执行。".into(),
        Err(e) => e,
    })
}

// Shortcuts used to bypass the desktop timeline entirely. Keep both sides
// of a paired status/result exchange with the same owner as model turns.
async fn answer(
    st: Arc<BackendState>,
    msg: &Incoming,
    context: &mut ChatContext,
) -> (String, Vec<String>, Vec<PathBuf>) {
    let shared = super::routing::scope().starts_with("master/paired/");
    let shortcut = status_request(&msg.content) || matches!(msg.content.as_str(),"结果"|"查看结果"|"任务结果")
        || msg.content.strip_prefix("结果 ").is_some_and(|s|s.trim().parse::<usize>().is_ok())
        || msg.content.starts_with("继续：") || msg.content.starts_with("继续:");
    if !shared || !shortcut {
        return answer_inner(st,msg,context).await;
    }
    let mut user = ChatMessage::assistant("chaobot",msg.content.clone());
    user.id = format!("u-{}",Uuid::new_v4().simple());
    user.role = "user".into();
    user.source = Some("wecom".into());
    if let Err(e) = st.save_message(user).await {
        return (e,vec![],vec![]);
    }
    let result = answer_inner(st.clone(),msg,context).await;
    st.append_message(ChatMessage::assistant("chaobot",result.0.clone())).await;
    result
}

fn status_request(text: &str) -> bool {
    matches!(text.trim_end_matches(['?', '？']),
        "进度" | "查看进度" | "任务进度" | "进度如何" | "怎么样了" | "完成了吗")
}

async fn answer_inner(
    st: Arc<BackendState>,
    msg: &Incoming,
    context: &mut ChatContext,
) -> (String, Vec<String>, Vec<PathBuf>) {
    if let Some(reply) = mobile_decision(&st,msg).await {
        return (reply,vec![],vec![]);
    }
    if !msg.typed && (msg.content.starts_with("确认 ") || msg.content.starts_with("工作区 ") ||
        msg.content.bytes().all(|c| c.is_ascii_digit())) {
        return ("请用文字核对并确认。".into(), vec![], vec![]);
    }
    if msg.content.is_empty() {
        return ("请发送文字消息。".into(), Vec::new(), Vec::new());
    }
    if matches!(msg.content.as_str(), "帮助" | "怎么派单" | "DSH 帮助") {
        return ("派单：在 demo 工作区补单测\n进度 — 查看最近任务\n结果 — 取回最近一次回复\n继续：列出测试结果 — 在原会话追问".into(), Vec::new(), Vec::new());
    }
    let status_query = status_request(&msg.content);
    let has_choice = st.state.read().await.pending_dispatches.contains_key(&super::routing::scope());
    // A reply to a pending dispatch must not be taken as the answer to a DSH question.
    let command = super::routing::command(&msg.content);
    let decides = matches!(command, Some(super::routing::Command::Confirm))
        || (has_choice && (matches!(command, Some(super::routing::Command::Cancel))
            || msg.content.bytes().all(|c| c.is_ascii_digit())));
    if !msg.content.starts_with("工作区 ") && !msg.content.starts_with("确认 ") && !decides {
        let action = context.inbox.lock().unwrap().respond(&msg.content, status_query, has_choice);
        if let Some(action) = action {
            let reply = match action {
                Response::Text(hint) => hint,
                Response::Submit { key, task, value } => {
                    let status = st.state.read().await.tasks.iter()
                        .find(|t| t.id == task && !t.archived).map(|t| t.status);
                    if status == Some(TaskStatus::WaitingApproval) {
                        context.inbox.lock().unwrap().finish(&key, false);
                        return ("请先在 DSH 桌面端确认，再发「进度」查看待答问题。".into(), Vec::new(), vec![]);
                    }
                    let live = status == Some(TaskStatus::WaitingInput);
                    let accepted = live && st.dsh_bridge.answer_question(&key, value).await.is_ok();
                    let stale_connection =
                        !accepted && live && !st.dsh_bridge.matches_connection(&key).await;
                    let pending = context
                        .inbox
                        .lock()
                        .unwrap()
                        .finish(&key, accepted || !live || stale_connection);
                    if accepted && pending {
                        st.dsh_bridge.question_submitted(key);
                        format!("{task} 的回答已提交。")
                    } else if !pending || !live || stale_connection {
                        "这道题已结束，请发送「进度」查看任务状态。".into()
                    } else {
                        "没有收到 DSH 的确认。请发送「进度」核对后再答，或在 DSH 桌面端处理。".into()
                    }
                }
            };
            return (reply, Vec::new(), vec![]);
        }
    }
    let followup = msg
        .content
        .strip_prefix("继续：")
        .or_else(|| msg.content.strip_prefix("继续:"))
        .map(str::trim);
    let result_query = match msg.content.as_str() {
        "结果" | "查看结果" | "任务结果" => Some(1),
        other => other
            .strip_prefix("结果 ")
            .and_then(|n| n.trim().parse::<usize>().ok()),
    };
    let outcome = if status_query || result_query.is_some() || followup.is_some() {
        let scope = super::routing::scope();
        let snapshot = st.state.read().await;
        let recent_target = snapshot.focus.get(&scope)
            .and_then(|f| f.task.clone()).filter(|id| snapshot.master_scopes.get(id)==Some(&scope)).map(|id| {
                let first=context.recent.as_ref().filter(|(last,_)|last==&id).map_or(0,|(_,n)|*n);
                (id,first)
            });
        drop(snapshot);
        if let Some(prompt) = followup {
            // This shortcut bypasses the main turn handler. A new instruction
            // supersedes the old offer even when resolving the new target fails.
            if has_choice {
                if let Err(err) = st.commit(|s, _| {
                    s.pending_dispatches.remove(&scope);
                    Ok(())
                }).await {
                    return (err, vec![], vec![]);
                }
            }
            if super::routing::non_execution(prompt) {
                return ("未续接。请明确要发送到原会话的指令。".into(),Vec::new(),vec![]);
            }
            if prompt.is_empty() {
                return ("请在「继续：」后面写上要追问的内容。".into(), Vec::new(), Vec::new());
            }
            if let Some((id, _)) = recent_target {
                let archived = st.dsh_bridge.archived_session_ids().await;
                let task = st.state.read().await.tasks.iter().find(|t| {
                    t.id == id
                        && t.worker == crate::backend::models::WorkerKind::Dsh
                        && !t.archived
                        && !t.native_session_id.as_ref().is_some_and(|sid| archived.contains(sid))
                }).cloned();
                let Some(task) = task else {
                    return ("上次任务已归档或不存在，未续接。".into(), Vec::new(), Vec::new());
                };
                if task.needs_review || task.active() {
                    return (
                        format!("任务 `{}` 尚未结束或待核对，未生成续接方案。", task.id),
                        Vec::new(),
                        Vec::new(),
                    );
                }
                let Some(sid) = task.native_session_id.clone() else {
                    return ("原任务缺少会话 ID，未生成续接方案。".into(), Vec::new(), Vec::new());
                };
                let (workspaces, _) = super::server::effective_workspaces(&st).await;
                let Some(ws) = workspaces.iter().find(|w| super::dsh_bridge::same_path(&w.path, &task.repo_root)) else {
                    return ("原工作区已断开或变化，未生成续接方案。".into(), Vec::new(), Vec::new());
                };
                let focus = super::routing::Focus {
                    workspace: ws.id.clone(),
                    path: ws.path.clone(),
                    session: Some(sid.clone()),
                    task: Some(task.id.clone()),
                };
                let optimized = format!(
                    "续接会话 {sid}（工作区 {}），请完成以下要求：\n{}",
                    ws.path, prompt
                );
                match super::server::confirm::offer(
                    &st,
                    msg.content.clone(),
                    optimized,
                    format!("在 {} 续接会话 {sid}", ws.name),
                    vec![focus],
                    None,
                    true,
                    false,
                )
                .await
                {
                    Ok(preview) if super::routing::scope().starts_with("master/paired/") => {
                        // The paired shortcut wrapper records the reply exactly once.
                        return (preview, Vec::new(), Vec::new());
                    }
                    Ok(preview) => {
                        let mut card = ChatMessage::assistant("chaobot", preview.clone());
                        card.source = Some("wecom".into());
                        st.append_message(card).await;
                        return (preview, Vec::new(), Vec::new());
                    }
                    Err(err) => return (err, Vec::new(), Vec::new()),
                }
            } else {
                return ("当前聊天还没有你的 DSH 任务，请先指定工作区发起任务。".into(), Vec::new(), vec![]);
            }
        } else {
            let Some((id, first)) = recent_target else {
                return (
                    "当前聊天还没有你的 DSH 任务。直接告诉我你想让 DSH 做什么即可开始。".into(),
                    Vec::new(),
                    Vec::new(),
                );
            };
            let archived = st.dsh_bridge.archived_session_ids().await;
            let workspaces = st.dsh_bridge.workspaces_snapshot().await;
            let state = st.state.read().await;
            let Some(task) = state.tasks.iter().find(|task| {
                task.id == id
                    && !task.archived
                    && !task
                        .native_session_id
                        .as_ref()
                        .is_some_and(|sid| archived.contains(sid))
            }) else {
                return ("上次任务已归档或不存在。".into(), Vec::new(), Vec::new());
            };
            if let Some(page) = result_query.filter(|_| !task.active() && !task.needs_review) {
                if let Some(reply) = state
                    .messages
                    .get("chaobot")
                    .and_then(|messages| task_replies(messages, &id, first).next_back())
                {
                    return (result_page(reply, page), Vec::new(), Vec::new());
                }
            }
            let status = super::server::task_status_label(task);
            return (
                format!(
                    "{} · {id} · {status}\n{}",
                    task.native_session_id.as_deref()
                        .and_then(|id| super::dsh_bridge::DshWorkspaceInfo::owner(&workspaces, id))
                        .unwrap_or(&task.project_name), task.last_output_preview
                ),
                Vec::new(),
                Vec::new(),
            );
        }
    } else {
        handle_master_message(
            st,
            MasterMessageInput {
                content: msg.content.clone(),
                source: "wecom",
                force_dispatch: false,
                repo_root: None,
                dsh_options: None,
                worker: None,
            },
        )
        .await
    };
    if outcome.intercepted && !super::routing::scope().starts_with("master/paired/") {
        return (
            format!(
                "{}\n请在 ChaoBot 桌面端查看审批卡片，企业微信回复不会放行。",
                outcome.reply
            ),
            outcome.dispatched_task_ids,
            outcome.outbound_files,
        );
    }
    let mut reply = if outcome.intercepted && outcome.reply.contains("apr-") { "已暂停。请核对审批单后再决定。".into() } else { outcome.reply };
    if !outcome.dispatched_task_ids.is_empty() && followup.is_none() && !super::routing::scope().starts_with("master/paired/") {
        reply.push_str("\n发「进度」查状态，「结果」取回回复，「继续：问题」接着聊。");
    }
    (reply, outcome.dispatched_task_ids, outcome.outbound_files)
}

async fn status(st: &BackendState, latency: Option<u64>) {
    *st.wecom_latency_ms.write().await = latency;
    let health = st.build_health().await;
    let _ = st.events_tx.send(WsServerEvent::HealthUpdate { health });
}

pub(super) async fn listen(
    st: Arc<BackendState>,
    mut ws: Socket,
    cfg: &StoredWeComConfig,
    conversation: &mut ConversationState,
) -> Result<()> {
    conversation.notices.clear();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let mut last_received = Instant::now();
    let mut delivery_tick = tokio::time::interval(Duration::from_millis(500));
    // WeCom correlates both stream updates by req_id. Wait for the first ACK
    // before finishing a fast response, without blocking the reader or heartbeat.
    let mut pending: HashMap<String, tokio::sync::oneshot::Sender<()>> = HashMap::new();
    loop {
        tokio::select! {
            _ = delivery_tick.tick(), if cfg.share_desktop || !conversation.deliveries.is_empty() || !conversation.file_uploads.is_empty() => {
                conversation.flush(&st, &mut ws).await?;
                conversation.notify_owner(&st,cfg,&mut ws).await?;
            }
            _ = heartbeat.tick() => {
                if last_received.elapsed() > Duration::from_secs(75) { return Err("心跳超时"); }
                send(&mut ws, json!({"cmd":"ping","headers":{"req_id":Uuid::new_v4().to_string()}})).await?;
            }
            Some(result) = conversation.jobs.join_next(), if !conversation.jobs.is_empty() => {
                if let Ok((reply, dispatches, files)) = result {
                    for (task_id, delivery) in dispatches {
                        conversation.deliveries.insert(task_id, delivery);
                    }
                    for req in files {
                        conversation.enqueue_file(&st, req).await;
                    }
                    send(&mut ws, reply).await?;
                    if !conversation.file_uploads.is_empty() {
                        conversation.flush_file_uploads(&st, &mut ws).await?;
                    }
                }
                pending.retain(|_, tx| !tx.is_closed());
            }
            frame = ws.next() => {
                let Some(Ok(frame)) = frame else { return Err("连接中断") };
                last_received = Instant::now();
                let Message::Text(text) = frame else { continue };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                if frame["body"]["event"]["eventtype"] == "disconnected_event" { return Err("机器人已断开"); }
                let mut handled_upload = false;
                if frame["errcode"].is_number() {
                    if let Some(req) = frame["headers"]["req_id"].as_str() {
                        handled_upload = conversation.handle_upload_ack(&st, &mut ws, req, &frame).await?;
                    }
                }
                if !handled_upload && frame["errcode"].as_i64().is_some_and(|code| code != 0) {
                    st.push_log("WARN 企业微信未接受请求，请检查机器人连接").await;
                }
                if !handled_upload && frame["errcode"] == 0 {
                    if let Some(req) = frame["headers"]["req_id"].as_str() {
                        if let Some((key,_,_)) = conversation.notices.remove(req) {
                            st.commit(|s,_| {
                                if s.mobile_outbox.get(&key).is_some_and(|notice|notice.id==req) {
                                    s.mobile_outbox.remove(&key);
                                }
                                Ok(())
                            }).await.map_err(|_| "通知回执保存失败")?;
                        }
                        conversation.acknowledge(req);
                    }
                }
                if frame["errcode"].is_number() {
                    if let Some(tx) = frame["headers"]["req_id"].as_str().and_then(|id| pending.remove(id)) {
                        let _ = tx.send(());
                    }
                }
                let Some(msg) = incoming(&frame, cfg) else { continue };
                let receipt = (cfg.bot_id.clone(), msg.id.clone());
                if st.state.read().await.wecom_receipts.contains(&receipt) { continue; }
                let stream = Uuid::new_v4().simple().to_string();
                if conversation.jobs.len() >= 32 {
                    send(&mut ws, response(&msg.req, &stream, "当前请求较多，请稍后重试。", true)).await?;
                    continue;
                }
                match claim_message(&st, receipt).await {
                    Ok(false) => continue,
                    Err(_) => {
                        send(&mut ws, response(&msg.req, &stream, "本机状态无法保存，未受理本次请求。", true)).await?;
                        continue;
                    }
                    Ok(true) => {}
                }
                let (tx, ack) = tokio::sync::oneshot::channel();
                pending.insert(msg.req.clone(), tx);
                let key = (msg.chat_type, msg.chat_id.clone(), msg.sender.clone());
                let paired = cfg.shared_scope().filter(|_| msg.chat_type == 1);
                let shared_lock = paired.as_ref().map(|_| st.desktop_turn.clone());
                let scope = paired.unwrap_or_else(|| format!("master/wecom/{}", json!([cfg.bot_id, msg.chat_type, msg.chat_id, msg.sender])));
                let lock = conversation.chats.entry(key).or_default().clone();
                let state = st.clone();
                let opening = response(&msg.req, &stream, "正在处理…", false);
                conversation.jobs.spawn(async move {
                    let mut context = lock.lock().await;
                    let shared = shared_lock.is_some();
                    let _turn = match shared_lock {
                        Some(lock) => Some(lock.lock_owned().await),
                        None => None,
                    };
                    let first = state.state.read().await.messages.get("chaobot").map_or(0, Vec::len);
                    let route = Route { inbox: context.inbox.clone(), message: msg.id.clone() };
                    let ((reply, tasks, files), _) = tokio::join!(
                        super::routing::CONVERSATION.scope(scope, ORIGIN.scope(route.clone(), answer(state, &msg, &mut context))),
                        timeout(Duration::from_secs(3), ack)
                    );
                    let deliveries = tasks
                        .into_iter()
                        .map(|id| {
                            context.recent = Some((id.clone(), first));
                            let mut delivery = Delivery::new(&msg, id.clone(), first);
                            delivery.route = Some(route.clone());
                            delivery.shared = shared;
                            (id, delivery)
                        })
                        .collect();
                    let upload_reqs = files
                        .into_iter()
                        .map(|path| FileUploadRequest {
                            chat_id: msg.chat_id.clone(),
                            chat_type: msg.chat_type,
                            path,
                        })
                        .collect();
                    (response(&msg.req, &stream, &reply, true), deliveries, upload_reqs)
                });
                send(&mut ws, opening).await?;
            }
        }
    }
}

pub async fn run(st: Arc<BackendState>) {
    loop {
        let cfg = st.config.read().await.wecom.clone();
        let serve = async {
            if !cfg.enabled || cfg.bot_id.trim().is_empty() || cfg.secret.trim().is_empty() {
                return std::future::pending::<()>().await;
            }
            // Reserved, inert fixture identity only. A real credential must
            // never be redirected by the environment or a setting. Conversely
            // this identity must never be submitted to the public service.
            let endpoint = if cfg.bot_id == "chaobot-loopback-fixture" {
                let port = std::env::var("CHAOBOT_FIXTURE_WECOM_PORT")
                    .ok().and_then(|p| p.parse::<u16>().ok()).filter(|p| *p > 0);
                let isolated = std::env::var_os("DSH_HOME").is_some_and(|p| Path::new(&p) == st.data_dir)
                    && cfg.secret == "loopback-only"
                    && st.config.read().await.model.base_url.starts_with("http://127.0.0.1:");
                let Some(port) = port.filter(|_| isolated) else {
                    return std::future::pending::<()>().await;
                };
                format!("ws://127.0.0.1:{port}")
            } else {
                URL.to_owned()
            };
            let mut conversation = ConversationState::default();
            let mut delay = 2;
            loop {
                let start = Instant::now();
                let reason = match connect(&endpoint, &cfg.bot_id, &cfg.secret).await {
                    Ok(ws) => {
                        delay = 2;
                        status(&st, Some(start.elapsed().as_millis() as u64)).await;
                        listen(st.clone(), ws, &cfg, &mut conversation)
                            .await
                            .err()
                            .unwrap_or("连接已结束")
                    }
                    Err(reason) => reason,
                };
                status(&st, None).await;
                st.push_log(format!("WARN 企业微信：{reason}，{delay} 秒后重连"))
                    .await;
                tokio::time::sleep(Duration::from_secs(delay)).await;
                delay = (delay * 2).min(60);
            }
        };
        tokio::select! {
            _ = st.wecom_changed.notified() => {},
            _ = serve => {},
        }
        status(&st, None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn long_results_can_be_retrieved_without_cutting_utf8() {
        let body = "测".repeat(6400);
        let first = result_page(&body, 1);
        assert!(first.ends_with("发送「结果 2」查看下一页。"));
        let text = first.split_once("\n\n").unwrap().0;
        assert_eq!(format!("{text}{}", result_page(&body, 2)), body);
    }

    #[test]
    fn group_reply_keeps_destination_and_advances_only_on_matching_ack() {
        let frame = json!({
            "cmd":"aibot_msg_callback", "headers":{"req_id":"group-request"},
            "body":{"chattype":"group", "chatid":"room-7","from":{"userid":"alice"},
                    "msgtype":"text","text":{"content":"派单：补单测"}}
        });
        let cfg = StoredWeComConfig {
            allowed_user_id: "alice".into(),
            ..crate::backend::models::StoredConfig::default().wecom
        };
        let msg = incoming(&frame, &cfg).unwrap();
        let mut delivery = Delivery::new(&msg, "t-1".into(), 0);
        let mut task: super::super::models::WorkerTask = serde_json::from_value(json!({
            "id":"t-1","worker":"dsh","title":"demo","projectName":"demo","repoRoot":"demo",
            "workingDir":"demo","status":"waiting_approval","archived":false,"unread":false,
            "lastPrompt":"demo","lastOutputPreview":"","createdAt":"then","updatedAt":"update1"
        })).unwrap();
        delivery.queue_status(&task);
        let notice = delivery.next_frame().unwrap();
        let mut conversation = ConversationState::default();
        conversation.deliveries.insert("t-1".into(), delivery);
        conversation.acknowledge(notice["headers"]["req_id"].as_str().unwrap());
        let delivery = conversation.deliveries.get_mut("t-1").unwrap();
        delivery.queue_status(&task);
        assert!(delivery.next_frame().is_none());
        task.status = TaskStatus::Cancelled;
        task.updated_at = "update2".into();
        task.needs_review = true;
        delivery.queue_status(&task);
        let body = delivery.chunks.pop_front().unwrap();
        assert!(body.contains("已停止本机跟踪") && body.contains("远端状态未知") && !body.contains("已取消"));
        let text = "完整回复".repeat(500);
        delivery.blocker = None;
        delivery.queue(&text);
        let first = delivery.next_frame().unwrap();
        assert_eq!(first["body"]["chatid"], "room-7");
        assert_eq!(first["body"]["chat_type"], 2);
        conversation.acknowledge("unrelated");
        assert_eq!(conversation.deliveries["t-1"].chunks.len(), 2);
        conversation.acknowledge(first["headers"]["req_id"].as_str().unwrap());
        let last = conversation
            .deliveries
            .get_mut("t-1")
            .unwrap()
            .next_frame()
            .unwrap();
        assert_eq!(
            format!(
                "{}{}",
                first["body"]["markdown"]["content"].as_str().unwrap(),
                last["body"]["markdown"]["content"].as_str().unwrap()
            ),
            text
        );
        conversation.acknowledge(last["headers"]["req_id"].as_str().unwrap());
        assert!(conversation.deliveries.is_empty());
    }
}
