import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauriDesktop } from "@/services/platform";
import { Command, RefreshCw, Minus, Square, X } from "lucide-react";
import { StatusDot } from "@/components/ui/StatusDot";

import { useChaoBot } from "@/store/useChaoBotStore";
export function TopFloatingPill() {
  const {
    connectionMode,
    reconnectDaemon,
    setCommandPaletteOpen,
  } = useChaoBot();

  return (
    <header data-tauri-drag-region className="select-none fixed top-0 right-0 left-[276px] z-30 flex items-center justify-between px-4 pt-3 max-md:left-0 max-md:pl-16">
      {/* Subtle obsidian top fade veil so scrolling content melts cleanly behind the floating pill */}
      <div
        aria-hidden="true"
        className="pointer-events-none fixed top-0 right-0 left-[276px] -z-10 h-20 max-md:left-0"
        style={{
          background:
            "linear-gradient(to bottom, rgba(var(--surface-veil-rgb), 0.96) 40%, rgba(var(--surface-veil-rgb), 0.62) 74%, transparent)",
        }}
      />

      {/* Left spacer for true optical centering */}
      <div data-tauri-drag-region className="min-w-10 flex-1 self-stretch max-md:hidden" />

      {/* Right-side compact utility pills */}
      <div className="pointer-events-auto flex flex-1 items-center justify-end gap-2 pl-4" data-tauri-drag-region>
        <button
          id="connection-status-pill"
          type="button"
          onClick={() => void reconnectDaemon()}
          title={
            connectionMode === "live"
              ? "已连接本机 ChaoBot 后端 (127.0.0.1:8787)"
              : "未检测到本机服务，当前仅预览不会执行真实操作，点击重连 127.0.0.1"
          }
          className={
            connectionMode === "demo"
              ? "inline-flex h-[34px] items-center gap-2 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-3 text-[12px] font-medium text-[var(--amber)] transition-colors hover:opacity-90"
              : "glass-surface inline-flex h-[34px] items-center gap-2 rounded-full px-3 text-[12px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
          }
        >
          <StatusDot variant={connectionMode === "live" ? "online" : "warning"} />
          <span className={connectionMode === "demo" ? "text-[12px]" : "hidden font-mono text-[11.5px] xl:inline"}>
            {connectionMode === "live" ? "127.0.0.1" : "仅预览，不执行"}
          </span>
          <RefreshCw className="h-3 w-3 opacity-65" />
        </button>

        <button
          id="top-cmdk-btn"
          type="button"
          onClick={() => setCommandPaletteOpen(true)}
          title="搜索会话或快捷操作 (Ctrl+K)"
          aria-label="搜索会话或快捷操作"
          className="glass-surface inline-flex h-[34px] items-center gap-1.5 rounded-full px-3 text-[12px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
        >
          <Command className="h-3 w-3" />
          <span className="font-mono text-[11.5px]">K</span>
        </button>
        {isTauriDesktop() && (
          <div className="ml-1 flex border-l border-[var(--hairline)] pl-1 text-[var(--on-surface-variant)]">
            <button title="最小化" onClick={() => void getCurrentWindow().minimize()} className="rounded-lg p-2.5 hover:bg-[var(--surface-high)]"><Minus size={14} /></button>
            <button title="最大化或还原" onClick={() => void getCurrentWindow().toggleMaximize()} className="rounded-lg p-2.5 hover:bg-[var(--surface-high)]"><Square size={13} /></button>
            <button title="隐藏到托盘" onClick={() => void getCurrentWindow().close()} className="rounded-lg p-2.5 hover:bg-red-600 hover:text-white"><X size={15} /></button>
          </div>
        )}
      </div>
    </header>
  );
}
