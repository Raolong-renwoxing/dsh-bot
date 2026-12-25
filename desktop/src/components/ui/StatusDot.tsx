import { cn } from "@/lib/utils";

export type DotVariant = "online" | "running" | "approval" | "warning" | "error" | "muted";

interface StatusDotProps {
  variant: DotVariant;
  className?: string;
  title?: string;
}

export function StatusDot({ variant, className, title }: StatusDotProps) {
  const styles: Record<DotVariant, string> = {
    online: "bg-[var(--emerald)] shadow-[0_0_8px_rgba(110,194,148,0.42)]",
    running: "bg-[var(--emerald)] animate-dot-breathe",
    approval: "bg-[var(--amber)] animate-dot-amber",
    warning: "bg-[var(--amber)] shadow-[0_0_8px_rgba(223,178,98,0.38)]",
    error: "bg-[var(--coral)] shadow-[0_0_8px_rgba(223,125,119,0.40)]",
    muted: "bg-[var(--on-surface-muted)]/45",
  };

  return (
    <span
      title={title}
      className={cn("inline-block h-[7px] w-[7px] shrink-0 rounded-full", styles[variant], className)}
      aria-hidden="true"
    />
  );
}
