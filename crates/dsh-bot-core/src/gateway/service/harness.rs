//! The assistant owns a conversation, never a DSH profile. Only the
//! connector owner supplies execution settings and receives DSH calls.
use super::*;
use crate::bots::PermissionPresetId;

pub(super) const LOCAL: &str = "__local__";
pub(super) const ASSISTANT: &str = "__assistant__";
pub(super) const MAIN_CHAT: &str = "__local__:single:desktop:__assistant__";

pub(super) fn surface_id(key: &str) -> String {
    if key == MAIN_CHAT { return ASSISTANT.into(); }
    // Separate memory and audit scopes without using untrusted chat IDs as paths.
    use sha2::{Digest, Sha256};
    format!("wecom-{}", hex::encode(Sha256::digest(key.as_bytes())))
}

// Inert adapter for the shared inbound pipeline. No credentials, socket,
// channel registration or fallback to another user's WeCom account.
struct Local;
#[async_trait]
impl WeComCallbacks for Local {
    async fn on_message(&self, _: WeComInboundMessage) {}
    async fn on_card_event(&self, _: WeComCardEvent) {}
    async fn on_enter_chat(&self, _: WeComEnterChatEvent) {}
    fn on_status_change(&self, _: ChannelStatusSnapshot) {}
}

pub(super) fn local_adapter(dir: &Path) -> Result<Arc<WeComChannel>> {
    Ok(WeComChannel::new(
        serde_json::from_value(json!({
            "id": LOCAL, "name": "桌面端", "enabled": false
        }))?,
        dir.into(),
        Arc::new(Local),
    ))
}

#[derive(Debug, Clone)]
pub(super) enum Tool {
    Projects,
    History,
    Models,
    Effort,
    Permissions,
    Plans,
    Skills,
    Current,
    Running,
    Stop,
    Preset(PermissionPresetId),
    Plan(bool),
    Skill(String, String),
}

impl Tool {
    pub(super) fn label(&self) -> (String, String) {
        use Tool::*;
        let (title, detail) = match self {
            Projects => ("选择项目", "切换目录或新建对话"),
            History => ("历史对话", "接着上次的进度工作"),
            Models => ("选择模型", "查看可用模型和提供商"),
            Effort => ("思考强度", "调节速度和推理深度"),
            Permissions => ("对话权限", "选择允许访问的范围"),
            Plans => ("计划模式", "先看方案或直接执行"),
            Skills => ("使用技能", "从当前项目选择技能"),
            Current => ("当前对话", "查看项目、会话和模型"),
            Running => ("任务进度", "查看正在执行的工作"),
            Stop => ("停止任务", "停止当前对话的任务"),
            Preset(PermissionPresetId::ReadOnly) => ("只读", "允许查看，禁止修改"),
            Preset(PermissionPresetId::WorkspaceWrite) => ("工作区内修改", "允许修改项目文件"),
            Preset(PermissionPresetId::DangerFullAccess) => {
                ("完全访问", "高风险，可修改工作区以外的文件")
            }
            Plan(true) => ("开启计划模式", "先制定方案"),
            Plan(false) => ("退出计划模式", "按当前权限执行"),
            Skill(name, detail) => return (name.clone(), detail.clone()),
        };
        (title.into(), detail.into())
    }
}

impl GatewayService {
    pub(super) fn surface_bindings(&self) -> Vec<ChatBinding> {
        self.desktop_binding(ASSISTANT).into_iter().map(|mut b| {
            b.bot_id = ASSISTANT.into();
            b
        }).collect()
    }

    pub(super) fn execution_profile(&self) -> BotProfile {
        let registry = self.bots.lock().unwrap();
        registry.connector_owner("dsh").unwrap_or_else(|| registry.get_main_bot())
    }

    pub(super) fn prepare_assistant_chat(&self, msg: &WeComInboundMessage, key: &str) -> Result<()> {
        let owner = self.execution_profile();
        let mut binding = self.get_or_create_binding(msg, key, &owner);
        if binding.bot_id != owner.id {
            anyhow::ensure!(!self.questions.has_pending_for_chat(key) && !self.approvals.has_pending_for_chat(key),
                "请先处理原连接器的待办");
            binding.bot_id = owner.id;
            binding.session_id = None;
            binding.override_model = None;
            binding.workspace_path = None;
            binding.workspace_id = None;
            binding.override_cwd = None;
            self.bots.lock().unwrap().upsert_binding(binding)?;
            self.pending_guides.lock().unwrap().remove(key);
            self.pending_route_confirmations.lock().unwrap().remove(key);
        }
        Ok(())
    }

