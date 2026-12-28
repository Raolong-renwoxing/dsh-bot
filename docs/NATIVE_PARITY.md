# ChaoBot 原生界面对齐与功能验收

更新日期：2026-12-28

对照基线：`desktop/src` 组件，以及 `.agents/skills/verify-chaobot/evidence/20261226-ui-upgrade/` 中的深色 980×640、浅色 980×640 和 1320×840 实窗截图。

## 验收口径

- **代码覆盖**：原生源码已有对应页面、状态和交互路径。
- **实窗验证**：在本轮隔离构建上实际打开窗口、操作控件或截到结果。
- **单元测试**：不依赖真实外部服务，直接验证排版、状态分类、分页和数据模型。
- 代码覆盖不等于验收，也不等于与原版逐像素一致。真实模型、企业微信、DSH 桌面端、系统托盘与通知仍需单独接入真实环境复核。
- 截图位于 `target/parity/current/`。标注为 `v4` 的旧截图来自本轮中间构建；`gpui-final-*` 来自最终构建前的最后一批交互构建，核心页面代码一致。`gpui-final-approval-note-edit-*`、`gpui-final-approval-note-ime-*`、`gpui-today-scrolled-v5/v6.png` 和 `gpui-settings-wecom-v4.png` 因窗口被移动、缩放或命中了错误区域，不作为验收证据。

## 构建与测试

| 项目 | 结果 | 说明 |
| --- | --- | --- |
| 原生主程序 release | `[x]` | C4 主程序 30,212,096 字节，SHA-256 `2720DD62F7319F335D884402DB73EC918CC5AE6CEBC7D528BD40E1DD008799FC` |
| 常驻后台 release | `[x]` | `target/release/chaobot-desktop.exe` 已重建并复制到 `target/native-bundle/ChaoBot.exe`，SHA-256 `7627D61BB9F624A92FE4D8277A25734D75D2FAC1D06329EE0EB97CB6CBEF6BE0` |
| 原生单元测试 | `[x]` | 28 项通过，含输入框增高挤压滚动区时的滑块边界测试 |
| 桌面常驻程序编译 | `[x]` | release 编译通过；状态锁错误信息已拆分“打开”和“取得独占锁”两步 |
| 新便携 ZIP | `[x]` | `release/ChaoBot-native-c4.zip` 解压到 `target/parity/c4-unpacked`，6 个文件 SHA-256 与源目录分别一致 |
| 真实模型 / 企微 / DSH | `[ ]` | 只验证隔离 fixture 和本地回环模拟，没有接入真实账号或外部进程 |

## 页面与组件矩阵

### 外壳、侧栏与导航

| 功能 | 代码覆盖 | 实窗验证 | 单元测试 | 证据与剩余项 |
| --- | :---: | :---: | :---: | --- |
| 左侧 ChaoBot 主管家卡、在线点、待处理计数 | `[x]` | `[x]` | `[ ]` | `gpui-final-main-1470x960.png` |
| “需要你处理”任务列表、待审批 / 等待回答徽标 | `[x]` | `[x]` | `[ ]` | 侧栏在最终主窗和任务页中显示 |
| 工作区分组、折叠箭头、文件夹、活跃点、添加会话 | `[x]` | `[x]` | `[ ]` | 工作区折叠和添加按钮已接入；未逐项点击“添加”走完整创建流程 |
| DSH 会话列表与任务会话列表 | `[x]` | `[x]` | `[ ]` | fixture 只含少量活动与任务；真实 DSH 同步未验 |
| 设置入口与模型 / 企微 / DSH 健康入口 | `[x]` | `[x]` | `[ ]` | 底部“设置”“DSH 待连入”可见并打开对应页签 |
| 顶部应用标识、连接胶囊、命令面板按钮 | `[x]` | `[x]` | `[ ]` | `gpui-final-main-1470x960.png` |
| 最小化、最大化、关闭窗口按钮 | `[x]` | `[x]` | `[ ]` | 按钮已绘制；本轮主要使用系统测试脚本控制窗口，没有逐个做鼠标命中验证 |
| 窄窗口抽屉侧栏 | `[x]` | `[ ]` | `[ ]` | 代码有 `<768px` 抽屉和遮罩；未在最终实窗回归 |
| 命令面板 `Ctrl+K`、分组、过滤、上下键 | `[x]` | `[x]` | `[ ]` | `gpui-final-palette-1470x960.png`；实际输入中文“今日总览”后只剩工作台项，Enter 进入 Today，见 `gpui-final-palette-filter-1470x960.png` |
| 命令面板历史选择、搜索和窗口快捷键 | `[x]` | `[x]` | `[ ]` | 已验证过滤和 Enter；Esc/↑↓ 未逐键截图 |
| 模态确认框、遮罩、停止后台二次确认 | `[x]` | `[ ]` | `[ ]` | 代码覆盖确认面板；本轮未触发破坏性命令 |
| 暖墨深色 / 暖纸浅色主题切换与持久化 | `[x]` | `[x]` | `[ ]` | `gpui-chat-v3-dark-1470x960.png`、`gpui-chat-v3-light-1470x960.png`；本轮最终构建显示浅色 |

