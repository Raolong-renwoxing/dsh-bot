use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientRequestEnvelope<'a> {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub rpc_id: &'a str,
    pub method: &'a str,
    pub payload: Value,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerResponseEnvelope {
    #[serde(rename = "type")]
    pub kind: String,
    pub rpc_id: String,
    pub result: RemoteResultEnvelope,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum RemoteResultEnvelope {
    Ok { ok: bool, value: Value },
    Err { ok: bool, error: RemoteWireError },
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
pub enum StreamClientMessage {
    Open {
        #[serde(rename = "streamId")]
        stream_id: String,
        endpoint: String,
        payload: Value,
    },
    Cancel {
        #[serde(rename = "streamId")]
        stream_id: String,
    },
    End {
        #[serde(rename = "streamId")]
        stream_id: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum StreamServerMessage {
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
pub enum RemoteEventFrame {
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
pub struct RemoteHostInfo {
    #[serde(default)]
    pub home: String,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_dsh_event_ready_and_waterfall_frames() {
        let ready = r#"{"type":"ready","clientId":"c-1","host":{"home":"C:\\Users\\demo"}}"#;
        let parsed: RemoteEventFrame = serde_json::from_str(ready).unwrap();
        assert!(matches!(parsed, RemoteEventFrame::Ready { client_id, .. } if client_id == "c-1"));

        let wf = r#"{"type":"waterfall","event":"approval/request","eventId":"e-1","agentId":"a-1","request":{"toolName":"bash","reason":"ls"}}"#;
        let parsed_wf: RemoteEventFrame = serde_json::from_str(wf).unwrap();
        assert!(matches!(parsed_wf, RemoteEventFrame::Waterfall { event, .. } if event == "approval/request"));
    }
}
