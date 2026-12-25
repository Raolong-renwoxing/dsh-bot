use anyhow::{Context, Result, bail};
use chrono::Utc;
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroclaw_api::channel::{
    Channel, ChannelApprovalRequest, ChannelApprovalResponse, SendMessage,
};
use zeroclaw_api::memory_traits::{Memory, MemoryCategory};

use crate::adapters::claude::ClaudeAdapter;
use crate::adapters::codex::CodexAdapter;
use crate::adapters::dsh::DshAdapter;
use crate::adapters::{WorkerAdapter, WorkerHandle, WorkerRunRequest, build_cli_command};
use crate::risk::{RiskAssessment, assess_command, format_approval_prompt};
use crate::store::SupervisorStore;
use crate::types::{
    ApprovalAuditRecord, SupervisorConfig, TaskStatus, WorkerEvent, WorkerKind, WorkerTask,
    truncate_chars,
};
use crate::worktree::WorktreeManager;

pub type SharedChannelMap = Arc<RwLock<HashMap<String, Arc<dyn Channel>>>>;

/// Central coordinator for ChaoBot's local AI Engineering Supervisor.
pub struct SupervisorManager {
    pub config: SupervisorConfig,
    pub store: Arc<SupervisorStore>,
    claude: Arc<ClaudeAdapter>,
    codex: Arc<CodexAdapter>,
    dsh: Arc<DshAdapter>,
    running: Arc<Mutex<HashMap<String, WorkerHandle>>>,
    channels: SharedChannelMap,
    memory: Option<Arc<dyn Memory>>,
    watchdog_started: Arc<Mutex<bool>>,
}

impl SupervisorManager {
    pub fn new(
        workspace_dir: &Path,
        channels: SharedChannelMap,
        memory: Option<Arc<dyn Memory>>,
    ) -> Result<Arc<Self>> {
        let config = SupervisorConfig::load(workspace_dir);
        let db_path = workspace_dir.join(".chaobot").join("supervisor.db");
        let store = Arc::new(SupervisorStore::open(&db_path)?);
        let _ = store.mark_orphaned_running_as_paused();

        let mgr = Arc::new(Self {
            claude: Arc::new(ClaudeAdapter::from_config(&config)),
            codex: Arc::new(CodexAdapter::from_config(&config)),
            dsh: Arc::new(DshAdapter::from_config(&config)),
            config,
            store,
            running: Arc::new(Mutex::new(HashMap::new())),
            channels,
            memory,
            watchdog_started: Arc::new(Mutex::new(false)),
        });

        mgr.ensure_watchdog_started();
        Ok(mgr)
    }

    /// Remember the latest WeCom DM target so background task pushes reach the owner automatically.
    pub fn remember_notify_target(&self, channel: Option<&str>, recipient: Option<&str>) {
        if let Some(ch) = channel.filter(|s| !s.trim().is_empty()) {
            let _ = self.store.set_state("last_notify_channel", ch.trim());
        }
        if let Some(rcpt) = recipient.filter(|s| !s.trim().is_empty()) {
            let _ = self.store.set_state("last_notify_recipient", rcpt.trim());
        }
    }

    fn resolve_notify_target(
        &self,
        override_channel: Option<&str>,
        override_recipient: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let channel = override_channel
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.config.notify_channel.clone())
            .or_else(|| self.store.get_state("last_notify_channel").ok().flatten());

