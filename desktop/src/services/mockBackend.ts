import type {
  ActivityEvent,
  ApprovalRequest,
  ChatMessage,
  ConfigUpdatePayload,
  ConnectivityTestResult,
  DshBridgeStatus,
  DshSessionSummary,
  DshTranscriptResponse,
  HealthSnapshot,
  MaskedConfig,
  RoutineItem,
  ToolScanItem,
  WorkerTask,
} from "@/types/chaobot";

const minsAgo = (m: number) => new Date(Date.now() - m * 60_000).toISOString();

export interface MockSnapshot {
  health: HealthSnapshot;
  config: MaskedConfig;
  toolScans: ToolScanItem[];
  dshBridge: DshBridgeStatus;
  dshSessions: DshSessionSummary[];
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
      worker: "dsh",
      category: "git_push",
      actionLabel: "推送远端 (git push)",
      targetPath: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      branchName: "chaobot/t-104-cache-tests",
      commandPreview: "git push -u origin chaobot/t-104-cache-tests",
      impactSummary:
        "将把 3 个本地提交（新增 18 条缓存击穿与过期单测，修改 4 个文件，+312 / -19）推送至远端 origin 仓库。",
      status: "pending",
      createdAt: minsAgo(3),
    },
  };

  const dshBridge: DshBridgeStatus = {
    connected: true,
    state: "connected",
    bridgeUrl: "ws://127.0.0.1:3091/bridge",
    bridgePort: 3091,
    hasToken: false,
    clientId: "desktop-bridge-demo",
    hostHome: "C:\\Users\\Dev\\.dsh",
    dshHomeDetected: true,
    pluginPathHint: "<仓库路径>\\packages\\dsh-desktop-bridge",
    workspaceCount: 2,
    workspaces: [
      { id: "ws-dsh-bot", name: "dsh-bot", path: "D:/code/dsh-bot" },
      { id: "ws-gateway-ops", name: "gateway-ops", path: "D:/code/gateway-ops" },
    ],
    detail: "已桥接 DSH 桌面端（预览模式 · 2 个工作区）",
  };

  const dshSessions: DshSessionSummary[] = [
    {
      id: "dsh_sess_4403",
      title: "梳理 Workspace Worker 多会话切换交互",
      cwd: "D:/code/dsh-bot",
      updatedAt: minsAgo(8),
      active: true,
      isSubagent: false,
      planPending: false,
    },
    {
      id: "dsh_sess_4402",
      title: "分析昨晚网关 502 抖动与慢查询日志",
      cwd: "D:/code/gateway-ops",
      updatedAt: minsAgo(1),
      active: true,
      isSubagent: false,
      planPending: false,
    },
    {
      id: "dsh_sess_4401",
      title: "补全缓存层单元测试并验证并发穿透",
      cwd: "D:/code/dsh-bot",
      updatedAt: minsAgo(26),
      active: false,
      isSubagent: false,
      planPending: false,
    },
  ];

  const tasks: WorkerTask[] = [
    {
      id: "t-104",
      title: "补全缓存层单元测试并推送分支",
      worker: "dsh",
      projectName: "dsh-bot",
      repoRoot: "D:/code/dsh-bot",
      workingDir: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      worktreePath: "D:/code/dsh-bot/.chaobot-worktrees/t-104",
      branchName: "chaobot/t-104-cache-tests",
      nativeSessionId: "dsh_sess_4401",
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
+        let val = loader().await?;
+        self.put_with_ttl(key, &val, self.default_ttl).await?;
+        Ok(val)
+    }
 }`,
      terminalTail: [
        "[14:21:04] $ git worktree add .chaobot-worktrees/t-104 -b chaobot/t-104-cache-tests",
        "[14:21:19] dsh> 已连接 DSH 桌面端会话 dsh_sess_4401",
        "[14:22:08] dsh> 新增 singleflight 防击穿逻辑与 18 个边界测试用例",
        "[14:22:49] test result: ok. 18 passed; 0 failed; finished in 1.42s",
        "[14:22:53] [RiskGate] 拦截高风险命令: git push -u origin chaobot/t-104-cache-tests",
      ],
      createdAt: minsAgo(26),
      updatedAt: minsAgo(3),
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
      diffSummary: "只读分析 · 已归档报告",
      terminalTail: [
        "[13:40:02] dsh> 已连接 DSH 桌面端会话 dsh_sess_4402",
        "[13:40:19] dsh> 扫描 142,890 行日志，定位 19 次 502 峰值集中在 01:14:22",
        "[13:41:05] dsh> 报告已生成。",
      ],
      createdAt: minsAgo(68),
      updatedAt: minsAgo(42),
    },
  ];

  const messages: Record<string, ChatMessage[]> = {
    chaobot: [
      {
        id: "msg-1",
        sessionId: "chaobot",
        role: "user",
        source: "desktop",
        content: "我的 dsh 当前有哪些运行的会话",
        createdAt: minsAgo(15),
      },
      {
        id: "msg-2",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "当前 DSH 桌面端共有 **1** 个运行中的会话：\n\n- 🟢 **分析昨晚网关 502 抖动与慢查询日志** (`dsh_sess_4402`)\n  - 目录：`D:/code/gateway-ops`",
        createdAt: minsAgo(15),
      },
      {
        id: "msg-3",
        sessionId: "chaobot",
        role: "user",
        source: "wecom",
        content: "让 DSH 把缓存层单测补全，顺便验证并发穿透，全绿后把分支推上去。",
        createdAt: minsAgo(26),
      },
      {
        id: "msg-4",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "收到，已派发给 **DSH 桌面端** 在后台执行。常规改代码与跑测试会自动推进，涉及远端 `git push` 时会先弹卡片等你确认：",
        createdAt: minsAgo(26),
        dispatchTaskId: "t-104",
      },
      {
        id: "msg-5",
        sessionId: "chaobot",
        role: "assistant",
        content:
          "任务 **t-104** 的 18 项缓存单测已全部通过。DSH 桌面端请求执行远端推送，因触发高风险保护规则已暂停，请确认是否放行：",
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
        thinking: "先检查缓存模块的并发读取路径，确认是否缺少 singleflight 防击穿保护，再补充边界单测。",
        content: "已补充 `singleflight` 并发防击穿与 18 条边界测试，全部通过。等待你审批 `git push`。",
        createdAt: minsAgo(4),
        steps: [
          {
            id: "s-1",
            tool: "DSH 桌面端",
            summary: "在 DSH 桌面端会话 dsh_sess_4401 完成执行",
            durationMs: 4200,
            status: "done",
          },
        ],
      },
    ],
  };

  const toolScans: ToolScanItem[] = [
    {
      worker: "dsh",
      name: "DSH 桌面端 (DeepSeek Harness Desktop)",
      binPath: "ws://127.0.0.1:3091/bridge · C:\\Users\\Dev\\.dsh",
      installed: true,
      loggedIn: true,
      version: "已桥接 · 2 个工作区",
      latencyMs: 1,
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
        label: "ChaoBot 本机后端",
        state: "online",
        latencyMs: 1,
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
        label: "企业微信",
        state: "online",
        latencyMs: 68,
        detail: "智能机器人 · 预览模式",
        fixTab: "wecom",
      },
      {
        id: "dsh",
        label: "DSH 桌面端",
        state: "online",
        latencyMs: 1,
        detail: "已桥接 DSH 桌面端 · 2 个工作区",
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
      botId: "chaobot_ws_prod",
      hasSecret: true,
      maskedSecret: "••••••••••••••••••••",
      allowedUserId: "*",
    },
    tools: {
      defaultWorker: "dsh",
      defaultRepoRoot: "D:/code/dsh-bot",
      dshBridgePort: 3091,
      dshBridgeToken: "",
    },
    safety: {
      requireHighRiskApproval: true,
      isolateWorktreesByDefault: false,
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
      name: "晨间仓库健康巡检",
      description: "通过 DSH 桌面端检查默认工作区 git 状态、未提交变更与分支整洁度。",
      cron: "0 9 * * 1-5",
      cronLabel: "工作日 09:00",
      worker: "dsh",
      repoRoot: "D:/code/dsh-bot",
      enabled: true,
      running: false,
      lastStatus: "success",
      lastRunAt: minsAgo(195),
      lastSummary: "主分支干净，工作区无冲突。",
      nextRunLabel: "明天 09:00",
    },
    {
      id: "rt-2",
      name: "夜间网关异常日志洞察",
      description: "由 DSH 桌面端聚类 5xx、慢查询与 watchdog 告警并生成摘要。",
      cron: "0 8 * * *",
      cronLabel: "每天 08:00",
      worker: "dsh",
      repoRoot: "D:/code/gateway-ops",
      enabled: true,
      running: false,
      lastStatus: "warning",
      lastRunAt: minsAgo(255),
      lastSummary: "发现 01:14 存在 19 次 502 峰值，已生成任务 t-103 报告。",
      nextRunLabel: "明天 08:00",
    },
  ];

  const activities: ActivityEvent[] = [
    {
      id: "act-1",
      kind: "approval",
      title: "t-104 请求远端推送审批",
      detail: "DSH 桌面端 · git push -u origin chaobot/t-104-cache-tests",
      sessionId: "t-104",
      worker: "dsh",
      timestamp: minsAgo(3),
    },
    {
      id: "act-2",
      kind: "completed",
      title: "t-103 日志分析完成",
      detail: "DSH 桌面端 · 定位 SQLite WAL checkpoint 阻塞",
      sessionId: "t-103",
      worker: "dsh",
      timestamp: minsAgo(42),
    },
  ];

  const daemonLogs = [
    "[14:18:02] INFO chaobot::backend — 本机回环服务已就绪 (127.0.0.1:8787)",
    "[14:18:03] INFO chaobot::dsh_bridge — DSH 桌面端桥接端口已监听 ws://127.0.0.1:3091/bridge",
    "[14:18:05] INFO chaobot::dsh_bridge — DSH 桌面端桥接插件已连入 (workspaces=2)",
  ];

  return {
    health,
    config,
    toolScans,
    dshBridge,
    dshSessions,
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
  botId: string;
  secret?: string;
  hasExistingSecret: boolean;
}): Promise<ConnectivityTestResult> {
  await delay(640);
  if (!payload.botId.trim()) {
    return {
      ok: false,
      latencyMs: 0,
      message: "请填写 Bot ID。",
    };
  }
  if (!payload.secret?.trim() && !payload.hasExistingSecret) {
    return {
      ok: false,
      latencyMs: 0,
      message: "尚未填写企业微信 Secret，补全后再测试连接。",
    };
  }
  return {
    ok: true,
    latencyMs: 64 + Math.floor(Math.random() * 32),
    message: "预览模式，未连接企业微信",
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
      botId: next.wecom.botId,
      hasSecret: prev.wecom.hasSecret || Boolean(next.wecom.secret?.trim()),
      maskedSecret: prev.wecom.maskedSecret || "••••••••••••••••••••",
      allowedUserId: next.wecom.allowedUserId,
    },
    tools: {
      ...next.tools,
      defaultWorker: "dsh",
    },
    safety: { ...next.safety },
  };
  return {
    ok: true,
    config: updated,
    message: "临时配置探活通过，已热更新生效。",
  };
}

export function delay(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

const MOCK_DSH_TRANSCRIPTS: Record<
  string,
  { title: string; cwd: string; transcript: string }
> = {
  dsh_sess_4403: {
    title: "梳理 Workspace Worker 多会话切换交互",
    cwd: "D:/code/dsh-bot",
    transcript: [
      "**用户**\n\n帮我检查一下当前 DSH 工作区下多会话切换时，侧边栏和顶部标签怎么组织最清晰。",
      "**DSH**\n\n建议按 **1 个工作区 = 1 个 Worker Bot** 组织，侧边栏只展示工作区聚合行与汇总状态（如 `2 个会话 · 1 待审批`），避免长任务列表拥挤。",
      "**用户**\n\n切换进工作区后呢？未纳入 ChaoBot 任务的原生 DSH 会话怎么处理？",
      "**DSH**\n\n顶部保留横向会话切换条，把受管 `WorkerTask` 与未绑定的原生 DSH 会话统一列出；点原生会话直接只读查看最近记录，在底部输入框发送消息即可续接该会话。",
    ].join("\n\n"),
  },
  dsh_sess_4402: {
    title: "分析昨晚网关 502 抖动与慢查询日志",
    cwd: "D:/code/gateway-ops",
    transcript: [
      "**用户**\n\n汇总昨晚 23:00-02:00 的 502 报错与 SQLite 锁等待尖刺。",
      "**DSH**\n\n已扫描 142,890 行日志，定位到 19 次 502 集中在 `01:14:22` 左右，根因是定时索引重建引发 WAL checkpoint 阻塞约 4.8s。",
    ].join("\n\n"),
  },
  dsh_sess_4401: {
    title: "补全缓存层单元测试并验证并发穿透",
    cwd: "D:/code/dsh-bot",
    transcript: [
      "**用户**\n\n把缓存层单测补全，顺便验证并发穿透，测试全绿后推送分支。",
      "**DSH**\n\n已补充 `singleflight` 并发防击穿逻辑及 18 项边界单测，结果全部通过。推送命令已交由风险门控等待确认。",
    ].join("\n\n"),
  },
};

export async function mockFetchDshTranscript(
  sessionId: string
): Promise<DshTranscriptResponse> {
  await delay(240);
  const hit = MOCK_DSH_TRANSCRIPTS[sessionId];
  if (!hit) {
    return {
      ok: true,
      sessionId,
      title: sessionId,
      transcript: "**DSH**\n\n这段 DSH 历史中暂无可显示的文字消息（离线预览模式）。",
    };
  }
  return {
    ok: true,
    sessionId,
    title: hit.title,
    cwd: hit.cwd,
    transcript: hit.transcript,
  };
}
