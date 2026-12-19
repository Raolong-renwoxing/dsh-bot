use anyhow::{bail, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::{Duration as ChronoDuration, Utc};
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

const WECOM_QR_GENERATE_URL: &str = "https://work.weixin.qq.com/ai/qc/generate?source=dsh-bot";
const WECOM_QR_QUERY_URL: &str = "https://work.weixin.qq.com/ai/qc/query_result";
const WECOM_QR_TTL_SECS: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QrSessionStatus {
    Pending,
    Scanned,
    Success,
    Expired,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeComQrState {
    pub login_id: String,
    pub status: QrSessionStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr_data_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    pub message: String,
    pub expires_at: String,
}

struct InternalQrSession {
    login_id: String,
    scode: String,
    qr_url: String,
    qr_data_url: String,
    status: QrSessionStatus,
    bot_id: Option<String>,
    secret: Option<String>,
    message: String,
    expires_at_ms: i64,
}

impl InternalQrSession {
    fn to_public(&self) -> WeComQrState {
        let expires_at = chrono::DateTime::from_timestamp_millis(self.expires_at_ms)
            .unwrap_or_else(Utc::now)
            .to_rfc3339();
        WeComQrState {
            login_id: self.login_id.clone(),
            status: self.status,
            qr_url: Some(self.qr_url.clone()),
            qr_data_url: Some(self.qr_data_url.clone()),
            bot_id: self.bot_id.clone(),
            secret: self.secret.clone(),
            message: self.message.clone(),
            expires_at,
        }
    }
}

pub struct WeComQrManager {
    http: reqwest::Client,
    sessions: Arc<Mutex<HashMap<String, InternalQrSession>>>,
}

impl Default for WeComQrManager {
    fn default() -> Self {
        Self::new()
    }
}

impl WeComQrManager {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub async fn start(&self) -> Result<WeComQrState> {
        self.prune_expired().await;
        let res = self
            .http
            .get(WECOM_QR_GENERATE_URL)
            .header("Accept", "application/json")
            .send()
            .await?;
        if !res.status().is_success() {
            bail!("WeCom QR generate failed: HTTP {}", res.status());
        }
        let payload: Value = res.json().await?;
        let scode = payload["data"]["scode"].as_str().unwrap_or("").to_string();
        let auth_url = payload["data"]["auth_url"].as_str().unwrap_or("").to_string();
        if scode.is_empty() || auth_url.is_empty() {
            bail!("WeCom QR response missing scode/auth_url: {payload}");
        }

        let code = QrCode::new(auth_url.as_bytes())?;
        let svg_xml = code
            .render::<svg::Color<'_>>()
            .min_dimensions(240, 240)
            .dark_color(svg::Color("#0f172a"))
            .light_color(svg::Color("#ffffff"))
            .build();
        let qr_data_url = format!("data:image/svg+xml;base64,{}", STANDARD.encode(svg_xml.as_bytes()));

        let login_id = format!("wecom-qr-{}", Uuid::new_v4().simple());
        let expires_at_ms = (Utc::now() + ChronoDuration::seconds(WECOM_QR_TTL_SECS)).timestamp_millis();

        let session = InternalQrSession {
            login_id: login_id.clone(),
            scode,
            qr_url: auth_url,
            qr_data_url,
            status: QrSessionStatus::Pending,
            bot_id: None,
            secret: None,
            message: "请使用企业微信扫码一键创建智能机器人".into(),
            expires_at_ms,
        };
        let pub_state = session.to_public();
        self.sessions.lock().await.insert(login_id, session);
        Ok(pub_state)
    }

    pub async fn poll(&self, login_id: &str) -> WeComQrState {
        let scode = {
            let mut map = self.sessions.lock().await;
            let Some(session) = map.get_mut(login_id) else {
                return WeComQrState {
                    login_id: login_id.to_string(),
                    status: QrSessionStatus::Expired,
                    qr_url: None,
                    qr_data_url: None,
                    bot_id: None,
                    secret: None,
                    message: "二维码会话已过期，请刷新二维码".into(),
                    expires_at: chrono::DateTime::from_timestamp(0, 0).unwrap().to_rfc3339(),
                };
            };
            if matches!(session.status, QrSessionStatus::Success | QrSessionStatus::Error) {
                return session.to_public();
            }
            if Utc::now().timestamp_millis() > session.expires_at_ms {
                session.status = QrSessionStatus::Expired;
                session.message = "二维码已过期，请点击刷新二维码".into();
                return session.to_public();
            }
            session.scode.clone()
        };

        let url = format!("{WECOM_QR_QUERY_URL}?scode={}", urlencoding_simple(&scode));
        let fetched = self
            .http
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await;

        let mut map = self.sessions.lock().await;
        let Some(session) = map.get_mut(login_id) else {
            return WeComQrState {
                login_id: login_id.to_string(),
                status: QrSessionStatus::Expired,
                qr_url: None,
                qr_data_url: None,
                bot_id: None,
                secret: None,
                message: "二维码会话已过期".into(),
                expires_at: Utc::now().to_rfc3339(),
            };
        };

        match fetched {
            Ok(res) if res.status().is_success() => {
                if let Ok(payload) = res.json::<Value>().await {
                    let status = payload["data"]["status"].as_str().unwrap_or("");
                    let bot_id = payload["data"]["bot_info"]["botid"]
                        .as_str()
                        .or_else(|| payload["data"]["bot_info"]["bot_id"].as_str())
                        .map(str::to_string);
                    let secret = payload["data"]["bot_info"]["secret"]
                        .as_str()
                        .map(str::to_string);
                    match status {
                        "success" if bot_id.is_some() && secret.is_some() => {
                            session.status = QrSessionStatus::Success;
                            session.bot_id = bot_id;
                            session.secret = secret;
                            session.message = "创建成功，已获取机器人凭据".into();
                        }
                        "scanned" | "confirming" => {
                            session.status = QrSessionStatus::Scanned;
                            session.message = "已扫码，请在手机企业微信上确认创建".into();
                        }
                        "expired" | "cancelled" => {
                            session.status = QrSessionStatus::Expired;
                            session.message = "二维码已失效，请点击刷新二维码".into();
                        }
                        _ => {}
                    }
                }
            }
            Err(err) => {
                session.message = format!("轮询异常：{err}");
            }
            _ => {}
        }

        session.to_public()
    }

    async fn prune_expired(&self) {
        let now = Utc::now().timestamp_millis();
        self.sessions
            .lock()
            .await
            .retain(|_, s| now <= s.expires_at_ms + 60_000);
    }
}

fn urlencoding_simple(input: &str) -> String {
    url::form_urlencoded::byte_serialize(input.as_bytes()).collect()
}
