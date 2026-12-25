use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::adapters::{WorkerAdapter, WorkerHandle, WorkerRunRequest, build_cli_command, kill_process_tree};
use crate::types::{SupervisorConfig, WorkerEvent, truncate_chars};

/// Async streaming adapter for local Codex CLI (`codex exec --json` and `codex exec resume`).
pub struct CodexAdapter {
    binary: String,
    extra_args: Vec<String>,
    turn_timeout_secs: u64,
}

impl CodexAdapter {
    pub fn from_config(cfg: &SupervisorConfig) -> Self {
        Self {
            binary: cfg.codex_bin.clone(),
            extra_args: cfg.codex_extra_args.clone(),
            turn_timeout_secs: cfg.turn_timeout_secs,
        }
    }

    pub(crate) fn build_args(&self, req: &WorkerRunRequest) -> Vec<String> {
        let mut args = vec!["exec".to_string()];
        let guarded_prompt = format!(
            "{}\n\n[ChaoBot Guardrail] Do NOT run `git push`, `gh pr merge`, `git branch -D`, `git reset --hard`, or delete files outside task scope. Keep changes in the current branch and summarize them for supervisor approval.",
            req.prompt
        );

        if let Some(sid) = req
            .native_session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            args.push("resume".to_string());
            args.push("--json".to_string());
            args.extend(self.extra_args.clone());
            args.push(sid.trim().to_string());
            args.push(guarded_prompt);
        } else {
            args.push("--json".to_string());
            args.extend(self.extra_args.clone());
            args.push("--".to_string());
            args.push(guarded_prompt);
        }
        args
    }
}

#[async_trait]
impl WorkerAdapter for CodexAdapter {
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
                "启动 Codex CLI (`{}`) 失败，请确认本机已安装并在 PATH 中",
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
            let mut last_agent_message = String::new();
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
                                if let Some(parsed) = parse_codex_jsonl_line(&line) {
                                    if let Some(sid) = parsed.session_id {
                                        if captured_session_id.as_deref() != Some(sid.as_str()) {
                                            captured_session_id = Some(sid.clone());
                                            let _ = events.send(WorkerEvent::SessionBound { native_session_id: sid });
                                        }
                                    }
                                    if let Some(prog) = parsed.progress {
                                        let _ = events.send(WorkerEvent::Progress { summary: prog });
                                    }
                                    if let Some(msg) = parsed.agent_message {
                                        last_agent_message = msg;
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
                    error: format!("Codex 执行超过 {timeout_secs}s 超时，已终止"),
                });
                return;
            }

            let status = child.wait().await;
            let err_text = stderr_task.await.unwrap_or_default();

            let summary = if !last_agent_message.trim().is_empty() {
                last_agent_message
            } else {
                raw_fallback
            };

            match status {
                Ok(s) if s.success() => {
                    let _ = events.send(WorkerEvent::Completed {
                        summary: if summary.trim().is_empty() {
                            "Codex 已完成任务（无额外文本输出）。".to_string()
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
                        error: format!("Codex 执行失败: {detail}"),
                    });
                }
                Err(e) => {
                    let _ = events.send(WorkerEvent::Failed {
                        error: format!("等待 Codex 进程结束失败: {e}"),
                    });
                }
            }
        });

        Ok(WorkerHandle::new(cancel_tx))
    }
}

#[derive(Debug, Default)]
pub(crate) struct CodexParsedLine {
    pub session_id: Option<String>,
    pub progress: Option<String>,
    pub agent_message: Option<String>,
}

pub(crate) fn parse_codex_jsonl_line(line: &str) -> Option<CodexParsedLine> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let mut out = CodexParsedLine::default();

    // Codex CLI emits `{"type":"thread.started","thread_id":"..."}` or `session_id`
    if let Some(sid) = val
        .get("thread_id")
        .or_else(|| val.get("session_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        out.session_id = Some(sid.to_string());
    }

    let event_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match event_type {
        "thread.started" => {
            out.progress = Some("Codex 会话已启动".to_string());
        }
        "item.completed" | "item.updated" => {
            if let Some(item) = val.get("item") {
                let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                match item_type {
                    "agent_message" => {
                        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
                            out.agent_message = Some(text.to_string());
                            out.progress = Some(truncate_chars(text, 120));
                        }
                    }
                    "command_execution" => {
                        let cmd = item
                            .get("command")
                            .and_then(|v| v.as_str())
                            .unwrap_or("shell");
                        out.progress = Some(format!("执行命令: {}", truncate_chars(cmd, 90)));
                    }
                    "file_change" => {
                        out.progress = Some("正在修改文件".to_string());
                    }
                    _ => {}
                }
            }
        }
        "error" => {
            if let Some(msg) = val.get("message").and_then(|v| v.as_str()) {
                out.progress = Some(format!("Codex 提示: {}", truncate_chars(msg, 120)));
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
    fn parses_codex_jsonl_thread_and_agent_message() {
        let started = r#"{"type":"thread.started","thread_id":"019a-codex-thread"}"#;
        let p1 = parse_codex_jsonl_line(started).unwrap();
        assert_eq!(p1.session_id.as_deref(), Some("019a-codex-thread"));

        let msg = r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"已完成接口重构并通过测试"}}"#;
        let p2 = parse_codex_jsonl_line(msg).unwrap();
        assert_eq!(
            p2.agent_message.as_deref(),
            Some("已完成接口重构并通过测试")
        );
    }

    #[test]
    fn builds_resume_args_when_session_exists() {
        let adapter = CodexAdapter::from_config(&SupervisorConfig::default());
        let args = adapter.build_args(&WorkerRunRequest {
            task_id: "t-001".into(),
            prompt: "补一个单元测试".into(),
            working_dir: std::path::PathBuf::from("."),
            native_session_id: Some("019a-codex-thread".into()),
        });
        assert_eq!(args[0], "exec");
        assert_eq!(args[1], "resume");
        assert_eq!(args[2], "--json");
        assert_eq!(args[3], "019a-codex-thread");
    }
}
