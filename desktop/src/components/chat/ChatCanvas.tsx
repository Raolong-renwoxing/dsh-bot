import { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  ArchiveRestore,
  ArrowDown,
  ArrowLeft,
  Check,
  Copy,
  FileCode2,
  FileText,
  GitBranch,
  Loader2,
  MessageCircleQuestion,
  MessageSquare,
  MoreHorizontal,
  Play,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Smartphone,
  Terminal,
  Trash2,
  XCircle,
} from "lucide-react";
import { ApprovalCard } from "@/components/chat/ApprovalCard";
import { ErrorCard } from "@/components/chat/ErrorCard";
import { MessageProse } from "@/components/chat/MessageProse";
import { StepsDisclosure } from "@/components/chat/StepsDisclosure";
import { TaskDispatchCard } from "@/components/chat/TaskDispatchCard";
import { ThinkingDisclosure } from "@/components/chat/ThinkingDisclosure";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { ChatSkeleton } from "@/components/ui/SkeletonShimmer";
import { StatusDot } from "@/components/ui/StatusDot";
import { cn, formatClockTime, getWorkerMeta, splitThinkingContent, TASK_STATUS_META } from "@/lib/utils";
import { resolveWorkspaceContext } from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { DshTranscriptResponse, WorkerTask } from "@/types/chaobot";

type WorkerSubView = "transcript" | "diff" | "terminal";

const STARTER_PROMPTS = [
  {
    label: "查看 DSH 当前运行的会话",
    prompt: "我的 dsh 当前有哪些运行的会话",
  },
  {
    label: "让 DSH 补全缓存层单测",
    prompt: "让 DSH 帮我给缓存模块补齐边界单元测试，确认全部通过后汇报结果",
  },
  {
    label: "让 DSH 分析昨晚 502 日志",
    prompt: "让 DSH 聚合昨晚的网关 502 报错并给出根因与修复建议",
  },
];

const WORKSPACE_STARTER_PROMPTS = [
  {
    label: "检查当前工作区 git 状态",
    prompt: "检查当前工作区的 git 状态、未提交变更和最近提交摘要",
  },
  {
    label: "梳理核心模块并建议改进",
    prompt: "梳理当前工作区的核心模块结构，指出潜在风险或可简化的地方",
  },
];

function HistoryMessages({ messages }: { messages: NonNullable<DshTranscriptResponse["messages"]> }) {
  return (
    <div className="space-y-5">
      {messages.map(({ role, content }, i) => (
        <div key={i} className={role === "user" ? "ml-auto w-fit max-w-[85%]" : ""}>
          <p className={cn("mb-1 text-xs text-[var(--on-surface-muted)]", role === "user" && "text-right")}>
            {role === "user" ? "你" : role === "assistant" ? "DSH 桌面端" : "系统"}
          </p>
          {role === "user" ? (
            <div className="whitespace-pre-wrap break-words rounded-2xl bg-[var(--surface-bubble-user)] px-4 py-2.5">
              {content}
            </div>
          ) : (
            <MessageProse content={content} />
          )}
        </div>
      ))}
    </div>
  );
}

