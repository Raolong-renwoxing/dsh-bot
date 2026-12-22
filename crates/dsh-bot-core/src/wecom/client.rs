use anyhow::{bail, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, RwLock};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::config::{mask_secret_id, WeComChannelConfig};
use crate::wecom::crypto::decrypt_file;
use crate::wecom::format::{build_card_fallback_markdown, polish_markdown, to_wecom_template_card, EMPTY_REPLY_TEXT};
use crate::wecom::split::split_text;
use crate::wecom::supervisor::{ChannelSupervisor, SupervisorOptions, SupervisorTarget};
use crate::wecom::types::{
    ChannelConnectionState, ChannelStatusSnapshot, FrameHeaders, InboundMediaAttachment,
    InboundMediaKind, ReplyFrameRef, SimpleTemplateCardSpec, WeComCardEvent, WeComEnterChatEvent,
    WeComInboundMessage, WECOM_MAX_MESSAGE_CHARS,
};

const DEFAULT_WS_URL: &str = "wss://openws.work.weixin.qq.com";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const REPLY_ACK_TIMEOUT: Duration = Duration::from_secs(8);
const DEDUP_MAX_SIZE: usize = 1000;
const CHUNK_SIZE: usize = 512 * 1024;
const MAX_CHUNKS: usize = 100;

#[async_trait]
pub trait WeComCallbacks: Send + Sync {
    async fn on_message(&self, msg: WeComInboundMessage);
    async fn on_card_event(&self, evt: WeComCardEvent);
    async fn on_enter_chat(&self, evt: WeComEnterChatEvent);
    fn on_status_change(&self, status: ChannelStatusSnapshot);
}

#[derive(Debug, thiserror::Error)]
#[error("WeCom {0} acknowledgement missing")]
pub(crate) struct MissingAck(String);

struct PendingAck {
    tx: oneshot::Sender<Value>,
}

struct ChannelRuntime {
    config: WeComChannelConfig,
    state: ChannelConnectionState,
    last_status_at: String,
    last_traffic_ms: i64,
    last_error: Option<String>,
    health_summary: String,
    disconnected_by_other: bool,
    last_known_chat_id: Option<String>,
    seen_msg_ids: VecDeque<(String, i64)>,
}

struct SocketHandle {
    tx: mpsc::UnboundedSender<String>,
    stop_tx: oneshot::Sender<()>,
}

/// Native Rust WeCom AI Bot WebSocket long-connection channel.
pub struct WeComChannel {
    id: String,
    attachments_dir: PathBuf,
    callbacks: Arc<dyn WeComCallbacks>,
    http: reqwest::Client,
    runtime: Arc<Mutex<ChannelRuntime>>,
    connected: Arc<AtomicBool>,
    last_traffic_atomic: Arc<AtomicI64>,
    socket: Arc<RwLock<Option<SocketHandle>>>,
    pending_acks: Arc<Mutex<HashMap<String, PendingAck>>>,
    pending_req_ids: Arc<Mutex<HashMap<String, usize>>>,
    supervisor: Arc<ChannelSupervisor>,
    seq: AtomicU64,
}

