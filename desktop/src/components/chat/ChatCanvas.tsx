import { useEffect, useMemo, useRef, useState } from "react";
import {
  Copy,
  Check,
  Archive,
  ArchiveRestore,
  ArrowLeft,
  FileCode2,
  GitBranch,
  MessageSquare,
  Pause,
  Play,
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
import { StatusDot } from "@/components/ui/StatusDot";
import { cn, formatClockTime, getWorkerMeta, splitThinkingContent, TASK_STATUS_META } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { WorkerTask } from "@/types/chaobot";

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

export function ChatCanvas() {
  const {
    loading,
    activeSessionId,
    selectSession,
    tasks,
    messagesBySession,
    approvals,
    decideApproval,
    controlTask,
    sendMessage,
    openSettings,
  } = useChaoBot();

  const [workerSubView, setWorkerSubView] = useState<WorkerSubView>("transcript");
  const [copied, setCopied] = useState<string>();
  const bottomRef = useRef<HTMLDivElement | null>(null);

  const activeTask: WorkerTask | undefined = useMemo(
    () => (activeSessionId === "chaobot" ? undefined : tasks.find((t) => t.id === activeSessionId)),
    [activeSessionId, tasks]
  );

  const messages = useMemo(
    () => messagesBySession[activeSessionId] ?? [],
    [activeSessionId, messagesBySession]
  );

  const taskMap = useMemo(() => {
    const map = new Map<string, WorkerTask>();
    for (const t of tasks) map.set(t.id, t);
    return map;
  }, [tasks]);

  useEffect(() => {
    setWorkerSubView("transcript");
  }, [activeSessionId]);

  const lastMessage = messages[messages.length - 1];

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [messages.length, lastMessage?.content.length, lastMessage?.dispatchTaskId, activeSessionId]);

  if (loading) {
    return <ChatSkeleton />;
  }

  return (
    <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Drilled-in Worker Session Header (Alma-inspired Transcript / Diff / Terminal toggle + task controls) */}
      {activeTask && (
        <div
          className="z-20 mt-[62px] border-b border-[var(--hairline)] px-5 py-2.5"
          style={{
            background: "var(--surface-glass)",
            backdropFilter: "blur(18px)",
            WebkitBackdropFilter: "blur(18px)",
          }}
        >
          <div className="mx-auto flex max-w-[820px] flex-wrap items-center justify-between gap-3">
            <div className="flex min-w-0 items-center gap-2.5">
              <button
                type="button"
                onClick={() => selectSession("chaobot")}
                title="返回 ChaoBot 主管家"
                className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
              >
                <ArrowLeft className="h-4 w-4" />
              </button>
              <BotAvatar kind={activeTask.worker} size="sm" />
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <h2 className="truncate text-[14.5px] font-medium text-[var(--on-surface)]">
                    {activeTask.title}
                  </h2>
                  <span className="rounded-full bg-[var(--surface-high)] px-2 py-0.5 font-mono text-[11px] text-[var(--on-surface-variant)]">
                    {activeTask.id}
                  </span>
                </div>
                <div className="mt-0.5 flex flex-wrap items-center gap-2 text-[11.5px] text-[var(--on-surface-muted)]">
                  <span style={{ color: getWorkerMeta(activeTask.worker).color }}>
                    {getWorkerMeta(activeTask.worker).name}
                  </span>
                  <span>·</span>
                  <span className="truncate font-mono">{activeTask.workingDir}</span>
                  {activeTask.branchName && (
                    <span className="inline-flex items-center gap-1 font-mono text-[var(--on-surface-variant)]">
                      <GitBranch className="h-3 w-3" />
                      {activeTask.branchName}
                    </span>
                  )}
                </div>
              </div>
            </div>

            <div className="flex items-center gap-2">
              {/* Alma View Switch: Transcript | Diff | Terminal */}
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

              {/* Task Action Buttons */}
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
                    void controlTask(activeTask.id, activeTask.archived ? "unarchive" : "archive")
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
            </div>
          </div>
        </div>
      )}

      {/* Main Scrollable Stream */}
      <div
        key={`${activeSessionId}-${workerSubView}`}
        className={cn(
          "animate-session-enter flex-1 overflow-y-auto px-5 pb-3",
          activeTask ? "pt-5" : "pt-[86px]"
        )}
      >
        <div className="mx-auto w-full max-w-[780px]">
          {/* Diff View for Worker Session */}
          {activeTask && workerSubView === "diff" ? (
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
            /* Live Terminal Tail View (Alma's "The terminal is still there") */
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
                            window.setTimeout(() => setCopied((id) => id === msg.id ? undefined : id), 1500);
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
