# 小鲸主 Agent 接入方案 · Rig 主控与 DSH 执行

当前默认采用 Rig 主控，配置见 [README](../README.md)。明确状态查询直接读取 DSH。需要推理时，由 Rust 中的 Rig 负责模型与工具调用循环，网关校验作用域、目标和确认状态，DSH 保留执行会话、工作目录及执行权限。主控历史在本地独立保存。

以下为原生聊天模式的设计记录，供兼容模式参考。

2026-12-24 · 修订稿 · 对应 [主聊天与虚拟 Bot 产品路线图](./主聊天与虚拟Bot产品路线图.md)

## 1. 采用现成 Harness

**小鲸是独立配置的 DSH 根会话。** 每个授权用户在各自的聊天和项目中持有相应的根会话。桌面端和企微使用已有 Rust 网关连接 DSH Web。模型配置、指令、技能和工具权限由 DSH profile 与会话承载。小鲸的身份和协作规则通过 DSH 支持的指令机制配置。只把可见的产品操作通过受限 MCP 工具交给它。

用户消息 → 已有入口与身份绑定 → DSH 根会话 → DSH 原生工具及子 Agent → DSH 将结果交回在线根会话 → 网关展示回答、审批和进度。

| 归属 | 职责 |
| --- | --- |
| DSH | 模型循环、上下文压缩、工具执行、权限请求、子任务调度、消息、完成通知、原生会话历史及支持的恢复行为 |
| dsh-bot | 企微接入、用户与项目授权、选中及引用的会话映射、审批转发、消息展示、连接状态、必要的业务工具 |
| 明确不建设 | 自有模型循环、通用任务调度器、持久化执行队列、事件溯源、子 Agent 消息总线、自动重派、第二套上下文和记忆引擎 |

### 本机依据与限制

