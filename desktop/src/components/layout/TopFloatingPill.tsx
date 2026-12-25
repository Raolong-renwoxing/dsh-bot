import { Command, RefreshCw } from "lucide-react";
import { StatusDot } from "@/components/ui/StatusDot";
import { cn } from "@/lib/utils";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { MainView } from "@/types/chaobot";

const TABS: { id: MainView; label: string }[] = [
  { id: "chat", label: "对话" },
  { id: "today", label: "今日" },
  { id: "routines", label: "例行" },
];

export function TopFloatingPill() {
  const {
    activeView,
    setActiveView,
    pendingApprovals,
    connectionMode,
    reconnectDaemon,
    setCommandPaletteOpen,
  } = useChaoBot();

  const activeIndex = TABS.findIndex((t) => t.id === activeView);

  return (
    <header className="pointer-events-none fixed top-0 right-0 left-[276px] z-30 flex items-center justify-between px-5 pt-3.5 max-md:left-0">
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
      <div className="w-[152px] max-lg:hidden" />

      {/* Centered Frosted-Glass Segmented Capsule */}
      <nav
        aria-label="主视图切换"
        className="glass-surface pointer-events-auto relative inline-grid grid-cols-3 items-center rounded-full p-1"
      >
        {/* Spring-damped sliding thumb */}
        <span
          aria-hidden="true"
          className="pointer-events-none absolute top-1 bottom-1 left-1 w-[calc((100%-8px)/3)] rounded-full bg-[var(--surface-active)] shadow-[inset_0_1px_0_rgba(255,255,255,0.16)] transition-transform duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]"
          style={{ transform: `translateX(${activeIndex * 100}%)` }}
        />

        {TABS.map((tab) => {
          const isActive = activeView === tab.id;
          const showBadge = tab.id === "today" && pendingApprovals.length > 0;
          return (
            <button
              key={tab.id}
              id={`nav-view-${tab.id}`}
              type="button"
              onClick={() => setActiveView(tab.id)}
              className={cn(
                "relative z-10 inline-flex h-[32px] min-w-[78px] items-center justify-center gap-1.5 rounded-full px-4 text-[13.5px] font-medium transition-colors duration-150",
                isActive ? "text-[var(--on-surface)]" : "text-[var(--on-surface-variant)] hover:text-[var(--on-surface)]/90"
              )}
            >
              <span>{tab.label}</span>
              {showBadge && (
                <span className="tnum inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-[var(--amber-bg)] px-1 text-[10.5px] font-semibold text-[var(--amber)]">
                  {pendingApprovals.length}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      {/* Right-side compact utility pills */}
      <div className="pointer-events-auto flex items-center justify-end gap-2">
        <button
          id="connection-status-pill"
          type="button"
          onClick={() => void reconnectDaemon()}
          title={
            connectionMode === "live"
              ? "已连接本机 ZeroClaw 守护进程 (127.0.0.1:8787)"
              : "未检测到本机守护进程，当前为交互预览模式，点击重连 127.0.0.1"
          }
          className="glass-surface inline-flex h-[34px] items-center gap-2 rounded-full px-3 text-[12px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
        >
          <StatusDot variant={connectionMode === "live" ? "online" : "warning"} />
          <span className="font-mono text-[11.5px]">
            {connectionMode === "live" ? "127.0.0.1" : "预览模式"}
          </span>
          <RefreshCw className="h-3 w-3 opacity-55" />
        </button>

        <button
          id="top-cmdk-btn"
          type="button"
          onClick={() => setCommandPaletteOpen(true)}
          title="打开快捷命令面板 (⌘K / Ctrl+K)"
          className="glass-surface hidden h-[34px] items-center gap-1.5 rounded-full px-3 text-[12px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)] sm:inline-flex"
        >
          <Command className="h-3 w-3" />
          <span className="font-mono text-[11.5px]">K</span>
        </button>
      </div>
    </header>
  );
}