impl WeComChannel {
    #[cfg(test)]
    pub(crate) async fn capture_outbound(&self) -> mpsc::UnboundedReceiver<Value> {
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, _stop_rx) = oneshot::channel();
        *self.socket.write().await = Some(SocketHandle { tx, stop_tx });
        self.connected.store(true, Ordering::SeqCst);
        let acks = self.pending_acks.clone();
        let (frames, captured) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(raw) = rx.recv().await {
                let frame: Value = serde_json::from_str(&raw).unwrap();
                let id = frame["headers"]["req_id"].as_str().unwrap().to_owned();
                frames.send(frame).unwrap();
                if let Some(ack) = acks.lock().unwrap().remove(&id) {
                    let _ = ack.tx.send(json!({"errcode": 0}));
                }
            }
        });
        captured
    }

    pub fn new(
        config: WeComChannelConfig,
        attachments_dir: PathBuf,
        callbacks: Arc<dyn WeComCallbacks>,
    ) -> Arc<Self> {
        let id = config.id.clone();
        let runtime = Arc::new(Mutex::new(ChannelRuntime {
            config,
            state: ChannelConnectionState::Disconnected,
            last_status_at: Utc::now().to_rfc3339(),
            last_traffic_ms: 0,
            last_error: None,
            health_summary: "未启动".into(),
            disconnected_by_other: false,
            last_known_chat_id: None,
            seen_msg_ids: VecDeque::new(),
        }));
        let connected = Arc::new(AtomicBool::new(false));
        let last_traffic_atomic = Arc::new(AtomicI64::new(0));
        let socket = Arc::new(RwLock::new(None));
        let pending_acks = Arc::new(Mutex::new(HashMap::new()));
        let pending_req_ids = Arc::new(Mutex::new(HashMap::new()));
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();

        // Build channel with a placeholder supervisor first via Weak cycle.
        Arc::new_cyclic(|weak: &std::sync::Weak<WeComChannel>| {
            let target = Arc::new(ChannelSupervisorAdapter {
                channel: weak.clone(),
                runtime: runtime.clone(),
                connected: connected.clone(),
                last_traffic: last_traffic_atomic.clone(),
                callbacks: callbacks.clone(),
            });
            let supervisor = Arc::new(ChannelSupervisor::new(target, SupervisorOptions::default()));
            Self {
                id,
                attachments_dir,
                callbacks,
                http,
                runtime,
                connected,
                last_traffic_atomic,
                socket,
                pending_acks,
                pending_req_ids,
                supervisor,
                seq: AtomicU64::new(1),
            }
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn current_config(&self) -> WeComChannelConfig {
        self.runtime.lock().unwrap().config.clone()
    }

    pub fn status(&self) -> ChannelStatusSnapshot {
        let sup = self.supervisor.state();
        let rt = self.runtime.lock().unwrap();
        let last_traffic_at = if rt.last_traffic_ms > 0 {
            chrono::DateTime::from_timestamp_millis(rt.last_traffic_ms).map(|d| d.to_rfc3339())
        } else {
            None
        };
        ChannelStatusSnapshot {
            id: rt.config.id.clone(),
            name: rt.config.name.clone(),
            enabled: rt.config.enabled,
            state: rt.state,
            masked_bot_id: mask_secret_id(&rt.config.bot_id),
            has_secret: !rt.config.secret.is_empty(),
            routing_mode: rt.config.routing_mode,
            default_bot_id: rt.config.default_bot_id.clone(),
            group_policy: rt.config.group_policy,
            group_allow_from: rt.config.group_allow_from.clone(),
            allow_all_users: rt.config.allow_all_users,
            allowed_user_ids: rt.config.allowed_user_ids.clone(),
            last_status_at: rt.last_status_at.clone(),
            last_traffic_at,
            last_error: rt.last_error.clone(),
            health_summary: rt.health_summary.clone(),
            disconnected_by_other: rt.disconnected_by_other,
            reconnect_attempts: sup.attempts,
            auto_reconnect_paused: sup.paused,
            last_known_chat_id: rt.last_known_chat_id.clone(),
            direct_chat_ids: Vec::new(),
            desktop_chat_id: None,
        }
    }

    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let cfg = self.current_config();
        if !cfg.enabled {
            self.set_state(ChannelConnectionState::Disconnected, "已停用", None);
            return Ok(());
        }
        if cfg.bot_id.trim().is_empty() || cfg.secret.trim().is_empty() {
            self.set_state(
                ChannelConnectionState::Error,
                "缺少 Bot ID 或 Secret",
                Some("请扫码创建或手动填入 Bot ID 与 Secret".into()),
            );
            return Ok(());
        }
        self.runtime.lock().unwrap().disconnected_by_other = false;
        self.restart_socket().await?;
        self.supervisor.start();
        Ok(())
    }

    pub async fn stop(&self) {
        self.supervisor.stop();
        self.destroy_socket().await;
        self.set_state(ChannelConnectionState::Disconnected, "已停止", None);
    }

    pub async fn update_config(self: &Arc<Self>, next: WeComChannelConfig) -> Result<()> {
        let needs_reconnect = {
            let mut rt = self.runtime.lock().unwrap();
            let changed = next.enabled != rt.config.enabled
                || next.bot_id != rt.config.bot_id
                || next.secret != rt.config.secret;
            rt.config = next.clone();
            changed
        };
        if needs_reconnect {
            self.stop().await;
            if next.enabled {
                self.start().await?;
            }
        } else {
            self.emit_status();
        }
        Ok(())
    }

    pub async fn force_reconnect(&self) {
        self.runtime.lock().unwrap().disconnected_by_other = false;
        self.supervisor.force_reconnect().await;
    }

    pub async fn send_test_message(&self, chat_id: &str) -> (bool, Option<String>, String) {
        let chat_id = chat_id.to_owned();
        if !self.connected.load(Ordering::SeqCst) {
            return (false, Some(chat_id), "当前长连接未在线，请先重连".into());
        }
        let name = self.current_config().name;
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        match self
            .proactive_send_markdown(
                &chat_id,
                &format!("✅ **DSH Bot 连接测试成功**\n通道：{name}\n时间：{now}"),
            )
            .await
        {
            Ok(_) => (true, Some(chat_id.clone()), format!("测试消息已发送至 {chat_id}")),
            Err(e) => (false, Some(chat_id), format!("测试发送失败：{e}")),
        }
    }

    pub async fn stream_delta(&self, frame: &ReplyFrameRef, stream_id: &str, content: &str) -> bool {
        if frame.headers.req_id.is_empty() {
            return false;
        }
        if !self.connected.load(Ordering::SeqCst) {
            return false;
        }
        let req_id = &frame.headers.req_id;
        if self.has_pending_ack(req_id) {
            return false;
        }
        let polished = polish_markdown(content);
        let clipped = if polished.chars().count() > WECOM_MAX_MESSAGE_CHARS {
            let cut: String = polished
                .chars()
                .take(WECOM_MAX_MESSAGE_CHARS.saturating_sub(24))
                .collect();
            format!("{cut}\n\n…（输出较长，结束后分段发送）")
        } else {
            polished
        };
        let body = json!({
            "msgtype": "stream",
            "stream": {
                "id": stream_id,
                "finish": false,
                "content": clipped,
            }
        });
        self.send_cmd_wait("aibot_respond_msg", req_id, body, false)
            .await
            .is_ok()
    }

    pub async fn end_stream(
        &self,
        frame: &ReplyFrameRef,
        stream_id: &str,
        chat_id: &str,
        full_text: &str,
    ) -> Result<Vec<String>> {
        let text = if full_text.trim().is_empty() {
            EMPTY_REPLY_TEXT
        } else {
            full_text
        };
        if frame.headers.req_id.is_empty() {
            if chat_id.starts_with("desktop:") {
                return Ok(Vec::new());
            }
            return self.send_tracked_markdown(chat_id, text).await;
        }
        let chunks = split_text(&polish_markdown(text), WECOM_MAX_MESSAGE_CHARS);
        let first = chunks.first().map(String::as_str).unwrap_or("（完成）");
        let body = json!({
            "msgtype": "stream",
            "stream": {
                "id": stream_id,
                "finish": true,
                "content": first,
            }
        });
        let ack = self.send_cmd_wait("aibot_respond_msg", &frame.headers.req_id, body, true)
            .await?;
        let mut ids = Vec::new();
        collect_message_id(&ack, &mut ids);
        for chunk in chunks.iter().skip(1) {
            ids.extend(self.send_tracked_markdown(chat_id, chunk).await.unwrap_or_default());
        }
        Ok(ids)
    }

    pub async fn reply_markdown(&self, frame: &ReplyFrameRef, chat_id: &str, text: &str) -> Result<()> {
        // Desktop-originated messages have no WeCom frame: sync the
        // reply to the bound WeCom chat proactively; a desktop-only
        // chat has nowhere to sync to (desktop timeline already has it).
        if frame.headers.req_id.is_empty() {
            if chat_id.starts_with("desktop:") {
                return Ok(());
            }
            return self.proactive_send_markdown(chat_id, text).await;
        }
        let chunks = split_text(&polish_markdown(text), WECOM_MAX_MESSAGE_CHARS);
        if chunks.is_empty() || !self.connected.load(Ordering::SeqCst) {
            return Ok(());
        }
        let stream_id = format!("reply-{}-{}", Utc::now().timestamp_millis(), self.next_seq());
        let body = json!({
            "msgtype": "stream",
            "stream": {
                "id": stream_id,
                "finish": true,
                "content": chunks[0],
            }
        });
        self.send_cmd_wait("aibot_respond_msg", &frame.headers.req_id, body, true)
            .await?;
        for chunk in chunks.iter().skip(1) {
            let _ = self.proactive_send_markdown(chat_id, chunk).await;
        }
        Ok(())
    }

    pub async fn reply_welcome(&self, frame: &ReplyFrameRef, text: &str) -> Result<()> {
        let body = json!({
            "msgtype": "text",
            "text": { "content": polish_markdown(text) }
        });
        let _ = self
            .send_cmd_wait("aibot_respond_welcome_msg", &frame.headers.req_id, body, false)
            .await;
        Ok(())
    }

    fn check_recipient(&self, chat_id: &str) -> Result<()> {
        anyhow::ensure!(self.runtime.lock().unwrap().config.enabled && !chat_id.is_empty(), "机器人已停用或会话不可用");
        Ok(())
    }

    pub async fn proactive_send_markdown(&self, chat_id: &str, text: &str) -> Result<()> {
        self.send_tracked_markdown(chat_id, text).await.map(|_| ())
    }

    pub(crate) async fn send_tracked_markdown(&self, chat_id: &str, text: &str) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        self.check_recipient(chat_id)?;
        if !self.connected.load(Ordering::SeqCst) {
            bail!("WeCom channel {} is not connected", self.id);
        }
        self.runtime.lock().unwrap().last_known_chat_id = Some(chat_id.to_string());
        let chunks = split_text(&polish_markdown(text), WECOM_MAX_MESSAGE_CHARS);
        for chunk in chunks {
            let req_id = self.gen_req_id("aibot_send_msg");
            let body = json!({
                "chatid": chat_id,
                "msgtype": "markdown",
                "markdown": { "content": chunk }
            });
            let ack = self.send_cmd_wait("aibot_send_msg", &req_id, body, true).await?;
            collect_message_id(&ack, &mut ids);
        }
        Ok(ids)
    }

    pub async fn send_template_card(
        &self,
        chat_id: &str,
        card: &SimpleTemplateCardSpec,
        frame: Option<&ReplyFrameRef>,
    ) -> Result<()> {
        self.send_card_with_fallback(chat_id, card, frame, None).await
    }

    pub(crate) async fn send_card_with_fallback(
        &self,
        chat_id: &str,
        card: &SimpleTemplateCardSpec,
        frame: Option<&ReplyFrameRef>,
        fallback_text: Option<&str>,
    ) -> Result<()> {
        if chat_id.starts_with("desktop:") {
            return Ok(());
        }
        if !self.connected.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.check_recipient(chat_id)?;
        let template_card = to_wecom_template_card(card);
        let res = if let Some(f) = frame.filter(|f| !f.headers.req_id.is_empty()) {
            let body = json!({
                "msgtype": "template_card",
                "template_card": template_card,
            });
            self.send_cmd_wait("aibot_respond_msg", &f.headers.req_id, body, true)
                .await
        } else {
            let req_id = self.gen_req_id("aibot_send_msg");
            let body = json!({
                "chatid": chat_id,
                "msgtype": "template_card",
                "template_card": template_card,
            });
            self.send_cmd_wait("aibot_send_msg", &req_id, body, true).await
        };

        if let Err(err) = res {
            // An absent ACK does not mean the card was rejected. Retrying as text
            // would give the user a second copy of an already displayed choice.
            if err.is::<MissingAck>() { return Err(err); }
            tracing::warn!("[wecom:{}] template card rejected, falling back to markdown: {err}", self.id);
            // A paged card needs the full numbered list, not its navigation buttons.
            let fallback = fallback_text.map(str::to_owned).unwrap_or_else(|| build_card_fallback_markdown(card));
            if let Some(f) = frame {
                self.reply_markdown(f, chat_id, &fallback).await?;
            } else {
                self.proactive_send_markdown(chat_id, &fallback).await?;
            }
        }
        Ok(())
    }


    /// In-place update of a clicked template card. Per the official
    /// aibot SDK this must be called within 5s of the
    /// template_card_event, with the event frame's req_id and the
    /// same task_id; it is the only response the event frame accepts.
    /// Follow-up results go out as proactive messages instead.
    pub async fn update_template_card(
        &self,
        frame: &ReplyFrameRef,
        card: &SimpleTemplateCardSpec,
        user_id: Option<&str>,
    ) -> Result<()> {
        if !self.connected.load(Ordering::SeqCst) {
            bail!("WeCom channel {} is not connected", self.id);
        }
        let mut body = json!({
            "response_type": "update_template_card",
            "template_card": to_wecom_template_card(card),
        });
        if let Some(uid) = user_id.filter(|u| !u.trim().is_empty()) {
            body["userids"] = json!([uid]);
        }
        self.send_cmd_wait("aibot_respond_update_msg", &frame.headers.req_id, body, true)
            .await?;
        Ok(())
    }

    pub async fn send_media(
        &self,
        chat_id: &str,
        file_path: &Path,
        caption: Option<&str>,
    ) -> Result<()> {
        if !self.connected.load(Ordering::SeqCst) {
            bail!("WeCom channel {} is not connected", self.id);
        }
        self.check_recipient(chat_id)?;
        let buf = tokio::fs::read(file_path).await?;
        let filename = file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment")
            .to_string();
        let media_type = infer_wecom_media_type(&filename);
        let media_id = self.upload_media(&buf, media_type, &filename).await?;

        let req_id = self.gen_req_id("aibot_send_msg");
        let body = json!({
            "chatid": chat_id,
            "msgtype": media_type,
            media_type: { "media_id": media_id }
        });
        self.send_cmd_wait("aibot_send_msg", &req_id, body, true).await?;

        if let Some(cap) = caption.filter(|s| !s.trim().is_empty()) {
            let _ = self.proactive_send_markdown(chat_id, cap).await;
        }
        Ok(())
    }

    async fn upload_media(&self, data: &[u8], media_type: &str, filename: &str) -> Result<String> {
        let total_size = data.len();
        let total_chunks = (total_size + CHUNK_SIZE - 1) / CHUNK_SIZE;
        if total_chunks == 0 {
            bail!("cannot upload empty file");
        }
        if total_chunks > MAX_CHUNKS {
            bail!("file too large: {total_chunks} chunks exceeds {MAX_CHUNKS}");
        }
        let mut hasher = Md5::new();
        hasher.update(data);
        let md5_hex = hex::encode(hasher.finalize());

        let init_req = self.gen_req_id("aibot_upload_media_init");
        let init_res = self
            .send_cmd_wait(
                "aibot_upload_media_init",
                &init_req,
                json!({
                    "type": media_type,
                    "filename": filename,
                    "total_size": total_size,
                    "total_chunks": total_chunks,
                    "md5": md5_hex,
                }),
                true,
            )
            .await?;
        let upload_id = init_res["body"]["upload_id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("upload init missing upload_id: {init_res}"))?
            .to_string();

        for idx in 0..total_chunks {
            let start = idx * CHUNK_SIZE;
            let end = (start + CHUNK_SIZE).min(total_size);
            let b64 = STANDARD.encode(&data[start..end]);
            let mut last_err = None;
            for attempt in 0..3 {
                let req_id = self.gen_req_id("aibot_upload_media_chunk");
                match self
                    .send_cmd_wait(
                        "aibot_upload_media_chunk",
                        &req_id,
                        json!({
                            "upload_id": upload_id,
                            "chunk_index": idx,
                            "base64_data": b64,
                        }),
                        true,
                    )
                    .await
                {
                    Ok(_) => {
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                        tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))).await;
                    }
                }
            }
            if let Some(err) = last_err {
                bail!("chunk {idx} upload failed: {err}");
            }
        }

        let finish_req = self.gen_req_id("aibot_upload_media_finish");
        let finish_res = self
            .send_cmd_wait(
                "aibot_upload_media_finish",
                &finish_req,
                json!({ "upload_id": upload_id }),
                true,
            )
            .await?;
        let media_id = finish_res["body"]["media_id"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("upload finish missing media_id: {finish_res}"))?
            .to_string();
        Ok(media_id)
    }

    async fn restart_socket(self: &Arc<Self>) -> Result<()> {
        self.destroy_socket().await;
        self.set_state(ChannelConnectionState::Connecting, "正在建立企业微信长连接…", None);

        let cfg = self.current_config();
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
        *self.socket.write().await = Some(SocketHandle { tx: tx.clone(), stop_tx });

        let me = self.clone();
        tokio::spawn(async move {
            let ws_res = tokio_tungstenite::connect_async(DEFAULT_WS_URL).await;
            let (ws_stream, _) = match ws_res {
                Ok(pair) => pair,
                Err(err) => {
                    me.connected.store(false, Ordering::SeqCst);
                    me.set_state(
                        ChannelConnectionState::Error,
                        &format!("连接异常：{err}"),
                        Some(err.to_string()),
                    );
                    return;
                }
            };

            me.set_state(ChannelConnectionState::Connecting, "TCP/WS 已连接，正在鉴权…", None);
            let (mut write, mut read) = ws_stream.split();

            // Send subscribe auth frame immediately
            let auth_req_id = me.gen_req_id("aibot_subscribe");
            let auth_frame = json!({
                "cmd": "aibot_subscribe",
                "headers": { "req_id": auth_req_id },
                "body": {
                    "bot_id": cfg.bot_id,
                    "secret": cfg.secret,
                }
            });
            if let Err(err) = write.send(Message::Text(auth_frame.to_string().into())).await {
                me.set_state(
                    ChannelConnectionState::Error,
                    &format!("发送鉴权帧失败：{err}"),
                    Some(err.to_string()),
                );
                return;
            }

            let mut hb_interval = tokio::time::interval(HEARTBEAT_INTERVAL);
            hb_interval.tick().await;
            let mut missed_pongs = 0u32;

            loop {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = write.close().await;
                        break;
                    }
                    Some(out_text) = rx.recv() => {
                        if let Err(err) = write.send(Message::Text(out_text.into())).await {
                            tracing::warn!("[wecom:{}] WS write failed: {err}", me.id);
                            break;
                        }
                    }
                    _ = hb_interval.tick() => {
                        if missed_pongs >= 2 {
                            tracing::warn!("[wecom:{}] missed 2 heartbeat pongs, closing", me.id);
                            break;
                        }
                        missed_pongs += 1;
                        let ping_frame = json!({
                            "cmd": "ping",
                            "headers": { "req_id": me.gen_req_id("ping") }
                        });
                        if write.send(Message::Text(ping_frame.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    incoming = read.next() => {
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                let clean: String = text
                                    .chars()
                                    .filter(|c| {
                                        let code = *c as u32;
                                        !(code <= 0x08 || (0x0B..=0x0D).contains(&code) || (0x0E..=0x1F).contains(&code))
                                    })
                                    .collect();
                                if let Ok(frame) = serde_json::from_str::<Value>(&clean) {
                                    let cmd = frame["cmd"].as_str().unwrap_or("");
                                    let req_id = frame["headers"]["req_id"].as_str().unwrap_or("");
                                    if cmd == "ping" || req_id.starts_with("ping_") {
                                        missed_pongs = 0;
                                        me.mark_traffic();
                                        continue;
                                    }
                                    if req_id.starts_with("aibot_subscribe_") {
                                        let errcode = frame["errcode"].as_i64().unwrap_or(0);
                                        if errcode == 0 {
                                            me.connected.store(true, Ordering::SeqCst);
                                            me.mark_traffic();
                                            me.runtime.lock().unwrap().disconnected_by_other = false;
                                            me.set_state(
                                                ChannelConnectionState::Connected,
                                                "已连接（WebSocket 长连接鉴权成功）",
                                                None,
                                            );
                                        } else {
                                            let errmsg = frame["errmsg"].as_str().unwrap_or("auth failed").to_string();
                                            me.connected.store(false, Ordering::SeqCst);
                                            me.set_state(
                                                ChannelConnectionState::Error,
                                                &format!("鉴权失败：{errmsg}"),
                                                Some(errmsg),
                                            );
                                            break;
                                        }
                                        continue;
                                    }
                                    // Ack response for an outbound command
                                    if !req_id.is_empty() && (cmd.is_empty() || frame.get("errcode").is_some() && !cmd.ends_with("_callback")) {
                                        me.mark_traffic();
                                        if let Some(ack) = me.pending_acks.lock().unwrap().remove(req_id) {
                                            let _ = ack.tx.send(frame.clone());
                                        }
                                        continue;
                                    }
                                    let me_clone = me.clone();
                                    tokio::spawn(async move {
                                        me_clone.handle_server_frame(frame).await;
                                    });
                                }
                            }
                            Some(Ok(Message::Ping(p))) => {
                                let _ = write.send(Message::Pong(p)).await;
                            }
                            Some(Ok(Message::Close(_))) | None => {
                                break;
                            }
                            Some(Err(err)) => {
                                tracing::warn!("[wecom:{}] WS error: {err}", me.id);
                                break;
                            }
                            _ => {}
                        }
                    }
                }
            }

            me.connected.store(false, Ordering::SeqCst);
            let kicked = me.runtime.lock().unwrap().disconnected_by_other;
            if !kicked {
                me.set_state(ChannelConnectionState::Disconnected, "连接已断开，等待自动重连", None);
            }
        });

        Ok(())
    }

    async fn destroy_socket(&self) {
        self.connected.store(false, Ordering::SeqCst);
        if let Some(handle) = self.socket.write().await.take() {
            let _ = handle.stop_tx.send(());
        }
        self.pending_acks.lock().unwrap().clear();
        self.pending_req_ids.lock().unwrap().clear();
    }

    async fn send_cmd_wait(&self, cmd: &str, req_id: &str, body: Value, check_errcode: bool) -> Result<Value> {
        let tx = self
            .socket
            .read()
            .await
            .as_ref()
            .map(|h| h.tx.clone())
            .ok_or_else(|| anyhow::anyhow!("WeCom socket is not connected"))?;

        let ack_key = if cmd == "aibot_respond_msg" {
            // Multiple streaming updates may reuse the inbound req_id; serialize via unique key check.
            req_id.to_string()
        } else {
            req_id.to_string()
        };

        let (ack_tx, ack_rx) = oneshot::channel();
        {
            self.pending_acks.lock().unwrap().insert(ack_key.clone(), PendingAck { tx: ack_tx });
            *self.pending_req_ids.lock().unwrap().entry(ack_key.clone()).or_insert(0) += 1;
        }

        let frame = json!({
            "cmd": cmd,
            "headers": { "req_id": req_id },
            "body": body,
        });
        if tx.send(frame.to_string()).is_err() {
            self.cleanup_pending(&ack_key);
            bail!("failed to enqueue outbound WS frame");
        }

        let res = tokio::time::timeout(REPLY_ACK_TIMEOUT, ack_rx).await;
        self.cleanup_pending(&ack_key);

        match res {
            Ok(Ok(reply)) => {
                if check_errcode {
                    let errcode = reply["errcode"].as_i64().unwrap_or(0);
                    if errcode != 0 {
                        let errmsg = reply["errmsg"].as_str().unwrap_or("unknown error");
                        bail!("WeCom {cmd} error {errcode}: {errmsg}");
                    }
                }
                Ok(reply)
            }
            Ok(Err(_)) | Err(_) => Err(MissingAck(cmd.into()).into()),
        }
    }

    fn cleanup_pending(&self, key: &str) {
        self.pending_acks.lock().unwrap().remove(key);
        let mut counts = self.pending_req_ids.lock().unwrap();
        if let Some(c) = counts.get_mut(key) {
            if *c <= 1 {
                counts.remove(key);
            } else {
                *c -= 1;
            }
        }
    }

    fn has_pending_ack(&self, req_id: &str) -> bool {
        self.pending_req_ids.lock().unwrap().contains_key(req_id)
    }

    async fn handle_server_frame(&self, frame: Value) {
        let cmd = frame["cmd"].as_str().unwrap_or("");
        let req_id = frame["headers"]["req_id"].as_str().unwrap_or("").to_string();
        let body = &frame["body"];
        if body.is_null() {
            return;
        }

        self.mark_traffic();

        if cmd == "aibot_event_callback" {
            let event_type = body["event"]["eventtype"].as_str().unwrap_or("");
            match event_type {
                "disconnected_event" => {
                    self.runtime.lock().unwrap().disconnected_by_other = true;
                    self.connected.store(false, Ordering::SeqCst);
                    self.set_state(
                        ChannelConnectionState::Error,
                        "检测到另一处连接顶号下线，已暂停自动重连",
                        Some("同一 botId 仅允许一条长连接，请关闭旧网关实例后再重连".into()),
                    );
                }
                "enter_chat" => {
                    let user_id = body["from"]["userid"].as_str().unwrap_or("").to_string();
                    if !user_id.is_empty() {
                        self.runtime.lock().unwrap().last_known_chat_id = Some(user_id.clone());
                    }
                    self.callbacks
                        .on_enter_chat(WeComEnterChatEvent {
                            channel_id: self.id.clone(),
                            user_id,
                            frame: ReplyFrameRef {
                                headers: FrameHeaders { req_id },
                            },
                        })
                        .await;
                }
                "template_card_event" => {
                    let msg_id = body["msgid"].as_str().unwrap_or("").to_string();
                    if !msg_id.is_empty() && self.is_duplicate(&msg_id) {
                        return;
                    }
                    let chat_type = if body["chattype"].as_str() == Some("group") {
                        "group"
                    } else {
                        "single"
                    }
                    .to_string();
                    let user_id = body["from"]["userid"].as_str().unwrap_or("").to_string();
                    let chat_id = if chat_type == "group" {
                        body["chatid"].as_str().unwrap_or("").to_string()
                    } else {
                        user_id.clone()
                    };
                    if !chat_id.is_empty() {
                        self.runtime.lock().unwrap().last_known_chat_id = Some(chat_id.clone());
                    }
                    self.callbacks
                        .on_card_event(WeComCardEvent {
                            channel_id: self.id.clone(),
                            msg_id,
                            chat_type,
                            chat_id,
                            user_id,
                            event_key: extract_card_event_fields(body).0,
                            task_id: extract_card_event_fields(body).1,
                            frame: ReplyFrameRef {
                                headers: FrameHeaders { req_id },
                            },
                        })
                        .await;
                }
                _ => {}
            }
            return;
        }

        if cmd == "aibot_msg_callback" {
            let msg_id = body["msgid"].as_str().unwrap_or("").to_string();
            if !msg_id.is_empty() && self.is_duplicate(&msg_id) {
                return;
            }
            let chat_type = if body["chattype"].as_str() == Some("group") {
                "group"
            } else {
                "single"
            }
            .to_string();
            let user_id = body["from"]["userid"].as_str().unwrap_or("").to_string();
            let chat_id = if chat_type == "group" {
                body["chatid"].as_str().unwrap_or("").to_string()
            } else {
                user_id.clone()
            };
            if !chat_id.is_empty() {
                self.runtime.lock().unwrap().last_known_chat_id = Some(chat_id.clone());
            }

            let cfg = self.current_config();
            if !cfg.enabled || user_id.is_empty() || chat_id.is_empty() {
                return;
            }
            let (text, attachments) = self.extract_content_and_media(body).await;
            let quote_text = ["text", "markdown", "stream", "voice"]
                .iter().find_map(|kind| body["quote"][*kind]["content"].as_str())
                .or_else(|| body["quote"]["content"].as_str())
                .map(str::to_string);
            let quote_msg_id = extract_quote_msg_id(body);

            self.callbacks
                .on_message(WeComInboundMessage {
                    channel_id: self.id.clone(),
                    channel_name: cfg.name,
                    msg_id,
                    ai_bot_id: body["aibotid"].as_str().unwrap_or(&cfg.bot_id).to_string(),
                    chat_type,
                    chat_id,
                    user_id,
                    text,
                    raw_msg_type: body["msgtype"].as_str().unwrap_or("text").to_string(),
                    quote_text,
                    quote_msg_id,
                    attachments,
                    response_url: body["response_url"].as_str().map(str::to_string),
                    timestamp_ms: body["create_time"]
                        .as_i64()
                        .map(|s| s * 1000)
                        .unwrap_or_else(|| Utc::now().timestamp_millis()),
                    frame: ReplyFrameRef {
                        headers: FrameHeaders { req_id },
                    },
                })
                .await;
        }
    }

    async fn extract_content_and_media(&self, body: &Value) -> (String, Vec<InboundMediaAttachment>) {
        let mut texts = Vec::new();
        let mut attachments = Vec::new();

        let push_media = |list: &mut Vec<InboundMediaAttachment>, kind: InboundMediaKind, item: &Value| {
            let Some(url) = item["url"].as_str() else {
                return;
            };
            list.push(InboundMediaAttachment {
                kind,
                url: url.to_string(),
                aes_key: item["aeskey"].as_str().map(str::to_string),
                filename: item["filename"].as_str().map(str::to_string),
                local_path: None,
                size_bytes: None,
                error: None,
            });
        };

        match body["msgtype"].as_str().unwrap_or("text") {
            "text" => {
                if let Some(c) = body["text"]["content"].as_str() {
                    texts.push(c.to_string());
                }
            }
            "image" => push_media(&mut attachments, InboundMediaKind::Image, &body["image"]),
            "file" => push_media(&mut attachments, InboundMediaKind::File, &body["file"]),
            "voice" => {
                if let Some(c) = body["voice"]["content"].as_str() {
                    texts.push(c.to_string());
                }
                push_media(&mut attachments, InboundMediaKind::Voice, &body["voice"]);
            }
            "mixed" => {
                if let Some(items) = body["mixed"]["msg_item"].as_array() {
                    for item in items {
                        if item["msgtype"].as_str() == Some("text") {
                            if let Some(c) = item["text"]["content"].as_str() {
                                texts.push(c.to_string());
                            }
                        } else if item["msgtype"].as_str() == Some("image") {
                            push_media(&mut attachments, InboundMediaKind::Image, &item["image"]);
                        }
                    }
                }
            }
            _ => {}
        }

        for att in &mut attachments {
            match self.download_and_decrypt(att).await {
                Ok((dest, name, len)) => {
                    att.local_path = Some(dest.to_string_lossy().to_string());
                    att.filename = Some(name);
                    att.size_bytes = Some(len);
                }
                Err(err) => {
                    att.error = Some(err.to_string());
                }
            }
        }

        (texts.join("\n").trim().to_string(), attachments)
    }

    async fn download_and_decrypt(&self, att: &InboundMediaAttachment) -> Result<(PathBuf, String, usize)> {
        let res = self.http.get(&att.url).send().await?;
        let cd_name = res
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_disposition_filename);
        let raw = res.bytes().await?;
        let bytes = if let Some(key) = att.aes_key.as_deref().filter(|s| !s.is_empty()) {
            decrypt_file(&raw, key)?
        } else {
            raw.to_vec()
        };
        tokio::fs::create_dir_all(&self.attachments_dir).await?;
        let ts = Utc::now().timestamp_millis();
        let fallback_name = format!(
            "{:?}-{ts}{}",
            att.kind,
            default_ext(att.kind)
        )
        .to_lowercase();
        let safe = sanitize_filename(
            att.filename
                .as_deref()
                .or(cd_name.as_deref())
                .unwrap_or(&fallback_name),
        );
        let dest = self.attachments_dir.join(format!("{ts}-{safe}"));
        tokio::fs::write(&dest, &bytes).await?;
        Ok((dest, safe, bytes.len()))
    }

    fn is_duplicate(&self, msg_id: &str) -> bool {
        let now = Utc::now().timestamp_millis();
        let mut rt = self.runtime.lock().unwrap();
        if rt.seen_msg_ids.iter().any(|(id, _)| id == msg_id) {
            return true;
        }
        rt.seen_msg_ids.push_back((msg_id.to_string(), now));
        while rt.seen_msg_ids.len() > DEDUP_MAX_SIZE {
            rt.seen_msg_ids.pop_front();
        }
        false
    }

    fn mark_traffic(&self) {
        let now = Utc::now().timestamp_millis();
        self.last_traffic_atomic.store(now, Ordering::SeqCst);
        self.runtime.lock().unwrap().last_traffic_ms = now;
    }

    fn set_state(&self, state: ChannelConnectionState, summary: &str, error: Option<String>) {
        {
            let mut rt = self.runtime.lock().unwrap();
            rt.state = state;
            rt.health_summary = summary.to_string();
            rt.last_error = error;
            rt.last_status_at = Utc::now().to_rfc3339();
        }
        self.emit_status();
    }

    fn emit_status(&self) {
        self.callbacks.on_status_change(self.status());
    }

    fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::Relaxed)
    }

    fn gen_req_id(&self, prefix: &str) -> String {
        let short = &Uuid::new_v4().simple().to_string()[..8];
        format!("{prefix}_{}_{short}", Utc::now().timestamp_millis())
    }
}

