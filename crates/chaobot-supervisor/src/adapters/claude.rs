use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::adapters::{WorkerAdapter, WorkerHandle, WorkerRunRequest, build_cli_command, kill_process_tree};
use crate::types::{SupervisorConfig, WorkerEvent, truncate_chars};

/// Async streaming adapter for local Claude Code CLI (`claude -p --output-format stream-json`).
pub struct ClaudeAdapter {
    binary: String,
    extra_args: Vec<String>,
    allowed_tools: Vec<String>,
    turn_timeout_secs: u64,
}

impl ClaudeAdapter {
    pub fn from_config(cfg: &SupervisorConfig) -> Self {
        Self {
            binary: cfg.claude_bin.clone(),
            extra_args: cfg.claude_extra_args.clone(),
            allowed_tools: cfg.claude_allowed_tools.clone(),
            turn_timeout_secs: cfg.turn_timeout_secs,
        }
    }

    pub(crate) fn build_args(&self, req: &WorkerRunRequest) -> Vec<String> {
        let mut args = vec![
            "-p".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
            "--verbose".to_string(),
        ];
        if let Some(sid) = req
            .native_session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("--resume".to_string());
            args.push(sid.trim().to_string());
        }
        if !self.allowed_tools.is_empty() {
            args.push("--allowedTools".to_string());
            args.push(self.allowed_tools.join(","));
        }
        // Guardrail: instruct Claude Code not to execute high-risk remote/destructive git actions directly.
        args.push("--append-system-prompt".to_string());
        args.push(
            "You are a local worker orchestrated by ChaoBot. Do NOT run `git push`, `gh pr merge`, `git branch -D`, `git reset --hard`, or delete files outside your task scope. Leave commits/changes in your isolated branch and report them clearly so the supervisor can request user approval.".to_string(),
        );
        args.extend(self.extra_args.clone());
        args.push("--".to_string());
        args.push(req.prompt.clone());
        args
    }
}

#[async_trait]
impl WorkerAdapter for ClaudeAdapter {
    async fn start_or_resume(
        &self,
        req: WorkerRunRequest,
        events: mpsc::UnboundedSender<WorkerEvent>,
    ) -> Result<WorkerHandle> {
        let args = self.build_args(&req);
        let mut cmd = build_cli_command(&self.binary, &args, &req.working_dir);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "启动 Claude Code CLI (`{}`) 失败，请确认本机已安装并在 PATH 中",
                self.binary
            )
        })?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
        let timeout_secs = self.turn_timeout_secs;

        tokio::spawn(async move {
            let stderr_task = tokio::spawn(async move {
                let mut err_buf = String::new();
                if let Some(err) = stderr {
                    let mut lines = BufReader::new(err).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if err_buf.len() < 4096 {
                            err_buf.push_str(&line);
                            err_buf.push('\n');
                        }
                    }
                }
                err_buf
            });

            let mut captured_session_id = req.native_session_id.clone();
            let mut final_result = String::new();
            let mut last_assistant_text = String::new();
            let mut raw_fallback = String::new();

            let mut stdout_lines = stdout.map(|s| BufReader::new(s).lines());
            let deadline = if timeout_secs > 0 {
                Some(tokio::time::Instant::now() + Duration::from_secs(timeout_secs))
            } else {
                None
            };

            let mut cancelled = false;
            let mut timed_out = false;

            loop {
                let read_fut = async {
                    match stdout_lines.as_mut() {
                        Some(lines) => lines.next_line().await,
                        None => Ok(None),
                    }
                };

                tokio::select! {
                    _ = &mut cancel_rx => {
                        cancelled = true;
                        kill_process_tree(&mut child).await;
                        break;
                    }
                    _ = async {
                        match deadline {
                            Some(d) => tokio::time::sleep_until(d).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        timed_out = true;
                        kill_process_tree(&mut child).await;
                        break;
                    }
                    line_res = read_fut => {
                        match line_res {
                            Ok(Some(line)) => {
                                if let Some(parsed) = parse_claude_stream_line(&line) {
                                    if let Some(sid) = parsed.session_id {
                                        if captured_session_id.as_deref() != Some(sid.as_str()) {
                                            captured_session_id = Some(sid.clone());
                                            let _ = events.send(WorkerEvent::SessionBound { native_session_id: sid });
                                        }
                                    }
                                    if let Some(prog) = parsed.progress {
                                        let _ = events.send(WorkerEvent::Progress { summary: prog });
                                    }
                                    if let Some(text) = parsed.assistant_text {
                                        last_assistant_text = text;
                                    }
                                    if let Some(res) = parsed.final_result {
                                        final_result = res;
                                    }
                                } else if !line.trim().is_empty() && raw_fallback.len() < 8192 {
                                    raw_fallback.push_str(&line);
                                    raw_fallback.push('\n');
                                    let _ = events.send(WorkerEvent::Progress {
                                        summary: truncate_chars(&line, 120),
                                    });
                                }
                            }
                            Ok(None) | Err(_) => break,
                        }
                    }
                }
            }

            if cancelled {
                return;
            }
            if timed_out {
                let _ = events.send(WorkerEvent::Failed {
                    error: format!("Claude Code 执行超过 {timeout_secs}s 超时，已终止"),
                });
                return;
            }

            let status = child.wait().await;
            let err_text = stderr_task.await.unwrap_or_default();

            let summary = if !final_result.trim().is_empty() {
                final_result
            } else if !last_assistant_text.trim().is_empty() {
                last_assistant_text
            } else {
                raw_fallback
            };

            match status {
                Ok(s) if s.success() => {
                    let _ = events.send(WorkerEvent::Completed {
                        summary: if summary.trim().is_empty() {
                            "Claude Code 已完成任务（无额外文本输出）。".to_string()
                        } else {
                            summary
                        },
                        native_session_id: captured_session_id,
                    });
                }
                Ok(s) => {
                    let detail = if !err_text.trim().is_empty() {
                        err_text.trim().to_string()
                    } else if !summary.trim().is_empty() {
                        truncate_chars(&summary, 500)
                    } else {
                        format!("退出码 {s}")
                    };
                    let _ = events.send(WorkerEvent::Failed {
                        error: format!("Claude Code 执行失败: {detail}"),
                    });
                }
                Err(e) => {
                    let _ = events.send(WorkerEvent::Failed {
                        error: format!("等待 Claude Code 进程结束失败: {e}"),
                    });
                }
            }
        });

        Ok(WorkerHandle::new(cancel_tx))
    }
}

