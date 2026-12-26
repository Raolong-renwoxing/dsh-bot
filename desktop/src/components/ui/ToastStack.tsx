import { AlertTriangle, Bell, CheckCircle2, X } from "lucide-react";
import { cn } from "@/lib/utils";

export interface AppToast {
  id: string;
  tone: "info" | "success" | "warning" | "error";
  title: string;
  description?: string;
  actionLabel?: string;
  onAction?: () => void;
}

interface ToastStackProps {
  toasts: AppToast[];
  onDismiss: (id: string) => void;
}

export function ToastStack({ toasts, onDismiss }: ToastStackProps) {
  if (toasts.length === 0) return null;

  return (
    <div
      className="pointer-events-none fixed right-4 bottom-4 z-50 flex w-[min(21.75rem,calc(100dvw-2rem))] flex-col gap-2.5"
      aria-live="polite"
    >
      {toasts.map((toast) => (
        <div
          key={toast.id}
          className={cn(
            "glass-modal pointer-events-auto animate-modal-enter flex items-start gap-3 rounded-[var(--r-modal)] p-3.5 text-left",
            toast.tone === "warning" && "border-[var(--amber-border)]",
            toast.tone === "error" && "border-[var(--coral-border)]"
          )}
        >
          <div className="mt-0.5 shrink-0">
            {toast.tone === "success" && <CheckCircle2 className="h-4 w-4 text-[var(--emerald)]" />}
            {toast.tone === "warning" && <AlertTriangle className="h-4 w-4 text-[var(--amber)]" />}
            {toast.tone === "error" && <AlertTriangle className="h-4 w-4 text-[var(--coral)]" />}
            {toast.tone === "info" && <Bell className="h-4 w-4 text-[var(--accent)]" />}
          </div>
          <div className="min-w-0 flex-1">
            <p className="text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">{toast.title}</p>
            {toast.description && (
              <p className="mt-0.5 text-[length:var(--fs-xs)] leading-relaxed text-[var(--on-surface-variant)]">
                {toast.description}
              </p>
            )}
            {toast.actionLabel && toast.onAction && (
              <button
                type="button"
                onClick={() => {
                  toast.onAction?.();
                  onDismiss(toast.id);
                }}
                className="mt-2 inline-flex min-h-7 items-center rounded-full bg-[var(--surface-active)] px-2.5 py-1 text-[length:var(--fs-xs)] font-medium text-[var(--on-surface)] transition-colors hover:opacity-90"
              >
                {toast.actionLabel}
              </button>
            )}
          </div>
          <button
            type="button"
            onClick={() => onDismiss(toast.id)}
            className="flex min-h-7 min-w-7 items-center justify-center rounded-[var(--r-xs)] p-1 text-[var(--on-surface-muted)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
            aria-label="关闭通知"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}
