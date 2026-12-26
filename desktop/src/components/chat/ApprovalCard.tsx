import { useState } from "react";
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

  const workerMeta = getWorkerMeta(approval.worker);
  const isPending = approval.status === "pending";

  const handleAction = async (decision: "approved" | "rejected") => {
    if (!isPending || submitting) return;
    setSubmitting(decision);
    await onDecide(approval.id, decision, note);
    setSubmitting(null);
  };

  return (
    <div
      id={`approval-card-${approval.id}`}
      className={cn(
        "mt-3 rounded-[20px] p-4 transition-all duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]",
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
              "inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[12px] font-medium",
              isPending
                ? "bg-[var(--amber-bg)] text-[var(--amber)]"
                : approval.status === "approved"
                  ? "bg-[var(--emerald-bg)] text-[var(--emerald)]"
                  : "bg-white/[0.08] text-[var(--on-surface-variant)]"
            )}
          >
            {isPending ? (
              <ShieldAlert className="h-3.5 w-3.5" />
            ) : approval.status === "approved" ? (
              <Check className="h-3.5 w-3.5" />
            ) : (
              <X className="h-3.5 w-3.5" />
            )}
            {isPending
              ? `本机待审批 · ${approval.actionLabel}`
              : approval.status === "approved"
                ? `已同意放行 · ${approval.actionLabel}`
                : `已拒绝拦截 · ${approval.actionLabel}`}
          </span>

          <span
            className="rounded-full px-2 py-0.5 font-mono text-[11px]"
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
              className="text-[12px] text-[var(--on-surface-variant)] underline decoration-dotted underline-offset-4 transition-colors hover:text-[var(--on-surface)]"
            >
              进入任务会话
            </button>
          )}
          <span className="tnum text-[11.5px] text-[var(--on-surface-muted)]">
            {formatClockTime(approval.decidedAt ?? approval.createdAt)}
          </span>
        </div>
      </div>

      <div className="mt-3 flex flex-col gap-2 rounded-[14px] border border-[var(--hairline)] bg-[var(--surface-input)] p-3">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-[var(--on-surface-variant)]">
          <span className="inline-flex items-center gap-1.5 font-mono">
            <FolderGit2 className="h-3.5 w-3.5 text-[var(--on-surface-muted)]" />
            {approval.targetPath}
          </span>
          {approval.branchName && (
            <span className="rounded-md bg-[var(--surface-high)] px-1.5 py-0.5 font-mono text-[11.5px] text-[var(--on-surface)]/84">
              {approval.branchName}
            </span>
          )}
        </div>
        <div className="flex items-start gap-2 font-mono text-[12.5px] text-[var(--on-surface)]">
          <Terminal className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--amber)]" />
          <code className="break-all bg-transparent p-0 text-[var(--on-surface)]">
            {approval.commandPreview}
          </code>
        </div>
      </div>

      <p className="mt-2.5 text-[13.5px] leading-[1.55] text-[var(--on-surface)]/80">
        {approval.impactSummary}
      </p>

      {isPending ? (
        <div className="mt-3.5 flex flex-col gap-2.5">
          <input
            type="text"
            value={note}
            onChange={(e) => setNote(e.target.value)}
            placeholder="可选备注（记入本地审计日志，留空直接决定）"
            className="w-full rounded-[12px] border border-[var(--hairline)] bg-[var(--surface-input)] px-3 py-2 text-[13px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:border-[#fbbf24]/45 focus:outline-none"
          />
          <div className="grid grid-cols-2 gap-2.5">
            <button
              id={`reject-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("rejected")}
              className="flex h-[42px] items-center justify-center gap-1.5 rounded-[13px] border border-[var(--hairline-strong)] bg-[var(--surface-dim)] text-[14px] font-medium text-[var(--on-surface)]/90 transition-all hover:bg-[var(--surface-active)] active:scale-[0.99] disabled:opacity-50"
            >
              <X className="h-4 w-4" />
              {submitting === "rejected" ? "处理中…" : "拒绝"}
            </button>
            <button
              id={`approve-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("approved")}
              className="flex h-[42px] items-center justify-center gap-1.5 rounded-[13px] bg-[var(--amber-solid)] text-[14px] font-semibold text-[#12100b] shadow-[0_6px_20px_-6px_rgba(245,158,11,0.65)] transition-all hover:opacity-92 active:scale-[0.99] disabled:opacity-50"
            >
              <Check className="h-4 w-4 stroke-[2.4]" />
              {submitting === "approved" ? "提交中…" : "同意执行"}
            </button>
          </div>
        </div>
      ) : (
        <div className="mt-3 flex flex-wrap items-center justify-between gap-2 border-t border-[var(--hairline)] pt-2.5 text-[12.5px]">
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
                  : "已同意并记入本机审计，执行结果与企微送达将分别确认"}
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
