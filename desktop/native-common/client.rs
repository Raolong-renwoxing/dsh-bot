use reqwest::{blocking::Client, redirect, retry};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    time::Duration,
};

pub fn desktop() -> Result<Command, String> {
    let exe = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("ChaoBot.exe");
    let mut cmd = Command::new(exe);
    cmd.creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next() {
        if arg != "--data-dir" {
            return Err("无法识别启动参数。".into());
        }
        cmd.arg(arg).arg(args.next().ok_or("缺少数据目录")?);
    }
    Ok(cmd)
}

// The resident launcher checks the pipe peer and the profile. Never accept an
// HTTP health response as proof that the service belongs to this distribution.
pub fn ensure_background() -> Result<(), String> {
    let status = desktop()?
        .arg("--ensure-background")
        .status()
        .map_err(|_| "请将原生窗口与新版 ChaoBot.exe 放在同一目录。")?;
    if !status.success() {
        return Err("无法确认同目录后台，请检查旧版本和 8787 端口。".into());
    }
    Ok(())
}

#[derive(Serialize)]
struct Draft<'a> {
    content: &'a str,
}

#[derive(Deserialize)]
struct Receipt {
    ok: bool,
    message: Option<String>,
}

const UNKNOWN: &str = "未能确认是否送达。请先到主窗口核对，避免重复发送。";
const MAX_RECEIPT: u64 = 16 * 1024;

pub fn submit(port: u16, session: &str, content: &str) -> Result<(), String> {
    if port == 8787 {
        ensure_background()?;
    }
    let client = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|_| "无法初始化本机连接。")?;
    let mut url = reqwest::Url::parse(&format!("http://127.0.0.1:{port}/api/sessions")).unwrap();
    url.path_segments_mut()
        .unwrap()
        .extend([session, "messages"]);
    let response = client
        .post(url)
        .header("X-ChaoBot-Client", env!("CARGO_PKG_NAME"))
        .json(&Draft { content })
        .send()
        .map_err(|err| {
            if err.is_connect() {
                "无法连接 ChaoBot。请先启动本机后台。"
            } else {
                UNKNOWN
            }
        })?;
    if !response.status().is_success() {
        return Err(UNKNOWN.into());
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_RECEIPT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNKNOWN)?;
    if bytes.len() as u64 > MAX_RECEIPT {
        return Err(UNKNOWN.into());
    }
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|_| UNKNOWN)?;
    if receipt.ok {
        Ok(())
    } else {
        Err(receipt
            .message
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| "后台未接收消息。".into()))
    }
}
