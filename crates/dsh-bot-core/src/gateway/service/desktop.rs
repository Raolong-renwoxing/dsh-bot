//! Desktop controls always address the same binding as the message composer.
use super::*;
use crate::bots::PermissionPresetId;
use crate::dsh::{DshSessionSummary, DshSkill};
use anyhow::ensure;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSession {
    pub bot_id: String,
    pub session_id: String,
    pub title: String,
    pub cwd: Option<String>,
    pub permission_preset: Option<String>,
    pub plan_mode: Option<bool>,
    pub plan_pending: bool,
    pub running: bool,
    pub children: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopGuide {
    pub id: String,
    pub bot_id: String,
    pub question: String,
    pub can_back: bool,
    pub options: Vec<(String, String)>,
}

impl DesktopGuide {
    pub(super) fn from_state(state: &GuideState, bot_id: String) -> Self {
        let question = match state.step {
            GuideStep::Project => "在哪个项目里工作？",
            GuideStep::SessionMode => "要从哪里开始？",
            GuideStep::SessionPick => "继续哪个对话？",
            GuideStep::Model => "用哪个模型？",
            GuideStep::Effort => "希望助手思考多久？",
            GuideStep::Confirm => "确认对话",
        };
        let options = state.options.iter().map(|option| match option {
            GuideOption::Workspace(w) => (w.name.clone(), w.path.clone()),
            GuideOption::New => ("新建对话".into(), "从空白对话开始".into()),
            GuideOption::History => ("继续历史对话".into(), "接着之前的进度工作".into()),
            GuideOption::Session(s) => (if s.title.is_empty() {"未命名对话".into()} else {s.title.clone()}, s.cwd.clone().unwrap_or_default()),
            GuideOption::DefaultModel => ("使用默认模型".into(), "推荐，沿用当前设置".into()),
            GuideOption::DefaultEffort => ("默认".into(), "由模型决定".into()),
            GuideOption::Model(m) => (m.name.clone(), m.key.clone()),
            GuideOption::Effort(level) => (
                EFFORT_LEVELS.iter().find(|(key, _)| key == level)
                    .map(|(_, name)| name.to_string()).unwrap_or_else(|| level.clone()),
                String::new()
            ),
        }).collect();
        Self { id: state.view_id.clone(), bot_id, question: question.into(), can_back: !state.history.is_empty(), options }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionAction {
    New { path: String, confirmed: bool, permission: PermissionPresetId },
    Permission { preset: PermissionPresetId, previous: Option<String>, confirmed: bool },
    Plan { enabled: bool },
    Rename { title: String },
}

fn session_views(
    list: &[DshSessionSummary],
    bindings: Vec<ChatBinding>,
    awaiting: &HashSet<String>,
) -> Vec<DesktopSession> {
    let by_id: HashMap<_, _> = list.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut children: HashMap<&str, Vec<String>> = HashMap::new();
    for child in list.iter().filter(|s| s.is_subagent && s.active) {
        let mut parent = child.parent_session_id.as_deref();
        let mut visited = HashSet::new();
        while let Some(id) = parent {
            if !visited.insert(id) { break; }
            match by_id.get(id) {
                Some(s) if s.is_subagent => parent = s.parent_session_id.as_deref(),
                _ => {
                    children.entry(id).or_default().push(child.title.clone());
                    break;
                }
            }
        }
    }
    let mut seen = HashSet::new();
    // BotRegistry returns newest first. Never pick a stale chat when the newest has no session.
    bindings.into_iter().filter(|b| seen.insert(b.bot_id.clone())).filter_map(|b| {
        let session_id = b.session_id?;
        let summary = by_id.get(session_id.as_str()).copied();
        let children = children.get(session_id.as_str()).cloned().unwrap_or_default();
        Some(DesktopSession {
            bot_id: b.bot_id,
            title: summary.map(|s| s.title.clone()).unwrap_or_else(|| "当前对话".into()),
            cwd: summary.and_then(|s| s.cwd.clone()).or(b.workspace_path).or(b.override_cwd),
            plan_mode: summary.and_then(|s| s.plan_mode),
            plan_pending: summary.is_some_and(|s| s.plan_pending),
            permission_preset: summary.and_then(|s| s.permission_preset.clone()),
            running: summary.is_some_and(|s| s.active) || awaiting.contains(&session_id) || !children.is_empty(),
            session_id,
            children,
        })
    }).collect()
}

impl GatewayService {
    pub(super) async fn desktop_guide_choice(
        &self,
        view_id: &str,
        binding: &ChatBinding,
        msg: &WeComInboundMessage,
        channel: &Arc<WeComChannel>,
    ) -> Result<()> {
        let key = &binding.chat_key;
        let (state, label, cancel) = self.take_guide_choice(view_id, key, &msg.text)?;
        self.finish_guide_choice(state, label, cancel, key, msg, channel).await;
        Ok(())
    }

    pub(super) fn take_guide_choice(&self, view_id: &str, key: &str, text: &str) -> Result<(GuideState, String, bool)> {
        let mut guides = self.pending_guides.lock().unwrap();
        let current = guides.get(key)
            .filter(|g| g.view_id == view_id && g.expires_at > std::time::Instant::now())
            .ok_or_else(|| anyhow::anyhow!("这一步已处理或过期，请重新选择"))?;
        let mut state = current.clone();
        let mut cancel = false;
        let label = match parse_guide_reply(text, state.options.len()) {
            GuideReply::Select(index) => {
                let view = DesktopGuide::from_state(&state, String::new());
                ensure!(state.apply(index), "无效选项，请重新选择");
                view.options[index].0.clone()
            }
            GuideReply::Back if state.back() => "上一步".into(),
            GuideReply::Cancel => {
                cancel = true;
                "取消".into()
            }
            _ => anyhow::bail!("无效选项，请重新选择"),
        };
        guides.remove(key);
        Ok((state, label, cancel))
    }

    pub(super) async fn finish_guide_choice(
        &self, mut state: GuideState, label: String, cancel: bool, key: &str,
        msg: &WeComInboundMessage, channel: &Arc<WeComChannel>,
    ) {
        self.audit.record("info", "timeline-user", &msg.user_id, label,
            Some(json!({ "botId": surface_id(key), "chatKey": key }))).await;
        if cancel {
            if msg.raw_msg_type == "card_event" {
                self.record_control_result(msg, key, "已取消，未开启新对话。", true).await;
            } else {
                self.reply_control(msg, key, channel, "已取消，未开启新对话。").await;
            }
        } else {
            state.step = state.next_missing().unwrap_or(GuideStep::Confirm);
            // Only project and history selection need catalogs. Setting a model
            // or choosing a default does not require reloading all sessions.
            let (workspaces, sessions) = match state.step {
                GuideStep::Project | GuideStep::SessionPick => {
                    let (ws, sessions, _) = self.route_candidates(key).await;
                    (ws, sessions)
                }
                _ => (Vec::new(), Vec::new()),
            };
            self.render_guide(state, msg, key, channel, &workspaces, &sessions, None).await;
        }
        self.notify_state_changed("desktop-guide");
    }

    pub(super) fn desktop_guides(&self) -> Vec<DesktopGuide> {
        let bindings = self.surface_bindings();
        let guides = self.pending_guides.lock().unwrap();
        let routes = self.pending_route_confirmations.lock().unwrap();
        let mut seen = HashSet::new();
        bindings.into_iter().filter(|b| seen.insert(b.bot_id.clone())).filter_map(|b| {
            if let Some(p) = routes.get(&b.chat_key).filter(|p| !p.actionable && p.expires_at > std::time::Instant::now()) {
                return Some(DesktopGuide {id:p.confirm_id.clone(),bot_id:b.bot_id,question:p.heading.clone(),
                    options: cards::route_options(p)?, can_back:false});
            }
            let state = guides.get(&b.chat_key)?;
            (state.expires_at > std::time::Instant::now()).then(|| DesktopGuide::from_state(state, b.bot_id))
        }).collect()
    }

    pub(super) fn desktop_target(&self) -> (String, String, String) {
        match self.shared_peer.lock().unwrap().as_ref() {
            Some((id, user)) => (id.clone(), user.clone(), user.clone()),
            None => (LOCAL.into(), format!("desktop:{ASSISTANT}"), "desktop".into()),
        }
    }

    pub(super) fn desktop_chat_key(&self) -> String {
        let (channel, chat, _) = self.desktop_target();
        BotRegistry::make_chat_key(&channel, "single", &chat)
    }

    pub(super) fn desktop_binding(&self, bot_id: &str) -> Option<ChatBinding> {
        if bot_id != ASSISTANT { return None; }
        let (channel, chat, _) = self.desktop_target();
        let key = BotRegistry::make_chat_key(&channel, "single", &chat);
        self.bots.lock().unwrap().get_binding(&key)
            .filter(|b| b.channel_id == channel && b.chat_type == "single" && b.chat_id == chat)
    }

    pub(super) async fn session_snapshot(&self) -> (Vec<RunningSessionView>, Vec<DesktopSession>) {
        let list = if self.dsh.is_connected() {
            tokio::time::timeout(Duration::from_secs(4), self.dsh.session_activity())
                .await.ok().and_then(Result::ok).unwrap_or_default()
        } else { Vec::new() };
        let awaiting: HashSet<_> = self.dispatcher.active_session_ids().into_iter().collect();
        let bindings = self.surface_bindings();
        let sessions = session_views(&list, bindings, &awaiting);
        let mut running: Vec<_> = list.into_iter().filter(|s| s.active || awaiting.contains(&s.id))
            .map(|s| RunningSessionView {
                session_id: s.id,
                title: s.title,
                cwd: s.cwd,
                state: if s.active { "running" } else { "awaiting" }.into(),
                updated_at: s.updated_at,
            }).collect();
        for id in awaiting {
            if !running.iter().any(|r| r.session_id == id) {
                running.push(RunningSessionView {
                    session_id: id, title: "正在等待回复".into(), cwd: None,
                    state: "awaiting".into(), updated_at: None,
                });
            }
        }
        (running, sessions)
    }

    pub async fn desktop_sessions(&self) -> Vec<DesktopSession> {
        self.session_snapshot().await.1
    }

    fn check_target(&self, bot_id: &str, expected: Option<&str>) -> Result<Option<ChatBinding>> {
        ensure!(bot_id == ASSISTANT, "只能操作主助理当前对话");
        let binding = self.desktop_binding(bot_id);
        ensure!(binding.as_ref().and_then(|b| b.session_id.as_deref()) == expected,
            "当前对话已切换，请重新打开操作菜单");
        Ok(binding)
    }

    pub async fn desktop_skills(&self, bot_id: &str, session_id: &str) -> Result<Vec<DshSkill>> {
        self.check_target(bot_id, Some(session_id))?;
        self.dsh.session_skills(session_id).await
    }

    pub async fn desktop_session_action(
        &self, bot_id: &str, expected: Option<&str>, action: SessionAction,
    ) -> Result<()> {
        let _busy = self.session_change.try_lock().map_err(|_| anyhow::anyhow!("正在更改对话，请稍候"))?;
        ensure!(bot_id == ASSISTANT, "只能操作主助理当前对话");
        let bot = self.execution_profile();
        ensure!(bot.connector_id.as_deref() == Some("dsh"), "此助手未绑定 DSH");
        ensure!(bot.tool_groups.control, "此助手未开启控制权限，请在助手设置中查看");
        ensure!(self.dsh.is_connected(), "请先连接 DSH");
        let binding = self.check_target(bot_id, expected)?;
        let current = if let Some(id) = expected {
            let list = self.dsh.session_activity().await?;
            let current = list.iter().find(|s| s.id == id && !s.is_subagent);
            ensure!(current.is_some() || matches!(action, SessionAction::New { .. }), "原对话已不可用，请选择目录新建对话");
            if !matches!(action, SessionAction::Rename { .. }) {
                let awaiting = self.dispatcher.active_session_ids().into_iter().collect();
                let sessions = session_views(&list, binding.clone().into_iter().collect(), &awaiting);
                ensure!(!sessions.iter().any(|s| s.running), "请等待当前任务结束后再调整");
            }
            current.cloned()
        } else { None };
        let category = if matches!(action, SessionAction::New { .. }) { "timeline-control" } else { "session" };
        let (id, description) = match action {
            SessionAction::New { path, confirmed, permission } => {
                ensure!(confirmed && permission == bot.permission_preset, "请确认工作目录和权限");
                let dir = Path::new(&path);
                ensure!(dir.is_absolute() && dir.is_dir(), "所选文件夹已不可用，请重新选择");
                let base = match binding {
                    Some(b) => b,
                    None => {
                        let (channel_id, chat_id, user_id) = self.desktop_target();
                        ChatBinding {
                            chat_key: BotRegistry::make_chat_key(&channel_id, "single", &chat_id),
                            channel_id, chat_type: "single".into(), chat_id,
                            user_id: Some(user_id), bot_id: bot.id.clone(),
                            session_id: None, previous_session_ids: Vec::new(), override_cwd: None, override_model: None,
                            workspace_id: None, workspace_path: None, harness_id: "dsh".into(),
                            last_route_at: None, updated_at: Utc::now().to_rfc3339(),
                        }
                    }
                };
                let key = &base.chat_key;
                ensure!(!self.pending_route_confirmations.lock().unwrap().get(key)
                    .is_some_and(|p| p.actionable && p.expires_at > std::time::Instant::now()),
                    "请先处理对话中的确认卡");
                ensure!(!self.pending_guides.lock().unwrap().get(key)
                    .is_some_and(|g| g.expires_at > std::time::Instant::now()),
                    "请先完成当前引导，或回复「取消」后再选择目录");
                self.check_target(bot_id, expected)?;
                let sid = self.create_session_in(&path, base, &bot).await?;
                (sid, format!("已在 {} 新建对话", dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy()))
            }
            other => {
                let session = current.ok_or_else(|| anyhow::anyhow!("先选择工作目录，新建一个对话"))?;
                let id = session.id;
                let message = match other {
                    SessionAction::Permission { preset, previous, confirmed } => {
                        ensure!(confirmed && previous == session.permission_preset, "权限状态已变化，请重新确认");
                        let catalog = self.dsh.permission_presets_catalog().await?;
                        ensure!(catalog.iter().any(|p| p.id == preset.as_str()), "DSH 未提供此权限，请刷新后重试");
                        self.check_target(bot_id, Some(&id))?;
                        self.dsh.permission_presets_set(&id, preset.as_str()).await?;
                        format!("已更改当前对话权限 · {}", preset.as_str())
                    }
                    SessionAction::Plan { enabled } => {
                        ensure!(!session.plan_pending, "计划模式正在切换，请稍候");
                        self.check_target(bot_id, Some(&id))?;
                        self.dsh.commands_execute(&id, if enabled { "/plan" } else { "/plan off" }).await?;
                        if enabled { "已请求开启计划模式" } else { "已请求退出计划模式" }.into()
                    }
                    SessionAction::Rename { title } => {
                        let title = title.trim();
                        ensure!(!title.is_empty() && title.chars().count() <= 80 && !title.contains(char::is_control),
                            "请输入 1 到 80 个字符的标题");
                        self.check_target(bot_id, Some(&id))?;
                        self.dsh.session_rename(&id, title).await?;
                        "已修改对话标题".into()
                    }
                    SessionAction::New { .. } => unreachable!(),
                };
                (id, message)
            }
        };
        self.audit.record("info", category, "desktop-ui", description,
            Some(json!({ "botId": bot_id, "chatKey": self.desktop_chat_key(), "sessionId": id }))).await;
        self.notify_state_changed("session-change");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsh::client::parse_session_list;

    fn binding(bot: &str, id: &str) -> ChatBinding {
        serde_json::from_value(json!({
            "chatKey": MAIN_CHAT, "channelId": LOCAL,
            "chatType": "single", "chatId": "desktop:__assistant__", "botId": bot,
            "sessionId": id, "updatedAt": "2026-12-20T12:00:00Z"
        })).unwrap()
    }

    #[test]
    fn desktop_groups_active_descendants_by_current_chat() {
        let list = parse_session_list(&json!({"items":[
            {"id":"main","title":"调研发布计划"},
            {"id":"other","title":"其他窗口","running":true},
            {"id":"one","origin":"subagent","parentSessionId":"main","running":true,"title":"美国模型"},
            {"id":"two","origin":"subagent","parentSessionId":"one","running":true,"title":"发布时间"},
            {"id":"done","origin":"subagent","parentSessionId":"main","running":false},
            {"id":"unrelated","origin":"subagent","parentSessionId":"other","running":true},
            {"id":"loop","origin":"subagent","parentSessionId":"loop","running":true}
        ]}), 100);
        let rows = session_views(&list, vec![binding("a","main"),binding("a","other"),binding("b","new")],
            &HashSet::from(["new".to_owned()]));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "调研发布计划");
        assert_eq!(rows[0].children, ["美国模型", "发布时间"]);
        assert!(rows[0].running && rows[1].running);
        assert!(rows[1].children.is_empty());
    }

    #[tokio::test]
    async fn desktop_guide_click_advances_once_and_keeps_the_task() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().to_path_buf())).unwrap();
        let channel: WeComChannelConfig = serde_json::from_value(json!({
            "id": "local", "name": "local", "enabled": false, "defaultBotId": "main"
        })).unwrap();
        gw.sync_channels(std::slice::from_ref(&channel)).await.unwrap();
        gw.config.write().await.channels = vec![channel];
        let b = binding("main", "s");
        gw.bots.lock().unwrap().upsert_binding(b.clone()).unwrap();
        let state = GuideState {
            view_id: "g1".into(),
            task: Some("测试任务".into()),
            options: vec![GuideOption::Workspace(WorkspaceRef::new(None,"测试项目".into(),"/demo".into()))],
            ..Default::default()
        };
        gw.pending_guides.lock().unwrap().insert(b.chat_key, state);
        assert!(gw.desktop_input(ASSISTANT, "2", Some("g1")).await.is_err());
        assert!(gw.desktop_input(ASSISTANT, "1", Some("old")).await.is_err());
        gw.desktop_input(ASSISTANT, "1", Some("g1")).await.unwrap();
        assert!(gw.desktop_input(ASSISTANT, "1", Some("g1")).await.is_err());
        let steps = gw.desktop_guides();
        assert_eq!(steps.len(), 1);
        assert!(steps[0].can_back);
        assert_eq!(steps[0].options[1].0, "新建对话");
        assert_eq!(gw.audit.list_recent(1, Some("timeline-user"))[0].summary, "测试项目");
        gw.desktop_input(ASSISTANT, "2", Some(&steps[0].id)).await.unwrap();
        assert!(gw.desktop_guides().is_empty());
        let cards = gw.pending_route_views();
        assert_eq!(cards.len(), 1);
        assert!(cards[0].heading.contains("测试任务"));
        assert!(cards[0].heading.contains("测试项目"));
    }

    #[test]
    fn desktop_rejects_unknown_or_unconfirmed_control_payloads() {
        assert!(serde_json::from_value::<SessionAction>(json!({"kind":"permission","preset":"auto","confirmed":true})).is_err());
        assert!(serde_json::from_value::<SessionAction>(json!({"kind":"new","path":"/tmp","permission":"read-only"})).is_err());
        assert!(serde_json::from_value::<SessionAction>(json!({"kind":"plan","enabled":true})).is_ok());
    }
}
