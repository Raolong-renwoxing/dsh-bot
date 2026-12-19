import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  LayoutDashboard,
  Plug,
  MessageSquare,
  Bot,
  Brain,
  Clock,
  ShieldCheck,
  Search,
  RefreshCw,
} from 'lucide-react'
import { api, isTauri } from './lib/api'
import type {
  AppOverview,
  AuditEntry,
  BotProfile,
  CatalogsView,
  ChannelStatusSnapshot,
  DshStatusSnapshot,
  McpStatusSnapshot,
  MemoryEntryMeta,
  MergedScheduleEntry,
  PolicyConfig,
} from './lib/types'
import { CommandPalette, type PaletteItem } from './views/components/CommandPalette'
import { OverviewView } from './views/OverviewView'
import { DshConnectionView } from './views/DshConnectionView'
import { WeComView } from './views/WeComView'
import { BotsView } from './views/BotsView'
import { MemoryView } from './views/MemoryView'
import { SchedulesView } from './views/SchedulesView'
import { SecurityLogsView } from './views/SecurityLogsView'
import './styles/app.css'

type TabId = 'overview' | 'dsh' | 'wecom' | 'bots' | 'memory' | 'schedules' | 'security'

const NAV_ITEMS: Array<{ id: TabId; label: string; subtitle: string; icon: typeof LayoutDashboard }> = [
  { id: 'overview', label: '总览', subtitle: '运行状态、待办审批与快捷入口', icon: LayoutDashboard },
  { id: 'dsh', label: 'DSH 连接', subtitle: '托管启动 dsh web 或外部接入，零侵入 MCP 桥接', icon: Plug },
  { id: 'wecom', label: '企业微信', subtitle: '扫码一键创建机器人与长连接运维', icon: MessageSquare },
  { id: 'bots', label: '机器人', subtitle: '多 Bot 人设、SOUL.md 与工具组策略', icon: Bot },
  { id: 'memory', label: '记忆', subtitle: 'Orca 风格分层 Markdown 记忆', icon: Brain },
  { id: 'schedules', label: '定时任务', subtitle: '周期任务与企微主动推送绑定', icon: Clock },
  { id: 'security', label: '安全与日志', subtitle: '白名单、运行时策略与审计流水', icon: ShieldCheck },
]

