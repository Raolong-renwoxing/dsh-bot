import { Brain, ChevronDown } from "lucide-react";

interface ThinkingDisclosureProps {
  thinking: string;
}

export function ThinkingDisclosure({ thinking }: ThinkingDisclosureProps) {
  const trimmed = thinking.trim();
  if (!trimmed) return null;

  const charCount = trimmed.length;

  return (
    <details className="chaobot-disclosure mb-2.5 overflow-hidden rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-dim)]/75">
      <summary className="flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 px-3 py-1.5 text-left text-[length:var(--fs-xs)] text-[var(--on-surface-muted)] transition-colors hover:bg-[var(--surface-dim)] hover:text-[var(--on-surface-variant)]">
        <span className="flex min-w-0 items-center gap-1.5">
          <Brain className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]/80" />
          <span className="font-medium">思考过程</span>
          <span className="tnum font-mono text-[length:var(--fs-2xs)] opacity-75">({charCount} 字)</span>
        </span>
        <ChevronDown className="disclosure-chevron h-3.5 w-3.5 shrink-0 transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]" />
      </summary>

      <div className="border-t border-[var(--hairline)] px-3.5 py-2.5 text-[length:var(--fs-xs)] leading-[1.65] whitespace-pre-wrap break-words text-[var(--on-surface-muted)]">
        {trimmed}
      </div>
    </details>
  );
}
