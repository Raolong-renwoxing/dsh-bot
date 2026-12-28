# ChaoBot 性能基线与验收

配合[执行内核后续规划](AGENT_ROADMAP.md)使用。优先回答三个问题。用户需要等多久才能看到并操作任务？一次工具调用会带来多少本地写入？同时恢复多项任务时，哪些查询重复发生？

## 本机测量

**先验证首帧编码，再减少传输量。** 在 1 万条合成消息下，直接序列化的 WebSocket 首帧编码 P95 较现有实现降低约 51%，两种方式均产生 12,315,110 字节。此结果来自隔离实验，未修改应用实现，不能据此推断整个桌面重连会快一半。

| 消息数 | 状态文件 / 首帧字节数 | 复制状态 | 持久化快照 | 现有首帧编码 | 直接序列化样例 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 100 | 123,264 / 123,260 | 0.068 / 0.105 | 1.052 / 1.284 | 0.526 / 0.688 | 0.254 / 0.342 |
| 1,000 | 1,231,614 / 1,231,610 | 0.652 / 0.806 | 3.622 / 3.941 | 5.214 / 5.655 | 2.606 / 2.908 |
| 10,000 | 12,315,114 / 12,315,110 | 5.404 / 6.496 | 27.204 / 30.196 | 47.842 / 51.632 | 23.453 / 25.343 |

耗时列为 **P50 / P95，单位毫秒**。每档预热 2 次、测量 20 次，运行 3 轮，取各轮对应分位数的中位数。两种首帧编码交替先后顺序。1 万条时现有编码的单轮 P95 范围为 50.672–60.586 ms，样例为 25.266–26.889 ms。样本量适合选择优化方向，不作为发布承诺。

- **环境和数据**　Windows 本机，Rust 1.100.1，沿用仓库 release 优化配置。读取 `f14de8b` 的数据模型、写盘函数及首帧构造代码。单会话中用户与助手交替，每条正文固定 1,024 个 ASCII 字节。无任务、附件、审批、差异或思考内容。仅使用生成的测试数据。
- **持久化**　复制 `PersistedState` 单独计时。写盘计时包含 JSON 编码、临时文件写入、`sync_all` 和同目录替换。未计入写锁排队、状态变更、SQLite 索引、事件发布或并发干扰。各列分位数不能直接相加估计请求延迟。
- **首帧**　现有路径先构造 `serde_json::Value` 再转字符串。样例借用同一批字段直接编码，验证了这三组数据的 JSON 语义相同且字节数相等。未计入套接字传输、前端解析、React 渲染或等待重连定时器。仍需验证非空审批、工具步骤、文件和任务过滤。

## 成本从哪里来

| 现有路径 | 对下一轮设计的影响 |
| --- | --- |
| [状态提交](../desktop/src-tauri/src/backend/state.rs)持有写锁复制状态，写完快照后更新内存、索引和事件。[主控工具](../desktop/src-tauri/src/backend/llm.rs)调用前后各提交一次步骤 | 如果快照约 12.3 MB，5 次工具调用仅步骤记录就会产生约 123 MB 的逻辑快照写入。该数值是按 10 次提交推算，未计任务自身提交，也不等于设备实际写入量。不能通过延迟写入审批占用或省略工具开始记录来提速 |
| [启动接口](../desktop/src-tauri/src/backend/state.rs)与[事件首帧](../desktop/src-tauri/src/backend/server.rs)都包含消息历史。[前端状态](../desktop/src/store/useChaoBotStore.tsx)先接收启动数据，再接收 WebSocket 快照 | 启动和单次重连分开统计。优先减少中间对象，再按需加载历史。当前生成 JSON 值在读锁内，转字符串在锁外。改为直接编码后要实测读锁时长，防止写入排队 |
| [事件客户端](../desktop/src/services/api.ts)断开后等 8 秒再连接。[对账器](../desktop/src-tauri/src/backend/dsh_receipts.rs)通常每 2 秒重新检查。[桥接](../desktop/src-tauri/src/backend/dsh_bridge.rs)对现代实时流每 15 秒探测 | 将重连调度、桥接握手、会话状态查询、分页、终态提交和首屏展示分段测量。缩短编码时间无法消除等待定时器的时间。尝试本机服务就绪后提前重连，连续失败时退避并限制并发 |
| 启动遍历全部消息补录[会话索引](../crates/zeroclaw-session/src/lib.rs)。`build_context_window` 读取摘要之后的全部记录再裁剪。[记忆召回](../crates/zeroclaw-memory/src/lib.rs)按估算 token 选择结果 | 分开测试已有索引、空索引和压缩积压。优先复用现有会话序号、消息唯一键和整轮裁剪，测量数据库读取行数、注入 token 与主控首个模型请求前的本地耗时 |

## 性能验收方案

以下为**建议目标**。先在同机同构建采集完整应用基线，再决定是否调整门槛。每次只改变一个变量，耗时、内存和正确性一起比较。记录提交、构建配置、CPU、磁盘、数据规模与并发度。每项至少跑 3 轮，常规操作每轮至少采集 100 个样本，冷启动单独报告样本数与范围。