        let recipient = override_recipient
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| self.config.notify_recipient.clone())
            .or_else(|| self.store.get_state("last_notify_recipient").ok().flatten())
            .or_else(|| Some("__wecom_owner__".to_string()));

        (channel, recipient)
    }

    /// Pick the live WeCom WebSocket channel handle (or preferred named channel) from ZeroClaw's registry.
    fn pick_channel(&self, preferred: Option<&str>) -> Option<(String, Arc<dyn Channel>)> {
        let guard = self.channels.read();
        if let Some(name) = preferred {
            if let Some(ch) = guard.get(name) {
                return Some((name.to_string(), Arc::clone(ch)));
            }
        }
        for (name, ch) in guard.iter() {
            if name.starts_with("wecom_ws") || ch.name() == "wecom_ws" {
                return Some((name.clone(), Arc::clone(ch)));
            }
        }
        guard
            .iter()
            .next()
            .map(|(k, v)| (k.clone(), Arc::clone(v)))
    }

    /// Proactively push a markdown notification to WeCom (uses `aibot_send_msg` when `thread_ts` is `None`).
    pub async fn notify_user(
        &self,
        channel_hint: Option<&str>,
        recipient_hint: Option<&str>,
        content: &str,
    ) {
        let (ch_name, rcpt) = self.resolve_notify_target(channel_hint, recipient_hint);
        let Some(recipient) = rcpt else {
            return;
        };
        let Some((_name, channel)) = self.pick_channel(ch_name.as_deref()) else {
            return;
        };
        let msg = SendMessage::new(content.to_string(), recipient);
        let _ = channel.send(&msg).await;
    }

    /// Start the background watchdog that detects stalled tasks and proactively alerts the user.
    pub fn ensure_watchdog_started(self: &Arc<Self>) {
        let mut started = self.watchdog_started.lock();
        if *started {
            return;
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        *started = true;
        drop(started);

        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(30));
            ticker.tick().await;
            loop {
                ticker.tick().await;
                mgr.check_stalled_tasks().await;
            }
        });
    }

    async fn check_stalled_tasks(&self) {
        let stall_secs = self.config.stall_timeout_secs;
        if stall_secs == 0 {
            return;
        }
        let Ok(tasks) = self.store.list_tasks(50) else {
            return;
        };
        let now = Utc::now();
        for mut task in tasks {
            if task.status != TaskStatus::Running || task.stall_notified {
                continue;
            }
            let idle_secs = (now - task.last_activity_at).num_seconds().max(0) as u64;
            if idle_secs >= stall_secs {
                task.stall_notified = true;
                task.updated_at = now;
                let _ = self.store.update_task(&task);
                let mins = idle_secs / 60;
                let alert = format!(
                    "⏰ **任务进展提醒** (`{}` · {})\n\
                     - **任务**：{}\n\
                     - **静默时长**：约 {} 分钟未收到新输出\n\
                     - **最近进展**：{}\n\n\
                     你可以回复「取消 {}」「重试 {}」或切换过去继续追问。",
                    task.id,
                    task.worker.display_name(),
                    task.title,
                    mins.max(1),
                    if task.last_output_preview.is_empty() {
                        "尚无输出"
                    } else {
                        &task.last_output_preview
                    },
                    task.id,
                    task.id
                );
                self.notify_user(
                    task.notify_channel.as_deref(),
                    task.notify_recipient.as_deref(),
                    &alert,
                )
                .await;
            }
        }
    }

    /// Phase 1 + 3: Dispatch a new worker task asynchronously with optional git worktree isolation.
    pub async fn dispatch_task(
        self: &Arc<Self>,
        worker: Option<WorkerKind>,
        title: Option<String>,
        prompt: String,
        repo_dir: Option<PathBuf>,
        isolate_worktree: Option<bool>,
        notify_channel: Option<String>,
        notify_recipient: Option<String>,
    ) -> Result<WorkerTask> {
        self.ensure_watchdog_started();
        self.remember_notify_target(notify_channel.as_deref(), notify_recipient.as_deref());

        let chosen_worker = worker.unwrap_or(self.config.default_worker);
        let task_id = self.store.next_short_task_id()?;
        let base_dir = repo_dir
            .or_else(|| self.config.default_repo_root.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let detected_repo = WorktreeManager::detect_git_root(&base_dir).await;
        let repo_root = detected_repo.clone().unwrap_or_else(|| base_dir.clone());
        let project_name = repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();

        let should_isolate = isolate_worktree.unwrap_or(self.config.isolate_worktrees_by_default);
        let (working_dir, worktree_path, branch_name) = if should_isolate {
            if let Some(ref git_root) = detected_repo {
                match WorktreeManager::create_worktree(
                    git_root,
                    &task_id,
                    self.config.worktree_root.as_deref(),
                )
                .await
                {
                    Ok(wt) => (
                        wt.worktree_path.clone(),
                        Some(wt.worktree_path.to_string_lossy().to_string()),
                        Some(wt.branch_name),
                    ),
                    Err(_) => (base_dir.clone(), None, None),
                }
            } else {
                (base_dir.clone(), None, None)
            }
        } else {
            (base_dir.clone(), None, None)
        };

        let task_title = title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| truncate_chars(&prompt, 42));

        let (eff_channel, eff_recipient) = self.resolve_notify_target(
            notify_channel.as_deref(),
            notify_recipient.as_deref(),
        );

        let now = Utc::now();
        let task = WorkerTask {
            id: task_id.clone(),
            title: task_title,
            worker: chosen_worker,
            project_name,
            repo_root: repo_root.to_string_lossy().to_string(),
            working_dir: working_dir.to_string_lossy().to_string(),
            worktree_path,
            branch_name,
            native_session_id: None,
            status: TaskStatus::Running,
            last_prompt: prompt.clone(),
            last_output_preview: "已派发，等待 worker 启动…".to_string(),
            diff_summary: None,
            error_message: None,
            notify_channel: eff_channel,
            notify_recipient: eff_recipient,
            stall_notified: false,
            created_at: now,
            updated_at: now,
            last_activity_at: now,
        };

        self.store.insert_task(&task)?;
        self.store.set_active_task_id(&task.id)?;
        self.store.append_turn(&task.id, "user", &prompt)?;

        self.launch_worker_turn(task.clone(), prompt).await?;
        Ok(task)
    }

    /// Phase 2: Send a follow-up prompt or correction to the active or specified worker session.
    pub async fn send_to_session(
        self: &Arc<Self>,
        selector: Option<&str>,
        prompt: String,
        notify_channel: Option<String>,
        notify_recipient: Option<String>,
    ) -> Result<WorkerTask> {
        self.ensure_watchdog_started();
        self.remember_notify_target(notify_channel.as_deref(), notify_recipient.as_deref());

        let mut task = self.resolve_target_task(selector)?;
        if task.status == TaskStatus::Running {
            bail!(
                "任务 `{}` ({}) 当前正在运行中；如需打断重来请先取消，或切换到其他任务。",
                task.id,
                task.title
            );
        }

        let (eff_ch, eff_rcpt) = self.resolve_notify_target(
            notify_channel.as_deref().or(task.notify_channel.as_deref()),
            notify_recipient
                .as_deref()
                .or(task.notify_recipient.as_deref()),
        );
        let now = Utc::now();
        task.status = TaskStatus::Running;
        task.last_prompt = prompt.clone();
        task.last_output_preview = "继续会话中…".to_string();
        task.error_message = None;
        task.stall_notified = false;
        task.notify_channel = eff_ch;
        task.notify_recipient = eff_rcpt;
        task.updated_at = now;
        task.last_activity_at = now;

        self.store.update_task(&task)?;
        self.store.set_active_task_id(&task.id)?;
        self.store.append_turn(&task.id, "user", &prompt)?;

        self.launch_worker_turn(task.clone(), prompt).await?;
        Ok(task)
    }

    /// Phase 2: Switch focus to an existing task/session by ID, prefix, worker name, or keyword.
    pub fn switch_session(&self, selector: &str) -> Result<WorkerTask> {
        let task = self
            .store
            .resolve_task(selector)?
            .ok_or_else(|| anyhow::anyhow!("未找到匹配 `{selector}` 的任务或会话"))?;
        self.store.set_active_task_id(&task.id)?;
        Ok(task)
    }

    /// Phase 2: Format a concise WeCom-friendly overview of all managed sessions and active focus.
    pub fn format_sessions_overview(&self, limit: usize) -> Result<String> {
        let tasks = self.store.list_tasks(limit)?;
        let active_id = self.store.get_active_task_id()?;
        if tasks.is_empty() {
            return Ok("当前暂无历史或活跃的 worker 任务。直接发需求即可派活。".to_string());
        }

        let running_count = tasks.iter().filter(|t| t.status.is_active()).count();
        let mut lines = vec![format!(
            "📋 **工程任务总览**（共 {} 条，活跃 {} 条）",
            tasks.len(),
            running_count
        )];
        for t in tasks {
            let focus = if active_id.as_deref() == Some(t.id.as_str()) {
                "👉 "
            } else {
                ""
            };
            let branch = t
                .branch_name
                .as_deref()
                .map(|b| format!(" | 分支 `{b}`"))
                .unwrap_or_default();
            let sess = if t.native_session_id.is_some() {
                "可续聊"
            } else {
                "新会话"
            };
            let preview = if !t.last_output_preview.is_empty() {
                format!("\n   进展：{}", truncate_chars(&t.last_output_preview, 90))
            } else {
                String::new()
            };
            lines.push(format!(
                "- {focus}**`{}`** [{}] {} · {}{branch} ({sess}){preview}",
                t.id,
                t.worker.display_name(),
                t.status.badge(),
                t.title
            ));
        }
        Ok(lines.join("\n"))
    }

    /// Phase 2 & 3: Control a task (`cancel`, `pause`, `retry`, `diff`, `history`, `cleanup_worktree`).
    pub async fn control_task(
        self: &Arc<Self>,
        selector: Option<&str>,
        action: &str,
    ) -> Result<String> {
        let mut task = self.resolve_target_task(selector)?;
        match action.trim().to_ascii_lowercase().as_str() {
            "cancel" | "stop" => {
                if let Some(mut handle) = self.running.lock().remove(&task.id) {
                    handle.cancel();
                }
                task.status = TaskStatus::Cancelled;
                task.updated_at = Utc::now();
                task.last_output_preview = "已由用户取消".to_string();
                self.store.update_task(&task)?;
                Ok(format!(
                    "🚫 已取消任务 `{}`（{} · {}）。",
                    task.id,
                    task.worker.display_name(),
                    task.title
                ))
            }
            "pause" => {
                if let Some(mut handle) = self.running.lock().remove(&task.id) {
                    handle.cancel();
                }
                task.status = TaskStatus::Paused;
                task.updated_at = Utc::now();
                task.last_output_preview = "已暂停，随时可发送新消息恢复会话".to_string();
                self.store.update_task(&task)?;
                Ok(format!(
                    "⏸️ 已暂停任务 `{}`（{}）。保留原会话上下文与分支，随时可继续。",
                    task.id, task.title
                ))
            }
            "retry" => {
                if let Some(mut handle) = self.running.lock().remove(&task.id) {
                    handle.cancel();
                }
                let prompt = task.last_prompt.clone();
                task.status = TaskStatus::Running;
                task.error_message = None;
                task.stall_notified = false;
                task.updated_at = Utc::now();
                task.last_activity_at = Utc::now();
                task.last_output_preview = "正在重试上一轮指令…".to_string();
                self.store.update_task(&task)?;
                self.launch_worker_turn(task.clone(), prompt).await?;
                Ok(format!(
                    "🔁 已重新启动任务 `{}`（{} · {}）。",
                    task.id,
                    task.worker.display_name(),
                    task.title
                ))
            }
            "diff" | "status" => {
                let diff = WorktreeManager::summarize_diff(Path::new(&task.working_dir))
                    .await
                    .unwrap_or_else(|| "当前目录不是 Git 仓库或无法读取 diff。".to_string());
                let branch = task.branch_name.as_deref().unwrap_or("(主工作区)");
                Ok(format!(
                    "🔍 **任务 `{}` 代码改动摘要**\n- 分支：`{branch}`\n- 目录：`{}`\n\n{diff}",
                    task.id, task.working_dir
                ))
            }
            "history" => {
                let turns = self.store.list_turns(&task.id, 8)?;
                if turns.is_empty() {
                    return Ok(format!("任务 `{}` 暂无对话记录。", task.id));
                }
                let mut lines = vec![format!("💬 **任务 `{}` 最近记录**", task.id)];
                for turn in turns {
                    let who = if turn.role == "user" { "你" } else { task.worker.display_name() };
                    lines.push(format!("- **{who}**：{}", truncate_chars(&turn.content, 160)));
                }
                Ok(lines.join("\n"))
            }
            "cleanup_worktree" => {
                let Some(ref wt) = task.worktree_path else {
                    return Ok(format!("任务 `{}` 未使用独立 worktree。", task.id));
                };
                WorktreeManager::remove_worktree(
                    Path::new(&task.repo_root),
                    Path::new(wt),
                    false,
                )
                .await?;
                task.worktree_path = None;
                task.updated_at = Utc::now();
                self.store.update_task(&task)?;
                Ok(format!("🧹 已安全清理任务 `{}` 的独立 worktree 目录。", task.id))
            }
            other => bail!(
                "不支持的控制指令 `{other}`，可选：cancel / pause / retry / diff / history / cleanup_worktree"
            ),
        }
    }

    /// Phase 4: Gate high-risk engineering actions (`git push`, delete files/branches, merge branch/PR)
    /// through interactive WeCom confirmation before execution.
    pub async fn execute_high_risk_action(
        &self,
        action_kind: &str,
        working_dir: Option<&Path>,
        command: &str,
        reason: Option<&str>,
        task_id: Option<&str>,
    ) -> Result<String> {
        let cwd = working_dir
            .map(PathBuf::from)
            .or_else(|| {
                task_id
                    .and_then(|id| self.store.resolve_task(id).ok().flatten())
                    .map(|t| PathBuf::from(t.working_dir))
            })
            .or_else(|| self.config.default_repo_root.clone())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

        let assessment = assess_command(command);
        let (label, default_reason) = match assessment {
            RiskAssessment::HighRisk { category, reason } => (category.label_zh(), reason),
            RiskAssessment::Routine => ("高风险敏感操作", "由工程主管显式标记为需要人工审批".into()),
        };
        let eff_reason = reason
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&default_reason);

        let prompt_text = format_approval_prompt(
            label,
            &cwd.to_string_lossy(),
            command,
            eff_reason,
        );

        let approved = self
            .request_wecom_approval(action_kind, &prompt_text, None, None)
            .await?;

        let audit = ApprovalAuditRecord {
            id: format!("apr-{}", &Uuid::new_v4().simple().to_string()[..8]),
            task_id: task_id.map(str::to_string),
            action_kind: action_kind.to_string(),
            command_preview: command.to_string(),
            reason: eff_reason.to_string(),
            decision: if approved { "approved" } else { "denied" }.to_string(),
            created_at: Utc::now(),
        };
        let _ = self.store.record_approval_audit(&audit);

        if !approved {
            return Ok(format!(
                "🛑 高风险操作已取消（审批未通过）：`{command}`"
            ));
        }

        // Execute approved shell command cross-platform (PowerShell/cmd on Windows, sh on Unix)
        let output = run_approved_shell_command(command, &cwd).await?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

        if output.status.success() {
            let body = if !stdout.is_empty() {
                truncate_chars(&stdout, 1200)
            } else if !stderr.is_empty() {
                truncate_chars(&stderr, 600)
            } else {
                "执行成功（无输出）".to_string()
            };
            Ok(format!("✅ 审批通过，已执行 `{command}`：\n```\n{body}\n```"))
        } else {
            let err = if !stderr.is_empty() { stderr } else { stdout };
            Ok(format!(
                "❌ 审批通过但命令执行失败 (`{command}`)：\n```\n{}\n```",
                truncate_chars(&err, 1000)
            ))
        }
    }

    async fn request_wecom_approval(
        &self,
        tool_name: &str,
        summary: &str,
        channel_hint: Option<&str>,
        recipient_hint: Option<&str>,
    ) -> Result<bool> {
        let (ch_name, rcpt) = self.resolve_notify_target(channel_hint, recipient_hint);
        let Some(recipient) = rcpt else {
            bail!("未找到可发送审批的企业微信会话对象，高风险操作已默认拒绝（fail-closed）");
        };
        let Some((_name, channel)) = self.pick_channel(ch_name.as_deref()) else {
            bail!("企业微信通道未连接，高风险操作已默认拒绝（fail-closed）");
        };

        let req = ChannelApprovalRequest {
            tool_name: tool_name.to_string(),
            arguments_summary: summary.to_string(),
            raw_arguments: None,
            position: None,
            thread_ts: None,
            strict_session_prompt_approval: false,
        };

        match channel.request_approval_attributed(&recipient, &req).await? {
            Some(attributed) => Ok(matches!(
                attributed.response,
                ChannelApprovalResponse::Approve | ChannelApprovalResponse::AlwaysApprove
            )),
            None => Ok(false),
        }
    }

    fn resolve_target_task(&self, selector: Option<&str>) -> Result<WorkerTask> {
        if let Some(sel) = selector.filter(|s| !s.trim().is_empty()) {
            return self
                .store
                .resolve_task(sel)?
                .ok_or_else(|| anyhow::anyhow!("未找到匹配 `{sel}` 的任务或会话"));
        }
        let active_id = self
            .store
            .get_active_task_id()?
            .ok_or_else(|| anyhow::anyhow!("当前没有聚焦的任务，请指定任务 ID 或先派发一个任务"))?;
        self.store
            .get_task(&active_id)?
            .ok_or_else(|| anyhow::anyhow!("当前聚焦任务 `{active_id}` 不存在"))
    }

    async fn launch_worker_turn(self: &Arc<Self>, task: WorkerTask, prompt: String) -> Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel::<WorkerEvent>();
        let req = WorkerRunRequest {
            task_id: task.id.clone(),
            prompt,
            working_dir: PathBuf::from(&task.working_dir),
            native_session_id: task.native_session_id.clone(),
        };

        let handle = match task.worker {
            WorkerKind::Claude => self.claude.start_or_resume(req, tx).await?,
            WorkerKind::Codex => self.codex.start_or_resume(req, tx).await?,
            WorkerKind::Dsh => self.dsh.start_or_resume(req, tx).await?,
        };

        self.running.lock().insert(task.id.clone(), handle);

        let mgr = Arc::clone(self);
        let task_id = task.id.clone();

        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                match event {
                    WorkerEvent::SessionBound { native_session_id } => {
                        if let Ok(Some(mut t)) = mgr.store.get_task(&task_id) {
                            t.native_session_id = Some(native_session_id);
                            t.updated_at = Utc::now();
                            t.last_activity_at = Utc::now();
                            let _ = mgr.store.update_task(&t);
                        }
                    }
                    WorkerEvent::Progress { summary } => {
                        if let Ok(Some(mut t)) = mgr.store.get_task(&task_id) {
                            t.last_output_preview = truncate_chars(&summary, 200);
                            t.last_activity_at = Utc::now();
                            t.updated_at = Utc::now();
                            t.stall_notified = false;
                            let _ = mgr.store.update_task(&t);
                        }
                    }
                    WorkerEvent::ApprovalRequested {
                        event_id,
                        tool_name,
                        summary,
                    } => {
                        let task_opt = mgr.store.get_task(&task_id).ok().flatten();
                        if let Some(mut t) = task_opt.clone() {
                            t.status = TaskStatus::WaitingApproval;
                            t.last_output_preview = format!("等待审批: {tool_name}");
                            t.updated_at = Utc::now();
                            let _ = mgr.store.update_task(&t);
                        }

                        let prompt_text = format_approval_prompt(
                            &format!("DSH 工具审批 ({tool_name})"),
                            task_opt
                                .as_ref()
                                .map(|t| t.working_dir.as_str())
                                .unwrap_or("."),
                            &summary,
                            "DSH Worker 请求执行敏感动作，需由你本人确认放行",
                        );

                        let approved = mgr
                            .request_wecom_approval(
                                &tool_name,
                                &prompt_text,
                                task_opt.as_ref().and_then(|t| t.notify_channel.as_deref()),
                                task_opt.as_ref().and_then(|t| t.notify_recipient.as_deref()),
                            )
                            .await
                            .unwrap_or(false);

                        let _ = mgr.dsh.reply_approval(&event_id, approved).await;

                        if let Some(mut t) = mgr.store.get_task(&task_id).ok().flatten() {
                            t.status = TaskStatus::Running;
                            t.last_activity_at = Utc::now();
                            t.updated_at = Utc::now();
                            let _ = mgr.store.update_task(&t);
                        }
                    }
                    WorkerEvent::Completed {
                        summary,
                        native_session_id,
                    } => {
                        mgr.running.lock().remove(&task_id);
                        if let Ok(Some(mut t)) = mgr.store.get_task(&task_id) {
                            if let Some(sid) = native_session_id {
                                t.native_session_id = Some(sid);
                            }
                            let diff = WorktreeManager::summarize_diff(Path::new(&t.working_dir)).await;
                            t.status = TaskStatus::Completed;
                            t.last_output_preview = truncate_chars(&summary, 220);
                            t.diff_summary = diff.clone();
                            t.updated_at = Utc::now();
                            t.last_activity_at = Utc::now();
                            let _ = mgr.store.update_task(&t);
                            let _ = mgr.store.append_turn(&t.id, "assistant", &summary);

                            // Phase 4: Distill project takeaway into ZeroClaw long-term memory.
                            mgr.persist_task_memory(&t, &summary).await;

                            // Phase 1 & 3: Proactively push completion + diff summary to WeCom.
                            let branch_line = t
                                .branch_name
                                .as_deref()
                                .map(|b| format!("\n- **隔离分支**：`{b}`"))
                                .unwrap_or_default();
                            let diff_block = diff
                                .as_deref()
                                .filter(|d| !d.is_empty())
                                .map(|d| format!("\n\n**代码改动摘要**：\n```\n{}\n```", truncate_chars(d, 700)))
                                .unwrap_or_default();
                            let report = format!(
                                "✅ **任务完成** (`{}` · {})\n\
                                 - **任务**：{}\n\
                                 - **项目**：{}{branch_line}\n\n\
                                 **结果摘要**：\n{}{diff_block}\n\n\
                                 可直接追问继续该会话，或回复让我推送/合并分支（会再次向你确认）。",
                                t.id,
                                t.worker.display_name(),
                                t.title,
                                t.project_name,
                                truncate_chars(&summary, 1400)
                            );
                            mgr.notify_user(
                                t.notify_channel.as_deref(),
                                t.notify_recipient.as_deref(),
                                &report,
                            )
                            .await;
                        }
                        break;
                    }
                    WorkerEvent::Failed { error } => {
                        mgr.running.lock().remove(&task_id);
                        if let Ok(Some(mut t)) = mgr.store.get_task(&task_id) {
                            t.status = TaskStatus::Failed;
                            t.error_message = Some(error.clone());
                            t.last_output_preview = truncate_chars(&error, 220);
                            t.updated_at = Utc::now();
                            t.last_activity_at = Utc::now();
                            let _ = mgr.store.update_task(&t);

                            let report = format!(
                                "❌ **任务异常** (`{}` · {})\n\
                                 - **任务**：{}\n\
                                 - **原因**：{}\n\n\
                                 可回复「重试 {}」或换一个工具继续处理。",
                                t.id,
                                t.worker.display_name(),
                                t.title,
                                truncate_chars(&error, 600),
                                t.id
                            );
                            mgr.notify_user(
                                t.notify_channel.as_deref(),
                                t.notify_recipient.as_deref(),
                                &report,
                            )
                            .await;
                        }
                        break;
                    }
                }
            }
        });

        Ok(())
    }

    async fn persist_task_memory(&self, task: &WorkerTask, summary: &str) {
        let Some(ref mem) = self.memory else {
            return;
        };
        let key = format!("project/{}/task/{}", task.project_name, task.id);
        let branch = task.branch_name.as_deref().unwrap_or("main");
        let content = format!(
            "[项目: {}] [任务: {} / {}] [工具: {}] [分支: {}]\n结论摘要: {}",
            task.project_name,
            task.id,
            task.title,
            task.worker.display_name(),
            branch,
            truncate_chars(summary, 600)
        );
        let _ = mem
            .store(&key, &content, MemoryCategory::Core, Some(&task.id))
            .await;
    }
}

async fn run_approved_shell_command(
    command: &str,
    cwd: &Path,
) -> Result<std::process::Output> {
    #[cfg(windows)]
    let mut cmd = build_cli_command("cmd", &["/C".to_string(), command.to_string()], &cwd.to_path_buf());
    #[cfg(not(windows))]
    let mut cmd = build_cli_command("sh", &["-lc".to_string(), command.to_string()], &cwd.to_path_buf());

    cmd.output()
        .await
        .with_context(|| format!("failed to execute approved command `{command}`"))
}
