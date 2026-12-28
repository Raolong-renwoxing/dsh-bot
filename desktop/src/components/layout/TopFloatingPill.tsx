import { getCurrentWindow } from "@tauri-apps/api/window";
import { Command, Menu, Minus, RefreshCw, Square, X } from "lucide-react";
import { StatusDot } from "@/components/ui/StatusDot";
import { resolveAvatar } from "@/lib/avatars";
import { cn } from "@/lib/utils";
import { isTauriDesktop } from "@/services/platform";
import { useChaoBot } from "@/store/useChaoBotStore";

interface TopFloatingPillProps {
  onOpenMobileDrawer?: () => void;
}

export function TopFloatingPill({ onOpenMobileDrawer }: TopFloatingPillProps) {
  const {
    activeView,
    activeSessionId,
    connectionMode,
    reconnectDaemon,
    setCommandPaletteOpen,
  } = useChaoBot();

  const showMasterAvatar = activeView === "chat" && activeSessionId === "chaobot";
  const masterAvatar = resolveAvatar("whale-controller");

  return (
    <header
      data-tauri-drag-region
      className={cn(
        "select-none absolute inset-x-0 top-0 z-30 px-[var(--canvas-px)] pt-2.5",
        showMasterAvatar ? "chaobot-header-grid" : "chaobot-header-grid--compact"
      )}
    >
      {/* Top fade veil so scrolling content melts cleanly behind the floating bar and avatar */}
      <div
        aria-hidden="true"
        className={cn(
          "pointer-events-none absolute inset-x-0 top-0 -z-10",
          showMasterAvatar
            ? "h-[calc(var(--master-top-offset)+1rem)]"
            : "h-[calc(var(--topbar-height)+0.75rem)]"
        )}
        style={{
          background: showMasterAvatar
            ? "linear-gradient(to bottom, rgba(var(--surface-veil-rgb), 0.96) 36%, rgba(var(--surface-veil-rgb), 0.72) 70%, transparent)"
            : "linear-gradient(to bottom, rgba(var(--surface-veil-rgb), 0.96) 40%, rgba(var(--surface-veil-rgb), 0.62) 74%, transparent)",
        }}
      />

      {/* Left slot: narrow-viewport sidebar trigger or drag spacer */}
      <div data-tauri-drag-region className="flex min-w-0 items-center self-start pt-0.5">
        {onOpenMobileDrawer && (
          <button
            type="button"
            onClick={onOpenMobileDrawer}
            aria-label="打开会话列表"
            className="glass-surface pointer-events-auto flex min-h-8 min-w-8 items-center justify-center rounded-full p-1.5 text-[var(--on-surface)] transition-colors hover:bg-[var(--surface-active)] md:hidden"
          >
            <Menu className="h-4 w-4" aria-hidden="true" />
          </button>
        )}
      </div>

      {/* Center slot: Muse-style floating ChaoBot avatar + compact name pill (master chat only) */}
      {showMasterAvatar && (
        <div
          id="master-floating-avatar"
          data-tauri-drag-region
          className="chaobot-muse-cluster pointer-events-none flex flex-col items-center justify-self-center pt-0.5 select-none"
        >
          <div
            className="relative flex shrink-0 items-center justify-center overflow-hidden rounded-full"
            style={{
              width: "var(--muse-avatar-size)",
              height: "var(--muse-avatar-size)",
              backgroundColor: "#f5efe2",
              boxShadow:
                "0 0 0 1.5px var(--accent), 0 8px 20px -6px rgba(0, 0, 0, 0.48)",
            }}
          >
            <img
              src={masterAvatar.src}
              alt="ChaoBot"
              draggable={false}
              className="h-full w-full object-cover"
            />
          </div>
          <span className="chaobot-muse-pill relative z-10 -mt-2 inline-flex items-center rounded-full px-2.5 py-0.5 text-[length:var(--fs-2xs)] leading-tight font-medium text-[var(--on-surface)]">
            ChaoBot
          </span>
        </div>
      )}

      {/* Right-side compact utility pills */}
      <div
        className="pointer-events-auto flex min-w-0 items-center justify-end gap-1.5 justify-self-end pt-0.5 sm:gap-2"
        data-tauri-drag-region
      >
        <div className="chaobot-top-utility-pills flex items-center gap-1.5 sm:gap-2">
          <button
            id="connection-status-pill"
            type="button"
            onClick={() => void reconnectDaemon()}
            title={
              connectionMode === "live"
                ? "已连接本机 ChaoBot 后端 (127.0.0.1:8787)"
                : "未检测到本机服务，当前仅预览不会执行真实操作，点击重连 127.0.0.1"
            }
            aria-label={connectionMode === "live" ? "本机后端已连接，点击刷新" : "仅预览，不执行，点击重连"}
            className={
              connectionMode === "demo"
                ? "inline-flex min-h-8 items-center gap-1.5 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2.5 py-1 text-[length:var(--fs-xs)] font-medium text-[var(--amber)] transition-colors hover:opacity-90"
                : "glass-surface inline-flex min-h-8 items-center gap-1.5 rounded-full px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
            }
          >
            <StatusDot variant={connectionMode === "live" ? "online" : "warning"} />
            <span
              className={
                connectionMode === "demo"
                  ? "chaobot-pill-label-long whitespace-nowrap"
                  : "chaobot-pill-label-long hidden font-mono text-[length:var(--fs-2xs)] xl:inline"
              }
            >
              {connectionMode === "live" ? "127.0.0.1" : "仅预览，不执行"}
            </span>
            <RefreshCw className="h-3 w-3 shrink-0 opacity-65" aria-hidden="true" />
          </button>

          <button
            id="top-cmdk-btn"
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            title="搜索会话或快捷操作 (Ctrl+K)"
            aria-label="搜索会话或快捷操作"
            className="glass-surface inline-flex min-h-8 items-center gap-1 rounded-full px-2.5 py-1 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
          >
            <Command className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span className="font-mono text-[length:var(--fs-2xs)]">K</span>
          </button>
        </div>

        {isTauriDesktop() && (
          <div className="chaobot-window-controls ml-0.5 flex items-center border-l border-[var(--hairline)] pl-1 text-[var(--on-surface-variant)]">
            <button
              type="button"
              title="最小化"
              aria-label="最小化"
              onClick={() => void getCurrentWindow().minimize()}
              className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] p-1.5 hover:bg-[var(--surface-high)]"
            >
              <Minus size={14} aria-hidden="true" />
            </button>
            <button
              type="button"
              title="最大化或还原"
              aria-label="最大化或还原"
              onClick={() => void getCurrentWindow().toggleMaximize()}
              className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] p-1.5 hover:bg-[var(--surface-high)]"
            >
              <Square size={13} aria-hidden="true" />
            </button>
            <button
              type="button"
              title="关闭窗口，后台继续运行"
              aria-label="关闭窗口，后台继续运行"
              onClick={() => void getCurrentWindow().close()}
              className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] p-1.5 hover:bg-red-600 hover:text-white"
            >
              <X size={15} aria-hidden="true" />
            </button>
          </div>
        )}
      </div>
    </header>
  );
}
