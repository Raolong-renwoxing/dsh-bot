use crate::backend::models::{
    ActivityEvent, ApprovalRequest, BootstrapResponse, ChatMessage, HealthServiceItem,
    HealthSnapshot, PersistedState, RoutineItem, StoredConfig, ToolScanItem, WorkerKind,
    WorkerTask, WsServerEvent,
};
use crate::backend::tools::scan_all_tools;
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, RwLock};

pub struct BackendState {
    pub data_dir: PathBuf,
    pub started_at: Instant,
    pub config: RwLock<StoredConfig>,
    pub state: RwLock<PersistedState>,
    pub tool_scans: RwLock<Vec<ToolScanItem>>,
    pub model_latency_ms: RwLock<Option<u64>>,
    pub wecom_latency_ms: RwLock<Option<u64>>,
    pub events_tx: broadcast::Sender<WsServerEvent>,
}

impl BackendState {
    pub async fn init() -> Arc<Self> {
        let data_dir = resolve_data_dir();
        let _ = std::fs::create_dir_all(&data_dir);

        let cfg = load_json::<StoredConfig>(&data_dir.join("config.json")).unwrap_or_default();
        let persisted = load_json::<PersistedState>(&data_dir.join("state.json"))
            .unwrap_or_else(|| default_initial_state(&cfg));

        let scans = scan_all_tools(&cfg).await;
        let (events_tx, _) = broadcast::channel(128);

        let app = Arc::new(Self {
            data_dir,
            started_at: Instant::now(),
            config: RwLock::new(cfg),
            state: RwLock::new(persisted),
            tool_scans: RwLock::new(scans),
            model_latency_ms: RwLock::new(None),
            wecom_latency_ms: RwLock::new(None),
            events_tx,
        });

        app.push_log("INFO chaobot::backend — 本机回环服务已启动 (127.0.0.1:8787)")
            .await;
        app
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

        *self.config.write().await = next;
        self.push_log("INFO chaobot::config — 配置已通过探活并原子热生效")
            .await;
        Ok(())
    }

    pub async fn persist_state(&self) {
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
        let scans = self.tool_scans.read().await.clone();
        let model_lat = *self.model_latency_ms.read().await;
        let wecom_lat = *self.wecom_latency_ms.read().await;

        let mut services = vec![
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
                } else if cfg.wecom.secret.trim().is_empty() || cfg.wecom.corp_id.trim().is_empty() {
                    "warning".into()
                } else {
                    "online".into()
                },
                latency_ms: wecom_lat,
                detail: if !cfg.wecom.enabled {
                    "未启用（仅桌面端使用）".into()
                } else if cfg.wecom.secret.trim().is_empty() {
                    "已开启企微但尚未补全 Secret".into()
                } else {
                    format!("已绑定 {} · 私聊通道就绪", cfg.wecom.allowed_user_id)
                },
                fix_tab: Some("wecom".into()),
            },
        ];

        for item in scans {
            let id = match item.worker {
                WorkerKind::Claude => "claude",
                WorkerKind::Codex => "codex",
                WorkerKind::Dsh => "dsh",
            };
            let state = if !item.installed || !item.logged_in {
                "warning"
            } else {
                "online"
            };
            let detail = item.hint.unwrap_or_else(|| {
                format!(
                    "{} · 已就绪",
                    item.version.unwrap_or_else(|| "已安装".to_string())
                )
            });
            services.push(HealthServiceItem {
                id: id.into(),
                label: item.worker.display_name().into(),
                state: state.into(),
                latency_ms: item.latency_ms,
                detail,
                fix_tab: Some("tools".into()),
            });
        }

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
        let st = self.state.read().await.clone();

        BootstrapResponse {
            health,
            config,
            tool_scans,
            tasks: st.tasks,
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

fn resolve_data_dir() -> PathBuf {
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
            description: "检查默认工作区 git 状态、未提交变更与分支整洁度并汇报摘要。".into(),
            cron: "0 9 * * 1-5".into(),
            cron_label: "工作日 09:00".into(),
            worker: WorkerKind::Claude,
            repo_root: repo.clone(),
            enabled: true,
            running: false,
            last_status: "idle".into(),
            last_run_at: None,
            last_summary: "尚未运行，点击「立即执行」可立即在本机仓库执行检查。".into(),
            next_run_label: "工作日 09:00".into(),
        },
        RoutineItem {
            id: "rt-worktree-check".into(),
            name: "闲置 Git Worktree 扫描".into(),
            description: "列出长期未使用的隔离工作区目录，清理前自动发起高风险审批。".into(),
            cron: "30 18 * * 5".into(),
            cron_label: "每周五 18:30".into(),
            worker: WorkerKind::Codex,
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
        detail: "127.0.0.1:8787 回环服务已启动，点击左下角齿轮完成模型与工具配置即可派单。".into(),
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
