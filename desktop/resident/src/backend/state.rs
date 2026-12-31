use crate::backend::dsh_bridge::{
    read_dsh_bridge_file_config, DshBridgeEvent, DshBridgeStatus, DshDesktopBridge,
};
use crate::backend::models::{
    ActivityEvent, BootstrapResponse, ChatMessage, HealthServiceItem, HealthSnapshot,
    PersistedState, RoutineItem, StoredConfig, ToolScanItem, WorkerKind, WsServerEvent,
};
use crate::backend::tools::scan_dsh_desktop_tool;
use chrono::Utc;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, RwLock};
use zeroclaw_memory::SqliteMemory;
use zeroclaw_session::SessionStore;

pub struct BackendState {
    pub data_dir: PathBuf,
    pub started_at: Instant,
    pub config: RwLock<StoredConfig>,
    pub state: Arc<RwLock<PersistedState>>,
    pub memory: SqliteMemory,
    pub(super) memory_durable: bool,
    pub session_store: Arc<SessionStore>,
    pub(super) desktop_turn: Arc<tokio::sync::Mutex<()>>,
    /// Dispatches waiting for the user's confirmation, by conversation.
    pub(super) pending_dispatch: std::sync::Mutex<HashMap<String, super::server::confirm::Draft>>,
    pub tool_scans: RwLock<Vec<ToolScanItem>>,
    pub dsh_bridge: Arc<DshDesktopBridge>,
    pub model_latency_ms: RwLock<Option<u64>>,
    pub wecom_changed: tokio::sync::Notify,
    // Also retained by any in-flight blocking commit, even if its caller disconnects.
    writer: Result<Arc<File>, String>,
    pub wecom_latency_ms: RwLock<Option<u64>>,
    pub events_tx: broadcast::Sender<WsServerEvent>,
}

#[cfg(windows)]
fn open_lock(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;

    // LockFileEx needs only read access. OPEN_ALWAYS with write access can
    // return ERROR_ACCESS_DENIED on an existing hidden or read-only file.
    let mut options = OpenOptions::new();
    options.read(true).share_mode(0x1 | 0x2); // Allow readers/writers, never replacement.
    match options.open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => options.write(true).create_new(true).open(path),
        other => other,
    }
}

#[cfg(not(windows))]
fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

#[cfg(windows)]
fn ensure_directory_writable(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_ADD_FILE: u32 = 2;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    OpenOptions::new()
        .access_mode(FILE_ADD_FILE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    Ok(())
}

fn lock_once(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let file = open_lock(&dir.join("state.lock"))?;
    file.try_lock()?;
    #[cfg(windows)]
    ensure_directory_writable(dir)?;
    Ok(file)
}

async fn acquire_writer(dir: &Path) -> Result<Arc<File>, String> {
    // Retry only before loading the snapshot. Taking ownership later could
    // overwrite changes made by the previous writer after we read it.
    let mut delays = [50, 100, 200, 400].into_iter();
    loop {
        let error = match lock_once(dir) {
            Ok(file) => return Ok(Arc::new(file)),
            Err(error) => error,
        };
        let busy = error.kind() == ErrorKind::WouldBlock
            || (cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)));
        let denied = error.kind() == ErrorKind::PermissionDenied;
        if busy
            || denied
            || matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::Interrupted)
        {
            if let Some(ms) = delays.next() {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                continue;
            }
        }
        let action = if busy {
            "任务状态锁已被占用，请退出其他 ChaoBot 实例后重启"
        } else if denied {
            "无权访问任务状态锁，请检查数据目录的读写权限后重启 ChaoBot"
        } else {
            "无法打开任务状态锁，请检查数据目录后重启 ChaoBot"
        };
        return Err(format!(
            "{action}（{}，{error}）",
            dir.join("state.lock").display()
        ));
    }
}

