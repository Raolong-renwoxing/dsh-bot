//! WeCom controls share the pending state and option indices with the desktop.
use super::*;
use crate::wecom::clip_text;
use crate::wecom::format::CardLimits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Pick(usize),
    Page(usize),
    Back,
    Cancel,
    Approve,
}

pub(super) fn parse_key(key: &str) -> Option<(&str, Action)> {
    let (id, verb) = key.strip_prefix("route:")?.split_once(':')?;
    if id.is_empty() {
        return None;
    }
    let action = match verb {
        "approve" => Action::Approve,
        "cancel" => Action::Cancel,
        "back" => Action::Back,
        v if v.starts_with("page:") => Action::Page(v[5..].parse().ok()?),
        v => Action::Pick(v.strip_prefix("pick:")?.parse().ok()?),
    };
    Some((id, action))
}

fn button(id: &str, verb: &str, label: &str, primary: bool) -> TemplateCardAction {
    TemplateCardAction {
        key: format!("route:{id}:{verb}"),
        text: clip_text(label, CardLimits::BUTTON_TEXT),
        style: if primary { "primary" } else { "default" }.into(),
    }
}

pub(crate) fn menu(
    id: &str,
    title: &str,
    context: &str,
    options: &[(String, String)],
    back: bool,
    page: usize,
) -> Option<SimpleTemplateCardSpec> {
    let size = CardLimits::PAGE;
    let pages = options.len().div_ceil(size);
    if page >= pages {
        return None;
    }
    let start = page * size;
    let mut actions = Vec::new();
    let mut fields = Vec::new();
    for (i, (name, detail)) in options.iter().enumerate().skip(start).take(size) {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let label = if name.is_empty() { "未命名" } else { &name };
        let numbered = !detail.is_empty() || label.chars().count() > CardLimits::BUTTON_TEXT;
        let text = if numbered {
            let value = if detail.is_empty() {
                label.to_string()
            } else {
                format!("{label} · {detail}")
            };
            fields.push(TemplateCardField {
                key: (i + 1).to_string(),
                value,
            });
            format!("{} {label}", i + 1)
        } else {
            label.to_owned()
        };
        actions.push(button(id, &format!("pick:{i}"), &text, true));
    }
    let mut selection = vec![];
    if actions.len() + 1 + usize::from(back) + usize::from(page > 0) + usize::from(page + 1 < pages)
        > CardLimits::BUTTONS
    {
        selection = std::mem::take(&mut actions);
        fields.clear();
        for (i, option) in selection.iter_mut().enumerate() {
            let (label, detail) = &options[start + i];
            let suffix = if detail.is_empty() {
                String::new()
            } else {
                format!(" · {detail}")
            };
            option.text = format!("{}. {label}{suffix}", start + i + 1);
        }
        actions.push(button(id, "submit", "确认选择", true));
    }
    let mut subtitle = context.to_owned();
    if pages > 1 {
        subtitle = format!("第 {} / {pages} 页  {context}", page + 1);
        if page > 0 {
            actions.push(button(id, &format!("page:{}", page - 1), "上一页", false));
        }
        if page + 1 < pages {
            actions.push(button(id, &format!("page:{}", page + 1), "下一页", false));
        }
    }
    if back {
        actions.push(button(id, "back", "上一步", false));
    }
    actions.push(button(id, "cancel", "取消", false));
    Some(SimpleTemplateCardSpec {
        title: title.into(),
        subtitle: Some(subtitle),
        body: None,
        task_id: id.into(),
        source_desc: Some("主助理".into()),
        source_desc_color: Some(1),
        danger: false,
        fields,
        actions,
        selection,
        links: vec![],
        footer: None,
    })
}

