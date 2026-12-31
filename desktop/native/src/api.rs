use crate::{Chat, MASTER_SESSION, Page, SendState, client, editor, feed::{Event, Task}};
use gpui::Context;
use reqwest::{Url, blocking::Client, redirect, retry};
use serde_json::{Value, json};
use std::{io::Read, thread, time::Duration};

pub fn path(prefix: &str, id: &str, action: &str) -> String {
    let mut url = Url::parse("http://127.0.0.1:8787/api").unwrap();
    url.path_segments_mut()
        .unwrap()
        .extend(prefix.split('/'))
        .push(id)
        .push(action);
    url.path().to_string()
}

fn run(method: &str, path: &str, body: Value) -> Result<Value, String> {
    if !path.starts_with("/api/") {
        return Err("无效的本机接口".into());
    }
    client::ensure_background()?;
    let http = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .timeout(Duration::from_secs(22))
        .build()
        .map_err(|_| "无法初始化本机连接")?;
    let mut request = http
        .request(
            method.parse().map_err(|_| "无效请求")?,
            format!("http://127.0.0.1:8787{path}"),
        )
        .header("X-ChaoBot-Client", env!("CARGO_PKG_NAME"));
    if !body.is_null() {
        request = request.json(&body);
    }
    let failed = if method == "GET" {
        "本机请求失败，请刷新"
    } else {
        "送达未知，请先刷新核对，避免重复操作"
    };
    let response = request.send().map_err(|error| {
        if method == "GET" {
            "本机请求失败，请刷新"
        } else if error.is_timeout() {
            "请求超时，消息可能已送达。请先核对状态，避免重复派单。"
        } else if error.is_connect() {
            "无法连接本机后台，未发送。请确认后台运行后重试。"
        } else {
            "与本机后端通信中断，无法确认是否送达。请先核对状态，避免重复操作。"
        }
    })?;
    let status = response.status();
    let data: Value = serde_json::from_reader(response.take(16 * 1024 * 1024)).map_err(|_| {
        if method == "GET" {
            failed
        } else {
            "后台回执无法解析，送达未知，请先核对状态，避免重复操作。"
        }
    })?;
    if !status.is_success() {
        let fallback = if method == "GET" {
            failed
        } else {
            "本机服务拒收该请求，草稿已保留"
        };
        return Err(data["message"]
            .as_str()
            .or_else(|| data["error"].as_str())
            .unwrap_or(fallback)
            .into());
    }
    Ok(data)
}

pub fn receipt_is_unknown(error: &str) -> bool {
    error.contains("送达未知")
        || error.contains("请求超时")
        || error.contains("通信中断")
        || error.contains("回执无法解析")
}

pub fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

impl Chat {
    pub fn dsh_archived(&self, task: &Task) -> bool {
        task.native_session_id.as_deref().is_some_and(|id| {
            self.bridge["archivedSessionIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|v| v == id))
        })
    }

    pub fn request(&mut self, tag: &str, method: &str, path: &str, body: Value) {
        let write = method != "GET";
        if write && self.busy {
            return;
        }
        if write {
            self.busy = true;
        }
        let (tag, method, path, tx) = (
            tag.to_string(),
            method.to_string(),
            path.to_string(),
            self.tx.clone(),
        );
        thread::spawn(move || {
            let result = run(&method, &path, body);
            let _ = tx.send_blocking(Event::Response(tag, write, result));
        });
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::Chat
            || self.overlay.is_some()
            || self.sending
            || !self.connected
            || self.gap
            || editor::composing(self.input.hwnd)
        {
            return;
        }
        let text = editor::text(self.input.hwnd);
        let text = text.trim();
        if text.is_empty() {
            self.input.focus();
            return;
        }
        let body = json!({"content": text, "stream": true});
        let route = path("sessions", MASTER_SESSION, "messages");
        self.input.read_only(true);
        self.sending = true;
        self.status.clear();
        self.send_state = SendState::Sending;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = run("POST", &route, body).and_then(|v| {
                if v["ok"] == true || v["id"].is_string() {
                    Ok(v)
                } else {
                    Err(v["message"]
                        .as_str()
                        .unwrap_or("后台未接收消息，已保留草稿")
                        .into())
                }
            });
            let _ = tx.send_blocking(Event::Receipt(MASTER_SESSION.into(), result));
        });
        cx.notify()
    }

    pub fn response(&mut self, tag: &str, result: Result<Value, String>, cx: &mut Context<Self>) {
        if tag.starts_with("settings") && self.page != Page::Settings {
            return;
        }
        let mut data = match result {
            Ok(v) => v,
            Err(e) => {
                self.status = e;
                cx.notify();
                return;
            }
        };
        match tag {
            "config" => {
                data["tools"]["dshBridgeToken"] = Value::Null;
                self.config = data;
            }
            "decision" if data["alreadyResolved"] == true => {
                self.status = "审批已由其他端处理".into();
            }
            s if s.starts_with("settings") => self.settings_response(s, data, cx),
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use crate::SendState;

    #[test]
    fn segment_escaping() {
        assert_eq!(
            super::path("tasks", "a/b?#", "control"),
            "/api/tasks/a%2Fb%3F%23/control"
        );
    }

    #[test]
    fn receipt_failures_keep_timeout_and_uncertain_delivery_separate_from_rejection() {
        assert!(super::receipt_is_unknown(
            "请求超时，消息可能已送达。请先核对状态，避免重复派单。"
        ));
        assert!(super::receipt_is_unknown(
            "与本机后端通信中断，无法确认是否送达。请先核对状态，避免重复操作。"
        ));
        assert!(super::receipt_is_unknown(
            "后台回执无法解析，送达未知，请先核对状态，避免重复操作。"
        ));
        assert!(!super::receipt_is_unknown(
            "无法连接本机后台，未发送。请确认后台运行后重试。"
        ));
        assert!(!super::receipt_is_unknown("消息内容不能为空"));
        assert_eq!(SendState::default(), SendState::Idle);
    }
}
