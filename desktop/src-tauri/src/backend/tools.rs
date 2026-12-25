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

/// On Windows, verify that a `.exe` file is actually a valid 32/64-bit Windows PE binary
/// before calling CreateProcess. This prevents Windows from popping up the blocking
/// "不支持的 16 位应用程序" modal when npm/node packages leave behind broken or stub `.exe` files.
#[cfg(windows)]
fn is_valid_windows_pe(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; 4096];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    if n < 64 || &buf[0..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes([buf[0x3c], buf[0x3d], buf[0x3e], buf[0x3f]]) as usize;
    if pe_offset + 6 > n {
        return false;
    }
    if &buf[pe_offset..pe_offset + 4] != b"PE\0\0" {
        return false;
    }
    let machine = u16::from_le_bytes([buf[pe_offset + 4], buf[pe_offset + 5]]);
    matches!(machine, 0x8664 | 0x014c | 0xaa64)
}

fn is_safe_executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "exe" {
            return is_valid_windows_pe(path);
        }
        return matches!(ext.as_str(), "cmd" | "bat" | "com");
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Resolve an executable safely across PATH and common Windows npm/local shim directories,
/// skipping any corrupted/non-PE `.exe` stubs (like broken npm `claude.exe` placeholders)
/// and falling through to valid `.cmd` wrappers.
pub fn resolve_executable(configured_bin: &str) -> Option<PathBuf> {
    let bin = configured_bin.trim();
    if bin.is_empty() {
        return None;
    }

    let explicit = Path::new(bin);
    if explicit.is_file() && is_safe_executable(explicit) {
        return Some(explicit.to_path_buf());
    }

    let mut fallback_cmd: Option<PathBuf> = None;
    if let Ok(iter) = which::which_all(bin) {
        for cand in iter {
            if !is_safe_executable(&cand) {
                continue;
            }
            let is_cmd = cand
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
                .unwrap_or(false);
            if !is_cmd {
                return Some(cand);
            }
            if fallback_cmd.is_none() {
                fallback_cmd = Some(cand);
            }
        }
    }

    if let Some(cmd_path) = fallback_cmd {
        return Some(cmd_path);
    }

    // Windows extra fallbacks: `%APPDATA%\npm\<bin>.cmd`, `%USERPROFILE%\.local\bin\<bin>.exe`
    #[cfg(windows)]
    {
        let stem = Path::new(bin)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(bin);

        let mut extra_candidates = Vec::new();
        if let Ok(appdata) = std::env::var("APPDATA") {
            extra_candidates.push(PathBuf::from(&appdata).join("npm").join(format!("{stem}.cmd")));
            extra_candidates.push(PathBuf::from(&appdata).join("npm").join(format!("{stem}.exe")));
        }
        if let Some(h) = home_dir() {
            extra_candidates.push(h.join(".local").join("bin").join(format!("{stem}.exe")));
            extra_candidates.push(h.join(".cargo").join("bin").join(format!("{stem}.exe")));
        }
        // Also check sibling `.cmd` if explicit path pointed at a broken `.exe`
        if let Some(parent) = explicit.parent() {
            extra_candidates.push(parent.join(format!("{stem}.cmd")));
        }
        for cand in extra_candidates {
            if is_safe_executable(&cand) {
                return Some(cand);
            }
        }
    }

    None
}

/// Build a silent Tokio command for a resolved executable.
/// On Windows, `.cmd`/`.bat` scripts are launched via `cmd.exe /C` with `CREATE_NO_WINDOW`.
fn build_exec_command(resolved: &Path) -> Command {
    #[cfg(windows)]
    {
        let is_batch = resolved
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
            .unwrap_or(false);
        if is_batch {
            let mut cmd = silent_command("cmd.exe");
            cmd.arg("/C").arg(resolved);
            return cmd;
        }
    }
    silent_command(&resolved.to_string_lossy())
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
    let Some(path) = resolve_executable(bin) else {
        return ToolScanItem {
            worker,
            name,
            bin_path: format!("未找到有效的 `{bin}` 可执行入口"),
            installed: false,
            logged_in: false,
            version: None,
            latency_ms: None,
            hint: Some(format!(
                "未检测到可用的 {bin}（已自动忽略无效或损坏的 .exe 占位文件），请确认安装路径后点击重检"
            )),
        };
    };

    let path_str = path.to_string_lossy().to_string();
    let started = Instant::now();
    let mut cmd = build_exec_command(&path);
    cmd.arg("--version");
    let version_out = tokio::time::timeout(Duration::from_secs(4), cmd.output()).await;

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
    let resolved = resolve_executable(bin_name).ok_or_else(|| {
        format!(
            "未在本机找到可用的 {} 可执行文件（`{}`），请在「设置 → 本机工具」中配置正确路径或安装后重检。",
            worker.display_name(),
            bin_name
        )
    })?;

    let mut cmd = build_exec_command(&resolved);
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
        .map_err(|_| {
            format!(
                "{} 执行超时（已超过 {} 秒），请检查任务是否卡住。",
                worker.display_name(),
                dur.as_secs()
            )
        })?
        .map_err(|e| format!("启动 {} 进程失败：{e}", worker.display_name()))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    let mut tail = Vec::new();
    let ts = chrono::Local::now().format("%H:%M:%S");
    tail.push(format!("[{ts}] $ {} ({working_dir})", resolved.display()));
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
        let mut c = silent_command("cmd.exe");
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