    pub(super) async fn handle_page_request(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        let Some(page) = msg
            .text
            .trim()
            .strip_prefix('第')
            .and_then(|v| v.strip_suffix('页'))
            .and_then(|p| p.parse::<usize>().ok())
            .and_then(|p| p.checked_sub(1))
        else {
            return false;
        };
        let id = self
            .pending_guides
            .lock()
            .unwrap()
            .get(key)
            .map(|g| g.view_id.clone())
            .or_else(|| {
                self.pending_route_confirmations
                    .lock()
                    .unwrap()
                    .get(key)
                    .filter(|p| !p.actionable)
                    .map(|p| p.confirm_id.clone())
            });
        if let Some(card) = id.and_then(|id| self.choice_page(key, &id, page)) {
            let text = cards::page_fallback(&card);
            self.send_choice_card(msg, key, ch, card, text).await;
        } else {
            self.reply_control(msg, key, ch, "没有这一页，请重新选择。")
                .await;
        }
        true
    }

    pub(super) async fn handle_harness(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) -> bool {
        let raw = msg
            .text
            .trim()
            .trim_end_matches(['。', '？', '！', '?', '!']);
        let text = raw
            .trim_start_matches("请")
            .trim_start_matches("帮我")
            .trim_start_matches("打开")
            .trim();
        let compact = text.to_ascii_lowercase().replace(' ', "");
        if matches!(text, "你好" | "您好" | "在吗" | "嗨" | "你是谁" | "你好呀")
        {
            self.reply_control(msg,key,ch,"你好，想完成什么？可以直接说「帮我检查登录页」，我会先确认项目和任务，再交给 DSH。发「菜单」也可以直接选择操作。").await;
            return true;
        }
        if [
            "用codex",
            "让codex",
            "调用codex",
            "使用codex",
            "交给codex",
            "codex帮",
            "用claudecode",
            "让claudecode",
            "使用claudecode",
            "调用claudecode",
        ]
        .iter()
        .any(|s| compact.starts_with(s))
        {
            self.reply_control(
                msg,
                key,
                ch,
                "这个连接器尚未接入。当前可以用 DSH，任务还没有发送。",
            )
            .await;
            return true;
        }
        let bot = self.execution_profile();
        if bot.connector_id.as_deref() != Some("dsh") {
            self.reply_control(
                msg,
                key,
                ch,
                "此助手未绑定可用连接器，请在桌面端检查连接器设置。",
            )
            .await;
            return true;
        }
        match text {
            "菜单" | "选项" | "帮助" | "功能" | "操作" | "DSH" | "dsh" | "有哪些操作"
            | "连接器" | "/help" => self.show_tools(msg, key, ch).await,
            "任务进度" | "停止任务" | "换个项目" | "选择项目" | "项目列表" | "切换项目" | "项目" | "历史对话"
            | "继续上次对话" | "换个模型" | "选择模型" | "模型" | "思考强度" | "模型强度" =>
            {
                let decision = match text {
                    "任务进度" => RouteDecision::ListRunning,
                    "停止任务" => RouteDecision::StopCurrent,
                    "历史对话" | "继续上次对话" => RouteDecision::ListSessions,
                    "换个模型" | "选择模型" | "模型" => RouteDecision::ListModels,
                    "思考强度" | "模型强度" => RouteDecision::ListEfforts,
                    _ => RouteDecision::ListWorkspaces,
                };
                let (ws, sessions, _) = self.route_candidates(key).await;
                self.execute_route_decision(decision, msg, key, ch, &ws, &sessions, false, false)
                    .await;
            }
            "权限" | "对话权限" | "切换权限" | "修改权限" | "设置权限" => {
                self.show_settings(Tool::Permissions, msg, key, ch).await
            }
            "计划模式" | "开启计划模式" | "退出计划模式" | "关闭计划模式" => {
                self.show_settings(Tool::Plans, msg, key, ch).await
            }
            "技能" | "技能列表" | "有哪些技能" | "使用技能" | "选择技能" => {
                self.show_settings(Tool::Skills, msg, key, ch).await
            }
            _ => return false,
        }
        true
    }

