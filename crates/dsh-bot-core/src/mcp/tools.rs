use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

use crate::bots::{BotActor, PermissionPresetId, ToolGroupKey, UpsertBotInput};
use crate::gateway::approval::{ApprovalDecision, ApprovalRequest};
use crate::gateway::workspace_guard::{
    evaluate_workspace_switch, is_permission_escalation, match_workspace_candidate,
    resolve_effective_cwd,
};
use crate::gateway::GatewayService;
use crate::memory::{MemoryAddress, MemoryScope};
use crate::schedule::{ScheduleCreateInput, SchedulePushMode, ScheduleRuleInput};

fn tool_def(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
        }
    })
}

/// Complete catalog of natural-language control, memory, schedule, and multi-bot collaboration tools.
pub fn list_mcp_tools() -> Vec<Value> {
    let sid_prop = json!({ "type": "string", "description": "可选：当前 DSH 会话 ID（见上下文块）" });
    vec![
        // ---- Control ----
        tool_def("dsh_status", "查看当前 DSH Bot 状态：Bot、会话、工作目录、模型、企微通道健康状态及待审批数量。", json!({ "session_id": sid_prop }), &[]),
        tool_def("dsh_list_workspaces", "列出 DSH 已注册的工作区以及 allowedWorkspaceRoots 白名单根目录下的项目文件夹。", json!({ "session_id": sid_prop }), &[]),
        tool_def("dsh_switch_workspace", "根据自然语言名称或路径切换工作区/项目目录（在目标目录创建并绑定新会话以确保写入边界一致；越界目录会自动向企微发送确认卡片）。", json!({
            "target": { "type": "string", "description": "工作区名称、项目目录名或绝对路径" },
            "session_id": sid_prop
        }), &["target"]),
        tool_def("dsh_list_models", "列出当前 DSH 已配置可用的所有模型。", json!({ "session_id": sid_prop }), &[]),
        tool_def("dsh_switch_model", "用自然语言或 model id 切换当前会话模型，可选同时设为该 Bot 的默认模型。", json!({
            "query": { "type": "string", "description": "模型名称、id 或关键词" },
            "set_as_bot_default": { "type": "boolean" },
            "session_id": sid_prop
        }), &["query"]),
        tool_def("dsh_list_sessions", "列出 DSH 最近的会话列表。", json!({ "limit": { "type": "number" }, "session_id": sid_prop }), &[]),
        tool_def("dsh_search_sessions", "按关键词搜索 DSH 历史会话内容。", json!({ "query": { "type": "string" }, "session_id": sid_prop }), &["query"]),
        tool_def("dsh_switch_session", "将当前企微聊天切换到指定 DSH 会话 ID。", json!({ "target_session_id": { "type": "string" }, "session_id": sid_prop }), &["target_session_id"]),
        tool_def("dsh_new_session", "为当前企微聊天开启全新干净会话（保留记忆与人设，清空当前上下文）。", json!({ "target": { "type": "string" }, "session_id": sid_prop }), &[]),
        tool_def("dsh_compact_session", "压缩当前会话上下文（调用 DSH 原生 /compact 命令）。", json!({ "session_id": sid_prop }), &[]),
        tool_def("dsh_stop_session", "中止指定运行中的 DSH 会话。", json!({ "target_session_id": { "type": "string" }, "session_id": sid_prop }), &[]),
        tool_def("dsh_set_permission_preset", "切换当前会话权限预设（read-only / workspace-write / danger-full-access）。提权操作会自动向企微发送确认卡片。", json!({
            "preset": { "type": "string", "enum": ["read-only", "workspace-write", "danger-full-access"] },
            "session_id": sid_prop
        }), &["preset"]),
        tool_def("dsh_send_file", "将本机文件（图片/视频/音频/文档）发送到当前企业微信聊天。", json!({
            "file_path": { "type": "string" },
            "caption": { "type": "string" },
            "session_id": sid_prop
        }), &["file_path"]),
        // ---- Memory ----
        tool_def("memory_list", "列出当前可见的 Markdown 分层记忆文件。", json!({ "session_id": sid_prop }), &[]),
        tool_def("memory_search", "按关键词打分检索可见记忆。", json!({ "query": { "type": "string" }, "limit": { "type": "number" }, "session_id": sid_prop }), &["query"]),
        tool_def("memory_read", "读取指定范围的 Markdown 记忆文件。", json!({
            "scope": { "type": "string", "enum": ["team", "bot", "chat"] },
            "bot_id": { "type": "string" },
            "topic": { "type": "string" },
            "session_id": sid_prop
        }), &["scope"]),
        tool_def("memory_save", "覆写保存一份 Markdown 记忆文件。", json!({
            "scope": { "type": "string", "enum": ["team", "bot", "chat"] },
            "content": { "type": "string" },
            "summary": { "type": "string" },
            "tags": { "type": "array", "items": { "type": "string" } },
            "bot_id": { "type": "string" },
            "topic": { "type": "string" },
            "session_id": sid_prop
        }), &["scope", "content"]),
        tool_def("memory_append", "向指定记忆文件追加一条带日期标记的事实/偏好。", json!({
            "scope": { "type": "string", "enum": ["team", "bot", "chat"] },
            "note": { "type": "string" },
            "tag": { "type": "string" },
            "bot_id": { "type": "string" },
            "topic": { "type": "string" },
            "session_id": sid_prop
        }), &["scope", "note"]),
        tool_def("memory_delete", "删除专题记忆或会话记忆文件（TEAM.md 不可删）。", json!({
            "scope": { "type": "string", "enum": ["bot", "chat"] },
            "bot_id": { "type": "string" },
            "topic": { "type": "string" },
            "session_id": sid_prop
        }), &["scope"]),
        // ---- Schedule ----
        tool_def("bot_schedule_list", "列出定时任务及其企微主动推送绑定。", json!({ "session_id": sid_prop }), &[]),
        tool_def("bot_schedule_create", "创建定时任务并默认绑定推送回当前企微聊天。", json!({
            "title": { "type": "string" },
            "prompt": { "type": "string" },
            "kind": { "type": "string", "enum": ["after", "at", "every", "daily", "weekly", "cron"] },
            "after_seconds": { "type": "number" },
            "at": { "type": "string" },
            "every_seconds": { "type": "number" },
            "time": { "type": "string" },
            "time_zone": { "type": "string" },
            "weekdays": { "type": "array", "items": { "type": "number" } },
            "expression": { "type": "string" },
            "push_mode": { "type": "string", "enum": ["summary", "full", "silent"] },
            "session_id": sid_prop
        }), &["title", "prompt", "kind"]),
        tool_def("bot_schedule_edit", "编辑或暂停/恢复定时任务。", json!({
            "id": { "type": "string" },
            "title": { "type": "string" },
            "prompt": { "type": "string" },
            "paused": { "type": "boolean" },
            "push_mode": { "type": "string", "enum": ["summary", "full", "silent"] },
            "session_id": sid_prop
        }), &["id"]),
        tool_def("bot_schedule_run", "立即运行一条定时任务。", json!({ "id": { "type": "string" }, "session_id": sid_prop }), &["id"]),
        tool_def("bot_schedule_delete", "删除一条定时任务及其企微推送绑定。", json!({ "id": { "type": "string" }, "session_id": sid_prop }), &["id"]),
        // ---- Multi-bot Collab ----
        tool_def("list_bots", "列出团队中所有持久 Bot。", json!({ "session_id": sid_prop }), &[]),
        tool_def("create_bot", "新建一个成员 Bot（仅 Main Bot 可调用，禁止授予 isMain 或 danger-full-access）。", json!({
            "name": { "type": "string" },
            "role": { "type": "string" },
            "description": { "type": "string" },
            "default_cwd": { "type": "string" },
            "soul": { "type": "string" },
            "session_id": sid_prop
        }), &["name"]),
        tool_def("update_bot", "更新成员 Bot 配置（仅 Main Bot 可调用）。", json!({
            "bot_id": { "type": "string" },
            "name": { "type": "string" },
            "role": { "type": "string" },
            "description": { "type": "string" },
            "soul": { "type": "string" },
            "session_id": sid_prop
        }), &["bot_id"]),
        tool_def("message_bot", "向另一名 Bot 委派协作任务（支持 sync / async，带 maxBotHops 防环保护）。", json!({
            "target_bot": { "type": "string", "description": "目标 Bot id 或名称" },
            "message": { "type": "string" },
            "mode": { "type": "string", "enum": ["sync", "async"] },
            "session_id": sid_prop
        }), &["target_bot", "message"]),
    ]
}

