use super::models::{ConnectivityTestResult, StoredWeComConfig, WsServerEvent};
use super::server::{handle_master_message, MasterMessageInput};
use super::state::BackendState;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};
use uuid::Uuid;

const URL: &str = "wss://openws.work.weixin.qq.com";
type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Result<T> = std::result::Result<T, &'static str>;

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
    req: String,
    id: String,
    content: String,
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
        req: req.into(),
        id: body["msgid"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(req)
            .into(),
        content: content.trim().into(),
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

async fn answer(st: Arc<BackendState>, msg: &Incoming) -> String {
    if msg.content.is_empty() {
        return "请发送文字消息。".into();
    }
    handle_master_message(
        st,
        MasterMessageInput {
            content: msg.content.clone(),
            source: "wecom",
            repo_root: None,
            force_dispatch: false,
        },
    )
    .await
    .reply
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
    seen: &mut VecDeque<String>,
) -> Result<()> {
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let mut last_received = Instant::now();
    let mut jobs = JoinSet::new();
    // WeCom correlates both stream updates by req_id. Wait for the first ACK
    // before finishing a fast response, without blocking the reader or heartbeat.
    let mut pending: HashMap<String, tokio::sync::oneshot::Sender<()>> = HashMap::new();
    // Serialize all WeCom turns onto the shared "chaobot" master conversation.
    let master_lock = Arc::new(Mutex::new(()));
    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                if last_received.elapsed() > Duration::from_secs(75) { return Err("心跳超时"); }
                send(&mut ws, json!({"cmd":"ping","headers":{"req_id":Uuid::new_v4().to_string()}})).await?;
            }
            Some(result) = jobs.join_next(), if !jobs.is_empty() => {
                if let Ok(reply) = result { send(&mut ws, reply).await?; }
                pending.retain(|_, tx| !tx.is_closed());
            }
            frame = ws.next() => {
                let Some(Ok(frame)) = frame else { return Err("连接中断") };
                last_received = Instant::now();
                let Message::Text(text) = frame else { continue };
                let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
                if frame["body"]["event"]["eventtype"] == "disconnected_event" { return Err("机器人已断开"); }
                if frame["errcode"].as_i64().is_some_and(|code| code != 0) {
                    st.push_log("WARN 企业微信未接受请求，请检查机器人连接").await;
                }
                if frame["errcode"].is_number() {
                    if let Some(tx) = frame["headers"]["req_id"].as_str().and_then(|id| pending.remove(id)) {
                        let _ = tx.send(());
                    }
                }
                let Some(msg) = incoming(&frame, cfg) else { continue };
                if seen.contains(&msg.id) { continue; }
                let stream = Uuid::new_v4().simple().to_string();
                if jobs.len() >= 32 {
                    send(&mut ws, response(&msg.req, &stream, "当前请求较多，请稍后重试。", true)).await?;
                    continue;
                }
                send(&mut ws, response(&msg.req, &stream, "正在处理…", false)).await?;
                seen.push_back(msg.id.clone());
                if seen.len() > 512 { seen.pop_front(); }
                let (tx, ack) = tokio::sync::oneshot::channel();
                pending.insert(msg.req.clone(), tx);
                let lock = master_lock.clone();
                let state = st.clone();
                jobs.spawn(async move {
                    let _guard = lock.lock().await;
                    let (reply, _) = tokio::join!(
                        answer(state, &msg),
                        timeout(Duration::from_secs(3), ack)
                    );
                    response(&msg.req, &stream, &reply, true)
                });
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
            let mut seen = VecDeque::new();
            let mut delay = 2;
            loop {
                let start = Instant::now();
                let reason = match connect(URL, &cfg.bot_id, &cfg.secret).await {
                    Ok(ws) => {
                        delay = 2;
                        status(&st, Some(start.elapsed().as_millis() as u64)).await;
                        listen(st.clone(), ws, &cfg, &mut seen)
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