export default function App() {
  const [tab, setTab] = useState<TabId>('overview')
  const [overview, setOverview] = useState<AppOverview | null>(null)
  const [dshStatus, setDshStatus] = useState<DshStatusSnapshot | null>(null)
  const [mcpStatus, setMcpStatus] = useState<McpStatusSnapshot | null>(null)
  const [dshLogs, setDshLogs] = useState<string[]>([])
  const [channels, setChannels] = useState<ChannelStatusSnapshot[]>([])
  const [bots, setBots] = useState<BotProfile[]>([])
  const [memories, setMemories] = useState<MemoryEntryMeta[]>([])
  const [schedules, setSchedules] = useState<MergedScheduleEntry[]>([])
  const [policy, setPolicy] = useState<PolicyConfig | null>(null)
  const [logs, setLogs] = useState<AuditEntry[]>([])
  const [catalogs, setCatalogs] = useState<CatalogsView | null>(null)
  const [toast, setToast] = useState<{ msg: string; isError?: boolean } | null>(null)
  const [paletteOpen, setPaletteOpen] = useState(false)
  const [qrTrigger, setQrTrigger] = useState(0)
  const [newBotTrigger, setNewBotTrigger] = useState(0)
  const [memBotFilter, setMemBotFilter] = useState<string | null>(null)

  const showToast = useCallback((msg: string, isError = false) => {
    setToast({ msg, isError })
    setTimeout(() => setToast((prev) => (prev?.msg === msg ? null : prev)), 3200)
  }, [])

  const refreshAll = useCallback(async () => {
    if (!isTauri()) return
    try {
      const [ov, ds, ms, dl, chs, bs, msList, sch, pol, aud, cat] = await Promise.all([
        api.getOverview(),
        api.getDshStatus(),
        api.getMcpStatus(),
        api.getDshLogs(),
        api.listChannels(),
        api.listBots(),
        api.listMemories(),
        api.listSchedules().catch(() => []),
        api.getPolicy(),
        api.listAuditLogs(100),
        api.listCatalogs(),
      ])
      setOverview(ov)
      setDshStatus(ds)
      setMcpStatus(ms)
      setDshLogs(dl)
      setChannels(chs)
      setBots(bs)
      setMemories(msList)
      setSchedules(sch)
      setPolicy(pol)
      setLogs(aud)
      setCatalogs(cat)
    } catch (err) {
      showToast(err instanceof Error ? err.message : String(err), true)
    }
  }, [showToast])

  useEffect(() => {
    void refreshAll()
    if (!isTauri()) return
    let unState: (() => void) | undefined
    let unLog: (() => void) | undefined
    void api.onStateChanged(() => void refreshAll()).then((u) => { unState = u })
    void api.onDshLog((line) => {
      setDshLogs((prev) => [...prev.slice(-249), line])
    }).then((u) => { unLog = u })
    return () => {
      unState?.()
      unLog?.()
    }
  }, [refreshAll])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        setPaletteOpen((v) => !v)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  const paletteItems = useMemo<PaletteItem[]>(() => {
    const items: PaletteItem[] = NAV_ITEMS.map((t) => ({
      id: `tab:${t.id}`,
      group: '页面',
      title: `跳转到「${t.label}」`,
      subtitle: t.subtitle,
      action: () => setTab(t.id),
    }))
    items.push(
      {
        id: 'act:qr',
        group: '操作',
        title: '扫码一键创建企微机器人',
        action: () => {
          setTab('wecom')
          setQrTrigger((n) => n + 1)
        },
      },
      {
        id: 'act:new-bot',
        group: '操作',
        title: '新建成员 Bot',
        action: () => {
          setTab('bots')
          setNewBotTrigger((n) => n + 1)
        },
      },
    )
    for (const b of bots) {
      items.push({
        id: `bot:${b.id}`,
        group: 'Bot',
        title: `${b.avatar.emoji} ${b.name}`,
        subtitle: b.role,
        action: () => setTab('bots'),
      })
    }
    return items
  }, [bots])

  const currentNav = NAV_ITEMS.find((n) => n.id === tab) ?? NAV_ITEMS[0]
  const wecomOnline = channels.filter((c) => c.state === 'connected').length

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">
            <Bot size={20} />
          </div>
          <div>
            <div className="brand-title">DSH Bot</div>
            <div className="brand-sub">Rust Desktop Console</div>
          </div>
        </div>

        <div className="status-pills">
          <div className="pill" onClick={() => setTab('dsh')}>
            <div className="pill-left">
              <span className={`db-dot db-dot-${dshStatus?.state ?? 'disconnected'}`} />
              <span className="pill-label">DSH 引擎</span>
            </div>
            <span className="pill-val">
              {dshStatus?.state === 'connected' ? '在线' : dshStatus?.state === 'starting' ? '启动中' : '离线'}
            </span>
          </div>
          <div className="pill" onClick={() => setTab('wecom')}>
            <div className="pill-left">
              <span className={`db-dot ${wecomOnline > 0 ? 'db-dot-connected' : 'db-dot-disconnected'}`} />
              <span className="pill-label">企业微信</span>
            </div>
            <span className="pill-val">{wecomOnline} / {channels.length}</span>
          </div>
        </div>

        <nav className="nav-list">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon
            const count =
              item.id === 'wecom'
                ? channels.length
                : item.id === 'bots'
                  ? bots.length
                  : item.id === 'memory'
                    ? memories.length
                    : undefined
            return (
              <button
                key={item.id}
                type="button"
                className={`nav-item ${tab === item.id ? 'is-active' : ''}`}
                onClick={() => setTab(item.id)}
              >
                <span className="nav-item-main">
                  <Icon size={15} />
                  <span>{item.label}</span>
                </span>
                {count !== undefined && count > 0 && <span className="nav-count">{count}</span>}
              </button>
            )
          })}
        </nav>

        <div className="sidebar-footer">
          <button className="db-btn" style={{ width: '100%', justifyContent: 'space-between' }} onClick={() => setPaletteOpen(true)}>
            <span className="db-row"><Search size={13} /> 快速搜索</span>
            <span className="db-kbd">Ctrl K</span>
          </button>
          <div className="db-kpi-hint" style={{ padding: '0 4px', display: 'flex', justifyContent: 'space-between' }}>
            <span>MCP {mcpStatus?.running ? `:${mcpStatus.port}` : '未启'}</span>
            <span>v0.2.0</span>
          </div>
        </div>
      </aside>

      <main className="main-area">
        <header className="topbar">
          <div>
            <div className="topbar-title">{currentNav.label}</div>
            <div className="topbar-sub">{currentNav.subtitle}</div>
          </div>
          <div className="db-row">
            <button className="db-btn db-btn-sm" onClick={() => void refreshAll()}>
              <RefreshCw size={12} /> 刷新
            </button>
          </div>
        </header>

        <div className="content-scroll">
          {!isTauri() && (
            <div className="db-alert db-alert-warn" style={{ marginBottom: 14 }}>
              当前在浏览器预览模式运行；请使用 Tauri 桌面窗口启动以连接 Rust 后台核心引擎。
            </div>
          )}

          {tab === 'overview' && (
            <OverviewView
              overview={overview}
              onJump={(next) => setTab(next as TabId)}
              onOpenQr={() => {
                setTab('wecom')
                setQrTrigger((n) => n + 1)
              }}
              onNewBot={() => {
                setTab('bots')
                setNewBotTrigger((n) => n + 1)
              }}
            />
          )}

          {tab === 'dsh' && (
            <DshConnectionView
              dshStatus={dshStatus}
              mcpStatus={mcpStatus}
              logs={dshLogs}
              onRefresh={refreshAll}
              onToast={showToast}
            />
          )}

          {tab === 'wecom' && (
            <WeComView
              channels={channels}
              bots={bots}
              onRefresh={refreshAll}
              onToast={showToast}
              openQrTrigger={qrTrigger}
            />
          )}

          {tab === 'bots' && (
            <BotsView
              bots={bots}
              catalogs={catalogs}
              onRefresh={refreshAll}
              onToast={showToast}
              openCreateTrigger={newBotTrigger}
              onOpenBotMemory={(botId) => {
                setMemBotFilter(botId)
                setTab('memory')
              }}
            />
          )}

          {tab === 'memory' && (
            <MemoryView
              memories={memories}
              bots={bots}
              onRefresh={refreshAll}
              onToast={showToast}
              initialBotFilter={memBotFilter}
            />
          )}

          {tab === 'schedules' && (
            <SchedulesView
              schedules={schedules}
              bots={bots}
              channels={channels}
              dshConnected={dshStatus?.state === 'connected'}
              onRefresh={refreshAll}
              onToast={showToast}
            />
          )}

          {tab === 'security' && (
            <SecurityLogsView
              policy={policy}
              logs={logs}
              onRefresh={refreshAll}
              onToast={showToast}
            />
          )}
        </div>
      </main>

      <CommandPalette open={paletteOpen} items={paletteItems} onClose={() => setPaletteOpen(false)} />

      {toast && (
        <div className={`db-toast ${toast.isError ? 'db-toast-err' : ''}`}>{toast.msg}</div>
      )}
    </div>
  )
}
