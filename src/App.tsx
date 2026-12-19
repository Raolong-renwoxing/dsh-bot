import { useCallback, useEffect, useMemo, useState } from 'react'
import {
  LayoutDashboard,
  Plug,
  MessageSquare,
  Bot,
  Brain,
  Clock,
  ShieldCheck,
  Sparkles,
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
  TranslatorConfigView,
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
  { id: 'overview', label: '开始使用', subtitle: '四步就绪检查，配好就能在企微里派活', icon: LayoutDashboard },
  { id: 'dsh', label: '连接执行器', subtitle: '连接 dsh 执行器，它负责真正干活', icon: Plug },
  { id: 'wecom', label: '企微机器人', subtitle: '扫码添加机器人，在企微里收发消息', icon: MessageSquare },
  { id: 'bots', label: '助手人设', subtitle: '每个助手的性格、模型与权限', icon: Bot },
  { id: 'memory', label: '记忆', subtitle: '它记住的事，可读可改', icon: Brain },
  { id: 'schedules', label: '定时任务', subtitle: '到点自动干活，结果推回企微', icon: Clock },
  { id: 'security', label: '高级设置', subtitle: '使用人名单、运行策略与日志', icon: ShieldCheck },
]

function scrollToTranslatorCard() {
  window.setTimeout(() => {
    document
      .getElementById('translator-setup')
      ?.scrollIntoView({ behavior: 'smooth', block: 'start' })
  }, 60)
}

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
  const [translator, setTranslator] = useState<TranslatorConfigView | null>(null)
  const [translatorError, setTranslatorError] = useState<string | null>(null)
  const [toast, setToast] = useState<{ msg: string; isError?: boolean } | null>(null)
  const [paletteOpen, setPaletteOpen] = useState(false)
  const [qrTrigger, setQrTrigger] = useState(0)
  const [newBotTrigger, setNewBotTrigger] = useState(0)
  const [memBotFilter, setMemBotFilter] = useState<string | null>(null)

  const showToast = useCallback((msg: string, isError = false) => {
    setToast({ msg, isError })
    setTimeout(() => setToast((prev) => (prev?.msg === msg ? null : prev)), 3200)
  }, [])

  // Loaded separately from refreshAll's Promise.all: a translator config
  // failure must not take down the whole page.
  const refreshTranslator = useCallback(async () => {
    if (!isTauri()) return
    try {
      const cfg = await api.getTranslatorConfig()
      setTranslator(cfg)
      setTranslatorError(null)
    } catch (err) {
      setTranslatorError(err instanceof Error ? err.message : String(err))
    }
  }, [])

  const refreshAll = useCallback(async () => {
    if (!isTauri()) return
    void refreshTranslator()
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
  }, [showToast, refreshTranslator])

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
        title: '新建助手人设',
        action: () => {
          setTab('bots')
          setNewBotTrigger((n) => n + 1)
        },
      },
      {
        id: 'act:translator',
        group: '操作',
        title: '配置理解模型',
        subtitle: '选服务、粘贴 API Key',
        action: () => {
          setTab('overview')
          scrollToTranslatorCard()
        },
      },
    )
    for (const b of bots) {
      items.push({
        id: `bot:${b.id}`,
        group: '助手人设',
        title: `${b.avatar.emoji} ${b.name}`,
        subtitle: b.role,
        action: () => setTab('bots'),
      })
    }
    return items
  }, [bots])

  const currentNav = NAV_ITEMS.find((n) => n.id === tab) ?? NAV_ITEMS[0]
  const wecomOnline = channels.filter((c) => c.state === 'connected').length
  const translatorReady = Boolean(translator?.enabled && translator.hasApiKey)

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <div className="brand-mark">
            <Bot size={20} />
          </div>
          <div>
            <div className="brand-title">DSH Bot</div>
            <div className="brand-sub">在企微里指挥 dsh 干活</div>
          </div>
        </div>

        <div className="status-pills">
          <div className="pill" onClick={() => setTab('dsh')}>
            <div className="pill-left">
              <span className={`db-dot db-dot-${dshStatus?.state ?? 'disconnected'}`} />
              <span className="pill-label">执行器</span>
            </div>
            <span className="pill-val">
              {dshStatus?.state === 'connected' ? '在线' : dshStatus?.state === 'starting' ? '启动中' : '离线'}
            </span>
          </div>
          <div className="pill" onClick={() => setTab('wecom')}>
            <div className="pill-left">
              <span className={`db-dot ${wecomOnline > 0 ? 'db-dot-connected' : 'db-dot-disconnected'}`} />
              <span className="pill-label">企微机器人</span>
            </div>
            <span className="pill-val">{wecomOnline} / {channels.length} 在线</span>
          </div>
          <div
            className="pill"
            onClick={() => {
              setTab('overview')
              scrollToTranslatorCard()
            }}
          >
            <div className="pill-left">
              <span
                className={`db-dot ${
                  translatorReady
                    ? 'db-dot-connected'
                    : translatorError
                      ? 'db-dot-error'
                      : 'db-dot-starting'
                }`}
              />
              <span className="pill-label">理解模型</span>
            </div>
            <span className="pill-val">
              {translatorReady
                ? '已就绪'
                : translatorError
                  ? '读取失败'
                  : translator && !translator.enabled
                    ? '已关闭'
                    : '未配置'}
            </span>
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
            <span className="db-row" style={{ gap: 4 }}>
              <Sparkles size={11} /> 说人话，派活给执行器
            </span>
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
              当前是浏览器预览，配置不会保存；请在桌面应用里打开使用。
            </div>
          )}

          {tab === 'overview' && (
            <OverviewView
              overview={overview}
              policy={policy}
              translator={translator}
              translatorError={translatorError}
              onJump={(next) => setTab(next as TabId)}
              onOpenQr={() => {
                setTab('wecom')
                setQrTrigger((n) => n + 1)
              }}
              onNewBot={() => {
                setTab('bots')
                setNewBotTrigger((n) => n + 1)
              }}
              onTranslatorSaved={(cfg) => {
                setTranslator(cfg)
                setTranslatorError(null)
              }}
              onRetryTranslator={() => void refreshTranslator()}
              onToast={showToast}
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
