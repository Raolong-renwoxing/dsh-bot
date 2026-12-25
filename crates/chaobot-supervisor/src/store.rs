use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

use crate::types::{ApprovalAuditRecord, TaskStatus, TaskTurnLog, WorkerKind, WorkerTask};

/// Durable SQLite store for worker tasks, native session IDs, active focus, and approval audit logs.
pub struct SupervisorStore {
    conn: Mutex<Connection>,
}

impl SupervisorStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create db dir {}", parent.display()))?;
        }
        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open sqlite db {}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;

             CREATE TABLE IF NOT EXISTS tasks (
                 id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 worker TEXT NOT NULL,
                 project_name TEXT NOT NULL,
                 repo_root TEXT NOT NULL,
                 working_dir TEXT NOT NULL,
                 worktree_path TEXT,
                 branch_name TEXT,
                 native_session_id TEXT,
                 status TEXT NOT NULL,
                 last_prompt TEXT NOT NULL,
                 last_output_preview TEXT NOT NULL DEFAULT '',
                 diff_summary TEXT,
                 error_message TEXT,
                 notify_channel TEXT,
                 notify_recipient TEXT,
                 stall_notified INTEGER NOT NULL DEFAULT 0,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 last_activity_at TEXT NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_tasks_updated_at ON tasks(updated_at DESC);
             CREATE INDEX IF NOT EXISTS idx_tasks_status ON tasks(status);

             CREATE TABLE IF NOT EXISTS task_turns (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
                 role TEXT NOT NULL,
                 content TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_task_turns_task_id ON task_turns(task_id, id DESC);

             CREATE TABLE IF NOT EXISTS supervisor_state (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS approval_audit (
                 id TEXT PRIMARY KEY,
                 task_id TEXT,
                 action_kind TEXT NOT NULL,
                 command_preview TEXT NOT NULL,
                 reason TEXT NOT NULL,
                 decision TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn insert_task(&self, task: &WorkerTask) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO tasks (
                id, title, worker, project_name, repo_root, working_dir,
                worktree_path, branch_name, native_session_id, status,
                last_prompt, last_output_preview, diff_summary, error_message,
                notify_channel, notify_recipient, stall_notified,
                created_at, updated_at, last_activity_at
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
            params![
                task.id,
                task.title,
                task.worker.as_str(),
                task.project_name,
                task.repo_root,
                task.working_dir,
                task.worktree_path,
                task.branch_name,
                task.native_session_id,
                task.status.as_str(),
                task.last_prompt,
                task.last_output_preview,
                task.diff_summary,
                task.error_message,
                task.notify_channel,
                task.notify_recipient,
                i32::from(task.stall_notified),
                task.created_at.to_rfc3339(),
                task.updated_at.to_rfc3339(),
                task.last_activity_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn update_task(&self, task: &WorkerTask) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE tasks SET
                title = ?2,
                working_dir = ?3,
                worktree_path = ?4,
                branch_name = ?5,
                native_session_id = ?6,
                status = ?7,
                last_prompt = ?8,
                last_output_preview = ?9,
                diff_summary = ?10,
                error_message = ?11,
                notify_channel = ?12,
                notify_recipient = ?13,
                stall_notified = ?14,
                updated_at = ?15,
                last_activity_at = ?16
             WHERE id = ?1",
            params![
                task.id,
                task.title,
                task.working_dir,
                task.worktree_path,
                task.branch_name,
                task.native_session_id,
                task.status.as_str(),
                task.last_prompt,
                task.last_output_preview,
                task.diff_summary,
                task.error_message,
                task.notify_channel,
                task.notify_recipient,
                i32::from(task.stall_notified),
                task.updated_at.to_rfc3339(),
                task.last_activity_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_task(&self, task_id: &str) -> Result<Option<WorkerTask>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, worker, project_name, repo_root, working_dir,
                    worktree_path, branch_name, native_session_id, status,
                    last_prompt, last_output_preview, diff_summary, error_message,
                    notify_channel, notify_recipient, stall_notified,
                    created_at, updated_at, last_activity_at
             FROM tasks WHERE id = ?1",
        )?;
        stmt.query_row(params![task_id], row_to_task).optional().map_err(Into::into)
    }

    /// Resolve a task by exact ID, ID prefix, worker name (most recent), or title/project substring.
    pub fn resolve_task(&self, selector: &str) -> Result<Option<WorkerTask>> {
        let query = selector.trim();
        if query.is_empty() {
            return Ok(None);
        }
        if let Some(exact) = self.get_task(query)? {
            return Ok(Some(exact));
        }

        let all = self.list_tasks(100)?;
        let lower = query.to_ascii_lowercase();

        // 1. Prefix match on task ID
        if let Some(t) = all.iter().find(|t| t.id.to_ascii_lowercase().starts_with(&lower)) {
            return Ok(Some(t.clone()));
        }
        // 2. Worker alias (returns most recently updated task for that worker)
        if let Some(worker) = WorkerKind::parse_loose(&lower) {
            if let Some(t) = all.iter().find(|t| t.worker == worker) {
                return Ok(Some(t.clone()));
            }
        }
        // 3. Substring match on title, branch, or project name
        if let Some(t) = all.iter().find(|t| {
            t.title.to_ascii_lowercase().contains(&lower)
                || t.project_name.to_ascii_lowercase().contains(&lower)
                || t.branch_name
                    .as_deref()
                    .is_some_and(|b| b.to_ascii_lowercase().contains(&lower))
        }) {
            return Ok(Some(t.clone()));
        }

        Ok(None)
    }

    pub fn list_tasks(&self, limit: usize) -> Result<Vec<WorkerTask>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, worker, project_name, repo_root, working_dir,
                    worktree_path, branch_name, native_session_id, status,
                    last_prompt, last_output_preview, diff_summary, error_message,
                    notify_channel, notify_recipient, stall_notified,
                    created_at, updated_at, last_activity_at
             FROM tasks ORDER BY updated_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], row_to_task)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn append_turn(&self, task_id: &str, role: &str, content: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO task_turns (task_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![task_id, role, content, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_turns(&self, task_id: &str, limit: usize) -> Result<Vec<TaskTurnLog>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, task_id, role, content, created_at
             FROM task_turns WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![task_id, limit as i64], |r| {
            let ts: String = r.get(4)?;
            Ok(TaskTurnLog {
                id: r.get(0)?,
                task_id: r.get(1)?,
                role: r.get(2)?,
                content: r.get(3)?,
                created_at: parse_dt(&ts),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    pub fn get_state(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT value FROM supervisor_state WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn set_state(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO supervisor_state (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_active_task_id(&self) -> Result<Option<String>> {
        self.get_state("active_task_id")
    }

    pub fn set_active_task_id(&self, task_id: &str) -> Result<()> {
        self.set_state("active_task_id", task_id)
    }

    /// On process restart, mark any previously `running` tasks as `paused` so the user
    /// knows they can resume them cleanly with their persisted `native_session_id`.
    pub fn mark_orphaned_running_as_paused(&self) -> Result<usize> {
        let conn = self.conn.lock();
        let now = Utc::now().to_rfc3339();
        let count = conn.execute(
            "UPDATE tasks
             SET status = 'paused',
                 error_message = COALESCE(error_message, '服务重启，原后台任务已暂停，可直接继续会话'),
                 updated_at = ?1
             WHERE status IN ('running', 'queued', 'waiting_approval')",
            params![now],
        )?;
        Ok(count)
    }

    pub fn record_approval_audit(&self, record: &ApprovalAuditRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO approval_audit (id, task_id, action_kind, command_preview, reason, decision, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                record.id,
                record.task_id,
                record.action_kind,
                record.command_preview,
                record.reason,
                record.decision,
                record.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn next_short_task_id(&self) -> Result<String> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?;
        Ok(format!("t-{:03}", count + 1))
    }
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkerTask> {
    let worker_raw: String = row.get(2)?;
    let status_raw: String = row.get(9)?;
    let stall_int: i32 = row.get(16)?;
    let created_raw: String = row.get(17)?;
    let updated_raw: String = row.get(18)?;
    let activity_raw: String = row.get(19)?;

    Ok(WorkerTask {
        id: row.get(0)?,
        title: row.get(1)?,
        worker: WorkerKind::parse_loose(&worker_raw).unwrap_or(WorkerKind::Claude),
        project_name: row.get(3)?,
        repo_root: row.get(4)?,
        working_dir: row.get(5)?,
        worktree_path: row.get(6)?,
        branch_name: row.get(7)?,
        native_session_id: row.get(8)?,
        status: TaskStatus::parse_str(&status_raw),
        last_prompt: row.get(10)?,
        last_output_preview: row.get(11)?,
        diff_summary: row.get(12)?,
        error_message: row.get(13)?,
        notify_channel: row.get(14)?,
        notify_recipient: row.get(15)?,
        stall_notified: stall_int != 0,
        created_at: parse_dt(&created_raw),
        updated_at: parse_dt(&updated_raw),
        last_activity_at: parse_dt(&activity_raw),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_task(id: &str, title: &str, worker: WorkerKind) -> WorkerTask {
        let now = Utc::now();
        WorkerTask {
            id: id.into(),
            title: title.into(),
            worker,
            project_name: "demo-repo".into(),
            repo_root: "/tmp/demo".into(),
            working_dir: "/tmp/demo".into(),
            worktree_path: None,
            branch_name: Some(format!("chaobot/{id}")),
            native_session_id: Some(format!("sess-{id}")),
            status: TaskStatus::Running,
            last_prompt: "fix login".into(),
            last_output_preview: "working".into(),
            diff_summary: None,
            error_message: None,
            notify_channel: Some("wecom_ws".into()),
            notify_recipient: Some("user--owner".into()),
            stall_notified: false,
            created_at: now,
            updated_at: now,
            last_activity_at: now,
        }
    }

    #[test]
    fn crud_resolve_and_restart_recovery() {
        let dir = TempDir::new().unwrap();
        let store = SupervisorStore::open(&dir.path().join("sup.db")).unwrap();

        let t1 = sample_task("t-001", "修复登录态超时", WorkerKind::Codex);
        let t2 = sample_task("t-002", "重构内存缓存", WorkerKind::Claude);
        store.insert_task(&t1).unwrap();
        store.insert_task(&t2).unwrap();
        store.set_active_task_id("t-002").unwrap();

        assert_eq!(store.get_active_task_id().unwrap().as_deref(), Some("t-002"));
        assert_eq!(store.resolve_task("codex").unwrap().unwrap().id, "t-001");
        assert_eq!(store.resolve_task("登录").unwrap().unwrap().id, "t-001");
        assert_eq!(store.resolve_task("t-002").unwrap().unwrap().id, "t-002");

        let paused = store.mark_orphaned_running_as_paused().unwrap();
        assert_eq!(paused, 2);
        assert_eq!(
            store.get_task("t-001").unwrap().unwrap().status,
            TaskStatus::Paused
        );
    }
}
