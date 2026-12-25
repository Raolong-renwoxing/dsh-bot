import type {
  ActivityEvent,
  ApprovalRequest,
  ChatMessage,
  ConfigUpdatePayload,
  ConnectivityTestResult,
  HealthSnapshot,
  MaskedConfig,
  RoutineItem,
  ToolScanItem,
  WorkerKind,
  WorkerTask,
} from "@/types/chaobot";

const minsAgo = (m: number) => new Date(Date.now() - m * 60_000).toISOString();

export interface MockSnapshot {
  health: HealthSnapshot;
  config: MaskedConfig;
  toolScans: ToolScanItem[];
  tasks: WorkerTask[];
  messages: Record<string, ChatMessage[]>;
  approvals: Record<string, ApprovalRequest>;
  routines: RoutineItem[];
  activities: ActivityEvent[];
  daemonLogs: string[];
}

export function createInitialMockSnapshot(): MockSnapshot {
  const approvalPushId = "apr-901";

  const approvals: Record<string, ApprovalRequest> = {
    [approvalPushId]: {
      id: approvalPushId,
      taskId: "t-104",
      worker: "claude",
      category: "git_push",
      actionLabel: "推送远端 (git push)",
      targetPath: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      branchName: "chaobot/t-104-cache-tests",
      commandPreview: "git push -u origin chaobot/t-104-cache-tests",
      impactSummary:
        "将把 3 个本地提交（新增 18 条 Redis 缓存击穿与过期单测，修改 4 个文件，+312 / -19）推送至远端 origin 仓库。",
      status: "pending",
      createdAt: minsAgo(3),
    },
  };

  const tasks: WorkerTask[] = [
    {
      id: "t-104",
      title: "补全缓存层单元测试并推送分支",
      worker: "claude",
      projectName: "dsh-bot",
      repoRoot: "D:/code/dsh-bot",
      workingDir: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      worktreePath: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      branchName: "chaobot/t-104-cache-tests",
      nativeSessionId: "cc_01JRT9A8K2M",
      status: "waiting_approval",
      archived: false,
      unread: true,
      lastPrompt: "把缓存层单测补全，顺便验证并发穿透，测试全绿后推送分支",
      lastOutputPreview: "18 项单测全部通过，已拦截 git push 等待你的审批确认。",
      diffSummary: "4 个文件变更 · +312 / -19 · 18 passed, 0 failed",
      diffPatch: `diff --git a/crates/cache/src/store.rs b/crates/cache/src/store.rs
index 4b9e102..9a7c311 100644
--- a/crates/cache/src/store.rs
+++ b/crates/cache/src/store.rs
@@ -84,6 +84,18 @@ impl CacheStore {
+    pub async fn get_or_load_singleflight<F, Fut>(&self, key: &str, loader: F) -> Result<Vec<u8>>
+    where
+        F: FnOnce() -> Fut,
+        Fut: Future<Output = Result<Vec<u8>>>,
+    {
+        if let Some(hit) = self.get_fresh(key).await? {
+            return Ok(hit);
+        }
+        let _guard = self.inflight.acquire(key).await;
+        if let Some(hit) = self.get_fresh(key).await? {
+            return Ok(hit);
+        }
+        let val = loader().await?;
+        self.put_with_ttl(key, &val, self.default_ttl).await?;
+        Ok(val)
+    }
 }`,
      terminalTail: [
        "[14:21:04] $ git worktree add .chaobot-worktrees/t-104 -b chaobot/t-104-cache-tests",
        "[14:21:19] claude> 读取 crates/cache/src/store.rs 与既有集成测试...",
        "[14:22:08] claude> 新增 singleflight 防击穿逻辑与 18 个边界测试用例",
        "[14:22:41] $ cargo test -p zeroclaw-memory -- cache",
        "[14:22:49] test result: ok. 18 passed; 0 failed; 0 ignored; finished in 1.42s",
        "[14:22:53] [RiskGate] 拦截高风险命令: git push -u origin chaobot/t-104-cache-tests",
        "[14:22:53] [Supervisor] 已推送审批卡片至桌面端与企业微信，等待本人确认...",
      ],
      createdAt: minsAgo(26),
      updatedAt: minsAgo(3),
    },
    {
      id: "t-105",
      title: "排查登录态 15 分钟异常过期问题",
      worker: "codex",
      projectName: "dsh-bot",
      repoRoot: "D:/code/dsh-bot",
      workingDir: "D:/code/dsh-bot/.chaobot-worktrees/t-105",
      worktreePath: "D:/code/dsh-bot/.chaobot-worktrees/t-105",
      branchName: "chaobot/t-105-auth-refresh",
      nativeSessionId: "cx_8821f9a0",
      status: "running",
      archived: false,
      unread: false,
      lastPrompt: "排查下为什么企微回调刷新 token 在第 15 分钟会偶发失效",
      lastOutputPreview: "正在对比 clock_skew_secs 与 token 续期窗口，准备跑回归复现脚本…",
      diffSummary: "2 个文件变更 · +48 / -11 · 正在运行回归校验",
      diffPatch: `diff --git a/src/auth/mod.rs b/src/auth/mod.rs
index 11c9e21..d2a458e 100644
--- a/src/auth/mod.rs
+++ b/src/auth/mod.rs
@@ -142,7 +142,9 @@ impl TokenRefresher {
-    const REFRESH_LEAD_SECS: i64 = 60;
+    // 提前 180 秒续期并容忍 30 秒时钟偏移，避免边界并发失效
+    const REFRESH_LEAD_SECS: i64 = 180;
+    const CLOCK_SKEW_GRACE_SECS: i64 = 30;`,
      terminalTail: [
        "[14:24:11] $ codex exec --sandbox workspace-write",
        "[14:24:18] codex> 检索 token refresh 逻辑: src/auth/mod.rs:142",
        "[14:24:46] codex> 定位到并发续期竞争窗口，正在补充双检锁并运行测试...",
      ],
      createdAt: minsAgo(11),
      updatedAt: minsAgo(1),
    },
    {
      id: "t-103",
      title: "分析昨晚网关 502 抖动与慢查询日志",
      worker: "dsh",
      projectName: "gateway-ops",
      repoRoot: "D:/code/gateway-ops",
      workingDir: "D:/code/gateway-ops",
      branchName: "main",
      nativeSessionId: "dsh_sess_4402",
      status: "completed",
      archived: false,
      unread: false,
      lastPrompt: "汇总昨晚 23:00-02:00 的 502 报错与 SQLite 锁等待尖刺",
      lastOutputPreview: "已完成归因报告：01:14 定时索引重建导致 WAL checkpoint 阻塞 4.8s。",
      diffSummary: "只读分析 · 已沉淀至长期记忆 #mem-419",
      terminalTail: [
        "[13:40:02] dsh> 连接本地 DSH Web (127.0.0.1:39180) 会话 dsh_sess_4402",
        "[13:40:19] dsh> 扫描 142,890 行日志，定位 19 次 502 峰值集中在 01:14:22",
        "[13:41:05] dsh> 报告已生成并同步写入 ZeroClaw SQLite 长期记忆。",
      ],
      createdAt: minsAgo(68),
      updatedAt: minsAgo(42),
    },
    {
      id: "t-099",
      title: "裁剪上游非企微渠道并修复编译告警",
      worker: "claude",
      projectName: "dsh-bot",
      repoRoot: "D:/code/dsh-bot",
      workingDir: "D:/code/dsh-bot",
      branchName: "ChaoBot",
      nativeSessionId: "cc_01JRQ11X",
      status: "completed",
      archived: true,
      unread: false,
      lastPrompt: "移除 Telegram/Slack 等多余渠道并确保 cargo check 零告警",
      lastOutputPreview: "已完成裁剪，二进制体积减少 41%，全部 62 个测试通过。",
      diffSummary: "14 个文件变更 · +184 / -1,940",
      createdAt: minsAgo(480),
      updatedAt: minsAgo(410),
    },
    {
      id: "t-096",
      title: "验证 Windows 路径反斜杠转义边界",
      worker: "codex",
      projectName: "dsh-bot",
      repoRoot: "D:/code/dsh-bot",
      workingDir: "D:/code/dsh-bot",
      branchName: "chaobot/t-096-win-paths",
      nativeSessionId: "cx_7710a2d",
      status: "completed",
      archived: true,
      unread: false,
      lastPrompt: "补齐 Windows 下 worktree 路径规范化单测",
      lastOutputPreview: "已修复 UNC 路径前缀问题并通过 Windows CI 验证。",
      diffSummary: "3 个文件变更 · +74 / -12",
      createdAt: minsAgo(1440),
      updatedAt: minsAgo(1390),
    },
  ];

  const messages: Record<string, ChatMessage[]> = {
    chaobot: [
      {
        id: "msg-1",
        sessionId: "chaobot",
        role: "user",
        source: "wecom",
        content: "让 Claude 把缓存层单测补全，顺便验证并发穿透，全绿后把分支推上去。",
        createdAt: minsAgo(26),
      },
      {
        id: "msg-2",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "收到，已为 **Claude Code** 创建隔离 `git worktree` 并后台派单。常规改代码与跑测试会自动推进，涉及远端 `git push` 时会先弹卡片等你确认。",
        createdAt: minsAgo(26),
        dispatchTaskId: "t-104",
      },
      {
        id: "msg-3",
        sessionId: "chaobot",
        role: "user",
        source: "desktop",
        content: "再让 Codex 同步查一下登录态 15 分钟偶发过期的问题，别阻塞这边。",
        createdAt: minsAgo(11),
      },
      {
        id: "msg-4",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "已并行派发给 **Codex**（独立工作区 `chaobot/t-105-auth-refresh`，与 `t-104` 互不干扰），正在定位 token 续期窗口并执行回归脚本。",
        createdAt: minsAgo(11),
        dispatchTaskId: "t-105",
      },
      {
        id: "msg-5",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "任务 **t-104** 的 18 项缓存单测已全部通过。Claude 请求执行远端推送，因触发高风险保护规则已暂停，请确认是否放行：",
        createdAt: minsAgo(3),
        approvalId: approvalPushId,
      },
    ],
    "t-104": [
      {
        id: "m104-1",
        sessionId: "t-104",
        role: "user",
        source: "wecom",
        content: "把缓存层单测补全，顺便验证并发穿透，测试全绿后推送分支。",
        createdAt: minsAgo(26),
      },
      {
        id: "m104-2",
        sessionId: "t-104",
        role: "assistant",
        content:
          "已在独立 worktree `chaobot/t-104-cache-tests` 中完成排查与实现：\n\n1. 在 `crates/cache/src/store.rs` 增加 `get_or_load_singleflight`，对同 key 并发回源请求做互斥收敛。\n2. 补齐 18 个单元测试，覆盖冷启动穿透、TTL 边界过期、并发回源异常回滚与空值防穿透。\n3. 执行 `cargo test -p zeroclaw-memory -- cache`，结果 **18 passed, 0 failed (1.42s)**。\n\n准备推送到远端前已被安全策略拦截，等待你确认后立即推送。",
        createdAt: minsAgo(4),
        steps: [
          {
            id: "s1",
            tool: "Read",
            summary: "读取 crates/cache/src/store.rs 与既有测试夹具",
            durationMs: 620,
            status: "done",
          },
          {
            id: "s2",
            tool: "Edit",
            summary: "实现 get_or_load_singleflight 并发防击穿逻辑",
            durationMs: 2840,
            status: "done",
          },
          {
            id: "s3",
            tool: "Write",
            summary: "新增 18 条缓存并发与过期边界单测",
            durationMs: 4120,
            status: "done",
          },
          {
            id: "s4",
            tool: "Bash",
            summary: "cargo test -p zeroclaw-memory -- cache · 18 passed",
            durationMs: 1420,
            status: "done",
          },
        ],
        approvalId: approvalPushId,
      },
    ],
    "t-105": [
      {
        id: "m105-1",
        sessionId: "t-105",
        role: "user",
        source: "desktop",
        content: "排查下为什么企微回调刷新 token 在第 15 分钟会偶发失效。",
        createdAt: minsAgo(11),
      },
      {
        id: "m105-2",
        sessionId: "t-105",
        role: "assistant",
        content:
          "已定位核心诱因：`src/auth/mod.rs` 中的 `REFRESH_LEAD_SECS` 仅有 60 秒，当企微长连接心跳与并发请求同时撞在过期临界点时会触发双刷新竞争。\n\n我已将提前续期窗口调至 180 秒并引入 30 秒时钟偏移宽限，正在运行并发回归压测脚本验证稳定性…",
        createdAt: minsAgo(1),
        streaming: true,
        steps: [
          {
            id: "s105-1",
            tool: "Grep",
            summary: "检索 REFRESH_LEAD_SECS 与 wecom_ws token 刷新调用链",
            durationMs: 410,
            status: "done",
          },
          {
            id: "s105-2",
            tool: "Edit",
            summary: "调整续期提前量并补充双检锁保护",
            durationMs: 1580,
            status: "done",
          },
          {
            id: "s105-3",
            tool: "Bash",
            summary: "运行 auth::tests::concurrent_refresh_stress…",
            durationMs: 3200,
            status: "running",
          },
        ],
      },
    ],
    "t-103": [
      {
        id: "m103-1",
        sessionId: "t-103",
        role: "user",
        source: "wecom",
        content: "汇总昨晚 23:00-02:00 的 502 报错与 SQLite 锁等待尖刺。",
        createdAt: minsAgo(68),
      },
      {
        id: "m103-2",
        sessionId: "t-103",
        role: "assistant",
        content:
          "已完成日志聚合（共扫描 142,890 行）：\n\n- **峰值时间**：`01:14:22 – 01:14:27`（持续 4.8 秒，触发 19 次 502）\n- **根因**：夜间任务在同一毫秒触发 `VACUUM` 与批量写入，导致 SQLite WAL checkpoint 独占写锁。\n- **建议**：改为 `PRAGMA wal_checkpoint(PASSIVE)` 并将 `busy_timeout` 提升至 `5000ms`。\n\n结论已沉淀至长期记忆 `#mem-419`，后续聊 `gateway-ops` 时会自动带入上下文。",
        createdAt: minsAgo(42),
        steps: [
          {
            id: "s103-1",
            tool: "DSH Query",
            summary: "聚合 23:00-02:00 网关 502 时间分布与耗时分位",
            durationMs: 2150,
            status: "done",
          },
          {
            id: "s103-2",
            tool: "Memory Save",
            summary: "写入项目长期记忆 #mem-419 (gateway-ops)",
            durationMs: 190,
            status: "done",
          },
        ],
      },
    ],
  };

  const toolScans: ToolScanItem[] = [
    {
      worker: "claude",
      name: "Claude Code",
      binPath: "C:\\Users\\Dev\\.local\\bin\\claude.exe",
      installed: true,
      loggedIn: true,
      version: "v1.0.48",
      latencyMs: 86,
    },
    {
      worker: "codex",
      name: "Codex",
      binPath: "C:\\Users\\Dev\\AppData\\Roaming\\npm\\codex.cmd",
      installed: true,
      loggedIn: false,
      version: "v0.19.2",
      latencyMs: 112,
      hint: "检测到 Codex 已安装但未登录，完成授权后点重检",
    },
    {
      worker: "dsh",
      name: "DSH (DeepSeek Harness)",
      binPath: "C:\\Users\\Dev\\.cargo\\bin\\dsh.exe",
      installed: true,
      loggedIn: true,
      version: "v0.7.4 · 端口 39180",
      latencyMs: 42,
    },
  ];

  const health: HealthSnapshot = {
    daemonOnline: true,
    mode: "demo",
    endpoint: "http://127.0.0.1:8787",
    uptimeSecs: 14820,
    updatedAt: new Date().toISOString(),
    services: [
      {
        id: "daemon",
        label: "ZeroClaw 守护进程",
        state: "online",
        latencyMs: 4,
        detail: "127.0.0.1:8787 回环监听正常",
      },
      {
        id: "model",
        label: "主控大模型",
        state: "online",
        latencyMs: 142,
        detail: "deepseek-chat · 连接稳定",
        fixTab: "model",
      },
      {
        id: "wecom",
        label: "企业微信长连接",
        state: "online",
        latencyMs: 68,
        detail: "已绑定本人私聊 · 实时双向同步",
        fixTab: "wecom",
      },
      {
        id: "claude",
        label: "Claude Code",
        state: "online",
        latencyMs: 86,
        detail: "v1.0.48 · 已授权就绪",
        fixTab: "tools",
      },
      {
        id: "codex",
        label: "Codex",
        state: "warning",
        latencyMs: 112,
        detail: "检测到 Codex 已安装但未登录，完成授权后点重检",
        fixTab: "tools",
      },
      {
        id: "dsh",
        label: "DSH",
        state: "online",
        latencyMs: 42,
        detail: "v0.7.4 · 本地 Web 托管正常",
        fixTab: "tools",
      },
    ],
  };

  const config: MaskedConfig = {
    isConfigured: true,
    model: {
      provider: "openai-compatible",
      baseUrl: "https://api.deepseek.com/v1",
      modelName: "deepseek-chat",
      hasApiKey: true,
      maskedApiKey: "sk-••••••••••••••••9a3f",
    },
    wecom: {
      enabled: true,
      corpId: "ww8a42c9f10b4e7d21",
      agentId: "1000018",
      botId: "chaobot_ws_prod",
      hasSecret: true,
      maskedSecret: "••••••••••••••••••••",
      allowedUserId: "raolong",
    },
    tools: {
      defaultWorker: "claude",
      defaultRepoRoot: "D:/code/dsh-bot",
      claudeBin: "claude",
      codexBin: "codex",
      dshBin: "dsh",
      dshPort: 39180,
    },
    safety: {
      requireHighRiskApproval: true,
      isolateWorktreesByDefault: true,
      stallTimeoutSecs: 180,
      turnTimeoutSecs: 1800,
      maxConcurrentTasks: 3,
      highRiskActions: [
        "git_push",
        "delete_branch_or_tag",
        "delete_files",
        "merge_branch_or_pr",
        "destructive_git_reset",
      ],
    },
  };

  const routines: RoutineItem[] = [
    {
      id: "rt-1",
      name: "晨间仓库健康与依赖巡检",
      description: "每日检查 git status、未合并 worktree 分支与过时高危依赖，异常自动发企微摘要。",
      cron: "0 9 * * 1-5",
      cronLabel: "工作日 09:00",
      worker: "claude",
      repoRoot: "D:/code/dsh-bot",
      enabled: true,
      running: false,
      lastStatus: "success",
      lastRunAt: minsAgo(195),
      lastSummary: "主分支干净，cargo audit 0 高危漏洞，2 个已完成 worktree 待清理。",
      nextRunLabel: "明天 09:00",
    },
    {
      id: "rt-2",
      name: "闲置 Git Worktree 定期清理",
      description: "扫描超过 48 小时无活动的隔离工作区，清理前自动发起琥珀审批确认。",
      cron: "30 18 * * 5",
      cronLabel: "每周五 18:30",
      worker: "codex",
      repoRoot: "D:/code/dsh-bot",
      enabled: true,
      running: false,
      lastStatus: "idle",
      lastRunAt: minsAgo(2880),
      lastSummary: "上次共回收 3 个已合并 worktree，释放 640 MB 磁盘空间。",
      nextRunLabel: "周五 18:30",
    },
    {
      id: "rt-3",
      name: "夜间网关异常日志洞察",
      description: "由 DSH 自动聚类 5xx、慢查询与 watchdog 告警并归档至项目长期记忆。",
      cron: "0 8 * * *",
      cronLabel: "每天 08:00",
      worker: "dsh",
      repoRoot: "D:/code/gateway-ops",
      enabled: true,
      running: false,
      lastStatus: "warning",
      lastRunAt: minsAgo(255),
      lastSummary: "发现 01:14 存在 19 次 502 峰值，已自动生成任务 t-103 报告。",
      nextRunLabel: "明天 08:00",
    },
    {
      id: "rt-4",
      name: "企微通道与本机 CLI 心跳自检",
      description: "每 30 分钟验证企微 WebSocket 活跃状态及本机工具登录态，断连自动重拨。",
      cron: "*/30 * * * *",
      cronLabel: "每 30 分钟",
      worker: "dsh",
      repoRoot: "D:/code/dsh-bot",
      enabled: false,
      running: false,
      lastStatus: "success",
      lastRunAt: minsAgo(48),
      lastSummary: "企微延迟 68 ms；提示 Codex 授权已过期需重新登录。",
      nextRunLabel: "已暂停",
    },
  ];

  const activities: ActivityEvent[] = [
    {
      id: "act-1",
      kind: "approval",
      title: "t-104 请求远端推送审批",
      detail: "Claude Code · git push -u origin chaobot/t-104-cache-tests",
      sessionId: "t-104",
      worker: "claude",
      timestamp: minsAgo(3),
    },
    {
      id: "act-2",
      kind: "dispatch",
      title: "派发任务 t-105 至 Codex",
      detail: "排查登录态 15 分钟异常过期问题 · worktree 隔离",
      sessionId: "t-105",
      worker: "codex",
      timestamp: minsAgo(11),
    },
    {
      id: "act-3",
      kind: "wecom",
      title: "企微私聊同步新指令",
      detail: "已收到手机端派单并创建隔离工作区 chaobot/t-104-cache-tests",
      sessionId: "chaobot",
      timestamp: minsAgo(26),
    },
    {
      id: "act-4",
      kind: "completed",
      title: "t-103 日志分析完成",
      detail: "DSH · 定位 SQLite WAL checkpoint 阻塞并写入长期记忆 #mem-419",
      sessionId: "t-103",
      worker: "dsh",
      timestamp: minsAgo(42),
    },
    {
      id: "act-5",
      kind: "routine",
      title: "晨间仓库健康巡检完成",
      detail: "Claude Code · 0 高危漏洞，主分支无冲突",
      timestamp: minsAgo(195),
    },
  ];

  const daemonLogs = [
    "[14:18:02] INFO zeroclaw::daemon — ChaoBot 工程主管守护进程已就绪 (127.0.0.1:8787)",
    "[14:18:03] INFO wecom_ws — 企业微信智能机器人长连接握手成功 (68ms)",
    "[14:21:04] INFO supervisor — 创建隔离 worktree: .chaobot-worktrees/t-104",
    "[14:22:53] WARN risk_gate — 拦截高风险操作 git push (task=t-104, approval=apr-901)",
    "[14:24:11] INFO supervisor — 并行派发 Codex 任务 t-105 (branch=chaobot/t-105-auth-refresh)",
  ];

  return {
    health,
    config,
    toolScans,
    tasks,
    messages,
    approvals,
    routines,
    activities,
    daemonLogs,
  };
}

