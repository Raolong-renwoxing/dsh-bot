import { useEffect, useId, useMemo, useRef, useState } from "react";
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
import { useChatHistory, useTaskDiff } from "./useChatHistory";
import { ApprovalCard } from "@/components/chat/ApprovalCard";
import { ErrorCard } from "@/components/chat/ErrorCard";
import { MessageProse } from "@/components/chat/MessageProse";
import { StepsDisclosure } from "@/components/chat/StepsDisclosure";
import { TaskDispatchCard } from "@/components/chat/TaskDispatchCard";
import { ThinkingDisclosure } from "@/components/chat/ThinkingDisclosure";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { ScrollArea } from "@/components/ui/ScrollArea";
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
  const deferThreshold = Math.max(0, messages.length - 6);
  return (
    <div className="space-y-5">
      {messages.map(({ role, content }, i) => (
        <div
          key={i}
          className={cn(
            role === "user" ? "ml-auto w-fit max-w-[85%]" : "",
            messages.length > 8 && i < deferThreshold && "chat-turn-deferred"
          )}
        >
          <p
            className={cn(
              "mb-1 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]",
              role === "user" && "text-right"
            )}
          >
            {role === "user" ? "你" : role === "assistant" ? "DSH 桌面端" : "系统"}
          </p>
          {role === "user" ? (
            <div className="whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[var(--r-card)] bg-[var(--surface-bubble-user)] px-3.5 py-2.5 text-[length:var(--fs-base)]">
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
    tasks,
    workspaceWorkers,
    messagesBySession,
    historyCursors,
    historyPending,
    pendingApprovals,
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
  const [copied, setCopied] = useState<string>();
  const [showJumpBottom, setShowJumpBottom] = useState(false);
  const [transcriptState, setTranscriptState] = useState<{
    loading: boolean;
    error: string;
    data?: DshTranscriptResponse;
  }>({ loading: false, error: "" });
  const [transcriptReloadKey, setTranscriptReloadKey] = useState(0);

  const moreMenuId = useId();
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const pinnedToBottomRef = useRef(true);
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const morePopoverRef = useRef<HTMLDivElement | null>(null);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers, tasks),
    [activeSessionId, tasks, workspaceWorkers]
  );

  const activeTask: WorkerTask | undefined =
    sessionItem?.kind === "task" ? sessionItem.task : undefined;
  const activeDshSession =
    sessionItem?.kind === "dsh_session" ? sessionItem.dshSession : undefined;
  const activeDshSessionId =
    activeDshSession?.id ?? (activeTask?.worker === "dsh" ? activeTask.nativeSessionId : undefined);

  const isMasterView = activeSessionId === "chaobot";

  const { messages, hasEarlier, status, loadEarlier } = useChatHistory(
    activeSessionId, historyCursors[activeSessionId], messagesBySession[activeSessionId],
    scrollContainerRef, pinnedToBottomRef
  );
  const diff = useTaskDiff(workerSubView === "diff" ? activeTask : undefined);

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
    const stamp = (apr: (typeof approvals)[string]) => {
      const parsed = Date.parse(apr.decidedAt ?? apr.createdAt);
      return Number.isNaN(parsed) ? 0 : parsed;
    };
    for (const apr of Object.values(approvals)) {
      const existing = map.get(apr.taskId);
      if (
        !existing ||
        (apr.status === "pending" && existing.status !== "pending") ||
        ((apr.status === "pending") === (existing.status === "pending") &&
          stamp(apr) > stamp(existing))
      ) {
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
    if (hasEarlier || !activeTask || !history) return [];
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
  }, [history, messages, activeTask, hasEarlier]);

  useEffect(() => {
    setWorkerSubView("transcript");
    morePopoverRef.current?.hidePopover?.();
    pinnedToBottomRef.current = true;
    setShowJumpBottom(false);
  }, [activeSessionId]);

  useEffect(() => {
    if (!activeDshSessionId || hasEarlier || historyPending) {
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
  }, [activeDshSessionId, fetchDshTranscript, transcriptReloadKey, hasEarlier, historyPending]);

  const lastMessage = messages[messages.length - 1];

  useEffect(() => {
    if (!activeDshSession && !isNewSession && pinnedToBottomRef.current) {
      const el = scrollContainerRef.current;
      if (el) {
        el.scrollTop = el.scrollHeight;
      } else {
        bottomRef.current?.scrollIntoView({ behavior: "auto", block: "end" });
      }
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

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (e.deltaY < 0) {
      pinnedToBottomRef.current = false;
    }
  };

  const handleRefreshState = async () => {
    await reconnectDaemon();
    refreshDshSessions();
    if (activeDshSessionId) {
      setTranscriptReloadKey((k) => k + 1);
    }
  };

  if (loading || historyPending) {
    return <ChatSkeleton />;
  }

  const localCommand = activeTask?.attemptId?.startsWith("apr-");
  const canRetryTask =
    activeTask && !localCommand && !activeTask.needsReview && (activeTask.status === "failed" || activeTask.status === "cancelled");
  const canCancelTask =
    activeTask && !localCommand && !activeTaskPendingApproval &&
    (activeTask.status === "running" ||
      activeTask.status === "queued" ||
      activeTask.status === "waiting_input" ||
      activeTask.status === "waiting_approval");
  const isWaitingDshApproval =
    activeTask?.status === "waiting_approval" && !activeTaskPendingApproval;
  const isWaitingInput = activeTask?.status === "waiting_input";
  const trackingDsh = canCancelTask && activeTask?.dshReceipt?.reconciling;
  const proof = activeTask?.dshReceipt?.proof;
  const taskLabel = activeTask?.needsReview
    ? "待核对"
    : trackingDsh && activeTask?.status === "running"
      ? "自动核对中"
      : activeTask && TASK_STATUS_META[activeTask.status].label;
  const taskTone = activeTask?.needsReview
    ? "amber"
    : activeTask
      ? TASK_STATUS_META[activeTask.status].tone
      : undefined;
  const nonDefaultDshPermission =
    activeDshSession?.permissionPreset &&
    !["auto", "default", ""].includes(activeDshSession.permissionPreset.toLowerCase())
      ? activeDshSession.permissionPreset
      : undefined;

  return (
    <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      {!isMasterView && workspace && (
        <div
          className="z-20 mt-[var(--topbar-height)] border-b border-[var(--hairline)] px-[var(--canvas-px)] py-2.5"
          style={{
            background: "var(--surface-glass)",
            backdropFilter: "blur(18px)",
            WebkitBackdropFilter: "blur(18px)",
          }}
        >
          <div className="mx-auto max-w-[min(52rem,100%)]">
            <div className="flex flex-wrap items-center justify-between gap-2.5">
              <div className="flex min-w-0 items-center gap-2.5">
                <button
                  type="button"
                  onClick={() => selectSession("chaobot")}
                  title="返回 ChaoBot 主管家"
                  aria-label="返回 ChaoBot 主管家"
                  className="flex min-h-8 min-w-8 shrink-0 items-center justify-center rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                >
                  <ArrowLeft className="h-4 w-4" />
                </button>
                <BotAvatar kind={workspace.worker} size="sm" />
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5 sm:gap-2">
                    <h2 className="break-words text-[length:var(--fs-base)] font-medium text-[var(--on-surface)]">
                      {sessionItem?.title || `${workspace.displayName} · 新会话`}
                    </h2>
                    <span className="rounded-full bg-[var(--surface-high)] px-2 py-0.5 text-[length:var(--fs-2xs)] font-medium text-[var(--on-surface-variant)]">
                      {workspace.displayName}
                    </span>
                    {activeTask && (
                      <span
                        className={cn(
                          "rounded-full px-2 py-0.5 text-[length:var(--fs-2xs)] font-medium",
                          taskTone === "amber" &&
                            "bg-[var(--amber-bg)] text-[var(--amber)]",
                          taskTone === "emerald" &&
                            "bg-[var(--emerald-bg)] text-[var(--emerald)]",
                          taskTone === "coral" &&
                            "bg-[var(--coral-bg)] text-[var(--coral)]",
                          taskTone === "accent" &&
                            "bg-[var(--accent-bg)] text-[var(--accent)]",
                          taskTone === "muted" &&
                            "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
                        )}
                      >
                        {taskLabel}
                      </span>
                    )}
                    {nonDefaultDshPermission && (
                      <span className="inline-flex items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2 py-0.5 font-mono text-[length:var(--fs-2xs)] font-medium text-[var(--amber)]">
                        <ShieldAlert className="h-3 w-3" />
                        权限：{nonDefaultDshPermission}
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
                    <span className="break-all font-mono">{workspace.path}</span>
                    {activeTask?.branchName && (
                      <span className="inline-flex items-center gap-1 font-mono text-[var(--on-surface-variant)]">
                        <GitBranch className="h-3 w-3 shrink-0" />
                        <span className="break-all">{activeTask.branchName}</span>
                      </span>
                    )}
                  </div>
                </div>
              </div>

              {activeTask && (
                <div className="flex flex-wrap items-center gap-2">
                  <div className="inline-flex flex-wrap items-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] p-0.5 text-[length:var(--fs-xs)]">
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
                          "inline-flex min-h-7 items-center gap-1 rounded-full px-2.5 py-1 font-medium transition-colors",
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
                    {activeTask.status === "paused" && !localCommand && (
                      <button
                        type="button"
                        title="按上次提示词重新执行此任务"
                        onClick={() => void controlTask(activeTask.id, "resume")}
                        className="inline-flex min-h-8 items-center gap-1 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)]"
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
                        title={trackingDsh ? "停止本机核对，远端任务可能继续执行" : "取消任务"}
                        onClick={() => void controlTask(activeTask.id, "cancel")}
                        icon={<XCircle className="h-3.5 w-3.5 text-[var(--coral)]" />}
                      />
                    )}

                    <button
                      type="button"
                      title="更多操作"
                      aria-label="更多操作"
                      popoverTarget={moreMenuId}
                      className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                    >
                      <MoreHorizontal className="h-3.5 w-3.5" />
                    </button>
                    <div
                      id={moreMenuId}
                      ref={morePopoverRef}
                      popover="auto"
                      className="glass-modal chaobot-popover w-44 max-w-[calc(100dvw-2rem)] rounded-[var(--r-md)] text-[length:var(--fs-xs)] shadow-xl"
                    >
                      {activeTask.worktreePath && (
                        <button
                          type="button"
                          onClick={() => {
                            morePopoverRef.current?.hidePopover?.();
                            void controlTask(activeTask.id, "cleanup_worktree");
                          }}
                          className="flex min-h-8 w-full items-center gap-2 rounded-[var(--r-xs)] px-2.5 py-2 text-left text-[var(--on-surface)] hover:bg-[var(--surface-high)]"
                        >
                          <Trash2 className="h-3.5 w-3.5 text-[var(--on-surface-variant)]" />
                          清理隔离 worktree
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={!activeTask.archived && (activeTask.needsReview || Boolean(activeTaskPendingApproval))}
                        onClick={() => {
                          morePopoverRef.current?.hidePopover?.();
                          void controlTask(
                            activeTask.id,
                            activeTask.archived ? "unarchive" : "archive"
                          );
                        }}
                        className="flex min-h-8 w-full items-center gap-2 rounded-[var(--r-xs)] px-2.5 py-2 text-left text-[var(--on-surface)] hover:bg-[var(--surface-high)] disabled:cursor-not-allowed disabled:opacity-45"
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
                  </div>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      <ScrollArea
        ref={scrollContainerRef}
        onScroll={handleScroll}
        onWheel={handleWheel}
        key={`${activeSessionId}-${workerSubView}`}
        showTopShadow={!isMasterView && Boolean(workspace)}
        showBottomShadow
        railOffsetTop={!isMasterView && workspace ? "6px" : "var(--master-top-offset)"}
        className="animate-session-enter"
        viewportClassName={cn(
          "px-[var(--canvas-px)] pb-3",
          !isMasterView && workspace
            ? "pt-4 scroll-pt-4"
            : "pt-[var(--master-top-offset)] scroll-pt-[var(--master-top-offset)]"
        )}
      >
        <div className="chaobot-chat-stream mx-auto w-full max-w-[min(50rem,100%)]">
          {!isMasterView && !workspace ? (
            <div className="flex min-h-[42dvh] flex-col items-center justify-center text-center">
              <BotAvatar kind="dsh" size="lg" className="mb-4" />
              <h2 className="text-[length:var(--fs-lg)] font-medium text-[var(--on-surface)]">
                未找到对应的工作区会话
              </h2>
              <p className="mt-2 max-w-[28rem] text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
                该会话可能已结束或 DSH 桌面端桥接已断开。
              </p>
              <button
                type="button"
                onClick={() => selectSession("chaobot")}
                className="glass-card glass-card-interactive mt-5 inline-flex min-h-9 items-center gap-2 rounded-full px-4 py-2 text-[length:var(--fs-sm)] text-[var(--on-surface)]"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                返回 ChaoBot 主管家
              </button>
            </div>
          ) : activeTask && workerSubView === "diff" ? (
            <div className="glass-card rounded-[var(--r-card)] p-4 sm:p-5">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--hairline)] pb-3">
                <div className="min-w-0">
                  <h3 className="text-[length:var(--fs-base)] font-medium text-[var(--on-surface)]">
                    工作区代码变更摘要
                  </h3>
                  <p className="mt-0.5 break-all font-mono text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                    {activeTask.diffSummary ?? "当前暂无代码文件变更"}
                  </p>
                </div>
                <span
                  className={cn(
                    "rounded-full px-2.5 py-1 font-mono text-[length:var(--fs-2xs)] font-medium",
                    taskTone === "amber" &&
                      "bg-[var(--amber-bg)] text-[var(--amber)]",
                    taskTone === "emerald" &&
                      "bg-[var(--emerald-bg)] text-[var(--emerald)]",
                    taskTone === "coral" &&
                      "bg-[var(--coral-bg)] text-[var(--coral)]",
                    taskTone === "accent" &&
                      "bg-[var(--accent-bg)] text-[var(--accent)]",
                    taskTone === "muted" &&
                      "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
                  )}
                >
                  {taskLabel}
                </span>
              </div>

              {diff.loading ? (
                <p role="status">正在读取变更…</p>
              ) : diff.failed ? (
                <button type="button" onClick={diff.retry}>未能读取当前版本的变更，点击重试</button>
              ) : diff.text ? (
                <pre className="overflow-x-auto rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-code)] p-3.5 font-mono text-[length:var(--fs-xs)] leading-[1.65] whitespace-pre-wrap break-words">
                  {diff.text.split("\n").map((line, i) => (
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
                <p className="py-10 text-center text-[length:var(--fs-sm)] text-[var(--on-surface-muted)]">
                  该任务为只读分析或尚未生成 diff 补丁。
                </p>
              )}
            </div>
          ) : activeTask && workerSubView === "terminal" ? (
            <div className="glass-card rounded-[var(--r-card)] p-4 sm:p-5">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--hairline)] pb-3">
                <div className="flex min-w-0 items-center gap-2">
                  <StatusDot variant={activeTask.status === "running" ? "running" : "online"} />
                  <span className="break-all font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)]/82">
                    native_session: {activeTask.nativeSessionId ?? "pending"}
                  </span>
                </div>
                <span className="font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
                  只读输出日志
                </span>
              </div>
              <pre className="overflow-x-auto rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-code)] p-3.5 font-mono text-[length:var(--fs-xs)] leading-[1.7] text-[var(--on-surface)]/80">
                {(activeTask.terminalTail ?? ["等待本机输出…"]).join("\n")}
              </pre>
            </div>
          ) : activeDshSession ? (
            <div>
              <div className="mb-3 flex flex-wrap items-center justify-end gap-2">
                {activeDshSession.active && (
                  <span className="mr-auto flex items-center gap-2 text-[length:var(--fs-xs)]">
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
                <div className="flex items-center justify-center gap-2 py-12 text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
                  <Loader2 className="h-4 w-4 animate-spin text-[var(--accent)]" />
                  正在读取 DSH 会话记录…
                </div>
              ) : transcriptState.error ? (
                <div className="flex flex-col items-center gap-3 py-10 text-center">
                  <p className="text-[length:var(--fs-sm)] text-[var(--amber)]">{transcriptState.error}</p>
                  <button
                    type="button"
                    onClick={() => setTranscriptReloadKey((k) => k + 1)}
                    className="inline-flex min-h-8 items-center gap-1.5 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-3.5 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface)] hover:bg-[var(--surface-active)]"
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
            <div className="flex min-h-[42dvh] flex-col items-center justify-center text-center">
              <BotAvatar kind={workspace.worker} size="lg" className="mb-4" />
              <h1 className="text-[length:var(--fs-xl)] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                在 {workspace.displayName} 开始新会话
              </h1>
              <p className="mt-2 max-w-[30rem] text-[length:var(--fs-sm)] leading-relaxed text-[var(--on-surface-variant)]">
                目标目录{" "}
                <span className="break-all font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)]">
                  {workspace.path}
                </span>
                。直接输入即可启动新会话。
              </p>

              <div className="mt-6 flex flex-wrap items-center justify-center gap-2">
                {WORKSPACE_STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={() => prefillDraft(workspace.key, item.prompt)}
                    className="glass-card glass-card-interactive inline-flex min-h-9 items-center gap-2 rounded-full px-3.5 py-1.5 text-[length:var(--fs-sm)] text-[var(--on-surface)]/88"
                  >
                    <span
                      className="h-2 w-2 shrink-0 rounded-full"
                      style={{ backgroundColor: getWorkerMeta(workspace.worker).color }}
                    />
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
              <p className="mt-3 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                点击示例仅填入输入框，确认目标后再发送
              </p>
            </div>
          ) : messages.length === 0 && !priorHistory.length && !activeTask ? (
            <div className="flex min-h-[44dvh] flex-col items-center justify-center text-center">
              <h1 className="text-[length:var(--fs-2xl)] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                今天想做什么？
              </h1>
              <p className="mt-2 max-w-[30rem] text-[length:var(--fs-base)] leading-relaxed text-[var(--on-surface-variant)]">
                一句话交代任务，或直接追问当前进展。
              </p>

              <div className="mt-6 flex flex-wrap items-center justify-center gap-2">
                {STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={() => prefillDraft("chaobot", item.prompt)}
                    className="glass-card glass-card-interactive inline-flex min-h-9 items-center gap-2 rounded-full px-3.5 py-1.5 text-[length:var(--fs-sm)] text-[var(--on-surface)]/88"
                  >
                    <span
                      className="h-2 w-2 shrink-0 rounded-full"
                      style={{ backgroundColor: getWorkerMeta("dsh").color }}
                    />
                    <span>{item.label}</span>
                  </button>
                ))}
              </div>
              <p className="mt-3 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                点击示例仅填入输入框，确认目标后再发送
              </p>
            </div>
          ) : (
            <div className="flex flex-col gap-5 sm:gap-6">
              {activeTask && trackingDsh && activeTask.status === "running" && (
                <div role="status" className="rounded-[var(--r-card)] bg-[var(--surface-dim)] p-3 text-[length:var(--fs-sm)]">
                  {activeTask.lastOutputPreview}
                  <p className="mt-1 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                    自动核对期间不会重发指令。停止核对只会停止本机跟踪。
                  </p>
                </div>
              )}
              {proof && (
                <p className="text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                  DSH 已核对第 {proof.firstTurn === proof.finalTurn ? proof.firstTurn : `${proof.firstTurn}–${proof.finalTurn}`} 轮
                  {" · "}工具回执 {proof.toolResults} 条 · 日志序号 {proof.requestSeq}–{proof.endSeq}
                </p>
              )}
              {activeTask?.needsReview && (
                <div role="status" className="approval-card-surface rounded-[var(--r-approval)] p-4 text-[length:var(--fs-sm)]">
                  <strong className="text-[var(--amber)]">执行结果待核对</strong>
                  <p className="my-2 break-all">
                    请先核对原会话 {activeTask.nativeSessionId} 和工作区 {activeTask.workingDir} 的实际变更。
                    确认后可手动指定后续步骤，不会自动重试。
                  </p>
                  <button
                    type="button"
                    className="rounded-[var(--r-sm)] border border-[var(--amber-border)] px-3 py-1 text-[var(--amber)]"
                    onClick={() => void controlTask(activeTask.id, "acknowledge")}
                  >
                    已核对，解除暂停
                  </button>
                </div>
              )}
              {activeTask && isWaitingDshApproval && (
                <div
                  id="dsh-approval-banner"
                  role="status"
                  className="approval-card-surface rounded-[var(--r-approval)] p-4"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2 text-[length:var(--fs-sm)] font-medium text-[var(--amber)]">
                      <ShieldAlert className="h-4 w-4 shrink-0" />
                      <span>等待 DSH 桌面端处理审批</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleRefreshState()}
                      className="inline-flex min-h-7 items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--amber)] hover:opacity-90"
                    >
                      <RefreshCw className="h-3 w-3" />
                      刷新状态
                    </button>
                  </div>
                  <p className="mt-1.5 text-[length:var(--fs-sm)] text-[var(--on-surface)]/85">
                    {activeTask.lastOutputPreview || "请在 DSH 桌面端处理审批"}。企微回复和此处输入均不会替代授权。
                  </p>
                </div>
              )}

              {activeTask && isWaitingInput && (
                <div
                  id="dsh-question-banner"
                  role="status"
                  className="rounded-[var(--r-approval)] border border-[var(--amber-border)] bg-[var(--amber-bg)] p-4"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2 text-[length:var(--fs-sm)] font-medium text-[var(--amber)]">
                      <MessageCircleQuestion className="h-4 w-4 shrink-0" />
                      <span>等你回答</span>
                    </div>
                    <button
                      type="button"
                      onClick={() => void handleRefreshState()}
                      className="inline-flex min-h-7 items-center gap-1 rounded-full border border-[var(--amber-border)] bg-[var(--surface-input)] px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--amber)] hover:opacity-90"
                    >
                      <RefreshCw className="h-3 w-3" />
                      刷新状态
                    </button>
                  </div>
                  <p className="mt-1.5 text-[length:var(--fs-sm)] text-[var(--on-surface)]/85">
                    {trackingDsh
                      ? "原连接已结束，请在 DSH 桌面端回答。ChaoBot 将继续核对原任务。"
                      : "普通问题可在企微原聊天或 DSH 桌面端回答，回答后原任务将继续执行。"}
                  </p>
                </div>
              )}

              {activeTask && activeTaskApproval && !activeTaskInlineApprovalAlreadyRendered && (
                <div>
                  <ApprovalCard
                    key={activeTaskApproval.id}
                    approval={activeTaskApproval}
                    connectionMode={connectionMode}
                    onDecide={decideApproval}
                  />
                </div>
              )}

              {activeTask && activeTask.status === "completed" && (activeTask.diffSummary || (activeTask.outputFiles?.length ?? 0) > 0) && (
                <div className="glass-card rounded-[var(--r-card)] px-4 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="min-w-0">
                      <p className="text-[length:var(--fs-xs)] font-medium text-[var(--emerald)]">交付摘要</p>
                      <p className="mt-0.5 text-[length:var(--fs-sm)] text-[var(--on-surface)]">
                        {activeTask.lastOutputPreview || activeTask.diffSummary}
                      </p>
                    </div>
                    <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                      {(activeTask.diffPatch || activeTask.diffDeferred) && (
                        <button
                          type="button"
                          onClick={() => setWorkerSubView("diff")}
                          className="inline-flex min-h-7 items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                        >
                          <FileCode2 className="h-3 w-3" />
                          查看变更
                        </button>
                      )}
                      {activeTask.terminalTail && activeTask.terminalTail.length > 0 && (
                        <button
                          type="button"
                          onClick={() => setWorkerSubView("terminal")}
                          className="inline-flex min-h-7 items-center gap-1 rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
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
                          className="inline-flex items-center gap-1 rounded-[var(--r-xs)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-2 py-0.5 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface)]"
                        >
                          <FileText className="h-3 w-3 shrink-0 text-[var(--accent)]" />
                          <span className="break-all">{file}</span>
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {messages.length === 0 && !priorHistory.length && activeTask && (
                <div className="glass-card rounded-[var(--r-card)] p-5 text-center">
                  <p className="text-[length:var(--fs-base)] font-medium text-[var(--on-surface)]">
                    {activeTask.title}
                  </p>
                  <p className="mt-2 text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
                    {activeTask.lastOutputPreview || activeTask.lastPrompt || "暂无对话消息，在下方继续提问即可。"}
                  </p>
                </div>
              )}

              {hasEarlier && (
                <button
                  type="button"
                  disabled={status === "loading"}
                  className="mx-auto block py-2 text-sm text-[var(--accent)]"
                  onClick={status === "stale" ? reconnectDaemon : loadEarlier}
                >
                  {status === "loading" ? "正在加载…" : status === "retry" ? "加载失败，点击重试"
                    : status === "stale" ? "历史已变化，点击刷新会话" : "加载更早的消息"}
                </button>
              )}
              {hasEarlier && isMasterView && pendingApprovals
                .filter((approval) => !messages.some((message) => message.approvalId === approval.id))
                .map((approval) => (
                  <ApprovalCard key={approval.id} approval={approval} connectionMode={connectionMode}
                    onDecide={decideApproval} onJumpSession={selectSession} />
                ))}
              {priorHistory.length > 0 && <HistoryMessages messages={priorHistory} />}

              {messages.map((msg, msgIndex) => {
                const deferTurn = messages.length > 8 && msgIndex < messages.length - 6;
                if (msg.role === "system" && msg.errorCard) {
                  return (
                    <div key={msg.id} className={deferTurn ? "chat-turn-deferred" : undefined}>
                      <ErrorCard
                        data={msg.errorCard}
                        onFix={(tab) => openSettings(tab, false)}
                      />
                    </div>
                  );
                }

                if (msg.role === "user") {
                  return (
                    <div
                      key={msg.id}
                      className={cn("flex flex-col items-end", deferTurn && "chat-turn-deferred")}
                    >
                      <div className="max-w-[88%] whitespace-pre-wrap [overflow-wrap:anywhere] rounded-[var(--r-card)] border border-[var(--hairline)] bg-[var(--surface-bubble-user)] px-3.5 py-2.5 text-[length:var(--fs-base)] leading-[1.58] text-[var(--on-surface)] shadow-[inset_0_1px_0_rgba(255,255,255,0.08)] sm:max-w-[82%]">
                        {msg.content}
                      </div>
                      <div className="mt-1.5 flex items-center gap-2 px-1 text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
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
                  <div
                    key={msg.id}
                    className={cn("flex items-start gap-2.5 sm:gap-3.5", deferTurn && "chat-turn-deferred")}
                  >
                    <BotAvatar
                      kind={activeTask ? activeTask.worker : "chaobot"}
                      size="sm"
                      className="mt-0.5"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="mb-1.5 flex flex-wrap items-center gap-2">
                        <span className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]/90">
                          {activeTask ? getWorkerMeta(activeTask.worker).name : "ChaoBot"}
                        </span>
                        <span className="tnum text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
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
                          className="mt-1 -ml-1.5 inline-flex min-h-7 min-w-7 items-center justify-center rounded-[var(--r-xs)] p-1.5 text-[var(--on-surface-muted)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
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
      </ScrollArea>

      {showJumpBottom && (
        <button
          type="button"
          onClick={() => {
            pinnedToBottomRef.current = true;
            setShowJumpBottom(false);
            scrollContainerRef.current?.scrollTo({
              top: scrollContainerRef.current.scrollHeight,
              behavior: "smooth",
            });
          }}
          className="glass-surface absolute right-[calc(var(--canvas-px)+0.5rem)] bottom-4 z-20 inline-flex min-h-8 items-center gap-1.5 rounded-full px-3 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface)] shadow-md hover:bg-[var(--surface-active)]"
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
      className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
    >
      {icon}
    </button>
  );
}