### 主聊天与富文本

| 功能 | 代码覆盖 | 实窗验证 | 单元测试 | 证据与剩余项 |
| --- | :--- | :---: | :---: | --- |
| 用户气泡、右对齐、时间、企微来源 | `[x]` | `[x]` | `[ ]` | `gpui-final-chat-top-1470x960.png` 与流式截图中的用户气泡 |
| 用户消息按原文显示，不解析 Markdown | `[x]` | `[ ]` | `[x]` | `user_prompts_stay_one_literal_bubble_past_chunk_size`、`transcript_rows_keep_literal_user_text_and_render_markdown_for_assistant` |
| 助手头像、名称、时间、回复复制按钮及 1.5 秒复制反馈 | `[x]` | `[x]` | `[ ]` | 主窗截图可见复制图标；未核对剪贴板实际内容 |
| Markdown 标题、段落软换行、粗体、斜体、删除线、行内代码 | `[x]` | `[x]` | `[x]` | `gpui-final-chat-top-1470x960.png`；`mixed_markdown_*`、`lists_table_*`、`soft_wraps_*` |
| 有序 / 无序 / 任务列表、嵌套缩进、引用 | `[x]` | `[x]` | `[x]` | `gpui-final-chat-top-1470x960.png`；三空格缩进已修正为一级，双 Tab 为二级 |
| GFM 表格、列对齐、表头与单元格 | `[x]` | `[x]` | `[x]` | 主窗截图；`lists_table_and_inline_markup_retain_utf8_offsets` |
| 围栏代码块、语言标签、复制按钮、超长分块 | `[x]` | `[x]` | `[x]` | `one_copy_action_reconstructs_an_entire_chunked_fence`、`long_line_keeps_clusters_and_all_bytes` |
| 安全外链处理，只打开明确 http/https，未知协议保留原文 | `[x]` | `[ ]` | `[x]` | `opens_only_explicit_web_links_and_keeps_unknown_schemes_literal` |
| 超长消息 4096 字节预览、展开全文、收起、保持列表锚点 | `[x]` | `[x]` | `[x]` | 本轮 C3/C3b 已测展开与滚动；`one_expansion_keeps_sibling_indices_correct_in_both_directions`、`paging_and_trimming_count_messages_not_blocks` |
| 历史分页、只保留最近窗口、翻阅旧页时不驱逐正在阅读的消息 | `[x]` | `[x]` | `[x]` | `paging_and_trimming_*`、`live_tail_stays_bounded_*`；本轮未再次连真服务验证翻页 |
| 流式增量、未闭合 Markdown 容错、呼吸光标、完成后替换为完整消息 | `[x]` | `[x]` | `[x]` | `gpui-final-stream-1-1470x960.png`、`gpui-final-stream-2-1470x960.png`；`live_tail_*`、`deltas_do_not_count_toward_history_*` |
| “回到列表底部 / 同步最新”悬浮按钮与跟随暂停 | `[x]` | `[x]` | `[x]` | `gpui-final-chat-top-1470x960.png` 中可见；`top_aligned_tail_pauses_on_scroll_and_resumes_explicitly` |
| 执行步骤折叠头、工具串、耗时、逐条图标与耗时 | `[x]` | `[x]` | `[ ]` | `gpui-final-chat-disclosures-open-1470x960.png` 实际展开 3 条步骤 |
| 思考过程折叠头、字数、旧 `thinking` 标签拆分 | `[x]` | `[x]` | `[x]` | `gpui-final-chat-thinking-open-1470x960.png`；`thinking_tags_are_split_without_leaking_markup` |
| 派发任务卡片、状态、摘要、分支、进入任务 | `[x]` | `[x]` | `[ ]` | `gpui-final-chat-disclosures-1470x960.png` |
| 待审批卡、命令预览、影响说明、拒绝 / 同意、备注输入框 | `[x]` | `[x]` | `[ ]` | 主窗、Today 和流式截图；本轮实际打开备注编辑框，但该次窗口截图因测试会话超时不作为证据，候选提交和 Enter 保存仍未验 |
| 审批已同意 / 已拒绝 / 执行中 / 成功 / 失败 / 未知状态 | `[x]` | `[ ]` | `[ ]` | `pages.rs` 已按 `approval.status` 和 `execution` 展示；本轮 fixture 只保持 pending |
| ErrorCard 标题、原因、恢复按钮跳设置 | `[x]` | `[x]` | `[ ]` | `gpui-final-main-1470x960.png` |
| 发送反馈：正在发送、生成中、消息已收、已接单 | `[x]` | `[x]` | `[x]` | `gpui-final-composer-filled-1470x960.png`、`gpui-final-stream-1/2-*`；`receipt_failures_*` |
| 发送反馈：明确拒收、未知送达、拦截时保留 / 清空草稿策略 | `[x]` | `[x]` | `[x]` | 隔离目录锁异常时真实出现“未发送…（草稿已保留）”与“重新发送”；Unknown 横幅和核对按钮覆盖代码路径，本轮没有实窗触发超时 / 中断 |
| 输入框多行增长、Enter 发送、Shift+Enter 换行 | `[x]` | `[x]` | `[ ]` | C3/C3b 已验证多行；最终构建 Enter 发送与空文本重置已实窗 |
| Win32 原生 EDIT、IME composing 保护 | `[x]` | `[ ]` | `[ ]` | 代码处理 `WM_IME_STARTCOMPOSITION` / `ENDCOMPOSITION`、Enter 与 Ctrl+K；本轮未完成真实候选提交和 composing Enter 验收 |
| DSH 会话选项浮层、模型与权限展示 | `[x]` | `[ ]` | `[ ]` | 代码可请求 `/api/dsh/options`；无真实 DSH 连接，未验 |
| 欢迎页与示例提示 | `[x]` | `[ ]` | `[ ]` | 代码覆盖新主管家 / 新 DSH 会话空态，本轮 fixture 非空未截 |

