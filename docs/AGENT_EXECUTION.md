# ChaoBot 执行内核与恢复验收

本次审查以 ChaoBot 分支 `eea5fa9` 为基线。运行入口是 [Tauri 内嵌后端](../desktop/src-tauri/src/backend/mod.rs)。桌面和企微共用主控对话，当前派单目标是 DSH Desktop。用户无需另装 ZeroClaw。仓库早期 README 提到的独立 supervisor、多个 CLI Worker 和企微回复放行不代表这个版本的实际路径。

## 用户如何继续任务

1. 重启后打开原 DSH Desktop 并保持桥接连接。看到「自动核对中」时无需重发。原会话仍在执行时，ChaoBot 会继续等待。DSH 如要求恢复确认、审批或回答问题，请在 DSH 桌面端处理。停止自动核对只会停止本机跟踪。ChaoBot 本机命令仍在原审批卡上处理。
2. 看到「待核对」时，先查原 DSH 会话、工作区变更以及外部目标的实际结果。DSH 可能在 ChaoBot 断线后继续工作。已过期的答题或审批请求不能跨连接回复。
3. 在任务里点击「已核对，解除暂停」。这一步只记录核对。再输入明确的剩余步骤，例如“保留刚才的修改，只跑剩余两项测试”。若选择重试，会重新提交上一轮提示词。
4. 若命令已同意但结果未知，先核对本地和外部变更。原审批不会再次启动命令。若确需重做，重新提交明确的操作，并单独审批。

## 取舍与边界

[工作区清单](../Cargo.toml)仅嵌入 API、工具解析、模型提供商、记忆和会话五个 ZeroClaw crate。继续由它们负责模型重试、工具解析、SQLite 检索、思考内容隔离和滚动摘要。ChaoBot 负责本机审批卡、DSH 连接生命周期、企微消息归属和桌面状态。

