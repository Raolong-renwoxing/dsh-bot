use super::models::{
    ChatMessage, ConnectivityTestResult, StoredWeComConfig, TaskStatus, WsServerEvent,
};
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

#[derive(Default)]
pub(super) struct ConversationState {
    seen: VecDeque<String>,
    jobs: JoinSet<(Value, Option<(String, Delivery)>)>,
    chats: HashMap<(u8, String, String), Arc<Mutex<ChatContext>>>,
    // Retain destination and unacknowledged chunks across socket reconnects.
    deliveries: HashMap<String, Delivery>,
}

#[derive(Default)]
struct ChatContext {
    recent: Option<(String, usize)>,
    pending: Option<WorkspaceChoice>,
}

struct WorkspaceChoice {
    created: Instant,
    prompt: String,
    choices: Vec<super::dsh_bridge::DshWorkspaceInfo>,
}

struct Delivery {
    task_id: String,
    first_message: usize,
    chat_id: String,
    chat_type: u8,
    chunks: VecDeque<String>,
    in_flight: Option<(String, Instant)>,
    attempts: u8,
    blocker: Option<String>,
}

impl Delivery {
    fn new(msg: &Incoming, task_id: String, first_message: usize) -> Self {
        Self {
            task_id,
            first_message,
            chat_id: msg.chat_id.clone(),
            chat_type: msg.chat_type,
            chunks: VecDeque::new(),
            in_flight: None,
            attempts: 0,
            blocker: None,
        }
    }

    fn queue(&mut self, mut text: &str) {
        while !text.is_empty() {
            let (chunk, tail) = text.split_at(text.floor_char_boundary(3800.min(text.len())));
            self.chunks.push_back(chunk.to_owned());
            text = tail;
        }
    }

    fn queue_status(&mut self, task: &str, status: TaskStatus, updated: &str) {
        if self.blocker.as_deref() == Some(updated) {
            return;
        }
        let note = match status {
            TaskStatus::WaitingApproval => "正在等待审批，请检查 ChaoBot 或 DSH 桌面端的确认提示。",
            TaskStatus::Paused => "已暂停，请在 ChaoBot 桌面端查看并处理。",
            TaskStatus::Cancelled => "已取消。",
            _ => return,
        };
        self.blocker = (status != TaskStatus::Cancelled).then(|| updated.to_owned());
        self.queue(&format!("任务 {task} {note}"));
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

    async fn flush(&mut self, st: &BackendState, ws: &mut Socket) -> Result<()> {
        let mut failed = Vec::new();
        for (key, delivery) in &mut self.deliveries {
            let task = delivery.task_id.clone();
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
                    .and_then(|messages| turn_reply(messages, &task, delivery.first_message))
                {
                    delivery.blocker = None;
                    delivery.queue(reply);
                } else if let Some(active) = state.tasks.iter().find(|t| t.id == task) {
                    delivery.queue_status(&task, active.status, &active.updated_at);
                }
            }
            if let Some(frame) = delivery.next_frame() {
                send(ws, frame).await?;
            }
        }
        for key in failed {
            let Some(Delivery { task_id: task, .. }) = self.deliveries.remove(&key) else {
                continue;
            };
            st.push_log(format!(
                "WARN 企业微信任务 {task} 回传未获确认，请在主会话查看结果"
            ))
            .await;
        }
        Ok(())
    }
}