### 今日总览、例行任务与设置

| 功能 | 代码覆盖 | 实窗验证 | 单元测试 | 证据与剩余项 |
| --- | :--- | :---: | :---: | --- |
| Today 标题、说明、4 个 KPI、守护日志入口 | `[x]` | `[x]` | `[ ]` | `gpui-final-today-1470x960.png` |
| Today 待审批区与审批卡 | `[x]` | `[x]` | `[ ]` | 同上 |
| Today 任务卡片与动态时间线 | `[x]` | `[x]` | `[ ]` | `gpui-final-today-scrolled-1470x960.png`，通过窗口内消息滚轮到达，没有移动窗口 |
| Today 动态点击打开对应会话 | `[x]` | `[x]` | `[ ]` | 时间线“查看”和任务卡点击已绑定；本轮只验证滚动露出 |
| 例行任务列表、启用开关、立即运行、上次状态 | `[x]` | `[ ]` | `[x]` | `routine_requires_a_title_and_uses_default_repo_and_schedule`；本轮未打开 Routines 页 |
| 新建例行任务表单、标题、计划、仓库与目标 | `[x]` | `[ ]` | `[x]` | 代码与单测覆盖；未实窗验提交 |
| 设置模态：四页签、尺寸、遮罩、入场透明度动画 | `[x]` | `[x]` | `[ ]` | `gpui-final-settings-model/wecom/tools/security-1470x960.png`；实际切换四个页签 |
| 大模型：服务商、模型名、Base URL、密钥遮罩与显隐、连通性检测、保存 | `[x]` | `[x]` | `[x]` | 模型页截图；`incomplete_config_cannot_be_saved`、`round_trip_*`。本轮未实际保存或探活 |
| 企业微信：启用开关、Bot ID、Secret、白名单、测试连接 | `[x]` | `[x]` | `[ ]` | 企微页最终截图；真实企微频道未验 |
| DSH：桥接状态、地址与本机插件路径复制、默认工作目录 | `[x]` | `[x]` | `[x]` | DSH 页最终截图；`bridge_preview_counts_all_sessions_and_bounds_list_size`。真实桥接未验 |
| 安全审批：高风险二次审批、Worktree 隔离、拦截动作清单 | `[x]` | `[x]` | `[x]` | 安全页最终截图；`edited_secrets_and_probes_are_scoped_to_their_service`。开关保存未实窗 |
| 设置向导进度条、步骤跳转、表单校验、返回 / 下一步 / 完成 | `[x]` | `[ ]` | `[x]` | 代码与设置单测覆盖；未走完整四步实窗流程 |
| 诊断日志、桥接预览、会话列表、刷新和复制 | `[x]` | `[ ]` | `[x]` | 代码与部分单测覆盖；真实数据与滚动未验 |