| 场景 | 对照与观测 | 首轮验收目标 |
| --- | --- | --- |
| 3.1 首帧编码 | 1 万条微基准，加一组含审批、DSH 回执、长中文、差异和附件引用的混合历史。生成首帧时并发提交审批 | 同机编码 P95 降低至少 30%，混合数据下提交 P95 和峰值内存各不恶化超过 10%。解码后字段一致，消息无丢失或重复 |
| 3.2 交付记账 | 1、8、32 个在途任务，交叉注入慢确认、断线与积压。记录每次任务完成的持久化次数、待发送条数、最老等待时间 | 交付意图随对应结果一次提交。已确认分片重发数为零，断线期间无空转写盘。恢复后积压可清空或明确转人工 |
| 4.1 启动与重连 | 100、1,000、10,000 条历史下，分别记录进程启动到首屏可操作、WS 建连到任务可操作及 HTTP 与 WS 合计响应字节。另测客户端掉线到恢复的总时间 | 万条样本首屏传输量减少至少 80%，WS 建连到可操作 P95 降低至少 30%。待决审批始终可见，翻页无缺口，保留未发送草稿 |
| 4.1 DSH 并发恢复 | 1、8、32 个会话，覆盖正常等待、子任务、人工输入、跨页换连接。按端点统计 RPC 数、峰值并发、远端终态到本地提交的耗时 | 在 8 个以上任务同时空闲的固定回放中，`session/list` 调用量降低至少 50%，对账延迟 P95 不恶化超过 10%。原提示词重发、跨连接拼页、缺证据误判成功均为零 |
| 4.1–4.2 索引与上下文 | 1 万条消息，全量重建、已建索引重启、压缩积压分别测试。记录补录耗时、读取行数、召回预算、请求准备时间和总 token | 重复启动索引阶段 P95 降低至少 50%，删除索引后可完整重建。长历史下请求准备 P95 降低至少 30%，召回不超配置预算，不能截断当前输入或丢失待决事项 |

