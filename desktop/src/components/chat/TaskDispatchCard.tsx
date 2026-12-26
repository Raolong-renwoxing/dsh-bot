import { ChevronRight, FileText, GitBranch } from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { StatusDot, type DotVariant } from "@/components/ui/StatusDot";
import { cn, getWorkerMeta, TASK_STATUS_META } from "@/lib/utils";
import type { TaskStatus, WorkerTask } from "@/types/chaobot";

function dotForStatus(status: TaskStatus): DotVariant {
  if (status === "running" || status === "queued") return "running";
  if (status === "waiting_approval" || status === "waiting_input") return "approval";
  if (status === "failed") return "error";
  if (status === "completed") return "online";
  return "muted";
}

interface TaskDispatchCardProps {
  task: WorkerTask;
  hasLocalApproval?: boolean;
  onDrillIn: (taskId: string) => void;
}

export function TaskDispatchCard({
  task,
  hasLocalApproval = false,
  onDrillIn,
}: TaskDispatchCardProps) {
  const workerMeta = getWorkerMeta(task.worker);
  const statusMeta = task.needsReview
    ? { label: "待核对", tone: "amber" }
    : task.status === "running" && task.dshReceipt?.reconciling
      ? { label: "自动核对中", tone: "accent" }
      : TASK_STATUS_META[task.status];

  const subtitle =
    task.status === "waiting_approval"
      ? hasLocalApproval
        ? "需要在 ChaoBot 确认本地审批卡片"
        : "请在 DSH 桌面端处理审批（企微不会放行）"
      : task.status === "waiting_input"
        ? task.dshReceipt?.reconciling
          ? "原连接已结束，请在 DSH 桌面端回答"
          : "等待回答：可在企微原聊天或 DSH 桌面端直接回复"
        : task.lastOutputPreview || task.diffSummary || task.workingDir;

  return (
    <button
      id={`dispatch-card-${task.id}`}
      type="button"
      onClick={() => onDrillIn(task.id)}
      className={cn(
        "glass-card glass-card-interactive chaobot-task-card group mt-2.5 w-full rounded-[var(--r-card)] px-3.5 py-3 text-left"
      )}
    >
      <div className="flex min-w-0 items-start gap-2.5 sm:items-center sm:gap-3">
        <BotAvatar kind={task.worker} size="sm" className="mt-0.5 sm:mt-0" />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5 sm:gap-2">
            <span className="break-words text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
              {task.title}
            </span>
            <span
              className="rounded-full px-2 py-0.5 font-mono text-[length:var(--fs-2xs)] font-medium"
              style={{ color: workerMeta.color, backgroundColor: workerMeta.bg }}
            >
              {task.projectName} · {task.id}
            </span>
          </div>
          <p className="mt-1 break-words text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
            {subtitle}
          </p>
          <div className="mt-1 flex flex-wrap items-center gap-2 text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
            {task.diffSummary && <span className="break-all font-mono">{task.diffSummary}</span>}
            {task.outputFiles && task.outputFiles.length > 0 && (
              <span className="inline-flex shrink-0 items-center gap-1 text-[var(--on-surface-variant)]">
                <FileText className="h-3 w-3" />
                {task.outputFiles.length} 个文件
              </span>
            )}
            {task.branchName && (
              <span className="hidden shrink-0 items-center gap-1 font-mono sm:inline-flex">
                <GitBranch className="h-3 w-3" />
                {task.branchName}
              </span>
            )}
          </div>
        </div>
      </div>

      <div className="chaobot-task-card-status flex shrink-0 items-center gap-2">
        <span
          className={cn(
            "inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[length:var(--fs-xs)] font-medium",
            statusMeta.tone === "amber" && "bg-[var(--amber-bg)] text-[var(--amber)]",
            statusMeta.tone === "emerald" && "bg-[var(--emerald-bg)] text-[var(--emerald)]",
            statusMeta.tone === "coral" && "bg-[var(--coral-bg)] text-[var(--coral)]",
            statusMeta.tone === "accent" && "bg-[var(--accent-bg)] text-[var(--accent)]",
            statusMeta.tone === "muted" && "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
          )}
        >
          <StatusDot variant={task.needsReview ? "warning" : dotForStatus(task.status)} />
          {statusMeta.label}
        </span>
        <ChevronRight className="h-4 w-4 text-[var(--on-surface-muted)] transition-transform duration-150 group-hover:translate-x-0.5 group-hover:text-[var(--on-surface)]" />
      </div>
    </button>
  );
}