### 任务会话与详情页

| 功能 | 代码覆盖 | 实窗验证 | 单元测试 | 证据与剩余项 |
| --- | :--- | :---: | :---: | --- |
| 任务头部返回、头像、标题、项目 / 状态 chip、路径、分支 | `[x]` | `[x]` | `[ ]` | `gpui-task-completed-v4.png`；修复窄宽度下溢出和按钮裁切 |
| 对话 / 变更 / 终端 / 会话记录四个页签 | `[x]` | `[x]` | `[ ]` | 四页签在任务截图可见；本轮实际打开变更、终端和会话记录 |
| 自动核对、DSH proof 摘要、待核对卡 | `[x]` | `[x]` | `[ ]` | `gpui-task-completed-v4.png` |
| 等待 DSH 审批、等待回答、本地待审批卡 | `[x]` | `[x]` | `[ ]` | 代码覆盖；fixture 任务截图显示审批等待，等待回答在状态模型中覆盖但未逐卡截图 |
| 已完成交付摘要、输出文件 chip、错误提示 | `[x]` | `[x]` | `[ ]` | `gpui-task-completed-v4.png` |
| 重试、恢复、取消、核对、归档、清理工作树操作与确认 | `[x]` | `[ ]` | `[ ]` | 按钮绘制和命令路由代码覆盖；未执行真实任务状态变更 |
| 变更页：标题、diff 摘要、加载 / 错误 / 空态、复制、增删色、hunk、2000 行保护与滚动 | `[x]` | `[x]` | `[ ]` | `gpui-task-diff-v4.png`；未验 2000 行上限和复制内容 |
| 终端页：只读状态点、日志、复制、滚动 | `[x]` | `[x]` | `[ ]` | `gpui-task-terminal-v4.png` |
| 会话记录：DSH 状态、刷新、加载 / 错误 / 空态、最近 500 条、用户原文、助手 Markdown | `[x]` | `[x]` | `[x]` | `gpui-task-transcript-error-v4.png`；`transcript_rows_*`。真实 DSH transcript 未验 |
| 任务详情请求错误只落在详情页，不覆盖全局 toast；任务更新时自动刷新 diff | `[x]` | `[ ]` | `[ ]` | 代码已改；本轮以静态 fixture 和人工切换页签验证，未连真实持续更新 |

## 交互体验矩阵

| 体验项 | 状态 | 说明 |
| --- | :---: | --- |
| 流式光标呼吸 | `[x]` | 24 fps 上限；已完成实窗流式截图 |
| 页面切换底色 / 透明度过渡 | `[x]` | `animated()` 已用于 Today 和设置内容 |
| 设置模态入场透明度、开关弹簧、向导进度弹簧 | `[x]` | 代码覆盖；缩放 / 阴影环细调尚未逐帧对照原版 |
| 悬浮胶囊、按钮、卡片的 hover 底色 | `[x]` | 多数按钮已加；原生窗口无 Caption Button hover 的完整逐帧对比 |
| 连接状态点和主管家待审批点 | `[x]` | 状态切换时播放 1.2 秒光环，避免持续触发空闲重绘 |
| 聊天细滑轨 | `[x]` | 移到右侧留白，支持悬停加宽、点击跳转、按抓取位置拖动。其他页面仍使用默认滚动 |
| 顶部 / 输入区渐变遮罩 | `[x]` | 聊天区已实窗查看，边缘为 18 / 24 逻辑像素 |
| 任务状态变化动画、新消息入场、审批状态过渡 | `[x]` | 代码覆盖任务标题、审批卡和跟随底部时的新消息首块。真实状态变更未逐帧验收 |
| 中文 IME 候选与提交 | `[ ]` | C4 候选构建模拟开始组词后按 Enter，四字草稿保留。模拟结束后再按 Enter，输入框清空并收到本地回复。未验证系统候选框 |
| 窗口拖动 / 最大化 / 还原后草稿与滚动保持 | `[x]` | 既有 C3/C3b 已测；本轮没有重复 30 轮采样 |

