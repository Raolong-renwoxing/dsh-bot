use crate::backend::dsh_bridge::{
    read_dsh_bridge_file_config, DshBridgeEvent, DshBridgeStatus, DshDesktopBridge,
};
use crate::backend::models::{
    ActivityEvent, ApprovalRequest, BootstrapResponse, ChatMessage, HealthServiceItem,
    HealthSnapshot, PersistedState, RoutineItem, StoredConfig, ToolScanItem, WorkerKind,
    TaskStatus, WorkerTask, WsServerEvent,
};
use crate::backend::tools::scan_dsh_desktop_tool;
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, RwLock};
use zeroclaw_memory::SqliteMemory;
use zeroclaw_session::SessionStore;

pub struct BackendState {
    pub data_dir: PathBuf,
    pub started_at: Instant,
    pub config: RwLock<StoredConfig>,
    pub state: RwLock<PersistedState>,
    pub memory: SqliteMemory,
    pub session_store: SessionStore,
    pub tool_scans: RwLock<Vec<ToolScanItem>>,
    pub dsh_bridge: Arc<DshDesktopBridge>,
    pub model_latency_ms: RwLock<Option<u64>>,
    pub wecom_changed: tokio::sync::Notify,
    persist_lock: tokio::sync::Mutex<()>,
    pub wecom_latency_ms: RwLock<Option<u64>>,
    pub events_tx: broadcast::Sender<WsServerEvent>,
}

impl BackendState {
    pub async fn init() -> Arc<Self> {
        Self::init_at(resolve_data_dir()).await
    }