impl BackendState {
    pub(super) async fn init_at(data_dir: PathBuf) -> Arc<Self> {
        let mut writer = acquire_writer(&data_dir).await;

        let (mut cfg, config_notice) = load_config(&data_dir, writer.is_ok());
        cfg.tools.default_worker = WorkerKind::Dsh;
        if cfg.tools.dsh_bridge_port == 0 {
            let (port, token) = read_dsh_bridge_file_config();
            cfg.tools.dsh_bridge_port = port;
            if cfg.tools.dsh_bridge_token.trim().is_empty() {
                cfg.tools.dsh_bridge_token = token;
            }
        }

        let path = data_dir.join("state.json");
        let mut persisted = match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => default_initial_state(&cfg),
            result => result
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
                .unwrap_or_else(|e| {
                    writer = Err(format!("state.json 读取失败，已禁止写入及执行：{e}"));
                    default_initial_state(&cfg)
                }),
        };
        if let Some(notice) = config_notice {
            persisted
                .daemon_logs
                .push(format!("WARN chaobot::config — {notice}"));
            persisted
                .messages
                .entry("chaobot".into())
                .or_default()
                .push(ChatMessage::assistant("chaobot", notice).into());
        }
        if writer.is_ok() && persisted.recover_interrupted() {
            if let Err(e) = write_snapshot(&path, &persisted) {
                writer = Err(format!("恢复状态写入失败，已暂停执行：{e}"));
            }
        }
        if let Err(error) = &writer {
            persisted
                .daemon_logs
                .push(format!("ERROR chaobot::state — {error}"));
        }

        let memory = SqliteMemory::open(&data_dir.join("memory").join("brain.db"));
        let memory_durable = memory.is_ok();
        let memory = memory
            .or_else(|_| SqliteMemory::open_in_memory())
            .expect("open trimmed zeroclaw SqliteMemory");
        let session_store = SessionStore::open(&data_dir.join("sessions.db"))
            .or_else(|_| SessionStore::open_in_memory())
            .expect("open trimmed zeroclaw SessionStore");

        // Idempotently backfill persisted chat messages into the ZeroClaw SQLite FTS5 session store.
        if writer.is_ok() {
            let mut session_ids: Vec<&String> = persisted.messages.keys().collect();
            session_ids.sort();
            let mut backfill_warnings = Vec::new();
            for sid in session_ids {
                if let Some(messages) = persisted.messages.get(sid) {
                    let mut ordered: Vec<_> =
                        messages.iter().enumerate().collect();
                    ordered.sort_by(|(ia, a), (ib, b)| {
                        a.created_at.cmp(&b.created_at).then(ia.cmp(ib))
                    });
                    for (_, m) in ordered {
                        if let Err(e) = index_message(&session_store, &persisted, m) {
                            backfill_warnings.push(format!("WARN chaobot::session — {e}"));
                            break;
                        }
                    }
                }
            }
            persisted.daemon_logs.extend(backfill_warnings);
        }

        let dsh_bridge = DshDesktopBridge::new();
        let scans = scan_dsh_desktop_tool(&dsh_bridge, &cfg).await;
        let (events_tx, _) = broadcast::channel(128);

        let app = Arc::new(Self {
            data_dir,
            started_at: Instant::now(),
            config: RwLock::new(cfg),
            state: Arc::new(RwLock::new(persisted)),
            memory,
            memory_durable,
            session_store: Arc::new(session_store),
            desktop_turn: Default::default(),
            pending_dispatch: Default::default(),
            tool_scans: RwLock::new(scans),
            dsh_bridge,
            model_latency_ms: RwLock::new(None),
            wecom_changed: Default::default(),
            writer,
            wecom_latency_ms: RwLock::new(None),
            events_tx,
        });

        app.push_log("INFO chaobot::backend — 本机回环服务已启动 (127.0.0.1:8787)")
            .await;