## 与原版已知视觉差距

1. 聊天区已有渐变和滑轨，设置面板已加阴影和位移。其他页面滚动条、模态缩放和悬停细节仍有差距。
2. 原生任务、今日和设置页已经具备实际内容与点击路径，但 fixture 的文案、图标、数据密度和真实用户数据不同，不能用截图证明所有边界状态下像素一致。
3. 原生把部分原版的复杂弹层简化为单一浮层和固定确认框；没有逐项复制每个弹层的键盘焦点环、可访问性角色和屏幕阅读器标签。
4. 输入区使用 Win32 原生 EDIT 覆盖在 GPUI 画布上，编辑体验、选区、中文标点和 IME 候选外观由 Windows 决定；要和 Web 文本框逐细节一致仍需真实物理键盘与输入法验收。
5. 字体、间距和颜色来自主题常量与 Unified 的排版结果，没有建立自动像素对比基线；当前结论是“主要页面布局和内容已还原并实窗可见”，不是“逐像素一致”。

## 外部集成与当前限制

- 项目目录和部分临时目录启动常驻后台时仍出现托盘注册错误 5；不影响无托盘隔离窗口，但真实托盘图标、右键菜单、点击通知未验收。
- 本轮使用本地模拟 `/api/models/chat/completions` 的 SSE 回放验证流式；未连接真实模型、真实企业微信、真实 DSH Desktop 桥或真实审批执行。
- 自动化的系统 TEMP 目录会让常驻后台创建 / 打开 `state.lock` 返回错误 5；使用工作区内 `target/parity/tmp` 作为 `TEMP/TMP` 后正常。实测不应写成已解决所有权限环境。
- GPUI 实窗在自动化脚本激活窗口后曾出现几何尺寸被恢复为约 1457×1466 的现象，所以流式截图文件名仍保留 `1470x960`，但实际像素为 1457×1466。该组截图只用于证明交互与内容，不用于 1470×960 尺寸下的视觉比较。
- 本轮内存是开发进程快照，不是 30 轮稳定统计。短期 PrivateMemorySize64 约 24.94–29.72 MiB，工作集约 47.28–61.18 MiB；见 `OPTIMIZATION_TODO.md` 的采样条目。没有证明所有长会话、展开区和高 DPI 都稳定低于 30 MiB。

## 当前证据索引

| 用途 | 文件 |
| --- | --- |
| C4 解压版滑轨，顶部、点击、拖到底、移出轨道拖回顶部 | `target/parity/current/c4-release-{start,jump,end,back}.png`。滑块起点依次为 142、362、600、142 物理像素 |
| C4 拖拽修正前的模拟组词和本地回复 | `c4-release-ime-synthetic.png`、`c4-release-reply.png`。此前的 `gpui-c4-ime-composing-enter.png` 因脚本未注入组词事件而无效 |
| 主聊天、错误卡、审批卡、底部输入 | `target/parity/current/gpui-final-main-1470x960.png` |
| Today 顶部与滚动到底部 | `gpui-final-today-1470x960.png`、`gpui-final-today-scrolled-1470x960.png` |
| 命令面板与中文过滤 | `gpui-final-palette-1470x960.png`、`gpui-final-palette-filter-1470x960.png` |
| 设置四个页签 | `gpui-final-settings-model/wecom/tools/security-1470x960.png` |
| 主聊天顶部、折叠区、展开 Steps / Thinking | `gpui-final-chat-top-1470x960.png`、`gpui-final-chat-disclosures-1470x960.png`、`gpui-final-chat-thinking-open-1470x960.png`、`gpui-final-chat-disclosures-open-1470x960.png` |
| 输入框有字 | `gpui-final-composer-filled-1470x960.png` |
| 流式进行与完成（实际像素 1457×1466） | `gpui-final-stream-1-1470x960.png`、`gpui-final-stream-2-1470x960.png` |
| 任务详情（中间构建，代码与最终构建主体一致） | `gpui-task-completed-v4.png`、`gpui-task-diff-v4.png`、`gpui-task-terminal-v4.png`、`gpui-task-transcript-error-v4.png` |
| 深 / 浅主题 | `gpui-chat-v3-dark-1470x960.png`、`gpui-chat-v3-light-1470x960.png` |
