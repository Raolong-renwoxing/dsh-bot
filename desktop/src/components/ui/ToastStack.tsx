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
      className="pointer-events-none fixed right-5 bottom-5 z-50 flex w-[348px] max-w-[calc(100vw-2rem)] flex-col gap-2.5"
      aria-live="polite"
    >
      {toasts.map((toast) => (
        <div
          key={toast.id}
          className={cn(
            "glass-modal pointer-events-auto animate-modal-enter flex items-start gap-3 rounded-[18px] p-3.5 text-left",
            toast.tone === "warning" && "border-[#fbbf24]/30 bg-[#1c1912]/90",
            toast.tone === "error" && "border-[#f87171]/30 bg-[#1c1315]/90"
          )}
        >
          <div className="mt-0.5 shrink-0">
            {toast.tone === "success" && <CheckCircle2 className="h-4 w-4 text-[#34d399]" />}
            {toast.tone === "warning" && <AlertTriangle className="h-4 w-4 text-[#fbbf24]" />}
            {toast.tone === "error" && <AlertTriangle className="h-4 w-4 text-[#f87171]" />}
            {toast.tone === "info" && <Bell className="h-4 w-4 text-[#7cc4ff]" />}
          </div>
          <div className="min-w-0 flex-1">
            <p className="text-[13.5px] font-medium text-[#f4f4f6]">{toast.title}</p>
            {toast.description && (
              <p className="mt-0.5 text-[12.5px] leading-relaxed text-[#f4f4f6]/62">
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
                className="mt-2 inline-flex items-center rounded-full bg-white/10 px-2.5 py-1 text-[12px] font-medium text-[#f4f4f6] transition-colors hover:bg-white/16"
              >
                {toast.actionLabel}
              </button>
            )}
          </div>
          <button
            type="button"
            onClick={() => onDismiss(toast.id)}
            className="rounded-lg p-1 text-[#f4f4f6]/44 transition-colors hover:bg-white/8 hover:text-[#f4f4f6]"
            aria-label="关闭通知"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      ))}
    </div>
  );
}
