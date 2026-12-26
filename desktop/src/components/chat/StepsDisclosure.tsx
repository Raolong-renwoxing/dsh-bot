import { CircleAlert, CheckCircle2, ChevronDown, Loader2, Wrench } from "lucide-react";
import type { ExecutionStep } from "@/types/chaobot";

interface StepsDisclosureProps {
  steps: ExecutionStep[];
}

export function StepsDisclosure({ steps }: StepsDisclosureProps) {
  if (!steps.length) return null;

  const totalSec = (steps.reduce((acc, s) => acc + s.durationMs, 0) / 1000).toFixed(1);
  const running = steps.some((s) => s.status === "running");

  return (
    <details className="chaobot-disclosure mb-2.5 overflow-hidden rounded-[var(--r-md)] border border-[var(--hairline)] bg-[var(--surface-card)]">
      <summary className="flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 px-3 py-2 text-left text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-dim)] hover:text-[var(--on-surface)]">
        <span className="flex min-w-0 items-center gap-2">
          {running ? (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--emerald)]" />
          ) : (
            <Wrench className="h-3.5 w-3.5 shrink-0 text-[var(--on-surface-muted)]" />
          )}
          <span className="truncate font-medium">
            {running ? `正在执行步骤 (${steps.length})` : `${steps.length} 个执行步骤`}
          </span>
          <span className="hidden truncate font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)] sm:inline">
            {steps.map((s) => s.tool).join(" → ")}
          </span>
        </span>
        <span className="flex shrink-0 items-center gap-2">
          <span className="tnum font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
            {totalSec}s
          </span>
          <ChevronDown className="disclosure-chevron h-3.5 w-3.5 text-[var(--on-surface-muted)] transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]" />
        </span>
      </summary>

      <div className="border-t border-[var(--hairline)] px-3 py-2">
        <ul className="flex flex-col gap-1.5">
          {steps.map((step) => (
            <li
              key={step.id}
              className="flex flex-wrap items-start justify-between gap-2 py-1 text-[length:var(--fs-xs)]"
            >
              <div className="flex min-w-0 flex-1 items-start gap-2">
                {step.status === "running" ? (
                  <Loader2 className="mt-0.5 h-3.5 w-3.5 shrink-0 animate-spin text-[var(--emerald)]" />
                ) : step.status !== "done" ? (
                  <CircleAlert className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--amber)]" />
                ) : (
                  <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--emerald)]/80" />
                )}
                <span className="shrink-0 rounded-[var(--r-xs)] bg-[var(--surface-high)] px-1.5 py-0.5 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface)]/82">
                  {step.tool}
                </span>
                <span className="min-w-0 break-words text-[var(--on-surface-variant)]">
                  {step.summary}
                </span>
              </div>
              <span className="tnum shrink-0 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
                {(step.durationMs / 1000).toFixed(2)}s
              </span>
            </li>
          ))}
        </ul>
      </div>
    </details>
  );
}