struct ChannelSupervisorAdapter {
    channel: std::sync::Weak<WeComChannel>,
    runtime: Arc<Mutex<ChannelRuntime>>,
    connected: Arc<AtomicBool>,
    last_traffic: Arc<AtomicI64>,
    callbacks: Arc<dyn WeComCallbacks>,
}

#[async_trait]
impl SupervisorTarget for ChannelSupervisorAdapter {
    fn is_enabled(&self) -> bool {
        let rt = self.runtime.lock().unwrap();
        rt.config.enabled && !rt.config.bot_id.is_empty() && !rt.config.secret.is_empty()
    }
    fn is_disconnected_by_other(&self) -> bool {
        self.runtime.lock().unwrap().disconnected_by_other
    }
    fn has_recent_traffic(&self, within_ms: u64) -> bool {
        let last = self.last_traffic.load(Ordering::SeqCst);
        last > 0 && (Utc::now().timestamp_millis() - last) <= within_ms as i64
    }
    fn probe_health(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }
    async fn reconnect(&self) -> Result<()> {
        if let Some(ch) = self.channel.upgrade() {
            ch.restart_socket().await?;
        }
        Ok(())
    }
    fn on_state_note(&self, note: &str, _attempts: usize, _paused: bool) {
        if let Some(ch) = self.channel.upgrade() {
            {
                let mut rt = self.runtime.lock().unwrap();
                rt.health_summary = note.to_string();
                rt.last_status_at = Utc::now().to_rfc3339();
            }
            self.callbacks.on_status_change(ch.status());
        }
    }
}

