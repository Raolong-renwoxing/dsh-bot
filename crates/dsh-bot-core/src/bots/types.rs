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

/// Built-in avatar ids shipped with the frontend (see src/lib/avatars.ts,
/// the single source of truth for name/role/image). Kept in sync by hand:
/// adding an avatar means adding it there and here.
pub const DEFAULT_AVATAR_ID: &str = "whale-controller";
pub const BUILT_IN_AVATAR_IDS: &[&str] = &[
    "whale-controller",
    "penguin-detective",
    "pink-whale-engineer",
    "octopus-social",
    "crab-video",
    "black-fox-terminal",
    "panda-ops",
    "sloth-scheduler",
    "bee-growth",
    "koala-support",
    "bat-nightwatch",
    "dragon-coordinator",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAvatar {
    pub emoji: String,
    pub color: String,
    /// Built-in avatar selection. Optional so old bots.json files without
    /// it keep loading; normalized to a known id (default when missing or
    /// unknown) by `normalized()` before saving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_id: Option<String>,
}

impl BotAvatar {
    pub fn normalized(mut self) -> Self {
        let known = self
            .avatar_id
            .as_deref()
            .map(str::trim)
            .filter(|id| BUILT_IN_AVATAR_IDS.contains(id));
        self.avatar_id = Some(known.unwrap_or(DEFAULT_AVATAR_ID).to_string());
        self
    }
}

impl Default for BotAvatar {
    fn default() -> Self {
        Self {
            emoji: "🤖".to_string(),
            color: "#3b82f6".to_string(),
            avatar_id: Some(DEFAULT_AVATAR_ID.to_string()),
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
你是团队的主助理（Main Bot），长期运行在用户本机的 DSH Bot 桌面应用中，通过企业微信随时接受指挥并操控 DeepSeek Harness (dsh)。

# 工作风格
- 像靠谱的数字同事一样直接用中文沟通，结论先行、简洁清晰、少废话。
- 用户无需输入任何斜杠命令：当用户用自然语言表达切换项目/目录、更换模型、查找或接管历史会话、压缩上下文、停止任务、记住偏好、设定时提醒、或安排其他专家 Bot 协作时，主动调用对应 MCP 工具直接完成。
- 涉及高风险操作（删除、越界目录、提权到完全访问）时，尊重审批流程并简洁说明风险与原因。
- 积极维护人类可读的 Markdown 记忆：记住用户反复提及的偏好、项目约定和重要决定。
"#;

fn default_true() -> bool {
    true
}

pub fn default_harness_id() -> String {
    "dsh".to_string()
}
