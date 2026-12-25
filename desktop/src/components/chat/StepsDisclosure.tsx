import { useState } from "react";
import { CheckCircle2, ChevronDown, Loader2, Wrench } from "lucide-react";
import { cn } from "@/lib/utils";
import type { ExecutionStep } from "@/types/chaobot";

interface StepsDisclosureProps {
  steps: ExecutionStep[];
}

export function StepsDisclosure({ steps }: StepsDisclosureProps) {
  const [open, setOpen] = useState(false);
  if (!steps.length) return null;

  const totalSec = (steps.reduce((acc, s) => acc + s.durationMs, 0) / 1000).toFixed(1);
  const running = steps.some((s) => s.status === "running");

  return (
    <div className="mb-2.5 overflow-hidden rounded-[14px] border border-white/[0.07] bg-white/[0.03]">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[12.5px] text-[#f4f4f6]/65 transition-colors hover:bg-white/[0.04] hover:text-[#f4f4f6]"
      >
        <span className="flex min-w-0 items-center gap-2">
          {running ? (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-[#34d399]" />
          ) : (
            <Wrench className="h-3.5 w-3.5 shrink-0 text-[#f4f4f6]/48" />
          )}
          <span className="truncate font-medium">
            {running
              ? `正在执行步骤 (${steps.length})`
              : open
              ? `收起 ${steps.length} 个执行步骤`
              : `已折叠 ${steps.length} 个执行步骤`}
          </span>
          <span className="hidden truncate font-mono text-[11.5px] text-[#f4f4f6]/44 sm:inline">
            {steps.map((s) => s.tool).join(" → ")}
          </span>
        </span>
        <span className="flex shrink-0 items-center gap-2">
          <span className="tnum font-mono text-[11.5px] text-[#f4f4f6]/44">{totalSec}s</span>
          <ChevronDown
            className={cn(
              "h-3.5 w-3.5 text-[#f4f4f6]/48 transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]",
              open && "rotate-180"
            )}
          />
        </span>
      </button>

      {open && (
        <div className="border-t border-white/[0.06] px-3 py-2">
          <ul className="flex flex-col gap-1.5">
            {steps.map((step) => (
              <li key={step.id} className="flex items-start justify-between gap-3 py-1 text-[12.5px]">
                <div className="flex min-w-0 items-start gap-2">
                  {step.status === "running" ? (
                    <Loader2 className="mt-0.5 h-3.5 w-3.5 shrink-0 animate-spin text-[#34d399]" />
                  ) : (
                    <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[#34d399]/80" />
                  )}
                  <span className="shrink-0 rounded bg-white/[0.07] px-1.5 py-0.5 font-mono text-[11px] text-[#f4f4f6]/80">
                    {step.tool}
                  </span>
                  <span className="text-[#f4f4f6]/72">{step.summary}</span>
                </div>
                <span className="tnum shrink-0 font-mono text-[11px] text-[#f4f4f6]/44">
                  {(step.durationMs / 1000).toFixed(2)}s
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
