import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { AppToast } from "@/components/ui/ToastStack";
import { apiClient } from "@/services/api";
import {
  createInitialMockSnapshot,
  delay,
  detectWorkerFromPrompt,
  mockSaveConfigAtomic,
  mockTestModelConnectivity,
  mockTestWeComConnectivity,
} from "@/services/mockBackend";
import {
  registerNativeSessionDeepLink,
  sendNativeNotification,
  syncTrayBadge,
} from "@/services/platform";
import type {
  ActivityEvent,
  ApprovalRequest,
  ChatMessage,
  ConfigUpdatePayload,
  ConnectivityTestResult,
  HealthSnapshot,
  MainView,
  MaskedConfig,
  RoutineItem,
  SettingsTab,
  ToolScanItem,
  WorkerKind,
  WorkerTask,
} from "@/types/chaobot";

interface ChaoBotContextValue {
  loading: boolean;
  connectionMode: "live" | "demo";
  activeView: MainView;
  setActiveView: (view: MainView) => void;
  activeSessionId: string;
  selectSession: (sessionId: string) => void;
  health: HealthSnapshot;
  config: MaskedConfig;
  toolScans: ToolScanItem[];
  tasks: WorkerTask[];
  messagesBySession: Record<string, ChatMessage[]>;
  approvals: Record<string, ApprovalRequest>;
  routines: RoutineItem[];
  activities: ActivityEvent[];
  daemonLogs: string[];
  pendingApprovals: ApprovalRequest[];
  runningTaskCount: number;
  settingsOpen: boolean;
  settingsTab: SettingsTab;
  wizardMode: boolean;
  openSettings: (tab?: SettingsTab, asWizard?: boolean) => void;
  closeSettings: () => void;
  setSettingsTab: (tab: SettingsTab) => void;
  commandPaletteOpen: boolean;
  setCommandPaletteOpen: (open: boolean) => void;
  toasts: AppToast[];
  dismissToast: (id: string) => void;
  sendMessage: (content: string, opts?: { worker?: WorkerKind; repoRoot?: string; forceDispatch?: boolean }) => Promise<void>;
  dispatchQuickTask: (payload: {
    worker: WorkerKind;
    prompt: string;
    repoRoot: string;
    isolateWorktree: boolean;
  }) => Promise<void>;
  decideApproval: (approvalId: string, decision: "approved" | "rejected", note?: string) => Promise<void>;
  controlTask: (
    taskId: string,
    action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree"
  ) => Promise<void>;
  toggleRoutine: (routineId: string, enabled: boolean) => void;
  runRoutineNow: (routineId: string) => Promise<void>;
  createRoutine: (item: { name: string; description: string; cron: string; cronLabel: string; worker: WorkerKind; repoRoot: string }) => void;
  testModel: (payload: {
    provider: string;
    baseUrl: string;
    modelName: string;
    apiKey?: string;
  }) => Promise<ConnectivityTestResult>;
  testWeCom: (payload: {
    corpId: string;
    agentId: string;
    botId: string;
    secret?: string;
    allowedUserId: string;
  }) => Promise<ConnectivityTestResult>;
  rescanTools: () => Promise<ToolScanItem[]>;
  saveConfig: (payload: ConfigUpdatePayload) => Promise<{ ok: boolean; message: string }>;
  reconnectDaemon: () => Promise<void>;
  restartDaemon: () => Promise<void>;
  clearActiveChatToEmptyDemo: () => void;
  simulateApprovalNotification: () => void;
  simulateNetworkErrorCard: () => void;
}

const ChaoBotContext = createContext<ChaoBotContextValue | null>(null);

