import { AlertCircle, ArrowUpRight } from "lucide-react";
import type { InlineErrorCardData, SettingsTab } from "@/types/chaobot";

interface ErrorCardProps {
  data: InlineErrorCardData;
  onFix: (tab: SettingsTab) => void;
}

export function ErrorCard({ data, onFix }: ErrorCardProps) {
  return (
    <div
      id={`error-card-${data.id}`}
      className="error-card-surface mt-2 flex flex-col gap-3 rounded-[18px] p-4 sm:flex-row sm:items-center sm:justify-between"
    >
      <div className="flex items-start gap-3">
        <AlertCircle className="mt-0.5 h-5 w-5 shrink-0 text-[var(--coral)]" />
        <div>
          <p className="text-[14px] font-medium text-[var(--on-surface)]">{data.title}</p>
          <p className="mt-0.5 text-[13px] leading-relaxed text-[var(--on-surface-variant)]">{data.reason}</p>
        </div>
      </div>
      <button
        type="button"
        onClick={() => onFix(data.fixTab)}
        className="inline-flex shrink-0 items-center justify-center gap-1.5 rounded-full border border-[var(--coral-border)] bg-[var(--coral-bg)] px-3.5 py-2 text-[13px] font-medium text-[var(--coral)] transition-colors hover:bg-[#f87171]/25 hover:text-white"
      >
        {data.fixLabel}
        <ArrowUpRight className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}