**判定顺序**　先通过[恢复回归](AGENT_EXECUTION.md#自动化验收)，再比较性能。凡发生重复执行、提前发布、越权访问、丢失审批或恢复证据，立即回退该优化。基准条件变化时重测对照组，避免用不同机器的绝对耗时判断回归。

## 存储评估条件

建议在以下任一现象连续 3 轮复现后启动第五阶段评估。单次微基准结果不触发迁移。

- 在 1 万条混合历史、8 个并发任务下，实际提交 P95 超过 100 ms，且快照复制、编码和刷盘合计占单次提交主要耗时。
- 保持任务、审批与工具序列不变，消息数从 1,000 增至 10,000 后，每完成一个任务的逻辑写入字节增长超过 5 倍，且已观察到审批排队或桌面卡顿。

先验证减少无变化提交、缩小重复字段和批量补录索引的效果。若仍超出门槛，再比较现有快照与独立 SQLite 事务原型。任务、审批、结果、交付意图必须在同一权威事务内提交。ZeroClaw 会话搜索库继续作为可重建索引。避免两个可写事实源。

迁移前先保留原快照，在副本上校验任务数、消息 ID、审批状态、在途尝试和凭证。模拟导入中断、磁盘写满、重复启动与回退。切换后若已有新写入，需从最新状态导出兼容快照并核对在途记录，禁止用陈旧备份覆盖。原型只有在提交 P95 至少降低 30% 且恢复测试全部通过时才考虑切换。

## 复现实验

<details>
<summary>展开隔离微基准脚本（PowerShell 7，仓库根目录）</summary>

在新的 PowerShell 会话运行，需要本地 Git 提交 `f14de8b`、项目 Windows GNU 工具链和离线 Cargo 缓存。脚本在 `target/roadmap-*` 新建独立目录，打印路径并保留测试工程。它只使用数据模型和提取的快照代码，不启动 ChaoBot、DSH 或企微。临时目录与工具链环境变量只影响本次 PowerShell 进程。

```powershell
$ErrorActionPreference = 'Stop'
$env:Path = "$HOME\.cargo\bin;$HOME\sdk\winlibs\mingw64\bin;$HOME\.tools\w64devkit\bin;$env:Path"
if (!(Test-Path -LiteralPath "desktop/src-tauri/src/backend/models.rs")) { throw "Run in the ChaoBot repository root" }
$dir = Join-Path (Get-Location) ("target/roadmap-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path "$dir/src" -Force | Out-Null
$env:TEMP = $dir
$env:TMP = $dir
$env:CARGO_TARGET_DIR = "$dir/build"
$backend = 'desktop/src-tauri/src/backend'
function Read-ChaoBotBaseline($file) {
    $lines = git show "f14de8b:$backend/$file.rs"
    if ($LASTEXITCODE) { throw "git show failed" }
    return $lines -join [char]10
}
$models = Read-ChaoBotBaseline models
$state = Read-ChaoBotBaseline state
$server = Read-ChaoBotBaseline server
$writer = [regex]::Match($state, '(?ms)^fn write_snapshot\(.*?^}').Value
$frame = [regex]::Match($server, '(?ms)^        let snapshot = json!\(\{\s*"type":"execution_snapshot".*?^        \}\);').Value
if (!$writer -or !$frame) { throw "snapshot code not found" }
@'
[workspace]
[package]
name = "snapshot-probe"
version = "0.0.0"
edition = "2021"
[dependencies]
serde = { version = "=1.0.230", features = ["derive"] }
serde_json = "=1.0.157"
[profile.release]
opt-level = "z"
lto = "thin"
codegen-units = 1
strip = true
panic = "abort"
'@ | Set-Content "$dir/Cargo.toml" -Encoding utf8
$models | Set-Content "$dir/src/models.rs" -Encoding utf8
@'
#![allow(dead_code)]
mod backend {
    pub mod dsh_bridge {
        pub type DshBridgeStatus = serde_json::Value;
        pub fn read_dsh_bridge_file_config() -> (u16,String) { unreachable!() }
    }
}
mod models;
use models::*;
use serde_json::json;
use std::{hint::black_box, time::Instant, path::Path};
__WRITER__
fn ws(state: &PersistedState) -> String {
__FRAME__
    snapshot.to_string()
}
#[derive(serde::Serialize)]
struct Frame<'a> {
    r#type: &'static str,
    tasks: Vec<&'a WorkerTask>,
    approvals: &'a std::collections::HashMap<String, ApprovalRequest>,
    messages: &'a std::collections::HashMap<String, Vec<ChatMessage>>,
    activities: &'a [ActivityEvent],
    routines: &'a [RoutineItem],
}
fn direct(s: &PersistedState) -> String {
    serde_json::to_string(&Frame {
        r#type: "execution_snapshot",
        tasks: s.tasks.iter().filter(|t| t.worker == WorkerKind::Dsh).collect(),
        approvals: &s.approvals, messages: &s.messages,
        activities: &s.activities, routines: &s.routines,
    }).unwrap()
}
fn measure(f: fn(&PersistedState) -> String, state: &PersistedState) -> std::time::Duration {
    let t = Instant::now();
    let frame = black_box(f(state));
    let elapsed = t.elapsed();
    drop(frame);
    elapsed
}
fn main() {
    for n in [100, 1000, 10000] {
        let mut state: PersistedState = serde_json::from_value(json!({
            "taskCounter":1,"tasks":[],"messages":{},"approvals":{},
            "routines":[],"activities":[],"daemonLogs":[]
        })).unwrap();
        let msgs = (0..n).map(|i| ChatMessage {
            id:format!("m-{i:08}"), session_id:"chaobot".into(),
            role:if i%2==0 {"user"} else {"assistant"}.into(),
            content:"x".repeat(1024), created_at:"2026-12-26T00:00:00Z".into(),
            source:None, thinking:None, streaming:None, steps:None,
            dispatch_task_id:None, approval_id:None, error_card:None
        }).collect();
        state.messages.insert("chaobot".into(), msgs);
        let path = Path::new("probe.json");
        let mut timings = [vec![],vec![],vec![],vec![]];
        let ws_bytes = ws(&state).len();
        assert_eq!(ws_bytes, direct(&state).len());
        let parse = |s: String| serde_json::from_str::<serde_json::Value>(&s).unwrap();
        assert_eq!(parse(ws(&state)), parse(direct(&state)));
        for run in 0..22 {
            let t = Instant::now();
            let copy = black_box(state.clone());
            let a = t.elapsed();
            let t = Instant::now();
            write_snapshot(path, &copy).unwrap();
            let b = t.elapsed();
            let (c,d);
            if run%2 == 0 {
                c=measure(ws,&copy);
                d=measure(direct,&copy);
            } else {
                d=measure(direct,&copy);
                c=measure(ws,&copy);
            }
            if run >= 2 {
                for (v,d) in timings.iter_mut().zip([a,b,c,d]) {
                    v.push(d.as_secs_f64()*1000.);
                }
            }
        }
        let bytes = std::fs::metadata(path).unwrap().len();
        print!("rows={n} disk={bytes} ws={ws_bytes}");
        for (label,mut v) in ["clone","write","frame","direct"].into_iter().zip(timings) {
            v.sort_by(f64::total_cmp);
            print!(" {label} p50={:.3} p95={:.3}ms",v[9],v[18]);
        }
        println!();
    }
}
'@.Replace('__WRITER__', $writer).Replace('__FRAME__', $frame) | Set-Content "$dir/src/main.rs" -Encoding utf8
Write-Output $dir
Push-Location -LiteralPath $dir
try {
    cargo run --release --offline
    if ($LASTEXITCODE) { throw "benchmark failed" }
    foreach ($round in 2,3) {
        Write-Output "Run $round"
        & ".\build\release\snapshot-probe.exe"
        if ($LASTEXITCODE) { throw "benchmark failed" }
    }
} finally { Pop-Location }
```

</details>