export async function mockTestModelConnectivity(payload: {
  baseUrl: string;
  modelName: string;
  apiKey?: string;
  hasExistingKey: boolean;
}): Promise<ConnectivityTestResult> {
  await delay(520);
  if (!payload.baseUrl.trim() || !payload.modelName.trim()) {
    return {
      ok: false,
      latencyMs: 0,
      message: "请先填写完整的模型接口地址和模型名称。",
    };
  }
  if (!payload.apiKey?.trim() && !payload.hasExistingKey) {
    return {
      ok: false,
      latencyMs: 0,
      message: "尚未填入 API Key，请粘贴后再点击一键检测。",
    };
  }
  if (payload.apiKey?.trim().toLowerCase().includes("invalid")) {
    return {
      ok: false,
      latencyMs: 214,
      message: "大模型服务拒绝了当前密钥，请检查是否复制完整或余额充足。",
      fixHint: "前往服务商控制台确认密钥状态后重新粘贴。",
    };
  }
  return {
    ok: true,
    latencyMs: 118 + Math.floor(Math.random() * 45),
    message: `模型 ${payload.modelName} 握手成功`,
  };
}

export async function mockTestWeComConnectivity(payload: {
  corpId: string;
  agentId: string;
  allowedUserId: string;
  secret?: string;
  hasExistingSecret: boolean;
}): Promise<ConnectivityTestResult> {
  await delay(640);
  if (!payload.corpId.trim() || !payload.agentId.trim() || !payload.allowedUserId.trim()) {
    return {
      ok: false,
      latencyMs: 0,
      message: "请先补全 CorpID、AgentId 与本人企微账号白名单。",
    };
  }
  if (!payload.secret?.trim() && !payload.hasExistingSecret) {
    return {
      ok: false,
      latencyMs: 0,
      message: "尚未填写企业微信 Secret，补全后再发测试消息。",
    };
  }
  return {
    ok: true,
    latencyMs: 64 + Math.floor(Math.random() * 32),
    message: `已向 ${payload.allowedUserId} 发送测试消息，请在手机企微查收`,
  };
}

