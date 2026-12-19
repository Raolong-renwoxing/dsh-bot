use anyhow::{bail, Result};
use regex::Regex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;

use crate::config::parse_dsh_launch_url;
use crate::fs_util::atomic_write_text;

const MAX_LOG_LINES: usize = 250;
static RE_DSH_WEB_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"dsh web:\s+(https?://\S+)").unwrap());

#[derive(Clone)]
pub struct DshProcessManager {
    data_dir: PathBuf,
    child: Arc<tokio::sync::Mutex<Option<Child>>>,
    pid: Arc<Mutex<Option<u32>>>,
    logs: Arc<Mutex<VecDeque<String>>>,
    on_log: Arc<Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>>,
}

impl DshProcessManager {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            child: Arc::new(tokio::sync::Mutex::new(None)),
            pid: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(VecDeque::new())),
            on_log: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_log_callback(&self, cb: Arc<dyn Fn(String) + Send + Sync>) {
        *self.on_log.lock().unwrap() = Some(cb);
    }

    pub fn is_running(&self) -> bool {
        self.pid.lock().unwrap().is_some()
    }

    pub fn pid(&self) -> Option<u32> {
        *self.pid.lock().unwrap()
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }

    /// Generate `<data_dir>/runtime/mcp-overlay.yml` mounting our built-in Streamable-HTTP MCP server.
    pub fn write_mcp_overlay(&self, mcp_url: &str, mcp_token: &str) -> Result<PathBuf> {
        let overlay_path = self.data_dir.join("runtime").join("mcp-overlay.yml");
        let yaml = format!(
            "- insert:\n    - id: mcp-server-dsh-bot\n      name: '@deepseek-ai/dsh-mcp-manager/server'\n      config:\n        serverName: dsh-bot\n        transport: streamable-http\n        url: {mcp_url}\n        headers:\n          Authorization: 'Bearer {mcp_token}'\n"
        );
        atomic_write_text(&overlay_path, &yaml)?;
        Ok(overlay_path)
    }

    /// Spawn `dsh web --no-open --port <port> [--patch <overlay.yml>]` and wait for its launch URL + token.
    pub async fn start_managed(
        &self,
        dsh_command: &str,
        port: u16,
        mcp_overlay: Option<&Path>,
    ) -> Result<(String, String)> {
        self.stop().await;

        let mut args = vec!["web".to_string()];
        // Launcher flags (`--patch`) must precede web app flags (`--no-open`, `--port`).
        if let Some(overlay) = mcp_overlay {
            args.push("--patch".to_string());
            args.push(overlay.to_string_lossy().to_string());
        }
        args.push("--no-open".to_string());
        args.push("--port".to_string());
        args.push(port.to_string());

        let mut cmd = build_dsh_command(dsh_command, &args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            anyhow::anyhow!("无法启动 dsh web ({dsh_command}): {e}")
        })?;
        let pid = child.id();
        *self.pid.lock().unwrap() = pid;
        self.push_log(format!("[dsh-bot] 已启动托管 dsh web (PID: {:?}, port: {port})", pid));

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        *self.child.lock().await = Some(child);

        let (found_tx, found_rx) = oneshot::channel::<Result<(String, String)>>();
        let found_tx = Arc::new(Mutex::new(Some(found_tx)));

        if let Some(out) = stdout {
            let me = self.clone();
            let tx = found_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    me.push_log(line.clone());
                    if let Some(caps) = RE_DSH_WEB_URL.captures(&line) {
                        let (base, tok) = parse_dsh_launch_url(&caps[1]);
                        if let Some(token) = tok {
                            if let Some(sender) = tx.lock().unwrap().take() {
                                let _ = sender.send(Ok((base, token)));
                            }
                        }
                    }
                }
            });
        }

        if let Some(err) = stderr {
            let me = self.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    me.push_log(format!("[stderr] {line}"));
                }
            });
        }

        // Wait for child exit monitor
        let child_arc = self.child.clone();
        let pid_arc = self.pid.clone();
        let me_exit = self.clone();
        let tx_exit = found_tx.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let mut guard = child_arc.lock().await;
                let Some(c) = guard.as_mut() else {
                    break;
                };
                match c.try_wait() {
                    Ok(Some(status)) => {
                        *pid_arc.lock().unwrap() = None;
                        *guard = None;
                        let msg = format!("[dsh-bot] 托管 dsh web 已退出: {status}");
                        me_exit.push_log(msg.clone());
                        if let Some(sender) = tx_exit.lock().unwrap().take() {
                            let _ = sender.send(Err(anyhow::anyhow!(
                                "dsh web 在打印启动链接前已退出 ({status})，请查看实时日志"
                            )));
                        }
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });

        match tokio::time::timeout(std::time::Duration::from_secs(45), found_rx).await {
            Ok(Ok(Ok(pair))) => Ok(pair),
            Ok(Ok(Err(err))) => Err(err),
            _ => bail!("等待 dsh web 打印启动链接超时，请查看 DSH 连接页实时日志"),
        }
    }

    pub async fn stop(&self) {
        let mut guard = self.child.lock().await;
        if let Some(mut child) = guard.take() {
            #[cfg(windows)]
            if let Some(pid) = child.id() {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut tk = Command::new("taskkill");
                tk.args(["/F", "/T", "/PID", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW);
                let _ = tk.status().await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            self.push_log("[dsh-bot] 已停止托管 dsh web".into());
        }
        *self.pid.lock().unwrap() = None;
    }

    fn push_log(&self, line: String) {
        {
            let mut logs = self.logs.lock().unwrap();
            logs.push_back(line.clone());
            while logs.len() > MAX_LOG_LINES {
                logs.pop_front();
            }
        }
        if let Some(cb) = self.on_log.lock().unwrap().as_ref() {
            cb(line);
        }
    }
}

#[cfg(windows)]
fn build_dsh_command(command: &str, args: &[String]) -> Command {
    let lower = command.trim().to_lowercase();
    if lower.ends_with(".exe") || lower.ends_with(".cmd") || lower.ends_with(".bat") {
        let mut c = Command::new(command);
        c.args(args);
        c
    } else {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command).args(args);
        c
    }
}

#[cfg(not(windows))]
fn build_dsh_command(command: &str, args: &[String]) -> Command {
    let mut c = Command::new(command);
    c.args(args);
    c
}
