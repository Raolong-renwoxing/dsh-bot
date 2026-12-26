import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  Folder,
  MessageCircleQuestion,
  Plus,
  RefreshCw,
  Settings,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { ScrollArea } from "@/components/ui/ScrollArea";
import { StatusDot, type DotVariant } from "@/components/ui/StatusDot";
import { cn, formatRelativeTime, TASK_STATUS_META } from "@/lib/utils";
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
    case "waiting_input":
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
  if (workspace.waitingApprovalCount > 0 || workspace.waitingInputCount > 0) return "approval";
  if (workspace.runningCount > 0) return "running";
  if (workspace.sessions.length > 0) return "online";
  return "muted";
}

interface BotSidebarProps {
  onNavigate?: () => void;
}

export function BotSidebar({ onNavigate }: BotSidebarProps) {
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
  } = useChaoBot();

  const selectSession = (id: string, focusComposer = false) => {
    activate(id, { focusComposer });
    onNavigate?.();
  };

  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});

  const needsAttention = useMemo(
    () =>
      tasks.filter(
        (t) =>
          (t.status === "waiting_approval" || t.status === "waiting_input") &&
          workspaceWorkers.some((w) => w.sessions.some((item) => item.id === t.id))
      ),
    [tasks, workspaceWorkers]
  );

  const current = resolveWorkspaceContext(activeSessionId, workspaceWorkers, tasks).workspace;
  const toggleWorkspace = (key: string) =>
    setCollapsed((prev) => ({ ...prev, [key]: !prev[key] }));

  useEffect(() => {
    if (!current) return;
    setCollapsed((prev) => (prev[current.key] ? { ...prev, [current.key]: false } : prev));
  }, [current?.key, activeSessionId]);

  const firstIssueService = useMemo(() => {
    if (connectionMode !== "live") return undefined;
    return health.services.find((s) => {
      if (s.id === "wecom" && !config.wecom.enabled) return false;
      return s.state === "warning" || s.state === "error";
    });
  }, [config.wecom.enabled, connectionMode, health.services]);

  const missingSetupItem = useMemo(() => {
    if (config.isConfigured) return undefined;
    if (!config.model.hasApiKey) {
      return { label: "配置主控模型", tab: "model" as const };
    }
    if (connectionMode === "live" && !dshBridge.connected) {
      return { label: "连接 DSH 桌面端", tab: "tools" as const };
    }
    return { label: "完成初始配置", tab: "model" as const };
  }, [config.isConfigured, config.model.hasApiKey, connectionMode, dshBridge.connected]);

  const isMasterSelected = activeView === "chat" && activeSessionId === "chaobot";

  return (
    <aside
      className="flex h-full w-[var(--sidebar-width)] max-w-[84dvw] shrink-0 flex-col border-r border-[var(--hairline)] select-none"
      style={{
        background: "var(--surface-sidebar)",
        backdropFilter: "blur(24px)",
        WebkitBackdropFilter: "blur(24px)",
      }}
      aria-label="Bot 会话列表"
    >
      <div className="px-3 pt-3.5 pb-2.5">
        <div className="mb-2.5 flex items-center justify-between px-1.5 max-md:pr-10">
          <div data-tauri-drag-region className="flex flex-1 items-center gap-2">
            <span className="text-[length:var(--fs-xs)] font-medium tracking-[0.04em] text-[var(--on-surface-muted)] uppercase">
              ChaoBot
            </span>
          </div>
        </div>

        <button
          id="nav-session-chaobot"
          type="button"
          onClick={() => selectSession("chaobot", true)}
          className={cn(
            "group relative flex w-full items-center gap-2.5 rounded-[var(--r-card)] p-2.5 text-left transition-all duration-150",
            isMasterSelected
              ? "bg-[var(--surface-active)] shadow-[inset_0_1px_0_rgba(255,255,255,0.09),inset_0_0_0_1px_rgba(255,255,255,0.10)]"
              : "hover:bg-[var(--surface-dim)]"
          )}
        >
          <div className="relative">
            <BotAvatar kind="chaobot" size="md" />
            <StatusDot
              variant={
                pendingApprovals.length > 0 || needsAttention.length > 0
                  ? "approval"
                  : connectionMode === "demo"
                    ? "warning"
                    : "online"
              }
              className="absolute -right-0.5 -bottom-0.5 ring-2 ring-[var(--surface-ring)]"
            />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-1.5">
              <span className="truncate text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                ChaoBot 主管家
              </span>
              {pendingApprovals.length > 0 && (
                <span className="tnum inline-flex min-h-[1.125rem] min-w-[1.125rem] items-center justify-center rounded-full bg-[var(--amber-bg)] px-1.5 py-0.5 text-[length:var(--fs-2xs)] leading-none font-medium text-[var(--amber)]">
                  {pendingApprovals.length}
                </span>
              )}
            </div>
            <p className="mt-0.5 truncate text-[length:var(--fs-xs)] text-[var(--on-surface-variant)]">
              自然语言交代任务与追问
            </p>
          </div>
        </button>
      </div>

      <ScrollArea
        showTopShadow
        showBottomShadow
        viewportClassName="px-3 pb-3"
      >
        {needsAttention.length > 0 && (
          <div className="mt-2 mb-3.5">
            <div className="mb-1.5 flex items-center justify-between px-2">
              <span className="inline-flex items-center gap-1.5 text-[length:var(--fs-2xs)] font-medium text-[var(--amber)]">
                <ShieldAlert className="h-3.5 w-3.5" />
                需要你处理
              </span>
              <span className="tnum text-[length:var(--fs-2xs)] text-[var(--amber)]/80">
                {needsAttention.length}
              </span>
            </div>
            <div className="flex flex-col gap-1">
              {needsAttention.map((task) => (
                <AttentionRow
                  key={task.id}
                  task={task}
                  selected={activeView === "chat" && activeSessionId === task.id}
                  onSelect={() => selectSession(task.id)}
                />
              ))}
            </div>
          </div>
        )}

        <div className="mt-1">
          <div className="mb-1.5 flex items-center justify-between px-2">
            <span className="text-[length:var(--fs-2xs)] font-medium text-[var(--on-surface-muted)]">
              工作区
            </span>
            {connectionMode === "live" && (
              <button
                type="button"
                title={dshBridge.connected ? "刷新工作区与会话" : "连接 DSH 桌面端"}
                aria-label={dshBridge.connected ? "刷新工作区与会话" : "连接 DSH 桌面端"}
                onClick={() => (dshBridge.connected ? refreshDshSessions() : openSettings("tools"))}
                className="inline-flex min-h-6 min-w-6 items-center justify-center rounded-[var(--r-xs)] p-1 text-[var(--on-surface-muted)] transition-colors hover:bg-[var(--surface-high)] hover:text-[var(--on-surface)]"
              >
                <RefreshCw className="h-3 w-3" />
              </button>
            )}
          </div>

          <div className="flex flex-col gap-1">
            {!workspaceWorkers.length ? (
              <p className="px-2 py-2 text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                暂无工作区，可在设置中检查 DSH 桥接或默认目录
              </p>
            ) : (
              workspaceWorkers.map((ws) => {
                const isExpanded = !collapsed[ws.key];
                const isNewSelected = activeView === "chat" && activeSessionId === ws.key;
                return (
                  <div key={ws.key}>
                    <div
                      className={cn(
                        "flex items-center rounded-[var(--r-sm)] transition-colors",
                        isNewSelected
                          ? "bg-[var(--surface-active)] text-[var(--on-surface)]"
                          : "hover:bg-[var(--surface-high)]"
                      )}
                    >
                      <button
                        type="button"
                        title={ws.path}
                        aria-expanded={isExpanded}
                        onClick={() => toggleWorkspace(ws.key)}
                        className="flex min-h-8 min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]"
                      >
                        <ChevronDown
                          size={13}
                          className={cn("shrink-0 text-[var(--on-surface-muted)] transition-transform", !isExpanded && "-rotate-90")}
                        />
                        <Folder size={14} className="shrink-0 text-[var(--on-surface-variant)]" />
                        <span className="truncate">{ws.displayName}</span>
                        {(ws.waitingApprovalCount > 0 || ws.waitingInputCount > 0 || ws.runningCount > 0) && (
                          <StatusDot variant={workspaceStatusToDot(ws)} />
                        )}
                      </button>
                      <button
                        type="button"
                        title={`在 ${ws.displayName} 新建会话`}
                        aria-label={`在 ${ws.displayName} 新建会话`}
                        onClick={() => selectSession(ws.key, true)}
                        className="flex min-h-8 min-w-8 items-center justify-center rounded-[var(--r-sm)] p-1.5 text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
                      >
                        <Plus size={14} />
                      </button>
                    </div>

                    {isExpanded && ws.sessions.length > 0 && (
                      <div className="mt-0.5 ml-4 flex flex-col gap-0.5 border-l border-[var(--hairline)] pl-1.5">
                        {ws.sessions.map((item) => {
                          const isSelected = activeView === "chat" && item.id === activeSessionId;
                          return (
                            <button
                              key={item.id}
                              type="button"
                              title={item.title}
                              aria-current={isSelected ? "page" : undefined}
                              onClick={() => selectSession(item.id, true)}
                              className={cn(
                                "flex min-h-8 w-full items-center gap-2 rounded-[var(--r-sm)] px-2 py-1.5 text-left text-[length:var(--fs-sm)] transition-colors",
                                isSelected
                                  ? "bg-[var(--surface-active)] text-[var(--on-surface)]"
                                  : "text-[var(--on-surface-variant)] hover:bg-[var(--surface-dim)]"
                              )}
                            >
                              <StatusDot
                                variant={
                                  item.kind === "task"
                                    ? taskStatusToDot(item.status)
                                    : item.active
                                      ? "running"
                                      : "muted"
                                }
                              />
                              <span className="min-w-0 flex-1 truncate">{item.title || "未命名会话"}</span>
                              {item.kind === "task" &&
                                (item.status === "waiting_approval" || item.status === "waiting_input") && (
                                  <span className="shrink-0 rounded-full bg-[var(--amber-bg)] px-1.5 py-0.5 text-[length:var(--fs-2xs)] leading-none font-medium text-[var(--amber)]">
                                    {TASK_STATUS_META[item.status].label}
                                  </span>
                                )}
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </div>
                );
              })
            )}
          </div>

          {connectionMode === "live" && dshSessionsError && (
            <p role="alert" className="mt-1.5 px-2 text-[length:var(--fs-2xs)] text-[var(--amber)]">
              {dshSessionsError}
            </p>
          )}
        </div>
      </ScrollArea>

      <div className="border-t border-[var(--hairline)] p-3">
        {missingSetupItem && (
          <button
            id="open-onboarding-btn"
            type="button"
            onClick={() => openSettings(missingSetupItem.tab, true)}
            className="mb-2 flex min-h-8 w-full items-center justify-center gap-1.5 rounded-[var(--r-sm)] border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2 py-1.5 text-[length:var(--fs-xs)] font-medium text-[var(--amber)] transition-opacity hover:opacity-90"
          >
            <Sparkles className="h-3.5 w-3.5 shrink-0" />
            <span className="truncate">待完成：{missingSetupItem.label}</span>
          </button>
        )}

        <div className="flex flex-wrap items-center justify-between gap-2">
          <button
            id="open-settings-btn"
            type="button"
            onClick={() => openSettings("model", false)}
            title="打开设置（模型 / 企微 / DSH / 主题与诊断）"
            className="inline-flex min-h-8 items-center gap-2 rounded-[var(--r-sm)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-3 py-1.5 text-[length:var(--fs-xs)] text-[var(--on-surface-variant)] transition-colors hover:bg-[var(--surface-active)] hover:text-[var(--on-surface)]"
            aria-label="打开设置"
          >
            <Settings className="h-3.5 w-3.5 shrink-0" />
            <span>设置</span>
          </button>

          {firstIssueService && (
            <button
              id="tool-status-capsule"
              type="button"
              onClick={() => openSettings(firstIssueService.fixTab ?? "tools", false)}
              title={`${firstIssueService.label}：${firstIssueService.detail}`}
              className="inline-flex min-h-7 min-w-0 items-center gap-1.5 rounded-full border border-[var(--amber-border)] bg-[var(--amber-bg)] px-2.5 py-1 text-[length:var(--fs-2xs)] font-medium text-[var(--amber)] transition-opacity hover:opacity-90"
            >
              <AlertTriangle className="h-3 w-3 shrink-0" />
              <span className="truncate">
                {firstIssueService.id === "dsh"
                  ? "DSH 待连入"
                  : `${firstIssueService.label} 异常`}
              </span>
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}

function AttentionRow({
  task,
  selected,
  onSelect,
}: {
  task: WorkerTask;
  selected: boolean;
  onSelect: () => void;
}) {
  const isQuestion = task.status === "waiting_input";
  return (
    <button
      id={`nav-session-${task.id}`}
      type="button"
      onClick={onSelect}
      className={cn(
        "group flex w-full items-center gap-2.5 rounded-[var(--r-md)] px-2.5 py-2 text-left transition-all duration-150",
        selected
          ? "bg-[var(--surface-active)] shadow-[inset_0_1px_0_rgba(255,255,255,0.08),inset_0_0_0_1px_rgba(255,255,255,0.09)]"
          : "bg-[var(--amber-bg)] shadow-[inset_0_0_0_1px_rgba(251,191,36,0.18)] hover:bg-[var(--amber-solid)]/[0.12]"
      )}
    >
      <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full bg-[var(--surface-input)] text-[var(--amber)]">
        {isQuestion ? (
          <MessageCircleQuestion className="h-3.5 w-3.5" />
        ) : (
          <ShieldAlert className="h-3.5 w-3.5" />
        )}
      </div>

      <div className="min-w-0 flex-1">
        <div className="flex items-center justify-between gap-1.5">
          <span className="truncate text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
            {task.title}
          </span>
          <span className="tnum shrink-0 text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
            {formatRelativeTime(task.updatedAt)}
          </span>
        </div>
        <div className="mt-0.5 flex items-center gap-1.5 text-[length:var(--fs-2xs)]">
          <span className="shrink-0 font-medium text-[var(--amber)]">
            {TASK_STATUS_META[task.status].label}
          </span>
          <span className="text-[var(--on-surface-muted)]">·</span>
          <span className="truncate text-[var(--on-surface-muted)]">{task.projectName}</span>
        </div>
      </div>
    </button>
  );
}
