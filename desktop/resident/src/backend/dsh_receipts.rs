//! DSH owns execution and retry. The reconnect worker only reads the original
//! host's durable journal. It has no prompt, approval or cancellation path.
use super::{
    dsh_bridge::{activity, same_path, Connection, DshDesktopBridge, DshTurnOutcome},
    models::{DshReceipt, TaskStatus, WorkerKind, WorkerTask, WsServerEvent},
    server::finish_worker,
    state::BackendState,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

#[path = "dsh_history.rs"]
mod history;

impl WorkerTask {
    pub(super) fn can_reconcile(&self) -> bool {
        self.active()
            && !self.archived
            && !self.needs_review
            && self.worker == WorkerKind::Dsh
            && !self.attempt_id.is_empty()
            && !self.attempt_id.starts_with("apr-")
            && self.dsh_receipt.as_ref().is_some_and(|r| {
                r.proof.is_none()
                    && !r.host_home.trim().is_empty()
                    && !r.session_id.is_empty()
                    && self.native_session_id.as_ref() == Some(&r.session_id)
                    && r.request_id == format!("chaobot-{}", self.attempt_id)
            })
    }

    pub(super) fn reconciling(&self) -> bool {
        self.dsh_receipt.as_ref().is_some_and(|r| r.reconciling)
    }

    pub(super) fn mark_reconciling(&mut self) {
        if let Some(r) = &mut self.dsh_receipt {
            r.reconciling = true;
            r.bridge_generation = None;
        }
        self.status = TaskStatus::Running;
        self.last_output_preview = "等待连接 DSH，自动核对原请求。未重发指令。".into();
    }
}

impl BackendState {
    pub(super) async fn prepare_dsh_request(
        &self,
        id: &str,
        attempt: &str,
        session: &str,
        connection: &Connection,
        request: &str,
    ) -> Result<(), String> {
        self.commit(|state, events| {
            state.check_session(Some(session), id)?;
            let task = state.current_attempt(id, attempt)?;
            if task.native_session_id.as_deref() != Some(session)
                || task.dsh_receipt.is_some()
                || connection.home.trim().is_empty()
                || request != format!("chaobot-{attempt}")
            {
                return Err("本轮 DSH 请求已提交或会话已更换。".into());
            }
            task.dsh_receipt = Some(DshReceipt {
                session_id: session.into(),
                request_id: request.into(),
                host_home: connection.home.clone(),
                submitted_at_ms: Utc::now().timestamp_millis(),
                bridge_generation: Some(connection.id),
                accepted: false,
                started: false,
                reconciling: false,
                proof: None,
            });
            task.last_output_preview = task.display_state().next_step.into();
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            Ok(())
        })
        .await
    }

    pub(super) async fn acknowledge_dsh_request(
        &self,
        id: &str,
        attempt: &str,
        accepted: bool,
    ) -> Result<(), String> {
        self.commit(|state, events| {
            let task = state.current_attempt(id, attempt)?;
            if accepted {
                task.dsh_receipt.as_mut().ok_or("缺少派单记录")?.accepted = true;
                task.last_output_preview = task.display_state().next_step.into();
            } else {
                // Legacy bridges only support tracking the live stream.
                task.dsh_receipt = None;
                task.last_output_preview = "旧版 DSH 桥接未提供受理回执，正在等待结果。".into();
            }
            events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            Ok(())
        })
        .await
    }

    pub(super) async fn mark_dsh_started(
        &self, id: &str, attempt: &str, request: &str,
    ) -> Result<(), String> {
        self.commit(|state, events| {
            let task = state.current_attempt(id, attempt)?;
            let receipt = task.dsh_receipt.as_mut()
                .filter(|r| r.request_id == request && r.accepted && !r.reconciling)
                .ok_or("执行事件与受理回执不符")?;
            if !receipt.started {
                receipt.started = true;
                task.last_output_preview = task.display_state().next_step.into();
                task.updated_at = Utc::now().to_rfc3339();
                events.push(WsServerEvent::TaskUpdated { task: task.clone() });
            }
            Ok(())
        }).await
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Sample {
    cursor: i64,
    active: bool,
    running: bool,
    queue: Value,
    pending_input: Vec<String>,
}

impl Sample {
    fn pending(&self) -> Option<TaskStatus> {
        if self.pending_input.iter().any(|k| k == "approval") {
            Some(TaskStatus::WaitingApproval)
        } else if !self.pending_input.is_empty() {
            Some(TaskStatus::WaitingInput)
        } else if self.running {
            Some(TaskStatus::Running)
        } else if self.queue.as_array().is_some_and(|q| !q.is_empty()) {
            Some(TaskStatus::Queued)
        } else {
            None
        }
    }
}

enum Observation {
    Waiting(TaskStatus, &'static str),
    Incomplete(String),
    Interrupted(u64),
    Review(String),
    Done(DshTurnOutcome, super::models::DshProof),
}

struct Reader<'a> {
    bridge: &'a DshDesktopBridge,
    connection: &'a Connection,
    receipt: &'a DshReceipt,
}

impl Reader<'_> {
    async fn read(&self, endpoint: &str, args: Value) -> Result<Value, String> {
        self.bridge
            .call_bound(self.connection, endpoint, args)
            .await
    }

    async fn sample(&self) -> Result<Sample, String> {
        let value = self
            .read(
                "session/state",
                json!({"request":{"sessionId": self.receipt.session_id}}),
            )
            .await?;
        let state: Sample = serde_json::from_value(value).map_err(|_| "DSH 会话状态格式不兼容")?;
        if state.cursor < -1
            || if state.active {
                !state.queue.is_array()
            } else {
                !state.queue.is_null() || state.running
            }
        {
            return Err("DSH 会话状态不一致".into());
        }
        Ok(state)
    }

    async fn observe(
        &self,
        task: &WorkerTask,
        interrupted: Option<u64>,
    ) -> Result<Observation, String> {
        use Observation::*;
        let state = self.sample().await?;
        if let Some(status) = state.pending() {
            return Ok(Waiting(
                status,
                match status {
                    TaskStatus::WaitingApproval => "原会话有待处理审批，请在 DSH 桌面端核对请求",
                    TaskStatus::WaitingInput => "原会话有待处理问题，请在 DSH 桌面端查看",
                    TaskStatus::Queued => "原会话任务已在 DSH 排队，等待开始执行",
                    _ => "原会话正在执行，等待 DSH 回执",
                },
            ));
        }
        if state.cursor == -1 {
            return Ok(Incomplete("DSH 会话尚无请求记录".into()));
        }
        if interrupted == Some(state.cursor as u64) {
            return Ok(Interrupted(state.cursor as u64));
        }
        let sid = &self.receipt.session_id;
        let sessions = self.read("session/list", json!({"_request":{}})).await?;
        let rows = activity::session_rows(&sessions).ok_or("DSH 会话列表格式不兼容")?;
        let Some(root) = rows.iter().find(|row| {
            row["sessionId"]
                .as_str()
                .or_else(|| row["id"].as_str())
                == Some(sid.as_str())
        }) else {
            return Ok(Incomplete("DSH 会话列表缺少原会话".into()));
        };
        if activity::is_subagent_row(root)
            || !activity::session_cwd(root).is_some_and(|p| same_path(p, &task.working_dir))
        {
            return Ok(Review("DSH 会话工作区或归属不匹配".into()));
        }
        if root["running"].as_bool().ok_or("DSH 缺少运行状态")?
            || activity::has_running_descendants(&sessions, sid)?
        {
            return Ok(Waiting(TaskStatus::Running, "等待 DSH 主任务和子任务结束"));
        }
        let result = self.history(state.cursor as u64, &task.last_prompt).await?;
        // A child wake-up, new prompt or approval may have raced the page reads.
        if self.sample().await? != state {
            return Ok(Waiting(TaskStatus::Running, "DSH 会话有更新，正在重新核对"));
        }
        Ok(result)
    }
}

// One owner per attempt: either its live stream hands off, or startup finds an
// orphan. Repeated hello/ready notifications never create another worker.
pub(super) fn watch(st: &Arc<BackendState>, task: &WorkerTask) {
    tokio::spawn(reconcile(
        Arc::downgrade(st),
        task.id.clone(),
        task.attempt_id.clone(),
    ));
}

async fn reconcile(owner: Weak<BackendState>, id: String, attempt: String) {
    let mut interrupted = None;
    let mut resume_since = None;
    let mut failures = 0;
    let mut incomplete_since = None;
    loop {
        let Some(st) = owner.upgrade() else { return };
        let Some(mut task) = st
            .state
            .read()
            .await
            .tasks
            .iter()
            .find(|t| t.id == id && t.attempt_id == attempt && t.can_reconcile())
            .cloned()
        else {
            return;
        };
        if !task.reconciling() {
            let handoff = st
                .commit(|s, events| {
                    let current = s.current_attempt(&id, &attempt)?;
                    current.mark_reconciling();
                    current.last_output_preview = "正在核对 DSH 原请求".into();
                    events.push(WsServerEvent::TaskUpdated {
                        task: current.clone(),
                    });
                    Ok(current.clone())
                })
                .await;
            match handoff {
                Ok(current) => task = current,
                Err(err) => {
                    st.push_log(format!("WARN chaobot::dsh — {id} 对账交接未写入：{err}"))
                        .await;
                    drop(st);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
        }
        let Some(receipt) = task.dsh_receipt.as_ref() else {
            return;
        };
        let submitted = receipt.submitted_at_ms;
        let bridge = st.dsh_bridge.clone();
        drop(st);
        let connection = bridge.connection().await;
        let disconnected = connection.is_none();
        let observation = match connection.as_ref() {
            None => Ok(Observation::Waiting(
                TaskStatus::Running,
                "等待连接 DSH，自动核对原请求。未重发指令。",
            )),
            Some(key) if !same_path(&key.home, &receipt.host_home) => {
                Ok(Observation::Review("DSH 主目录已更换".into()))
            }
            Some(key) => {
                let result = Reader {
                    bridge: &bridge,
                    connection: key,
                    receipt,
                }
                .observe(&task, interrupted)
                .await;
                if !bridge
                    .connection()
                    .await
                    .is_some_and(|c| c.id == key.id && same_path(&c.home, &key.home))
                {
                    continue;
                }
                result
            }
        };
        let Some(st) = owner.upgrade() else { return };
        // DSH can ask its user whether to resume a cold session. Honour that
        // decision window, but do not leave a disabled Host recovery pending forever.
        let observation = if matches!(observation, Ok(Observation::Interrupted(_))) {
            let limit = st.config.read().await.safety.turn_timeout_secs;
            let limit = if limit == 0 { 1800 } else { limit };
            if resume_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_secs(limit)
            {
                Ok(Observation::Review("DSH 未在等待期内恢复原轮次".into()))
            } else {
                observation
            }
        } else {
            if !disconnected {
                resume_since = None;
            }
            observation
        };
        interrupted = match &observation {
            Ok(Observation::Interrupted(cursor)) => Some(*cursor),
            _ if disconnected => interrupted,
            _ => None,
        };
        if let Err(err) = &observation {
            st.push_log(format!("WARN chaobot::dsh — {id} 读取回执失败：{err}"))
                .await;
        } else {
            failures = 0;
        }
        if !matches!(observation, Ok(Observation::Incomplete(_))) {
            incomplete_since = None;
        }
        let (status, preview) = match observation {
            Ok(Observation::Waiting(status, msg)) => (status, msg),
            Ok(Observation::Interrupted(_)) => (
                TaskStatus::Running,
                "等待 DSH 恢复中断轮次。如桌面端询问是否恢复，请在那里决定。",
            ),
            Ok(Observation::Incomplete(_))
                if incomplete_since.get_or_insert_with(Instant::now).elapsed()
                    < Duration::from_secs(30) =>
            {
                (TaskStatus::Running, "等待 DSH 写入回执或自动恢复中断的轮次")
            }
            Err(_) if failures < 3 => {
                failures += 1;
                (TaskStatus::Running, "暂未读到 DSH 回执，将自动重新核对")
            }
            terminal => {
                let result = match terminal {
                    Ok(Observation::Done(out, proof)) => {
                        let Some(r) = task.dsh_receipt.as_mut() else {
                            return;
                        };
                        r.proof = Some(proof);
                        r.accepted = true;
                        Ok(out)
                    }
                    Ok(Observation::Review(reason) | Observation::Incomplete(reason)) => {
                        Err(reason.into())
                    }
                    Err(err) => Err(format!("无法读取 DSH 回执（{err}），请检查连接及 DSH 协议版本")),
                    _ => unreachable!(),
                };
                let elapsed = Utc::now()
                    .timestamp_millis()
                    .saturating_sub(submitted)
                    .max(0) as u64;
                if finish_worker(&st, task, result, elapsed).await.is_ok() {
                    return;
                }
                // A failed snapshot publishes nothing. Re-read the attempt and
                // fresh external proof before trying another local commit.
                drop(st);
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        if task.status != status || task.last_output_preview != preview {
            let result = st
                .commit(|s, events| {
                    let current = s.current_attempt(&id, &attempt)?;
                    current.status = status;
                    current.updated_at = Utc::now().to_rfc3339();
                    current.last_output_preview = preview.into();
                    events.push(WsServerEvent::TaskUpdated {
                        task: current.clone(),
                    });
                    Ok(())
                })
                .await;
            if let Err(err) = result {
                st.push_log(format!("WARN chaobot::dsh — {id} 对账进度未写入：{err}"))
                    .await;
            }
        }
        drop(st);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}
