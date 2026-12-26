import { resolveAvatar } from "@/lib/avatars";
import { cn, WORKER_META } from "@/lib/utils";
import type { WorkerKind } from "@/types/chaobot";

interface BotAvatarProps {
  kind: "chaobot" | WorkerKind;
  avatarId?: string;
  size?: "sm" | "md" | "lg";
  className?: string;
}

const DEFAULT_Q_AVATAR_BY_KIND: Record<"chaobot" | WorkerKind, string> = {
  chaobot: "whale-controller",
  dsh: "penguin-detective",
};

export function BotAvatar({ kind, avatarId, size = "md", className }: BotAvatarProps) {
  const dims =
    size === "lg"
      ? "h-11 w-11 rounded-[var(--r-card)]"
      : size === "md"
      ? "h-9 w-9 rounded-[var(--r-md)]"
      : "h-7 w-7 rounded-[var(--r-sm)]";

  const avatar = resolveAvatar(avatarId ?? DEFAULT_Q_AVATAR_BY_KIND[kind] ?? "penguin-detective");
  const ringColor = kind === "chaobot" ? "var(--accent)" : (WORKER_META[kind] ?? WORKER_META.dsh).color;

  return (
    <div
      className={cn(
        "relative flex shrink-0 items-center justify-center overflow-hidden select-none",
        dims,
        className
      )}
      style={{
        backgroundColor: "#f5efe2",
        boxShadow: `0 0 0 1.5px ${ringColor}, 0 4px 12px -4px rgba(0, 0, 0, 0.42)`,
      }}
      title={`${avatar.name} · ${avatar.role}`}
    >
      <img
        src={avatar.src}
        alt={avatar.name}
        draggable={false}
        className="h-full w-full object-cover"
      />
    </div>
  );
}
