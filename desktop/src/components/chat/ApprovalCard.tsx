import { useRef, useState } from "react";
import { Check, FolderGit2, ShieldAlert, Terminal, X } from "lucide-react";
import { cn, formatClockTime, getWorkerMeta } from "@/lib/utils";
import type { ApprovalRequest } from "@/types/chaobot";

interface ApprovalCardProps {
  approval: ApprovalRequest;
  connectionMode?: "live" | "demo";
  onDecide: (approvalId: string, decision: "approved" | "rejected", note?: string) => Promise<void>;
  onJumpSession?: (taskId: string) => void;
}

export function ApprovalCard({
  approval,
  connectionMode = "live",
  onDecide,
  onJumpSession,
}: ApprovalCardProps) {
  const [note, setNote] = useState("");
  const [submitting, setSubmitting] = useState<"approved" | "rejected" | null>(null);
  const inFlightRef = useRef(false);

  const workerMeta = getWorkerMeta(approval.worker);
  const isPending = approval.status === "pending";

  const handleAction = async (decision: "approved" | "rejected") => {
    if (!isPending || submitting || inFlightRef.current) return;
    inFlightRef.current = true;
    setSubmitting(decision);
    try {
      await onDecide(approval.id, decision, note);
    } finally {
      inFlightRef.current = false;
      setSubmitting(null);
    }
  };

  return (
    <div
      id={`approval-card-${approval.id}`}
      className={cn(
        "mt-3 rounded-[var(--r-approval)] p-3.5 transition-all duration-200 ease-[cubic-bezier(0.22,1,0.36,1)] sm:p-4",
        isPending
          ? "approval-card-surface"
          : approval.status === "approved"
            ? "border border-[var(--emerald-border)] bg-[var(--emerald-bg)]"
            : "border border-[var(--hairline)] bg-[var(--surface-dim)]"
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span
            className={cn(
              "inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[length:var(--fs-xs)] font-medium",
              isPending
                ? "bg-[var(--amber-bg)] text-[var(--amber)]"
                : approval.status === "approved"
                  ? "bg-[var(--emerald-bg)] text-[var(--emerald)]"
                  : "bg-white/[0.08] text-[var(--on-surface-variant)]"
            )}
          >
            {isPending ? (
              <ShieldAlert className="h-3.5 w-3.5 shrink-0" />
            ) : approval.status === "approved" ? (
              <Check className="h-3.5 w-3.5 shrink-0" />
            ) : (
              <X className="h-3.5 w-3.5 shrink-0" />
            )}
            {isPending
              ? `本机待审批 · ${approval.actionLabel}`
              : approval.status === "approved"
                ? `已同意放行 · ${approval.actionLabel}`
                : `已拒绝拦截 · ${approval.actionLabel}`}
          </span>

          <span
            className="rounded-full px-2 py-0.5 font-mono text-[length:var(--fs-2xs)]"
            style={{ color: workerMeta.color, backgroundColor: workerMeta.bg }}
          >
            {approval.taskId} · {workerMeta.name}
          </span>
        </div>

        <div className="flex items-center gap-2">
          {onJumpSession && (
            <button
              type="button"
              onClick={() => onJumpSession(approval.taskId)}
              className="text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] underline decoration-dotted underline-offset-4 transition-colors hover:text-[var(--on-surface)]"
            >
              进入任务会话
            </button>
          )}
          <span className="tnum text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
            {formatClockTime(approval.decidedAt ?? approval.createdAt)}
          </span>
        </div>
      </div>

      <div className="mt-3 flex flex-col gap-2 rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-input)] p-3">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
          <span className="inline-flex min-w-0 items-center gap-1.5 font-mono">
            <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-[var(--on-surface-muted)]" />
            <span className="break-all">{approval.targetPath}</span>
          </span>
          {approval.branchName && (
            <span className="break-all rounded-[var(--r-xs)] bg-[var(--surface-high)] px-1.5 py-0.5 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface)]/84">
              {approval.branchName}
            </span>
          )}
        </div>
        <div className="flex items-start gap-2 font-mono text-[length:var(--fs-xs)] text-[var(--on-surface)]">
          <Terminal className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--amber)]" />
          <code className="break-all bg-transparent p-0 text-[var(--on-surface)]">
            {approval.commandPreview}
          </code>
        </div>
      </div>

      <p className="mt-2.5 text-[length:var(--fs-sm)] leading-[1.55] text-[var(--on-surface)]/80">
        {approval.impactSummary}
      </p>

      {isPending ? (
        <div className="mt-3.5 flex flex-col gap-2.5">
          <input
            type="text"
            value={note}
            onChange={(e) => setNote(e.target.value)}
            placeholder="可选备注（记入本地审计日志，留空直接决定）"
            className="w-full rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 text-[length:var(--fs-sm)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[#fbbf24]/45 focus:outline-none"
          />
          <div className="chaobot-approval-actions">
            <button
              id={`reject-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("rejected")}
              className="flex min-h-[2.5rem] items-center justify-center gap-1.5 rounded-[var(--r-sm)] border border-[var(--hairline-strong)] bg-[var(--surface-dim)] px-3 py-2 text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]/90 transition-all hover:bg-[var(--surface-active)] active:scale-[0.99] disabled:opacity-50"
            >
              <X className="h-4 w-4 shrink-0" />
              {submitting === "rejected" ? "处理中…" : "拒绝"}
            </button>
            <button
              id={`approve-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("approved")}
              className="flex min-h-[2.5rem] items-center justify-center gap-1.5 rounded-[var(--r-sm)] bg-[var(--amber-solid)] px-3 py-2 text-[length:var(--fs-sm)] font-semibold text-[#12100b] shadow-[0_6px_20px_-6px_rgba(245,158,11,0.65)] transition-all hover:opacity-92 active:scale-[0.99] disabled:opacity-50"
            >
              <Check className="h-4 w-4 shrink-0 stroke-[2.4]" />
              {submitting === "approved" ? "提交中…" : "同意执行"}
            </button>
          </div>
        </div>
      ) : (
        <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--hairline)] pt-2.5 text-[length:var(--fs-xs)]">
          <span
            className={cn(
              "inline-flex items-center gap-1.5 font-medium",
              approval.status === "approved"
                ? "text-[var(--emerald)]"
                : "text-[var(--on-surface-variant)]"
            )}
          >
            {approval.status === "approved" ? (
              <>
                <Check className="h-3.5 w-3.5 shrink-0" />
                {connectionMode === "demo"
                  ? "已记录同意（仅预览，未执行真实命令）"
                  : approval.execution
                    ? {
                        running: "已同意，正在执行本机命令",
                        succeeded: "已同意，命令已成功执行",
                        failed: "已同意，命令执行失败，请核对实际变更",
                        unknown: "已同意，执行结果未知，请核对工作区。未自动重试",
                      }[approval.execution]
                    : "已同意，请查看原会话中的执行结果"}
              </>
            ) : (
              <>
                <X className="h-3.5 w-3.5 shrink-0" />
                已拒绝该高风险操作，未执行外部变更
              </>
            )}
          </span>
          {approval.note && (
            <span className="text-[var(--on-surface-muted)]">备注：{approval.note}</span>
          )}
        </div>
      )}
    </div>
  );
}
