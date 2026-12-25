import { cn } from "@/lib/utils";

export type DotVariant = "online" | "running" | "approval" | "warning" | "error" | "muted";

interface StatusDotProps {
  variant: DotVariant;
  className?: string;
  title?: string;
}

export function StatusDot({ variant, className, title }: StatusDotProps) {
  const styles: Record<DotVariant, string> = {
    online: "bg-[#34d399] shadow-[0_0_8px_rgba(52,211,153,0.48)]",
    running: "bg-[#34d399] animate-dot-breathe",
    approval: "bg-[#fbbf24] animate-dot-amber",
    warning: "bg-[#fbbf24] shadow-[0_0_8px_rgba(251,191,36,0.42)]",
    error: "bg-[#f87171] shadow-[0_0_8px_rgba(248,113,113,0.45)]",
    muted: "bg-white/25",
  };

  return (
    <span
      title={title}
      className={cn("inline-block h-[7px] w-[7px] shrink-0 rounded-full", styles[variant], className)}
      aria-hidden="true"
    />
  );
}
