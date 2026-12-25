import { cn, WORKER_META } from "@/lib/utils";
import type { WorkerKind } from "@/types/chaobot";

interface BotAvatarProps {
  kind: "chaobot" | WorkerKind;
  size?: "sm" | "md" | "lg";
  className?: string;
}

export function BotAvatar({ kind, size = "md", className }: BotAvatarProps) {
  const dims =
    size === "lg"
      ? "h-12 w-12 rounded-[16px]"
      : size === "md"
      ? "h-9 w-9 rounded-[12px]"
      : "h-7 w-7 rounded-[9px]";

  if (kind === "chaobot") {
    return (
      <div
        className={cn(
          "relative flex shrink-0 items-center justify-center overflow-hidden select-none",
          dims,
          className
        )}
        style={{
          background:
            "radial-gradient(circle at 30% 25%, rgba(127,182,150,0.34), rgba(26,31,26,0.96) 72%)",
          boxShadow:
            "inset 0 1px 0 rgba(235,232,220,0.22), inset 0 0 0 1px rgba(127,182,150,0.38), 0 6px 16px -6px rgba(0,0,0,0.45)",
        }}
        aria-hidden="true"
      >
        <svg
          viewBox="0 0 24 24"
          className={size === "lg" ? "h-6 w-6" : size === "md" ? "h-[18px] w-[18px]" : "h-4 w-4"}
          fill="none"
        >
          <path
            d="M12 3.2L14.4 9.6L20.8 12L14.4 14.4L12 20.8L9.6 14.4L3.2 12L9.6 9.6L12 3.2Z"
            fill="url(#chaobot-sage-star)"
          />
          <circle cx="12" cy="12" r="2.2" fill="#161815" />
          <defs>
            <linearGradient id="chaobot-sage-star" x1="3" y1="3" x2="21" y2="21" gradientUnits="userSpaceOnUse">
              <stop stopColor="#E6F2EA" />
              <stop offset="1" stopColor="#7FB696" />
            </linearGradient>
          </defs>
        </svg>
      </div>
    );
  }

  const meta = WORKER_META[kind];

  return (
    <div
      className={cn(
        "relative flex shrink-0 items-center justify-center font-mono font-medium select-none",
        dims,
        className
      )}
      style={{
        backgroundColor: meta.bg,
        color: meta.color,
        boxShadow: "inset 0 1px 0 var(--specular-top), inset 0 0 0 1px var(--hairline-strong)",
      }}
      aria-hidden="true"
    >
      {kind === "claude" && (
        <svg
          viewBox="0 0 24 24"
          className={size === "sm" ? "h-3.5 w-3.5" : "h-4 w-4"}
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
        >
          <path d="M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6L5.6 18.4" />
        </svg>
      )}
      {kind === "codex" && (
        <svg
          viewBox="0 0 24 24"
          className={size === "sm" ? "h-3.5 w-3.5" : "h-4 w-4"}
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <polyline points="8 7 3 12 8 17" />
          <polyline points="16 7 21 12 16 17" />
          <line x1="13.5" y1="5" x2="10.5" y2="19" />
        </svg>
      )}
      {kind === "dsh" && (
        <svg
          viewBox="0 0 24 24"
          className={size === "sm" ? "h-3.5 w-3.5" : "h-4 w-4"}
          fill="none"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <polygon points="12 3 20 8 20 16 12 21 4 16 4 8 12 3" />
          <circle cx="12" cy="12" r="2.6" fill="currentColor" stroke="none" />
        </svg>
      )}
    </div>
  );
}
