import { CheckCircle2, Clock, ShieldAlert, Sparkles, Terminal } from "lucide-react";
import { ApprovalCard } from "@/components/chat/ApprovalCard";
import { TaskDispatchCard } from "@/components/chat/TaskDispatchCard";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { formatClockTime } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";

export function TodayView() {
  const {
    connectionMode,
    tasks,
    pendingApprovals,
    activities,
    health,
    decideApproval,
    selectSession,
    openSettings,
  } = useChaoBot();

  const pendingTaskIds = new Set(pendingApprovals.map((a) => a.taskId));

  const activeTasks = tasks.filter((t) => !t.archived);
  const completedToday = activeTasks.filter((t) => t.status === "completed").length;
  const daemonLatency = health.services.find((s) => s.id === "daemon")?.latencyMs ?? 4;

  return (
    <div className="animate-session-enter h-full flex-1 overflow-y-auto px-[var(--canvas-px)] pt-[calc(var(--topbar-height)+0.75rem)] scroll-pt-[calc(var(--topbar-height)+0.75rem)] pb-14">
      <div className="chaobot-chat-stream mx-auto flex w-full max-w-[min(52rem,100%)] flex-col gap-6">
        {/* Header */}
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div>
            <h1 className="text-[length:var(--fs-xl)] font-medium tracking-[-0.015em] text-[var(--on-surface)]">
              今日总览
            </h1>
            <p className="mt-1 text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
              所有 Worker 进展、待你确认的高风险拦截与例行巡检，一页看清。
            </p>
          </div>
          <button
            type="button"
            onClick={() => openSettings("tools", false)}
            className="glass-card glass-card-interactive inline-flex min-h-8 items-center gap-2 rounded-full px-3.5 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface)]/78"
          >
            <Terminal className="h-3.5 w-3.5 text-[var(--accent)]" />
            查看守护进程与日志
          </button>
        </div>

        {/* Adaptive KPI strip */}
        <section className="chaobot-kpi-grid" aria-label="今日核心指标">
          <KpiTile
            value={String(pendingApprovals.length)}
            label="待审批拦截"
            tone={pendingApprovals.length > 0 ? "amber" : "default"}
          />
          <KpiTile value={String(activeTasks.length)} label="今日活跃任务" />
          <KpiTile value={String(completedToday)} label="已完成交付" tone="emerald" />
          <KpiTile value={`${daemonLatency} ms`} label="本机回环延迟" mono />
        </section>

        {/* Pinned Pending Approvals ("Needs you, first") */}
        <section aria-label="等待审批">
          <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
            <h2 className="inline-flex items-center gap-2 text-[length:var(--fs-md)] font-medium text-[var(--on-surface)]">
              <ShieldAlert className="h-4 w-4 text-[var(--amber)]" />
              等待你审批
            </h2>
            <span className="tnum text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
              {pendingApprovals.length > 0
                ? `${pendingApprovals.length} 项高风险操作等待决策`
                : "暂无待审批项"}
            </span>
          </div>

          {pendingApprovals.length > 0 ? (
            <div className="flex flex-col gap-3">
              {pendingApprovals.map((apr) => (
                <ApprovalCard
                  key={apr.id}
                  approval={apr}
                  connectionMode={connectionMode}
                  onDecide={decideApproval}
                  onJumpSession={selectSession}
                />
              ))}
            </div>
          ) : (
            <div className="glass-card flex items-center gap-3 rounded-[var(--r-card)] px-4 py-4 text-[length:var(--fs-sm)] text-[var(--on-surface-variant)]">
              <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--emerald)]" />
              当前没有挂起的高风险操作，所有常规任务均在安全沙箱内平稳运行。
            </div>
          )}
        </section>

        {/* Active Tasks */}
        <section aria-label="今日任务进度">
          <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
            <h2 className="inline-flex items-center gap-2 text-[length:var(--fs-md)] font-medium text-[var(--on-surface)]">
              <Sparkles className="h-4 w-4 text-[var(--accent)]" />
              今日任务卡片
            </h2>
            <span className="text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
              点击任意卡片直达会话
            </span>
          </div>
          <div className="flex flex-col">
            {activeTasks.map((task) => (
              <TaskDispatchCard
                key={task.id}
                task={task}
                hasLocalApproval={pendingTaskIds.has(task.id)}
                onDrillIn={selectSession}
              />
            ))}
          </div>
        </section>

        {/* Chronological Feed */}
        <section aria-label="今日动态时间线">
          <h2 className="mb-3 inline-flex items-center gap-2 text-[length:var(--fs-md)] font-medium text-[var(--on-surface)]">
            <Clock className="h-4 w-4 text-[var(--on-surface-variant)]" />
            动态时间线
          </h2>
          <div className="glass-card divide-y divide-[var(--hairline)] rounded-[var(--r-card)] px-4">
            {activities.map((evt) => (
              <div
                key={evt.id}
                className="flex flex-wrap items-start justify-between gap-3 py-3.5 text-[length:var(--fs-sm)]"
              >
                <div className="flex min-w-0 flex-1 items-start gap-3">
                  <BotAvatar kind={evt.worker ?? "chaobot"} size="sm" className="mt-0.5" />
                  <div className="min-w-0">
                    <p className="font-medium text-[var(--on-surface)]">{evt.title}</p>
                    <p className="mt-0.5 break-words text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
                      {evt.detail}
                    </p>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-3">
                  {evt.sessionId && (
                    <button
                      type="button"
                      onClick={() => selectSession(evt.sessionId!)}
                      className="text-[length:var(--fs-xs)] text-[var(--accent)] hover:underline"
                    >
                      查看
                    </button>
                  )}
                  <span className="tnum font-mono text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                    {formatClockTime(evt.timestamp)}
                  </span>
                </div>
              </div>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}

function KpiTile({
  value,
  label,
  tone = "default",
  mono = false,
}: {
  value: string;
  label: string;
  tone?: "default" | "amber" | "emerald";
  mono?: boolean;
}) {
  return (
    <div className="glass-card rounded-[var(--r-card)] px-4 py-3.5">
      <div
        className={`tnum font-medium tracking-[-0.02em] ${
          mono ? "font-mono text-[length:var(--fs-lg)]" : "text-[length:var(--fs-xl)]"
        } ${
          tone === "amber"
            ? "text-[var(--amber)]"
            : tone === "emerald"
            ? "text-[var(--emerald)]"
            : "text-[var(--on-surface)]"
        }`}
      >
        {value}
      </div>
      <div className="mt-0.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">{label}</div>
    </div>
  );
}
