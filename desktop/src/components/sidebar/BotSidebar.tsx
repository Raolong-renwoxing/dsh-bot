import { useEffect, useMemo, useState } from "react";
import {
  Folder,
  ChevronDown,
  Command,
  Moon,
  Plus,
  RefreshCw,
  Settings,
  ShieldAlert,
  Sparkles,
  Sun,
  Wifi,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { StatusDot, type DotVariant } from "@/components/ui/StatusDot";
import { useEyeCareTheme } from "@/lib/theme";
import { cn, formatRelativeTime, WORKER_META } from "@/lib/utils";
import {
  resolveWorkspaceContext,
  type WorkspaceWorker,
} from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";
import type { TaskStatus, WorkerTask } from "@/types/chaobot";

function taskStatusToDot(status: TaskStatus): DotVariant {
  switch (status) {
    case "running":
    case "queued":
      return "running";
    case "waiting_approval":
      return "approval";
    case "failed":
      return "error";
    case "completed":
      return "online";
    default:
      return "muted";
  }
}

function workspaceStatusToDot(workspace: WorkspaceWorker): DotVariant {
  if (workspace.waitingApprovalCount > 0) return "approval";
  if (workspace.runningCount > 0) return "running";
  if (workspace.sessions.length > 0) return "online";
  return "muted";
}

interface BotSidebarProps {
  onQuickDispatchOpen: () => void;
  onNavigate?: () => void;
}

export function BotSidebar({ onQuickDispatchOpen, onNavigate }: BotSidebarProps) {
  const {
    config,
    dshBridge,
    dshSessionsError,
    refreshDshSessions,
    connectionMode,
    activeView,
    activeSessionId,
    selectSession: activate,
    tasks,
    workspaceWorkers,
    health,
    pendingApprovals,
    openSettings,
    setCommandPaletteOpen,
  } = useChaoBot();

  const selectSession = (id: string) => { activate(id); onNavigate?.(); };
  const [expanded, setExpanded] = useState<Record<string, boolean>>({ dsh: true });
  const { theme, toggleTheme } = useEyeCareTheme();

  const needsAttention = tasks.filter(t => t.status === "waiting_approval" &&
    workspaceWorkers.some(w => w.sessions.some(item => item.id === t.id)));
  const current = resolveWorkspaceContext(activeSessionId, workspaceWorkers).workspace;
  const toggle = (key: string) => setExpanded(prev => ({ ...prev, [key]: !prev[key] }));
  useEffect(() => {
    if (!current) return;
    setExpanded(prev => ({ ...prev, [current.worker]: true, [current.key]: true }));
  }, [current?.key, activeSessionId]);

  const toolServices = useMemo(
    () => health.services.filter((s) => s.id === "wecom" || s.id === "dsh"),
    [health.services]
  );

  const firstUnhealthyService = useMemo(
    () => toolServices.find((s) => s.state === "warning" || s.state === "error"),
    [toolServices]
  );

  const wecomOnline = health.services.some((s) => s.id === "wecom" && s.latencyMs != null);
  const isMasterSelected = activeView === "chat" && activeSessionId === "chaobot";

  return (
    <aside
      className="flex h-full w-[276px] shrink-0 flex-col border-r border-[var(--hairline)] select-none"
      style={{
        background: "var(--surface-sidebar)",
        backdropFilter: "blur(24px)",
        WebkitBackdropFilter: "blur(24px)",
      }}
      aria-label="Bot 会话列表"
    >
      {/* Top Pinned ChaoBot Master Entry */}
      <div className="px-3 pt-3.5 pb-2.5">
        <div className="mb-2.5 flex items-center justify-between px-1.5 max-md:pr-10">
          <div data-tauri-drag-region className="flex flex-1 items-center gap-2">
            <span className="text-[12px] font-medium tracking-[0.04em] text-[var(--on-surface-muted)] uppercase">
              ChaoBot
            </span>
            <span className="inline-flex items-center gap-1 rounded-full bg-[var(--emerald-bg)] px-2 py-0.5 text-[11px] font-medium text-[var(--emerald)]">
              <Wifi className="h-2.5 w-2.5" />
              {config.wecom.enabled ? (wecomOnline ? "企微在线" : "企微未连接") : "仅本机"}
            </span>
          </div>
          <button
            id="sidebar-cmdk-btn"
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            title="快捷切换会话 (⌘K)"
            className="inline-flex items-center gap-1 rounded-lg border border-[var(--hairline)] bg-[var(--surface-dim)] px-1.5 py-0.5 font-mono text-[11px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
          >
            <Command className="h-2.5 w-2.5" />K
          </button>
        </div>

        <button
          id="nav-session-chaobot"
          type="button"
          onClick={() => selectSession("chaobot")}
          className={cn(
            "group relative flex w-full items-center gap-3 rounded-[16px] p-2.5 text-left transition-all duration-150",
            isMasterSelected
              ? "bg-[var(--surface-active)] shadow-[inset_0_1px_0_rgba(255,255,255,0.09),inset_0_0_0_1px_rgba(255,255,255,0.10)]"
              : "hover:bg-[var(--surface-dim)]"
          )}
        >
          <div className="relative">
            <BotAvatar kind="chaobot" size="md" />
            <StatusDot
              variant={pendingApprovals.length > 0 ? "approval" : "online"}
              className="absolute -right-0.5 -bottom-0.5 ring-2 ring-[var(--surface-ring)]"
            />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span className="truncate text-[14px] font-medium text-[var(--on-surface)]">ChaoBot 主管家</span>
              {pendingApprovals.length > 0 && (
                <span className="tnum inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-full bg-[var(--amber-bg)] px-1.5 text-[11px] font-medium text-[var(--amber)]">
                  {pendingApprovals.length}
                </span>
              )}
            </div>
            <p className="mt-0.5 truncate text-[12px] text-[var(--on-surface-variant)]">
              统一调度 · 企微/桌面同步
            </p>
          </div>
        </button>
      </div>

      {/* Scrollable Worker Contacts */}
      <div className="flex-1 overflow-y-auto px-3 pb-3">
        {/* Needs You First */}
        {needsAttention.length > 0 && (
          <div className="mt-2 mb-3.5">
            <div className="mb-1.5 flex items-center justify-between px-2">
              <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-[var(--amber)]">
                <ShieldAlert className="h-3.5 w-3.5" />
                需要你确认
              </span>
              <span className="tnum text-[11px] text-[var(--amber)]/80">{needsAttention.length}</span>
            </div>
            <div className="flex flex-col gap-1">
              {needsAttention.map((task) => (
                <WorkerRow
                  key={task.id}
                  task={task}
                  selected={activeView === "chat" && activeSessionId === task.id}
                  onSelect={() => selectSession(task.id)}
                  highlightAmber
                />
              ))}
            </div>
          </div>
        )}

        {/* Workspace Workers: 1 Worker Bot = 1 DSH Workspace */}
        <div className="mt-1">
          <div className="mb-1.5 flex items-center justify-between px-2">
            <span className="text-[11.5px] font-medium text-[var(--on-surface-muted)]">工作区</span>
            <div className="flex items-center gap-0.5">
              {connectionMode === "live" && (
                <button
                  type="button"
                  title={dshBridge.connected ? "刷新 DSH 工作区与会话" : "连接 DSH 桌面端"}
                  aria-label={dshBridge.connected ? "刷新 DSH 工作区与会话" : "连接 DSH 桌面端"}
                  onClick={() => (dshBridge.connected ? refreshDshSessions() : openSettings("tools"))}
                  className="inline-flex items-center justify-center rounded-md p-1 text-[var(--on-surface-muted)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
                >
                  <RefreshCw className="h-3 w-3" />
                </button>
              )}
              <button
                id="sidebar-new-task-btn"
                type="button"
                onClick={() => { selectSession("chaobot"); onQuickDispatchOpen(); }}
                title="派单给 DSH"
                className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
              >
                <Plus className="h-3 w-3" />
                派单
              </button>
            </div>
          </div>

          <div className="flex flex-col gap-1">
            <section>
              <button className="flex w-full items-center gap-2 rounded-xl p-2 text-sm font-medium hover:bg-[var(--surface-high)]"
                aria-expanded={!!expanded.dsh} onClick={() => toggle("dsh")}>
                <ChevronDown size={14} className={expanded.dsh ? "" : "-rotate-90"} />
                <BotAvatar kind="dsh" size="sm" />
                DeepSeek Harness
              </button>
              {expanded.dsh && !workspaceWorkers.length && (
                <p className="ml-8 py-1 text-xs text-[var(--on-surface-muted)]">暂无工作区</p>
              )}
              {expanded.dsh && workspaceWorkers.map(ws => (
                <div key={ws.key} className="ml-4">
                  <div className="flex items-center rounded-lg hover:bg-[var(--surface-high)]">
                    <button title={ws.path} aria-expanded={!!expanded[ws.key]} onClick={() => toggle(ws.key)}
                      className="flex min-w-0 flex-1 items-center gap-2 px-2 py-2 text-[13px]">
                      <ChevronDown size={13} className={expanded[ws.key] ? "" : "-rotate-90"} />
                      <Folder size={14} className="shrink-0" />
                      <span className="truncate">{ws.name}</span>
                      {ws.runningCount > 0 && <StatusDot variant={workspaceStatusToDot(ws)} />}
                    </button>
                    <button title={"在 " + ws.name + " 新建会话"} onClick={() => selectSession(ws.key)}
                      className="rounded-lg p-2 hover:bg-[var(--surface-active)]"><Plus size={14} /></button>
                  </div>
                  {expanded[ws.key] && <div className="ml-4 border-l border-[var(--hairline)] pl-1.5">
                    {ws.sessions.map(item => (
                      <button key={item.id} title={item.title} aria-current={item.id === activeSessionId}
                        onClick={() => selectSession(item.id)}
                        className={cn("flex w-full items-center gap-2 rounded-lg px-2 py-2 text-left text-[13px]",
                          item.id === activeSessionId ? "bg-[var(--surface-active)] text-[var(--on-surface)]" :
                          "text-[var(--on-surface-variant)] hover:bg-[var(--surface-dim)]")}>
                        <StatusDot variant={item.kind === "task" ? taskStatusToDot(item.status) : item.active ? "running" : "muted"} />
                        <span className="truncate">{item.title || "未命名会话"}</span>
                      </button>
                    ))}
                  </div>}
                </div>
              ))}
            </section>
          </div>

          {connectionMode === "live" && dshSessionsError && (
            <p role="alert" className="mt-1.5 px-2 text-[11.5px] text-[var(--amber)]">
              {dshSessionsError}
            </p>
          )}
        </div>

      </div>

      {/* Bottom Utility Rail: Avatar / Settings Gear / Tool Status Quick Capsule */}
      <div className="border-t border-[var(--hairline)] p-3">
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <div
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-[var(--hairline-strong)] bg-[var(--surface-high)] text-[12px] font-medium text-[var(--on-surface)]"
              title="本机用户"
            >
              R
            </div>
            <button
              id="open-settings-btn"
              type="button"
              onClick={() => openSettings("model", false)}
              title="打开设置（大模型 / 企业微信 / 本机工具 / 安全审批）"
              className="flex h-8 w-8 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-all hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
              aria-label="打开设置"
            >
              <Settings className="h-[15px] w-[15px]" />
            </button>
            <button
              id="toggle-eyecare-theme-btn"
              type="button"
              onClick={toggleTheme}
              title={theme === "warm-dark" ? "切换为暖纸护眼浅色" : "切换为暖墨护眼深色"}
              aria-label="切换护眼配色主题"
              className="flex h-8 w-8 items-center justify-center rounded-full border border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] transition-all hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
            >
              {theme === "warm-dark" ? (
                <Sun className="h-[15px] w-[15px]" />
              ) : (
                <Moon className="h-[15px] w-[15px]" />
              )}
            </button>
          </div>

          {/* Interactive Tool Status Quick Capsule */}
          <button
            id="tool-status-capsule"
            type="button"
            onClick={() =>
              openSettings(firstUnhealthyService?.fixTab ?? "tools", false)
            }
            title={
              firstUnhealthyService
                ? `${firstUnhealthyService.label}：${firstUnhealthyService.detail}（点击一键定位修复）`
                : "查看本机工具与企微配置"
            }
            className={cn(
              "inline-flex items-center gap-2 rounded-full border px-2.5 py-1.5 text-[11.5px] transition-all",
              firstUnhealthyService
                ? "border-[var(--amber-border)] bg-[var(--amber-bg)] text-[var(--amber)] hover:bg-[var(--amber-bg)]"
                : "border-[var(--hairline)] bg-[var(--surface-dim)] text-[var(--on-surface-variant)] hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
            )}
          >
            <span className="flex items-center gap-1.5">
              {toolServices.map((svc) => (
                <StatusDot
                  key={svc.id}
                  variant={
                    svc.state === "online"
                      ? "online"
                      : svc.state === "warning"
                      ? "warning"
                      : svc.state === "error"
                      ? "error"
                      : "muted"
                  }
                  title={`${svc.label} · ${svc.detail}`}
                />
              ))}
            </span>
            <span className="truncate font-medium">
              {firstUnhealthyService
                ? firstUnhealthyService.id === "dsh"
                  ? "DSH 待连入"
                  : `${firstUnhealthyService.label} 待配置`
                : "DSH 已连接"}
            </span>
          </button>
        </div>

        <button
          id="open-onboarding-btn"
          type="button"
          onClick={() => openSettings("model", true)}
          className="mt-2 flex w-full items-center justify-center gap-1.5 rounded-xl border border-[var(--hairline)] bg-[var(--surface-card)] py-1.5 text-[11.5px] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]/84"
        >
          <Sparkles className="h-3 w-3 text-[var(--accent)]" />
          打开 4 步开箱配置向导
        </button>
      </div>
    </aside>
  );
}

function WorkerRow({
  task,
  selected,
  onSelect,
  highlightAmber = false,
  muted = false,
}: {
  task: WorkerTask;
  selected: boolean;
  onSelect: () => void;
  highlightAmber?: boolean;
  muted?: boolean;
}) {
  const meta = WORKER_META[task.worker] ?? WORKER_META.dsh;

  return (
    <button
      id={`nav-session-${task.id}`}
      type="button"
      onClick={onSelect}
      className={cn(
        "group flex w-full items-center gap-2.5 rounded-[14px] px-2.5 py-2 text-left transition-all duration-150",
        selected
          ? "bg-[var(--surface-active)] shadow-[inset_0_1px_0_rgba(255,255,255,0.08),inset_0_0_0_1px_rgba(255,255,255,0.09)]"
          : highlightAmber
          ? "bg-[var(--amber-bg)] shadow-[inset_0_0_0_1px_rgba(251,191,36,0.18)] hover:bg-[var(--amber-solid)]/[0.12]"
          : "hover:bg-[var(--surface-dim)]",
        muted && "opacity-65 hover:opacity-95"
      )}
    >
      <div className="relative">
        <BotAvatar kind={task.worker} size="sm" />
        <StatusDot
          variant={taskStatusToDot(task.status)}
          className="absolute -right-0.5 -bottom-0.5 ring-2 ring-[var(--surface-ring)]"
        />
      </div>

      <div className="min-w-0 flex-1">
        <div className="flex items-center justify-between gap-1.5">
          <span className="truncate text-[13.5px] font-medium text-[var(--on-surface)]">{task.title}</span>
          <span className="tnum shrink-0 text-[11px] text-[var(--on-surface-muted)]">
            {formatRelativeTime(task.updatedAt)}
          </span>
        </div>
        <div className="mt-0.5 flex items-center gap-1.5">
          <span
            className="shrink-0 text-[11px] font-medium"
            style={{ color: meta.color }}
          >
            {meta.name}
          </span>
          <span className="text-[var(--on-surface-muted)]">·</span>
          <span className="truncate font-mono text-[11px] text-[var(--on-surface-muted)]">
            {task.branchName ?? task.projectName}
          </span>
        </div>
      </div>

      {task.unread && !selected && (
        <span className="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--accent)]" aria-hidden="true" />
      )}
    </button>
  );
}
