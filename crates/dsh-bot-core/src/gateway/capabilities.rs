//! Capability registry: every command the bridge can actually perform,
//! inventoried from the DSH Remote API (`dsh/client.rs`), the built-in
//! MCP tools (`mcp/tools.rs`), the bridge router (`routing.rs`) and the
//! desktop commands. The help reply is rendered from this table so the
//! list users see can never drift from what is wired up: anything not
//! reachable by natural language yet is labelled 未接通 instead of being
//! advertised as available.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityHandler {
    /// Settled in the bridge layer; never enters a DSH session.
    Bridge,
    /// Bridge calls a DSH Remote API directly (no prompt into a session).
    DshApi,
    /// Delivered to DSH as a task; DSH does the work (may call MCP tools).
    DshTask,
    /// Desktop UI only.
    Desktop,
}

impl CapabilityHandler {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bridge => "桥层直接处理",
            Self::DshApi => "桥层调 DSH 接口",
            Self::DshTask => "投递 DSH 执行",
            Self::Desktop => "桌面端",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Capability {
    pub group: &'static str,
    pub name: &'static str,
    pub example: &'static str,
    pub handler: CapabilityHandler,
    pub needs_confirm: bool,
    /// Reachable today by natural language in WeCom (or desktop where noted).
    pub wired: bool,
    pub note: &'static str,
}

const fn cap(
    group: &'static str,
    name: &'static str,
    example: &'static str,
    handler: CapabilityHandler,
    needs_confirm: bool,
    wired: bool,
    note: &'static str,
) -> Capability {
    Capability { group, name, example, handler, needs_confirm, wired, note }
}

pub const CAPABILITIES: &[Capability] = &[
    // ---- 查询（任务确定前，桥层自己答） ----
    cap("查询", "功能清单", "有哪些功能 / 你能做什么 / 帮助", CapabilityHandler::Bridge, false, true, ""),
    cap("查询", "当前状态", "现在在哪个项目 / 当前用的什么模型 / /status", CapabilityHandler::Bridge, false, true, ""),
    cap("查询", "列出项目", "列出所有工作项目", CapabilityHandler::Bridge, false, true, "回复编号接管"),
    cap("查询", "列出会话", "列出这个项目下的所有会话", CapabilityHandler::Bridge, false, true, "回复编号接管"),
    cap("查询", "列出模型", "有哪些模型", CapabilityHandler::DshApi, false, true, "models/catalog，回复编号切换"),
    cap("查询", "正在执行的会话/任务", "哪些任务在跑 / 正在执行的会话 / 任务起了没", CapabilityHandler::DshApi, false, true, "session/list 运行态 + 桥层已投递待回复记录"),
    cap("查询", "搜索历史会话", "搜索会话 水平仪", CapabilityHandler::DshApi, false, true, "session/search"),
    // ---- 项目与会话控制 ----
    cap("项目与会话", "切换项目", "切到 camera 项目", CapabilityHandler::Bridge, true, true, "先拨指针，越界目录严格确认"),
    cap("项目与会话", "切换项目并派活", "去 camera 项目把水平仪 bug 修了", CapabilityHandler::Bridge, true, true, "任务随切换一起投递，不丢"),
    cap("项目与会话", "接管会话", "接管会话 修水平仪", CapabilityHandler::Bridge, true, true, ""),
    cap("项目与会话", "新建会话", "新建一个会话", CapabilityHandler::DshApi, true, true, "session/create，确认后才建"),
    cap("项目与会话", "新建会话并派活", "新开一个会话，聊聊发布计划", CapabilityHandler::DshApi, true, true, ""),
    cap("项目与会话", "停止当前任务", "停一下 / 停止当前任务 / /stop", CapabilityHandler::DshApi, false, true, "session/cancel"),
    cap("项目与会话", "重置会话", "/reset", CapabilityHandler::Bridge, false, true, "清绑定，下条任务新建"),
    cap("项目与会话", "压缩上下文", "压缩一下上下文", CapabilityHandler::DshApi, false, true, "commands/execute /compact"),
    cap("项目与会话", "会话改名", "把这个会话改名为 发布计划", CapabilityHandler::DshApi, false, false, "session/rename 接口在，桥层自然语言未接通"),
    cap("项目与会话", "等待会话完成", "（内部）", CapabilityHandler::DshApi, false, false, "session/wait 仅内部协作同步用"),
    // ---- 模型与权限 ----
    cap("模型与权限", "切换模型", "模型切换到 deepseek-chat", CapabilityHandler::DshApi, true, true, "session/selectModel，歧义列编号不猜"),
    cap("模型与权限", "切换推理强度", "模型强度 / 强度切换到 max", CapabilityHandler::DshApi, true, true, "reasoningEffort，须带模型一起设"),
    cap("模型与权限", "复合控制", "新建会话，当前目录，模型切到 X，强度 max", CapabilityHandler::DshApi, true, true, "逐项确认，设置不进 prompt"),
    cap("模型与权限", "权限预设", "切到只读权限", CapabilityHandler::DshApi, true, false, "permissionPresets/set 接口在，桥层自然语言未接通；DSH 内可经 MCP 工具，提权走审批卡"),
    cap("模型与权限", "工具审批", "（DSH 请求时企微弹卡）批准 / 拒绝", CapabilityHandler::Bridge, true, true, "approval/request 拦截转发企微"),
    cap("模型与权限", "DSH 提问回复", "（DSH 提问时直接回复选项）", CapabilityHandler::Bridge, false, true, "questions 拦截转发"),
    // ---- 干活（任务确定后投递 DSH） ----
    cap("干活", "派任务", "把水平仪 bug 修了 / 跑一下测试", CapabilityHandler::DshTask, true, true, "session/prompt，分发前确认卡"),
    cap("干活", "附件任务", "发文件/图片并说明要做什么", CapabilityHandler::DshTask, false, true, "附件走原路径即时合并"),
    cap("干活", "发文件回企微", "把报告发给我", CapabilityHandler::DshTask, false, true, "DSH 经 dsh_send_file 工具发送"),
    cap("干活", "目录浏览", "（桌面端选目录）", CapabilityHandler::Desktop, false, true, "directoryPicker/list"),
    // ---- 记忆 ----
    cap("记忆", "记住偏好", "记住我喜欢简洁回复", CapabilityHandler::DshTask, false, true, "DSH 经 memory_append 写入"),
    cap("记忆", "查记忆", "你还记得发布计划吗", CapabilityHandler::DshTask, false, true, "memory_search/read；桥不向 DSH 会话注入任何提示词/记忆"),
    cap("记忆", "对话压缩入记忆", "（自动）对话长了自动摘要", CapabilityHandler::Bridge, false, true, "摘要进 Bot 记忆，候选条目待确认"),
    cap("记忆", "删记忆", "忘掉那条偏好", CapabilityHandler::DshTask, false, true, "memory_delete，TEAM.md 不可删"),
    // ---- 定时 ----
    cap("定时", "建定时任务", "每天早上九点提醒我看日志", CapabilityHandler::DshTask, false, true, "bot_schedule_create，结果推回企微"),
    cap("定时", "列/改/跑/删定时", "有哪些定时任务 / 立即跑一下巡检", CapabilityHandler::DshTask, false, true, "bot_schedule_list/edit/run/delete；桌面端也可管"),
    cap("定时", "DSH 原生定时", "（桌面端）", CapabilityHandler::Desktop, false, true, "schedule/catalog/create/edit/run"),
    // ---- 多 Bot 协作 ----
    cap("多 Bot", "列出 Bot", "有哪些 Bot", CapabilityHandler::DshTask, false, true, "list_bots"),
    cap("多 Bot", "委派其他 Bot", "让审查 Bot 看一下这个 diff", CapabilityHandler::DshTask, false, true, "message_bot，带防环上限"),
    cap("多 Bot", "新建/改 Bot", "（桌面端 Bot 设置）", CapabilityHandler::Desktop, false, true, "一 Bot 一连接器，已占用不可再配"),
    // ---- 连接与设置（桌面端） ----
    cap("连接与设置", "连接执行器", "（桌面端）托管/外部/Desktop 桥三种", CapabilityHandler::Desktop, false, true, ""),
    cap("连接与设置", "企微机器人", "（桌面端）扫码添加、重连、测试发送", CapabilityHandler::Desktop, false, true, ""),
    cap("连接与设置", "理解模型", "（桌面端）配置翻译官小模型 API", CapabilityHandler::Desktop, false, true, "只做意图翻译，不干活"),
    cap("连接与设置", "安全策略", "（桌面端）白名单、允许目录、审批超时", CapabilityHandler::Desktop, false, true, ""),
    cap("连接与设置", "MCP 注册", "（自动）把桥的 MCP 工具注册进 DSH", CapabilityHandler::Desktop, false, true, "settings/describe+mutate"),
    // ---- 未开放 ----
    cap("未开放", "Claude Code 连接器", "敬请期待", CapabilityHandler::Bridge, false, false, "本版只做 DSH，跑稳后再接"),
    cap("未开放", "Codex 连接器", "敬请期待", CapabilityHandler::Bridge, false, false, "本版只做 DSH，跑稳后再接"),
];

/// True for "有哪些功能 / 你能做什么 / 帮助" style asks. Kept narrow so
/// "这个功能怎么做" (a real task about a feature) is never hijacked.
pub fn is_capability_query(text: &str) -> bool {
    let t = text.trim().trim_matches(|c: char| "？?。！! ".contains(c));
    let lower = t.to_lowercase();
    if matches!(lower.as_str(), "help" | "/help" | "帮助" | "功能" | "菜单") {
        return true;
    }
    let asks = [
        "有哪些功能", "有什么功能", "都有什么功能", "你能做什么", "你会什么",
        "能做什么", "可以做什么", "有哪些命令", "有什么命令", "怎么用你",
        "你有什么用", "功能列表", "命令列表", "可用功能", "全部功能",
    ];
    // Short asks only: a long sentence mentioning 功能 is work, not help.
    t.chars().count() <= 20 && asks.iter().any(|a| t.contains(a))
}

pub fn render_capabilities_help() -> String {
    let mut out = String::from(
        "**我能做的都在这儿了**（直接用自然语言说就行，不用斜杠命令）\n\
         任务确定前我先理解意图、查询我自己答；确定后才投递 DSH 干活，分发前会让你确认。\n",
    );
    let mut group = "";
    for c in CAPABILITIES {
        if c.group != group {
            group = c.group;
            out.push_str(&format!("\n**{group}**\n"));
        }
        let status = if c.wired { "" } else { "（未接通）" };
        let confirm = if c.needs_confirm { "，需确认" } else { "" };
        let note = if c.note.is_empty() {
            String::new()
        } else {
            format!("；{}", c.note)
        };
        out.push_str(&format!(
            "- {}{}：说「{}」（{}{}{}）\n",
            c.name,
            status,
            c.example,
            c.handler.label(),
            confirm,
            note
        ));
    }
    out.push_str("\n想干活直接说任务，比如「去 camera 项目把水平仪 bug 修了」。");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_query_phrasings() {
        for t in ["有哪些功能", "你能做什么？", "帮助", "/help", "请问有哪些功能呀", "你会什么"] {
            assert!(is_capability_query(t), "{t}");
        }
        for t in ["这个功能怎么做", "帮我实现一个导出功能", "列出项目里的功能模块"] {
            assert!(!is_capability_query(t), "{t}");
        }
    }

    #[test]
    fn help_lists_wired_and_unwired_honestly() {
        let help = render_capabilities_help();
        assert!(help.contains("列出项目"));
        assert!(help.contains("未接通"));
        assert!(help.contains("Claude Code"));
        assert!(CAPABILITIES.iter().all(|c| !c.example.is_empty()));
    }
}
