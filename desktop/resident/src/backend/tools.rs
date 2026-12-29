use crate::backend::dsh_bridge::DshDesktopBridge;
use crate::backend::models::{StoredConfig, ToolScanItem, WorkerKind};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[allow(unused_mut)]
fn silent_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Inspect live DSH Desktop Bridge connection state (Claude Code and Codex are currently disabled).
pub async fn scan_dsh_desktop_tool(
    bridge: &Arc<DshDesktopBridge>,
    cfg: &StoredConfig,
) -> Vec<ToolScanItem> {
    let status = bridge
        .status_snapshot(
            cfg.tools.dsh_bridge_port,
            !cfg.tools.dsh_bridge_token.trim().is_empty(),
        )
        .await;

    let item = if status.connected {
        let home_label = status
            .host_home
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "本机 DSH Desktop".to_string());
        ToolScanItem {
            worker: WorkerKind::Dsh,
            name: "DSH 桌面端 (DeepSeek Harness Desktop)".to_string(),
            bin_path: format!("{} · {}", status.bridge_url, home_label),
            installed: true,
            logged_in: true,
            version: Some(format!("已桥接 · {} 个工作区", status.workspace_count)),
            latency_ms: Some(1),
            hint: None,
        }
    } else {
        ToolScanItem {
            worker: WorkerKind::Dsh,
            name: "DSH 桌面端 (DeepSeek Harness Desktop)".to_string(),
            bin_path: status.bridge_url.clone(),
            installed: status.dsh_home_detected,
            logged_in: false,
            version: Some("等待桥接插件连入".to_string()),
            latency_ms: None,
            hint: Some(format!(
                "请在 DSH Desktop 左侧「插件 → 添加插件」安装并启用 `{}`，启用后会自动连入本机 {}",
                status.plugin_path_hint, status.bridge_url
            )),
        }
    };

    vec![item]
}

/// Prepare an isolated git worktree if enabled and `repo_root` is a valid Git repository.
pub async fn prepare_workspace(
    repo_root: &str,
    task_id: &str,
    isolate: bool,
) -> (String, Option<String>, Option<String>) {
    let repo_path = Path::new(repo_root);
    if !repo_path.is_dir() {
        return (repo_root.to_string(), None, None);
    }

    let is_git = silent_command("git")
        .args(["-C", repo_root, "rev-parse", "--is-inside-work-tree"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);

    if !is_git {
        return (repo_root.to_string(), None, None);
    }

    if !isolate {
        let branch = silent_command("git")
            .args(["-C", repo_root, "rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        return (repo_root.to_string(), None, branch);
    }

    let branch = format!("chaobot/{task_id}");
    let wt_dir = repo_path.join(".chaobot-worktrees").join(task_id);
    if let Some(parent) = wt_dir.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let wt_str = wt_dir.to_string_lossy().replace('\\', "/");

    let status = silent_command("git")
        .args(["-C", repo_root, "worktree", "add", "-b", &branch, &wt_str])
        .output()
        .await;

    match status {
        Ok(o) if o.status.success() => (wt_str.clone(), Some(wt_str), Some(branch)),
        _ => (repo_root.to_string(), None, None),
    }
}

pub async fn cleanup_worktree(repo_root: &str, worktree_path: &str) -> Result<(), String> {
    let out = silent_command("git")
        .args(["-C", repo_root, "worktree", "remove", "--force", worktree_path])
        .output()
        .await
        .map_err(|e| format!("清理 worktree 失败：{e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let _ = tokio::fs::remove_dir_all(worktree_path).await;
        Ok(())
    }
}

pub async fn collect_git_diff(working_dir: &str) -> (Option<String>, Option<String>) {
    if !Path::new(working_dir).is_dir() {
        return (None, None);
    }
    let stat = silent_command("git")
        .args(["-C", working_dir, "diff", "--stat"])
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let patch = silent_command("git")
        .args(["-C", working_dir, "diff"])
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let raw = String::from_utf8_lossy(&o.stdout);
            raw.chars().take(16000).collect::<String>()
        })
        .filter(|s| !s.trim().is_empty());

    let summary = stat.map(|s| s.lines().last().unwrap_or(&s).trim().to_string());
    (summary, patch)
}

pub enum CommandError {
    Failed(String),
    Unknown(String),
}

/// Execute only in the directory shown on the approved card.
pub async fn run_approved_shell_command(command: &str, working_dir: &str) -> Result<String, CommandError> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = silent_command("cmd.exe");
        c.args(["/D", "/C", command]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = silent_command("sh");
        c.args(["-c", command]);
        c
    };

    // Never silently execute in the process directory when the approved path disappeared.
    if !Path::new(working_dir).is_absolute() || !Path::new(working_dir).is_dir() {
        return Err(CommandError::Failed("审批目录无效，未执行命令。".into()));
    }
    cmd.current_dir(working_dir).kill_on_drop(true);

    let out = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| CommandError::Unknown("命令超时，子进程或外部变更可能仍存在。".into()))?
        .map_err(|e| CommandError::Unknown(format!("无法确认命令结果：{e}")))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        let combined = if !stdout.is_empty() {
            stdout
        } else if !stderr.is_empty() {
            stderr
        } else {
            "命令已成功执行。".to_string()
        };
        Ok(combined)
    } else {
        Err(CommandError::Failed(format!(
            "命令执行失败（退出码 {:?}）：{}",
            out.status.code(),
            if stderr.is_empty() { stdout } else { stderr }
        )))
    }
}