// A task can have many turns. Never deliver a prior answer or the dispatch card.
fn turn_reply<'a>(messages: &'a [ChatMessage], task: &str, first: usize) -> Option<&'a str> {
    messages
        .get(first..)?
        .iter()
        .find(|msg| {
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

async fn answer(
    st: Arc<BackendState>,
    msg: &Incoming,
    context: &mut ChatContext,
) -> (String, Option<String>) {
    if msg.content.is_empty() {
        return ("请发送文字消息。".into(), None);
    }
    if matches!(msg.content.as_str(), "帮助" | "怎么派单" | "DSH 帮助") {
        return ("派单：在 demo 工作区补单测\n进度 — 查看最近任务\n结果 — 取回最近一次回复\n继续：列出测试结果 — 在原会话追问".into(), None);
    }
    let mut content = msg.content.clone();
    let mut repo_root = None;
    if let Some(pending) = context.pending.take() {
        if matches!(content.as_str(), "取消" | "算了" | "不用了") {
            return ("已取消，本次没有派单。".into(), None);
        }
        if content.chars().all(|c| c.is_ascii_digit()) {
            if pending.created.elapsed() > Duration::from_secs(300) {
                return ("工作区选择已过期，请重新发送任务。".into(), None);
            }
            let index = content.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            let Some(selected) = index.and_then(|i| pending.choices.get(i)) else {
                context.pending = Some(pending);
                return (
                    "编号不在列表里，请回复列表中的编号或「取消」。".into(),
                    None,
                );
            };
            let workspaces = st.dsh_bridge.workspaces_snapshot().await;
            if !workspaces
                .iter()
                .any(|w| w.id == selected.id && w.path == selected.path)
            {
                return ("工作区已变更，未派单。请重新发送任务。".into(), None);
            }
            content = pending.prompt;
            repo_root = Some(selected.path.clone());
        }
    }
    let followup = msg
        .content
        .strip_prefix("继续：")
        .or_else(|| msg.content.strip_prefix("继续:"))
        .or_else(|| msg.content.strip_prefix("继续 "))
        .map(str::trim);
    let status_query = matches!(
        msg.content.trim_end_matches(['?', '？']),
        "进度" | "查看进度" | "任务进度" | "进度如何" | "怎么样了" | "完成了吗"
    );
    let result_query = match msg.content.as_str() {
        "结果" | "查看结果" | "任务结果" => Some(1),
        other => other
            .strip_prefix("结果 ")
            .and_then(|n| n.trim().parse::<usize>().ok()),
    };
    let outcome = if status_query || result_query.is_some() || followup.is_some() {
        let Some((id, first)) = context.recent.as_ref() else {
            return (
                "当前聊天还没有你的 DSH 任务。发送「派单：任务内容」即可开始。".into(),
                None,
            );
        };
        if status_query || result_query.is_some() {
            let archived = st.dsh_bridge.archived_session_ids().await;
            let state = st.state.read().await;
            let Some(task) = state.tasks.iter().find(|task| {
                &task.id == id
                    && !task.archived
                    && !task
                        .native_session_id
                        .as_ref()
                        .is_some_and(|sid| archived.contains(sid))
            }) else {
                return ("上次任务已归档或不存在。".into(), None);
            };
            if let Some(page) = result_query {
                if let Some(reply) = state
                    .messages
                    .get("chaobot")
                    .and_then(|messages| turn_reply(messages, id, *first))
                {
                    return (result_page(reply, page), None);
                }
            }
            let status = match task.status {
                TaskStatus::Running => "执行中",
                TaskStatus::Queued => "排队中",
                TaskStatus::WaitingApproval => "等待桌面审批",
                TaskStatus::Paused => "已暂停",
                TaskStatus::Completed => "已完成",
                TaskStatus::Failed => "执行失败",
                TaskStatus::Cancelled => "已取消",
            };
            return (
                format!(
                    "{} · {id} · {status}\n{}",
                    task.project_name, task.last_output_preview
                ),
                None,
            );
        }
        let prompt = followup.unwrap_or_default();
        if prompt.is_empty() {
            return ("请在「继续：」后面写上要追问的内容。".into(), None);
        }
        super::server::continue_dsh_task(&st, id, prompt.to_owned(), "wecom", None).await
    } else {
        handle_master_message(
            st,
            MasterMessageInput {
                content,
                source: "wecom",
                force_dispatch: repo_root.is_some(),
                repo_root,
                dsh_options: None,
                worker: None,
            },
        )
        .await
    };
    if !outcome.workspace_choices.is_empty() {
        context.pending = Some(WorkspaceChoice {
            created: Instant::now(),
            prompt: msg.content.clone(),
            choices: outcome.workspace_choices,
        });
    }
    if outcome.intercepted {
        return (
            format!(
                "{}\n请在 ChaoBot 桌面端查看审批卡片，企业微信回复不会放行。",
                outcome.reply
            ),
            None,
        );
    }
    let mut reply = outcome.reply;
    if outcome.dispatched_task_id.is_some() && followup.is_none() {
        reply.push_str("\n发「进度」查状态，「结果」取回回复，「继续：问题」接着聊。");
    }
    (reply, outcome.dispatched_task_id)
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
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    heartbeat.tick().await;
    let mut last_received = Instant::now();
    let mut delivery_tick = tokio::time::interval(Duration::from_millis(500));
    // WeCom correlates both stream updates by req_id. Wait for the first ACK
    // before finishing a fast response, without blocking the reader or heartbeat.
    let mut pending: HashMap<String, tokio::sync::oneshot::Sender<()>> = HashMap::new();
    loop {
        tokio::select! {
            _ = delivery_tick.tick(), if !conversation.deliveries.is_empty() => {
                conversation.flush(&st, &mut ws).await?;
            }
            _ = heartbeat.tick() => {
                if last_received.elapsed() > Duration::from_secs(75) { return Err("心跳超时"); }
                send(&mut ws, json!({"cmd":"ping","headers":{"req_id":Uuid::new_v4().to_string()}})).await?;
            }
            Some(result) = conversation.jobs.join_next(), if !conversation.jobs.is_empty() => {
                if let Ok((reply, dispatch)) = result {
                    if let Some((task, delivery)) = dispatch {
                        conversation.deliveries.insert(task, delivery);
                    }
                    send(&mut ws, reply).await?;
                }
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
                if frame["errcode"] == 0 {
                    if let Some(req) = frame["headers"]["req_id"].as_str() {
                        conversation.acknowledge(req);
                    }
                }
                if frame["errcode"].is_number() {
                    if let Some(tx) = frame["headers"]["req_id"].as_str().and_then(|id| pending.remove(id)) {
                        let _ = tx.send(());
                    }
                }
                let Some(msg) = incoming(&frame, cfg) else { continue };
                let seen = &mut conversation.seen;
                if seen.contains(&msg.id) { continue; }
                let stream = Uuid::new_v4().simple().to_string();
                if conversation.jobs.len() >= 32 {
                    send(&mut ws, response(&msg.req, &stream, "当前请求较多，请稍后重试。", true)).await?;
                    continue;
                }
                send(&mut ws, response(&msg.req, &stream, "正在处理…", false)).await?;
                seen.push_back(msg.id.clone());
                if seen.len() > 512 { seen.pop_front(); }
                let (tx, ack) = tokio::sync::oneshot::channel();
                pending.insert(msg.req.clone(), tx);
                let key = (msg.chat_type, msg.chat_id.clone(), msg.sender.clone());
                let lock = conversation.chats.entry(key).or_default().clone();
                let state = st.clone();
                conversation.jobs.spawn(async move {
                    let mut context = lock.lock().await;
                    let first = state.state.read().await.messages.get("chaobot").map_or(0, Vec::len);
                    let ((reply, task), _) = tokio::join!(
                        answer(state, &msg, &mut context),
                        timeout(Duration::from_secs(3), ack)
                    );
                    let delivery = task.map(|id| {
                        context.recent = Some((id.clone(), first));
                        (msg.id.clone(), Delivery::new(&msg, id, first))
                    });
                    (response(&msg.req, &stream, &reply, true), delivery)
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
            let mut conversation = ConversationState::default();
            let mut delay = 2;
            loop {
                let start = Instant::now();
                let reason = match connect(URL, &cfg.bot_id, &cfg.secret).await {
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
        delivery.queue_status("t-1", TaskStatus::WaitingApproval, "update1");
        let notice = delivery.next_frame().unwrap();
        let mut conversation = ConversationState::default();
        conversation.deliveries.insert("t-1".into(), delivery);
        conversation.acknowledge(notice["headers"]["req_id"].as_str().unwrap());
        let delivery = conversation.deliveries.get_mut("t-1").unwrap();
        delivery.queue_status("t-1", TaskStatus::WaitingApproval, "update1");
        assert!(delivery.next_frame().is_none());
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