export function ChatCanvas() {
  const {
    loading,
    connectionMode,
    activeSessionId,
    selectSession,
    workspaceWorkers,
    messagesBySession,
    approvals,
    decideApproval,
    controlTask,
    prefillDraft,
    fetchDshTranscript,
    reconnectDaemon,
    refreshDshSessions,
    openSettings,
  } = useChaoBot();

  const [workerSubView, setWorkerSubView] = useState<WorkerSubView>("transcript");
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [copied, setCopied] = useState<string>();
  const [showJumpBottom, setShowJumpBottom] = useState(false);
  const [transcriptState, setTranscriptState] = useState<{
    loading: boolean;
    error: string;
    data?: DshTranscriptResponse;
  }>({ loading: false, error: "" });
  const [transcriptReloadKey, setTranscriptReloadKey] = useState(0);

  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const pinnedToBottomRef = useRef(true);
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const moreMenuRef = useRef<HTMLDivElement | null>(null);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers),
    [activeSessionId, workspaceWorkers]
  );

  const activeTask: WorkerTask | undefined =
    sessionItem?.kind === "task" ? sessionItem.task : undefined;
  const activeDshSession =
    sessionItem?.kind === "dsh_session" ? sessionItem.dshSession : undefined;
  const activeDshSessionId =
    activeDshSession?.id ?? (activeTask?.worker === "dsh" ? activeTask.nativeSessionId : undefined);

  const isMasterView = activeSessionId === "chaobot";

  const messages = useMemo(
    () => messagesBySession[activeSessionId] ?? [],
    [activeSessionId, messagesBySession]
  );

  const taskMap = useMemo(() => {
    const map = new Map<string, WorkerTask>();
    for (const w of workspaceWorkers) {
      for (const item of w.sessions) {
        if (item.kind === "task") map.set(item.id, item.task);
      }
    }
    return map;
  }, [workspaceWorkers]);

  const pendingApprovalsByTask = useMemo(() => {
    const map = new Map<string, (typeof approvals)[string]>();
    for (const apr of Object.values(approvals)) {
      if (apr.status === "pending") {
        map.set(apr.taskId, apr);
      }
    }
    return map;
  }, [approvals]);

  const approvalsByTask = useMemo(() => {
    const map = new Map<string, (typeof approvals)[string]>();
    for (const apr of Object.values(approvals)) {
      const existing = map.get(apr.taskId);
      if (!existing || (apr.status === "pending" && existing.status !== "pending")) {
        map.set(apr.taskId, apr);
      }
    }
    return map;
  }, [approvals]);

  const activeTaskPendingApproval = activeTask ? pendingApprovalsByTask.get(activeTask.id) : undefined;
  const activeTaskApproval = activeTask ? approvalsByTask.get(activeTask.id) : undefined;
  const activeTaskInlineApprovalAlreadyRendered = Boolean(
    activeTaskApproval && messages.some((m) => m.approvalId === activeTaskApproval.id)
  );

  const history =
    transcriptState.data?.sessionId === activeDshSessionId ? transcriptState.data?.messages : undefined;
  const priorHistory = useMemo(() => {
    if (!activeTask || !history) return [];
    const prompts = messages.filter((m) => m.role === "user").map((m) => m.content.trim());
    if (!prompts.length) return history;
    const nativePrompts = history.flatMap((m, i) =>
      m.role === "user" ? [{ content: m.content.trim(), i }] : []
    );
    const start =
      nativePrompts.find(
        (m, i) =>
          m.content === prompts[0] &&
          nativePrompts.length - i <= prompts.length &&
          nativePrompts.slice(i).every((entry, index) => entry.content === prompts[index])
      )?.i ?? -1;
    return start < 0 ? history : history.slice(0, start);
  }, [history, messages, activeTask]);

  useEffect(() => {
    setWorkerSubView("transcript");
    setMoreMenuOpen(false);
    pinnedToBottomRef.current = true;
    setShowJumpBottom(false);
  }, [activeSessionId]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(e.target as Node)) {
        setMoreMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    return () => window.removeEventListener("mousedown", onPointerDown);
  }, [moreMenuOpen]);

  useEffect(() => {
    if (!activeDshSessionId) {
      setTranscriptState({ loading: false, error: "" });
      return;
    }

    let cancelled = false;
    setTranscriptState({ loading: true, error: "" });
    fetchDshTranscript(activeDshSessionId)
      .then((res) => {
        if (cancelled) return;
        if (!res.ok) {
          setTranscriptState({
            loading: false,
            error: res.error || "无法读取该 DSH 会话记录",
          });
          return;
        }
        setTranscriptState({ loading: false, error: "", data: res });
      })
      .catch(() => {
        if (cancelled) return;
        setTranscriptState({
          loading: false,
          error: "读取 DSH 会话记录失败，请检查桥接状态后重试",
        });
      });

    return () => {
      cancelled = true;
    };
  }, [activeDshSessionId, fetchDshTranscript, transcriptReloadKey]);

  const lastMessage = messages[messages.length - 1];

  useEffect(() => {
    if (!activeDshSession && !isNewSession && pinnedToBottomRef.current) {
      bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
    }
  }, [
    activeDshSession,
    activeSessionId,
    isNewSession,
    lastMessage?.content.length,
    lastMessage?.dispatchTaskId,
    messages.length,
    priorHistory.length,
  ]);

  const handleScroll = () => {
    const el = scrollContainerRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const pinned = distanceFromBottom <= 96;
    pinnedToBottomRef.current = pinned;
    setShowJumpBottom(!pinned && el.scrollHeight > el.clientHeight + 160);
  };

  const handleRefreshState = async () => {
    await reconnectDaemon();
    refreshDshSessions();
    if (activeDshSessionId) {
      setTranscriptReloadKey((k) => k + 1);
    }
  };

  if (loading) {
    return <ChatSkeleton />;
  }

  const canRetryTask =
    activeTask && (activeTask.status === "failed" || activeTask.status === "cancelled");
  const canCancelTask =
    activeTask &&
    (activeTask.status === "running" ||
      activeTask.status === "queued" ||
      activeTask.status === "waiting_input" ||
      activeTask.status === "waiting_approval");
  const isWaitingDshApproval =
    activeTask?.status === "waiting_approval" && !activeTaskPendingApproval;
  const isWaitingInput = activeTask?.status === "waiting_input";
  const nonDefaultDshPermission =
    activeDshSession?.permissionPreset &&
    !["auto", "default", ""].includes(activeDshSession.permissionPreset.toLowerCase())
      ? activeDshSession.permissionPreset
      : undefined;

  return (
    <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      {!isMasterView && workspace && (
        <div
          className="z-20 mt-[62px] border-b border-[var(--hairline)] px-5 pt-2.5 pb-2"
          style={{
            background: "var(--surface-glass)",
            backdropFilter: "blur(18px)",
            WebkitBackdropFilter: "blur(18px)",
          }}
        >
          <div className="mx-auto max-w-[820px]">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex min-w-0 items-center gap-2.5">
                <button
                  type="button"
                  onClick={() => selectSession("chaobot")}
                  title="返回 ChaoBot 主管家"
                  aria-label="返回 ChaoBot 主管家"
                  className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                >
                  <ArrowLeft className="h-4 w-4" />
                </button>
                <BotAvatar kind={workspace.worker} size="sm" />
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="truncate text-[14.5px] font-medium text-[var(--on-surface)]">
                      {sessionItem?.title || `${workspace.displayName} · 新会话`}
                    </h2>
                    <span className="rounded-full bg-[var(--surface-high)] px-2 py-0.5 text-[11px] font-medium text-[var(--on-surface-variant)]">
                      {workspace.displayName}
                    </span>
                    {activeTask && (
                      <span
                        className={cn(
                          "rounded-full px-2 py-0.5 text-[11px] font-medium",
                          TASK_STATUS_META[activeTask.status].tone === "amber" &&
                            "bg-[var(--amber-bg)] text-[var(--amber)]",
                          TASK_STATUS_META[activeTask.status].tone === "emerald" &&
                            "bg-[var(--emerald-bg)] text-[var(--emerald)]",
                          TASK_STATUS_META[activeTask.status].tone === "coral" &&
                            "bg-[var(--coral-bg)] text-[var(--coral)]",
                          TASK_STATUS_META[activeTask.status].tone === "accent" &&
                            "bg-[var(--accent-bg)] text-[var(--accent)]",
                          TASK_STATUS_META[activeTask.status].tone === "muted" &&
                            "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
                        )}
                      >
                        {TASK_STATUS_META[activeTask.status].label}
                      </span>
                    )}
                    {nonDefaultDshPermission && (
                      <span className="inline-flex items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2 py-0.5 font-mono text-[11px] font-medium text-[var(--amber)]">
                        <ShieldAlert className="h-3 w-3" />
                        权限：{nonDefaultDshPermission}
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11.5px] text-[var(--on-surface-muted)]">
                    <span className="truncate font-mono">{workspace.path}</span>
                    {activeTask?.branchName && (
                      <span className="inline-flex items-center gap-1 font-mono text-[var(--on-surface-variant)]">
                        <GitBranch className="h-3 w-3" />
                        {activeTask.branchName}
                      </span>
                    )}
                  </div>
                </div>
              </div>

              {activeTask && (
                <div className="flex flex-wrap items-center gap-2">
                  <div className="inline-flex items-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] p-0.5 text-[12px]">
                    {(
                      [
                        { id: "transcript", label: "对话", icon: MessageSquare },
                        { id: "diff", label: "变更", icon: FileCode2 },
                        { id: "terminal", label: "终端", icon: Terminal },
                      ] as const
                    ).map(({ id, label, icon: Icon }) => (
                      <button
                        key={id}
                        id={`worker-subview-${id}`}
                        type="button"
                        onClick={() => setWorkerSubView(id)}
                        className={cn(
                          "inline-flex items-center gap-1 rounded-full px-2.5 py-1 font-medium transition-colors",
                          workerSubView === id
                            ? "bg-[var(--surface-active)] text-[var(--on-surface)]"
                            : "text-[var(--on-surface-variant)] hover:text-[var(--on-surface)]"
                        )}
                      >
                        <Icon className="h-3 w-3" />
                        {label}
                      </button>
                    ))}
                  </div>

                  <div className="flex items-center gap-1">
                    {activeTask.status === "paused" && (
                      <button
                        type="button"
                        title="按上次提示词重新执行此任务"
                        onClick={() => void controlTask(activeTask.id, "resume")}
                        className="inline-flex h-8 items-center gap-1 rounded-xl border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 text-[12px] text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)]"
                      >
                        <Play className="h-3 w-3" />
                        重新执行
                      </button>
                    )}

                    {canRetryTask && (
                      <IconActionButton
                        title="重试任务"
                        onClick={() => void controlTask(activeTask.id, "retry")}
                        icon={<RotateCcw className="h-3.5 w-3.5" />}
                      />
                    )}

                    {canCancelTask && (
                      <IconActionButton
                        title="取消任务"
                        onClick={() => void controlTask(activeTask.id, "cancel")}
                        icon={<XCircle className="h-3.5 w-3.5 text-[var(--coral)]" />}
                      />
                    )}

                    <div ref={moreMenuRef} className="relative">
                      <IconActionButton
                        title="更多操作"
                        onClick={() => setMoreMenuOpen((v) => !v)}
                        icon={<MoreHorizontal className="h-3.5 w-3.5" />}
                      />
                      {moreMenuOpen && (
                        <div className="glass-modal absolute right-0 z-40 mt-1.5 w-44 rounded-[14px] p-1.5 text-[12.5px] shadow-xl">
                          {activeTask.worktreePath && (
                            <button
                              type="button"
                              onClick={() => {
                                setMoreMenuOpen(false);
                                void controlTask(activeTask.id, "cleanup_worktree");
                              }}
                              className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[var(--on-surface)] hover:bg-[var(--surface-high)]"
                            >
                              <Trash2 className="h-3.5 w-3.5 text-[var(--on-surface-variant)]" />
                              清理隔离 worktree
                            </button>
                          )}
                          <button
                            type="button"
                            onClick={() => {
                              setMoreMenuOpen(false);
                              void controlTask(
                                activeTask.id,
                                activeTask.archived ? "unarchive" : "archive"
                              );
                            }}
                            className="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[var(--on-surface)] hover:bg-[var(--surface-high)]"
                          >
                            {activeTask.archived ? (
                              <>
                                <ArchiveRestore className="h-3.5 w-3.5 text-[var(--on-surface-variant)]" />
                                移回活跃会话
                              </>
                            ) : (
                              <>
                                <Archive className="h-3.5 w-3.5 text-[var(--on-surface-variant)]" />
                                归档会话
                              </>
                            )}
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      <div
        ref={scrollContainerRef}
        onScroll={handleScroll}
        key={`${activeSessionId}-${workerSubView}`}
        className={cn(
          "animate-session-enter flex-1 overflow-y-auto px-5 pb-3",
          !isMasterView && workspace ? "pt-5" : "pt-[86px]"
        )}
      >
        <div className="mx-auto w-full max-w-[780px]">
          {!isMasterView && !workspace ? (
            <div className="flex min-h-[44vh] flex-col items-center justify-center text-center">
              <BotAvatar kind="dsh" size="lg" className="mb-4" />
              <h2 className="text-[20px] font-medium text-[var(--on-surface)]">
                未找到对应的工作区会话
              </h2>
              <p className="mt-2 max-w-[420px] text-[13.5px] text-[var(--on-surface-variant)]">
                该会话可能已结束或 DSH 桌面端桥接已断开。
              </p>
              <button
                type="button"
                onClick={() => selectSession("chaobot")}
                className="glass-card glass-card-interactive mt-5 inline-flex items-center gap-2 rounded-full px-4 py-2 text-[13px] text-[var(--on-surface)]"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                返回 ChaoBot 主管家
              </button>
            </div>
          ) : activeTask && workerSubView === "diff" ? (
            <div className="glass-card rounded-[20px] p-5">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--hairline)] pb-3">
                <div>
                  <h3 className="text-[14.5px] font-medium text-[var(--on-surface)]">工作区代码变更摘要</h3>
                  <p className="mt-0.5 font-mono text-[12px] text-[var(--on-surface-variant)]">
                    {activeTask.diffSummary ?? "当前暂无代码文件变更"}
                  </p>
                </div>
                <span
                  className={cn(
                    "rounded-full px-2.5 py-1 font-mono text-[11.5px] font-medium",
                    TASK_STATUS_META[activeTask.status].tone === "amber" &&
                      "bg-[var(--amber-bg)] text-[var(--amber)]",
                    TASK_STATUS_META[activeTask.status].tone === "emerald" &&
                      "bg-[var(--emerald-bg)] text-[var(--emerald)]",
                    TASK_STATUS_META[activeTask.status].tone === "coral" &&
                      "bg-[var(--coral-bg)] text-[var(--coral)]",
                    TASK_STATUS_META[activeTask.status].tone === "accent" &&
                      "bg-[var(--accent-bg)] text-[var(--accent)]",
                    TASK_STATUS_META[activeTask.status].tone === "muted" &&
                      "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
                  )}
                >
                  {TASK_STATUS_META[activeTask.status].label}
                </span>
              </div>

              {activeTask.diffPatch ? (
                <pre className="overflow-x-auto rounded-[14px] border border-[var(--hairline)] bg-[var(--surface-code)] p-4 font-mono text-[12px] leading-[1.65] whitespace-pre-wrap break-words">
                  {activeTask.diffPatch.split("\n").map((line, i) => (
                    <div
                      key={i}
                      className={cn(
                        "px-2",
                        line.startsWith("+") && !line.startsWith("+++") && "bg-[var(--emerald-bg)] text-[var(--emerald)]",
                        line.startsWith("-") && !line.startsWith("---") && "bg-[var(--coral-bg)] text-[var(--coral)]",
                        line.startsWith("@@") && "text-[var(--accent)]",
                        !line.startsWith("+") && !line.startsWith("-") && !line.startsWith("@@") && "text-[var(--on-surface-variant)]"
                      )}
                    >
                      {line || " "}
                    </div>
                  ))}
                </pre>
              ) : (
                <p className="py-10 text-center text-[13.5px] text-[var(--on-surface-muted)]">
                  该任务为只读分析或尚未生成 diff 补丁。
                </p>
              )}
            </div>
          ) : activeTask && workerSubView === "terminal" ? (
            <div className="glass-card rounded-[20px] p-5">
              <div className="mb-3 flex items-center justify-between border-b border-[var(--hairline)] pb-3">
                <div className="flex items-center gap-2">
                  <StatusDot variant={activeTask.status === "running" ? "running" : "online"} />
                  <span className="font-mono text-[12.5px] text-[var(--on-surface)]/82">
                    native_session: {activeTask.nativeSessionId ?? "pending"}
                  </span>
                </div>
                <span className="font-mono text-[11.5px] text-[var(--on-surface-muted)]">
                  只读输出日志
                </span>
              </div>
              <pre className="overflow-x-auto rounded-[14px] border border-[var(--hairline)] bg-[var(--surface-code)] p-4 font-mono text-[12.5px] leading-[1.7] text-[var(--on-surface)]/80">
                {(activeTask.terminalTail ?? ["等待本机输出…"]).join("\n")}
              </pre>
            </div>
          ) : activeDshSession ? (
            <div>
              <div className="mb-3 flex items-center justify-end gap-2">
                {activeDshSession.active && (
                  <span className="mr-auto flex items-center gap-2 text-xs">
                    <StatusDot variant="running" />
                    DSH 正在运行此会话
                  </span>
                )}
                <div className="flex items-center gap-1.5">
                  {transcriptState.data?.transcript && (
                    <IconActionButton
                      title="复制会话记录"
                      onClick={async () => {
                        await navigator.clipboard.writeText(transcriptState.data?.transcript ?? "");
                        setCopied(activeDshSession.id);
                        window.setTimeout(
                          () => setCopied((id) => (id === activeDshSession.id ? undefined : id)),
                          1500
                        );
                      }}
                      icon={
                        copied === activeDshSession.id ? (
                          <Check className="h-3.5 w-3.5 text-[var(--emerald)]" />
                        ) : (
                          <Copy className="h-3.5 w-3.5" />
                        )
                      }
                    />
                  )}
                  <IconActionButton
                    title="刷新会话记录"
                    onClick={() => setTranscriptReloadKey((k) => k + 1)}
                    icon={<RefreshCw className="h-3.5 w-3.5" />}
                  />
                </div>
              </div>

              {transcriptState.loading ? (
                <div className="flex items-center justify-center gap-2 py-12 text-[13.5px] text-[var(--on-surface-variant)]">
                  <Loader2 className="h-4 w-4 animate-spin text-[var(--accent)]" />
                  正在读取 DSH 会话记录…
                </div>
              ) : transcriptState.error ? (
                <div className="flex flex-col items-center gap-3 py-10 text-center">
                  <p className="text-[13.5px] text-[var(--amber)]">{transcriptState.error}</p>
                  <button
                    type="button"
                    onClick={() => setTranscriptReloadKey((k) => k + 1)}
                    className="inline-flex items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-3.5 py-1.5 text-[12.5px] text-[var(--on-surface)] hover:bg-[var(--surface-active)]"
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    重试
                  </button>
                </div>
              ) : history?.length ? (
                <HistoryMessages messages={history} />
              ) : (
                <MessageProse
                  content={
                    transcriptState.data?.transcript?.trim() ||
                    "这段 DSH 历史中暂无可显示的文字消息。"
                  }
                />
              )}
            </div>
          ) : isNewSession && workspace ? (
            <div className="flex min-h-[44vh] flex-col items-center justify-center text-center">
              <BotAvatar kind={workspace.worker} size="lg" className="mb-4" />
              <h1 className="text-[24px] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                在 {workspace.displayName} 开始新会话
              </h1>
              <p className="mt-2 max-w-[460px] text-[13.5px] leading-relaxed text-[var(--on-surface-variant)]">
                目标目录{" "}
                <span className="font-mono text-[12.5px] text-[var(--on-surface)]">
                  {workspace.path}
                </span>
                。直接输入即可启动新会话。
              </p>

              <div className="mt-6 flex flex-wrap items-center justify-center gap-2.5">
                {WORKSPACE_STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={() => prefillDraft(workspace.key, item.prompt)}
                    className="glass-card glass-card-interactive inline-flex items-center gap-2 rounded-full px-4 py-2 text-[13px] text-[var(--on-surface)]/88"
                  >
                    <span
                      className="h-2 w-2 rounded-full"
                      style={{ backgroundColor: getWorkerMeta(workspace.worker).color }}
                    />
                    {item.label}
                  </button>
                ))}
              </div>
              <p className="mt-3 text-[12px] text-[var(--on-surface-muted)]">
                点击示例仅填入输入框，确认目标后再发送
              </p>
            </div>
          ) : messages.length === 0 && !priorHistory.length && !activeTask ? (
            <div className="flex min-h-[48vh] flex-col items-center justify-center text-center">
              <BotAvatar kind="chaobot" size="lg" className="mb-4" />
              <h1 className="text-[28px] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                今天想做什么？
              </h1>
              <p className="mt-2 max-w-[460px] text-[14px] leading-relaxed text-[var(--on-surface-variant)]">
                一句话交代任务，或直接追问当前进展。
              </p>

              <div className="mt-7 flex flex-wrap items-center justify-center gap-2.5">
                {STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={() => prefillDraft("chaobot", item.prompt)}
                    className="glass-card glass-card-interactive inline-flex items-center gap-2 rounded-full px-4 py-2 text-[13.5px] text-[var(--on-surface)]/88"
                  >
                    <span
                      className="h-2 w-2 rounded-full"
                      style={{ backgroundColor: getWorkerMeta("dsh").color }}
                    />
                    {item.label}
                  </button>
                ))}
              </div>
              <p className="mt-3 text-[12px] text-[var(--on-surface-muted)]">
                点击示例仅填入输入框，确认目标后再发送
              </p>
            </div>
          ) : (
            <div className="flex flex-col gap-6">
              {activeTask && isWaitingDshApproval && (
                <div
                  id="dsh-approval-banner"
                  role="status"
                  className="approval-card-surface rounded-[18px] p-4"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2 text-[13.5px] font-medium text-[var(--amber)]">
                      <ShieldAlert className="h-4 w-4 shrink-0" />
                      <span>等待 DSH 桌面端处理审批</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleRefreshState()}
                      className="inline-flex items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[12px] text-[var(--amber)] hover:opacity-90"
                    >
                      <RefreshCw className="h-3 w-3" />
                      刷新状态
                    </button>
                  </div>
                  <p className="mt-1.5 text-[13px] text-[var(--on-surface)]/85">
                    {activeTask.lastOutputPreview || "请在 DSH 桌面端处理审批"}。企微回复和此处输入均不会替代授权。
                  </p>
                </div>
              )}

              {activeTask && isWaitingInput && (
                <div
                  id="dsh-question-banner"
                  role="status"
                  className="rounded-[18px] border border-[var(--amber-border)] bg-[var(--amber-bg)] p-4"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2 text-[13.5px] font-medium text-[var(--amber)]">
                      <MessageCircleQuestion className="h-4 w-4 shrink-0" />
                      <span>等你回答</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleRefreshState()}
                      className="inline-flex items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[12px] text-[var(--amber)] hover:opacity-90"
                    >
                      <RefreshCw className="h-3 w-3" />
                      刷新状态
                    </button>
                  </div>
                  <p className="mt-1.5 text-[13px] text-[var(--on-surface)]/85">
                    普通问题可在企微原聊天或 DSH 桌面端回答，回答后原任务将继续执行。
                  </p>
                </div>
              )}

              {activeTask && activeTaskApproval && !activeTaskInlineApprovalAlreadyRendered && (
                <div>
                  <ApprovalCard
                    approval={activeTaskApproval}
                    connectionMode={connectionMode}
                    onDecide={decideApproval}
                  />
                </div>
              )}

              {activeTask && activeTask.status === "completed" && (activeTask.diffSummary || (activeTask.outputFiles?.length ?? 0) > 0) && (
                <div className="glass-card rounded-[16px] px-4 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-[12px] font-medium text-[var(--emerald)]">交付摘要</p>
                      <p className="mt-0.5 text-[13.5px] text-[var(--on-surface)]">
                        {activeTask.lastOutputPreview || activeTask.diffSummary}
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {activeTask.diffPatch && (
                        <button
                          type="button"
                          onClick={() => setWorkerSubView("diff")}
                          className="inline-flex items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[12px] text-[var(--on-surface-variant)] hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                        >
                          <FileCode2 className="h-3 w-3" />
                          查看变更
                        </button>
                      )}
                      {activeTask.terminalTail && activeTask.terminalTail.length > 0 && (
                        <button
                          type="button"
                          onClick={() => setWorkerSubView("terminal")}
                          className="inline-flex items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[12px] text-[var(--on-surface-variant)] hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                        >
                          <Terminal className="h-3 w-3" />
                          查看终端
                        </button>
                      )}
                    </div>
                  </div>
                  {activeTask.outputFiles && activeTask.outputFiles.length > 0 && (
                    <div className="mt-2.5 flex flex-wrap gap-1.5 border-t border-[var(--hairline)] pt-2">
                      {activeTask.outputFiles.map((file) => (
                        <span
                          key={file}
                          className="inline-flex items-center gap-1 rounded-lg border border-[var(--hairline)] bg-[var(--surface-dim)] px-2 py-0.5 font-mono text-[11.5px] text-[var(--on-surface)]"
                        >
                          <FileText className="h-3 w-3 text-[var(--accent)]" />
                          {file}
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {messages.length === 0 && !priorHistory.length && activeTask && (
                <div className="glass-card rounded-[20px] p-6 text-center">
                  <p className="text-[14px] font-medium text-[var(--on-surface)]">{activeTask.title}</p>
                  <p className="mt-2 text-[13px] text-[var(--on-surface-variant)]">
                    {activeTask.lastOutputPreview || activeTask.lastPrompt || "暂无对话消息，在下方继续提问即可。"}
                  </p>
                </div>
              )}

              {priorHistory.length > 0 && <HistoryMessages messages={priorHistory} />}

              {messages.map((msg) => {
                if (msg.role === "system" && msg.errorCard) {
                  return (
                    <ErrorCard
                      key={msg.id}
                      data={msg.errorCard}
                      onFix={(tab) => openSettings(tab, false)}
                    />
                  );
                }

                if (msg.role === "user") {
                  return (
                    <div key={msg.id} className="flex flex-col items-end">
                      <div className="max-w-[82%] whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[18px] border border-[var(--hairline)] bg-[var(--surface-bubble-user)] px-4 py-2.5 text-[14.5px] leading-[1.58] text-[var(--on-surface)] shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]">
                        {msg.content}
                      </div>
                      <div className="mt-1.5 flex items-center gap-2 px-1 text-[11.5px] text-[var(--on-surface-muted)]">
                        {msg.source === "wecom" && (
                          <span className="inline-flex items-center gap-1 text-[var(--emerald)]/80">
                            <Smartphone className="h-3 w-3" />
                            来自手机企微
                          </span>
                        )}
                        <span className="tnum">{formatClockTime(msg.createdAt)}</span>
                      </div>
                    </div>
                  );
                }

                const linkedTask = msg.dispatchTaskId ? taskMap.get(msg.dispatchTaskId) : undefined;
                const linkedApproval = msg.approvalId ? approvals[msg.approvalId] : undefined;
                const parsed = splitThinkingContent(msg.content, msg.thinking);

                return (
                  <div key={msg.id} className="flex items-start gap-3.5">
                    <BotAvatar
                      kind={activeTask ? activeTask.worker : "chaobot"}
                      size="sm"
                      className="mt-0.5"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="mb-1.5 flex items-center gap-2">
                        <span className="text-[13px] font-medium text-[var(--on-surface)]/90">
                          {activeTask ? getWorkerMeta(activeTask.worker).name : "ChaoBot"}
                        </span>
                        <span className="tnum text-[11.5px] text-[var(--on-surface-muted)]">
                          {formatClockTime(msg.createdAt)}
                        </span>
                      </div>

                      {(parsed.content || msg.streaming) && (
                        <MessageProse content={parsed.content} streaming={msg.streaming} />
                      )}

                      {linkedTask && (
                        <TaskDispatchCard
                          task={linkedTask}
                          hasLocalApproval={pendingApprovalsByTask.has(linkedTask.id)}
                          onDrillIn={selectSession}
                        />
                      )}

                      {linkedApproval && (
                        <ApprovalCard
                          approval={linkedApproval}
                          connectionMode={connectionMode}
                          onDecide={decideApproval}
                          onJumpSession={activeTask ? undefined : selectSession}
                        />
                      )}

                      {(parsed.thinking || (msg.steps && msg.steps.length > 0)) && (
                        <div className="mt-2.5 flex flex-col gap-1.5">
                          {msg.steps && msg.steps.length > 0 && <StepsDisclosure steps={msg.steps} />}
                          {parsed.thinking && <ThinkingDisclosure thinking={parsed.thinking} />}
                        </div>
                      )}

                      {parsed.content && !msg.streaming && (
                        <button
                          type="button"
                          title="复制回复"
                          aria-label="复制回复"
                          onClick={async () => {
                            await navigator.clipboard.writeText(parsed.content);
                            setCopied(msg.id);
                            window.setTimeout(
                              () => setCopied((id) => (id === msg.id ? undefined : id)),
                              1500
                            );
                          }}
                          className="mt-1 -ml-1.5 rounded-lg p-1.5 text-[var(--on-surface-muted)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
                        >
                          {copied === msg.id ? <Check size={14} /> : <Copy size={14} />}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
              <div ref={bottomRef} />
            </div>
          )}
        </div>
      </div>

      {showJumpBottom && (
        <button
          type="button"
          onClick={() => {
            pinnedToBottomRef.current = true;
            setShowJumpBottom(false);
            bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
          }}
          className="glass-surface absolute right-6 bottom-4 z-20 inline-flex items-center gap-1.5 rounded-full px-3 py-1.5 text-[12px] text-[var(--on-surface)] shadow-md hover:bg-[var(--surface-active)]"
        >
          <ArrowDown className="h-3.5 w-3.5" />
          回到底部
        </button>
      )}
    </div>
  );
}

function IconActionButton({
  title,
  onClick,
  icon,
}: {
  title: string;
  onClick: () => void;
  icon: React.ReactNode;
}) {
  return (
    <button
      type="button"
      title={title}
      aria-label={title}
      onClick={onClick}
      className="flex h-8 w-8 items-center justify-center rounded-xl border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
    >
      {icon}
    </button>
  );
}
