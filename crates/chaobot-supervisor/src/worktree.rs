use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use tokio::process::Command;

/// Result of preparing an isolated git worktree for a worker task.
#[derive(Debug, Clone)]
pub struct PreparedWorktree {
    pub repo_root: PathBuf,
    pub worktree_path: PathBuf,
    pub branch_name: String,
}

/// Manages per-task git worktrees so concurrent workers never overwrite each other's changes.
pub struct WorktreeManager;

impl WorktreeManager {
    /// Detect the top-level git repository root containing `dir`, if any.
    pub async fn detect_git_root(dir: &Path) -> Option<PathBuf> {
        let output = git_cmd(dir)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if raw.is_empty() {
            None
        } else {
            Some(PathBuf::from(raw))
        }
    }

    /// Create an isolated worktree + branch (`chaobot/<task_id>`) for concurrent task execution.
    pub async fn create_worktree(
        repo_root: &Path,
        task_id: &str,
        custom_worktree_root: Option<&Path>,
    ) -> Result<PreparedWorktree> {
        let base_dir = custom_worktree_root
            .map(PathBuf::from)
            .unwrap_or_else(|| repo_root.join(".chaobot-worktrees"));
        std::fs::create_dir_all(&base_dir).with_context(|| {
            format!("failed to create worktree container {}", base_dir.display())
        })?;

        let safe_id = sanitize_branch_suffix(task_id);
        let worktree_path = base_dir.join(&safe_id);
        let branch_name = format!("chaobot/{safe_id}");

        if worktree_path.exists() {
            return Ok(PreparedWorktree {
                repo_root: repo_root.to_path_buf(),
                worktree_path,
                branch_name,
            });
        }

        // Check if branch already exists; if so, attach to it rather than failing with `-b`.
        let branch_exists = git_cmd(repo_root)
            .args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch_name}")])
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);

        let mut cmd = git_cmd(repo_root);
        if branch_exists {
            cmd.args(["worktree", "add"])
                .arg(&worktree_path)
                .arg(&branch_name);
        } else {
            cmd.args(["worktree", "add", "-b", &branch_name])
                .arg(&worktree_path)
                .arg("HEAD");
        }

        let out = cmd
            .output()
            .await
            .with_context(|| format!("failed to spawn git worktree add for {task_id}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!("git worktree add failed for {task_id}: {}", stderr.trim());
        }

        Ok(PreparedWorktree {
            repo_root: repo_root.to_path_buf(),
            worktree_path,
            branch_name,
        })
    }

    /// Summarize uncommitted + branch diff inside a task's working directory for WeCom reporting.
    pub async fn summarize_diff(working_dir: &Path) -> Option<String> {
        let status_out = git_cmd(working_dir)
            .args(["status", "--short"])
            .output()
            .await
            .ok()?;
        if !status_out.status.success() {
            return None;
        }
        let status_text = String::from_utf8_lossy(&status_out.stdout).trim().to_string();

        let stat_out = git_cmd(working_dir)
            .args(["diff", "--stat"])
            .output()
            .await
            .ok()?;
        let stat_text = String::from_utf8_lossy(&stat_out.stdout).trim().to_string();

        let staged_out = git_cmd(working_dir)
            .args(["diff", "--cached", "--stat"])
            .output()
            .await
            .ok()?;
        let staged_text = String::from_utf8_lossy(&staged_out.stdout).trim().to_string();

        if status_text.is_empty() && stat_text.is_empty() && staged_text.is_empty() {
            return Some("工作区无未提交代码改动".to_string());
        }

        let mut parts = Vec::new();
        if !status_text.is_empty() {
            let lines: Vec<&str> = status_text.lines().take(20).collect();
            parts.push(format!("变更文件:\n{}", lines.join("\n")));
        }
        if !stat_text.is_empty() {
            parts.push(format!("Diff 统计:\n{stat_text}"));
        }
        if !staged_text.is_empty() {
            parts.push(format!("已暂存统计:\n{staged_text}"));
        }
        Some(parts.join("\n"))
    }

    /// Safely remove a worktree directory (caller must gate via RiskGate if force/branch delete).
    pub async fn remove_worktree(repo_root: &Path, worktree_path: &Path, force: bool) -> Result<()> {
        let mut cmd = git_cmd(repo_root);
        cmd.args(["worktree", "remove"]);
        if force {
            cmd.arg("--force");
        }
        cmd.arg(worktree_path);
        let out = cmd.output().await?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            bail!("git worktree remove failed: {}", stderr.trim());
        }
        Ok(())
    }
}

fn git_cmd(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn sanitize_branch_suffix(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "task".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn creates_isolated_worktrees_and_summarizes_diff() {
        let dir = TempDir::new().unwrap();
        let repo = dir.path();

        let init = Command::new("git").arg("init").current_dir(repo).output().await.unwrap();
        assert!(init.status.success());
        Command::new("git").args(["config", "user.email", "test@chaobot.local"]).current_dir(repo).output().await.unwrap();
        Command::new("git").args(["config", "user.name", "ChaoBot Test"]).current_dir(repo).output().await.unwrap();
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        Command::new("git").args(["add", "."]).current_dir(repo).output().await.unwrap();
        let commit = Command::new("git").args(["commit", "-m", "init"]).current_dir(repo).output().await.unwrap();
        assert!(commit.status.success());

        let wt1 = WorktreeManager::create_worktree(repo, "t-001", None).await.unwrap();
        let wt2 = WorktreeManager::create_worktree(repo, "t-002", None).await.unwrap();
        assert_ne!(wt1.worktree_path, wt2.worktree_path);
        assert_eq!(wt1.branch_name, "chaobot/t-001");
        assert_eq!(wt2.branch_name, "chaobot/t-002");

        // Concurrent edits in two worktrees do not collide
        std::fs::write(wt1.worktree_path.join("README.md"), "edit from claude\n").unwrap();
        std::fs::write(wt2.worktree_path.join("README.md"), "edit from codex\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(wt1.worktree_path.join("README.md")).unwrap(),
            "edit from claude\n"
        );
        assert_eq!(
            std::fs::read_to_string(wt2.worktree_path.join("README.md")).unwrap(),
            "edit from codex\n"
        );

        let diff = WorktreeManager::summarize_diff(&wt1.worktree_path).await.unwrap();
        assert!(diff.contains("README.md"));
    }
}
