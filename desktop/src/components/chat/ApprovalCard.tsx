import { useState } from "react";
import { Check, FolderGit2, ShieldAlert, Terminal, X } from "lucide-react";
import { cn, formatClockTime, WORKER_META } from "@/lib/utils";
import type { ApprovalRequest } from "@/types/chaobot";

interface ApprovalCardProps {
  approval: ApprovalRequest;
  onDecide: (approvalId: string, decision: "approved" | "rejected", note?: string) => Promise<void>;
  onJumpSession?: (taskId: string) => void;
}

export function ApprovalCard({ approval, onDecide, onJumpSession }: ApprovalCardProps) {
  const [note, setNote] = useState("");
  const [submitting, setSubmitting] = useState<"approved" | "rejected" | null>(null);

  const workerMeta = WORKER_META[approval.worker];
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
          ? "border border-[#34d399]/25 bg-[#10b981]/[0.09]"
          : "border border-white/[0.1] bg-white/[0.04]"
      )}
    >
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span
            className={cn(
              "inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[12px] font-medium",
              isPending
                ? "bg-[#f59e0b]/22 text-[#fbbf24]"
                : approval.status === "approved"
                ? "bg-[#10b981]/20 text-[#34d399]"
                : "bg-white/[0.08] text-[#f4f4f6]/68"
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
              ? `高风险拦截 · ${approval.actionLabel}`
              : approval.status === "approved"
              ? `已同意执行 · ${approval.actionLabel}`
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
              className="text-[12px] text-[#f4f4f6]/60 underline decoration-dotted underline-offset-4 transition-colors hover:text-[#f4f4f6]"
            >
              进入会话
            </button>
          )}
          <span className="tnum text-[11.5px] text-[#f4f4f6]/44">
            {formatClockTime(approval.decidedAt ?? approval.createdAt)}
          </span>
        </div>
      </div>

      {/* Target Path & Command Preview */}
      <div className="mt-3 flex flex-col gap-2 rounded-[14px] border border-white/[0.08] bg-[#0e0e10]/65 p-3">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] text-[#f4f4f6]/62">
          <span className="inline-flex items-center gap-1.5 font-mono">
            <FolderGit2 className="h-3.5 w-3.5 text-[#f4f4f6]/45" />
            {approval.targetPath}
          </span>
          {approval.branchName && (
            <span className="rounded-md bg-white/[0.06] px-1.5 py-0.5 font-mono text-[11.5px] text-[#f4f4f6]/82">
              {approval.branchName}
            </span>
          )}
        </div>
        <div className="flex items-start gap-2 font-mono text-[12.5px] text-[#f4f4f6]">
          <Terminal className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[#fbbf24]" />
          <code className="break-all bg-transparent p-0 text-[#f4f4f6]">{approval.commandPreview}</code>
        </div>
      </div>

      {/* Impact Summary */}
      <p className="mt-2.5 text-[13.5px] leading-[1.55] text-[#f4f4f6]/78">{approval.impactSummary}</p>

      {/* Action Area: In-place transition on decision */}
      {isPending ? (
        <div className="mt-3.5 flex flex-col gap-2.5">
          <input
            type="text"
            value={note}
            onChange={(e) => setNote(e.target.value)}
            placeholder="可选备注（记入本地审计日志，留空直接决定）"
            className="w-full rounded-[12px] border border-white/[0.08] bg-[#0e0e10]/55 px-3 py-2 text-[13px] text-[#f4f4f6] placeholder:text-[#f4f4f6]/38 focus:border-[#fbbf24]/45 focus:outline-none"
          />
          <div className="grid grid-cols-2 gap-2.5">
            <button
              id={`reject-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("rejected")}
              className="flex h-[42px] items-center justify-center gap-1.5 rounded-[13px] border border-white/[0.16] bg-white/[0.04] text-[14px] font-medium text-[#f4f4f6]/88 transition-all hover:bg-white/[0.1] active:scale-[0.99] disabled:opacity-50"
            >
              <X className="h-4 w-4" />
              {submitting === "rejected" ? "处理中…" : "拒绝"}
            </button>
            <button
              id={`approve-approval-${approval.id}`}
              type="button"
              disabled={submitting !== null}
              onClick={() => void handleAction("approved")}
              className="flex h-[42px] items-center justify-center gap-1.5 rounded-[13px] bg-[#f59e0b] text-[14px] font-semibold text-[#12100b] shadow-[0_6px_20px_-6px_rgba(245,158,11,0.65)] transition-all hover:bg-[#fbbf24] active:scale-[0.99] disabled:opacity-50"
            >
              <Check className="h-4 w-4 stroke-[2.4]" />
              {submitting === "approved" ? "放行中…" : "同意执行"}
            </button>
          </div>
        </div>
      ) : (
        <div className="mt-3 flex items-center justify-between border-t border-white/[0.08] pt-2.5 text-[12.5px]">
          <span
            className={cn(
              "inline-flex items-center gap-1.5 font-medium",
              approval.status === "approved" ? "text-[#34d399]" : "text-[#f4f4f6]/62"
            )}
          >
            {approval.status === "approved" ? (
              <>
                <Check className="h-3.5 w-3.5" />
                已放行执行，结果已同步至企业微信与审计日志
              </>
            ) : (
              <>
                <X className="h-3.5 w-3.5" />
                已拒绝该高风险操作，工作区保持安全暂停
              </>
            )}
          </span>
          {approval.note && (
            <span className="text-[#f4f4f6]/48">备注：{approval.note}</span>
          )}
        </div>
      )}
    </div>
  );
}