    pub(super) async fn init_at(data_dir: PathBuf) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&data_dir);

        let mut cfg = load_json::<StoredConfig>(&data_dir.join("config.json")).unwrap_or_default();
        cfg.tools.default_worker = WorkerKind::Dsh;
        if cfg.tools.dsh_bridge_port == 0 {
            let (port, token) = read_dsh_bridge_file_config();
            cfg.tools.dsh_bridge_port = port;
            if cfg.tools.dsh_bridge_token.trim().is_empty() {
                cfg.tools.dsh_bridge_token = token;
            }
        }

        let mut persisted = load_json::<PersistedState>(&data_dir.join("state.json"))
            .unwrap_or_else(|| default_initial_state(&cfg));
        for task in &mut persisted.tasks {
            if task.status == TaskStatus::WaitingInput {
                task.status = TaskStatus::Failed;
                task.last_output_preview = "连接已重启，请到 DSH 桌面端核对原问题与执行结果。".into();
                task.error_message = Some(task.last_output_preview.clone());
            }
        }

        let memory = SqliteMemory::open(&data_dir.join("memory").join("brain.db"))
            .or_else(|_| SqliteMemory::open_in_memory())
            .expect("open trimmed zeroclaw SqliteMemory");
        let session_store = SessionStore::open(&data_dir.join("sessions.db"))
            .or_else(|_| SessionStore::open_in_memory())
            .expect("open trimmed zeroclaw SessionStore");

        // Idempotently backfill persisted chat messages into the ZeroClaw SQLite FTS5 session store.
        for (sid, msgs) in &persisted.messages {
            for m in msgs {
                if m.role == "user" || m.role == "assistant" {
                    let clean = if m.role == "assistant" {
                        zeroclaw_api::strip_think_tags(&m.content)
                    } else {
                        m.content.clone()
                    };
                    let _ = session_store.append(
                        &m.id,
                        sid,
                        &m.role,
                        &clean,
                        m.source.as_deref(),
                        &m.created_at,
                    );
                }
            }
        }

        let dsh_bridge = DshDesktopBridge::new();
        let scans = scan_dsh_desktop_tool(&dsh_bridge, &cfg).await;
        let (events_tx, _) = broadcast::channel(128);

        let app = Arc::new(Self {
            data_dir,
            started_at: Instant::now(),
            config: RwLock::new(cfg),
            state: RwLock::new(persisted),
            memory,
            session_store,
            tool_scans: RwLock::new(scans),
            dsh_bridge,
            model_latency_ms: RwLock::new(None),
            wecom_changed: Default::default(),
            persist_lock: Default::default(),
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
                        let Some(watcher) = weak_app.upgrade() else { break };
                        watcher
                            .push_log(format!(
                                "INFO chaobot::dsh_bridge — DSH 桌面端桥接插件已连入 (client={client_id}, home={host_home})"
                            ))
                            .await;
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Ok(DshBridgeEvent::Disconnected { reason }) => {
                        let Some(watcher) = weak_app.upgrade() else { break };
                        watcher
                            .push_log(format!(
                                "WARN chaobot::dsh_bridge — DSH 桌面端桥接断开：{reason}"
                            ))
                            .await;
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Ok(DshBridgeEvent::WorkspacesChanged) => {
                        let Some(watcher) = weak_app.upgrade() else { break };
                        watcher.refresh_dsh_status_and_broadcast().await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    _ => {}
                }
            }
        });

        app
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

        if cfg_path.exists() {
            let _ = tokio::fs::copy(&cfg_path, &backup_path).await;
        }

        let serialized = serde_json::to_string_pretty(&next)
            .map_err(|e| format!("序列化配置失败：{e}"))?;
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

    pub async fn persist_state(&self) {
        let _guard = self.persist_lock.lock().await;
        let snapshot = self.state.read().await.clone();
        if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
            let tmp = self.data_dir.join("state.tmp.json");
            if tokio::fs::write(&tmp, json).await.is_ok() {
                let _ = tokio::fs::rename(&tmp, self.state_path()).await;
            }
        }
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
        if msg.role == "user" || msg.role == "assistant" {
            let clean = if msg.role == "assistant" {
                zeroclaw_api::strip_think_tags(&msg.content)
            } else {
                msg.content.clone()
            };
            let _ = self.session_store.append(
                &msg.id,
                &msg.session_id,
                &msg.role,
                &clean,
                msg.source.as_deref(),
                &msg.created_at,
            );
        }
        {
            let mut st = self.state.write().await;
            st.messages
                .entry(msg.session_id.clone())
                .or_default()
                .push(msg.clone());
        }
        self.persist_state().await;
        let _ = self.events_tx.send(WsServerEvent::MessageAdded { message: msg });
    }

    pub async fn update_dsh_progress(&self, task_id: &str, session: &str, status: TaskStatus) {
        let task = {
            let mut state = self.state.write().await;
            let Some(task) = state.tasks.iter_mut().find(|t| t.id == task_id) else { return };
            if !matches!(task.status, TaskStatus::Running | TaskStatus::WaitingApproval | TaskStatus::WaitingInput) {
                return;
            }
            task.native_session_id = Some(session.to_owned());
            task.status = status;
            task.last_output_preview = match status {
                TaskStatus::WaitingApproval => "请在 DSH 桌面端处理审批",
                TaskStatus::WaitingInput => "等待回答，可在 DSH 桌面端查看问题",
                _ => "DSH 执行中",
            }.into();
            task.updated_at = Utc::now().to_rfc3339();
            task.clone()
        };
        self.persist_state().await;
        let _ = self.events_tx.send(WsServerEvent::TaskUpdated { task });
    }

    pub async fn upsert_task(&self, task: WorkerTask) {
        {
            let mut st = self.state.write().await;
            if let Some(slot) = st.tasks.iter_mut().find(|t| t.id == task.id) {
                *slot = task.clone();
            } else {
                st.tasks.insert(0, task.clone());
            }
        }
        self.persist_state().await;
        let _ = self.events_tx.send(WsServerEvent::TaskUpdated { task });
    }

    pub async fn add_activity(&self, act: ActivityEvent) {
        {
            let mut st = self.state.write().await;
            st.activities.insert(0, act.clone());
            st.activities.truncate(80);
        }
        self.persist_state().await;
        let _ = self.events_tx.send(WsServerEvent::ActivityAdded { activity: act });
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
                state: "online".into(),
                latency_ms: Some(1),
                detail: "127.0.0.1:8787 回环服务运行中".into(),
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

    pub async fn bootstrap_snapshot(&self) -> BootstrapResponse {
        let health = self.build_health().await;
        let config = self.config.read().await.to_masked();
        let tool_scans = self.tool_scans.read().await.clone();
        let dsh_bridge = self.build_dsh_bridge_status().await;
        let st = self.state.read().await.clone();

        BootstrapResponse {
            health,
            config,
            tool_scans,
            dsh_bridge,
            tasks: st.tasks.into_iter().filter(|task| task.worker == WorkerKind::Dsh).collect(),
            messages: st.messages,
            approvals: st.approvals,
            routines: st.routines,
            activities: st.activities,
            daemon_logs: st.daemon_logs,
        }
    }

    pub async fn insert_approval(&self, apr: ApprovalRequest) {
        {
            let mut st = self.state.write().await;
            st.approvals.insert(apr.id.clone(), apr.clone());
        }
        self.persist_state().await;
        let _ = self
            .events_tx
            .send(WsServerEvent::ApprovalRequested { approval: apr });
    }
}

pub(super) fn resolve_data_dir() -> PathBuf {
    if let Some(proj) = directories::ProjectDirs::from("dev", "chaobot", "ChaoBot") {
        return proj.data_local_dir().to_path_buf();
    }
    if let Some(base) = directories::BaseDirs::new() {
        return base.home_dir().join(".chaobot");
    }
    PathBuf::from(".chaobot")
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
            description: "通过 DSH 桌面端检查默认工作区 git 状态、未提交变更与分支整洁度并汇报摘要。"
                .into(),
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
            description: "汇总 DSH 桌面端近期工作区异常日志与未完成改动，清理前自动发起高风险审批。"
                .into(),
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
        detail: "127.0.0.1:8787 回环服务与 DSH 桌面端桥接通道已启动，完成配置即可开始协作。"
            .into(),
        session_id: Some("chaobot".into()),
        worker: None,
        timestamp: now,
    }];

    PersistedState {
        task_counter: 101,
        tasks: Vec::new(),
        messages: HashMap::new(),
        approvals: HashMap::new(),
        routines,
        activities,
        daemon_logs: Vec::new(),
    }
}
