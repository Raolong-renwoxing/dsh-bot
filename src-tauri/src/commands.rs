use serde::Deserialize;
use serde_json::{json, Value};
use tauri::State;

use dsh_bot_core::bots::{BotActor, BotProfile, UpsertBotInput};
use dsh_bot_core::config::{DshConnectionConfig, PolicyConfig};
use dsh_bot_core::dsh::{DirectoryListingView, DshSkill, DshStatusSnapshot};
use dsh_bot_core::gateway::audit::AuditEntry;
use dsh_bot_core::gateway::service::{DesktopSession, SessionAction, TranslatorConfigInput, TranslatorConfigView};
use dsh_bot_core::gateway::translator::TranslatorTestResult;
use dsh_bot_core::gateway::{AppOverview, CatalogsView, McpStatusSnapshot, WeComChannelUpsertInput};
use dsh_bot_core::memory::{MemoryAddress, MemoryEntryMeta, MemoryScope, MemorySearchHit};
use dsh_bot_core::schedule::{MergedScheduleEntry, ScheduleCreateInput, SchedulePushMode, ScheduleRuleInput};
use dsh_bot_core::wecom::{ChannelStatusSnapshot, WeComQrState};

use crate::AppState;
use dsh_bot_core::gateway::service::agent::{Plan, Task};

#[tauri::command]
pub async fn agent_sessions(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(state.gw.agent_sessions().await)
}
#[tauri::command]
pub fn list_tasks(state: State<'_, AppState>) -> Result<Value, String> {
    state.gw.agent_tasks().map_err(err_str)
}
#[tauri::command]
pub fn get_task_detail(state: State<'_, AppState>, id: String) -> Result<Task, String> {
    state.gw.task_detail(&id).map_err(err_str)
}
#[tauri::command]
pub async fn task_action(
    state: State<'_, AppState>,
    id: String,
    version: i64,
    action: String,
    plan: Option<Plan>,
) -> Result<(), String> {
    state.gw.task_action(&id, version, &action, plan).await.map_err(err_str)
}
#[tauri::command]
pub async fn agent_models(state: State<'_, AppState>, action: String, input: Value) -> Result<Value, String> {
    state.gw.agent_models(&action, input).await.map_err(err_str)
}

fn err_str(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Start native window dragging from a custom titlebar.
///
/// On Windows, `tao`'s `drag_window()` sets an internal `dragging` flag that is
/// only cleared on `WM_EXITSIZEMOVE`; a quick click without moving can leave that
/// flag stuck `true` and permanently disable dragging. Posting `WM_NCLBUTTONDOWN`
/// (`HTCAPTION`) directly on the main thread with real cursor coordinates avoids
/// that lockup while preserving native Aero Snap and unmaximize-on-drag.
#[tauri::command]
pub fn start_window_drag(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct Point {
            x: i32,
            y: i32,
        }

        #[link(name = "user32")]
        extern "system" {
            fn GetAsyncKeyState(v_key: i32) -> i16;
            fn GetCursorPos(lp_point: *mut Point) -> i32;
            fn ReleaseCapture() -> i32;
            fn PostMessageW(h_wnd: isize, msg: u32, w_param: usize, l_param: isize) -> i32;
        }

        const VK_LBUTTON: i32 = 0x01;
        const WM_NCLBUTTONDOWN: u32 = 0x00A1;
        const HTCAPTION: usize = 2;

        let hwnd = window.hwnd().map_err(err_str)?.0 as isize;
        window
            .run_on_main_thread(move || unsafe {
                // Only start a move loop if the primary mouse button is still held down.
                if (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) == 0 {
                    return;
                }
                let mut pt = Point { x: 0, y: 0 };
                let _ = GetCursorPos(&mut pt);
                let lparam = (((pt.y as i16 as u16 as u32) << 16)
                    | (pt.x as i16 as u16 as u32)) as usize as isize;
                let _ = ReleaseCapture();
                let _ = PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, lparam);
            })
            .map_err(err_str)?;
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        window.start_dragging().map_err(err_str)
    }
}

#[tauri::command]
pub async fn send_desktop_message(
    state: State<'_, AppState>,
    bot_id: String,
    text: String,
    guide_id: Option<String>,
    chat_key: String,
    message_id: String,
) -> Result<(), String> {
    state.gw.desktop_input_for(&bot_id, &text, guide_id.as_deref(), &chat_key, &message_id).await.map_err(err_str)
}

#[tauri::command]
pub async fn desktop_sessions(state: State<'_, AppState>) -> Result<Vec<DesktopSession>, String> {
    Ok(state.gw.desktop_sessions().await)
}

#[tauri::command]
pub async fn desktop_skills(
    state: State<'_, AppState>,
    bot_id: String,
    session_id: String,
) -> Result<Vec<DshSkill>, String> {
    state.gw.desktop_skills(&bot_id, &session_id).await.map_err(err_str)
}