#[derive(Debug, Default)]
pub(crate) struct ClaudeParsedLine {
    pub session_id: Option<String>,
    pub progress: Option<String>,
    pub assistant_text: Option<String>,
    pub final_result: Option<String>,
}

pub(crate) fn parse_claude_stream_line(line: &str) -> Option<ClaudeParsedLine> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let mut out = ClaudeParsedLine::default();

    if let Some(sid) = val
        .get("session_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        out.session_id = Some(sid.to_string());
    }

    match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "result" => {
            if let Some(res) = val.get("result").and_then(|v| v.as_str()) {
                out.final_result = Some(res.to_string());
            }
        }
        "assistant" => {
            if let Some(blocks) = val
                .pointer("/message/content")
                .and_then(|v| v.as_array())
            {
                let mut texts = Vec::new();
                for block in blocks {
                    match block.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                        "text" => {
                            if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                                texts.push(t.to_string());
                            }
                        }
                        "tool_use" => {
                            let name = block
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("tool");
                            out.progress = Some(format!("正在调用工具: {name}"));
                        }
                        _ => {}
                    }
                }
                if !texts.is_empty() {
                    let joined = texts.join("\n");
                    out.progress = Some(truncate_chars(&joined, 120));
                    out.assistant_text = Some(joined);
                }
            }
        }
        "system" => {
            if let Some(sub) = val.get("subtype").and_then(|v| v.as_str()) {
                out.progress = Some(format!("Claude Code 状态: {sub}"));
            }
        }
        _ => {}
    }

    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_stream_json_events() {
        let init = r#"{"type":"system","subtype":"init","session_id":"sess-abc-123"}"#;
        let parsed = parse_claude_stream_line(init).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("sess-abc-123"));

        let tool = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit"}]}}"#;
        let parsed_tool = parse_claude_stream_line(tool).unwrap();
        assert!(parsed_tool.progress.unwrap().contains("Edit"));

        let done = r#"{"type":"result","session_id":"sess-abc-123","result":"已修复并跑通单测"}"#;
        let parsed_done = parse_claude_stream_line(done).unwrap();
        assert_eq!(parsed_done.final_result.as_deref(), Some("已修复并跑通单测"));
    }
}
