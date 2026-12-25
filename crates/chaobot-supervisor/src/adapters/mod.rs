pub mod claude;
pub mod codex;
pub mod dsh;

use anyhow::Result;
use async_trait::async_trait;
use std::path::PathBuf;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::types::WorkerEvent;

/// Request passed to any worker adapter to start a new session or resume an existing one.
#[derive(Debug, Clone)]
pub struct WorkerRunRequest {
    pub task_id: String,
    pub prompt: String,
    pub working_dir: PathBuf,
    pub native_session_id: Option<String>,
}

/// Handle to a running background worker turn allowing graceful or forced cancellation.
pub struct WorkerHandle {
    cancel_tx: Option<oneshot::Sender<()>>,
}

impl WorkerHandle {
    pub fn new(cancel_tx: oneshot::Sender<()>) -> Self {
        Self {
            cancel_tx: Some(cancel_tx),
        }
    }

    pub fn cancel(&mut self) {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Common interface implemented by Claude Code, Codex, and DSH adapters.
#[async_trait]
pub trait WorkerAdapter: Send + Sync {
    async fn start_or_resume(
        &self,
        req: WorkerRunRequest,
        events: mpsc::UnboundedSender<WorkerEvent>,
    ) -> Result<WorkerHandle>;
}

/// Build a Windows-friendly CLI command that handles npm `.cmd` shims cleanly
/// and avoids flashing console windows on Windows.
pub fn build_cli_command(binary: &str, args: &[String], cwd: &PathBuf) -> Command {
    #[cfg(windows)]
    let mut cmd = {
        let lower = binary.trim().to_ascii_lowercase();
        if lower.ends_with(".exe") {
            let mut c = Command::new(binary);
            c.args(args);
            c
        } else {
            // On Windows, `claude`, `codex`, and `dsh` are frequently installed as `.cmd` shims
            // via npm/pnpm; invoking through `cmd /C` resolves PATHEXT cleanly.
            let mut c = Command::new("cmd");
            c.arg("/C").arg(binary).args(args);
            c
        }
    };

    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new(binary);
        c.args(args);
        c
    };

    cmd.current_dir(cwd);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Kill a child process (and its process tree on Windows via `taskkill /F /T`).
pub async fn kill_process_tree(child: &mut tokio::process::Child) {
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut tk = Command::new("taskkill");
        tk.args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let _ = tk.status().await;
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}
