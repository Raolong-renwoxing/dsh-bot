use crate::backend::models::{StoredConfig, ToolScanItem, WorkerKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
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

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

fn check_tool_logged_in(worker: WorkerKind) -> bool {
    let home = home_dir();
    match worker {
        WorkerKind::Claude => {
            if std::env::var("ANTHROPIC_API_KEY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
            {
                return true;
            }
            if let Some(h) = &home {
                if h.join(".claude").exists() || h.join(".claude.json").exists() {
                    return true;
                }
            }
            false
        }
        WorkerKind::Codex => {
            if std::env::var("OPENAI_API_KEY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
            {
                return true;
            }
            if let Some(h) = &home {
                if h.join(".codex").join("auth.json").exists() || h.join(".codex").exists() {
                    return true;
                }
            }
            false
        }
        WorkerKind::Dsh => {
            if std::env::var("DEEPSEEK_API_KEY")
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false)
            {
                return true;
            }
            if let Some(h) = &home {
                if h.join(".dsh").exists() || h.join(".config").join("dsh").exists() {
                    return true;
                }
            }
            true
        }
    }
}

pub async fn scan_single_tool(worker: WorkerKind, configured_bin: &str) -> ToolScanItem {
    let name = match worker {
        WorkerKind::Claude => "Claude Code".to_string(),
        WorkerKind::Codex => "Codex".to_string(),
        WorkerKind::Dsh => "DSH (DeepSeek Harness)".to_string(),
    };
    let bin = configured_bin.trim();
    let resolved = if Path::new(bin).is_file() {
        Some(PathBuf::from(bin))
    } else {
        which::which(bin).ok()
    };

    let Some(path) = resolved else {
        return ToolScanItem {
            worker,
            name,
            bin_path: format!("未在 PATH 中找到 `{bin}`"),
            installed: false,
            logged_in: false,
            version: None,
            latency_ms: None,
            hint: Some(format!("尚未检测到 {bin}，安装并加入 PATH 后点击重检")),
        };
    };

    let path_str = path.to_string_lossy().to_string();
    let started = Instant::now();
    let version_out = tokio::time::timeout(
        Duration::from_secs(4),
        silent_command(&path_str).arg("--version").output(),
    )
    .await;

    let latency_ms = started.elapsed().as_millis() as u64;
    let version = match version_out {
        Ok(Ok(out)) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = stdout
                .lines()
                .chain(stderr.lines())
                .find(|l| !l.trim().is_empty())
                .unwrap_or("installed")
                .trim()
                .chars()
                .take(42)
                .collect::<String>();
            Some(line)
        }
        _ => Some("已安装".to_string()),
    };

    let logged_in = check_tool_logged_in(worker);
    let hint = if logged_in {
        None
    } else {
        Some(format!(
            "检测到 {} 已安装但未登录，完成授权后点重检",
            worker.display_name()
        ))
    };

    ToolScanItem {
        worker,
        name,
        bin_path: path_str,
        installed: true,
        logged_in,
        version,
        latency_ms: Some(latency_ms),
        hint,
    }
}

pub async fn scan_all_tools(cfg: &StoredConfig) -> Vec<ToolScanItem> {
    let (c, x, d) = tokio::join!(
        scan_single_tool(WorkerKind::Claude, &cfg.tools.claude_bin),
        scan_single_tool(WorkerKind::Codex, &cfg.tools.codex_bin),
        scan_single_tool(WorkerKind::Dsh, &cfg.tools.dsh_bin),
    );
    vec![c, x, d]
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

pub struct WorkerRunOutput {
    pub reply: String,
    pub terminal_tail: Vec<String>,
    pub diff_summary: Option<String>,
    pub diff_patch: Option<String>,
}

pub async fn execute_worker_turn(
    worker: WorkerKind,
    bin_name: &str,
    prompt: &str,
    working_dir: &str,
    timeout_secs: u64,
) -> Result<WorkerRunOutput, String> {
    let resolved = if Path::new(bin_name).is_file() {
        PathBuf::from(bin_name)
    } else {
        which::which(bin_name).map_err(|_| {
            format!(
                "未在本机找到 {} 可执行文件（`{}`），请先安装并在「设置 → 本机工具」中重检。",
                worker.display_name(),
                bin_name
            )
        })?
    };

    let bin_str = resolved.to_string_lossy().to_string();
    let mut cmd = silent_command(&bin_str);
    if Path::new(working_dir).is_dir() {
        cmd.current_dir(working_dir);
    }

    match worker {
        WorkerKind::Claude => {
            cmd.args(["-p", prompt, "--output-format", "text"]);
        }
        WorkerKind::Codex => {
            cmd.args(["exec", prompt]);
        }
        WorkerKind::Dsh => {
            cmd.args(["run", prompt]);
        }
    }

    let dur = if timeout_secs == 0 {
        Duration::from_secs(1800)
    } else {
        Duration::from_secs(timeout_secs)
    };

    let output = tokio::time::timeout(dur, cmd.output())
        .await
        .map_err(|_| format!("{} 执行超时（已超过 {} 秒），请检查任务是否卡住。", worker.display_name(), dur.as_secs()))?
        .map_err(|e| format!("启动 {} 进程失败：{e}", worker.display_name()))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    let mut tail = Vec::new();
    let ts = chrono::Local::now().format("%H:%M:%S");
    tail.push(format!("[{ts}] $ {bin_name} ({working_dir})"));
    for line in stdout.lines().chain(stderr.lines()).take(60) {
        tail.push(line.to_string());
    }

    if !output.status.success() && stdout.is_empty() {
        let hint = if stderr.is_empty() {
            format!("{} 异常退出（退出码 {:?}）", worker.display_name(), output.status.code())
        } else {
            stderr.lines().take(3).collect::<Vec<_>>().join(" ")
        };
        return Err(format!("{} 执行未通过：{hint}", worker.display_name()));
    }

    let reply = if !stdout.is_empty() {
        stdout
    } else if !stderr.is_empty() {
        stderr
    } else {
        format!("{} 已完成本次执行。", worker.display_name())
    };

    let (diff_summary, diff_patch) = collect_git_diff(working_dir).await;

    Ok(WorkerRunOutput {
        reply,
        terminal_tail: tail,
        diff_summary,
        diff_patch,
    })
}

async fn collect_git_diff(working_dir: &str) -> (Option<String>, Option<String>) {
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

/// Execute an explicitly user-approved high-risk shell command in `working_dir`.
pub async fn run_approved_shell_command(command: &str, working_dir: &str) -> Result<String, String> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = silent_command("cmd");
        c.args(["/C", command]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = silent_command("sh");
        c.args(["-c", command]);
        c
    };

    if Path::new(working_dir).is_dir() {
        cmd.current_dir(working_dir);
    }

    let out = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| "高风险命令执行超时（120秒）".to_string())?
        .map_err(|e| format!("无法执行命令：{e}"))?;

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
        Err(format!(
            "命令执行失败（退出码 {:?}）：{}",
            out.status.code(),
            if stderr.is_empty() { stdout } else { stderr }
        ))
    }
}