pub(super) fn guide(state: &GuideState, page: usize) -> Option<SimpleTemplateCardSpec> {
    let view = DesktopGuide::from_state(state, String::new());
    let mut options = view.options;
    for (opt, (label, detail)) in state.options.iter().zip(&mut options) {
        match opt {
            GuideOption::History
            | GuideOption::New
            | GuideOption::DefaultModel
            | GuideOption::DefaultEffort => detail.clear(),
            GuideOption::Session(_) => detail.clear(),
            GuideOption::Model(m) => *detail = m.key.clone(),
            GuideOption::Effort(level) => {
                *label = match level.as_str() {
                    "low" => "低 · 快速",
                    "medium" => "中 · 均衡",
                    "high" => "高 · 深入",
                    "max" => "最高 · 充分思考",
                    _ => level,
                }
                .into()
            }
            _ => {}
        }
    }
    let title = if matches!(state.options.as_slice(), [GuideOption::New]) {
        "暂无历史对话，开始新对话？"
    } else {
        &view.question
    };
    let context = state
        .workspace
        .as_ref()
        .map(|w| w.name.as_str())
        .unwrap_or("选择后继续设置");
    menu(
        &state.view_id,
        title,
        context,
        &options,
        view.can_back,
        page,
    )
}

pub(super) fn route(p: &PendingRouteConfirmation, page: usize) -> Option<SimpleTemplateCardSpec> {
    if p.actionable {
        if page != 0 {
            return None;
        }
        let mut card = build_route_confirm_card(&p.confirm_id, &p.heading, p.guard_override);
        if let [PendingRouteCandidate::ReopenQuote(ws, _)] = p.candidates.as_slice() {
            card.title = "原对话已失效".into();
            card.subtitle = Some("新对话不会继承旧上下文".into());
            card.body = Some(format!("原目录：{}\n{}", ws.path,
                p.task.as_deref().map(|t| format!("新建后将执行：{}", summarize_task(t))).unwrap_or_default()));
            card.actions[0].text = "在原目录新建对话".into();
        }
        if let [PendingRouteCandidate::Guide(state)] = p.candidates.as_slice() {
            card.title = if state.task.is_some() { "确认交给 DSH？" } else { "确认对话设置？" }.into();
            card.source_desc = Some("主助理".into());
            card.subtitle = Some("确认后才会执行".into());
            card.fields = state
                .summary_lines()
                .iter()
                .filter_map(|line| {
                    let (key, value) = line.strip_prefix("- ")?.split_once('：')?;
                    (key != "任务").then(|| TemplateCardField {
                        key: key.into(),
                        value: strip_md_inline(value),
                    })
                })
                .collect();
            card.body = state.task.as_ref().map(|task| format!("任务：{task}"));
            card.actions[0].text = if state.task.is_some() { "确认执行" } else { "确认设置" }.into();
            if !state.history.is_empty() {
                card.actions
                    .insert(1, button(&p.confirm_id, "back", "上一步", false));
            }
        }
        return Some(card);
    }
    let options = route_options(p)?;
    menu(
        &p.confirm_id,
        &p.heading,
        "选择后继续",
        &options,
        false,
        page,
    )
}

pub(super) fn route_options(p: &PendingRouteConfirmation) -> Option<Vec<(String, String)>> {
    p.candidates
        .iter()
        .map(|c| match c {
            PendingRouteCandidate::Tool(t) => Some(t.label()),
            PendingRouteCandidate::ModelChoice {
                provider,
                model,
                name,
                ..
            } => Some((
                if name.is_empty() { model } else { name }.clone(),
                format!("{provider}/{model}"),
            )),
            PendingRouteCandidate::Model(m) => Some((m.name.clone(), m.key.clone())),
            PendingRouteCandidate::Workspace(w) => Some((w.name.clone(), w.path.clone())),
            PendingRouteCandidate::Session(s) => {
                Some((s.title.clone(), s.cwd.clone().unwrap_or_default()))
            }
            _ => None,
        })
        .collect()
}