fn infer_wecom_media_type(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => "image",
        "mp4" | "mov" | "avi" | "mkv" => "video",
        "amr" | "mp3" | "wav" | "silk" => "voice",
        _ => "file",
    }
}

fn default_ext(kind: InboundMediaKind) -> &'static str {
    match kind {
        InboundMediaKind::Image => ".png",
        InboundMediaKind::Voice => ".amr",
        InboundMediaKind::Video => ".mp4",
        InboundMediaKind::File => ".bin",
    }
}

fn sanitize_filename(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20 {
                '_'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    if s.is_empty() { "attachment".into() } else { s }
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
    if let Some(idx) = header.to_lowercase().find("filename*=utf-8''") {
        let rest = &header[idx + 17..];
        let raw = rest.split(';').next()?.trim();
        return Some(url::form_urlencoded::parse(format!("v={raw}").as_bytes()).next()?.1.to_string());
    }
    if let Some(idx) = header.to_lowercase().find("filename=") {
        let rest = &header[idx + 9..];
        let raw = rest.split(';').next()?.trim().trim_matches('"');
        if !raw.is_empty() {
            return Some(raw.to_string());
        }
    }
    None
}

fn collect_message_id(ack: &Value, ids: &mut Vec<String>) {
    if let Some(id) = ["/body/msgid", "/body/msg_id", "/msgid", "/msg_id"]
        .iter().find_map(|p| ack.pointer(p)?.as_str()).filter(|id| !id.is_empty()) {
        ids.push(id.to_string());
    }
}

/// WeCom quote payloads vary: try every known id location. In
/// practice the aibot callback usually carries only quote text, so
/// callers must fall back to text matching when this returns None.
pub fn extract_quote_msg_id(body: &Value) -> Option<String> {
    for path in [
        &["quote", "msgid"][..],
        &["quote", "msg_id"][..],
        &["quote", "id"][..],
        &["quote", "text", "msgid"][..],
        &["quote", "markdown", "msgid"][..],
        &["quote_msgid"][..],
        &["quote_msg_id"][..],
    ] {
        let mut cur = body;
        for key in path {
            cur = &cur[key];
        }
        if let Some(id) = cur.as_str().filter(|s| !s.trim().is_empty()) {
            return Some(id.to_string());
        }
    }
    None
}


/// Extract (event_key, task_id) from a template_card_event body.
///
/// Field location is inconsistent in the wild: the official docs put
/// them at `body.event.template_card_event.{event_key,task_id}`, the
/// official Node SDK types read `body.event.{event_key,task_id}`, and
/// real clients have been seen carrying neither in the expected spot.
/// Try every known location, then deep-scan the payload for our own
/// button-key shapes (`route:` / `approval:` / `question:`) so a
/// click is never silently dropped.
pub fn extract_card_event_fields(body: &Value) -> (String, Option<String>) {
    fn at<'a>(body: &'a Value, path: &[&str]) -> Option<&'a str> {
        let mut cur = body;
        for key in path {
            cur = &cur[key];
        }
        cur.as_str().filter(|s| !s.trim().is_empty())
    }
    let mut event_key = [
        &["event", "template_card_event", "event_key"][..],
        &["event", "event_key"][..],
        &["event", "template_card_event", "eventKey"][..],
        &["event", "eventKey"][..],
        &["template_card_event", "event_key"][..],
        &["event_key"][..],
        &["eventKey"][..],
    ]
    .iter()
    .find_map(|path| at(body, path))
    .unwrap_or("")
    .to_string();
    let task_id = [
        &["event", "template_card_event", "task_id"][..],
        &["event", "task_id"][..],
        &["event", "template_card_event", "taskId"][..],
        &["event", "taskId"][..],
        &["template_card_event", "task_id"][..],
        &["task_id"][..],
        &["taskId"][..],
    ]
    .iter()
    .find_map(|path| at(body, path))
    .map(str::to_string);
    if event_key.is_empty() {
        if let Some(found) = deep_scan_card_key(body) {
            event_key = found;
        }
    }
    // Only the explicit submit button consumes a dropdown value. Never
    // interpret a selected option as approval, cancellation or navigation.
    if let Some(prefix) = event_key.strip_suffix(":submit") {
        let id = prefix.split(':').nth(1).unwrap_or_default();
        let selected = ["/event/template_card_event", "/event", "/template_card_event", ""]
            .iter().filter_map(|p| body.pointer(p))
            .filter_map(|v| v.get("selected_items").or_else(|| v.get("selectedItems")))
            .find_map(|items| {
                let items = items.get("selected_item").or_else(|| items.get("selectedItem")).unwrap_or(items);
                let item = items.as_array().map(Vec::as_slice).unwrap_or_else(|| std::slice::from_ref(items))
                    .iter().find(|v| v["question_key"].as_str().or(v["questionKey"].as_str()) == Some(id))?;
                let ids = item.get("option_ids").or_else(|| item.get("optionIds"))
                    .or_else(|| item.get("option_id")).or_else(|| item.get("optionId"))?;
                let ids = ids.get("option_id").or_else(|| ids.get("optionId")).unwrap_or(ids);
                match ids.as_array().map(Vec::as_slice) {
                    Some([only]) => only.as_str(),
                    None => ids.as_str(),
                    _ => None,
                }
            });
        if let Some(key) = selected {
            if key.strip_prefix(prefix).and_then(|s| s.strip_prefix(":pick:"))
                .is_some_and(|i| i.parse::<usize>().is_ok()) {
                event_key = key.into();
            }
        }
    }
    (event_key, task_id)
}

