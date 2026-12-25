import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Bell,
  CalendarClock,
  MessageSquare,
  Plus,
  RotateCw,
  Search,
  Settings,
  Sparkles,
  Sun,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { cn, WORKER_META } from "@/lib/utils";
import { getPreferredWorkspaceSessionId } from "@/lib/workspaceWorkers";
import { useChaoBot } from "@/store/useChaoBotStore";

interface PaletteItem {
  id: string;
  group: string;
  title: string;
  subtitle?: string;
  keywords: string;
  icon: React.ReactNode;
  run: () => void;
}

interface CommandPaletteProps {
  onQuickDispatchOpen: () => void;
}

export function CommandPalette({ onQuickDispatchOpen }: CommandPaletteProps) {
  const {
    commandPaletteOpen,
    setCommandPaletteOpen,
    tasks,
    workspaceWorkers,
    selectSession,
    setActiveView,
    openSettings,
    restartDaemon,
    simulateApprovalNotification,
    simulateNetworkErrorCard,
    clearActiveChatToEmptyDemo,
  } = useChaoBot();

  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (commandPaletteOpen) {
      setQuery("");
      setSelectedIndex(0);
      window.setTimeout(() => inputRef.current?.focus(), 20);
    }
  }, [commandPaletteOpen]);

  const items = useMemo<PaletteItem[]>(() => {
    const close = () => setCommandPaletteOpen(false);
    const list: PaletteItem[] = [
      {
        id: "session-chaobot",
        group: "Bot 会话",
        title: "ChaoBot 主管家",
        subtitle: "全局调度与企微同步主对话",
        keywords: "chaobot master main zhuguan",
        icon: <BotAvatar kind="chaobot" size="sm" />,
        run: () => {
          selectSession("chaobot");
          close();
        },
      },
      ...workspaceWorkers.map((ws) => ({
        id: `workspace-${ws.key}`,
        group: "工作区 Worker",
        title: ws.name,
        subtitle: `${ws.sessions.length} 个会话 · ${ws.path}`,
        keywords: `workspace ${ws.name} ${ws.path}`,
        icon: <BotAvatar kind="dsh" size="sm" />,
        run: () => {
          selectSession(getPreferredWorkspaceSessionId(ws));
          close();
        },
      })),
      ...workspaceWorkers.flatMap((ws) =>
        ws.sessions
          .filter((item) => item.kind === "dsh_session")
          .map((item) => ({
            id: `session-${item.id}`,
            group: "DSH 原生会话",
            title: item.title,
            subtitle: `${ws.name} · ${item.nativeSessionId}`,
            keywords: `${item.nativeSessionId} ${item.title} ${ws.name} dsh`,
            icon: <BotAvatar kind="dsh" size="sm" />,
            run: () => {
              selectSession(item.id);
              close();
            },
          }))
      ),
      ...tasks.map((t) => ({
        id: `session-${t.id}`,
        group: t.archived ? "已归档会话" : "Bot 会话",
        title: t.title,
        subtitle: `${t.id} · ${(WORKER_META[t.worker] ?? WORKER_META.dsh).name} · ${t.branchName ?? t.projectName}`,
        keywords: `${t.id} ${t.title} ${t.worker} ${t.projectName} ${t.branchName ?? ""}`,
        icon: <BotAvatar kind={t.worker} size="sm" />,
        run: () => {
          selectSession(t.id);
          close();
        },
      })),
      {
        id: "act-dispatch",
        group: "快捷操作",
        title: "新建 DSH 桌面端任务派单",
        subtitle: "选择 DSH 桌面端工作区与隔离分支",
        keywords: "new task dispatch dsh desktop paidan",
        icon: <Plus className="h-4 w-4 text-[var(--accent)]" />,
        run: () => {
          selectSession("chaobot");
          onQuickDispatchOpen();
          close();
        },
      },
      {
        id: "view-today",
        group: "视图切换",
        title: "切换到「今日」总览",
        subtitle: "查看待审批项、今日交付与时间线",
        keywords: "today jinri overview",
        icon: <Sun className="h-4 w-4 text-[var(--amber)]" />,
        run: () => {
          setActiveView("today");
          close();
        },
      },
      {
        id: "view-routines",
        group: "视图切换",
        title: "切换到「例行」维护",
        subtitle: "管理定时巡检与自动化维护任务",
        keywords: "routines lixing cron schedule",
        icon: <CalendarClock className="h-4 w-4 text-[var(--emerald)]" />,
        run: () => {
          setActiveView("routines");
          close();
        },
      },
      {
        id: "open-settings",
        group: "配置与诊断",
        title: "打开设置浮层",
        subtitle: "大模型 / 企业微信 / 本机工具 / 安全审批",
        keywords: "settings config model wecom tools safety",
        icon: <Settings className="h-4 w-4 text-[var(--on-surface)]/76" />,
        run: () => {
          openSettings("model", false);
          close();
        },
      },
      {
        id: "open-wizard",
        group: "配置与诊断",
        title: "打开 4 步开箱配置向导",
        subtitle: "从大模型到安全审批一次跑通",
        keywords: "wizard onboarding guide",
        icon: <Sparkles className="h-4 w-4 text-[var(--accent)]" />,
        run: () => {
          openSettings("model", true);
          close();
        },
      },
      {
        id: "restart-daemon",
        group: "配置与诊断",
        title: "重启 ZeroClaw 后台守护进程",
        subtitle: "平滑重启并恢复企微 WebSocket 长连接",
        keywords: "restart daemon zeroclaw",
        icon: <RotateCw className="h-4 w-4 text-[var(--on-surface)]/76" />,
        run: () => {
          void restartDaemon();
          close();
        },
      },
      {
        id: "demo-approval",
        group: "状态演示",
        title: "模拟高风险审批与原生通知",
        subtitle: "验证琥珀色审批卡与点击通知直达会话",
        keywords: "demo approval notification test",
        icon: <Bell className="h-4 w-4 text-[var(--amber)]" />,
        run: () => {
          simulateApprovalNotification();
          close();
        },
      },
      {
        id: "demo-error",
        group: "状态演示",
        title: "模拟网络/Key 异常大白话报错卡",
        subtitle: "验证柔和珊瑚红报错卡与一键跳设置修复",
        keywords: "demo error card coral test",
        icon: <AlertTriangle className="h-4 w-4 text-[var(--coral)]" />,
        run: () => {
          simulateNetworkErrorCard();
          close();
        },
      },
      {
        id: "demo-empty",
        group: "状态演示",
        title: "预览首次空状态与 3 快捷胶囊",
        subtitle: "清空主对话流查看首次开箱空态",
        keywords: "demo empty state starter",
        icon: <MessageSquare className="h-4 w-4 text-[var(--on-surface-variant)]" />,
        run: () => {
          clearActiveChatToEmptyDemo();
          close();
        },
      },
    ];
    return list;
  }, [
    clearActiveChatToEmptyDemo,
    onQuickDispatchOpen,
    openSettings,
    restartDaemon,
    selectSession,
    setActiveView,
    setCommandPaletteOpen,
    simulateApprovalNotification,
    simulateNetworkErrorCard,
    tasks,
    workspaceWorkers,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    return items.filter(
      (i) =>
        i.title.toLowerCase().includes(q) ||
        (i.subtitle?.toLowerCase().includes(q) ?? false) ||
        i.keywords.toLowerCase().includes(q)
    );
  }, [items, query]);

  useEffect(() => {
    setSelectedIndex(0);
  }, [query]);

  if (!commandPaletteOpen) return null;

  return (
    <div
      className="animate-backdrop-enter fixed inset-0 z-50 flex items-start justify-center bg-black/58 px-4 pt-[14vh] backdrop-blur-[6px]"
      role="dialog"
      aria-modal="true"
      aria-label="快捷命令面板"
      onClick={(e) => {
        if (e.target === e.currentTarget) setCommandPaletteOpen(false);
      }}
    >
      <div className="glass-modal animate-modal-enter w-full max-w-[560px] overflow-hidden rounded-[22px]">
        <div className="flex items-center gap-3 border-b border-[var(--hairline)] px-4 py-3.5">
          <Search className="h-4 w-4 shrink-0 text-[var(--on-surface-muted)]" />
          <input
            ref={inputRef}
            id="cmdk-search-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSelectedIndex((i) => Math.min(filtered.length - 1, i + 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSelectedIndex((i) => Math.max(0, i - 1));
              } else if (e.key === "Enter" && filtered[selectedIndex]) {
                e.preventDefault();
                filtered[selectedIndex].run();
              } else if (e.key === "Escape") {
                setCommandPaletteOpen(false);
              }
            }}
            placeholder="模糊搜索会话、新建派单或跳转设置…"
            className="flex-1 bg-transparent text-[14.5px] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />
          <kbd className="rounded-md border border-[var(--hairline)] bg-[var(--surface-dim)] px-1.5 py-0.5 font-mono text-[11px] text-[var(--on-surface-muted)]">
            ESC
          </kbd>
        </div>

        <div className="max-h-[380px] overflow-y-auto p-2">
          {filtered.length === 0 ? (
            <div className="py-10 text-center text-[13.5px] text-[var(--on-surface-muted)]">
              没有匹配的会话或命令
            </div>
          ) : (
            filtered.map((item, idx) => {
              const showGroup = idx === 0 || filtered[idx - 1].group !== item.group;
              const isSelected = idx === selectedIndex;
              return (
                <div key={item.id}>
                  {showGroup && (
                    <div className="px-2.5 pt-2.5 pb-1 text-[11px] font-medium text-[var(--on-surface-muted)]">
                      {item.group}
                    </div>
                  )}
                  <button
                    type="button"
                    onMouseEnter={() => setSelectedIndex(idx)}
                    onClick={item.run}
                    className={cn(
                      "flex w-full items-center gap-3 rounded-[13px] px-2.5 py-2 text-left transition-colors",
                      isSelected ? "bg-white/[0.1]" : "hover:bg-[var(--surface-high)]"
                    )}
                  >
                    <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-[var(--surface-dim)]">
                      {item.icon}
                    </div>
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[13.5px] font-medium text-[var(--on-surface)]">
                        {item.title}
                      </p>
                      {item.subtitle && (
                        <p className="truncate text-[12px] text-[var(--on-surface-muted)]">{item.subtitle}</p>
                      )}
                    </div>
                  </button>
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
