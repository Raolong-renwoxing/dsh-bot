# ChaoBot 的 ZeroClaw 主 Agent

## 内核来源

从 [ZeroClaw 官方仓库](https://github.com/zeroclaw-labs/zeroclaw) 固定到 [21873db6e76ec43ad8bb5e5b5f177b20592e1461](https://github.com/zeroclaw-labs/zeroclaw/tree/21873db6e76ec43ad8bb5e5b5f177b20592e1461)，使用 Cargo Git 依赖和两个锁文件。核对时 [v0.9.1 的 Agent](https://github.com/zeroclaw-labs/zeroclaw/tree/v0.9.1/crates/zeroclaw-runtime/src/agent) 仍属于 runtime。选用的后续提交已拆出 [zeroclaw-kernel](https://github.com/zeroclaw-labs/zeroclaw/tree/21873db6e76ec43ad8bb5e5b5f177b20592e1461/crates/zeroclaw-kernel)，清单版本仍为 0.9.1。这是固定的开发提交，升级时以完整提交号为准。

上游 [MIT](../LICENSE-MIT) 或 [Apache-2.0](../LICENSE-APACHE) 双许可。[NOTICE](../NOTICE) 和两份许可由 [chaobot.rc](../desktop/native/chaobot.rc) 嵌入 EXE。产品继续使用 ChaoBot 品牌。内核源码没有本地补丁。构建时需要 Rust GNU、MinGW-w64、Git 及首次下载依赖所需的网络。运行时无需安装 Rust 或 ZeroClaw，无单独的 ZeroClaw 服务或配置文件。

### 与旧版五个本地模块的分工

旧版只有本地裁剪的五个 0.3.0 模块，循环在 `llm.rs`，最多五轮。现有数据库和协议仍由这些模块读写。Cargo 用 `zc-*` 别名区分来自同一 Git 提交的上游依赖。核对依赖时应同时查版本、来源和实际调用点。

| 环节 | 上游负责 | ChaoBot 保留 |
| --- | --- | --- |
| 回合与工具 | `zeroclaw-kernel` 的 Agent、原生调度器、工具调用历史、停止条件 | 业务工具和关联原消息 ID 的执行记录 |
| 模型 | 上游 API、可靠性策略和工具模式 | 本地 API 和 providers 负责 HTTP、分片、原始结束原因与协议转换 |
| 会话 | 上游整轮裁剪、恢复和当前回合的上下文 | 本地 session 持久化、全文搜索、滚动摘要和压缩水位 |
| 记忆 | 上游 Memory 接口、检索和注入流程 | 本地 memory 管理旧 SQLite 表、按会话检索和显式写入 |
| 权限 | 上游范围化工具注册、白名单和非交互准入 | 目录、会话、风险、企微身份及需要用户确认的持久审批 |

本地 tool-call-parser 的文本解析不能授权工具。上游 kernel 本身依赖 tools、service 等库，部分代码会增加体积。未引入 ZeroClaw 应用、runtime、gateway 或 channels 进程。关闭内核默认的 Prometheus 和 schema-export 功能。工具可用性按注册表限制。

## 一轮消息如何运行

1. GPUI 通过本机 API 进入 `run_master_message`。默认企微回调按机器人、聊天类型、聊天 ID 和发送人隔离。开启 `wecom.shareDesktop` 且白名单是单一 UserID 时，仅该成员的私聊与桌面共用由机器人和成员确定的新作用域。两端的主对话串行受理，任务在后台执行。显式控制命令、取消和高风险命令的前置拦截仍在宿主内。
2. [agent.rs](../desktop/resident/src/backend/llm/agent.rs) 按当前作用域装配上游 `Agent`。用 `trim_to_recent_turns` 按整轮裁剪历史，再用 `seed_history` 恢复。当前输入只传给 [Agent::turn](https://github.com/zeroclaw-labs/zeroclaw/blob/21873db6e76ec43ad8bb5e5b5f177b20592e1461/crates/zeroclaw-kernel/src/agent/agent.rs#L4959)。它驱动 [上游工具循环](https://github.com/zeroclaw-labs/zeroclaw/blob/21873db6e76ec43ad8bb5e5b5f177b20592e1461/crates/zeroclaw-kernel/src/agent/turn/mod.rs)、原生调度、重复检测和默认 10 次迭代预算。没有旧五轮循环或失败后切回第二套 Agent。
3. 上游 `ReliableModelProvider` 管理模型调用。[传输适配](../desktop/resident/src/backend/llm/agent/provider.rs) 复用本地 OpenAI 兼容及 Anthropic HTTP 协议、SSE 和完整性校验。上游结构化响应不保留原始结束原因，宿主在转换前校验工具 ID、JSON 和完成标志。桌面增量在 HTTP 接收时过滤，模型推理不进入主对话的回执或历史。部分流、拒绝和不完整调用不得借重试触发写入。
4. 使用上游 `ScopedToolRegistry` 的 `SuppliedOnly` 模式、`SecurityPolicy` 白名单及非交互式 `ApprovalManager`。只准进入十个业务适配器，未注册通用 Shell、文件工具、浏览器、MCP、外设或子 Agent。禁止文本解析派单。[业务工具](../desktop/resident/src/backend/llm/agent/tools.rs) 再比对原生调用和本轮输入，保留目标核对、连接世代、审批、去重和原子步骤记录。只有显式要求才能写记忆。每轮最多一次写入，外部写操作不能混入批量调用。查询返回上游继续判断。派单、配置、文件发送或拦截使用实际回执结束，不再向外发起模型调用。
5. [只读记忆视图](../desktop/resident/src/backend/llm/agent/memory.rs) 把当前会话的 SQLite 命中交给上游记忆注入器。关闭无条件自动保存。上游回合末摘要使用私有实现并改写内存历史，不能直接提交 ChaoBot 的消息序号。保留现有后台滚动摘要与递增水位，避免双写。达到 5,000 估算 tokens 时压缩旧轮次，保留约 2,200 tokens 的完整近期轮次。原消息保留。摘要和记忆不能授权任务。
6. 后台日志中 `zeroclaw_kernel::Agent::turn` 的 `requests` 和 `tools` 来自上游 Observer 的 LlmRequest 和 ToolCall 事件。请求数表示内核调用 provider 的次数，可能包括直接返回已确认回执的本地调用。网络请求数以模拟服务记录为准。

### 用会话简称续接

在当前聊天明确了工作区后，可以说“把触发远程那个会话续上，让他汇报下仓库最近有哪些改动”。[目标校验](../desktop/resident/src/backend/targets.rs) 从任务正文前的指令中取出用户给出的标题片段，在该工作区内核对唯一的会话。只有 Agent 提出原生续接调用，并且工作区、会话 ID、任务正文和权限校验都通过，才会安排任务。派发前再次读取列表，防止查询期间出现重名、归档、改名或忙碌。没有工作区焦点时无法仅凭简称续接。读取会话本身不改变目标，也不允许改为新建。

也可以分两轮续跑。先说 `续跑 “AI 编码助手能做什么”`，等主控核实完整标题、成功读取唯一空闲的会话并追问指令，再说 `问问他最擅长什么`。这次追问仅对紧接着的下一条消息有效，要求同一主对话、同一 DSH 连接、精确的工作区和会话 ID，任务正文必须与用户原文一致。普通查询不会触发这项授权。换话题、重连或重启后，需要重新指定会话或按提示确认。

## 跨端确认和投递

[派单确认](../desktop/resident/src/backend/confirm.rs)将本轮原文、优化指令、摘要、目标列表、配置、文件回传选项、用户作用域、随机确认码与生成时间一起做 SHA-256 校验。桌面和企微共享 3600 字节的整卡上限，超限或无法按原文展示时不生成可执行方案。确认时要求同一作用域有完整的助手消息，重新核对目录和会话。任务创建与确认码消费在同一次写入中完成。升级前未执行的旧格式方案需要重新发起。

[手机审批与通知](../desktop/resident/src/backend/mobile.rs)仅为绑定身份生成单独的审批码。核对当前绑定、快照全文与审批单后，通过原有审批事务领取执行权。无法完整呈现的命令须在电脑核对。重启时不会重放执行中的命令。关键提醒随状态落盘，每条独立等待企微回执，每次连接最多尝试三次。回执丢失可能导致重复提醒，重发通知不会重新执行任务。文件上传和 DSH 实时问答仍依赖原连接或进程。

配置损坏或丢失时尝试读取 `config.prev.json`，暂时停用企微。请核对机器人、成员与共享选项后再保存。写入配置时仅备份可解析的主文件。

## 升级及回退

继续使用同一份 `config.json`、`state.json`、`sessions.db` 和 `memory/brain.db`，保留原消息 ID、目录焦点、任务、审批、去重和归档格式。无表迁移。原先没有归属的旧消息仍能查看，不会自动归给当前聊天。候选版内置桥接插件 0.2.1，端点及协议不变。单 EXE 使用按插件版本命名的独立目录，保留旧版文件。如需安装插件，请选用与 EXE 同批提供的插件包。

先退出托盘后台，再备份整个数据目录。切换 EXE 前确认旧进程退出，避免新窗口复用旧后台。回退时退出候选版，用原 EXE 打开同一目录即可。若要恢复整份快照，先另存当前目录以免丢失切换后产生的消息。中断中或回执不明的任务先按[恢复说明](AGENT_EXECUTION.md)核对。

## 复验

Windows 上预留 8787 端口。使用 Node.js 22.13 以上版本并启用内置 SQLite。先保留已通过的旧版 `target/ChaoBot.exe`，在项目根目录执行以下命令。隔离脚本会打开本机窗口，不要同时启动其他实例。

```powershell
$env:RUST_MIN_STACK = '16777216'
cargo test --locked --workspace --lib
./scripts/build-native.ps1 -Test -Candidate
$env:CHAOBOT_TEST_EXE = (Resolve-Path target/candidate/ChaoBot.exe).Path
node scripts/smoke-master-agent.mjs
node scripts/smoke-resume-agent.mjs
node scripts/smoke-agent-kernel.mjs
node scripts/smoke-dsh-workspaces.mjs
cargo test --locked -p chaobot-desktop --lib installed_exe_wecom_loopback -- --ignored --nocapture
$env:CHAOBOT_ROUNDS = '3'
$env:CHAOBOT_CHECK_REUSE = '1'
node scripts/verify-core.mjs target/ChaoBot.exe native
node scripts/verify-core.mjs target/candidate/ChaoBot.exe native
cargo tree --locked --manifest-path desktop/native/Cargo.toml -e normal --prefix none | Select-String '^zeroclaw'
```

运行 `node scripts/smoke-resume-agent.mjs --manual` 可用真实输入框执行前两轮。等控制台显示 READY 和 MANUAL 两条测试文本后，在临时窗口逐条输入，等第一轮结束再发第二条。后续自动重启并核对 14 种拒绝情况和 4 次续接。测试后退出临时实例。该模式只供隔离测试，不要在临时窗口填写真实配置。

企微进程测试使用保留的假身份、固定假密钥、同一临时 DSH_HOME 和数据目录、本机模型地址以及临时端口。它只对该假身份提供回环传输，不会重定向正常账号。模拟模型按预设脚本响应，有些回答故意错误。通过测试证明请求参数、隔离、回执和拒绝行为。实际模型对中文意图的判断、真实企微投递和真实 DSH 操作仍需另行授权验证。

升级内核时同时更新 [依赖](../desktop/resident/Cargo.toml) 中所有 `zc-*` 的 rev、日志来源标记和两份 Cargo.lock。审查工具注册和原生载荷格式。特别注意 `assemble_prepared` 是上游公开但隐藏文档的接口，不能假定跨版本稳定。复跑这些测试并比较启动、体积和 DLL 导入。