// A replacement card can also be rejected. Keep global indices and omit
// navigation controls that would not be understood as text replies.
pub(crate) fn page_fallback(card: &SimpleTemplateCardSpec) -> String {
    let mut lines = vec![card.title.clone()];
    for action in &card.selection {
        lines.push(action.text.clone());
    }
    for action in &card.actions {
        if let Some((_, Action::Pick(index))) =
            parse_key(&action.key.replacen("question:", "route:", 1))
        {
            let number = (index + 1).to_string();
            let label = card
                .fields
                .iter()
                .find(|f| f.key == number)
                .map(|f| &f.value)
                .unwrap_or(&action.text);
            lines.push(format!("{number}. {label}"));
        }
    }
    for action in &card.actions {
        if let Some((_, Action::Page(p))) =
            parse_key(&action.key.replacen("question:", "route:", 1))
        {
            lines.push(format!("{}可回复「第{}页」", action.text, p + 1));
        }
    }
    lines.push(
        if card.actions.iter().any(|a| a.key.ends_with(":done")) {
            "多选可回复多个编号（如 1,3），或回复「取消」。"
        } else {
            "回复编号选择，或回复「取消」。"
        }
        .into(),
    );
    lines.join("\n")
}

impl GatewayService {
    pub(super) fn choice_page(
        &self,
        key: &str,
        id: &str,
        page: usize,
    ) -> Option<SimpleTemplateCardSpec> {
        let now = std::time::Instant::now();
        if id.starts_with("rt-") {
            let pending = self.pending_route_confirmations.lock().unwrap();
            let item = pending
                .get(key)
                .filter(|p| p.confirm_id == id && p.expires_at > now)?;
            return route(item, page);
        }
        let guides = self.pending_guides.lock().unwrap();
        let state = guides
            .get(key)
            .filter(|g| g.view_id == id && g.expires_at > now)?;
        guide(state, page)
    }

    pub(super) fn take_route_action(
        &self,
        key: &str,
        id: &str,
        action: Action,
    ) -> Option<PendingRouteConfirmation> {
        let mut pending = self.pending_route_confirmations.lock().unwrap();
        let p = pending
            .get(key)
            .filter(|p| p.confirm_id == id && p.expires_at > std::time::Instant::now())?;
        match action {
            Action::Cancel => (),
            Action::Approve if p.actionable && p.candidates.len() == 1 => (),
            Action::Pick(i) if !p.actionable && i < p.candidates.len() => (),
            Action::Back if matches!(p.candidates.as_slice(),[PendingRouteCandidate::Guide(g)] if !g.history.is_empty()) => {
                ()
            }
            _ => return None,
        }
        pending.remove(key)
    }