fn ensure_group(gw: &GatewayService, sid: Option<&str>, group: ToolGroupKey) -> Result<()> {
    let bot = gw.get_bot_for_session(sid);
    if !bot.tool_groups.is_enabled(group) {
        bail!("Bot「{}」未开启 {:?} 工具组，请在桌面端启用", bot.name, group);
    }
    Ok(())
}

fn parse_scope(raw: &str) -> Result<MemoryScope> {
    match raw {
        "team" => Ok(MemoryScope::Team),
        "bot" => Ok(MemoryScope::Bot),
        "chat" => Ok(MemoryScope::Chat),
        other => bail!("无效记忆 scope: {other}"),
    }
}

pub async fn call_mcp_tool(gw: &Arc<GatewayService>, name: &str, args: &Value) -> Result<Value> {
    let sid_opt = gw.resolve_active_session_id(args["session_id"].as_str());
    let sid = sid_opt.as_deref();
    if sid.into_iter().chain(args["target_session_id"].as_str()).any(|id| gw.is_main_chat(id.trim())) {
        bail!("主聊天不接受执行会话操作");
    }
    let meta = gw.get_session_meta(sid);
    let bot = gw.get_bot_for_session(sid);
    let actor = BotActor::Bot {
        bot_id: bot.id.clone(),
        is_main: bot.is_main,
    };

    match name {
        // ---- Control ----
        "dsh_status" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let binding = meta
                .as_ref()
                .and_then(|m| m.chat_key.as_deref())
                .and_then(|ck| gw.bots.lock().unwrap().get_binding(ck));
            let dsh_st = gw.dsh_status().await;
            let channels: Vec<Value> = gw
                .list_channel_statuses()
                .await
                .into_iter()
                .map(|c| json!({ "id": c.id, "name": c.name, "state": c.state, "healthSummary": c.health_summary }))
                .collect();
            Ok(json!({
                "dsh": dsh_st,
                "bot": { "id": bot.id, "name": bot.name, "role": bot.role, "isMain": bot.is_main, "permissionPreset": bot.permission_preset },
                "sessionId": sid,
                "cwd": resolve_effective_cwd(binding.as_ref(), &bot),
                "model": binding.as_ref().and_then(|b| b.override_model.clone()).or(bot.default_model.clone()),
                "channels": channels,
                "pendingApprovals": gw.approvals.pending_count(),
                "pendingQuestions": gw.questions.pending_count(),
            }))
        }
        "dsh_list_workspaces" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let roots = gw.config.read().await.policy.allowed_workspace_roots.clone();
            let candidates = gw.collect_workspace_candidates().await;
            Ok(json!({ "allowedWorkspaceRoots": roots, "workspaces": candidates }))
        }
        "dsh_switch_workspace" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let target = args["target"].as_str().unwrap_or("").trim();
            if target.is_empty() {
                bail!("target 不能为空");
            }
            let candidates = gw.collect_workspace_candidates().await;
            let matched = match_workspace_candidate(target, &candidates);
            let candidate_path = matched.map(|c| c.path.as_str()).unwrap_or(target);
            let registered: Vec<String> = candidates
                .iter()
                .filter(|c| c.source == "dsh-workspace")
                .map(|c| c.path.clone())
                .collect();
            let roots = gw.config.read().await.policy.allowed_workspace_roots.clone();
            let check = evaluate_workspace_switch(candidate_path, &registered, &roots);
            if !Path::new(&check.resolved_path).exists() {
                return Ok(json!({ "ok": false, "error": format!("未找到目录：{}", check.resolved_path) }));
            }

            if !check.allowed_without_confirm {
                let (Some(ck), Some(ch_id), Some(chat_id)) = (
                    meta.as_ref().and_then(|m| m.chat_key.clone()),
                    meta.as_ref().and_then(|m| m.channel_id.clone()),
                    meta.as_ref().and_then(|m| m.chat_id.clone()),
                ) else {
                    return Ok(json!({ "ok": false, "needsApproval": true, "error": check.reason, "resolvedPath": check.resolved_path }));
                };
                let (_, decision) = gw
                    .approvals
                    .request(ApprovalRequest {
                        id: None,
                        chat_key: ck,
                        channel_id: ch_id,
                        chat_id: chat_id.clone(),
                        title: "确认切换越界工作区".into(),
                        reason: format!("请求将写入边界移动至：{}\n原因：{}", check.resolved_path, check.reason),
                        tool_name: Some("dsh_switch_workspace".into()),
                        danger: Some(true),
                        fields: Vec::new(),
                    })
                    .await;
                if decision != ApprovalDecision::AllowedOnce {
                    return Ok(json!({ "ok": false, "rejected": true, "error": format!("用户未批准切换至 {}（{decision:?}）", check.resolved_path) }));
                }
            }

            let binding = meta
                .as_ref()
                .and_then(|m| m.chat_key.as_deref())
                .and_then(|ck| gw.bots.lock().unwrap().get_binding(ck));
            let Some(mut b) = binding else {
                return Ok(json!({ "ok": false, "error": "当前不是企微聊天会话，无法绑定新目录会话", "resolvedPath": check.resolved_path }));
            };
            if let Some(prev_sid) = &b.session_id {
                if prev_sid.as_str() != sid.unwrap_or("") {
                    gw.dispatcher.abort_stream(prev_sid);
                    let _ = gw.dsh.session_cancel(prev_sid).await;
                }
            }
            b.session_id = None;
            b.override_cwd = Some(check.resolved_path.clone());
            let new_sid = gw.create_session_in(&check.resolved_path, b, &bot).await?;
            let _ = gw.dsh.ensure_follow_session(&new_sid).await;
            gw.audit
                .record("info", "workspace", &bot.id, format!("切换工作区至 {} 并新建会话 {new_sid}", check.resolved_path), None)
                .await;
            Ok(json!({
                "ok": true,
                "cwd": check.resolved_path,
                "sessionId": new_sid,
                "message": format!("已切换到 `{}` 并新建绑定会话 `{new_sid}`，下一条消息将直接进入新目录上下文。", check.resolved_path),
            }))
        }
        "dsh_list_models" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            Ok(json!({ "models": gw.dsh.models_catalog().await? }))
        }
        "dsh_switch_model" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let query = args["query"].as_str().unwrap_or("").trim().to_lowercase();
            let models = gw.dsh.models_catalog().await?;
            let matched = models
                .iter()
                .find(|m| format!("{}/{}", m.provider, m.model).to_lowercase() == query || m.model.to_lowercase() == query)
                .or_else(|| {
                    models.iter().find(|m| {
                        m.name.to_lowercase().contains(&query)
                            || m.model.to_lowercase().contains(&query)
                            || m.provider.to_lowercase().contains(&query)
                    })
                });
            let Some(m) = matched else {
                return Ok(json!({ "ok": false, "error": format!("未找到匹配「{query}」的模型"), "available": models.into_iter().take(20).collect::<Vec<_>>() }));
            };
            if let Some(target_sid) = sid {
                gw.dsh.session_select_model(target_sid, &m.provider, &m.model, None).await?;
            }
            let sel = crate::bots::BotModelSelection {
                provider: m.provider.clone(),
                model: m.model.clone(),
                reasoning_effort: None,
            };
            if let Some(ck) = meta.as_ref().and_then(|x| x.chat_key.as_deref()) {
                let mut reg = gw.bots.lock().unwrap();
                if let Some(mut b) = reg.get_binding(ck) {
                    b.override_model = Some(sel.clone());
                    let _ = reg.upsert_binding(b);
                }
            }
            let save_default = args["set_as_bot_default"].as_bool().unwrap_or(false);
            if save_default {
                let _ = gw.bots.lock().unwrap().update_bot(
                    &bot.id,
                    UpsertBotInput { default_model: Some(sel), ..Default::default() },
                    &actor,
                );
            }
            Ok(json!({ "ok": true, "selected": m, "savedAsBotDefault": save_default }))
        }
        "dsh_list_sessions" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
            let mut sessions=gw.dsh.session_list(limit).await?;
            sessions.retain(|s| !gw.is_main_chat(&s.id));
            Ok(json!({ "sessions": sessions }))
        }
        "dsh_search_sessions" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let q = args["query"].as_str().unwrap_or("");
            let mut result=gw.dsh.session_search(q).await?;
            let keep = |item: &Value| item["sessionId"].as_str().or_else(||item["id"].as_str())
                .is_some_and(|id|!gw.is_main_chat(id));
            if let Some(rows)=result.as_array_mut() {
                rows.retain(keep);
            } else {
                for field in ["results","sessions","items"] {
                    if let Some(rows)=result.get_mut(field).and_then(Value::as_array_mut) { rows.retain(keep); }
                }
            }
            Ok(result)
        }
        "dsh_switch_session" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let target_sid = args["target_session_id"].as_str().unwrap_or("").trim();
            if target_sid.is_empty() {
                bail!("target_session_id 不能为空");
            }
            let Some(m) = meta.as_ref() else {
                return Ok(json!({ "ok": false, "error": "当前不是企微聊天会话" }));
            };
            let Some(ck) = m.chat_key.as_deref() else {
                return Ok(json!({ "ok": false, "error": "当前不是企微聊天会话" }));
            };
            if !gw.session_available(ck,target_sid) { bail!("不能切换到其他对话的会话"); }
            let target_info = gw
                .dsh
                .session_list(50)
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|s| s.id == target_sid);
            let synced_cwd = {
                let mut reg = gw.bots.lock().unwrap();
                let Some(mut b) = reg.get_binding(ck) else {
                    return Ok(json!({ "ok": false, "error": "未找到聊天绑定记录" }));
                };
                b.session_id = Some(target_sid.to_string());
                if let Some(info) = &target_info {
                    if info.cwd.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false) {
                        b.override_cwd = info.cwd.clone();
                    }
                }
                let cwd = b.override_cwd.clone();
                reg.upsert_binding(b)?;
                cwd
            };
            gw.set_session_meta(target_sid, m.clone());
            gw.clear_session_injected(target_sid);
            let _ = gw.dsh.ensure_follow_session(target_sid).await;
            Ok(json!({
                "ok": true,
                "sessionId": target_sid,
                "cwd": synced_cwd,
                "title": target_info.map(|s| s.title),
                "message": format!("已切换到会话 `{target_sid}`，下条消息将在该会话继续。"),
            }))
        }
        "dsh_new_session" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let Some(ck) = meta.as_ref().and_then(|m| m.chat_key.as_deref()) else {
                return Ok(json!({ "ok": false, "error": "当前不是企微聊天会话" }));
            };
            let Some(mut b) = gw.bots.lock().unwrap().get_binding(ck) else {
                return Ok(json!({ "ok": false, "error": "未找到聊天绑定" }));
            };
            let cwd = if let Some(target) = args["target"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let candidates = gw.collect_workspace_candidates().await;
                let matched = match_workspace_candidate(target, &candidates);
                let candidate_path = matched.map(|c| c.path.as_str()).unwrap_or(target);
                let registered: Vec<String> = candidates
                    .iter()
                    .filter(|c| c.source == "dsh-workspace")
                    .map(|c| c.path.clone())
                    .collect();
                let roots = gw.config.read().await.policy.allowed_workspace_roots.clone();
                let check = evaluate_workspace_switch(candidate_path, &registered, &roots);
                if !Path::new(&check.resolved_path).exists() {
                    return Ok(json!({ "ok": false, "error": format!("未找到目录：{}", check.resolved_path) }));
                }
                if !check.allowed_without_confirm {
                    let (Some(ch_id), Some(chat_id)) = (
                        meta.as_ref().and_then(|m| m.channel_id.clone()),
                        meta.as_ref().and_then(|m| m.chat_id.clone()),
                    ) else {
                        return Ok(json!({ "ok": false, "needsApproval": true, "error": check.reason, "resolvedPath": check.resolved_path }));
                    };
                    let (_, decision) = gw
                        .approvals
                        .request(ApprovalRequest {
                            id: None,
                            chat_key: ck.to_string(),
                            channel_id: ch_id,
                            chat_id,
                            title: "确认在新目录创建会话".into(),
                            reason: format!("请求将新会话目录设为：{}\n原因：{}", check.resolved_path, check.reason),
                            tool_name: Some("dsh_new_session".into()),
                            danger: Some(true),
                            fields: Vec::new(),
                        })
                        .await;
                    if decision != ApprovalDecision::AllowedOnce {
                        return Ok(json!({ "ok": false, "rejected": true, "error": format!("用户未批准切换至 {}（{decision:?}）", check.resolved_path) }));
                    }
                }
                b.override_cwd = Some(check.resolved_path.clone());
                check.resolved_path
            } else {
                resolve_effective_cwd(Some(&b), &bot)
            };
            b.session_id = None;
            let new_sid = gw.create_session_in(&cwd, b, &bot).await?;
            let _ = gw.dsh.ensure_follow_session(&new_sid).await;
            Ok(json!({ "ok": true, "sessionId": new_sid, "cwd": cwd }))
        }
        "dsh_compact_session" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let Some(target_sid) = sid else {
                bail!("没有活跃会话 ID");
            };
            let res = gw.dsh.commands_execute(target_sid, "/compact").await?;
            Ok(json!({ "ok": true, "result": res }))
        }
        "dsh_stop_session" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let target_sid = args["target_session_id"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .or(sid)
                .ok_or_else(|| anyhow::anyhow!("未指定会话 ID"))?;
            gw.dispatcher.abort_stream(target_sid);
            let _ = gw.dsh.session_cancel(target_sid).await?;
            Ok(json!({ "ok": true, "stoppedSessionId": target_sid }))
        }
        "dsh_set_permission_preset" => {
            ensure_group(gw, sid, ToolGroupKey::Control)?;
            let next_str = args["preset"].as_str().unwrap_or("");
            let next = PermissionPresetId::parse_str(next_str)
                .ok_or_else(|| anyhow::anyhow!("无效权限预设: {next_str}"))?;
            if is_permission_escalation(bot.permission_preset, next) {
                let (Some(ck), Some(ch_id), Some(chat_id)) = (
                    meta.as_ref().and_then(|m| m.chat_key.clone()),
                    meta.as_ref().and_then(|m| m.channel_id.clone()),
                    meta.as_ref().and_then(|m| m.chat_id.clone()),
                ) else {
                    return Ok(json!({ "ok": false, "error": "提权操作必须经过企微人工确认" }));
                };
                let (_, decision) = gw
                    .approvals
                    .request(ApprovalRequest {
                        id: None,
                        chat_key: ck,
                        channel_id: ch_id,
                        chat_id,
                        title: format!("权限提升确认：{}", next.as_str()),
                        reason: format!("当前权限为 {}，请求临时提升当前会话至 {}", bot.permission_preset.as_str(), next.as_str()),
                        tool_name: Some("dsh_set_permission_preset".into()),
                        danger: Some(true),
                        fields: Vec::new(),
                    })
                    .await;
                if decision != ApprovalDecision::AllowedOnce {
                    return Ok(json!({ "ok": false, "rejected": true, "error": format!("用户未批准提权至 {}", next.as_str()) }));
                }
            }
            if let Some(target_sid) = sid {
                gw.dsh.permission_presets_set(target_sid, next.as_str()).await?;
            }
            Ok(json!({ "ok": true, "preset": next.as_str() }))
        }
        "dsh_send_file" => {
            ensure_group(gw, sid, ToolGroupKey::Files)?;
            let (Some(ch_id), Some(chat_id)) = (
                meta.as_ref().and_then(|m| m.channel_id.as_deref()),
                meta.as_ref().and_then(|m| m.chat_id.as_deref()),
            ) else {
                return Ok(json!({ "ok": false, "error": "当前会话未绑定企业微信聊天" }));
            };
            let file_path = args["file_path"].as_str().unwrap_or("");
            let p = Path::new(file_path);
            if !p.exists() {
                return Ok(json!({ "ok": false, "error": format!("文件不存在：{file_path}") }));
            }
            let Some(ch) = gw.get_channel(ch_id).await else {
                return Ok(json!({ "ok": false, "error": format!("企微通道 {ch_id} 不在线") }));
            };
            ch.send_media(chat_id, p, args["caption"].as_str()).await?;
            Ok(json!({ "ok": true, "sent": file_path }))
        }

        // ---- Memory ----
        "memory_list" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.as_deref());
            let list = gw.memory.lock().unwrap().list_visible(&actor, ck);
            Ok(json!({ "memories": list }))
        }
        "memory_search" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.as_deref());
            let q = args["query"].as_str().unwrap_or("");
            let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 50) as usize;
            let hits = gw.memory.lock().unwrap().search(q, &actor, ck, limit);
            Ok(json!({ "hits": hits }))
        }
        "memory_read" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let scope = parse_scope(args["scope"].as_str().unwrap_or("bot"))?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.clone());
            let addr = MemoryAddress {
                scope,
                bot_id: args["bot_id"].as_str().map(str::to_string).or_else(|| Some(bot.id.clone())),
                chat_key: ck.clone(),
                topic: args["topic"].as_str().map(str::to_string),
            };
            let res = gw.memory.lock().unwrap().read(&addr, &actor, ck.as_deref())?;
            Ok(json!({ "found": res.is_some(), "entry": res }))
        }
        "memory_save" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let scope = parse_scope(args["scope"].as_str().unwrap_or("bot"))?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.clone());
            let addr = MemoryAddress {
                scope,
                bot_id: args["bot_id"].as_str().map(str::to_string).or_else(|| Some(bot.id.clone())),
                chat_key: ck.clone(),
                topic: args["topic"].as_str().map(str::to_string),
            };
            let content = args["content"].as_str().unwrap_or("");
            let summary = args["summary"].as_str().map(str::to_string);
            let tags = args["tags"].as_array().map(|a| {
                a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
            });
            let saved = gw.memory.lock().unwrap().save(&addr, content, &actor, summary, tags, false, ck.as_deref())?;
            gw.mark_prompt_dirty();
            Ok(json!({ "ok": true, "meta": saved }))
        }
        "memory_append" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let scope = parse_scope(args["scope"].as_str().unwrap_or("bot"))?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.clone());
            let addr = MemoryAddress {
                scope,
                bot_id: args["bot_id"].as_str().map(str::to_string).or_else(|| Some(bot.id.clone())),
                chat_key: ck.clone(),
                topic: args["topic"].as_str().map(str::to_string),
            };
            let note = args["note"].as_str().unwrap_or("");
            let tag = args["tag"].as_str();
            let saved = gw.memory.lock().unwrap().append(&addr, note, &actor, tag, ck.as_deref())?;
            gw.mark_prompt_dirty();
            Ok(json!({ "ok": true, "meta": saved }))
        }
        "memory_delete" => {
            ensure_group(gw, sid, ToolGroupKey::Memory)?;
            let scope = parse_scope(args["scope"].as_str().unwrap_or("bot"))?;
            let ck = meta.as_ref().and_then(|m| m.chat_key.clone());
            let addr = MemoryAddress {
                scope,
                bot_id: args["bot_id"].as_str().map(str::to_string).or_else(|| Some(bot.id.clone())),
                chat_key: ck.clone(),
                topic: args["topic"].as_str().map(str::to_string),
            };
            let ok = gw.memory.lock().unwrap().remove(&addr, &actor, ck.as_deref())?;
            gw.mark_prompt_dirty();
            Ok(json!({ "ok": ok }))
        }

        // ---- Schedule ----
        "bot_schedule_list" => {
            ensure_group(gw, sid, ToolGroupKey::Schedule)?;
            let items = gw.dsh.schedule_catalog().await?;
            let merged = gw.schedules.lock().await.merge_catalog(items, None);
            Ok(json!({ "schedules": merged }))
        }
        "bot_schedule_create" => {
            ensure_group(gw, sid, ToolGroupKey::Schedule)?;
            let input = ScheduleCreateInput {
                title: args["title"].as_str().unwrap_or("").to_string(),
                prompt: args["prompt"].as_str().unwrap_or("").to_string(),
                rule: ScheduleRuleInput {
                    kind: args["kind"].as_str().unwrap_or("daily").to_string(),
                    after_seconds: args["after_seconds"].as_u64(),
                    at: args["at"].as_str().map(str::to_string),
                    every_seconds: args["every_seconds"].as_u64(),
                    time: args["time"].as_str().map(str::to_string),
                    time_zone: args["time_zone"].as_str().map(str::to_string),
                    weekdays: args["weekdays"].as_array().map(|a| {
                        a.iter().filter_map(|v| v.as_u64().map(|n| n as u8)).collect()
                    }),
                    expression: args["expression"].as_str().map(str::to_string),
                },
                bot_id: bot.id.clone(),
                target_session_id: sid.map(str::to_string),
                cwd: bot.default_cwd.clone(),
                channel_id: meta.as_ref().and_then(|m| m.channel_id.clone()),
                chat_id: meta.as_ref().and_then(|m| m.chat_id.clone()),
                chat_type: meta.as_ref().and_then(|m| m.chat_type.clone()),
                push_mode: args["push_mode"].as_str().map(|s| match s {
                    "full" => SchedulePushMode::Full,
                    "silent" => SchedulePushMode::Silent,
                    _ => SchedulePushMode::Summary,
                }),
            };
            let created = gw.schedules.lock().await.create_remote(&gw.dsh, input).await?;
            Ok(json!({ "ok": true, "schedule": created }))
        }
        "bot_schedule_edit" => {
            ensure_group(gw, sid, ToolGroupKey::Schedule)?;
            let id = args["id"].as_str().unwrap_or("");
            let push_mode = args["push_mode"].as_str().map(|s| match s {
                "full" => SchedulePushMode::Full,
                "silent" => SchedulePushMode::Silent,
                _ => SchedulePushMode::Summary,
            });
            gw.schedules
                .lock()
                .await
                .edit_remote(
                    &gw.dsh,
                    id,
                    args["title"].as_str().map(str::to_string),
                    args["prompt"].as_str().map(str::to_string),
                    args["paused"].as_bool(),
                    None,
                    push_mode,
                    None,
                    None,
                    None,
                )
                .await?;
            Ok(json!({ "ok": true }))
        }
        "bot_schedule_run" => {
            ensure_group(gw, sid, ToolGroupKey::Schedule)?;
            let id = args["id"].as_str().unwrap_or("");
            let res = gw.dsh.schedule_run(id).await?;
            Ok(json!({ "ok": true, "result": res }))
        }
        "bot_schedule_delete" => {
            ensure_group(gw, sid, ToolGroupKey::Schedule)?;
            let id = args["id"].as_str().unwrap_or("");
            gw.schedules.lock().await.delete_remote(&gw.dsh, id).await?;
            Ok(json!({ "ok": true }))
        }

        // ---- Multi-bot Collab ----
        "list_bots" => {
            ensure_group(gw, sid, ToolGroupKey::Collab)?;
            Ok(json!({ "bots": gw.bots.lock().unwrap().list_bots() }))
        }
        "create_bot" => {
            ensure_group(gw, sid, ToolGroupKey::Collab)?;
            let created = gw.bots.lock().unwrap().create_bot(
                UpsertBotInput {
                    name: args["name"].as_str().map(str::to_string),
                    role: args["role"].as_str().map(str::to_string),
                    description: args["description"].as_str().map(str::to_string),
                    default_cwd: args["default_cwd"].as_str().map(str::to_string),
                    soul: args["soul"].as_str().map(str::to_string),
                    ..Default::default()
                },
                &actor,
            )?;
            gw.mark_prompt_dirty();
            Ok(json!({ "ok": true, "bot": created }))
        }
        "update_bot" => {
            ensure_group(gw, sid, ToolGroupKey::Collab)?;
            let bid = args["bot_id"].as_str().unwrap_or("");
            let updated = gw.bots.lock().unwrap().update_bot(
                bid,
                UpsertBotInput {
                    name: args["name"].as_str().map(str::to_string),
                    role: args["role"].as_str().map(str::to_string),
                    description: args["description"].as_str().map(str::to_string),
                    soul: args["soul"].as_str().map(str::to_string),
                    ..Default::default()
                },
                &actor,
            )?;
            gw.mark_prompt_dirty();
            Ok(json!({ "ok": true, "bot": updated }))
        }
        "message_bot" => {
            ensure_group(gw, sid, ToolGroupKey::Collab)?;
            let query = args["target_bot"].as_str().unwrap_or("");
            let target = gw
                .bots
                .lock()
                .unwrap()
                .find_bot_by_query(query)
                .ok_or_else(|| anyhow::anyhow!("未找到目标 Bot：{query}"))?;
            let message = args["message"].as_str().unwrap_or("");
            let mode = args["mode"].as_str().unwrap_or("async");
            let hops = meta.as_ref().map(|m| m.hop_count).unwrap_or(0);
            gw.delegate_to_bot(
                &bot,
                &target,
                message,
                mode,
                meta.as_ref().and_then(|m| m.channel_id.clone()),
                meta.as_ref().and_then(|m| m.chat_id.clone()),
                hops,
            )
            .await
        }
        other => bail!("Unknown MCP tool: {other}"),
    }
}
