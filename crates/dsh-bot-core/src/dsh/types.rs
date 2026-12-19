use serde::{Deserialize, Serialize};

use crate::config::DshConnectionMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DshConnectionState {
    #[default]
    Disconnected,
    Starting,
    Connecting,
    Connected,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshStatusSnapshot {
    pub mode: DshConnectionMode,
    pub state: DshConnectionState,
    pub managed_running: bool,
    pub managed_pid: Option<u32>,
    pub base_url: Option<String>,
    pub host_home: Option<String>,
    pub client_id: Option<String>,
    pub mcp_registered: bool,
    pub last_error: Option<String>,
    pub detail: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshModelInfo {
    pub provider: String,
    pub model: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshPermissionPresetInfo {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshWorkspaceInfo {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshSessionSummary {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryListingView {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub entries: Vec<DirectoryEntryView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryEntryView {
    pub name: String,
    pub path: String,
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
        args: Vec<serde_json::Value>,
    },
    Waterfall {
        event: String,
        event_id: String,
        agent_id: String,
        request: serde_json::Value,
    },
    CancelWaterfall {
        event_id: String,
    },
    StreamItem {
        stream_id: String,
        value: serde_json::Value,
    },
    StreamEnded {
        stream_id: String,
        error: Option<String>,
    },
}
