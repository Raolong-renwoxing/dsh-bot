use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use uuid::Uuid;

use crate::fs_util::atomic_write_json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GroupPolicy {
    Open,
    /// New channels default to allowlist: unbound groups get no response
    /// until the owner binds a user/group. Existing saved configs keep
    /// whatever they already have.
    #[default]
    Allowlist,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WeComRoutingMode {
    Dedicated,
    #[default]
    Portal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DshConnectionMode {
    #[default]
    Managed,
    External,
    DesktopBridge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeComChannelConfig {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub bot_id: String,
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub routing_mode: WeComRoutingMode,
    #[serde(default)]
    pub default_bot_id: String,
    #[serde(default)]
    pub group_policy: GroupPolicy,
    #[serde(default)]
    pub group_allow_from: Vec<String>,
    #[serde(default)]
    pub allow_all_users: bool,
    #[serde(default)]
    pub allowed_user_ids: Vec<String>,
    /// A desktop selection among existing direct chats, independent of the access policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_chat_id: Option<String>,
}

impl WeComChannelConfig {
    pub fn allows_user(&self, policy: &PolicyConfig, user: &str) -> bool {
        !user.trim().is_empty() && (self.allow_all_users || policy.allow_all_users
            || self.allowed_user_ids.iter().any(|id| id == user)
            || ["*", self.id.as_str()].iter().any(|key| policy.allowed_user_ids.get(*key)
                .is_some_and(|ids| ids.iter().any(|id| id == user))))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshConnectionConfig {
    #[serde(default)]
    pub mode: DshConnectionMode,
    #[serde(default = "default_dsh_port")]
    pub managed_port: u16,
    #[serde(default = "default_dsh_command")]
    pub dsh_command: String,
    #[serde(default = "default_external_url")]
    pub external_url: String,
    #[serde(default)]
    pub external_token: String,
    #[serde(default = "default_false")]
    pub auto_start_managed: bool,
    #[serde(default = "default_true")]
    pub auto_register_mcp: bool,
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
}

impl Default for DshConnectionConfig {
    fn default() -> Self {
        Self {
            mode: DshConnectionMode::Managed,
            managed_port: default_dsh_port(),
            dsh_command: default_dsh_command(),
            external_url: default_external_url(),
            external_token: String::new(),
            auto_start_managed: false,
            auto_register_mcp: true,
            minimize_to_tray: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    #[serde(default = "generate_mcp_token")]
    pub token: String,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            port: default_mcp_port(),
            token: generate_mcp_token(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicyConfig {
    #[serde(default = "default_stream_throttle_ms")]
    pub stream_throttle_ms: u64,
    #[serde(default = "default_merge_timeout_secs")]
    pub merge_timeout_secs: f64,
    #[serde(default = "default_approval_timeout_secs")]
    pub approval_timeout_secs: u64,
    #[serde(default = "default_question_timeout_secs")]
    pub question_timeout_secs: u64,
    #[serde(default = "default_true")]
    pub escape_commands_enabled: bool,
    #[serde(default = "default_max_bot_hops")]
    pub max_bot_hops: u32,
    #[serde(default = "default_memory_index_max_chars")]
    pub memory_index_max_chars: usize,
    #[serde(default)]
    pub allow_all_users: bool,
    #[serde(default)]
    pub allowed_user_ids: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub allowed_workspace_roots: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            stream_throttle_ms: default_stream_throttle_ms(),
            merge_timeout_secs: default_merge_timeout_secs(),
            approval_timeout_secs: default_approval_timeout_secs(),
            question_timeout_secs: default_question_timeout_secs(),
            escape_commands_enabled: true,
            max_bot_hops: default_max_bot_hops(),
            memory_index_max_chars: default_memory_index_max_chars(),
            allow_all_users: false,
            allowed_user_ids: HashMap::new(),
            allowed_workspace_roots: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub dsh: DshConnectionConfig,
    #[serde(default)]
    pub mcp: McpServerConfig,
    #[serde(default)]
    pub policy: PolicyConfig,
    #[serde(default)]
    pub channels: Vec<WeComChannelConfig>,
    /// Bot-owned small-model translator. Independent from any harness
    /// connector; absent in old app-config.json files, hence the default.
    #[serde(default)]
    pub translator: TranslatorConfig,
}

impl AppConfig {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let cfg: Self = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        atomic_write_json(path, self)
    }
}

/// OpenAI-compatible small-model ("translator") configuration.
///
/// The translator only turns user language into a structured routing
/// command and polishes the final reply. It never executes work itself.
/// `enabled` defaults to false and an empty `api_key`/`base_url`/`model`
/// also disables API calls, so an unconfigured install silently uses the
/// deterministic rule router. The UI flips `enabled` on as soon as the
/// user saves a provider preset + key ("配好即启用").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TranslatorConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Preset id chosen in the UI (deepseek/qwen/openai/openrouter/custom).
    /// Informational only; the wire protocol is always OpenAI-compatible.
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    /// Stored in app-config.json like the other channel secrets today.
    /// Never sent back to the frontend in full (see Tauri commands).
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_translator_timeout_ms")]
    pub timeout_ms: u64,
    /// Humanize the final reply in the bot's own voice (de-AI,
    /// compress, keep every fact). Default ON; any fact loss in
    /// validation falls back to the verbatim original.
    #[serde(default = "default_true")]
    pub polish_output: bool,
    /// Below this confidence a model-proposed switch needs confirmation.
    #[serde(default = "default_translator_min_confidence")]
    pub min_confidence: f64,
}

impl Default for TranslatorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            timeout_ms: default_translator_timeout_ms(),
            polish_output: true,
            min_confidence: default_translator_min_confidence(),
        }
    }
}

/// Normalize a user-supplied OpenAI-compatible base URL: trim whitespace and
/// add a default scheme (`http://` for loopback hosts, `https://` otherwise)
/// when the user omitted `http://` or `https://`.
pub fn normalize_base_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains("://") {
        return trimmed.to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    let is_local = lower.starts_with("localhost")
        || lower.starts_with("127.")
        || lower.starts_with("[::1]")
        || lower.starts_with("::1");
    if is_local {
        format!("http://{trimmed}")
    } else {
        format!("https://{trimmed}")
    }
}

/// True when `raw` points to a local loopback interface (`localhost`,
/// `127.0.0.1`, `::1`, or any loopback IP). Used to bypass system proxies
/// and allow keyless local gateways.
pub fn is_loopback_url(raw: &str) -> bool {
    let normalized = normalize_base_url(raw);
    let Ok(parsed) = url::Url::parse(&normalized) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let trimmed = host.trim_matches(|c| c == '[' || c == ']');
    if trimmed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    trimmed
        .parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

impl TranslatorConfig {
    /// True only when an API call is actually possible. Anything else
    /// means "use the rule router", never an error for the user.
    /// Loopback URLs (local OpenAI-compatible gateways) may omit the API key.
    pub fn is_ready(&self) -> bool {
        self.enabled
            && !self.base_url.trim().is_empty()
            && !self.model.trim().is_empty()
            && (!self.api_key.trim().is_empty() || is_loopback_url(&self.base_url))
    }

    pub fn clamped_timeout_ms(&self) -> u64 {
        self.timeout_ms.clamp(500, 120_000)
    }

    pub fn clamped_min_confidence(&self) -> f64 {
        if self.min_confidence.is_finite() {
            self.min_confidence.clamp(0.0, 1.0)
        } else {
            default_translator_min_confidence()
        }
    }
}

/// Mask a Bot ID or token for safe display in UI and audit logs.
pub fn mask_secret_id(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 6 {
        return "***".to_string();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}***{tail}")
}

/// Parse a DSH web launch URL (`http://127.0.0.1:3080/?token=...`) into `(base_url, Option<token>)`.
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
        let mut base = format!("{}://{}", parsed.scheme(), parsed.host_str().unwrap_or("127.0.0.1"));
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

/// Attempt to detect legacy WeCom channel configs saved inside `$DSH_HOME/profiles/web/cordis.patch.yml`.
pub fn detect_legacy_wecom_channels(dsh_home: &Path) -> Vec<WeComChannelConfig> {
    let candidates = [
        dsh_home.join("profiles").join("web").join("cordis.patch.yml"),
        dsh_home.join("profiles").join("web").join("settings.yml"),
    ];
    for file in candidates {
        if !file.exists() {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&content) else {
            continue;
        };
        let mut found = Vec::new();
        collect_legacy_channels(&value, &mut found);
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

fn collect_legacy_channels(val: &serde_yaml::Value, out: &mut Vec<WeComChannelConfig>) {
    match val {
        serde_yaml::Value::Mapping(map) => {
            if let Some(serde_yaml::Value::String(id)) = map.get(serde_yaml::Value::String("id".into())) {
                if id == "dsh-bot" {
                    if let Some(cfg) = map.get(serde_yaml::Value::String("config".into())) {
                        if let Some(serde_yaml::Value::Sequence(ch_list)) =
                            cfg.get("channels")
                        {
                            for ch in ch_list {
                                if let Ok(parsed) = serde_yaml::from_value::<WeComChannelConfig>(ch.clone()) {
                                    if !parsed.id.is_empty() {
                                        out.push(parsed);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for v in map.values() {
                collect_legacy_channels(v, out);
            }
        }
        serde_yaml::Value::Sequence(seq) => {
            for item in seq {
                collect_legacy_channels(item, out);
            }
        }
        _ => {}
    }
}

pub fn generate_mcp_token() -> String {
    format!("dshbot_{}", Uuid::new_v4().simple())
}

fn default_true() -> bool {
    true
}
fn default_false() -> bool {
    false
}
fn default_dsh_port() -> u16 {
    3080
}
fn default_dsh_command() -> String {
    "dsh".to_string()
}
fn default_external_url() -> String {
    "http://127.0.0.1:3080".to_string()
}
fn default_mcp_port() -> u16 {
    3091
}
fn default_stream_throttle_ms() -> u64 {
    600
}
fn default_merge_timeout_secs() -> f64 {
    2.5
}
fn default_approval_timeout_secs() -> u64 {
    120
}
fn default_question_timeout_secs() -> u64 {
    600
}
fn default_max_bot_hops() -> u32 {
    3
}
fn default_memory_index_max_chars() -> usize {
    4000
}
fn default_translator_timeout_ms() -> u64 {
    15_000
}
fn default_translator_min_confidence() -> f64 {
    0.72
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_secret_ids() {
        assert_eq!(mask_secret_id(""), "");
        assert_eq!(mask_secret_id("123456"), "***");
        assert_eq!(mask_secret_id("abcdef123456"), "abc***456");
    }

    #[test]
    fn old_app_config_without_translator_still_loads() {
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!cfg.translator.enabled);
        assert!(!cfg.translator.is_ready());
        assert!(cfg.translator.polish_output); // humanized forwarding by default
        assert_eq!(cfg.translator.timeout_ms, 15_000);
    }

    #[test]
    fn parses_launch_urls() {
        let (base, tok) = parse_dsh_launch_url("http://127.0.0.1:3080/?token=abc_123");
        assert_eq!(base, "http://127.0.0.1:3080");
        assert_eq!(tok.as_deref(), Some("abc_123"));

        let (base2, tok2) = parse_dsh_launch_url("http://localhost:4000/");
        assert_eq!(base2, "http://localhost:4000");
        assert!(tok2.is_none());
    }
}