核对了官方 ZeroClaw 提交 `d309b29d1023df241da5c3f9666640af108cf617` 的 [SOP 审批入口](https://github.com/zeroclaw-labs/zeroclaw/blob/d309b29d1023df241da5c3f9666640af108cf617/crates/zeroclaw-runtime/src/sop/approval/resolve.rs)、[决策类型](https://github.com/zeroclaw-labs/zeroclaw/blob/d309b29d1023df241da5c3f9666640af108cf617/crates/zeroclaw-runtime/src/sop/approval/decision.rs) 和 [内核工具审批](https://github.com/zeroclaw-labs/zeroclaw/blob/d309b29d1023df241da5c3f9666640af108cf617/crates/zeroclaw-kernel/src/agent/turn/approval_gate.rs)。前者依赖 SopEngine 的运行状态，后者依赖内核 TurnCtx。直接引入会在现有 DSH 桥接和桌面审批之外再维护一套运行状态。本阶段借鉴单一决策入口、重复决策无副作用和逐工具拦截，在现有快照里补齐产品状态。未引入额外运行时或服务。

## 源码审查与第一阶段

| 优先级 | 基线故障 | 本阶段处理 |
| --- | --- | --- |
| P0 持久化 | 写入和重命名失败会被忽略。坏文件可能被默认值覆盖。任务完成与对话结果分次保存。 | [state.rs](../desktop/src-tauri/src/backend/state.rs) 只允许一个写入实例。在写锁内校验和准备变更，同目录临时文件刷盘并替换成功后发布内存状态及事件。读取异常时保留原文件并拒绝执行。会话检索索引仍可按消息 ID 补录。 |
| P0 审批 | 决策接受任意字符串。未确认落盘就能运行命令。目录不存在时可能在进程目录执行。 | [approval.rs](../desktop/src-tauri/src/backend/approval.rs) 一次提交卡片、任务状态和审批消息。只接受批准或拒绝。先持久化决定和执行占用，再启动命令。结果单独记录成功、失败或未知，目录无效时拒绝启动。 |
| P0 Worker | 重启只处理等答题的任务。取消与迟到回执、并发续接存在竞争。 | [execution.rs](../desktop/src-tauri/src/backend/execution.rs) 和 [DSH 桥接](../desktop/src-tauri/src/backend/dsh_bridge.rs) 将本轮标识用于外部请求、进度及终态校验。原生会话在提交提示词前保存。原任务、完成结果、主会话回执及活动一次提交。恢复时保留有效的本机待审批卡，符合第二阶段条件的 DSH 任务进入自动核对，其余失去执行者的活动任务转为待核对。 |
| P0 主控工具 | 工具轨迹只存在于内存，遇到审批后可能继续执行同批工具，五轮耗尽仍报完成。 | [llm.rs](../desktop/src-tauri/src/backend/llm.rs) 在调用前后保存步骤，随主控回复归档。记录工具名、耗时、状态、任务号或记忆 ID 等摘要。拦截、写操作错误或同轮重复写调用会停止后续工具。模型中断或达到上限会交代已知步骤。 |
| P1 对话连续性 | 企微去重仅在进程内有效，重连可能遗漏桌面事件。 | [wecom.rs](../desktop/src-tauri/src/backend/wecom.rs) 持久化最近 512 个机器人和消息 ID 组合，保留原有窗口大小。查询结果取最近一条。桌面事件通道重连后先同步快照，再接收增量。 |
| P1 记忆与上下文 | 重复写入返回新生成但未入库的 ID。并发压缩的旧结果可能覆盖新摘要。 | [SqliteMemory](../crates/zeroclaw-memory/src/lib.rs) 返回实际入库 ID，持久库不可用时不承诺保存。[SessionStore](../crates/zeroclaw-session/src/lib.rs) 仅接受覆盖范围向前推进的摘要。 |

## 可验证的保证

- 旧快照新增字段均有默认值，沿用 `state.json`、`sessions.db` 和 `memory/brain.db`。DSH 失败或取消仍可使用旧状态值，`needsReview` 指示是否需要核对。`attemptId` 防止过时的核对操作放行新一轮。审批的 `status` 和命令的 `execution` 分开显示。
- 同一张审批卡至多启动一次本机命令。若在写入批准后、启动前退出，也会保守地显示结果未知。旧版本已批准但没有执行回执的卡片不会补执行。
- 主控工具步骤里的“已派单”仅证明已创建本地任务。“已选取文件”不代表企微已经送达。中断时没有回执的步骤标为未知。新增步骤记录不保存原始工具参数、全文输出或模型推理。
- DSH 的完成回执仅证明该请求在所核对的日志中正常结束，包含的工具都有成功结果。外部支付、发布等业务是否真正生效仍需目标系统凭证。ChaoBot 不保证远端副作用恰好发生一次。主控工具、本地命令和例行任务仍沿用第一阶段的中断策略。

## 第二阶段的 DSH 自动对账

### 协议与职责

核对了仓库里的[桥接插件](../packages/dsh-desktop-bridge/index.js)和本机安装的 `@deepseek-ai/dsh` 依赖包 `0.3.0-rc.4`。桥接插件已透传 RPC 和事件流，无需增加接口。实际 DSH Desktop 版本可能不同，遇到不兼容的现代回执时保留人工核对。关键协议依据如下。

| DSH 包及源码 | 支持的判断 |
| --- | --- |
| `dsh-api-session-controller/src/index.ts`、`commands.ts`、`continuation.ts` | `session/prompt` 的 `accepted` 仅代表接收。原请求 ID 写入 `source.rpcId`，被移除的队列项也可能被去重。空内容请求会续写会话最新的可续写失败，协议没有绑定原失败序号的条件参数。 |
| `dsh-api-session-controller/src/state/controller.ts`、`history/controller.ts`、`history.ts` | `session/state` 是被动读，`active` 表示有活动 Agent，`running` 才表示运行中。冷会话的队列为 `null`。`session/events` 的 `throughSeq` 包含该事件，`beforeSeq` 不包含该事件。 |
| `dsh-agent-loop/src/agent.ts`、`dsh-tools/src/batch.ts`、`dsh-session/src/repair.ts` | 可用轮次、步骤、调用 ID 和来源序号配对工具回执。宿主可为未完成调用补写错误结果，尤其是 `TOOL_OUTCOME_UNKNOWN`。 |
| `dsh-llm-retry/src/index.ts`、`dsh-session-auto-resume/src/index.ts`、`domain.ts` | DSH 自主管理模型重试和宿主恢复。该版本正常稳定运行后默认 `resume`，启动未稳定时默认 `ask`，也可配置为 `off`。ChaoBot 不修改这些策略，不代替用户作恢复决定。 |

ZeroClaw 官方的[工具回执实现](https://github.com/zeroclaw-labs/zeroclaw/blob/d309b29d1023df241da5c3f9666640af108cf617/crates/zeroclaw-kernel/src/agent/tool_receipts.rs) 使用会话内密钥核实本进程工具调用，无法为另一进程产生的 DSH 日志签发跨重启凭证。继续复用内嵌 ZeroClaw 的思考内容分离和 SQLite 会话索引，ChaoBot 只在现有任务快照与桥接边界增加对账逻辑。未引入服务、运行时依赖或新的打包步骤。

### 自动恢复的条件

1. [派单入口](../desktop/src-tauri/src/backend/dsh_bridge.rs)发送前原子写入 `dshReceipt`，绑定本地尝试、DSH 主目录、原生会话、提交时间和请求 ID。接收确认单独落盘。连接代号只在内存中有效。丢失确认和发送前退出都不会触发重投。明确使用旧版空对象或 `{ok:true}` 确认的会话保留原实时流程，断线后不自动推断成功。
2. 现代流程将流末尾视作核对信号。每 15 秒探测一次，覆盖连接仍在但末尾事件丢失的情形。[对账器](../desktop/src-tauri/src/backend/dsh_receipts.rs)由原执行者交接，或由持有状态写锁的重启实例接管。重复握手不会额外启动任务。只有拥有本轮有效记录的活动 DSH Worker 可以接管。之前已取消、已归档、已结束或标记为待核对的任务不会自动复活。
3. 对账只使用 `session/state`、`session/list` 和 `session/events`。不发送原提示词、空续写、旧回答、审批或取消。断线时等待重连，连接代号变化时丢弃未读完的页面。原会话有排队、人工输入、运行中的主任务或子任务时等待。空闲时验证会话、工作区与固定游标，读完后复查状态。每次最多读 8 页，每页请求 64 条消息，总计最多处理 4096 条事件。
4. [历史验证](../desktop/src-tauri/src/backend/dsh_history.rs)要求序号连续、原始 `user/message` 的请求 ID 和正文匹配。工具声明、调用和正常结果须配对。只接受明确的 `completed` 和非空最终正文。允许从连续的中断轮次接回 DSH 标记的 `session-auto-resume`，也允许有本轮创建记录的子任务唤醒主会话。其他用户指令、错误工具结果、无法归属的唤醒或缺失证据均不作为成功依据。
5. 空闲但缺少匹配记录时给出 30 秒写入窗口。明确中断时等待 DSH 原生恢复，使用本轮超时设置，默认 1800 秒。读取报错最多额外重试 3 次。超过窗口、协议不匹配或证据矛盾则进入「待核对」。等待期间可停止本机跟踪，不会取消另一端正在执行的轮次。
6. [结果提交](../desktop/src-tauri/src/backend/server.rs)重新检查活动尝试，将核对凭证、任务结果、主会话通知和完成活动一次写入。提交失败不发布，重新读取外部证据后再尝试本地写入。后续新指令会更换任务的当前回执，旧请求标识、轮次和日志范围保留在原回复的执行步骤中。

## 自动化验收

在仓库根目录使用项目的 Windows GNU 工具链。下列测试使用临时目录与本机模拟服务。命令执行测试只在临时目录写入无害标记，并统计实际写入次数。

```powershell
$env:Path = "$HOME\.cargo\bin;$HOME\sdk\winlibs\mingw64\bin;$HOME\.tools\w64devkit\bin;$env:Path"
New-Item -ItemType Directory -Force -Path target/build-tmp | Out-Null
$env:TEMP = (Resolve-Path target/build-tmp).Path
$env:TMP = $env:TEMP
cargo test --locked --offline --workspace
node --test desktop/tests/recovery.test.mjs
npm --prefix desktop run typecheck
npm --prefix desktop run build -- --outDir ../target/chaobot-verify-web
```

[后端恢复测试](../desktop/src-tauri/src/backend/recovery_tests.rs) 覆盖同卡并发批准、非法决策、拒绝重启、写盘失败、坏快照、重复写入实例、命令结果丢失、旧任务迁移、企微重投、模型重复调用、配置失败、工具上限及审批中断。DSH 回环测试重开同一数据目录，核对后并发续接，断言原会话只收到一次新指令，旧轮进度无效，终态和两处消息同时可见，桌面重连收到完成快照。[前端测试](../desktop/tests/recovery.test.mjs) 验证会话列表暂缺或出现多个本地任务时仍可找到待核对项。Node 测试使用支持直接加载 TypeScript 的 Node 版本，本次使用 26.13.0。

[第二阶段回环测试](../desktop/src-tauri/src/backend/receipt_tests.rs) 通过真实本机 WebSocket 路由模拟 DSH，逐帧断言恢复所用的 RPC。覆盖发送后确认丢失、重复握手、分页中途换连接、原生冷启动恢复、审批与问题、队列、子任务、日志缺口、交错请求、工具结果未知、终态提交失败、再次重启与迟到结果。单独运行可用 `cargo test --locked --offline -p chaobot-desktop --lib receipt_tests`。

### 验证记录

第一阶段从 53 项 Rust 基线增至 66 项，其中 12 项恢复测试连续通过 10 轮。第二阶段新增 17 项 DSH 测试并单独连续复跑 3 轮，全部通过。全工作区 83 项 Rust 测试、3 项前端测试、TypeScript 类型检查和 Vite 生产构建通过。另用本机 DSH 消息构造器及 `interruptedTurnClosers` 核对了正常工具结果与中断修复事件。Windows GNU 链接器仍提示资源清单合并警告，Vite 提示主包超过 500 kB。当前工具链未安装 Clippy，未完成该项检查。未连接生产企微和真实 DSH 服务，未重新发布桌面安装包。

## 后续优先级

1. **补齐下游业务凭证。** 对 DSH 以外的副作用，优先接入目标系统的操作 ID 和独立查询能力。企微出站队列也需要独立送达记录。入站去重窗口外的重投、新消息 ID、不同参数表达的同一操作均不能靠现有去重保证。
2. **缩小审批执行面。** 现有自然语言风险判断和 Shell 命令预览仍有局限。优先把高风险操作改成可验证的结构化动作，校验工作区、分支与目标版本，补齐旧卡失效策略。DSH 自身权限审批仍由 DSH 处理。
3. **按实测决定存储演进。** 当前每次提交会复制并写入整个状态。对长会话测量提交延迟、文件大小和重连流量，再决定是否把执行记录迁入本地 SQLite 事务。长期记忆还需补来源、项目范围和冲突处理，避免将旧结论用作当前任务完成凭证。
