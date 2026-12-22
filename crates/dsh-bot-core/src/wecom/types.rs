use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{GroupPolicy, WeComRoutingMode};

pub const WECOM_MAX_MESSAGE_CHARS: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChannelConnectionState {
    Connecting,
    Connected,
    #[default]
    Disconnected,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelStatusSnapshot {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub state: ChannelConnectionState,
    pub masked_bot_id: String,
    pub has_secret: bool,
    pub routing_mode: WeComRoutingMode,
    pub default_bot_id: String,
    pub group_policy: GroupPolicy,
    pub group_allow_from: Vec<String>,
    pub allow_all_users: bool,
    pub allowed_user_ids: Vec<String>,
    pub last_status_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_traffic_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub health_summary: String,
    pub disconnected_by_other: bool,
    pub reconnect_attempts: usize,
    pub auto_reconnect_paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_known_chat_id: Option<String>,
    #[serde(default)]
    pub direct_chat_ids: Vec<String>,
    pub desktop_chat_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameHeaders {
    pub req_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplyFrameRef {
    pub headers: FrameHeaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InboundMediaKind {
    Image,
    File,
    Voice,
    Video,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundMediaAttachment {
    pub kind: InboundMediaKind,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aes_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WeComInboundMessage {
    pub channel_id: String,
    pub channel_name: String,
    pub msg_id: String,
    pub ai_bot_id: String,
    pub chat_type: String, // "single" | "group"
    pub chat_id: String,
    pub user_id: String,
    pub text: String,
    pub raw_msg_type: String,
    pub quote_text: Option<String>,
    /// Quoted message id when WeCom provides one (quote.msgid etc.).
    pub quote_msg_id: Option<String>,
    pub attachments: Vec<InboundMediaAttachment>,
    pub response_url: Option<String>,
    pub timestamp_ms: i64,
    pub frame: ReplyFrameRef,
}

#[derive(Debug, Clone)]
pub struct WeComCardEvent {
    pub channel_id: String,
    pub msg_id: String,
    pub chat_type: String,
    pub chat_id: String,
    pub user_id: String,
    pub event_key: String,
    pub task_id: Option<String>,
    pub frame: ReplyFrameRef,
}

#[derive(Debug, Clone)]
pub struct WeComEnterChatEvent {
    pub channel_id: String,
    pub user_id: String,
    pub frame: ReplyFrameRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateCardAction {
    pub key: String,
    pub text: String,
    pub style: String, // "primary" | "default" | "danger"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateCardField {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateCardLink {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimpleTemplateCardSpec {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub task_id: String,
    pub actions: Vec<TemplateCardAction>,
    #[serde(default)]
    pub selection: Vec<TemplateCardAction>,
    pub source_desc: Option<String>,
    pub source_desc_color: Option<u8>,
    pub danger: bool,
    pub fields: Vec<TemplateCardField>,
    pub links: Vec<TemplateCardLink>,
    pub footer: Option<String>,
}

#[derive(Debug, Clone)]
pub enum OutboundWsFrame {
    Raw(Value),
}