- 已检查本机 dsh 0.3.0-rc.4、安装包说明和 dsh web --dump-default-config。Web 默认配置包含 agent-loop、compaction-basic、agent-team、spawn、fork 和 mcp-manager。顶层禁用的子任务与压缩插件在 standard 预设内重新配置，不能只凭顶层标志判断是否可用。以独立测试 profile 的最终配置和模型实际可见工具为准。不要修改用户默认配置或绕过不兼容插件检查。检查时还看到社区 IM 插件版本不兼容提示，测试 profile 隔离该插件，沿用项目自己的企微入口。
- [DSH 子任务工具](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/subagent/tool-subagent/README.md) 启动后返回子任务名称，执行由 DSH 接管。本地 spawn 与 fork 支持后续消息。外部后端能力不同，不承诺可续聊。先用本地 spawn，暂不开 fork。
- [DSH 子任务运行时](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/subagent/subagent/README.md) 能通知驻留的父会话，包括空闲父会话。离线父会话不会因这条通知被自动恢复。关闭 UI、父会话卸载、DSH 进程退出分别验证。重连仅展示可从 DSH 读取的事实，无法确认时提示查看原会话，不自动重发。
- DSH 是现有依赖，本机为候选版本。功能存在不等于已通过生产验证。若必须在执行用的 DSH 断开时仍有主控，可把小鲸放在独立 DSH 实例，按需通过受限业务工具访问执行连接。整个 DSH 不可用时保留本地历史和连接管理。若必须完全脱离 DSH，另行选择 [OpenCode Server](https://opencode.ai/docs/server/) 等独立成品，只接一个主控运行时。
- 旧路线图的独立对话模型改为 DSH 可配置的模型路由。上线前核实用户所需供应商、认证方式与自定义端点。不得静默沿用翻译模型凭据或降级到自建模型循环。

### 实施顺序与退出条件

1. **先验证原生闭环。** 独立 profile 中启用本地委派与控制。用一次性只读目录让小鲸委派调查，父会话结束当前回合并保持在线。观察子任务完成后，父会话是否能收到报告、继续回答，现有订阅是否能把第二轮回答发回原聊天。再测试取消、拒绝越权、跨用户隔离和重启。原生能力不足时收缩对应承诺或换现成后端。
2. **复用现有桥。** [client.rs](../crates/dsh-bot-core/src/dsh/client.rs#L830) 负责创建、订阅、发送、取消与读取会话。[service.rs](../crates/dsh-bot-core/src/gateway/service.rs#L1935) 主聊天改走根会话。一次输入只交给一个执行路径。主控与用户直接打开的工作会话要分开，禁止按全局最后活跃会话续办。只转发根会话最终答复，子任务输出显示为过程。
3. **收窄工具和审批边界。** [现有 MCP 服务](../crates/dsh-bot-core/src/mcp/server.rs#L102) 使用共享令牌，不能单靠令牌判定企微用户和会话归属。首轮可不接管理工具。后续仅开放经服务端鉴权的项目查询等必要操作，禁止模型自报身份、给自己递归发 prompt 或操作其他用户会话。使用 DSH 原生审批请求 ID 绑定操作者与卡片。若不能保证原有写入隔离，首版保持只读。
4. **在验收后退役旧链路。** 停止新增 [runtime.rs](../crates/dsh-bot-core/src/gateway/service/agent/runtime.rs#L199) 的自建决策逻辑与 [worker.rs](../crates/dsh-bot-core/src/gateway/service/agent/worker.rs#L149) 的自动复查重试。保留旧任务历史、已有副本及冲突保护。运行中的旧任务按原路径收尾，禁止导入后再执行。前端任务视图读取 DSH 可提供的状态，缺少的信息直接标注。后续代码修改须按项目规则验证并打包。

**首批实现进度**　主聊天默认使用独立的 DSH chat 预设，保留现有执行会话绑定。该预设不提供标准模式的子 Agent 委派。用户通过「/执行」及现有项目和会话确认流程派发，桌面支持从回复生成可编辑草稿。原生子任务闭环、自动复查和自动交接尚未在此路径启用。旧规划器保留为显式兼容选项。实际命令和权限差异见 [README](../README.md)。

本次实现将原生主聊天的可见收发消息一并存入现有 SQLite，便于按项目查原文；没有复制模型工具日志。长期记忆按用户、聊天和项目落库，常驻候选限制为最近 200 条且总预算不超过 8192 字节。已验证本机隔离 DSH 的 chat 创建与订阅。模型回复使用模拟桥验证。

## 主聊天历史与长期记忆

**同一个小鲸可以有多段主会话。** 切换执行目录只改当前工作目标。不同用户或群聊不共用主会话。私人对话切换到保密项目时隔离主会话，避免把原项目内容带进去。跨端只有在同一用户显式绑定且可见范围一致时才续接。切换模型或新开主会话不保证继承全部上下文。

### 三个产品具体怎么做

| 产品 | 原文及查找 | 控制模型所读内容的办法 |
| --- | --- | --- |
| Orca | [会话日志](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/native-chat/agent-session-journal/database/journal-database-schema.ts#L11) 按会话、代次、序号存储事件 | [记忆索引](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/shared/bot-memory-lines.ts#L7) 默认启动时取 MEMORY.md 前 200 行，余下留盘。长笔记放 memory/主题.md，事实可标注来源 |
| T3 Code | [事件与读取状态](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/EventSink.ts#L991) 分开维护，[历史搜索](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/ThreadSearch.ts#L535) 使用索引和结果上限 | [后台压缩](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/BackgroundCompaction.ts#L46) 按可压缩区间的 65% 判断是否提前准备，源会话变化时检查失效。[上下文交接](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/ContextHandoffService.ts#L93) 可区分增量和整段摘要。这些机制用于衔接线程，不能据此推断存在全局偏好记忆 |
| OpenBot | [消息、活动和回合](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/database/conversation-writer.ts#L114) 分开保存。[记忆条目](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/agent-memories.ts#L124) 单独管理 | 区分常驻与可搜索条目。[常驻预算](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/packages/contracts/src/agent-memory-context.ts#L3) 是序列化后 8192 字节，[其余按需查找](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/developer-instructions.ts#L423)。另有[空闲复查](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/memory-review.ts#L314)路径 |

### 小鲸建议

1. **聊天原文。** 现有 [agent.sqlite3](../crates/dsh-bot-core/src/gateway/service/agent.rs#L265) 保留旧记录供查询。新主会话由 [DSH 会话持久化](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/session/session-persistence-jsonl/README.md) 管理。本机 Web 默认配置使用 DSH_HOME/sessions 下的分会话 JSONL 日志，支持压缩存储。网关只保留必要的入口消息 ID、会话绑定、卡片和引用定位。优先通过 DSH 接口读历史，不自行解析内部文件。若协议无法搜索原文，再对用户可见消息建带权限范围的 SQLite 全文索引。历史分页，验证中文短词、重命名和已删除消息的行为。
2. **当轮上下文。** 用标准预设的 [DSH 原生压缩](https://github.com/deepseek-ai/deepseek-harness/blob/master/packages/compaction/compaction-basic/README.md) 将较早内容摘要化，保留最近消息。压缩会额外调用模型，摘要可能遗漏细节。问到“当时原话”时按来源查原文。不要把执行会话的完整工具日志复制进主聊天。
3. **跨会话记忆。** 首版只保留用户明确确认的长期偏好和项目约定，复用现有偏好存储和项目指令文件。小鲸启动时只载入有限的常用条目，建议先以 8 KiB 为上限，按序列化字节计，剩余按需查。项目、会话、权限和任务状态实时读宿主，旧对话不能授权新操作。记忆可查看、更正、删除，留来源与更新时间。冲突时以用户最新明确指示为准。删除后清理索引及引用，已有会话可能仍含旧内容，必要时换新会话。跨会话记忆属于拟接入的产品能力，未验证 DSH 自动提供。
4. **容量与保留。** 压缩上下文不等于释放磁盘。按会话显示日志、附件和索引占用，附件优先按需读取。提供归档、导出、删除，删除前告知记忆和备份的保留范围。未获用户选择不按时间清除历史。先不加向量库、自动学习服务或独立摘要任务。
5. **验收。** 在同一用户的长对话触发一次压缩，核查近期消息和三个月前指定原话能分别找回。重启后续接，开新会话继承已确认偏好，换项目不泄露私有约定，群内他人无法查到私聊。分别测冷启动、翻页、中文检索、压缩轮首字延迟及磁盘占用。

## 2. 源码调研

按 README 的 orca.dev、T3 Code、OpenBot 多 Agent 桌面端选型。另读了同名 Python 项目，用于对照自建循环。以下链接固定到所读提交，结论限于这些代码路径。未运行上游应用，未做性能或可靠性实测。以下仅作为产品交互参考，不移植上游运行时。

### Orca（stablyai/orca）——谁负责、谁干活、谁接收报告

1. [startBotSession](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/bots/bot-chat-session.ts#L252) 按 Bot 选 agent、权限、工作区和模型选项，建立前台或后台结构化会话，记录代表谁行动。会话本身就能驱动外部 Agent。
2. [botSessionInstructions](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/bots/bot-session-instructions.ts#L83) 拼装启动上下文并记录规则交付情况。[botDelegation](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/bots/bot-preamble.ts#L46) 把协调者职责写进指令，结合 SOUL.md、记忆索引和可用技能。默认先查项目、工作区、已有工作。同一件事优先按 dispatch 继续原 Worker，新任务或独立审查另起 Worker。派单后简短告知用户并结束这次模型回合。这里的职责约定仍需要宿主权限检查。
3. [BotDispatchPlacement](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/bots/bot-chat-dispatches.ts#L30) 沿创建者和执行者的关系重建聊天里的派单树。复用 Worker 时，旧的下级任务不会全部算给新调用者。[报告结算](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/runtime/orchestration/db/dispatch-context/worker-report-settlement.ts#L66) 按具体派单检查报告并记录接受事实。[信箱确认](https://github.com/stablyai/orca/blob/9df01c1f67516c89a46bc531104180dc66835a88/src/main/runtime/orchestration/db/messages/mailbox-delivery-finalization.ts#L10) 单独核对认领的消息集合并确认投递。


### T3 Code（pingdotgg/t3code）——模型能调度什么，进程退出后还剩什么

1. [Orchestrator MCP handlers](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L225) 把发送、等待、打断线程等能力暴露给有对应作用域的调用者。这里要区分发起工具调用的模型、负责执行命令的服务和目标线程。Orchestrator 这个类名本身不代表另有一个常驻规划模型。
2. [Orchestrator](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/Orchestrator.ts#L19767) 检查既有命令回执及线程归属。[EventSink](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/EventSink.ts#L991) 把追加事件、更新读取状态、取消旧动作和登记待执行动作放在同一提交路径，提交后通知执行者。[EffectWorker](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/EffectWorker.ts#L848) 承担异步消费。
3. [EffectOutbox](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/EffectOutbox.ts#L152) 明确区分进程丢失后可重放的动作与依赖原进程的动作。启动回合、打断、追加指令和答复运行时请求都在后者。[恢复服务](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/ProviderRuntimeRecoveryService.ts#L1238) 按线程核对运行状态。[委派调度](https://github.com/pingdotgg/t3code/blob/3ee106fed35c88b7adfc9e1a04a3f21f3f3e29f8/apps/server/src/orchestration-v2/DelegateLaunches.ts#L29) 避免等待子任务的父级长期占住启动配额。


### OpenBot（openbot-hub/openbot）——主联系人、团队和投递

1. [移动端 primary agent](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/apps/mobile/src/features/servers/model/use-primary-agent.ts#L20) 从主动协助配置读取 agentId。这个入口体现的是用户选定联系人。[开发者指令](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/developer-instructions.ts#L362) 注入团队成员和优先选择规则，用户点名有优先权。[TurnLifecycle](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/turn-lifecycle.ts#L3064) 处理执行后端的回合开始、结束等通知。三者的职责分开。
2. [MailboxStore](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/mailbox-store.ts#L968) 通过幂等键查已有消息，并可[由 Agent 与 turn 找投递记录](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/mailbox-store.ts#L3134)。[TurnSlots](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/turn-slots.ts#L32) 结合并发上限和各队列头部决定启动顺序。[BootRecovery](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/boot-recovery.ts#L327) 会扫描未结投递。
3. [跨服务 MCP 委派](https://github.com/openbot-hub/openbot/blob/630d63d177a22e2171df6e8c3d02afdc67e01adf/src/backend/agent/mcp-delegation.ts#L28) 在特定路径校验发件人、投递、目标和授权，生成稳定请求 ID，取得回执后再次检查授权，再限时等待。这个例子不能推断所有本地消息都走 MCP。


### 同名对照（openbot-coder/openbot-ai）——怎样写自己的主循环

[AgentLoop](https://github.com/openbot-coder/openbot-ai/blob/d5f54085453e0ca24122ac651dd7430a1997b7e2/openbot/agent/loop.py#L665) 组织一次请求，[Runner](https://github.com/openbot-coder/openbot-ai/blob/d5f54085453e0ca24122ac651dd7430a1997b7e2/openbot/agent/runner.py#L343) 逐轮请求模型、登记待调用工具、执行并回填结果。[子任务完成](https://github.com/openbot-coder/openbot-ai/blob/d5f54085453e0ca24122ac651dd7430a1997b7e2/openbot/agent/subagent.py#L289) 时，把任务 ID、来源消息和原会话路由封成系统事件重新送入消息总线。此处能直接借鉴的是回流方式。进程内消息总线本身无法证明重启后仍能交付，本方案只使用 DSH 已支持的恢复语义。