        // Subscribe to DSH Desktop Bridge connect/disconnect events using a Weak ref
        // so dropping BackendState closes SQLite handles and stops the watcher cleanly.
        let weak_app = Arc::downgrade(&app);
        let mut rx = app.dsh_bridge.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(DshBridgeEvent::Connected {
                        client_id,
                        host_home,
                    }) => {
                        let Some(watcher) = weak_app.upgrade() else {
                            break;
                        };
                        watcher
                            .push_log(format!(
                                "INFO chaobot::dsh_bridge — DSH 桌面端桥接插件已连入 (client={client_id}, home={host_home})"
                            ))
                            .await;
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Ok(DshBridgeEvent::Disconnected { reason }) => {
                        let Some(watcher) = weak_app.upgrade() else {
                            break;
                        };
                        watcher
                            .push_log(format!(
                                "WARN chaobot::dsh_bridge — DSH 桌面端桥接断开：{reason}"
                            ))
                            .await;
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Ok(DshBridgeEvent::WorkspacesChanged) => {
                        let Some(watcher) = weak_app.upgrade() else {
                            break;
                        };
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    _ => {}
                }
            }
        });

        if app.writer.is_ok() {
            for task in &app.state.read().await.tasks {
                if task.can_reconcile() && task.reconciling() {
                    super::dsh_receipts::watch(&app, task);
                }
            }
        }
        app
    }

    pub(super) fn writable(&self) -> bool {
        self.writer.is_ok()
    }

    pub async fn refresh_dsh_status_and_broadcast(&self) {
        let cfg = self.config.read().await.clone();
        let scans = scan_dsh_desktop_tool(&self.dsh_bridge, &cfg).await;
        *self.tool_scans.write().await = scans;
        let health = self.build_health().await;
        let dsh_bridge = self.build_dsh_bridge_status().await;
        let _ = self.events_tx.send(WsServerEvent::HealthUpdate { health });
        let _ = self
            .events_tx
            .send(WsServerEvent::DshBridgeUpdate { dsh_bridge });
    }

    pub async fn build_dsh_bridge_status(&self) -> DshBridgeStatus {
        let cfg = self.config.read().await.clone();
        self.dsh_bridge
            .status_snapshot(
                cfg.tools.dsh_bridge_port,
                !cfg.tools.dsh_bridge_token.trim().is_empty(),
            )
            .await
    }

    pub fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    pub fn config_backup_path(&self) -> PathBuf {
        self.data_dir.join("config.prev.json")
    }

    pub fn state_path(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }

    pub async fn save_config_atomic(&self, next: StoredConfig) -> Result<(), String> {
        let cfg_path = self.config_path();
        let backup_path = self.config_backup_path();
        let tmp_path = self.data_dir.join("config.tmp.json");

        // Never replace a good backup with a file that cannot be read back.
        if load_json::<StoredConfig>(&cfg_path).is_some() {
            let _ = tokio::fs::copy(&cfg_path, &backup_path).await;
        }

        let serialized =
            serde_json::to_string_pretty(&next).map_err(|e| format!("序列化配置失败：{e}"))?;
        tokio::fs::write(&tmp_path, &serialized)
            .await
            .map_err(|e| format!("写入临时配置失败：{e}"))?;

        if let Err(e) = tokio::fs::rename(&tmp_path, &cfg_path).await {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            if backup_path.exists() {
                let _ = tokio::fs::copy(&backup_path, &cfg_path).await;
            }
            return Err(format!("配置生效失败并已自动回滚：{e}"));
        }

        let mut config = self.config.write().await;
        let reconnect = config.wecom != next.wecom;
        *config = next;
        drop(config);
        if reconnect {
            self.wecom_changed.notify_one();
        }
        self.push_log("INFO chaobot::config — 配置已通过探活并原子热生效")
            .await;
        Ok(())
    }

    /// Validate against the latest state, then publish one durable snapshot. A disconnected
    /// HTTP client cannot drop the lock between the rename and the in-memory swap.
    pub(super) async fn commit<T>(
        &self,
        edit: impl FnOnce(&mut PersistedState, &mut Vec<WsServerEvent>) -> Result<T, String>,
    ) -> Result<T, String> {
        let writer = self.writer.clone()?;
        let mut guard = self.state.clone().write_owned().await;
        let mut next = guard.clone();
        let mut events = Vec::new();
        let result = edit(&mut next, &mut events)?;
        let path = self.state_path();
        let index = self.session_store.clone();
        let tx = self.events_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _writer = writer;
            if let Err(e) = write_snapshot(&path, &next) {
                let error = format!("任务状态未保存，请核对执行结果：{e}");
                guard
                    .daemon_logs
                    .push(format!("ERROR chaobot::state — {error}"));
                return Err(error);
            }
            *guard = next;
            for event in events {
                if let WsServerEvent::MessageAdded { message } = &event {
                    // state.json is authoritative. Startup backfills this derived index by id.
                    if let Err(e) = index_message(&index, &guard, message) {
                        guard
                            .daemon_logs
                            .push(format!("WARN chaobot::session — {e}"));
                    }
                }
                let _ = tx.send(event);
            }
            Ok(())
        })
        .await
        .map_err(|e| format!("状态写入中断：{e}"))??;
        Ok(result)
    }

    pub async fn push_log(&self, line: impl Into<String>) {
        let ts = chrono::Local::now().format("%H:%M:%S");
        let entry = format!("[{ts}] {}", line.into());
        let mut st = self.state.write().await;
        st.daemon_logs.push(entry);
        if st.daemon_logs.len() > 160 {
            let excess = st.daemon_logs.len() - 160;
            st.daemon_logs.drain(0..excess);
        }
    }

    pub async fn append_message(&self, msg: ChatMessage) {
        if let Err(err) = self.save_message(msg).await {
            self.push_log(format!("ERROR chaobot::message — {err}"))
                .await;
        }
    }

    pub(super) async fn save_message(&self, msg: ChatMessage) -> Result<(), String> {
        self.commit(|state, events| {
            state.record_message(msg, events);
            Ok(())
        })
        .await
    }

    pub async fn build_health(&self) -> HealthSnapshot {
        let cfg = self.config.read().await.clone();
        let dsh_status = self.build_dsh_bridge_status().await;
        let model_lat = *self.model_latency_ms.read().await;
        let wecom_lat = *self.wecom_latency_ms.read().await;

        let services = vec![
            HealthServiceItem {
                id: "daemon".into(),
                label: "ChaoBot 本机后端".into(),
                state: if self.writer.is_ok() {
                    "online"
                } else {
                    "warning"
                }
                .into(),
                latency_ms: Some(1),
                detail: self
                    .writer
                    .as_ref()
                    .err()
                    .cloned()
                    .unwrap_or_else(|| "127.0.0.1:8787 回环服务运行中".into()),
                fix_tab: None,
            },
            HealthServiceItem {
                id: "model".into(),
                label: "主控大模型".into(),
                state: if cfg.model.api_key.trim().is_empty() {
                    "warning".into()
                } else {
                    "online".into()
                },
                latency_ms: model_lat,
                detail: if cfg.model.api_key.trim().is_empty() {
                    "尚未填写 API Key，点击前往配置".into()
                } else {
                    format!("{} · 已配置就绪", cfg.model.model_name)
                },
                fix_tab: Some("model".into()),
            },
            HealthServiceItem {
                id: "wecom".into(),
                label: "企业微信".into(),
                state: if !cfg.wecom.enabled {
                    "online".into()
                } else if wecom_lat.is_none() {
                    "warning".into()
                } else {
                    "online".into()
                },
                latency_ms: wecom_lat,
                detail: if !cfg.wecom.enabled {
                    "未启用（仅桌面端使用）".into()
                } else if cfg.wecom.secret.trim().is_empty() || cfg.wecom.bot_id.trim().is_empty() {
                    "请补全 Bot ID 和 Secret ID".into()
                } else if wecom_lat.is_some() {
                    "机器人已连接".into()
                } else {
                    "等待机器人连接，请检查凭据和网络".into()
                },
                fix_tab: Some("wecom".into()),
            },
            HealthServiceItem {
                id: "dsh".into(),
                label: "DSH 桌面端".into(),
                state: if dsh_status.connected {
                    "online".into()
                } else {
                    "warning".into()
                },
                latency_ms: if dsh_status.connected { Some(1) } else { None },
                detail: dsh_status.detail,
                fix_tab: Some("tools".into()),
            },
        ];

        HealthSnapshot {
            daemon_online: true,
            mode: "live".into(),
            endpoint: "http://127.0.0.1:8787".into(),
            uptime_secs: self.started_at.elapsed().as_secs(),
            services,
            updated_at: Utc::now().to_rfc3339(),
        }
    }

    pub(super) async fn bootstrap_snapshot(&self, query: &super::history::HistoryQuery) -> BootstrapResponse {
        let health = self.build_health().await;
        let config = self.config.read().await.to_masked();
        let tool_scans = self.tool_scans.read().await.clone();
        let dsh_bridge = self.build_dsh_bridge_status().await;
        let st = self.state.read().await;

        BootstrapResponse {
            health,
            config,
            tool_scans,
            dsh_bridge,
            execution: super::history::ExecutionSnapshot::capture(&st, query.recent(), query.selected()),
            daemon_logs: st.daemon_logs.clone(),
        }
    }
}

