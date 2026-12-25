import { ChevronRight, GitBranch } from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { StatusDot, type DotVariant } from "@/components/ui/StatusDot";
import { cn, getWorkerMeta, TASK_STATUS_META } from "@/lib/utils";
import type { TaskStatus, WorkerTask } from "@/types/chaobot";

function dotForStatus(status: TaskStatus): DotVariant {
  if (status === "running" || status === "queued") return "running";
  if (status === "waiting_approval") return "approval";
  if (status === "failed") return "error";
  if (status === "completed") return "online";
  return "muted";
}

interface TaskDispatchCardProps {
  task: WorkerTask;
  onDrillIn: (taskId: string) => void;
}

export function TaskDispatchCard({ task, onDrillIn }: TaskDispatchCardProps) {
  const workerMeta = getWorkerMeta(task.worker);
  const statusMeta = TASK_STATUS_META[task.status];

  return (
    <button
      id={`dispatch-card-${task.id}`}
      type="button"
      onClick={() => onDrillIn(task.id)}
      className={cn(
        "glass-card glass-card-interactive group mt-2.5 flex w-full items-center justify-between gap-3 rounded-[16px] px-3.5 py-3 text-left"
      )}
    >
      <div className="flex min-w-0 items-center gap-3">
        <BotAvatar kind={task.worker} size="sm" />
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <span className="truncate text-[14px] font-medium text-[var(--on-surface)]">{task.title}</span>
            <span
              className="rounded-full px-2 py-0.5 font-mono text-[11px] font-medium"
              style={{ color: workerMeta.color, backgroundColor: workerMeta.bg }}
            >
              {task.id} · {workerMeta.name}
            </span>
          </div>
          <div className="mt-1 flex items-center gap-2 text-[12px] text-[var(--on-surface-variant)]">
            <span className="truncate font-mono">{task.workingDir}</span>
            {task.branchName && (
              <span className="hidden shrink-0 items-center gap-1 font-mono text-[var(--on-surface-muted)] sm:inline-flex">
                <GitBranch className="h-3 w-3" />
                {task.branchName}
              </span>
            )}
          </div>
        </div>
      </div>

      <div className="flex shrink-0 items-center gap-2.5">
        <span
          className={cn(
            "inline-flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[12px] font-medium",
            statusMeta.tone === "amber" && "bg-[var(--amber-bg)] text-[var(--amber)]",
            statusMeta.tone === "emerald" && "bg-[var(--emerald-bg)] text-[var(--emerald)]",
            statusMeta.tone === "coral" && "bg-[var(--coral-bg)] text-[var(--coral)]",
            statusMeta.tone === "accent" && "bg-[var(--accent-bg)] text-[var(--accent)]",
            statusMeta.tone === "muted" && "bg-[var(--surface-high)] text-[var(--on-surface-variant)]"
          )}
        >
          <StatusDot variant={dotForStatus(task.status)} />
          {statusMeta.label}
        </span>
        <ChevronRight className="h-4 w-4 text-[var(--on-surface-muted)] transition-transform duration-150 group-hover:translate-x-0.5 group-hover:text-[var(--on-surface)]" />
      </div>
    </button>
  );
}