    async fn tool_menu(
        &self,
        tools: Vec<Tool>,
        title: &str,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        if tools.is_empty() {
            self.reply_control_result(
                msg,
                key,
                ch,
                "当前对话没有可用选项，请检查 DSH 连接或切换项目。",
                false,
            )
            .await;
            return;
        }
        self.store_pending_confirmation_with_opts(
            msg,
            key,
            ch,
            tools.into_iter().map(PendingRouteCandidate::Tool).collect(),
            None,
            false,
            title,
            None,
            true,
        )
        .await;
    }

    pub(super) async fn show_tools(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        use Tool::*;
        self.tool_menu(
            vec![
                Projects,
                History,
                Models,
                Effort,
                Permissions,
                Plans,
                Skills,
                Current,
                Running,
                Stop,
            ],
            "想让 DSH 做什么？",
            msg,
            key,
            ch,
        )
        .await;
    }

    pub(super) async fn show_settings(
        &self,
        tool: Tool,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
    ) {
        use Tool::*;
        let sid = self
            .bots
            .lock()
            .unwrap()
            .get_binding(key)
            .and_then(|b| b.session_id);
        let Some(sid) = sid else {
            let state = GuideState {
                after_open: Some(match tool {
                    Permissions => AfterOpen::Permissions,
                    Plans => AfterOpen::Plans,
                    Skills => AfterOpen::Skills,
                    _ => return,
                }),
                model: ModelChoice::Default { known: None },
                effort: EffortChoice::Default,
                ..Default::default()
            };
            let (ws, sessions, _) = self.route_candidates(key).await;
            self.start_guide(state, msg, key, ch, &ws, &sessions, None)
                .await;
            return;
        };
        let (title, tools) = match tool {
            Permissions => (
                "允许在什么范围内工作？",
                self.dsh
                    .permission_presets_catalog()
                    .await
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|p| PermissionPresetId::parse_str(&p.id).map(Preset))
                    .collect(),
            ),
            Plans => ("如何处理接下来的任务？", vec![Plan(true), Plan(false)]),
            Skills => (
                "选择要使用的技能",
                self.dsh
                    .session_skills(&sid)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| Skill(s.name, s.when_to_use.unwrap_or(s.description)))
                    .collect(),
            ),
            _ => return,
        };
        if self
            .bots
            .lock()
            .unwrap()
            .get_binding(key)
            .and_then(|b| b.session_id)
            .as_ref()
            != Some(&sid)
        {
            return;
        }
        self.tool_menu(tools, title, msg, key, ch).await;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_tool(
        &self,
        tool: &Tool,
        p: &PendingRouteConfirmation,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
        ws: &[WorkspaceRef],
        sessions: &[SessionRef],
    ) {
        use Tool::*;
        let decision = match tool {
            Projects => RouteDecision::ListWorkspaces,
            History => RouteDecision::ListSessions,
            Models => RouteDecision::ListModels,
            Effort => RouteDecision::ListEfforts,
            Current => RouteDecision::QueryCurrent,
            Running => RouteDecision::ListRunning,
            Permissions | Plans | Skills => {
                return self.show_settings(tool.clone(), msg, key, ch).await
            }
            Stop | Preset(_) | Plan(_) | Skill(..) => {
                let Some(sid) = &p.session_id else {
                    self.reply_control_result(msg, key, ch, "还没有正在使用的对话。", false)
                        .await;
                    return;
                };
                let b = self.bots.lock().unwrap().get_binding(key);
                let owner = self.execution_profile();
                if !owner.tool_groups.control {
                    self.reply_control_result(msg, key, ch, "此连接器未开启控制权限。", false)
                        .await;
                    return;
                }
                if !p.actionable {
                    let (name, desc) = tool.label();
                    let cwd = b.and_then(|b| b.workspace_path).unwrap_or_default();
                    let heading = format_confirm_heading(
                        &format!("{name} · {desc}"),
                        &format!("DSH · {cwd} · {sid}"),
                    );
                    self.store_pending_confirmation(
                        msg,
                        key,
                        ch,
                        vec![PendingRouteCandidate::Tool(tool.clone())],
                        None,
                        matches!(tool, Preset(PermissionPresetId::DangerFullAccess)),
                        &heading,
                    )
                    .await;
                    return;
                }
                if let Skill(name, _) = tool {
                    self.deliver_routed_task(&format!("/{name}"), msg).await;
                    return;
                }
                if matches!(tool, Stop) {
                    RouteDecision::StopCurrent
                } else {
                    let result = self.apply_setting(key, sid, tool).await;
                    match result {
                        Ok(()) if msg.raw_msg_type == "card_event" => self.notify_state_changed("setting"),
                        Ok(()) => {
                            self.reply_control_result(
                                msg,
                                key,
                                ch,
                                &format!("已提交设置 · {}", tool.label().0),
                                true,
                            )
                            .await
                        }
                        Err(e) => {
                            self.reply_control_result(
                                msg,
                                key,
                                ch,
                                &format!("设置未完成，{e}"),
                                false,
                            )
                            .await
                        }
                    }
                    return;
                }
            }
        };
        self.execute_route_decision(decision, msg, key, ch, ws, sessions, false, false)
            .await;
    }

    async fn apply_setting(&self, key: &str, sid: &str, tool: &Tool) -> Result<()> {
        let _guard = self.session_change.lock().await;
        let list = self.dsh.session_activity().await?;
        let session = list
            .iter()
            .find(|s| s.id == sid && !s.is_subagent)
            .ok_or_else(|| anyhow::anyhow!("对话已失效"))?;
        anyhow::ensure!(
            !session.active
                && !session.plan_pending
                && !self
                    .dispatcher
                    .active_session_ids()
                    .iter()
                    .any(|s| s == sid),
            "请等当前任务结束再调整"
        );
        anyhow::ensure!(
            self.bots
                .lock()
                .unwrap()
                .get_binding(key)
                .and_then(|b| b.session_id)
                .as_deref()
                == Some(sid),
            "对话已切换"
        );
        match tool {
            Tool::Preset(p) => self.dsh.permission_presets_set(sid, p.as_str()).await?,
            Tool::Plan(enabled) if session.plan_mode != Some(*enabled) => {
                self.dsh
                    .commands_execute(sid, if *enabled { "/plan" } else { "/plan off" })
                    .await?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_only_accepts_assistant_messages_and_choices() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().into())).unwrap();
        assert!(gw.list_channel_statuses().await.is_empty());
        gw.desktop_input(ASSISTANT, "你好", None).await.unwrap();
        assert!(gw.desktop_binding("main").is_none());
        gw.desktop_input(ASSISTANT, "/legacy 菜单", None).await.unwrap();
        assert!(gw.desktop_input("main", "菜单", None).await.is_err());
        let views = gw.desktop_guides();
        assert_eq!(views.len(), 1);
        let menu = views.iter().find(|v| v.bot_id == ASSISTANT).unwrap();
        assert_eq!(menu.options.len(), 10);
        assert!(gw.desktop_input("main", "8", Some(&menu.id)).await.is_err());
        gw.desktop_input(ASSISTANT, "8", Some(&menu.id))
            .await
            .unwrap();
        assert!(gw.desktop_guides().is_empty());
        assert!(gw
            .desktop_input(ASSISTANT, "8", Some(&menu.id))
            .await
            .is_err());
        assert_eq!(
            gw.audit.list_recent(1, None)[0].detail.as_ref().unwrap()["botId"],
            ASSISTANT
        );
        assert_eq!(gw.desktop_binding(ASSISTANT).unwrap().chat_key, MAIN_CHAT);
        assert!(gw.desktop_binding("main").is_none());
        assert!(gw.pending_route_views().is_empty());
    }

    #[tokio::test]
    async fn explicit_unavailable_connector_does_not_start_dsh() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().into())).unwrap();
        gw.desktop_input(ASSISTANT, "/legacy 帮我用 Codex 修复登录", None)
            .await
            .unwrap();
        assert!(gw.audit.list_recent(1, None)[0]
            .summary
            .contains("尚未接入"));
        assert!(gw.desktop_guides().is_empty());
        assert!(gw.pending_route_views().is_empty());
    }
}