fn index_message(store: &SessionStore, state: &PersistedState, m: &ChatMessage) -> Result<(), String> {
    let content = match m.role.as_str() {
        "user" => m.content.clone(),
        "assistant" => zeroclaw_api::strip_think_tags(&m.content),
        _ => return Ok(()),
    };
    store
        .append(
            &m.id,
            state.master_scopes.get(&m.id).unwrap_or(&m.session_id),
            &m.role,
            &content,
            m.source.as_deref(),
            &m.created_at,
        )
        .map_err(|e| format!("消息 {} 未写入会话索引：{e}", m.id))
}

fn write_snapshot(path: &std::path::Path, state: &PersistedState) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp.json");
    let mut file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    serde_json::to_writer(&mut file, state)?;
    file.into_inner()?.sync_all()?;
    std::fs::rename(tmp, path)
}

pub(crate) fn resolve_data_dir() -> PathBuf {
    if let Some(proj) = directories::ProjectDirs::from("dev", "chaobot", "ChaoBot") {
        return proj.data_local_dir().to_path_buf();
    }
    if let Some(base) = directories::BaseDirs::new() {
        return base.home_dir().join(".chaobot");
    }
    PathBuf::from(".chaobot")
}

/// A damaged file falls back to the previous settings and tells the user. The
/// damaged copy is kept so a hand edit can still be recovered.
fn load_config(dir: &Path, writable: bool) -> (StoredConfig, Option<String>) {
    let path = dir.join("config.json");
    let reason = match fs::read(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return (StoredConfig::default(), None),
        Err(e) => e.to_string(),
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(cfg) => return (cfg, None),
            // The full error can quote a key or secret from the file.
            Err(e) => format!("第 {} 行无法识别", e.line()),
        },
    };
    if writable {
        let _ = fs::copy(&path, dir.join("config.damaged.json"));
    }
    let backup = dir.join("config.prev.json");
    if let Some(cfg) = load_json(&backup) {
        if writable {
            let _ = fs::copy(&backup, &path);
        }
        return (cfg, Some(format!(
            "设置文件 config.json 读取失败（{reason}），已恢复为上一份备份。最近一次修改可能丢失，请到设置中核对。原文件保留为 config.damaged.json。"
        )));
    }
    (StoredConfig::default(), Some(format!(
        "设置文件 config.json 读取失败（{reason}），也没有可用的备份，当前使用默认设置。请到设置中重新填写。原文件保留为 config.damaged.json。"
    )))
}