export async function mockSaveConfigAtomic(
  prev: MaskedConfig,
  next: ConfigUpdatePayload
): Promise<{ ok: true; config: MaskedConfig; message: string } | { ok: false; message: string }> {
  await delay(580);
  if (next.model.apiKey?.trim().toLowerCase().includes("bad")) {
    return {
      ok: false,
      message: "探活校验未通过：模型接口返回鉴权失败，已自动回滚至上一可用配置。",
    };
  }
  const updated: MaskedConfig = {
    isConfigured: true,
    model: {
      provider: next.model.provider,
      baseUrl: next.model.baseUrl,
      modelName: next.model.modelName,
      hasApiKey: prev.model.hasApiKey || Boolean(next.model.apiKey?.trim()),
      maskedApiKey: next.model.apiKey?.trim()
        ? `${next.model.apiKey.trim().slice(0, 3)}••••••••••••••••${next.model.apiKey.trim().slice(-4)}`
        : prev.model.maskedApiKey || "sk-••••••••••••••••",
    },
    wecom: {
      enabled: next.wecom.enabled,
      corpId: next.wecom.corpId,
      agentId: next.wecom.agentId,
      botId: next.wecom.botId,
      hasSecret: prev.wecom.hasSecret || Boolean(next.wecom.secret?.trim()),
      maskedSecret: prev.wecom.maskedSecret || "••••••••••••••••••••",
      allowedUserId: next.wecom.allowedUserId,
    },
    tools: { ...next.tools },
    safety: { ...next.safety },
  };
  return {
    ok: true,
    config: updated,
    message: "临时配置探活通过，已热更新生效。",
  };
}

export function detectWorkerFromPrompt(prompt: string, fallback: WorkerKind): WorkerKind {
  const lower = prompt.toLowerCase();
  if (lower.includes("codex")) return "codex";
  if (lower.includes("dsh") || lower.includes("deepseek")) return "dsh";
  if (lower.includes("claude")) return "claude";
  return fallback;
}

export function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