fn deep_scan_card_key(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let t = s.trim();
            if (t.starts_with("route:") || t.starts_with("approval:") || t.starts_with("question:"))
                && t.matches(':').count() >= 2
            {
                Some(t.to_string())
            } else {
                // JSON-string payloads: parse and scan inside.
                serde_json::from_str::<Value>(t)
                    .ok()
                    .and_then(|v| deep_scan_card_key(&v))
            }
        }
        Value::Array(items) => items.iter().find_map(deep_scan_card_key),
        Value::Object(map) => map.values().find_map(deep_scan_card_key),
        _ => None,
    }
}

#[cfg(test)]
mod quote_tests {
    use super::*;

    #[test]
    fn quote_id_locations() {
        assert_eq!(
            extract_quote_msg_id(&json!({"quote": {"msgid": "m1", "text": {"content": "hi"}}})),
            Some("m1".to_string())
        );
        assert_eq!(
            extract_quote_msg_id(&json!({"quote": {"text": {"content": "hi"}}})),
            None
        );
        assert_eq!(extract_quote_msg_id(&json!({})), None);
    }

    #[test]
    fn scoped_dropdown_submit_ignores_selection_on_paging_and_forged_targets() {
        let event=|verb:&str, value:&str| json!({"event":{"template_card_event":{
            "event_key":format!("route:g1:{verb}"),"task_id":"g1",
            "selected_items":[{"question_key":"g1","option_ids":[value]}]
        }}});
        let nested = json!({"event":{"template_card_event":{
            "event_key":"question:q-1:submit", "task_id":"q-1",
            "selected_items":{"selected_item":[{"question_key":"q-1",
                "option_ids":{"option_id":["question:q-1:pick:8"]}}]}
        }}});
        assert_eq!(extract_card_event_fields(&nested).0,"question:q-1:pick:8");
        assert_eq!(extract_card_event_fields(&event("submit","route:g1:pick:10")).0,"route:g1:pick:10");
        assert_eq!(extract_card_event_fields(&event("page:1","route:g1:pick:10")).0,"route:g1:page:1");
        for invalid in ["route:g1:approve","route:g2:pick:2","question:g1:pick:2"] {
            assert_eq!(extract_card_event_fields(&event("submit",invalid)).0,"route:g1:submit");
        }
    }

