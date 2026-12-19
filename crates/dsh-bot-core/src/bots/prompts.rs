use crate::bots::registry::BotRegistry;
use crate::bots::types::{BotProfile, ChatBinding};
use crate::memory::MemoryStore;

pub struct PromptContextInfo<'a> {
    pub bot: &'a BotProfile,
    pub binding: Option<&'a ChatBinding>,
    pub session_id: &'a str,
    pub cwd: Option<&'a str>,
    pub model_label: Option<&'a str>,
    pub max_memory_chars: usize,
}

/// Assemble the structured Bot context injected on the first turn (or after persona/memory updates)
/// when operating in zero-plugin MCP bridge mode.
pub fn build_bot_context_prompt(
    info: PromptContextInfo<'_>,
    registry: &BotRegistry,
    memory: &mut MemoryStore,
) -> String {
    let soul = registry.read_soul(&info.bot.id).trim().to_string();
    let chat_key = info.binding.map(|b| b.chat_key.as_str());
    let memory_index = memory.build_prompt_index(&info.bot.id, chat_key, info.max_memory_chars);
    let peers: Vec<String> = registry
        .list_bots()
        .into_iter()
        .filter(|b| b.id != info.bot.id)
        .map(|b| format!("- {} (id: `{}`, 角色: {})", b.name, b.id, b.role))
        .collect();

    let mut sections = Vec::new();
    sections.push(format!(
        "## DSH Bot 身份\n你是 **{}**（id: `{}`，角色: {}，{}）。",
        info.bot.name,
        info.bot.id,
        info.bot.role,
        if info.bot.is_main {
            "Main Bot 主控调度"
        } else {
            "成员 Bot"
        }
    ));

    if !soul.is_empty() {
        sections.push(format!("### 人设与行为准则 (SOUL.md)\n{soul}"));
    }

    let mut ctx_lines = vec![
        format!("- 当前会话 ID：`{}`（调用 `dsh-bot` MCP 工具时请透传 `session_id`）", info.session_id),
        format!("- 当前 Bot ID：`{}`", info.bot.id),
        format!("- 默认权限预设：`{}`", info.bot.permission_preset.as_str()),
    ];
    if let Some(b) = info.binding {
        ctx_lines.push(format!(
            "- 入口来源：企业微信（{} `{}`，chatKey: `{}`）",
            if b.chat_type == "group" { "群聊" } else { "单聊" },
            b.chat_id,
            b.chat_key
        ));
    }
    if let Some(cwd) = info.cwd {
        if !cwd.is_empty() {
            ctx_lines.push(format!("- 当前工作目录：`{cwd}`"));
        }
    }
    if let Some(model) = info.model_label {
        if !model.is_empty() {
            ctx_lines.push(format!("- 当前模型：`{model}`"));
        }
    }
    sections.push(format!("### 当前运行上下文\n{}", ctx_lines.join("\n")));

    let mut guide = vec![
        "- 用户可以直接用自然语言控制 DSH，**不要要求用户记忆或输入斜杠命令**。",
        "- 查状态/连接/模型/目录 → 调 `dsh_status`",
        "- 工作区/会话切换、查当前项目、列项目/会话、新开会话：桥层路由会在消息到达你之前先处理（先拨绑定指针再投递任务），你收到任务时已经在目标会话里，**不要重复调用切换工具**；只有用户明确让你在当前会话内查询或处理时，才用 `dsh_list_workspaces` / `dsh_list_sessions` 等工具",
        "- 查或换模型 → 调 `dsh_list_models` / `dsh_switch_model`",
        "- 搜网页端会话、压缩上下文、停任务 → 调 `dsh_search_sessions` / `dsh_compact_session` / `dsh_stop_session`",
        "- 发本地文件/图片到企微 → 调 `dsh_send_file`",
        "- 记住偏好/项目事实/长期知识 → 调 `memory_append` 或 `memory_save`；回忆细节 → 调 `memory_search` / `memory_read`",
        "- 定时提醒/周期巡检（主动推送企微） → 调 `bot_schedule_create` / `bot_schedule_list` / `bot_schedule_edit` / `bot_schedule_run` / `bot_schedule_delete`",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();

    if info.bot.is_main {
        guide.push(
            "- 你是 Main Bot，可以按需调用 `create_bot` / `update_bot` 组建协作团队，或用 `message_bot` 委派任务。"
                .to_string(),
        );
    } else {
        guide.push("- 需要其他专家协助时，可以调用 `message_bot`。".to_string());
    }
    if !peers.is_empty() {
        guide.push(format!("\n同团队其他 Bot：\n{}", peers.join("\n")));
    }
    sections.push(format!("### 自然语言控制准则（免斜杠命令）\n{}", guide.join("\n")));

    if !memory_index.is_empty() {
        sections.push(format!("## 持久化记忆索引\n{memory_index}"));
    }

    format!("<dsh_bot_context>\n{}\n</dsh_bot_context>", sections.join("\n\n"))
}
