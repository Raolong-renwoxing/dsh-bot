import { useState } from "react";
import { Brain, ChevronDown } from "lucide-react";
import { cn } from "@/lib/utils";

interface ThinkingDisclosureProps {
  thinking: string;
}

export function ThinkingDisclosure({ thinking }: ThinkingDisclosureProps) {
  const [open, setOpen] = useState(false);
  const trimmed = thinking.trim();
  if (!trimmed) return null;

  const charCount = trimmed.length;

  return (
    <div className="mb-2.5 overflow-hidden rounded-[14px] border border-[var(--hairline)] bg-[var(--surface-dim)]/75">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center justify-between gap-2 px-3 py-1.5 text-left text-[12px] text-[var(--on-surface-muted)] transition-colors hover:bg-[var(--surface-dim)] hover:text-[var(--on-surface-variant)]"
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <Brain className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]/80" />
          <span className="font-medium">{open ? "收起思考过程" : "查看思考过程"}</span>
          <span className="tnum font-mono text-[11px] opacity-75">({charCount} 字)</span>
        </span>
        <ChevronDown
          className={cn(
            "h-3.5 w-3.5 shrink-0 transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]",
            open && "rotate-180"
          )}
        />
      </button>

      {open && (
        <div className="border-t border-[var(--hairline)] px-3.5 py-2.5 text-[12.5px] leading-[1.65] whitespace-pre-wrap break-words text-[var(--on-surface-muted)]">
          {trimmed}
        </div>
      )}
    </div>
  );
}
