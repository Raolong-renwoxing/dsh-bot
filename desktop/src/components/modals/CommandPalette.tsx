import { useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Bell,
  Folder,
  MessageSquare,
  Moon,
  Plus,
  Power,
  RotateCw,
  Search,
  Settings,
  Sparkles,
  Sun,
} from "lucide-react";
import { BotAvatar } from "@/components/ui/BotAvatar";
import { ModalDialog } from "@/components/ui/ModalDialog";
import { useEyeCareTheme } from "@/lib/theme";
import { cn, TASK_STATUS_META } from "@/lib/utils";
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

export function CommandPalette() {
  const {
    connectionMode,
    commandPaletteOpen,
    setCommandPaletteOpen,
    tasks,
    workspaceWorkers,
    selectSession,
    openSettings,
    restartDaemon,
    simulateApprovalNotification,
    simulateNetworkErrorCard,
    clearActiveChatToEmptyDemo,
  } = useChaoBot();

  const { theme, toggleTheme } = useEyeCareTheme();
  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const lastCompositionEndAtRef = useRef<number | null>(null);

  useEffect(() => {
    if (commandPaletteOpen) {
      setQuery("");
      setSelectedIndex(0);
      window.requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [commandPaletteOpen]);

  const items = useMemo<PaletteItem[]>(() => {
    const close = () => setCommandPaletteOpen(false);
    const list: PaletteItem[] = [
      {
        id: "session-chaobot",
        group: "快速切换",
        title: "ChaoBot 主管家",
        subtitle: "自然语言交代任务与追问",
        keywords: "chaobot master main zhuguan",
        icon: <BotAvatar kind="chaobot" size="sm" />,
        run: () => {
          selectSession("chaobot", { focusComposer: true });
          close();
        },
      },
      ...workspaceWorkers.map((ws) => ({
        id: `new-session-${ws.key}`,
        group: "新建会话",
        title: `在 ${ws.displayName} 新建会话`,
        subtitle: ws.path,
        keywords: `new create xinjian ${ws.displayName} ${ws.name} ${ws.path}`,
        icon: <Plus className="h-4 w-4 text-[var(--accent)]" />,
        run: () => {
          selectSession(ws.key, { focusComposer: true });
          close();
        },
      })),
      ...workspaceWorkers
        .filter((ws) => ws.sessions.length > 0)
        .map((ws) => ({
          id: `workspace-${ws.key}`,
          group: "继续最近会话",
          title: `${ws.displayName} · ${ws.sessions[0].title}`,
          subtitle: `${ws.sessions.length} 个会话 · ${ws.path}`,
          keywords: `workspace continue ${ws.displayName} ${ws.name} ${ws.path}`,
          icon: <Folder className="h-4 w-4 text-[var(--on-surface-variant)]" />,
          run: () => {
            selectSession(getPreferredWorkspaceSessionId(ws), { focusComposer: true });
            close();
          },
        })),
      ...tasks
        .filter((t) => workspaceWorkers.some((ws) => ws.sessions.some((item) => item.id === t.id)))
        .map((t) => ({
          id: `session-${t.id}`,
          group: "已有会话",
          title: t.title,
          subtitle: `${t.id} · ${t.projectName} · ${TASK_STATUS_META[t.status].label}`,
          keywords: `${t.id} ${t.title} ${t.projectName} ${t.branchName ?? ""}`,
          icon: <BotAvatar kind={t.worker} size="sm" />,
          run: () => {
            selectSession(t.id, { focusComposer: true });
            close();
          },
        })),
      ...workspaceWorkers.flatMap((ws) =>
        ws.sessions
          .filter((item) => item.kind === "dsh_session")
          .map((item) => ({
            id: `session-${item.id}`,
            group: "已有会话",
            title: item.title,
            subtitle: `${ws.displayName} · ${item.nativeSessionId}`,
            keywords: `${item.nativeSessionId} ${item.title} ${ws.displayName} dsh`,
            icon: <BotAvatar kind="dsh" size="sm" />,
            run: () => {
              selectSession(item.id, { focusComposer: true });
              close();
            },
          }))
      ),
      {
        id: "open-settings",
        group: "设置与外观",
        title: "打开设置",
        subtitle: "大模型 / 企业微信 / DSH 桌面端 / 安全审批与诊断",
        keywords: "settings config model wecom tools safety",
        icon: <Settings className="h-4 w-4 text-[var(--on-surface)]/76" />,
        run: () => {
          openSettings("model", false);
          close();
        },
      },
      {
        id: "toggle-theme",
        group: "设置与外观",
        title: theme === "warm-dark" ? "切换为暖纸护眼浅色" : "切换为暖墨护眼深色",
        subtitle: "切换护眼配色主题",
        keywords: "theme dark light eyecare zhuti qianse shense",
        icon:
          theme === "warm-dark" ? (
            <Sun className="h-4 w-4 text-[var(--on-surface-variant)]" />
          ) : (
            <Moon className="h-4 w-4 text-[var(--on-surface-variant)]" />
          ),
        run: () => {
          toggleTheme();
          close();
        },
      },
      {
        id: "open-wizard",
        group: "设置与外观",
        title: "打开 4 步开箱配置向导",
        subtitle: "重新检查大模型、企微、DSH 与安全审批",
        keywords: "wizard onboarding guide",
        icon: <Sparkles className="h-4 w-4 text-[var(--accent)]" />,
        run: () => {
          openSettings("model", true);
          close();
        },
      },
      {
        id: "restart-daemon",
        group: "设置与外观",
        title: "刷新本机后端连接",
        subtitle: "重新检查 127.0.0.1 服务状态",
        keywords: "restart daemon refresh",
        icon: <RotateCw className="h-4 w-4 text-[var(--on-surface)]/76" />,
        run: () => {
          void restartDaemon();
          close();
        },
      },
    ];

    if (window.__TAURI_INTERNALS__ && navigator.userAgent.includes("Windows")) {
      list.push({
        id: "quit-background",
        group: "应用",
        title: "退出 ChaoBot 和后台",
        subtitle: "停止本机服务并清除未发送的草稿",
        keywords: "quit exit stop 退出 后台",
        icon: <Power className="h-4 w-4 text-[var(--coral)]" />,
        run: () => {
          if (!window.confirm("退出将中断后台任务并清除未发送的草稿。确定退出？")) return;
          void window.__TAURI_INTERNALS__!.invoke("quit_background").catch(() =>
            window.alert("未能退出后台，请检查本机服务。")
          );
        },
      });
    }

    if (connectionMode === "demo") {
      list.push(
        {
          id: "demo-approval",
          group: "预览演示",
          title: "模拟高风险审批卡片",
          subtitle: "预览审批拦截卡片与跳转体验",
          keywords: "demo approval notification test",
          icon: <Bell className="h-4 w-4 text-[var(--amber)]" />,
          run: () => {
            simulateApprovalNotification();
            close();
          },
        },
        {
          id: "demo-error",
          group: "预览演示",
          title: "模拟网络/密钥异常报错卡",
          subtitle: "预览报错卡与跳转设置修复",
          keywords: "demo error card coral test",
          icon: <AlertTriangle className="h-4 w-4 text-[var(--coral)]" />,
          run: () => {
            simulateNetworkErrorCard();
            close();
          },
        },
        {
          id: "demo-empty",
          group: "预览演示",
          title: "预览空白页与示例预填",
          subtitle: "清空主对话流查看空白页示例",
          keywords: "demo empty state starter",
          icon: <MessageSquare className="h-4 w-4 text-[var(--on-surface-variant)]" />,
          run: () => {
            clearActiveChatToEmptyDemo();
            close();
          },
        }
      );
    }

    return list;
  }, [
    clearActiveChatToEmptyDemo,
    connectionMode,
    openSettings,
    restartDaemon,
    selectSession,
    setCommandPaletteOpen,
    simulateApprovalNotification,
    simulateNetworkErrorCard,
    tasks,
    theme,
    toggleTheme,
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

  return (
    <ModalDialog
      open={commandPaletteOpen}
      onClose={() => setCommandPaletteOpen(false)}
      ariaLabel="快捷命令面板"
      alignTop
      className="w-[min(35rem,calc(100dvw-1.5rem))]"
    >
      <div className="glass-modal flex max-h-[min(80dvh,32rem)] w-full flex-col overflow-hidden rounded-[var(--r-modal)]">
        <div className="flex items-center gap-3 border-b border-[var(--hairline)] px-4 py-3">
          <Search className="h-4 w-4 shrink-0 text-[var(--on-surface-muted)]" />
          <input
            ref={inputRef}
            id="cmdk-search-input"
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onCompositionEnd={(e) => {
              lastCompositionEndAtRef.current = e.timeStamp;
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSelectedIndex((i) => Math.min(filtered.length - 1, i + 1));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSelectedIndex((i) => Math.max(0, i - 1));
              } else if (e.key === "Enter" && filtered[selectedIndex]) {
                e.preventDefault();
                const nearCompositionEnd =
                  lastCompositionEndAtRef.current !== null &&
                  Math.abs(e.timeStamp - lastCompositionEndAtRef.current) < 50;
                if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229 || nearCompositionEnd) {
                  return;
                }
                filtered[selectedIndex].run();
              }
            }}
            placeholder="搜索会话、选择工作区新建，或打开设置…"
            className="min-w-0 flex-1 bg-transparent text-[length:var(--fs-base)] text-[var(--on-surface)] placeholder:text-[var(--on-surface-muted)] focus:outline-none"
          />
          <kbd className="shrink-0 rounded-[var(--r-xs)] border border-[var(--hairline)] bg-[var(--surface-dim)] px-1.5 py-0.5 font-mono text-[length:var(--fs-2xs)] text-[var(--on-surface-muted)]">
            ESC
          </kbd>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto p-2">
          {filtered.length === 0 ? (
            <div className="py-10 text-center text-[length:var(--fs-sm)] text-[var(--on-surface-muted)]">
              没有匹配的会话或命令
            </div>
          ) : (
            filtered.map((item, idx) => {
              const showGroup = idx === 0 || filtered[idx - 1].group !== item.group;
              const isSelected = idx === selectedIndex;
              return (
                <div key={item.id}>
                  {showGroup && (
                    <div className="px-2.5 pt-2.5 pb-1 text-[length:var(--fs-2xs)] font-medium text-[var(--on-surface-muted)]">
                      {item.group}
                    </div>
                  )}
                  <button
                    type="button"
                    onMouseEnter={() => setSelectedIndex(idx)}
                    onClick={item.run}
                    className={cn(
                      "flex min-h-10 w-full items-center gap-3 rounded-[var(--r-sm)] px-2.5 py-2 text-left transition-colors",
                      isSelected ? "bg-white/[0.1]" : "hover:bg-[var(--surface-high)]"
                    )}
                  >
                    <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-[var(--r-sm)] bg-[var(--surface-dim)]">
                      {item.icon}
                    </div>
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-[length:var(--fs-sm)] font-medium text-[var(--on-surface)]">
                        {item.title}
                      </p>
                      {item.subtitle && (
                        <p className="truncate text-[length:var(--fs-xs)] text-[var(--on-surface-muted)]">
                          {item.subtitle}
                        </p>
                      )}
                    </div>
                  </button>
                </div>
              );
            })
          )}
        </div>
      </div>
    </ModalDialog>
  );
}