fn load_json<T: serde::de::DeserializeOwned>(path: &PathBuf) -> Option<T> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn default_initial_state(cfg: &StoredConfig) -> PersistedState {
    let now = Utc::now().to_rfc3339();
    let repo = cfg.tools.default_repo_root.clone();

    let routines = vec![
        RoutineItem {
            id: "rt-repo-health".into(),
            name: "晨间仓库健康巡检".into(),
            description:
                "通过 DSH 桌面端检查默认工作区 git 状态、未提交变更与分支整洁度并汇报摘要。".into(),
            cron: "0 9 * * 1-5".into(),
            cron_label: "工作日 09:00".into(),
            worker: WorkerKind::Dsh,
            repo_root: repo.clone(),
            enabled: true,
            running: false,
            last_status: "idle".into(),
            last_run_at: None,
            last_summary: "尚未运行，点击「立即执行」可立即在 DSH 桌面端执行检查。".into(),
            next_run_label: "工作日 09:00".into(),
        },
        RoutineItem {
            id: "rt-dsh-session-audit".into(),
            name: "工作区日志与会话状态巡检".into(),
            description:
                "汇总 DSH 桌面端近期工作区异常日志与未完成改动，清理前自动发起高风险审批。".into(),
            cron: "30 18 * * 5".into(),
            cron_label: "每周五 18:30".into(),
            worker: WorkerKind::Dsh,
            repo_root: repo,
            enabled: false,
            running: false,
            last_status: "idle".into(),
            last_run_at: None,
            last_summary: "当前已暂停，开启后按计划自动巡检。".into(),
            next_run_label: "已暂停".into(),
        },
    ];

    let activities = vec![ActivityEvent {
        id: "act-boot".into(),
        kind: "wecom".into(),
        title: "ChaoBot 本机后端已就绪".into(),
        detail: "127.0.0.1:8787 回环服务与 DSH 桌面端桥接通道已启动，完成配置即可开始协作。".into(),
        session_id: Some("chaobot".into()),
        worker: None,
        timestamp: now,
    }];

    PersistedState {
        master_scopes: HashMap::new(),
        focus: HashMap::new(),
        active_turns: HashMap::new(),
        wecom_receipts: Default::default(),
        task_counter: 101,
        tasks: Vec::new(),
        messages: HashMap::new(),
        approvals: HashMap::new(),
        routines,
        activities,
        daemon_logs: Vec::new(),
    }
}