    #[test]
    fn card_event_field_locations() {
        // Official docs shape: nested under template_card_event.
        let (k, t) = extract_card_event_fields(&json!({
            "event": {"eventtype": "template_card_event",
                      "template_card_event": {"card_type": "button_interaction",
                                              "event_key": "route:rt-1:approve",
                                              "task_id": "rt-1"}}
        }));
        assert_eq!(k, "route:rt-1:approve");
        assert_eq!(t.as_deref(), Some("rt-1"));
        // Official Node SDK type shape: flat under event.
        let (k, t) = extract_card_event_fields(&json!({
            "event": {"eventtype": "template_card_event",
                      "event_key": "approval:allow:a1", "task_id": "a1"}
        }));
        assert_eq!(k, "approval:allow:a1");
        assert_eq!(t.as_deref(), Some("a1"));
        // Real-client variant: key buried in a JSON string elsewhere.
        let (k, _) = extract_card_event_fields(&json!({
            "event": {"eventtype": "template_card_event",
                      "payload": "{\"k\":\"question:q1:0\"}"}
        }));
        assert_eq!(k, "question:q1:0");
        // Nothing usable: empty key, caller must still reply, not drop.
        let (k, t) = extract_card_event_fields(&json!({"event": {"eventtype": "template_card_event"}}));
        assert!(k.is_empty());
        assert!(t.is_none());
    }
}