#[tauri::command]
pub async fn desktop_session_action(
    state: State<'_, AppState>,
    bot_id: String,
    session_id: Option<String>,
    action: SessionAction,
) -> Result<(), String> {
    state.gw.desktop_session_action(&bot_id, session_id.as_deref(), action).await.map_err(err_str)
}

#[tauri::command]
pub async fn cancel_desktop_message(state: State<'_, AppState>, bot_id: String) -> Result<bool, String> {
    Ok(state.gw.cancel_desktop_message(&bot_id))
}

#[tauri::command]
pub async fn resolve_route_confirmation(
    state: State<'_, AppState>,
    confirm_id: String,
    approve: bool,
) -> Result<String, String> {
    state
        .gw
        .resolve_route_confirmation(&confirm_id, approve)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_overview(state: State<'_, AppState>) -> Result<AppOverview, String> {
    Ok(state.gw.get_overview().await)
}

// ---- DSH & MCP ----

#[tauri::command]
pub async fn get_dsh_status(state: State<'_, AppState>) -> Result<DshStatusSnapshot, String> {
    Ok(state.gw.dsh_status().await)
}

#[tauri::command]
pub async fn get_dsh_config(state: State<'_, AppState>) -> Result<DshConnectionConfig, String> {
    Ok(state.gw.config.read().await.dsh.clone())
}

#[tauri::command]
pub async fn update_dsh_config(
    state: State<'_, AppState>,
    config: DshConnectionConfig,
) -> Result<DshStatusSnapshot, String> {
    state.gw.update_dsh_config(config).await.map_err(err_str)
}

#[tauri::command]
pub async fn connect_dsh(
    state: State<'_, AppState>,
    url: String,
    token: Option<String>,
) -> Result<DshStatusSnapshot, String> {
    state
        .gw
        .connect_dsh(&url, token.as_deref())
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn disconnect_dsh(state: State<'_, AppState>) -> Result<DshStatusSnapshot, String> {
    Ok(state.gw.disconnect_dsh().await)
}

#[tauri::command]
pub async fn start_managed_dsh(state: State<'_, AppState>) -> Result<DshStatusSnapshot, String> {
    state.gw.start_managed_dsh().await.map_err(err_str)
}

#[tauri::command]
pub async fn stop_managed_dsh(state: State<'_, AppState>) -> Result<DshStatusSnapshot, String> {
    state.gw.stop_managed_dsh().await.map_err(err_str)
}

#[tauri::command]
pub async fn register_mcp_in_dsh(state: State<'_, AppState>) -> Result<String, String> {
    state.gw.register_mcp_in_dsh().await.map_err(err_str)
}

#[tauri::command]
pub async fn get_dsh_logs(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    Ok(state.gw.dsh_process.recent_logs())
}

#[tauri::command]
pub async fn get_mcp_status(state: State<'_, AppState>) -> Result<McpStatusSnapshot, String> {
    Ok(state.gw.mcp_status().await)
}

// ---- WeCom ----

#[tauri::command]
pub async fn list_channels(state: State<'_, AppState>) -> Result<Vec<ChannelStatusSnapshot>, String> {
    Ok(state.gw.list_channel_statuses().await)
}

#[tauri::command]
pub async fn upsert_channel(
    state: State<'_, AppState>,
    input: WeComChannelUpsertInput,
) -> Result<Value, String> {
    state.gw.upsert_channel(input).await.map_err(err_str)
}

#[tauri::command]
pub async fn delete_channel(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    state.gw.delete_channel(&id).await.map_err(err_str)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn reconnect_channel(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    let Some(ch) = state.gw.get_channel(&id).await else {
        return Ok(json!({ "ok": false, "message": "通道不存在" }));
    };
    ch.force_reconnect().await;
    Ok(json!({ "ok": true, "message": "已触发重连" }))
}

#[tauri::command]
pub async fn test_send_channel(
    state: State<'_, AppState>,
    id: String,
) -> Result<Value, String> {
    let (ok, cid, message) = state.gw.test_shared_chat(&id).await.map_err(err_str)?;
    Ok(json!({ "ok": ok, "chatId": cid, "message": message }))
}

#[tauri::command]
pub async fn start_wecom_qr(state: State<'_, AppState>) -> Result<WeComQrState, String> {
    if !state.gw.list_channel_statuses().await.is_empty() {
        return Err("已绑定企业微信机器人，请先解绑再扫码".into());
    }
    state.gw.qr.start().await.map_err(err_str)
}

#[tauri::command]
pub async fn poll_wecom_qr(
    state: State<'_, AppState>,
    login_id: String,
) -> Result<WeComQrState, String> {
    Ok(state.gw.qr.poll(&login_id).await)
}

#[tauri::command]
pub async fn import_legacy_channels(state: State<'_, AppState>) -> Result<usize, String> {
    state.gw.import_legacy_channels().await.map_err(err_str)
}

// ---- Bots ----

#[tauri::command]
pub async fn list_bots(state: State<'_, AppState>) -> Result<Vec<BotProfile>, String> {
    Ok(state.gw.bots.lock().unwrap().list_bots())
}

#[tauri::command]
pub async fn save_bot(state: State<'_, AppState>, input: UpsertBotInput) -> Result<BotProfile, String> {
    let saved = {
        let mut reg = state.gw.bots.lock().unwrap();
        let exists = input
            .id
            .as_deref()
            .map(|id| reg.get_bot(Some(id)).map(|b| b.id == id).unwrap_or(false))
            .unwrap_or(false);
        if exists {
            let id = input.id.clone().unwrap();
            reg.update_bot(&id, input, &BotActor::Human).map_err(err_str)?
        } else {
            reg.create_bot(input, &BotActor::Human).map_err(err_str)?
        }
    };
    state.gw.mark_prompt_dirty();
    state
        .gw
        .audit
        .record(
            "info",
            "bot",
            "desktop-ui",
            format!("保存 Bot：{} ({})", saved.name, saved.id),
            None,
        )
        .await;
    state.gw.notify_state_changed("bots");
    Ok(saved)
}

#[tauri::command]
pub async fn delete_bot(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    state
        .gw
        .bots
        .lock()
        .unwrap()
        .delete_bot(&id, &BotActor::Human)
        .map_err(err_str)?;
    state.gw.mark_prompt_dirty();
    state
        .gw
        .audit
        .record("warn", "bot", "desktop-ui", format!("删除 Bot：{id}"), None)
        .await;
    state.gw.notify_state_changed("bots");
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn read_bot_soul(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    let reg = state.gw.bots.lock().unwrap();
    let content = reg.read_soul(&id);
    let path = reg.soul_path(&id).to_string_lossy().to_string();
    Ok(json!({ "id": id, "content": content, "path": path }))
}

#[tauri::command]
pub async fn write_bot_soul(
    state: State<'_, AppState>,
    id: String,
    content: String,
) -> Result<Value, String> {
    state
        .gw
        .bots
        .lock()
        .unwrap()
        .write_soul(&id, &content)
        .map_err(err_str)?;
    state.gw.mark_prompt_dirty();
    state
        .gw
        .audit
        .record("info", "bot", "desktop-ui", format!("更新 Bot SOUL.md：{id}"), None)
        .await;
    Ok(json!({ "ok": true }))
}

// ---- Memory ----

#[tauri::command]
pub async fn list_memories(state: State<'_, AppState>) -> Result<Vec<MemoryEntryMeta>, String> {
    Ok(state.gw.memory.lock().unwrap().list_visible(&BotActor::Human, None))
}

#[tauri::command]
pub async fn read_memory(state: State<'_, AppState>, addr: MemoryAddress) -> Result<Value, String> {
    let found = state
        .gw
        .memory
        .lock()
        .unwrap()
        .read(&addr, &BotActor::Human, None)
        .map_err(err_str)?;
    match found {
        Some(r) => Ok(json!({ "exists": true, "raw": r.raw, "body": r.body, "meta": r.meta })),
        None => Ok(json!({ "exists": false, "raw": "", "body": "" })),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteMemoryInput {
    pub scope: MemoryScope,
    pub bot_id: Option<String>,
    pub chat_key: Option<String>,
    pub topic: Option<String>,
    pub content: String,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
    pub raw_mode: Option<bool>,
}

#[tauri::command]
pub async fn write_memory(
    state: State<'_, AppState>,
    input: WriteMemoryInput,
) -> Result<Value, String> {
    let addr = MemoryAddress {
        scope: input.scope,
        bot_id: input.bot_id,
        chat_key: input.chat_key,
        topic: input.topic,
    };
    let meta = state
        .gw
        .memory
        .lock()
        .unwrap()
        .save(
            &addr,
            &input.content,
            &BotActor::Human,
            input.summary,
            input.tags,
            input.raw_mode.unwrap_or(false),
            None,
        )
        .map_err(err_str)?;
    state.gw.mark_prompt_dirty();
    state
        .gw
        .audit
        .record("info", "memory", "desktop-ui", format!("编辑记忆 [{}]", meta.id), None)
        .await;
    Ok(json!({ "ok": true, "meta": meta }))
}

#[tauri::command]
pub async fn delete_memory(state: State<'_, AppState>, addr: MemoryAddress) -> Result<Value, String> {
    let ok = state
        .gw
        .memory
        .lock()
        .unwrap()
        .remove(&addr, &BotActor::Human, None)
        .map_err(err_str)?;
    state.gw.mark_prompt_dirty();
    Ok(json!({ "ok": ok }))
}

#[tauri::command]
pub async fn search_memories(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<MemorySearchHit>, String> {
    Ok(state
        .gw
        .memory
        .lock()
        .unwrap()
        .search(&query, &BotActor::Human, None, 30))
}

// ---- Schedules ----

#[tauri::command]
pub async fn list_schedules(state: State<'_, AppState>) -> Result<Vec<MergedScheduleEntry>, String> {
    if !state.gw.dsh.is_connected() {
        return Ok(Vec::new());
    }
    let items = state.gw.dsh.schedule_catalog().await.map_err(err_str)?;
    Ok(state.gw.schedules.lock().await.merge_catalog(items, None))
}

#[tauri::command]
pub async fn create_schedule(
    state: State<'_, AppState>,
    input: ScheduleCreateInput,
) -> Result<MergedScheduleEntry, String> {
    let created = state
        .gw
        .schedules
        .lock()
        .await
        .create_remote(&state.gw.dsh, input)
        .await
        .map_err(err_str)?;
    state
        .gw
        .audit
        .record("info", "schedule", "desktop-ui", format!("创建定时任务：{}", created.title), None)
        .await;
    Ok(created)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditScheduleInput {
    pub id: String,
    pub title: Option<String>,
    pub prompt: Option<String>,
    pub paused: Option<bool>,
    pub rule: Option<ScheduleRuleInput>,
    pub push_mode: Option<SchedulePushMode>,
    pub channel_id: Option<String>,
    pub chat_id: Option<String>,
    pub chat_type: Option<String>,
}

#[tauri::command]
pub async fn edit_schedule(
    state: State<'_, AppState>,
    input: EditScheduleInput,
) -> Result<Value, String> {
    state
        .gw
        .schedules
        .lock()
        .await
        .edit_remote(
            &state.gw.dsh,
            &input.id,
            input.title,
            input.prompt,
            input.paused,
            input.rule,
            input.push_mode,
            input.channel_id,
            input.chat_id,
            input.chat_type,
        )
        .await
        .map_err(err_str)?;
    Ok(json!({ "ok": true }))
}

#[tauri::command]
pub async fn run_schedule(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    let res = state.gw.dsh.schedule_run(&id).await.map_err(err_str)?;
    Ok(json!({ "ok": true, "result": res }))
}

#[tauri::command]
pub async fn delete_schedule(state: State<'_, AppState>, id: String) -> Result<Value, String> {
    state
        .gw
        .schedules
        .lock()
        .await
        .delete_remote(&state.gw.dsh, &id)
        .await
        .map_err(err_str)?;
    Ok(json!({ "ok": true }))
}

// ---- Policy, Audit, Catalogs & Directories ----

// ---- Translator (bot-owned small model) ----
// The API key is write-only from the UI: reads return hasApiKey/masked
// only, an empty key field keeps the saved key, clearApiKey removes it.

#[tauri::command]
pub async fn get_translator_config(
    state: State<'_, AppState>,
) -> Result<TranslatorConfigView, String> {
    Ok(state.gw.get_translator_config().await)
}

#[tauri::command]
pub async fn update_translator_config(
    state: State<'_, AppState>,
    input: TranslatorConfigInput,
) -> Result<TranslatorConfigView, String> {
    state.gw.update_translator_config(input).await.map_err(err_str)
}

#[tauri::command]
pub async fn test_translator_config(
    state: State<'_, AppState>,
    input: TranslatorConfigInput,
) -> Result<TranslatorTestResult, String> {
    Ok(state.gw.test_translator_config(input).await)
}

#[tauri::command]
pub async fn get_policy(state: State<'_, AppState>) -> Result<PolicyConfig, String> {
    Ok(state.gw.get_policy().await)
}

#[tauri::command]
pub async fn update_policy(
    state: State<'_, AppState>,
    policy: PolicyConfig,
) -> Result<PolicyConfig, String> {
    state.gw.update_policy(policy).await.map_err(err_str)
}

#[tauri::command]
pub async fn list_audit_logs(
    state: State<'_, AppState>,
    limit: Option<usize>,
    category: Option<String>,
) -> Result<Vec<AuditEntry>, String> {
    Ok(state
        .gw
        .audit
        .list_recent(limit.unwrap_or(100), category.as_deref()))
}

#[tauri::command]
pub async fn list_catalogs(state: State<'_, AppState>) -> Result<CatalogsView, String> {
    Ok(state.gw.list_catalogs().await)
}

#[tauri::command]
pub async fn list_directory(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<DirectoryListingView, String> {
    state.gw.list_directory(path.as_deref()).await.map_err(err_str)
}
