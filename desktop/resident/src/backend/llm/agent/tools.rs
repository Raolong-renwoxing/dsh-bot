use super::{LlmReply, Turn};
use crate::backend::{
    execution::step_summary, models::ExecutionStep, routing, server::execute_supervisor_tool,
};
use anyhow::{anyhow, ensure, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::{path::PathBuf, sync::Arc, time::Instant};
use zc_api::{
    attribution::{Attributable, Role, ToolKind},
    tool::{Tool, ToolResult},
    turn_stop::{turn_stop, TurnStopCode},
};
use zeroclaw_api::{ToolCall, ToolSpec};

pub(super) struct BusinessTool {
    pub ctx: Arc<Turn>,
    pub spec: ToolSpec,
}

fn external(name: &str) -> bool {
    matches!(
        name,
        "dsh_dispatch_or_resume"
            | "dsh_configure_session"
            | "wecom_send_file"
            | "chaobot_stop_task"
    )
}

#[derive(Default)]
pub(super) struct Journal {
    steps: Vec<ExecutionStep>,
    native: Vec<ToolCall>,
    mutations: Vec<ToolCall>,
    dispatched_task_ids: Vec<String>,
    outbound_files: Vec<PathBuf>,
    intercepted: bool,
    pub terminal: Option<String>,
    pub failure: Option<String>,
}

impl Journal {
    // Preflight the entire response before ZeroClaw can schedule its first tool.
    // Only a native call issued in this transport round may reach the host.
    pub async fn admit(&mut self, ctx: &Turn, calls: &[ToolCall]) -> Result<()> {
        self.native.clear();
        let writes = calls
            .iter()
            .filter(|c| external(&c.name) || c.name == "memory_store");
        if calls.len() > 1
            && (calls.iter().any(|c| external(&c.name)) || writes.clone().count() > 1)
        {
            self.steps.push(ExecutionStep {
                id: format!("{}-{}", ctx.id, self.steps.len() + 1),
                tool: "tool_batch".into(),
                summary: "多个操作需要分别确认".into(),
                status: "blocked".into(),
                duration_ms: 0,
                output: None,
                resume_question: None,
            });
            self.terminal = Some("未执行，后续工具已停止。请一次确认一个操作。".into());
            return self.persist(ctx).await;
        }
        for call in writes {
            if self.mutations.iter().any(|old| {
                old.id == call.id || (old.name == call.name && old.arguments == call.arguments)
            }) {
                self.terminal = Some("已停止重复操作，保留本轮已有结果。".into());
                return Ok(());
            }
            if !self.mutations.is_empty() {
                self.terminal = Some("本轮已有写操作，后续工具已停止。请单独确认下一项。".into());
                return Ok(());
            }
        }
        self.native.extend_from_slice(calls);
        Ok(())
    }

    async fn persist(&mut self, ctx: &Turn) -> Result<()> {
        if let Err(e) = ctx
            .state
            .commit(|state, _| {
                state
                    .active_turns
                    .insert(ctx.id.clone(), self.steps.clone());
                Ok(())
            })
            .await
        {
            self.failure = Some(e.clone());
            return Err(anyhow!(e));
        }
        Ok(())
    }

    pub fn finish(&mut self, result: Result<String>) -> Result<LlmReply, String> {
        let content = if let Some(text) = self.terminal.take() {
            text
        } else if let Some(e) = self
            .failure
            .take()
            .or_else(|| result.as_ref().err().map(|e| e.to_string()))
        {
            if self.steps.is_empty() {
                return Err(e);
            }
            let limit = result
                .as_ref()
                .err()
                .and_then(turn_stop)
                .is_some_and(|stop| {
                    matches!(
                        stop.code,
                        TurnStopCode::MaxIterations | TurnStopCode::LoopDetector
                    )
                });
            let notice = if limit {
                "已达到本轮工具调用上限或检测到重复调用，尚未确认任务完成。".into()
            } else {
                format!(
                    "模型调用失败（{}），已停止本轮。请核对执行步骤后继续。",
                    e.chars().take(120).collect::<String>()
                )
            };
            format!("{notice}\n\n{}", step_summary(&self.steps))
        } else {
            super::super::public_reply(&result.map_err(|e| e.to_string())?)
        };
        Ok(LlmReply {
            content,
            intercepted: self.intercepted,
            thinking: None,
            dispatched_task_ids: std::mem::take(&mut self.dispatched_task_ids),
            outbound_files: std::mem::take(&mut self.outbound_files),
        })
    }
}

impl Attributable for BusinessTool {
    fn alias(&self) -> &str {
        &self.spec.name
    }
    fn role(&self) -> Role {
        Role::Tool(ToolKind::Plugin)
    }
}

#[async_trait]
impl Tool for BusinessTool {
    fn name(&self) -> &str {
        &self.spec.name
    }
    fn description(&self) -> &str {
        &self.spec.description
    }
    fn parameters_schema(&self) -> Value {
        self.spec.parameters.clone()
    }

    async fn execute(&self, args: Value) -> Result<ToolResult> {
        let ctx = &self.ctx;
        let mut j = ctx.journal.lock().await;
        ensure!(
            j.terminal.is_none() && j.failure.is_none() && routing::scope() == ctx.scope,
            "会话或授权已失效"
        );
        let name = self.name();
        let pos = j
            .native
            .iter()
            .position(|c| c.name == name && c.arguments == args)
            .ok_or_else(|| anyhow!("没有与本轮原生调用匹配的授权"))?;
        let call = j.native.remove(pos);
        if external(name) || name == "memory_store" {
            j.mutations.push(call);
        }
        let index = j.steps.len();
        j.steps.push(ExecutionStep {
            id: format!("{}-{}", ctx.id, index + 1),
            tool: name.into(),
            summary: "等待工具返回".into(),
            status: "running".into(),
            duration_ms: 0,
            output: None,
            resume_question: None,
        });
        j.persist(ctx).await?;
        let started = Instant::now();
        let result = execute_supervisor_tool(
            &ctx.state,
            ctx.source,
            name,
            &args,
            ctx.targets.as_ref().map(|t| (t, ctx.input.as_str())),
        )
        .await;
        let step = &mut j.steps[index];
        step.summary = result.summary;
        step.status = result.status.into();
        step.duration_ms = started.elapsed().as_millis() as u64;
        step.resume_question = result.resume_question;
        if let Some(id) = result.dispatched_task_id {
            j.dispatched_task_ids.push(id);
        }
        if let Some(path) = result.outbound_file {
            j.outbound_files.push(path);
        }
        j.intercepted |= result.intercepted;
        // The host owns both the follow-up question and any refusal to bind a
        // session. Don't let another model round fabricate a successful read.
        let resume_read = name == "dsh_read_session"
            && ctx.targets.as_ref().is_some_and(|t| t.needs_instruction());
        if result.intercepted {
            j.terminal = Some(format!("{} 本轮后续工具已停止。", result.text));
        } else if external(name) || resume_read {
            j.terminal = Some(result.text.clone());
        } else if name == "memory_store" && result.status == "error" {
            j.terminal = Some(format!("{} 后续工具已停止，请核对后再继续。", result.text));
        }
        j.persist(ctx).await?;
        Ok(if result.status == "done" {
            ToolResult::ok(result.text)
        } else {
            ToolResult::err(result.text)
        })
    }
}