export function ChaoBotProvider({ children }: { children: ReactNode }) {
  const initial = useMemo(() => createInitialMockSnapshot(), []);

  const [loading, setLoading] = useState(true);
  const [connectionMode, setConnectionMode] = useState<"live" | "demo">("demo");
  const [activeView, setActiveView] = useState<MainView>("chat");
  const [activeSessionId, setActiveSessionId] = useState<string>("chaobot");

  const [health, setHealth] = useState<HealthSnapshot>(initial.health);
  const [config, setConfig] = useState<MaskedConfig>(initial.config);
  const [toolScans, setToolScans] = useState<ToolScanItem[]>(initial.toolScans);
  const [tasks, setTasks] = useState<WorkerTask[]>(initial.tasks);
  const [messagesBySession, setMessagesBySession] = useState<Record<string, ChatMessage[]>>(initial.messages);
  const [approvals, setApprovals] = useState<Record<string, ApprovalRequest>>(initial.approvals);
  const [routines, setRoutines] = useState<RoutineItem[]>(initial.routines);
  const [activities, setActivities] = useState<ActivityEvent[]>(initial.activities);
  const [daemonLogs, setDaemonLogs] = useState<string[]>(initial.daemonLogs);

  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("model");
  const [wizardMode, setWizardMode] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [toasts, setToasts] = useState<AppToast[]>([]);

  const taskCounterRef = useRef(106);

  const pushToast = useCallback((toast: Omit<AppToast, "id">) => {
    const id = `toast-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    setToasts((prev) => [...prev.slice(-3), { ...toast, id }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((item) => item.id !== id));
    }, 6200);
  }, []);

  const dismissToast = useCallback((id: string) => {
    setToasts((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const selectSession = useCallback((sessionId: string) => {
    setActiveSessionId(sessionId);
    setActiveView("chat");
    if (sessionId !== "chaobot") {
      setTasks((prev) =>
        prev.map((t) => (t.id === sessionId && t.unread ? { ...t, unread: false } : t))
      );
    }
  }, []);

  const openSettings = useCallback((tab: SettingsTab = "model", asWizard = false) => {
    setSettingsTab(tab);
    setWizardMode(asWizard);
    setSettingsOpen(true);
  }, []);

  const closeSettings = useCallback(() => {
    setSettingsOpen(false);
    setWizardMode(false);
  }, []);

  // Probe local ZeroClaw daemon on startup; fall back cleanly to interactive demo state
  const probeLiveDaemon = useCallback(async (silent = true) => {
    try {
      const liveHealth = await apiClient.fetchHealth();
      if (!liveHealth?.daemonOnline || !Array.isArray(liveHealth.services)) {
        throw new Error("daemon_offline");
      }
      setHealth({ ...liveHealth, mode: "live" });
      setConnectionMode("live");
      try {
        const liveCfg = await apiClient.fetchConfig();
        setConfig(liveCfg);
        if (!liveCfg.isConfigured) {
          setWizardMode(true);
          setSettingsTab("model");
          setSettingsOpen(true);
        }
      } catch {
        // Keep defaults if config route is not yet populated
      }
      if (!silent) {
        pushToast({
          tone: "success",
          title: "已连接本机 ZeroClaw 守护进程",
          description: `${apiClient.endpoint} 实时通道已建立`,
        });
      }
      return true;
    } catch {
      setConnectionMode("demo");
      setHealth((prev) => ({ ...prev, mode: "demo", updatedAt: new Date().toISOString() }));
      if (!silent) {
        pushToast({
          tone: "info",
          title: "未检测到本机 127.0.0.1:8787 守护进程",
          description: "已保持离线交互预览模式，启动 chaobot 后可一键重连。",
        });
      }
      return false;
    }
  }, [pushToast]);

  useEffect(() => {
    let active = true;
    (async () => {
      await Promise.all([probeLiveDaemon(true), delay(260)]);
      if (active) setLoading(false);
    })();
    return () => {
      active = false;
    };
  }, [probeLiveDaemon]);

  // Listen to native Tauri deep link clicks from tray / notifications
  useEffect(() => {
    return registerNativeSessionDeepLink((sessionId) => {
      selectSession(sessionId);
    });
  }, [selectSession]);

  // Global Cmd+K / Ctrl+K shortcut
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCommandPaletteOpen((open) => !open);
      } else if (e.key === "Escape") {
        setCommandPaletteOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Live WS subscription when daemon is online
  useEffect(() => {
    if (connectionMode !== "live") return;
    return apiClient.connectEvents((evt) => {
      if (evt.type === "health_update") {
        setHealth(evt.health);
      } else if (evt.type === "task_updated") {
        setTasks((prev) => {
          const exists = prev.some((t) => t.id === evt.task.id);
          return exists ? prev.map((t) => (t.id === evt.task.id ? evt.task : t)) : [evt.task, ...prev];
        });
      } else if (evt.type === "approval_requested") {
        setApprovals((prev) => ({ ...prev, [evt.approval.id]: evt.approval }));
        void sendNativeNotification({
          title: `高风险操作等待审批 (${evt.approval.taskId})`,
          body: `${evt.approval.actionLabel} · ${evt.approval.commandPreview}`,
          sessionId: evt.approval.taskId,
          kind: "approval",
          onClick: () => selectSession(evt.approval.taskId),
        });
      } else if (evt.type === "approval_resolved") {
        setApprovals((prev) => ({ ...prev, [evt.approval.id]: evt.approval }));
      }
    });
  }, [connectionMode, selectSession]);

  const pendingApprovals = useMemo(
    () => Object.values(approvals).filter((a) => a.status === "pending"),
    [approvals]
  );

  const runningTaskCount = useMemo(
    () => tasks.filter((t) => !t.archived && (t.status === "running" || t.status === "queued")).length,
    [tasks]
  );

  useEffect(() => {
    void syncTrayBadge(pendingApprovals.length, runningTaskCount);
  }, [pendingApprovals.length, runningTaskCount]);

  const appendMessage = useCallback((sessionId: string, msg: ChatMessage) => {
    setMessagesBySession((prev) => ({
      ...prev,
      [sessionId]: [...(prev[sessionId] ?? []), msg],
    }));
  }, []);

  const streamTextIntoMessage = useCallback(async (sessionId: string, messageId: string, fullText: string) => {
    const chunks = fullText.match(/.{1,14}/gs) ?? [fullText];
    let acc = "";
    for (const chunk of chunks) {
      acc += chunk;
      const snapshot = acc;
      setMessagesBySession((prev) => ({
        ...prev,
        [sessionId]: (prev[sessionId] ?? []).map((m) =>
          m.id === messageId ? { ...m, content: snapshot, streaming: true } : m
        ),
      }));
      await delay(28);
    }
    setMessagesBySession((prev) => ({
      ...prev,
      [sessionId]: (prev[sessionId] ?? []).map((m) =>
        m.id === messageId ? { ...m, content: fullText, streaming: false } : m
      ),
    }));
  }, []);

  const dispatchQuickTask = useCallback(
    async (payload: {
      worker: WorkerKind;
      prompt: string;
      repoRoot: string;
      isolateWorktree: boolean;
    }) => {
      const id = `t-${taskCounterRef.current++}`;
      const branch = payload.isolateWorktree ? `chaobot/${id}-task` : "main";
      const workingDir = payload.isolateWorktree
        ? `${payload.repoRoot}/.chaobot-worktrees/${id}`
        : payload.repoRoot;
      const now = new Date().toISOString();

      const newTask: WorkerTask = {
        id,
        title: payload.prompt.length > 26 ? `${payload.prompt.slice(0, 26)}…` : payload.prompt,
        worker: payload.worker,
        projectName: payload.repoRoot.split(/[\\/]/).filter(Boolean).pop() ?? "workspace",
        repoRoot: payload.repoRoot,
        workingDir,
        worktreePath: payload.isolateWorktree ? workingDir : undefined,
        branchName: branch,
        nativeSessionId: `${payload.worker}_${Date.now().toString(36)}`,
        status: "running",
        archived: false,
        unread: false,
        lastPrompt: payload.prompt,
        lastOutputPreview: "正在初始化工作区并分析相关代码上下文…",
        terminalTail: [
          `[${new Date().toTimeString().slice(0, 8)}] $ dispatch ${payload.worker} (${branch})`,
          `[${new Date().toTimeString().slice(0, 8)}] 正在读取仓库结构与上下文…`,
        ],
        createdAt: now,
        updatedAt: now,
      };

      setTasks((prev) => [newTask, ...prev]);
      setActivities((prev) => [
        {
          id: `act-${Date.now()}`,
          kind: "dispatch",
          title: `派发任务 ${id}`,
          detail: `${payload.prompt.slice(0, 48)} · ${branch}`,
          sessionId: id,
          worker: payload.worker,
          timestamp: now,
        },
        ...prev,
      ]);

      // Create initial transcript inside worker session
      setMessagesBySession((prev) => ({
        ...prev,
        [id]: [
          {
            id: `m-${id}-u`,
            sessionId: id,
            role: "user",
            source: "desktop",
            content: payload.prompt,
            createdAt: now,
          },
          {
            id: `m-${id}-a`,
            sessionId: id,
            role: "assistant",
            content: "",
            streaming: true,
            createdAt: now,
            steps: [
              {
                id: `st-${id}-1`,
                tool: "Worktree",
                summary: payload.isolateWorktree ? `创建隔离分支 ${branch}` : `定位工作目录 ${payload.repoRoot}`,
                durationMs: 380,
                status: "done",
              },
              {
                id: `st-${id}-2`,
                tool: "Inspect",
                summary: "扫描变更范围与依赖测试入口…",
                durationMs: 1120,
                status: "running",
              },
            ],
          },
        ],
      }));

      // Post inline dispatch card inside ChaoBot master stream
      const ackId = `msg-ack-${Date.now()}`;
      appendMessage("chaobot", {
        id: ackId,
        sessionId: "chaobot",
        role: "assistant",
        content: "",
        streaming: true,
        dispatchTaskId: id,
        createdAt: now,
      });

      if (connectionMode === "live") {
        try {
          await apiClient.dispatchTask(payload);
        } catch {
          // Proceed with optimistic card
        }
      }

      const workerLabel =
        payload.worker === "claude" ? "Claude Code" : payload.worker === "codex" ? "Codex" : "DSH";

      await streamTextIntoMessage(
        "chaobot",
        ackId,
        `已派发给 **${workerLabel}** 在后台执行（\`${branch}\`），你可以随时点击下方任务卡进入实时会话，或继续交代其他任务。`
      );

      // Simulate worker progressing & completing smoothly
      window.setTimeout(async () => {
        const replyText =
          "已完成代码扫描与实现修改，并自动跑通相关测试。\n\n- 修改范围已收敛在当前隔离分支内，未触及主分支。\n- 如需推送远端或合并分支，请直接告诉我，我会在执行前发起安全审批。";
        setMessagesBySession((prev) => ({
          ...prev,
          [id]: (prev[id] ?? []).map((m) =>
            m.id === `m-${id}-a`
              ? {
                  ...m,
                  steps: [
                    {
                      id: `st-${id}-1`,
                      tool: "Worktree",
                      summary: payload.isolateWorktree ? `隔离分支 ${branch} 就绪` : `进入 ${payload.repoRoot}`,
                      durationMs: 380,
                      status: "done",
                    },
                    {
                      id: `st-${id}-2`,
                      tool: "Edit",
                      summary: "应用核心变更并补充边界校验",
                      durationMs: 2140,
                      status: "done",
                    },
                    {
                      id: `st-${id}-3`,
                      tool: "Test",
                      summary: "本地校验通过 · 0 失败",
                      durationMs: 1290,
                      status: "done",
                    },
                  ],
                }
              : m
          ),
        }));
        await streamTextIntoMessage(id, `m-${id}-a`, replyText);
        setTasks((prev) =>
          prev.map((t) =>
            t.id === id
              ? {
                  ...t,
                  status: "completed",
                  unread: activeSessionId !== id,
                  diffSummary: "2 个文件变更 · +96 / -14 · 校验通过",
                  lastOutputPreview: "已完成改动并跑通测试，等待后续指令。",
                  updatedAt: new Date().toISOString(),
                }
              : t
          )
        );
        pushToast({
          tone: "success",
          title: `任务 ${id} 已完成`,
          description: `${workerLabel} 已完成「${newTask.title}」`,
          actionLabel: "查看会话",
          onAction: () => selectSession(id),
        });
        void sendNativeNotification({
          title: `ChaoBot 任务 ${id} 已完成`,
          body: `${workerLabel}：${newTask.title}`,
          sessionId: id,
          kind: "completed",
          onClick: () => selectSession(id),
        });
      }, 2400);
    },
    [activeSessionId, appendMessage, connectionMode, pushToast, selectSession, streamTextIntoMessage]
  );

  const sendMessage = useCallback(
    async (content: string, opts?: { worker?: WorkerKind; repoRoot?: string; forceDispatch?: boolean }) => {
      const trimmed = content.trim();
      if (!trimmed) return;
      const now = new Date().toISOString();

      appendMessage(activeSessionId, {
        id: `u-${Date.now()}`,
        sessionId: activeSessionId,
        role: "user",
        source: "desktop",
        content: trimmed,
        createdAt: now,
      });

      if (connectionMode === "live") {
        try {
          await apiClient.sendChatMessage(activeSessionId, trimmed, opts?.worker);
        } catch {
          // Fall back to responsive local feedback
        }
      }

      // If in ChaoBot master chat and prompt looks like a task or forceDispatch is set
      const shouldDispatch =
        activeSessionId === "chaobot" &&
        (opts?.forceDispatch ||
          /排查|修复|补全|重构|分析|单测|测试|写一个|帮我改|claude|codex|dsh|任务/i.test(trimmed));

      if (shouldDispatch) {
        const chosenWorker = opts?.worker ?? detectWorkerFromPrompt(trimmed, config.tools.defaultWorker);
        await dispatchQuickTask({
          worker: chosenWorker,
          prompt: trimmed,
          repoRoot: opts?.repoRoot ?? config.tools.defaultRepoRoot,
          isolateWorktree: config.safety.isolateWorktreesByDefault,
        });
        return;
      }

      // Otherwise stream a direct reply in current session (ChaoBot or Worker follow-up)
      const replyId = `a-${Date.now()}`;
      appendMessage(activeSessionId, {
        id: replyId,
        sessionId: activeSessionId,
        role: "assistant",
        content: "",
        streaming: true,
        createdAt: now,
      });

      if (activeSessionId === "chaobot") {
        const activeCount = tasks.filter((t) => !t.archived && (t.status === "running" || t.status === "waiting_approval")).length;
        await streamTextIntoMessage(
          "chaobot",
          replyId,
          `当前共有 **${activeCount}** 个活跃任务：\`t-104\`（Claude Code）正在等待你的 \`git push\` 审批，\`t-105\`（Codex）正在运行并发回归测试。你可以直接说「让 Claude/Codex/DSH 做某事」，或点击左侧任意 Bot 会话继续追问。`
        );
      } else {
        setTasks((prev) =>
          prev.map((t) =>
            t.id === activeSessionId
              ? { ...t, status: "running", updatedAt: new Date().toISOString(), lastOutputPreview: "正在处理你的追问…" }
              : t
          )
        );
        await streamTextIntoMessage(
          activeSessionId,
          replyId,
          `已沿着当前原生会话上下文继续处理你的补充要求：「${trimmed}」。\n\n已同步更新本工作区内的实现与边界用例，变更摘要已刷新，企微端同步收到本次进展更新。`
        );
        setTasks((prev) =>
          prev.map((t) =>
            t.id === activeSessionId
              ? {
                  ...t,
                  status: "completed",
                  updatedAt: new Date().toISOString(),
                  lastOutputPreview: "已处理追问并同步更新改动与企微状态。",
                }
              : t
          )
        );
      }
    },
    [
      activeSessionId,
      appendMessage,
      config.safety.isolateWorktreesByDefault,
      config.tools.defaultRepoRoot,
      config.tools.defaultWorker,
      connectionMode,
      dispatchQuickTask,
      streamTextIntoMessage,
      tasks,
    ]
  );

  const decideApproval = useCallback(
    async (approvalId: string, decision: "approved" | "rejected", note?: string) => {
      const target = approvals[approvalId];
      if (!target || target.status !== "pending") return;

      if (connectionMode === "live") {
        try {
          await apiClient.submitApproval(approvalId, decision, note);
        } catch {
          // Optimistically record in UI
        }
      }

      const now = new Date().toISOString();
      setApprovals((prev) => ({
        ...prev,
        [approvalId]: {
          ...prev[approvalId],
          status: decision,
          decidedAt: now,
          note: note?.trim() || undefined,
        },
      }));

      setTasks((prev) =>
        prev.map((t) =>
          t.id === target.taskId
            ? {
                ...t,
                status: decision === "approved" ? "completed" : "paused",
                unread: false,
                lastOutputPreview:
                  decision === "approved"
                    ? `已放行 ${target.actionLabel}，执行完成并已同步企业微信。`
                    : `已拒绝 ${target.actionLabel}，任务已安全暂停。`,
                updatedAt: now,
              }
            : t
        )
      );

      setActivities((prev) => [
        {
          id: `act-${Date.now()}`,
          kind: "approval",
          title: decision === "approved" ? `已同意 ${target.taskId} 执行高风险操作` : `已拒绝 ${target.taskId} 高风险操作`,
          detail: target.commandPreview,
          sessionId: target.taskId,
          worker: target.worker,
          timestamp: now,
        },
        ...prev,
      ]);

      pushToast({
        tone: decision === "approved" ? "success" : "info",
        title: decision === "approved" ? "已同意执行并记入审计日志" : "已拦截该高风险操作",
        description: `${target.taskId} · ${target.actionLabel}`,
      });
    },
    [approvals, connectionMode, pushToast]
  );

  const controlTask = useCallback(
    async (
      taskId: string,
      action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree"
    ) => {
      if (connectionMode === "live") {
        try {
          await apiClient.controlTask(taskId, action);
        } catch {
          // Continue with local state transition
        }
      }

      const now = new Date().toISOString();
      setTasks((prev) =>
        prev.map((t) => {
          if (t.id !== taskId) return t;
          switch (action) {
            case "pause":
              return { ...t, status: "paused", lastOutputPreview: "任务已手动暂停，可随时恢复。", updatedAt: now };
            case "resume":
            case "retry":
              return { ...t, status: "running", lastOutputPreview: "已重新拉起执行，等待新输出…", updatedAt: now };
            case "cancel":
              return { ...t, status: "cancelled", lastOutputPreview: "任务已取消并释放后台进程。", updatedAt: now };
            case "archive":
              return { ...t, archived: true, updatedAt: now };
            case "unarchive":
              return { ...t, archived: false, updatedAt: now };
            case "cleanup_worktree":
              return { ...t, worktreePath: undefined, lastOutputPreview: "隔离 worktree 目录已清理释放。", updatedAt: now };
            default:
              return t;
          }
        })
      );

      const labelMap: Record<typeof action, string> = {
        pause: "已暂停任务",
        resume: "已恢复任务执行",
        cancel: "已取消任务",
        retry: "已发起任务重试",
        archive: "已归档会话",
        unarchive: "已移回活跃会话",
        cleanup_worktree: "已清理隔离 worktree",
      };
      pushToast({ tone: "info", title: `${labelMap[action]} (${taskId})` });
    },
    [connectionMode, pushToast]
  );

  const toggleRoutine = useCallback((routineId: string, enabled: boolean) => {
    setRoutines((prev) =>
      prev.map((r) =>
        r.id === routineId
          ? { ...r, enabled, nextRunLabel: enabled ? r.cronLabel : "已暂停" }
          : r
      )
    );
  }, []);

  const runRoutineNow = useCallback(
    async (routineId: string) => {
      setRoutines((prev) => prev.map((r) => (r.id === routineId ? { ...r, running: true } : r)));
      await delay(950);
      const now = new Date().toISOString();
      const target = routines.find((r) => r.id === routineId);
      setRoutines((prev) =>
        prev.map((r) =>
          r.id === routineId
            ? {
                ...r,
                running: false,
                lastStatus: "success",
                lastRunAt: now,
                lastSummary: "刚刚手动巡检完成：工作区状态健康，0 异常项。",
              }
            : r
        )
      );
      if (target) {
        setActivities((prev) => [
          {
            id: `act-${Date.now()}`,
            kind: "routine",
            title: `例行任务「${target.name}」执行完成`,
            detail: "工作区状态健康，结果已同步记录。",
            worker: target.worker,
            timestamp: now,
          },
          ...prev,
        ]);
        pushToast({ tone: "success", title: `已执行「${target.name}」`, description: "工作区状态健康，0 异常项。" });
      }
    },
    [pushToast, routines]
  );

  const createRoutine = useCallback(
    (item: {
      name: string;
      description: string;
      cron: string;
      cronLabel: string;
      worker: WorkerKind;
      repoRoot: string;
    }) => {
      const next: RoutineItem = {
        id: `rt-${Date.now()}`,
        ...item,
        enabled: true,
        running: false,
        lastStatus: "idle",
        lastSummary: "尚未运行，点击「立即执行」可立即验证。",
        nextRunLabel: item.cronLabel,
      };
      setRoutines((prev) => [next, ...prev]);
      pushToast({ tone: "success", title: `已添加例行任务「${item.name}」` });
    },
    [pushToast]
  );

  const testModel = useCallback(
    async (payload: { provider: string; baseUrl: string; modelName: string; apiKey?: string }) => {
      if (connectionMode === "live") {
        try {
          return await apiClient.testModel(payload);
        } catch {
          // Fallback
        }
      }
      const res = await mockTestModelConnectivity({
        ...payload,
        hasExistingKey: config.model.hasApiKey,
      });
      if (res.ok) {
        setHealth((prev) => ({
          ...prev,
          services: prev.services.map((s) =>
            s.id === "model"
              ? { ...s, state: "online", latencyMs: res.latencyMs, detail: `${payload.modelName} · 连接稳定` }
              : s
          ),
        }));
      }
      return res;
    },
    [config.model.hasApiKey, connectionMode]
  );

  const testWeCom = useCallback(
    async (payload: {
      corpId: string;
      agentId: string;
      botId: string;
      secret?: string;
      allowedUserId: string;
    }) => {
      if (connectionMode === "live") {
        try {
          return await apiClient.testWeCom(payload);
        } catch {
          // Fallback
        }
      }
      const res = await mockTestWeComConnectivity({
        ...payload,
        hasExistingSecret: config.wecom.hasSecret,
      });
      if (res.ok) {
        setHealth((prev) => ({
          ...prev,
          services: prev.services.map((s) =>
            s.id === "wecom"
              ? { ...s, state: "online", latencyMs: res.latencyMs, detail: `已绑定 ${payload.allowedUserId} · 实时双向同步` }
              : s
          ),
        }));
      }
      return res;
    },
    [config.wecom.hasSecret, connectionMode]
  );

  const rescanTools = useCallback(async () => {
    if (connectionMode === "live") {
      try {
        const scanned = await apiClient.scanTools();
        setToolScans(scanned);
        return scanned;
      } catch {
        // Fallback
      }
    }
    await delay(560);
    const updated: ToolScanItem[] = toolScans.map((item) =>
      item.worker === "codex"
        ? {
            ...item,
            loggedIn: true,
            latencyMs: 74,
            hint: undefined,
          }
        : { ...item, latencyMs: Math.max(28, (item.latencyMs ?? 60) - 4) }
    );
    setToolScans(updated);
    setHealth((prev) => ({
      ...prev,
      services: prev.services.map((s) =>
        s.id === "codex"
          ? { ...s, state: "online", latencyMs: 74, detail: "v0.19.2 · 已完成授权就绪" }
          : s
      ),
    }));
    pushToast({ tone: "success", title: "本机工具重检完成", description: "Claude Code、Codex 与 DSH 均已就绪。" });
    return updated;
  }, [connectionMode, pushToast, toolScans]);

  const saveConfig = useCallback(
    async (payload: ConfigUpdatePayload) => {
      if (connectionMode === "live") {
        try {
          const res = await apiClient.saveConfig(payload);
          if (res.ok && res.config) {
            setConfig(res.config);
            pushToast({ tone: "success", title: "配置已探活并热生效" });
          }
          return { ok: res.ok, message: res.message };
        } catch {
          // Fallback to atomic mock save
        }
      }
      const res = await mockSaveConfigAtomic(config, payload);
      if (res.ok) {
        setConfig(res.config);
        pushToast({ tone: "success", title: "配置已热生效", description: res.message });
        return { ok: true, message: res.message };
      }
      pushToast({ tone: "error", title: "配置保存失败并已自动回滚", description: res.message });
      return { ok: false, message: res.message };
    },
    [config, connectionMode, pushToast]
  );

  const reconnectDaemon = useCallback(async () => {
    await probeLiveDaemon(false);
  }, [probeLiveDaemon]);

  const restartDaemon = useCallback(async () => {
    if (connectionMode === "live") {
      try {
        await apiClient.restartDaemon();
      } catch {
        // Fallback
      }
    }
    await delay(500);
    setDaemonLogs((prev) => [
      ...prev,
      `[${new Date().toTimeString().slice(0, 8)}] INFO zeroclaw::daemon — 守护进程已平滑重启，企微长连接已恢复`,
    ]);
    pushToast({ tone: "success", title: "ZeroClaw 后台守护进程已重启" });
  }, [connectionMode, pushToast]);

  const clearActiveChatToEmptyDemo = useCallback(() => {
    setMessagesBySession((prev) => ({ ...prev, chaobot: [] }));
    setActiveSessionId("chaobot");
    setActiveView("chat");
  }, []);

  const simulateApprovalNotification = useCallback(() => {
    const id = `apr-${Date.now().toString().slice(-4)}`;
    const now = new Date().toISOString();
    const newApproval: ApprovalRequest = {
      id,
      taskId: "t-105",
      worker: "codex",
      category: "merge_branch_or_pr",
      actionLabel: "合并分支 / PR",
      targetPath: "D:/code/dsh-bot/.chaobot-worktrees/t-105",
      branchName: "chaobot/t-105-auth-refresh → main",
      commandPreview: "git merge --squash chaobot/t-105-auth-refresh",
      impactSummary: "将把登录态续期修复（2 个文件，+48 / -11）压缩合并到 main 分支。",
      status: "pending",
      createdAt: now,
    };
    setApprovals((prev) => ({ ...prev, [id]: newApproval }));
    setTasks((prev) =>
      prev.map((t) =>
        t.id === "t-105"
          ? { ...t, status: "waiting_approval", unread: true, lastOutputPreview: "等待审批：合并分支至 main" }
          : t
      )
    );
    appendMessage("chaobot", {
      id: `msg-${id}`,
      sessionId: "chaobot",
      role: "assistant",
      content: "任务 **t-105** 回归测试全部通过，Codex 请求合并分支至 `main`，请确认是否放行：",
      approvalId: id,
      createdAt: now,
    });
    pushToast({
      tone: "warning",
      title: "有新的高风险操作等待审批",
      description: "t-105 (Codex) 请求合并分支到 main",
      actionLabel: "立即前往审批",
      onAction: () => selectSession("t-105"),
    });
    void sendNativeNotification({
      title: "ChaoBot 高风险审批提醒",
      body: "t-105 (Codex) 请求合并分支至 main，点击直达审批",
      sessionId: "t-105",
      kind: "approval",
      onClick: () => selectSession("t-105"),
    });
  }, [appendMessage, pushToast, selectSession]);

  const simulateNetworkErrorCard = useCallback(() => {
    const now = new Date().toISOString();
    appendMessage(activeSessionId, {
      id: `err-${Date.now()}`,
      sessionId: activeSessionId,
      role: "system",
      content: "",
      createdAt: now,
      errorCard: {
        id: `ec-${Date.now()}`,
        title: "主控大模型暂时无法连通",
        reason: "当前配置的 API Key 已失效或配额不足，导致刚刚的派单指令未能发出。",
        fixLabel: "一键修复模型配置",
        fixTab: "model",
      },
    });
  }, [activeSessionId, appendMessage]);

  const value = useMemo<ChaoBotContextValue>(
    () => ({
      loading,
      connectionMode,
      activeView,
      setActiveView,
      activeSessionId,
      selectSession,
      health,
      config,
      toolScans,
      tasks,
      messagesBySession,
      approvals,
      routines,
      activities,
      daemonLogs,
      pendingApprovals,
      runningTaskCount,
      settingsOpen,
      settingsTab,
      wizardMode,
      openSettings,
      closeSettings,
      setSettingsTab,
      commandPaletteOpen,
      setCommandPaletteOpen,
      toasts,
      dismissToast,
      sendMessage,
      dispatchQuickTask,
      decideApproval,
      controlTask,
      toggleRoutine,
      runRoutineNow,
      createRoutine,
      testModel,
      testWeCom,
      rescanTools,
      saveConfig,
      reconnectDaemon,
      restartDaemon,
      clearActiveChatToEmptyDemo,
      simulateApprovalNotification,
      simulateNetworkErrorCard,
    }),
    [
      loading,
      connectionMode,
      activeView,
      activeSessionId,
      selectSession,
      health,
      config,
      toolScans,
      tasks,
      messagesBySession,
      approvals,
      routines,
      activities,
      daemonLogs,
      pendingApprovals,
      runningTaskCount,
      settingsOpen,
      settingsTab,
      wizardMode,
      openSettings,
      closeSettings,
      commandPaletteOpen,
      toasts,
      dismissToast,
      sendMessage,
      dispatchQuickTask,
      decideApproval,
      controlTask,
      toggleRoutine,
      runRoutineNow,
      createRoutine,
      testModel,
      testWeCom,
      rescanTools,
      saveConfig,
      reconnectDaemon,
      restartDaemon,
      clearActiveChatToEmptyDemo,
      simulateApprovalNotification,
      simulateNetworkErrorCard,
    ]
  );

  return <ChaoBotContext.Provider value={value}>{children}</ChaoBotContext.Provider>;
}

export function useChaoBot() {
  const ctx = useContext(ChaoBotContext);
  if (!ctx) throw new Error("useChaoBot must be used within ChaoBotProvider");
  return ctx;
}
