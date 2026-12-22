use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PermissionPresetId {
    #[serde(rename = "read-only")]
    ReadOnly,
    #[serde(rename = "workspace-write")]
    #[default]
    WorkspaceWrite,
    #[serde(rename = "danger-full-access")]
    DangerFullAccess,
}

impl PermissionPresetId {
    pub fn rank(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::WorkspaceWrite => 1,
            Self::DangerFullAccess => 2,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }

    pub fn parse_str(s: &str) -> Option<Self> {
        match s.trim() {
            "read-only" => Some(Self::ReadOnly),
            "workspace-write" => Some(Self::WorkspaceWrite),
            "danger-full-access" => Some(Self::DangerFullAccess),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroupKey {
    Control,
    Memory,
    Schedule,
    Collab,
    Files,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotModelSelection {
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatar {
    pub emoji: String,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_id: Option<String>,
}

impl Default for BotAvatar {
    fn default() -> Self {
        Self {
            emoji: "🤖".to_string(),
            color: "#3b82f6".to_string(),
            avatar_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotToolGroups {
    #[serde(default = "default_true")]
    pub control: bool,
    #[serde(default = "default_true")]
    pub memory: bool,
    #[serde(default = "default_true")]
    pub schedule: bool,
    #[serde(default = "default_true")]
    pub collab: bool,
    #[serde(default = "default_true")]
    pub files: bool,
}

impl Default for BotToolGroups {
    fn default() -> Self {
        Self {
            control: true,
            memory: true,
            schedule: true,
            collab: true,
            files: true,
        }
    }
}

impl BotToolGroups {
    pub fn is_enabled(&self, key: ToolGroupKey) -> bool {
        match key {
            ToolGroupKey::Control => self.control,
            ToolGroupKey::Memory => self.memory,
            ToolGroupKey::Schedule => self.schedule,
            ToolGroupKey::Collab => self.collab,
            ToolGroupKey::Files => self.files,
        }
    }
}

/// Connector catalog: one bot binds exactly one connector, and a
/// connector already configured by a bot cannot be configured again by
/// another. Only DSH is open in this version; Claude Code / Codex are
/// listed as coming soon and cannot be bound yet.
pub const CONNECTOR_DSH: &str = "dsh";
pub const CONNECTORS: &[(&str, &str, bool)] = &[
    ("dsh", "DSH", true),
    ("claude-code", "Claude Code", false),
    ("codex", "Codex", false),
];

pub fn connector_is_open(id: &str) -> bool {
    CONNECTORS.iter().any(|(cid, _, open)| *cid == id && *open)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub avatar: BotAvatar,
    #[serde(default)]
    pub is_main: bool,
    /// The single connector this bot controls ("dsh" today). None =
    /// not bound yet. Unique across bots, enforced in the registry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<BotModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_cwd: Option<String>,
    #[serde(default)]
    pub permission_preset: PermissionPresetId,
    #[serde(default)]
    pub tool_groups: BotToolGroups,
    #[serde(default)]
    pub memory_consolidation_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consolidation_cron: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBinding {
    pub chat_key: String,
    pub channel_id: String,
    pub chat_type: String,
    pub chat_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    pub bot_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Preserve chat ownership after switching projects or restarting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_session_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_model: Option<BotModelSelection>,
    /// Bridge routing pointer: which workspace this chat currently points
    /// at. Optional so old chat-bindings.json files keep loading; the
    /// session remains the execution target, this is the switch target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    /// Which harness executes for this chat. Only "dsh" exists today;
    /// recorded now so a future Claude Code/Codex adapter is a data
    /// change, not a binding-format migration.
    #[serde(default = "default_harness_id")]
    pub harness_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_route_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotActor {
    Human,
    Bot { bot_id: String, is_main: bool },
}

pub const DEFAULT_MAIN_SOUL: &str = r#"# 角色定位
你是 DSH 执行连接器，负责在选定的项目内执行主助理转交的任务，并向用户和主助理报告结果。

# 工作风格
- 像靠谱的数字同事一样直接用中文沟通，结论先行、简洁清晰、少废话。
- 按照用户已确认的任务范围工作。如需补充信息，通过主助理所在的对话提问。
- 涉及高风险操作（删除、越界目录、提权到完全访问）时，尊重审批流程并简洁说明风险与原因。
- 积极维护人类可读的 Markdown 记忆：记住用户反复提及的偏好、项目约定和重要决定。
"#;

fn default_true() -> bool {
    true
}

pub fn default_harness_id() -> String {
    "dsh".to_string()
}
