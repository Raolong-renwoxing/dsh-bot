import { useEffect, useMemo, useRef, useState } from "react";
import {
  Archive,
  ArchiveRestore,
  ArrowLeft,
  Check,
  Copy,
  FileCode2,
  GitBranch,
  Loader2,
  MessageSquare,
  Pause,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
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
import { StatusDot, type DotVariant } from "@/components/ui/StatusDot";
import { cn, formatClockTime, getWorkerMeta, splitThinkingContent, TASK_STATUS_META } from "@/lib/utils";
import { resolveWorkspaceContext, type WorkspaceSessionItem } from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { DshTranscriptResponse, WorkerTask } from "@/types/chaobot";

type WorkerSubView = "transcript" | "diff" | "terminal";

const STARTER_PROMPTS = [
  {
    label: "查看 DSH 当前运行的会话",
    prompt: "我的 dsh 当前有哪些运行的会话",
    forceDispatch: false,
  },
  {
    label: "让 DSH 补全缓存层单测",
    prompt: "让 DSH 帮我给缓存模块补齐边界单元测试，确认全部通过后汇报结果",
    forceDispatch: true,
  },
  {
    label: "让 DSH 分析昨晚 502 日志",
    prompt: "让 DSH 聚合昨晚的网关 502 报错并给出根因与修复建议",
    forceDispatch: true,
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

function sessionItemToDot(item: WorkspaceSessionItem): DotVariant {
  if (item.kind === "dsh_session") {
    return item.active ? "running" : "muted";
  }
  switch (item.status) {
    case "running":
    case "queued":
      return "running";
    case "waiting_approval":
      return "approval";
    case "failed":
      return "error";
    case "completed":
      return "online";
    default:
      return "muted";
  }
}

export function ChatCanvas() {
  const {
    loading,
    config,
    activeSessionId,
    selectSession,
    tasks,
    workspaceWorkers,
    messagesBySession,
    approvals,
    decideApproval,
    controlTask,
    sendMessage,
    dispatchQuickTask,
    fetchDshTranscript,
    openSettings,
  } = useChaoBot();

  const [workerSubView, setWorkerSubView] = useState<WorkerSubView>("transcript");
  const [copied, setCopied] = useState<string>();
  const [transcriptState, setTranscriptState] = useState<{
    loading: boolean;
    error: string;
    data?: DshTranscriptResponse;
  }>({ loading: false, error: "" });
  const [transcriptReloadKey, setTranscriptReloadKey] = useState(0);
  const bottomRef = useRef<HTMLDivElement | null>(null);

  const { workspace, sessionItem, isNewSession } = useMemo(
    () => resolveWorkspaceContext(activeSessionId, workspaceWorkers),
    [activeSessionId, workspaceWorkers]
  );

  const activeTask: WorkerTask | undefined =
    sessionItem?.kind === "task" ? sessionItem.task : undefined;
  const activeDshSession =
    sessionItem?.kind === "dsh_session" ? sessionItem.dshSession : undefined;
  const activeDshSessionId = activeDshSession?.id;

  const isMasterView = activeSessionId === "chaobot";

  const messages = useMemo(
    () => messagesBySession[activeSessionId] ?? [],
    [activeSessionId, messagesBySession]
  );

  const taskMap = useMemo(() => {
    const map = new Map<string, WorkerTask>();
    for (const t of tasks) map.set(t.id, t);
    return map;
  }, [tasks]);

  const switcherSessions = useMemo<WorkspaceSessionItem[]>(() => {
    if (!workspace) return [];
    if (
      sessionItem &&
      sessionItem.kind === "task" &&
      sessionItem.task.archived &&
      !workspace.sessions.some((s) => s.id === sessionItem.id)
    ) {
      return [sessionItem, ...workspace.sessions];
    }
    return workspace.sessions;
  }, [sessionItem, workspace]);

  useEffect(() => {
    setWorkerSubView("transcript");
  }, [activeSessionId]);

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
    if (!activeDshSession && !isNewSession) {
      bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
    }
  }, [
    activeDshSession,
    activeSessionId,
    isNewSession,
    lastMessage?.content.length,
    lastMessage?.dispatchTaskId,
    messages.length,
  ]);

  if (loading) {
    return <ChatSkeleton />;
  }

  return (
    <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Workspace Worker Header + Multi-Session Switcher */}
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
                <BotAvatar kind="dsh" size="sm" />
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <h2 className="truncate text-[14.5px] font-medium text-[var(--on-surface)]">
                      {workspace.name}
                    </h2>
                    <span className="rounded-full bg-[var(--surface-high)] px-2 py-0.5 text-[11px] font-medium text-[var(--on-surface-variant)]">
                      工作区
                    </span>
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

              <div className="flex flex-wrap items-center gap-2">
                <button
                  id="workspace-new-session-btn"
                  type="button"
                  onClick={() => selectSession(workspace.key)}
                  className={cn(
                    "inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[12px] font-medium transition-colors",
                    isNewSession
                      ? "border-[var(--accent)]/60 bg-[var(--accent-bg)] text-[var(--accent)]"
                      : "border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface)]/84 hover:bg-[var(--surface-active)]"
                  )}
                >
                  <Plus className="h-3.5 w-3.5" />
                  新建会话
                </button>

                {activeTask && (
                  <>
                    <div className="inline-flex items-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] p-0.5 text-[12px]">
                      {(
                        [
                          { id: "transcript", label: "对话流", icon: MessageSquare },
                          { id: "diff", label: "变更 Diff", icon: FileCode2 },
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
                      {activeTask.status === "running" ? (
                        <IconActionButton
                          title="暂停任务"
                          onClick={() => void controlTask(activeTask.id, "pause")}
                          icon={<Pause className="h-3.5 w-3.5" />}
                        />
                      ) : activeTask.status === "paused" ? (
                        <IconActionButton
                          title="恢复任务"
                          onClick={() => void controlTask(activeTask.id, "resume")}
                          icon={<Play className="h-3.5 w-3.5" />}
                        />
                      ) : null}

                      <IconActionButton
                        title="重试任务"
                        onClick={() => void controlTask(activeTask.id, "retry")}
                        icon={<RotateCcw className="h-3.5 w-3.5" />}
                      />

                      {activeTask.status === "running" && (
                        <IconActionButton
                          title="取消任务"
                          onClick={() => void controlTask(activeTask.id, "cancel")}
                          icon={<XCircle className="h-3.5 w-3.5 text-[var(--coral)]" />}
                        />
                      )}

                      {activeTask.worktreePath && (
                        <IconActionButton
                          title="清理隔离 worktree"
                          onClick={() => void controlTask(activeTask.id, "cleanup_worktree")}
                          icon={<Trash2 className="h-3.5 w-3.5" />}
                        />
                      )}

                      <IconActionButton
                        title={activeTask.archived ? "移回活跃会话" : "归档会话"}
                        onClick={() =>
                          void controlTask(
                            activeTask.id,
                            activeTask.archived ? "unarchive" : "archive"
                          )
                        }
                        icon={
                          activeTask.archived ? (
                            <ArchiveRestore className="h-3.5 w-3.5" />
                          ) : (
                            <Archive className="h-3.5 w-3.5" />
                          )
                        }
                      />
                    </div>
                  </>
                )}
              </div>
            </div>

            {/* Horizontal Session Switcher */}
            {(switcherSessions.length > 0 || isNewSession) && (
              <div
                className="mt-2.5 flex items-center gap-1.5 overflow-x-auto pb-0.5"
                role="tablist"
                aria-label="工作区会话切换"
              >
                {switcherSessions.map((item) => {
                  const selected = activeSessionId === item.id;
                  const badge = item.kind === "dsh_session" ? "DSH" : item.id;
                  return (
                    <button
                      key={item.id}
                      id={`workspace-tab-${item.id.replace(/[^a-zA-Z0-9_-]/g, "-")}`}
                      role="tab"
                      aria-selected={selected}
                      type="button"
                      title={item.title}
                      onClick={() => selectSession(item.id)}
                      className={cn(
                        "inline-flex max-w-[260px] shrink-0 items-center gap-2 rounded-full border px-3 py-1 text-[12px] transition-colors",
                        selected
                          ? "border-[var(--hairline-strong)] bg-[var(--surface-active)] text-[var(--on-surface)] shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]"
                          : "border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
                      )}
                    >
                      <StatusDot variant={sessionItemToDot(item)} />
                      <span className="truncate">{item.title}</span>
                      <span
                        className={cn(
                          "shrink-0 rounded px-1.5 py-[1px] font-mono text-[10.5px]",
                          item.kind === "dsh_session"
                            ? "bg-[var(--bot-dsh-bg)] text-[var(--bot-dsh)]"
                            : "bg-[var(--surface-high)] text-[var(--on-surface-muted)]"
                        )}
                      >
                        {badge}
                      </span>
                    </button>
                  );
                })}
                {isNewSession && (
                  <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full border border-[var(--accent)]/50 bg-[var(--accent-bg)] px-3 py-1 text-[12px] font-medium text-[var(--accent)]">
                    <Plus className="h-3 w-3" />
                    新会话
                  </span>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {/* Main Scrollable Stream */}
      <div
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
                  只读实时输出流
                </span>
              </div>
              <pre className="overflow-x-auto rounded-[14px] border border-[var(--hairline)] bg-[var(--surface-code)] p-4 font-mono text-[12.5px] leading-[1.7] text-[var(--on-surface)]/80">
                {(activeTask.terminalTail ?? ["等待本机 CLI 输出…"]).join("\n")}
              </pre>
            </div>
          ) : activeDshSession ? (
            /* Live DSH Native Session Transcript View */
            <div className="glass-card rounded-[20px] p-5">
              <div className="mb-4 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--hairline)] pb-3">
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <StatusDot variant={activeDshSession.active ? "running" : "muted"} />
                    <h3 className="truncate text-[15px] font-medium text-[var(--on-surface)]">
                      {activeDshSession.title}
                    </h3>
                    <span className="shrink-0 rounded bg-[var(--bot-dsh-bg)] px-1.5 py-0.5 font-mono text-[10.5px] font-medium text-[var(--bot-dsh)]">
                      DSH
                    </span>
                  </div>
                  <p className="mt-1 truncate font-mono text-[11.5px] text-[var(--on-surface-muted)]">
                    {activeDshSession.id}
                    {activeDshSession.cwd ? ` · ${activeDshSession.cwd}` : ""}
                  </p>
                </div>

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
              ) : (
                <MessageProse
                  content={
                    transcriptState.data?.transcript?.trim() ||
                    "这段 DSH 历史中暂无可显示的文字消息。"
                  }
                />
              )}

              <p className="mt-5 border-t border-[var(--hairline)] pt-3 text-[12px] text-[var(--on-surface-muted)]">
                在下方输入消息将续接此 DSH 会话，并纳入当前工作区的受管任务记录。
              </p>
            </div>
          ) : isNewSession && workspace ? (
            /* Empty state for starting a new DSH session in this workspace */
            <div className="flex min-h-[44vh] flex-col items-center justify-center text-center">
              <BotAvatar kind="dsh" size="lg" className="mb-4" />
              <h1 className="text-[24px] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                在 {workspace.name} 开始新会话
              </h1>
              <p className="mt-2 max-w-[460px] text-[13.5px] leading-relaxed text-[var(--on-surface-variant)]">
                在下方直接输入需求，将在{" "}
                <span className="font-mono text-[12.5px] text-[var(--on-surface)]">
                  {workspace.path}
                </span>{" "}
                启动一个新的 DSH 会话。
              </p>

              <div className="mt-6 flex flex-wrap items-center justify-center gap-2.5">
                {WORKSPACE_STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={async () => {
                      const created = await dispatchQuickTask({
                        worker: "dsh",
                        prompt: item.prompt,
                        repoRoot: workspace.path,
                        isolateWorktree: config.safety.isolateWorktreesByDefault,
                      });
                      if (created) selectSession(created.id);
                    }}
                    className="glass-card glass-card-interactive inline-flex items-center gap-2 rounded-full px-4 py-2 text-[13px] text-[var(--on-surface)]/88"
                  >
                    <span
                      className="h-2 w-2 rounded-full"
                      style={{ backgroundColor: getWorkerMeta("dsh").color }}
                    />
                    {item.label}
                  </button>
                ))}
              </div>
            </div>
          ) : messages.length === 0 && activeTask ? (
            <div className="glass-card rounded-[20px] p-6 text-center">
              <p className="text-[14px] font-medium text-[var(--on-surface)]">{activeTask.title}</p>
              <p className="mt-2 text-[13px] text-[var(--on-surface-variant)]">
                {activeTask.lastOutputPreview || activeTask.lastPrompt || "暂无对话消息，在下方继续提问即可。"}
              </p>
            </div>
          ) : messages.length === 0 ? (
            /* PRD First-run Empty State: Centered ChaoBot emblem + 3 quick starter instruction pills */
            <div className="flex min-h-[48vh] flex-col items-center justify-center text-center">
              <BotAvatar kind="chaobot" size="lg" className="mb-4" />
              <h1 className="text-[28px] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
                今天想做什么？
              </h1>
              <p className="mt-2 max-w-[460px] text-[14px] leading-relaxed text-[var(--on-surface-variant)]">
                查看会话，分析问题，或让 DSH 在工作区里执行任务。
              </p>

              <div className="mt-7 flex flex-wrap items-center justify-center gap-2.5">
                {STARTER_PROMPTS.map((item) => (
                  <button
                    key={item.label}
                    type="button"
                    onClick={() =>
                      void sendMessage(item.prompt, {
                        worker: item.forceDispatch ? "dsh" : undefined,
                        forceDispatch: item.forceDispatch,
                      })
                    }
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
            </div>
          ) : (
            /* Conversation Stream */
            <div className="flex flex-col gap-7">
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

                      {parsed.thinking && <ThinkingDisclosure thinking={parsed.thinking} />}

                      {msg.steps && msg.steps.length > 0 && <StepsDisclosure steps={msg.steps} />}

                      {(parsed.content || msg.streaming) && (
                        <MessageProse content={parsed.content} streaming={msg.streaming} />
                      )}

                      {parsed.content && !msg.streaming && (
                        <button
                          title="复制回复"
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

                      {linkedTask && (
                        <TaskDispatchCard task={linkedTask} onDrillIn={selectSession} />
                      )}

                      {linkedApproval && (
                        <ApprovalCard
                          approval={linkedApproval}
                          onDecide={decideApproval}
                          onJumpSession={activeTask ? undefined : selectSession}
                        />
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
