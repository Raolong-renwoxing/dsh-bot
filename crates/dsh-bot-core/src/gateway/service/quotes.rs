//! A quote selects context. Only the ordinary one-shot approval may send work.
use super::*;

impl GatewayService {
    fn resolve_quote(&self, msg: &WeComInboundMessage, key: &str) -> QuoteResolution {
        // Include persisted messages even when memory has a text match: an older
        // message in another session can make the same excerpt ambiguous.
        let mut registry = self.sent_messages.lock().unwrap().clone();
        let mut history = Vec::new();
        for category in ["timeline-dsh", "session-task"] {
            for entry in self.audit.list_recent(usize::MAX, Some(category)) {
                let Some(d) = entry.detail else { continue };
                if d["chatKey"].as_str() != Some(key) {
                    continue;
                }
                let Some(id) = d["sessionId"].as_str().filter(|id| !id.is_empty()) else {
                    continue;
                };
                let source = MessageSource::Dsh {
                    session_id: id.into(),
                    workspace_path: d["workspacePath"].as_str().map(str::to_owned),
                    session_title: None,
                    model: None,
                    effort: None,
                };
                let matched_id = msg.quote_msg_id.as_deref().filter(|needle| {
                    d["messageId"].as_str() == Some(*needle)
                        || d["messageIds"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|v| v.as_str() == Some(*needle)))
                });
                history.push(SentMessage {
                    chat_key: key.into(),
                    msg_id: matched_id.map(str::to_owned),
                    text: entry.summary,
                    source,
                });
            }
        }
        registry.include_history(history);
        registry.resolve(key, msg.quote_msg_id.as_deref(), msg.quote_text.as_deref())
    }

    // Unlike the picker, never turn an unavailable catalog into a deleted session.
    async fn quoted_session(
        &self,
        key: &str,
        target: &str,
        expected: Option<&str>,
    ) -> Result<Option<SessionRef>> {
        anyhow::ensure!(self.dsh.is_connected(), "DSH 未连接，暂时无法核实原对话。");
        anyhow::ensure!(
            self.session_available(key, target),
            "这条历史对话属于其他聊天，无法切换。"
        );
        let items = tokio::time::timeout(Duration::from_secs(5), self.dsh.session_activity())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| anyhow::anyhow!("暂时无法获取历史对话，请稍后重新引用。"))?;
        let Some(session) = items.into_iter().find(|s| s.id == target) else {
            return Ok(None);
        };
        anyhow::ensure!(!session.is_subagent, "不能直接接管协作任务。");
        let cwd = session
            .cwd
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow::anyhow!("无法核实历史对话的目录，未切换。"))?;
        anyhow::ensure!(
            expected.is_none_or(|path| same_directory(cwd, path)),
            "历史对话的工作目录已变更，请重新选择项目。"
        );
        Ok(Some(SessionRef {
            id: session.id,
            title: session.title,
            cwd: session.cwd,
        }))
    }

    pub(super) async fn quote_directory_available(&self, path: &str) -> bool {
        Path::new(path).is_dir()
            || self
                .dsh
                .workspaces_snapshot()
                .await
                .iter()
                .any(|ws| same_directory(&ws.path, path))
    }

    async fn offer_reopen(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
        path: Option<&str>,
        task: Option<String>,
        files: Vec<String>,
    ) {
        let Some(path) = path.filter(|p| !p.trim().is_empty()) else {
            self.reply_control_result(
                msg,
                key,
                ch,
                "原对话已失效，无法核实原目录。请重新选择项目，任务未发送。",
                false,
            )
            .await;
            return;
        };
        if !self.quote_directory_available(path).await {
            self.reply_control_result(
                msg,
                key,
                ch,
                "原对话已失效，原目录也不可用。请重新选择项目，任务未发送。",
                false,
            )
            .await;
            return;
        }
        let workspace = self.quote_workspace(path).await;
        let action = task
            .as_deref()
            .map(|t| format!("，并执行任务「{}」", summarize_task(t)))
            .unwrap_or_default();
        let heading = format!(
            "原对话已失效。是否在原目录「{path}」新建对话{action}？\n新对话不包含旧上下文。"
        );
        self.pending_guides.lock().unwrap().remove(key);
        self.store_pending_confirmation(
            msg,
            key,
            ch,
            vec![PendingRouteCandidate::ReopenQuote(workspace, files)],
            task,
            false,
            &heading,
        )
        .await;
    }

    async fn quote_workspace(&self, path: &str) -> WorkspaceRef {
        if let Some(ws) = self
            .collect_workspace_candidates()
            .await
            .into_iter()
            .find(|w| same_directory(&w.path, path))
        {
            return WorkspaceRef::new(ws.id, ws.name, path.into());
        }
        let name = path
            .rsplit(['/', '\\'])
            .find(|s| !s.is_empty())
            .unwrap_or(path);
        WorkspaceRef::new(None, name.into(), path.into())
    }

    pub(super) async fn validate_quoted_task(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
        session: &str,
        path: &str,
        pending: &PendingRouteConfirmation,
    ) -> bool {
        match self.quoted_session(key, session, Some(path)).await {
            Ok(Some(_)) => {
                let current = self.bots.lock().unwrap().get_binding(key);
                if current.as_ref().and_then(|b| b.session_id.as_deref()) == Some(session) {
                    return true;
                }
                self.reply_control_result(msg, key, ch, "当前对话已变化，任务未发送。", false)
                    .await;
            }
            Ok(None) => {
                self.offer_reopen(
                    msg,
                    key,
                    ch,
                    Some(path),
                    pending.task.clone(),
                    pending.attachment_paths.clone(),
                )
                .await
            }
            Err(err) => {
                self.reply_control_result(msg, key, ch, &err.to_string(), false)
                    .await
            }
        }
        false
    }

    pub(super) async fn handle_quote(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        if msg
            .quote_text
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            && msg.quote_msg_id.is_none()
        {
            return false;
        }
        let (target, recorded_path) = match self.resolve_quote(msg, key) {
            QuoteResolution::Found(MessageSource::Control) => return false,
            QuoteResolution::Found(MessageSource::Dsh {
                session_id,
                workspace_path,
                ..
            }) => (session_id, workspace_path),
            QuoteResolution::Ambiguous(_) => {
                self.reply_control_result(
                    msg,
                    key,
                    ch,
                    "有多个对话包含这段内容。请引用更完整的回复或从历史对话中选择，任务未发送。",
                    false,
                )
                .await;
                return true;
            }
            QuoteResolution::NotFound => {
                self.reply_control_result(
                    msg,
                    key,
                    ch,
                    "没有找到这条引用对应的历史对话。请引用原任务或 DSH 回复，当前对话未切换。",
                    false,
                )
                .await;
                return true;
            }
        };
        if self.approvals.has_pending_for_chat(key) || self.questions.has_pending_for_chat(key) {
            self.reply_control_result(
                msg,
                key,
                ch,
                "当前有待处理的审批或提问，请处理后再引用历史消息。",
                false,
            )
            .await;
            return true;
        }
        let owner = self.execution_profile();
        if !owner.tool_groups.control || owner.connector_id.as_deref() != Some("dsh") {
            self.reply_control_result(msg, key, ch, "DSH 未启用会话控制，无法切换对话。", false)
                .await;
            return true;
        }
        let Some(files) = msg
            .attachments
            .iter()
            .map(|a| a.local_path.clone())
            .collect::<Option<Vec<_>>>()
        else {
            self.reply_control_result(msg, key, ch, "附件下载失败，任务未发送。", false)
                .await;
            return true;
        };
        let task = if !files.is_empty() && msg.text.trim().is_empty() {
            Some("查看附件并概括内容".into())
        } else {
            sanitize_task(Some(msg.text.clone()))
        };
        let recorded_path = recorded_path.or_else(|| {
            self.get_session_meta(Some(&target))
                .filter(|meta| meta.chat_key.as_deref() == Some(key))
                .and_then(|meta| meta.workspace_path)
        });
        let session = match self
            .quoted_session(key, &target, recorded_path.as_deref())
            .await
        {
            Ok(Some(session)) => session,
            Ok(None) => {
                self.offer_reopen(msg, key, ch, recorded_path.as_deref(), task, files)
                    .await;
                return true;
            }
            Err(err) => {
                self.reply_control_result(msg, key, ch, &err.to_string(), false)
                    .await;
                return true;
            }
        };
        let path = session
            .cwd
            .as_deref()
            .expect("quoted_session validates cwd");
        if !self.quote_directory_available(path).await {
            self.reply_control_result(
                msg,
                key,
                ch,
                "原目录已不可用，未切换对话，任务未发送。",
                false,
            )
            .await;
            return true;
        }
        let ws = self.quote_workspace(path).await;
        let mut b = self.get_or_create_binding(msg, key, &owner);
        if b.session_id.as_deref() != Some(&target) {
            b.override_model = None;
        }
        b.session_id = Some(target.clone());
        b.workspace_id = ws.id.clone();
        b.workspace_path = Some(path.into());
        b.override_cwd = Some(path.into());
        b.last_route_at = Some(Utc::now().to_rfc3339());
        let result = self.bots.lock().unwrap().upsert_binding(b);
        if let Err(err) = result {
            self.reply_control_result(msg, key, ch, &format!("未能切换原对话：{err}"), false)
                .await;
            return true;
        }
        self.pending_guides.lock().unwrap().remove(key);
        self.pending_route_confirmations.lock().unwrap().remove(key);
        self.notify_state_changed("quote-switch");
        let Some(task) = task else {
            self.reply_control(
                msg,
                key,
                ch,
                &format!("已切换到「{}」的对话「{}」。", ws.name, session.title),
            )
            .await;
            return true;
        };
        if parse_escape_command(&msg.text).is_some()
            || matches!(
                msg.text.trim(),
                "菜单" | "任务进度" | "停止任务" | "当前对话"
            )
        {
            return false;
        }
        let heading = format_confirm_heading(
            "继续引用的历史对话",
            &format!(
                "项目「{}」 · {} · 任务：{}",
                ws.name,
                session.title,
                summarize_task(&task)
            ),
        );
        self.store_pending_confirmation(
            msg,
            key,
            ch,
            vec![PendingRouteCandidate::QuotedTask {
                session: target,
                path: path.into(),
            }],
            Some(task),
            false,
            &heading,
        )
        .await;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wecom::{FrameHeaders, ReplyFrameRef};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio_tungstenite::tungstenite::Message;

    #[tokio::test]
    async fn quote_switches_now_and_recovers_a_deleted_session_only_after_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().into())).unwrap();
        {
            let mut cfg = gw.config.write().await;
            cfg.dsh.mode = DshConnectionMode::DesktopBridge;
            cfg.dsh.auto_register_mcp = false;
            cfg.mcp.port = 0;
            cfg.mcp.enabled = true;
        }
        let port = crate::mcp::start_mcp_server(gw.clone()).await.unwrap();
        let token = gw.mcp_status().await.token;
        let (ws, _) =
            tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/bridge?token={token}"))
                .await
                .unwrap();
        let (mut tx, mut rx) = ws.split();
        let cwd = dir.path().to_string_lossy().to_string();
        for data in [
            json!({"type":"hello","clientId":"quotes","hostHome":"test"}),
            json!({"type":"stream-item","streamId":"$workspaces","value":{"type":"baseline","value":{
                "items":[{"workspaceId":"old","path":cwd,"title":"原项目","sessionIds":[]}],
                "archivedSessionIds":[],"pinnedSessionIds":[]}}}),
        ] {
            tx.send(Message::Text(data.to_string().into()))
                .await
                .unwrap();
        }
        let gone = Arc::new(AtomicBool::new(false));
        let deleted = gone.clone();
        let path = cwd.clone();
        let (calls, mut recorded) = tokio::sync::mpsc::unbounded_channel();
        let bridge = tokio::spawn(async move {
            while let Some(Ok(Message::Text(text))) = rx.next().await {
                let req: Value = serde_json::from_str(&text).unwrap();
                if req["type"] != "rpc" {
                    continue;
                }
                let endpoint = req["endpoint"].as_str().unwrap();
                let value = match endpoint {
                    "session/list" if !deleted.load(Ordering::SeqCst) => {
                        json!({"items":[{"id":"older","title":"旧对话","cwd":path}]})
                    }
                    "session/list" => json!({"items":[]}),
                    "session/create" => {
                        calls.send(req["args"]["request"].clone()).unwrap();
                        json!({"sessionId":"new"})
                    }
                    "session/prompt" => {
                        calls.send(req["args"]["request"].clone()).unwrap();
                        json!({})
                    }
                    _ => json!({}),
                };
                tx.send(Message::Text(
                    json!({"type":"rpc-result","id":req["id"],"ok":true,"value":value})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            while gw.dsh.workspaces_snapshot().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let cfg = serde_json::from_value(
            json!({"id":"wx","name":"test","enabled":true,"allowedUserIds":["alice"]}),
        )
        .unwrap();
        gw.sync_channels(&[cfg]).await.unwrap();
        let ch = gw.get_channel("wx").await.unwrap();
        let mut frames = ch.capture_outbound().await;
        let key = "wx:single:alice";
        let (_, mut msg) = gw
            .desktop_message("继续修复登录按钮", "follow", MAIN_CHAT)
            .await
            .unwrap();
        msg.channel_id = "wx".into();
        msg.user_id = "alice".into();
        msg.chat_id = "alice".into();
        msg.raw_msg_type = "text".into();
        msg.quote_text = Some("【DSH】 @用户 @主助理\n\n原项目的登录页面已检查".into());
        let click = |id: &str, verb: &str| WeComCardEvent {
            channel_id: "wx".into(),
            user_id: "alice".into(),
            chat_id: "alice".into(),
            chat_type: "single".into(),
            event_key: format!("route:{id}:{verb}"),
            task_id: Some(id.into()),
            msg_id: "event".into(),
            frame: ReplyFrameRef {
                headers: FrameHeaders {
                    req_id: "event-frame".into(),
                },
            },
        };
        gw.prepare_assistant_chat(&msg, key).unwrap();
        let mut b = gw.bots.lock().unwrap().get_binding(key).unwrap();
        b.session_id = Some("unrelated".into());
        b.workspace_path = Some("unrelated-directory".into());
        gw.bots.lock().unwrap().upsert_binding(b).unwrap();
        gw.audit.record("info","timeline-dsh","dsh","原项目的登录页面已检查，准备修改。",
            Some(json!({"chatKey":key,"sessionId":"older","workspacePath":cwd,"messageIds":["m1"]}))).await;
        let legacy = |mut m: WeComInboundMessage| {m.text=format!("/legacy {}",m.text);m};
        gw.handle_inbound_message(legacy(msg.clone())).await;
        let b = gw.desktop_binding(ASSISTANT).unwrap();
        assert_eq!(b.session_id.as_deref(), Some("older"));
        assert_eq!(b.workspace_path.as_ref(), Some(&cwd));
        let p = gw.pending_route_views().pop().unwrap();
        assert!(p.heading.contains("原项目") && p.heading.contains("继续修复登录按钮"));
        assert!(recorded.try_recv().is_err());
        gw.handle_card_event(click(&p.confirm_id, "approve")).await;
        let sent = recorded.try_recv().unwrap();
        assert_eq!(sent["sessionId"], "older");
        assert_eq!(sent["content"][0]["text"], msg.text);
        gw.handle_card_event(click(&p.confirm_id, "approve")).await;
        assert!(recorded.try_recv().is_err());
        msg.quote_text = None;
        msg.quote_msg_id = Some("m1".into());
        gw.handle_inbound_message(legacy(msg.clone())).await;
        let p = gw.pending_route_views().pop().unwrap();
        gone.store(true, Ordering::SeqCst);
        gw.handle_card_event(click(&p.confirm_id, "approve")).await;
        let recovery = gw.pending_route_views().pop().unwrap();
        assert!(recovery.reopen_quote && recovery.heading.contains(&msg.text));
        let card = gw.choice_page(key, &recovery.confirm_id, 0).unwrap();
        assert_eq!(card.actions[0].text, "在原目录新建对话");
        assert!(recorded.try_recv().is_err());
        gw.handle_card_event(click(&recovery.confirm_id, "cancel"))
            .await;
        assert!(gw.pending_route_views().is_empty() && recorded.try_recv().is_err());
        let mut receipts = Vec::new();
        while let Ok(frame) = frames.try_recv() {
            if frame["cmd"] == "aibot_respond_update_msg" {
                assert_eq!(frame["headers"]["req_id"], "event-frame");
                let card = &frame["body"]["template_card"];
                assert_eq!(card["card_action"]["type"], 1);
                assert!(card.get("button_list").is_none());
                receipts.push(card.clone());
            }
        }
        assert!(receipts[0]["main_title"]["title"]
            .as_str()
            .unwrap()
            .contains("已确认"));
        assert_eq!(receipts.last().unwrap()["task_id"], recovery.confirm_id);
        assert_eq!(receipts.last().unwrap()["main_title"]["title"], "已取消");
        gw.handle_inbound_message(legacy(msg.clone())).await;
        let recovery = gw.pending_route_views().pop().unwrap();
        gw.handle_card_event(click(&recovery.confirm_id, "approve"))
            .await;
        assert_eq!(recorded.try_recv().unwrap()["workspaceId"], "old");
        let sent = recorded.try_recv().unwrap();
        assert_eq!(sent["sessionId"], "new");
        assert_eq!(sent["content"][0]["text"], msg.text);
        gw.audit.record("info","timeline-dsh","dsh","已删除的目录",
            Some(json!({"chatKey":key,"sessionId":"gone","workspacePath":dir.path().join("missing"),"messageIds":["missing"]}))).await;
        msg.quote_msg_id = Some("missing".into());
        gw.handle_inbound_message(legacy(msg.clone())).await;
        assert!(gw.pending_route_views().is_empty());
        assert!(gw.audit.list_recent(1, Some("timeline-control"))[0]
            .summary
            .contains("原目录也不可用"));
        msg.quote_msg_id = Some("unknown".into());
        gw.handle_inbound_message(legacy(msg)).await;
        assert!(gw.pending_route_views().is_empty());
        assert_eq!(
            gw.desktop_binding(ASSISTANT).unwrap().session_id.as_deref(),
            Some("new")
        );
        assert!(recorded.try_recv().is_err());
        bridge.abort();
        gw.stop().await;
    }
}
