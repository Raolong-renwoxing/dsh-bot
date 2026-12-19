use anyhow::{Context, Result};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

/// Resolve `$DSH_HOME` (falling back to `~/.dsh` or `%USERPROFILE%\.dsh`).
pub fn resolve_dsh_home() -> PathBuf {
    if let Ok(env) = std::env::var("DSH_HOME") {
        let trimmed = env.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".dsh")
}

/// Resolve the shared `dsh-bot` data directory (`$DSH_HOME/dsh-bot`).
pub fn resolve_data_dir() -> PathBuf {
    resolve_dsh_home().join("dsh-bot")
}

/// Atomically write UTF-8 text via temp file + rename.
pub fn atomic_write_text(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4().simple()));
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .with_context(|| format!("failed to open temp file {}", tmp.display()))?;
        file.write_all(content.as_bytes())?;
        file.sync_all().ok();
    }
    // On Windows rename fails if destination exists; remove destination first safely.
    #[cfg(windows)]
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("failed to rename {} -> {}", tmp.display(), path.display())
    })?;
    Ok(())
}

/// Atomically write pretty JSON.
pub fn atomic_write_json<T: serde::Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    atomic_write_text(path, &format!("{text}\n"))
}

/// Normalize a user-provided identifier into a safe filesystem slug.
pub fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
            last_dash = false;
        } else if ch == '-' || ch.is_whitespace() || ch == '/' || ch == '\\' || ch == ':' {
            if !out.is_empty() && !last_dash {
                out.push('-');
                last_dash = true;
            }
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// Convert a WeCom chatKey (`channel:type:chatId`) into a deterministic safe folder name.
pub fn safe_chat_dir_key(chat_key: &str) -> String {
    use sha2::{Digest, Sha256};
    let slug = sanitize_slug(chat_key, "chat");
    let mut hasher = Sha256::new();
    hasher.update(chat_key.as_bytes());
    let digest = hex::encode(hasher.finalize());
    let short_slug: String = slug.chars().take(40).collect();
    format!("{short_slug}-{}", &digest[..8])
}

/// Normalize path lexically without requiring the target to exist.
pub fn normalize_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Compare two paths accounting for Windows case-insensitivity and separator style.
pub fn canonical_compare_string(path: &Path) -> String {
    let norm = normalize_path(path);
    let mut s = norm.to_string_lossy().replace('\\', "/");
    while s.len() > 1 && s.ends_with('/') {
        s.pop();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// Check whether `candidate` is equal to or nested inside `root` (path-traversal guard).
pub fn is_path_inside_root(candidate: &Path, root: &Path) -> bool {
    let c = canonical_compare_string(candidate);
    let r = canonical_compare_string(root);
    if c == r {
        return true;
    }
    let prefix = if r.ends_with('/') { r } else { format!("{r}/") };
    c.starts_with(&prefix)
}

/// Exclusive PID-aware lock file preventing two Bot App instances from kicking the same WeCom botId.
pub struct InstanceLock {
    path: PathBuf,
}

impl InstanceLock {
    pub fn acquire(path: PathBuf) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(pid) = content.trim().parse::<u32>() {
                    if pid != std::process::id() && is_pid_alive(pid) {
                        tracing::warn!(
                            "Lock file {} references running PID {}, replacing only if stale",
                            path.display(),
                            pid
                        );
                        anyhow::bail!(
                            "另一个 DSH Bot 实例正在运行（PID: {pid}），为避免企业微信互踢已阻止重复启动"
                        );
                    }
                }
            }
        }
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)?;
        write!(f, "{}", std::process::id())?;
        Ok(Self { path })
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if let Ok(content) = fs::read_to_string(&self.path) {
            if content.trim() == std::process::id().to_string() {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

#[cfg(windows)]
fn is_pid_alive(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    match output {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            text.contains(&pid.to_string()) && !text.contains("No tasks") && !text.contains("没有运行")
        }
        Err(_) => false,
    }
}

#[cfg(not(windows))]
fn is_pid_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}
