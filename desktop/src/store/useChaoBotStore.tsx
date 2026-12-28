import type { DshOptions } from "@/types/chaobot";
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
import {
  buildWorkspaceWorkers,
  getWorkspaceBasename,
  type WorkspaceWorker,
} from "@/lib/workspaceWorkers";
import { appendLive, resumeHistory, sessionHistory, type MessageHistory } from "@/lib/messageHistory";
import { ApiError, apiClient } from "@/services/api";
import {
  createInitialMockSnapshot,
  delay,
  mockFetchDshTranscript,
  mockSaveConfigAtomic,
  mockTestModelConnectivity,
  mockTestWeComConnectivity,
} from "@/services/mockBackend";
import {
  registerNativeSessionDeepLink,
  registerWindowLifecycle,
  sendNativeNotification,
  syncTrayBadge,
} from "@/services/platform";
import type {
  ActivityEvent,
  ApprovalRequest,
  ChatMessage,
  HistoryCursor,
  ConfigUpdatePayload,
  ConnectivityTestResult,
  DshBridgeStatus,
  DshSessionSummary,
  DshTranscriptResponse,
  HealthSnapshot,
  MainView,
  MaskedConfig,
  RoutineItem,
  SendResult,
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
  selectSession: (sessionId: string, opts?: { focusComposer?: boolean }) => void;
  composerFocusTick: number;
  requestComposerFocus: () => void;
  draftsBySession: Record<string, { text: string; version: number }>;
  setSessionDraft: (sessionId: string, text: string) => void;
  clearSessionDraftIfVersion: (sessionId: string, expectedVersion: number) => void;
  prefillDraft: (sessionId: string, text: string) => void;
  health: HealthSnapshot;
  config: MaskedConfig;
  toolScans: ToolScanItem[];
  dshBridge: DshBridgeStatus;
  dshSessions: DshSessionSummary[];
  workspaceWorkers: WorkspaceWorker[];
  tasks: WorkerTask[];
  historyPending: boolean;
  historyCursors: Record<string, HistoryCursor>;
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
  sendMessage: (
    content: string,
    opts?: {
      sessionId?: string;
      worker?: WorkerKind;
      repoRoot?: string;
      forceDispatch?: boolean;
      dshOptions?: DshOptions;
    }
  ) => Promise<SendResult>;
  dispatchQuickTask: (payload: {
    worker: WorkerKind;
    prompt: string;
    repoRoot: string;
    isolateWorktree: boolean;
    nativeSessionId?: string;
    dshOptions?: DshOptions;
    sourceSessionId?: string;
  }) => Promise<SendResult>;
  fetchDshTranscript: (nativeSessionId: string) => Promise<DshTranscriptResponse>;
  decideApproval: (
    approvalId: string,
    decision: "approved" | "rejected",
    note?: string
  ) => Promise<void>;
  controlTask: (
    taskId: string,
    action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree" | "acknowledge"
  ) => Promise<void>;
  toggleRoutine: (routineId: string, enabled: boolean) => void;
  runRoutineNow: (routineId: string) => Promise<void>;
  createRoutine: (item: {
    name: string;
    description: string;
    cron: string;
    cronLabel: string;
    worker: WorkerKind;
    repoRoot: string;
  }) => void;
  testModel: (payload: {
    provider: string;
    baseUrl: string;
    modelName: string;
    apiKey?: string;
  }) => Promise<ConnectivityTestResult>;
  testWeCom: (payload: {
    botId: string;
    secret?: string;
  }) => Promise<ConnectivityTestResult>;
  rescanTools: () => Promise<ToolScanItem[]>;
  refreshDshSessions: () => void;
  dshSessionsError: string;
  disconnectDsh: () => Promise<void>;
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
  const [dshBridge, setDshBridge] = useState<DshBridgeStatus>(initial.dshBridge);
  const [dshSessionsError, setDshSessionsError] = useState("");
  const [dshSessionsLoaded, setDshSessionsLoaded] = useState(false);
  const [archivedIds, setArchivedIds] = useState<string[]>([]);
  const [dshSessions, setDshSessions] = useState<DshSessionSummary[]>(initial.dshSessions);
  const [tasks, setTasks] = useState<WorkerTask[]>(initial.tasks);
  const [subscription, setSubscription] = useState(0);
  const [history, setHistory] = useState<MessageHistory>({ messages: initial.messages });
  const { historyCursors = {}, messages: messagesBySession } = history;
  const historyPending = connectionMode === "live" && !!history.historySessionId &&
    history.historySessionId !== activeSessionId;
  const setMessagesBySession = useCallback((edit: (messages: MessageHistory["messages"]) => MessageHistory["messages"]) => {
    setHistory(prev => ({ ...prev, messages: edit(prev.messages) }));
  }, []);
  const stream = useRef<ReturnType<typeof apiClient.connectEvents> | null>(null);
  const selectedSession = useRef(activeSessionId);
  useEffect(() => {
    selectedSession.current = activeSessionId;
    stream.current?.selectSession(activeSessionId);
  }, [activeSessionId]);
  const [approvals, setApprovals] = useState<Record<string, ApprovalRequest>>(initial.approvals);
  const [routines, setRoutines] = useState<RoutineItem[]>(initial.routines);
  const [activities, setActivities] = useState<ActivityEvent[]>(initial.activities);
  const [daemonLogs, setDaemonLogs] = useState<string[]>(initial.daemonLogs);

  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab>("model");
  const [wizardMode, setWizardMode] = useState(false);
  const [commandPaletteOpen, setCommandPaletteOpen] = useState(false);
  const [toasts, setToasts] = useState<AppToast[]>([]);
  const [composerFocusTick, setComposerFocusTick] = useState(0);
  const [draftsBySession, setDraftsBySession] = useState<
    Record<string, { text: string; version: number }>
  >({});

  const taskCounterRef = useRef(106);

  const requestComposerFocus = useCallback(() => {
    setComposerFocusTick((n) => n + 1);
  }, []);

  const setSessionDraft = useCallback((sessionId: string, text: string) => {
    setDraftsBySession((prev) => {
      const current = prev[sessionId];
      if (current && current.text === text) return prev;
      return {
        ...prev,
        [sessionId]: { text, version: (current?.version ?? 0) + 1 },
      };
    });
  }, []);

  const clearSessionDraftIfVersion = useCallback((sessionId: string, expectedVersion: number) => {
    setDraftsBySession((prev) => {
      const current = prev[sessionId];
      if (!current || current.version !== expectedVersion) return prev;
      return {
        ...prev,
        [sessionId]: { text: "", version: current.version + 1 },
      };
    });
  }, []);

  const prefillDraft = useCallback((sessionId: string, text: string) => {
    setSessionDraft(sessionId, text);
    setActiveSessionId(sessionId);
    setActiveView("chat");
    setComposerFocusTick((n) => n + 1);
  }, [setSessionDraft]);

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

  const selectSession = useCallback(
    (sessionId: string, opts?: { focusComposer?: boolean }) => {
      setActiveSessionId(sessionId);
      setActiveView("chat");
      if (sessionId !== "chaobot") {
        setTasks((prev) =>
          prev.map((t) => (t.id === sessionId && t.unread ? { ...t, unread: false } : t))
        );
      }
      if (opts?.focusComposer) {
        setComposerFocusTick((n) => n + 1);
      }
    },
    []
  );

  const windowState = useRef({ sessionId: activeSessionId, drafts: draftsBySession });
  windowState.current = { sessionId: activeSessionId, drafts: draftsBySession };
  useEffect(() => registerWindowLifecycle(
    () => windowState.current,
    (previous, target, trayUnavailable) => {
      if (trayUnavailable) {
        pushToast({
          tone: "info",
          title: "托盘暂不可用，关窗后后台仍会运行",
          description: "重新启动 ChaoBot 可打开窗口。按 Ctrl+K 搜索“退出”可停止后台。",
        });
      }
      if (previous?.drafts) setDraftsBySession(current => ({ ...previous.drafts, ...current }));
      const session = target || previous?.sessionId;
      if (session) selectSession(session);
    },
    () => pushToast({ tone: "warning", title: "无法同步窗口草稿，请先复制未发送的内容。" }),
  ), [pushToast, selectSession]);

  const openSettings = useCallback((tab: SettingsTab = "model", asWizard = false) => {
    setSettingsTab(tab);
    setWizardMode(asWizard);
    setSettingsOpen(true);
  }, []);

  const closeSettings = useCallback(() => {
    setSettingsOpen(false);
    setWizardMode(false);
  }, []);

  const hydrateFromLiveBackend = useCallback(
    async (silent = true, retries = 1) => {
      for (let attempt = 0; attempt < retries; attempt++) {
        try {
          const boot = await apiClient.fetchBootstrap(selectedSession.current);
          if (!boot?.health?.daemonOnline || !Array.isArray(boot.health.services)) {
            throw new Error("daemon_offline");
          }
          setHealth({ ...boot.health, mode: "live" });
          setConfig(boot.config);
          setToolScans(boot.toolScans);
          setDshSessions([]);
          if (boot.dshBridge) {
            setDshBridge(boot.dshBridge);
          }
          setTasks(snapshotTasks(boot));
          setHistory({ messages: boot.messages, historyCursors: boot.historyCursors,
            historySessionId: boot.historySessionId });
          setApprovals(boot.approvals);
          setRoutines(boot.routines);
          setActivities(boot.activities);
          setDaemonLogs(boot.daemonLogs);
          // Re-subscribe after HTTP refresh so a concurrent event cannot be lost.
          setSubscription((value) => value + 1);
          setConnectionMode("live");

          if (!boot.config.isConfigured) {
            setWizardMode(true);
            setSettingsTab("model");
            setSettingsOpen(true);
          }

          if (!silent) {
            pushToast({
              tone: "success",
              title: "已连接本机 ChaoBot 后端",
              description: `${apiClient.endpoint} 实时通道已同步`,
            });
          }
          return true;
        } catch {
          if (attempt < retries - 1) {
            await delay(320);
          }
        }
      }

      setConnectionMode("demo");
      setHealth((prev) => ({ ...prev, mode: "demo", updatedAt: new Date().toISOString() }));
      if (!silent) {
        pushToast({
          tone: "info",
          title: "未检测到本机 127.0.0.1:8787 后端服务",
          description: "已保持离线交互预览模式，桌面端启动后会自动连接内置后端。",
        });
      }
      return false;
    },
    [pushToast]
  );

  useEffect(() => {
    let active = true;
    (async () => {
      await hydrateFromLiveBackend(true, 4);
      if (active) setLoading(false);
    })();
    return () => {
      active = false;
    };
  }, [hydrateFromLiveBackend]);

  useEffect(() => {
    return registerNativeSessionDeepLink((sessionId) => {
      selectSession(sessionId);
    });
  }, [selectSession]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCommandPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const appendMessage = useCallback((sessionId: string, msg: ChatMessage) => {
    setMessagesBySession((prev) => {
      const existing = prev[sessionId] ?? [];
      if (existing.some((m) => m.id === msg.id)) return prev;
      return {
        ...prev,
        [sessionId]: [...existing, msg],
      };
    });
  }, []);

  const [refreshIndex, setRefreshIndex] = useState(0);
  const refreshDshSessions = useCallback(() => setRefreshIndex((i) => i + 1), []);
  useEffect(() => {
    if (connectionMode !== "live") {
      setDshSessionsLoaded(false);
      return;
    }
    setDshSessionsError("");
    if (!dshBridge.connected) {
      setDshSessions([]);
      setArchivedIds([]);
      setDshSessionsLoaded(false);
      return;
    }
    let cancelled = false;
    const load = async () => {
      try {
        const res = await apiClient.fetchDshSessions();
        if (cancelled) return;
        if (!res.ok || !Array.isArray(res.sessions)) {
          setDshSessionsError(res.error || "无法读取会话，请检查桥接插件");
          return;
        }
        setDshSessionsError("");
        setDshSessions(res.sessions);
        setArchivedIds(res.archivedSessionIds ?? []);
        setDshSessionsLoaded(true);
      } catch {
        if (!cancelled) setDshSessionsError("读取超时，请刷新重试");
      }
    };
    void load();
    const timer = window.setInterval(() => {
      if (!document.hidden) void load();
    }, 30000);
    return () => { cancelled = true; window.clearInterval(timer); };
  }, [connectionMode, dshBridge, refreshIndex]);

  // Live WebSocket subscription when connected to embedded Rust backend
  useEffect(() => {
    if (connectionMode !== "live") return;
    const connection = apiClient.connectEvents((evt) => {
      if (evt.type === "execution_snapshot") {
        setTasks(snapshotTasks(evt));
        setHistory(prev => resumeHistory(prev, evt));
        setApprovals(evt.approvals);
        setActivities(evt.activities);
        setRoutines(evt.routines);
      } else if (evt.type === "history_window") {
        setHistory(sessionHistory(evt.sessionId, evt.page));
      } else if (evt.type === "health_update") {
        setHealth({ ...evt.health, mode: "live" });
      } else if (evt.type === "dsh_bridge_update") {
        // 兼容 v0.2.2 回环服务推送的 snake_case 字段。
        const bridge = evt.dshBridge ?? (evt as { dsh_bridge?: DshBridgeStatus }).dsh_bridge;
        if (typeof bridge?.connected !== "boolean" || !Array.isArray(bridge.workspaces)) return;
        setDshBridge(bridge);
      } else if (evt.type === "message_added") {
        setHistory(prev => appendLive(prev, evt.message));
      } else if (evt.type === "task_updated") {
        const task = evt.diffDeferred ? { ...evt.task, diffDeferred: true } : evt.task;
        setTasks((prev) => {
          const exists = prev.some((t) => t.id === task.id);
          return exists
            ? prev.map((t) => (t.id === task.id ? task : t))
            : [task, ...prev];
        });
        if (evt.task.status === "completed") {
          pushToast({
            tone: "success",
            title: `任务 ${evt.task.id} 已完成`,
            description: evt.task.title,
            actionLabel: "查看会话",
            onAction: () => selectSession(evt.task.id),
          });
          void sendNativeNotification({
            title: `ChaoBot 任务 ${evt.task.id} 已完成`,
            body: evt.task.title,
            sessionId: evt.task.id,
            kind: "completed",
            onClick: () => selectSession(evt.task.id),
          });
        }
      } else if (evt.type === "approval_requested") {
        setApprovals((prev) => ({ ...prev, [evt.approval.id]: evt.approval }));
        pushToast({
          tone: "warning",
          title: `高风险操作等待审批 (${evt.approval.taskId})`,
          description: `${evt.approval.actionLabel} · ${evt.approval.commandPreview}`,
          actionLabel: "前往审批",
          onAction: () => selectSession(evt.approval.taskId),
        });
        void sendNativeNotification({
          title: `高风险操作等待审批 (${evt.approval.taskId})`,
          body: `${evt.approval.actionLabel} · ${evt.approval.commandPreview}`,
          sessionId: evt.approval.taskId,
          kind: "approval",
          onClick: () => selectSession(evt.approval.taskId),
        });
      } else if (evt.type === "approval_resolved") {
        setApprovals((prev) => ({ ...prev, [evt.approval.id]: evt.approval }));
      } else if (evt.type === "activity_added") {
        setActivities((prev) => {
          if (prev.some((a) => a.id === evt.activity.id)) return prev;
          return [evt.activity, ...prev].slice(0, 80);
        });
      } else if (evt.type === "routine_updated") {
        setRoutines((prev) => {
          const exists = prev.some((r) => r.id === evt.routine.id);
          return exists
            ? prev.map((r) => (r.id === evt.routine.id ? evt.routine : r))
            : [evt.routine, ...prev];
        });
      }
    }, selectedSession.current);
    stream.current = connection;
    return () => {
      stream.current = null;
      connection.close();
    };
  }, [connectionMode, pushToast, selectSession, subscription]);

  const workspaceWorkers = useMemo(
    () =>
      buildWorkspaceWorkers(
        dshBridge.workspaces,
        dshSessions,
        tasks,
        config.tools.defaultRepoRoot,
        archivedIds,
        {
          dshConnected: connectionMode === "live" && dshBridge.connected,
          dshSessionsLoaded,
        }
      ),
    [
      archivedIds,
      config.tools.defaultRepoRoot,
      connectionMode,
      dshBridge.connected,
      dshBridge.workspaces,
      dshSessions,
      dshSessionsLoaded,
      tasks,
    ]
  );

  const pendingApprovals = useMemo(
    () => Object.values(approvals).filter((a) => a.status === "pending"),
    [approvals]
  );

  const runningTaskCount = useMemo(
    () =>
      tasks.filter((t) => !t.archived && (t.status === "running" || t.status === "queued")).length,
    [tasks]
  );

  useEffect(() => {
    void syncTrayBadge(pendingApprovals.length, runningTaskCount);
  }, [pendingApprovals.length, runningTaskCount]);

  const streamTextIntoMessage = useCallback(
    async (sessionId: string, messageId: string, fullText: string) => {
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
    },
    []
  );

  const fetchDshTranscript = useCallback(
    async (nativeSessionId: string): Promise<DshTranscriptResponse> => {
      if (connectionMode === "live") {
        return apiClient.fetchDshTranscript(nativeSessionId);
      }
      return mockFetchDshTranscript(nativeSessionId);
    },
    [connectionMode]
  );

  const dispatchQuickTask = useCallback(
    async (payload: {
      worker: WorkerKind;
      prompt: string;
      repoRoot: string;
      isolateWorktree: boolean;
      nativeSessionId?: string;
      dshOptions?: DshOptions;
      sourceSessionId?: string;
    }): Promise<SendResult> => {
      const originSessionId = payload.sourceSessionId ?? activeSessionId;
      if (connectionMode === "live") {
        try {
          const created = await apiClient.dispatchTask(payload);
          if (!created?.id) {
            return {
              outcome: "rejected",
              reason: "本机后端未返回任务回执，请检查连接后重试。",
            };
          }
          setTasks((prev) => {
            const exists = prev.some((t) => t.id === created.id);
            return exists ? prev : [created, ...prev];
          });
          return {
            outcome: "started",
            task: created,
            message: `已接单 · ${created.id}`,
          };
        } catch (err) {
          if (err instanceof ApiError && err.kind === "timeout") {
            return {
              outcome: "unknown",
              reason: "派单超时，任务可能已启动。请先核对状态，避免重复派单。",
            };
          }
          const reason =
            err instanceof ApiError
              ? err.detail || (err.status ? `派单被拒收 (${err.status})` : err.message)
              : "无法送达本机后端，草稿已保留。";
          return {
            outcome: "rejected",
            reason,
            status: err instanceof ApiError ? err.status : undefined,
          };
        }
      }

      const id = `t-${taskCounterRef.current++}`;
      const branch = payload.isolateWorktree ? `chaobot/${id}-task` : "main";
      const workingDir = payload.isolateWorktree
        ? `${payload.repoRoot}/.chaobot-worktrees/${id}`
        : payload.repoRoot;
      const now = new Date().toISOString();
      const boundSessionId = payload.nativeSessionId ?? `dsh_${Date.now().toString(36)}`;

      const workerName = "DSH 桌面端";
      const newTask: WorkerTask = {
        id,
        title: payload.prompt.length > 26 ? `${payload.prompt.slice(0, 26)}…` : payload.prompt,
        worker: payload.worker,
        projectName: getWorkspaceBasename(payload.repoRoot) || "workspace",
        repoRoot: payload.repoRoot,
        workingDir,
        worktreePath: payload.isolateWorktree ? workingDir : undefined,
        branchName: branch,
        nativeSessionId: boundSessionId,
        status: "running",
        archived: false,
        unread: false,
        lastPrompt: payload.prompt,
        lastOutputPreview: workerName + " 正在执行任务…",
        terminalTail: [
          `[${new Date().toTimeString().slice(0, 8)}] ${workerName}> 已连接会话 ${boundSessionId} (${branch})`,
        ],
        createdAt: now,
        updatedAt: now,
      };

      setTasks((prev) => [newTask, ...prev]);

      if (originSessionId === "chaobot") {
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

        await streamTextIntoMessage(
          "chaobot",
          ackId,
          `已派发给 **${workerName}** 在后台执行（\`${branch}\`），点击下方任务卡可查看实时会话。`
        );
      } else {
        appendMessage(id, {
          id: `u-${Date.now()}`,
          sessionId: id,
          role: "user",
          source: "desktop",
          content: payload.prompt,
          createdAt: now,
        });
        appendMessage(id, {
          id: `a-${Date.now() + 1}`,
          sessionId: id,
          role: "assistant",
          content: payload.nativeSessionId
            ? `已续接 DSH 会话 \`${payload.nativeSessionId}\` 并接收你的消息（仅预览，未执行真实任务）。`
            : `已在工作区 **${newTask.projectName}** 创建预览会话 \`${boundSessionId}\`（仅预览，未执行真实任务）。`,
          createdAt: now,
        });
      }

      return {
        outcome: "started",
        task: newTask,
        message: `仅预览，未执行 · ${newTask.id}`,
      };
    },
    [activeSessionId, appendMessage, connectionMode, streamTextIntoMessage]
  );

  const sendMessage = useCallback(
    async (
      content: string,
      opts?: {
        sessionId?: string;
        worker?: WorkerKind;
        repoRoot?: string;
        forceDispatch?: boolean;
        dshOptions?: DshOptions;
      }
    ): Promise<SendResult> => {
      const trimmed = content.trim();
      if (!trimmed) {
        return { outcome: "rejected", reason: "消息内容不能为空。" };
      }
      const targetSessionId = opts?.sessionId ?? activeSessionId;

      if (connectionMode === "live") {
        try {
          const res = await apiClient.sendChatMessage(targetSessionId, trimmed, {
            ...opts,
            worker: opts?.worker ?? (opts?.forceDispatch ? "dsh" : undefined),
          });
          if (res && res.ok === false) {
            return {
              outcome: "rejected",
              reason: res.message?.trim() || "本机后端未接收该消息，请检查会话状态。",
            };
          }
          if (res?.intercepted) {
            return {
              outcome: "intercepted",
              message: res.message?.trim() || "触发高风险保护规则，请在审批卡片确认。",
            };
          }
          if (res?.task?.id) {
            setTasks((prev) => {
              const exists = prev.some((t) => t.id === res.task!.id);
              return exists
                ? prev.map((t) => (t.id === res.task!.id ? res.task! : t))
                : [res.task!, ...prev];
            });
            return {
              outcome: "started",
              task: res.task,
              message: res.message?.trim() || `已接单 · ${res.task.id}`,
            };
          }
          return {
            outcome: "accepted",
            message: res?.message?.trim() || (targetSessionId === "chaobot" ? "消息已收" : "已续接当前会话"),
          };
        } catch (err) {
          if (err instanceof ApiError && err.kind === "timeout") {
            return {
              outcome: "unknown",
              reason: "请求超时，消息可能已送达。请先核对状态，避免重复派单。",
            };
          }
          const reason =
            err instanceof ApiError
              ? err.detail || (err.status ? `本机服务拒收 (${err.status})` : err.message)
              : "与本机后端通信中断，草稿已保留。";
          return {
            outcome: "rejected",
            reason,
            status: err instanceof ApiError ? err.status : undefined,
          };
        }
      }

      const now = new Date().toISOString();
      appendMessage(targetSessionId, {
        id: `u-${Date.now()}`,
        sessionId: targetSessionId,
        role: "user",
        source: "desktop",
        content: trimmed,
        createdAt: now,
      });

      const isRunningQuery =
        targetSessionId === "chaobot" &&
        !opts?.forceDispatch &&
        /(运行|在跑|正在执行|活跃)/.test(trimmed) &&
        /(会话|任务|对话|dsh|session)/i.test(trimmed);

      if (isRunningQuery) {
        const running = dshSessions.filter((s) => s.active);
        const replyId = `a-${Date.now()}`;
        appendMessage(targetSessionId, {
          id: replyId,
          sessionId: targetSessionId,
          role: "assistant",
          content: "",
          streaming: true,
          createdAt: now,
        });
        const text =
          running.length > 0
            ? `当前 DSH 桌面端共有 **${running.length}** 个运行中的会话：\n\n` +
              running.map((s) => `- 🟢 **${s.title}** (\`${s.id}\`) · \`${s.cwd ?? "未指定"}\``).join("\n")
            : "当前 DSH 桌面端没有正在运行中的会话。";
        await streamTextIntoMessage(targetSessionId, replyId, text);
        return { outcome: "accepted", message: "仅预览，未执行" };
      }

      const shouldDispatch =
        targetSessionId === "chaobot" &&
        (opts?.forceDispatch ||
          (/(排查|修复|补全单测|补单测|重构|帮我改|派单|开个任务)/.test(trimmed) &&
            !/(有哪些|什么|吗\??$|\?|？$)/.test(trimmed)));

      if (shouldDispatch) {
        return dispatchQuickTask({
          worker: "dsh",
          prompt: trimmed,
          repoRoot: opts?.repoRoot ?? config.tools.defaultRepoRoot,
          isolateWorktree: config.safety.isolateWorktreesByDefault,
          sourceSessionId: targetSessionId,
        });
      }

      const replyId = `a-${Date.now()}`;
      appendMessage(targetSessionId, {
        id: replyId,
        sessionId: targetSessionId,
        role: "assistant",
        content: "",
        streaming: true,
        createdAt: now,
      });
      await streamTextIntoMessage(
        targetSessionId,
        replyId,
        `已收到你的消息：「${trimmed}」。当前处于离线预览模式，使用桌面端运行时将直接调用本机后端与 DSH 桌面端桥接。`
      );
      return { outcome: "accepted", message: "仅预览，未执行" };
    },
    [
      activeSessionId,
      appendMessage,
      config.safety.isolateWorktreesByDefault,
      config.tools.defaultRepoRoot,
      connectionMode,
      dispatchQuickTask,
      dshSessions,
      streamTextIntoMessage,
    ]
  );

  const decideApproval = useCallback(
    async (approvalId: string, decision: "approved" | "rejected", note?: string) => {
      const target = approvals[approvalId];
      if (!target || target.status !== "pending") return;

      if (connectionMode === "live") {
        try {
          const result = await apiClient.submitApproval(approvalId, decision, note);
          if (!result.ok || result.alreadyResolved) {
            pushToast({ tone: "info", title: "审批未重复提交，请刷新核对原决定" });
            return;
          }
        } catch (err) {
          pushToast({
            tone: "error",
            title: "审批未确认，请核对状态",
            description: err instanceof Error ? err.message : undefined,
          });
          return;
        }
        const decidedAt = new Date().toISOString();
        setApprovals((prev) => {
          const current = prev[approvalId];
          if (!current || current.status !== "pending") return prev;
          return {
            ...prev,
            [approvalId]: {
              ...current,
              status: decision,
              decidedAt,
              note: note?.trim() || undefined,
              execution: decision === "approved" ? "running" : undefined,
            },
          };
        });
        pushToast({
          tone: decision === "approved" ? "success" : "info",
          title: decision === "approved" ? "已同意执行并记入本机审计日志" : "已拒绝拦截该高风险操作",
          description: `${target.taskId} · ${target.actionLabel}`,
        });
        return;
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
                lastOutputPreview:
                  decision === "approved"
                    ? "已记录同意审批（仅预览，未执行真实命令）。"
                    : "已拒绝高风险操作，任务保持安全暂停。",
                updatedAt: now,
              }
            : t
        )
      );
    },
    [approvals, connectionMode, pushToast]
  );

  const controlTask = useCallback(
    async (
      taskId: string,
      action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree" | "acknowledge"
    ) => {
      if (connectionMode === "live") {
        try {
          const attempt = tasks.find((t) => t.id === taskId)?.attemptId;
          const updated = await apiClient.controlTask(taskId, action, attempt);
          const nextTime = Date.parse(updated.updatedAt);
          setTasks((prev) =>
            prev.map((t) => {
              if (t.id !== taskId) return t;
              const prevTime = Date.parse(t.updatedAt);
              const isNewerOrEqual =
                Number.isNaN(prevTime) || Number.isNaN(nextTime)
                  ? t.updatedAt <= updated.updatedAt
                  : prevTime <= nextTime;
              return isNewerOrEqual ? updated : t;
            })
          );
          if (action === "archive" && activeSessionId === taskId) setActiveSessionId("chaobot");
          pushToast({ tone: "info", title: `已执行任务操作 (${taskId})` });
          return;
        } catch (err) {
          pushToast({
            tone: "error",
            title: `操作任务 ${taskId} 失败`,
            description: err instanceof ApiError ? err.detail || err.message : undefined,
          });
          return;
        }
      }

      const now = new Date().toISOString();
      setTasks((prev) =>
        prev.map((t) => {
          if (t.id !== taskId) return t;
          if (action === "pause") return { ...t, status: "paused", updatedAt: now };
          if (action === "resume" || action === "retry") return { ...t, status: "running", updatedAt: now };
          if (action === "cancel") return { ...t, status: "cancelled", updatedAt: now };
          if (action === "archive") return { ...t, archived: true, updatedAt: now };
          if (action === "unarchive") return { ...t, archived: false, updatedAt: now };
          if (action === "cleanup_worktree") return { ...t, worktreePath: undefined, updatedAt: now };
          return t;
        })
      );
    },
    [activeSessionId, connectionMode, pushToast, tasks]
  );

  const toggleRoutine = useCallback(
    (routineId: string, enabled: boolean) => {
      if (connectionMode === "live") {
        void apiClient.toggleRoutine(routineId, enabled);
      }
      setRoutines((prev) =>
        prev.map((r) =>
          r.id === routineId ? { ...r, enabled, nextRunLabel: enabled ? r.cronLabel : "已暂停" } : r
        )
      );
    },
    [connectionMode]
  );

  const runRoutineNow = useCallback(
    async (routineId: string) => {
      if (connectionMode === "live") {
        await apiClient.runRoutine(routineId);
        pushToast({ tone: "info", title: "已在 DSH 桌面端拉起例行检查" });
        return;
      }

      setRoutines((prev) => prev.map((r) => (r.id === routineId ? { ...r, running: true } : r)));
      await delay(900);
      setRoutines((prev) =>
        prev.map((r) =>
          r.id === routineId
            ? {
                ...r,
                running: false,
                lastStatus: "success",
                lastRunAt: new Date().toISOString(),
                lastSummary: "巡检完成：工作区状态健康。",
              }
            : r
        )
      );
    },
    [connectionMode, pushToast]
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
      if (connectionMode === "live") {
        void apiClient.createRoutine({ ...item, worker: "dsh" }).then(() => {
          pushToast({ tone: "success", title: `已保存例行任务「${item.name}」` });
        });
        return;
      }
      const next: RoutineItem = {
        id: `rt-${Date.now()}`,
        ...item,
        worker: "dsh",
        enabled: true,
        running: false,
        lastStatus: "idle",
        lastSummary: "尚未运行，点击「立即执行」可立即验证。",
        nextRunLabel: item.cronLabel,
      };
      setRoutines((prev) => [next, ...prev]);
      pushToast({ tone: "success", title: `已添加例行任务「${item.name}」` });
    },
    [connectionMode, pushToast]
  );

  const testModel = useCallback(
    async (payload: { provider: string; baseUrl: string; modelName: string; apiKey?: string }) => {
      if (connectionMode === "live") {
        return apiClient.testModel(payload);
      }
      return mockTestModelConnectivity({
        ...payload,
        hasExistingKey: config.model.hasApiKey,
      });
    },
    [config.model.hasApiKey, connectionMode]
  );

  const testWeCom = useCallback(
    async (payload: {
      botId: string;
      secret?: string;
    }) => {
      if (connectionMode === "live") {
        return apiClient.testWeCom(payload);
      }
      return mockTestWeComConnectivity({
        ...payload,
        hasExistingSecret: config.wecom.hasSecret,
      });
    },
    [config.wecom.hasSecret, connectionMode]
  );

  const rescanTools = useCallback(async () => {
    if (connectionMode === "live") {
      const [scanned, bridgeStatus] = await Promise.all([
        apiClient.scanTools(),
        apiClient.fetchDshStatus(),
      ]);
      setToolScans(scanned);
      setDshBridge(bridgeStatus);
      pushToast({ tone: "success", title: "DSH 桌面端桥接状态已刷新" });
      return scanned;
    }
    await delay(400);
    pushToast({ tone: "success", title: "DSH 桌面端状态已刷新" });
    return toolScans;
  }, [connectionMode, pushToast, toolScans]);

  const disconnectDsh = useCallback(async () => {
    if (connectionMode === "live") {
      try {
        const res = await apiClient.disconnectDsh();
        setDshBridge(res.dshBridge);
        setDshSessions([]);
        pushToast({ tone: "info", title: "已断开 DSH 桌面端桥接" });
      } catch {
        pushToast({ tone: "error", title: "断开 DSH 桌面端桥接失败" });
      }
      return;
    }
    setDshBridge((prev) => ({
      ...prev,
      connected: false,
      state: "waiting",
      detail: "已断开连接，等待 DSH 桌面端插件重连",
    }));
    setDshSessions([]);
  }, [connectionMode, pushToast]);

  const saveConfig = useCallback(
    async (payload: ConfigUpdatePayload) => {
      if (connectionMode === "live") {
        const res = await apiClient.saveConfig(payload);
        if (res.ok && res.config) {
          setConfig(res.config);
          pushToast({ tone: "success", title: "配置已探活并热生效" });
        } else {
          pushToast({ tone: "error", title: "配置探活失败并已自动回滚", description: res.message });
        }
        return { ok: res.ok, message: res.message };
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
    await hydrateFromLiveBackend(false, 2);
  }, [hydrateFromLiveBackend]);

  const restartDaemon = useCallback(async () => {
    if (connectionMode === "live") {
      await apiClient.restartDaemon();
      const logs = await apiClient.fetchDaemonLogs();
      setDaemonLogs(logs);
      pushToast({ tone: "success", title: "本机服务已刷新就绪" });
      return;
    }
    await delay(400);
    pushToast({ tone: "success", title: "守护进程已平滑重启" });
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
      taskId: tasks[0]?.id ?? "chaobot",
      worker: "dsh",
      category: "merge_branch_or_pr",
      actionLabel: "合并分支 / PR",
      targetPath: config.tools.defaultRepoRoot,
      branchName: "chaobot/feature → main",
      commandPreview: "git merge --squash chaobot/feature",
      impactSummary: "将把当前工作区修复压缩合并至主分支。",
      status: "pending",
      createdAt: now,
    };
    setApprovals((prev) => ({ ...prev, [id]: newApproval }));
    appendMessage("chaobot", {
      id: `msg-${id}`,
      sessionId: "chaobot",
      role: "assistant",
      content: "检测到高风险分支合并操作，已按安全策略拦截，请确认是否放行：",
      approvalId: id,
      createdAt: now,
    });
    pushToast({
      tone: "warning",
      title: "有新的高风险操作等待审批",
      description: `${newApproval.actionLabel} · ${newApproval.commandPreview}`,
      actionLabel: "立即审批",
      onAction: () => selectSession("chaobot"),
    });
  }, [appendMessage, config.tools.defaultRepoRoot, pushToast, selectSession, tasks]);

  const simulateNetworkErrorCard = useCallback(() => {
    const now = new Date().toISOString();
    appendMessage("chaobot", {
      id: `err-${Date.now()}`,
      sessionId: "chaobot",
      role: "system",
      content: "",
      createdAt: now,
      errorCard: {
        id: `ec-${Date.now()}`,
        title: "主控大模型连接暂不可用",
        reason: "API Key 鉴权未通过或当前网络代理超时，已保留你的上下文不会丢失。",
        fixLabel: "前往设置修复模型配置",
        fixTab: "model",
      },
    });
    selectSession("chaobot");
  }, [appendMessage, selectSession]);

  const value = useMemo<ChaoBotContextValue>(
    () => ({
      loading,
      connectionMode,
      activeView,
      setActiveView,
      activeSessionId,
      selectSession,
      composerFocusTick,
      requestComposerFocus,
      draftsBySession,
      setSessionDraft,
      clearSessionDraftIfVersion,
      prefillDraft,
      health,
      config,
      toolScans,
      dshBridge,
      dshSessions,
      workspaceWorkers,
      tasks,
      historyPending,
      historyCursors,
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
      fetchDshTranscript,
      decideApproval,
      controlTask,
      toggleRoutine,
      runRoutineNow,
      createRoutine,
      testModel,
      testWeCom,
      rescanTools,
      dshSessionsError,
      refreshDshSessions,
      disconnectDsh,
      saveConfig,
      reconnectDaemon,
      restartDaemon,
      clearActiveChatToEmptyDemo,
      simulateApprovalNotification,
      simulateNetworkErrorCard,
    }),
    [
      activities,
      activeSessionId,
      activeView,
      approvals,
      clearActiveChatToEmptyDemo,
      clearSessionDraftIfVersion,
      closeSettings,
      commandPaletteOpen,
      composerFocusTick,
      config,
      connectionMode,
      controlTask,
      createRoutine,
      daemonLogs,
      decideApproval,
      disconnectDsh,
      dismissToast,
      dispatchQuickTask,
      draftsBySession,
      dshBridge,
      dshSessions,
      fetchDshTranscript,
      health,
      loading,
      historyPending,
      historyCursors,
      messagesBySession,
      openSettings,
      pendingApprovals,
      prefillDraft,
      reconnectDaemon,
      dshSessionsError,
      refreshDshSessions,
      requestComposerFocus,
      rescanTools,
      restartDaemon,
      routines,
      runningTaskCount,
      runRoutineNow,
      saveConfig,
      selectSession,
      sendMessage,
      setSessionDraft,
      settingsOpen,
      settingsTab,
      simulateApprovalNotification,
      simulateNetworkErrorCard,
      tasks,
      testModel,
      testWeCom,
      toasts,
      toggleRoutine,
      toolScans,
      wizardMode,
      workspaceWorkers,
    ]
  );

  return <ChaoBotContext.Provider value={value}>{children}</ChaoBotContext.Provider>;
}

export function useChaoBot() {
  const ctx = useContext(ChaoBotContext);
  if (!ctx) throw new Error("useChaoBot must be used inside ChaoBotProvider");
  return ctx;
}

function snapshotTasks({ tasks, deferredDiffIds }: { tasks: WorkerTask[]; deferredDiffIds?: string[] }) {
  if (!deferredDiffIds?.length) return tasks;
  const deferred = new Set(deferredDiffIds);
  return tasks.map((task) => deferred.has(task.id) ? { ...task, diffDeferred: true } : task);
}
