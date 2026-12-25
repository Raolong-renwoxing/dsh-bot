use async_trait::async_trait;
use chaobot_supervisor::{SharedChannelMap, SupervisorManager, WorkerKind};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::Arc;
use tempfile::TempDir;
use zeroclaw_api::attribution::{Attributable, ChannelKind, Role};
use zeroclaw_api::channel::{
    AttributedApprovalResponse, Channel, ChannelApprovalRequest, ChannelApprovalResponse,
    ChannelMessage, SendMessage,
};
use zeroclaw_api::memory_traits::{Memory, MemoryCategory, MemoryEntry};

struct MockWeComChannel {
    sent_messages: Arc<Mutex<Vec<(String, String)>>>,
    approval_decision: Arc<Mutex<ChannelApprovalResponse>>,
}

impl Attributable for MockWeComChannel {
    fn role(&self) -> Role {
        Role::Channel(ChannelKind::WeComWs)
    }

    fn alias(&self) -> &str {
        "default"
    }
}

#[async_trait]
impl Channel for MockWeComChannel {
    fn name(&self) -> &str {
        "wecom_ws"
    }

    async fn send(&self, message: &SendMessage) -> anyhow::Result<()> {
        self.sent_messages
            .lock()
            .push((message.recipient.clone(), message.content.clone()));
        Ok(())
    }

    async fn listen(&self, _tx: tokio::sync::mpsc::Sender<ChannelMessage>) -> anyhow::Result<()> {
        Ok(())
    }

    async fn request_approval_attributed(
        &self,
        recipient: &str,
        request: &ChannelApprovalRequest,
    ) -> anyhow::Result<Option<AttributedApprovalResponse>> {
        self.sent_messages
            .lock()
            .push((recipient.to_string(), request.arguments_summary.clone()));
        let decision = self.approval_decision.lock().clone();
        Ok(Some(AttributedApprovalResponse::operator(decision)))
    }
}

struct MockMemory {
    records: Arc<Mutex<Vec<(String, String)>>>,
}

impl Attributable for MockMemory {
    fn role(&self) -> Role {
        Role::Memory(zeroclaw_api::attribution::MemoryKind::Sqlite)
    }

    fn alias(&self) -> &str {
        "mock"
    }
}

#[async_trait]
impl Memory for MockMemory {
    fn name(&self) -> &str {
        "mock"
    }

    async fn store(
        &self,
        key: &str,
        content: &str,
        _category: MemoryCategory,
        _session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        self.records
            .lock()
            .push((key.to_string(), content.to_string()));
        Ok(())
    }

    async fn store_with_agent(
        &self,
        key: &str,
        content: &str,
        category: MemoryCategory,
        session_id: Option<&str>,
        _agent_alias: Option<&str>,
        _importance: Option<f64>,
        _namespace: Option<&str>,
    ) -> anyhow::Result<()> {
        self.store(key, content, category, session_id).await
    }

    async fn recall(
        &self,
        _query: &str,
        _limit: usize,
        _session_id: Option<&str>,
        _since: Option<&str>,
        _until: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        Ok(Vec::new())
    }

    async fn recall_for_agents(
        &self,
        _agent_aliases: &[&str],
        _query: &str,
        _limit: usize,
        _session_id: Option<&str>,
        _since: Option<&str>,
        _until: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        Ok(Vec::new())
    }

    async fn get(&self, _key: &str) -> anyhow::Result<Option<MemoryEntry>> {
        Ok(None)
    }

    async fn list(
        &self,
        _category: Option<&MemoryCategory>,
        _session_id: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryEntry>> {
        Ok(Vec::new())
    }

    async fn forget(&self, _key: &str) -> anyhow::Result<bool> {
        Ok(false)
    }

    async fn forget_for_agent(&self, _agent_alias: &str, _key: &str) -> anyhow::Result<bool> {
        Ok(false)
    }

    async fn count(&self) -> anyhow::Result<usize> {
        Ok(self.records.lock().len())
    }

    async fn health_check(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn high_risk_gate_blocks_on_deny_and_executes_on_approve() {
    let dir = TempDir::new().unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let decision = Arc::new(Mutex::new(ChannelApprovalResponse::Deny));

    let channel: Arc<dyn Channel> = Arc::new(MockWeComChannel {
        sent_messages: Arc::clone(&sent),
        approval_decision: Arc::clone(&decision),
    });
    let channels: SharedChannelMap = Arc::new(RwLock::new(HashMap::from([(
        "wecom_ws".to_string(),
        channel,
    )])));
    let mem_records = Arc::new(Mutex::new(Vec::new()));
    let memory: Arc<dyn Memory> = Arc::new(MockMemory {
        records: Arc::clone(&mem_records),
    });

    let mgr = SupervisorManager::new(dir.path(), channels, Some(memory)).unwrap();

    // 1. Denied high-risk command must NOT execute
    let marker = dir.path().join("should_not_exist.txt");
    let deny_out = mgr
        .execute_high_risk_action(
            "delete_files",
            Some(dir.path()),
            &format!("echo created > {}", marker.display()),
            Some("测试拒绝拦截"),
            None,
        )
        .await
        .unwrap();
    assert!(deny_out.contains("已取消"));
    assert!(!marker.exists());
    assert_eq!(sent.lock().len(), 1);
    assert!(sent.lock()[0].1.contains("高风险操作审批"));

    // 2. Approved high-risk command executes cleanly
    *decision.lock() = ChannelApprovalResponse::Approve;
    let ok_out = mgr
        .execute_high_risk_action(
            "git_push",
            Some(dir.path()),
            "echo approved-ok",
            Some("测试批准放行"),
            None,
        )
        .await
        .unwrap();
    assert!(ok_out.contains("审批通过"));
    assert!(ok_out.contains("approved-ok"));
}

#[tokio::test]
async fn overview_and_switch_work_with_persisted_tasks() {
    let dir = TempDir::new().unwrap();
    let channels: SharedChannelMap = Arc::new(RwLock::new(HashMap::new()));
    let mgr = SupervisorManager::new(dir.path(), channels, None).unwrap();

    let now = chrono::Utc::now();
    mgr.store
        .insert_task(&chaobot_supervisor::WorkerTask {
            id: "t-001".into(),
            title: "修复企微断线重连".into(),
            worker: WorkerKind::Dsh,
            project_name: "dsh-bot".into(),
            repo_root: dir.path().to_string_lossy().to_string(),
            working_dir: dir.path().to_string_lossy().to_string(),
            worktree_path: None,
            branch_name: Some("chaobot/t-001".into()),
            native_session_id: Some("dsh-sess-1".into()),
            status: chaobot_supervisor::TaskStatus::Completed,
            last_prompt: "fix reconnect".into(),
            last_output_preview: "已完成重连修复".into(),
            diff_summary: None,
            error_message: None,
            notify_channel: Some("wecom_ws".into()),
            notify_recipient: Some("user--owner".into()),
            stall_notified: false,
            created_at: now,
            updated_at: now,
            last_activity_at: now,
        })
        .unwrap();

    let switched = mgr.switch_session("dsh").unwrap();
    assert_eq!(switched.id, "t-001");

    let overview = mgr.format_sessions_overview(10).unwrap();
    assert!(overview.contains("👉 **`t-001`**"));
    assert!(overview.contains("修复企微断线重连"));
    assert!(overview.contains("chaobot/t-001"));
}