    pub(super) async fn send_choice_card(
        &self,
        msg: &WeComInboundMessage,
        key: &str,
        ch: &Arc<WeComChannel>,
        card: SimpleTemplateCardSpec,
        fallback: String,
    ) {
        self.record_sent(key, &fallback, MessageSource::Control);
        if msg.channel_id == LOCAL {
            return;
        }
        let channel = ch.clone();
        let chat_id = msg.chat_id.clone();
        let frame = msg.frame.clone();
        let send = async move {
            if let Err(err) = channel
                .send_card_with_fallback(&chat_id, &card, Some(&frame), Some(&fallback))
                .await
            {
                tracing::warn!("[gateway] failed to send choice card and fallback: {err}");
            }
        };
        if msg.raw_msg_type == "desktop" {
            tokio::spawn(send);
        } else {
            send.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wecom::{to_wecom_template_card, FrameHeaders, ReplyFrameRef};

    fn projects(count: usize) -> GuideState {
        GuideState {
            view_id: "step1".into(),
            options: (0..count)
                .map(|i| {
                    GuideOption::Workspace(WorkspaceRef::new(
                        None,
                        format!("项目{i}"),
                        format!("/repo/{i}"),
                    ))
                })
                .collect(),
            task: Some("整理周报".into()),
            ..Default::default()
        }
    }

    #[test]
    fn later_page_fallback_and_receipt_have_no_navigation_buttons() {
        let mut card = guide(&projects(12), 1).unwrap();
        let text = page_fallback(&card);
        assert!(text.contains("11. 项目10 · /repo/10"));
        assert!(!text.contains("下一页"));
        card.actions.clear();
        let receipt = to_wecom_template_card(&card);
        assert_eq!(receipt["card_type"], "text_notice");
        assert_eq!(receipt["card_action"]["type"], 1);
        assert!(receipt["card_action"]["url"].as_str().unwrap().starts_with("https://"));
        assert!(receipt.get("button_list").is_none());
    }

    #[test]
    fn every_choice_is_reachable_within_card_limits() {
        for count in 1..=31 {
            for back in [false, true] {
                let mut state = projects(count);
                if back {
                    state.history.push(GuideStep::Project);
                }
                let mut seen = vec![];
                for page in 0..count {
                    let card = guide(&state, page).unwrap();
                    assert!(card.actions.len() <= CardLimits::BUTTONS);
                    let json = to_wecom_template_card(&card);
                    assert_eq!(json["card_type"], "button_interaction");
                    assert_eq!(
                        json["button_list"].as_array().unwrap().len(),
                        card.actions.len()
                    );
                    let mut next = None;
                    if !card.selection.is_empty() {
                        assert_eq!(
                            json["button_selection"]["option_list"]
                                .as_array()
                                .unwrap()
                                .len(),
                            card.selection.len()
                        );
                    }
                    for btn in card.actions.into_iter().chain(card.selection) {
                        if btn.key.ends_with(":submit") {
                            continue;
                        }
                        let (id, action) = parse_key(&btn.key).unwrap();
                        assert_eq!(id, state.view_id);
                        match action {
                            Action::Pick(i) => seen.push(i),
                            Action::Page(i) => {
                                if i > page {
                                    next = Some(i)
                                }
                            }
                            Action::Back => assert!(back),
                            Action::Cancel => (),
                            Action::Approve => panic!("menu must not approve a task"),
                        }
                    }
                    assert_eq!(seen.len(), count.min(10 * (page + 1)));
                    if next.unwrap_or(0) == 0 {
                        break;
                    }
                    assert_eq!(next, Some(page + 1));
                }
                assert_eq!(seen, (0..count).collect::<Vec<_>>());
                assert!(guide(&state, usize::MAX).is_none());
            }
        }
    }

    fn click(id: &str, verb: &str) -> WeComCardEvent {
        WeComCardEvent {
            channel_id: "local".into(),
            msg_id: "event".into(),
            chat_type: "single".into(),
            chat_id: "alice".into(),
            user_id: "alice".into(),
            event_key: format!("route:{id}:{verb}"),
            task_id: Some(id.into()),
            frame: ReplyFrameRef {
                headers: FrameHeaders {
                    req_id: "event-req".into(),
                },
            },
        }
    }

    async fn incoming(gw: &GatewayService, user: &str) -> WeComInboundMessage {
        let (_, mut msg) = gw.desktop_message("你好", "phone", &gw.desktop_chat_key()).await.unwrap();
        msg.channel_id = "local".into();
        msg.chat_id = user.into();
        msg.user_id = user.into();
        msg.raw_msg_type = "text".into();
        msg
    }

    #[tokio::test]
    async fn one_robot_shares_the_only_existing_dm_and_waits_for_selection_if_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().into())).unwrap();
        let input = |id: &str| -> WeComChannelUpsertInput {
            serde_json::from_value(json!({
                "id":id, "enabled":true, "name":"mock", "allowAllUsers":true,
                "groupPolicy":"allowlist", "groupAllowFrom":["team"]
            })).unwrap()
        };
        gw.upsert_channel(input("local")).await.unwrap();
        assert!(gw.upsert_channel(input("other")).await.is_err());
        let ch = gw.get_channel("local").await.unwrap();
        let mut frames = ch.capture_outbound().await;
        assert_eq!(gw.desktop_chat_key(), MAIN_CHAT);
        gw.desktop_input(ASSISTANT, "你好", None).await.unwrap();
        let mut group = incoming(&gw, "alice").await;
        group.chat_type = "group".into();
        group.chat_id = "team".into();
        gw.handle_inbound_message(group).await;
        assert!(gw.bots.lock().unwrap().get_binding("local:group:team").is_some());
        assert_eq!(gw.desktop_chat_key(), MAIN_CHAT);
        gw.handle_inbound_message(incoming(&gw,"alice").await).await;
        while frames.try_recv().is_ok() {}
        let key = "local:single:alice";
        assert_eq!(gw.get_overview().await.desktop_chat_keys[ASSISTANT], key);
        // Upgrade from a robot configured before desktop sharing existed.
        let reopened = GatewayService::new(Some(dir.path().into())).unwrap();
        let configs = reopened.config.read().await.channels.clone();
        assert!(configs[0].desktop_chat_id.is_none());
        reopened.sync_channels(&configs).await.unwrap();
        assert_eq!(reopened.desktop_chat_key(), key);
        assert_eq!(reopened.list_channel_statuses().await[0].direct_chat_ids, ["alice"]);
        assert!(gw.desktop_input_for(ASSISTANT,"旧草稿",None,MAIN_CHAT,"stale").await.is_err());
        assert!(gw.test_shared_chat("other").await.is_err());
        assert!(frames.try_recv().is_err());
        gw.desktop_input_for(ASSISTANT,"/legacy 菜单",None,key,"draft-1").await.unwrap();
        let echo = frames.recv().await.unwrap();
        assert_eq!(echo["body"]["chatid"], "alice");
        assert!(echo["body"]["markdown"]["content"].as_str().unwrap().contains("菜单"));
        let first = gw.desktop_guides().pop().unwrap();
        assert_eq!(first.bot_id, ASSISTANT);
        let mut group = click(&first.id, "cancel");
        group.chat_type = "group".into();
        gw.handle_card_event(group).await;
        assert_eq!(gw.desktop_guides()[0].id, first.id);
        gw.handle_card_event(click(&first.id, "cancel")).await;
        assert!(gw.desktop_guides().is_empty());
        assert!(gw.desktop_input(ASSISTANT,"1",Some(&first.id)).await.is_err());
        let (_, mut inbound) = gw.desktop_message("/legacy 菜单", "incoming", key).await.unwrap();
        inbound.raw_msg_type = "text".into();
        gw.handle_inbound_message(inbound).await;
        let guide = gw.desktop_guides().pop().unwrap();
        gw.desktop_input(ASSISTANT,"取消",Some(&guide.id)).await.unwrap();
        assert!(gw.desktop_guides().is_empty());
        let entries = gw.audit.list_recent(50, Some("timeline-user"));
        for id in ["draft-1","incoming"] {
            assert_eq!(entries.iter().filter(|e| e.detail.as_ref().is_some_and(|d|
                d["chatKey"] == key && d["messageId"] == id)).count(), 1);
        }
        gw.handle_inbound_message(incoming(&gw,"bob").await).await;
        let status = gw.list_channel_statuses().await.pop().unwrap();
        assert_eq!(status.direct_chat_ids.len(), 2);
        assert_eq!(status.desktop_chat_id, None);
        assert_eq!(gw.desktop_chat_key(), MAIN_CHAT);
        assert!(gw.desktop_input_for(ASSISTANT,"旧草稿",None,key,"stale").await.is_err());
        assert!(gw.test_shared_chat("local").await.is_err());
        let mut selection = input("local");
        selection.desktop_chat_id = Some("team".into());
        assert!(gw.upsert_channel(selection.clone()).await.is_err());
        selection.desktop_chat_id = Some("alice".into());
        gw.upsert_channel(selection).await.unwrap();
        assert_eq!(gw.desktop_chat_key(), key);
        let reopened = GatewayService::new(Some(dir.path().into())).unwrap();
        let configs = reopened.config.read().await.channels.clone();
        reopened.sync_channels(&configs).await.unwrap();
        assert_eq!(reopened.desktop_chat_key(), key);
        gw.delete_channel("local").await.unwrap();
        assert_eq!(gw.desktop_binding(ASSISTANT).unwrap().chat_key, MAIN_CHAT);
        assert!(gw.desktop_input_for(ASSISTANT,"旧草稿",None,key,"stale").await.is_err());
    }

    #[tokio::test]
    async fn wecom_walkthrough_rejects_stale_clicks_and_preserves_task_on_back() {
        let dir = tempfile::tempdir().unwrap();
        let gw = GatewayService::new(Some(dir.path().into())).unwrap();
        let channel: WeComChannelConfig = serde_json::from_value(json!({
            "id":"local","name":"local","enabled":true,"allowedUserIds":["alice"],
            "routingMode":"dedicated","defaultBotId":"other"
        }))
        .unwrap();
        gw.sync_channels(&[channel]).await.unwrap();
        let key = "local:single:alice";
        let channel = gw.get_channel("local").await.unwrap();
        assert_eq!(channel.current_config().default_bot_id, ASSISTANT);
        let mut frames = channel.capture_outbound().await;
        gw.handle_inbound_message(incoming(&gw,"bob").await).await;
        assert_eq!(gw.desktop_chat_key(), MAIN_CHAT);
        gw.prepare_assistant_chat(&incoming(&gw,"alice").await, key).unwrap();
        gw.refresh_shared_peer().await;
        assert_eq!(gw.desktop_chat_key(), key);
        let step = || gw.pending_guides.lock().unwrap().get(key).cloned().unwrap();
        gw.pending_guides
            .lock()
            .unwrap()
            .insert(key.into(), projects(8));
        let mut wrong = click("step1", "pick:0");
        wrong.task_id = Some("other".into());
        gw.handle_card_event(wrong).await;
        let mut unauthorized = click("step1", "pick:0");
        unauthorized.user_id = "other".into();
        gw.handle_card_event(unauthorized).await;
        gw.handle_card_event(click("step1", "pick:99")).await;
        gw.handle_card_event(click("step1", "page:1")).await;
        assert_eq!(step().view_id, "step1");
        gw.handle_card_event(click("step1", "pick:5")).await;
        let mode = step();
        assert_eq!(gw.desktop_guides()[0].id, mode.view_id);
        assert_eq!(mode.workspace.as_ref().unwrap().name, "项目5");
        gw.handle_card_event(click("step1", "pick:0")).await;
        assert_eq!(step(), mode);
        gw.handle_card_event(click(&mode.view_id, "pick:1")).await;
        let confirmation = gw.pending_route_confirmations.lock().unwrap()[key].confirm_id.clone();
        assert_eq!(gw.pending_route_views()[0].confirm_id, confirmation);
        assert!(gw.resolve_route_confirmation("stale", true).await.is_err());
        let card = gw.choice_page(key, &confirmation, 0).unwrap();
        assert_eq!(card.body.as_deref(), Some("任务：整理周报"));
        assert_eq!(card.actions[1].text, "上一步");
        assert!(gw
            .take_route_action(key, &confirmation, Action::Pick(0))
            .is_none());
        gw.handle_card_event(click(&confirmation, "back")).await;
        assert!(gw.pending_route_views().is_empty());
        assert_eq!(step().step, GuideStep::SessionMode);
        assert_eq!(step().task, mode.task);
        let id = step().view_id;
        gw.handle_card_event(click(&id, "cancel")).await;
        assert!(gw.pending_guides.lock().unwrap().is_empty());
        let mut sent = Vec::new();
        while let Ok(frame) = frames.try_recv() {
            if frame["cmd"] == "aibot_send_msg" {
                assert_eq!(frame["body"]["msgtype"], "template_card", "unexpected text: {frame}");
                sent.push(frame["body"]["template_card"]["task_id"].clone());
            } else {
                assert_eq!(frame["cmd"], "aibot_respond_update_msg");
            }
        }
        assert_eq!(sent, [json!(mode.view_id), json!(confirmation), json!(id)]);
        let mut expired = projects(8);
        expired.expires_at = std::time::Instant::now();
        gw.pending_guides
            .lock()
            .unwrap()
            .insert(key.into(), expired);
        assert!(gw.choice_page(key, "step1", 0).is_none());
        assert!(gw.take_guide_choice("step1", key, "1").is_err());

        gw.pending_guides.lock().unwrap().insert(key.into(), projects(8));
        gw.handle_card_event(click("step1", "pick:5")).await;
        gw.handle_card_event(click(&step().view_id, "pick:1")).await;
        let id = gw.pending_route_views()[0].confirm_id.clone();
        gw.resolve_route_confirmation(&id, false).await.unwrap();
        assert!(gw.take_route_action(key, &id, Action::Approve).is_none());
        assert!(gw.resolve_route_confirmation(&id, true).await.is_err());
    }
}
