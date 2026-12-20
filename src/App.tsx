import { useCallback, useEffect, useMemo, useState } from 'react'
import { LayoutDashboard, MessageSquare, Plus, Search, Settings, Sparkles, Users } from 'lucide-react'
import { api, isTauri } from './lib/api'
import { resolveAvatar } from './lib/avatars'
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
import { BotWorkspaceView, type BotTabId } from './views/BotWorkspaceView'
import { OverviewView } from './views/OverviewView'
import { WeComView } from './views/WeComView'
import { BotsView } from './views/BotsView'
import { SecurityLogsView } from './views/SecurityLogsView'
import './styles/app.css'

type TabId = 'workspace' | 'overview' | 'wecom' | 'bots' | 'security'

const SETTINGS_ITEMS: Array<{ id: Exclude<TabId, 'workspace'>; label: string; subtitle: string; icon: typeof LayoutDashboard }> = [
  { id: 'overview', label: '开始使用', subtitle: '四步就绪检查，配好后在企微里下指令控制 DSH', icon: LayoutDashboard },
  { id: 'wecom', label: '企微机器人', subtitle: '扫码添加机器人，在企微里收发消息', icon: MessageSquare },
  { id: 'bots', label: 'Bot 设置', subtitle: '每个 Bot 的模型、权限与控制范围', icon: Users },
  { id: 'security', label: '高级设置', subtitle: '使用人名单、运行策略与日志', icon: Settings },
]

function scrollToTranslatorCard() {
  window.setTimeout(() => {
    document.getElementById('translator-setup')?.scrollIntoView({ behavior: 'smooth', block: 'start' })
  }, 60)
}

export default function App() {
  const [tab, setTab] = useState<TabId>('workspace')
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null)
  const [workspaceTab, setWorkspaceTab] = useState<BotTabId>('chat')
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
  const [settingsOpen, setSettingsOpen] = useState(false)

  const showToast = useCallback((msg: string, isError = false) => {
    setToast({ msg, isError })
    setTimeout(() => setToast((prev) => (prev?.msg === msg ? null : prev)), 3200)
  }, [])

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
        api.listAuditLogs(300),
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

  const selectedBot = useMemo(
    () => bots.find((b) => b.id === selectedBotId) ?? bots.find((b) => b.isMain) ?? bots[0] ?? null,
    [bots, selectedBotId],
  )

  const openBot = useCallback((botId: string) => {
    setSelectedBotId(botId)
    setTab('workspace')
  }, [])

  const paletteItems = useMemo<PaletteItem[]>(() => {
    const items: PaletteItem[] = SETTINGS_ITEMS.map((t) => ({
      id: `tab:${t.id}`,
      group: '设置',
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
        title: '新建 Bot',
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
        group: '我的 Bot',
        title: b.name,
        subtitle: b.role,
        action: () => openBot(b.id),
      })
    }
    return items
  }, [bots, openBot])

  const currentSettings = SETTINGS_ITEMS.find((n) => n.id === tab)
  const executorOnline = dshStatus?.state === 'connected'

  const botStatus = (bot: BotProfile): { online: boolean; text: string } => {
    const bound = channels.filter((c) => c.defaultBotId === bot.id)
    const wecomOnline = bound.some((c) => c.state === 'connected')
    if (executorOnline && wecomOnline) return { online: true, text: bot.role || '随时待命' }
    if (bound.length === 0) return { online: false, text: '未绑定企微' }
    if (!executorOnline) return { online: false, text: '执行器离线' }
    return { online: false, text: '企微未连接' }
  }

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <div className="brand">
          <img className="brand-avatar" src={resolveAvatar(null).src} alt="DSH Bot" />
          <div>
            <div className="brand-title">DSH Bot</div>
            <div className="brand-sub">编程工具控制层</div>
          </div>
        </div>

        <div className="sidebar-section-head">
          <span>我的 Bot</span>
          <button
            type="button"
            className="icon-btn"
            aria-label="新建 Bot"
            onClick={() => {
              setTab('bots')
              setNewBotTrigger((n) => n + 1)
            }}
          >
            <Plus size={15} />
          </button>
        </div>

        <nav className="bot-list" aria-label="Bot 列表">
          {bots.length === 0 && (
            <p className="db-kpi-hint" style={{ padding: '4px 10px' }}>
              还没有 Bot，点右上角 + 新建一个。
            </p>
          )}
          {bots.map((bot) => {
            const status = botStatus(bot)
            const active = tab === 'workspace' && selectedBot?.id === bot.id
            return (
              <button
                key={bot.id}
                type="button"
                className={`bot-list-item ${active ? 'is-active' : ''}`}
                aria-pressed={active}
                onClick={() => openBot(bot.id)}
              >
                <span className="bot-list-avatar-wrap">
                  <img className="bot-list-avatar" src={resolveAvatar(bot.avatar.avatarId).src} alt="" />
                  <span className={`bot-status-dot ${status.online ? 'is-online' : ''}`} />
                </span>
                <span className="bot-list-text">
                  <span className="bot-list-name">{bot.name}</span>
                  <span className="bot-list-status">{status.text}</span>
                </span>
              </button>
            )
          })}
        </nav>

        <div className="sidebar-footer">
          {settingsOpen && (
            <nav className="settings-menu" aria-label="设置">
              {SETTINGS_ITEMS.map((item) => {
                const Icon = item.icon
                return (
                  <button
                    key={item.id}
                    type="button"
                    className={`settings-link ${tab === item.id ? 'is-active' : ''}`}
                    onClick={() => {
                      setTab(item.id)
                      setSettingsOpen(false)
                    }}
                  >
                    <Icon size={14} /> {item.label}
                  </button>
                )
              })}
              <button
                type="button"
                className="settings-link"
                onClick={() => {
                  setPaletteOpen(true)
                  setSettingsOpen(false)
                }}
              >
                <Search size={14} /> 快速搜索
                <span className="db-kbd" style={{ marginLeft: 'auto' }}>Ctrl K</span>
              </button>
            </nav>
          )}
          <button
            type="button"
            className={`db-btn settings-toggle ${tab !== 'workspace' ? 'is-active' : ''}`}
            style={{ width: '100%', justifyContent: 'flex-start' }}
            aria-expanded={settingsOpen}
            onClick={() => setSettingsOpen((v) => !v)}
          >
            <Settings size={14} /> 设置
          </button>
          <div className="db-kpi-hint" style={{ padding: '0 4px', display: 'flex', justifyContent: 'space-between' }}>
            <span className="db-row" style={{ gap: 4 }}>
              <Sparkles size={11} /> 自然语言转控制命令
            </span>
            <span>v0.2.0</span>
          </div>
        </div>
      </aside>

      <main className="main-area">
        {currentSettings && (
          <header className="topbar">
            <div>
              <div className="topbar-title">{currentSettings.label}</div>
              <div className="topbar-sub">{currentSettings.subtitle}</div>
            </div>
          </header>
        )}

        <div className="content-scroll">
          {!isTauri() && (
            <div className="db-alert db-alert-warn" style={{ marginBottom: 14 }}>
              当前是浏览器预览，配置不会保存；请在桌面应用里打开使用。
            </div>
          )}

          {tab === 'workspace' &&
            (selectedBot ? (
              <BotWorkspaceView
                key={`${selectedBot.id}-${workspaceTab}`}
                bot={selectedBot}
                bots={bots}
                channels={channels}
                overview={overview}
                dshStatus={dshStatus}
                mcpStatus={mcpStatus}
                dshLogs={dshLogs}
                memories={memories}
                schedules={schedules}
                logs={logs}
                policy={policy}
                translator={translator}
                onRefresh={refreshAll}
                onToast={showToast}
                onJump={(next) => setTab(next)}
                onEditBot={() => setTab('bots')}
                initialTab={workspaceTab}
              />
            ) : (
              <div className="quiet-col" style={{ maxWidth: 560, margin: '64px auto' }}>
                <p className="quiet-lead">还没有 Bot。先完成连接，再新建一个 Bot，企微指令就能经它控制 DSH。</p>
                <div className="db-row">
                  <button type="button" className="db-btn db-btn-primary" onClick={() => setTab('overview')}>
                    开始使用
                  </button>
                  <button
                    type="button"
                    className="db-btn"
                    onClick={() => {
                      setTab('bots')
                      setNewBotTrigger((n) => n + 1)
                    }}
                  >
                    新建 Bot
                  </button>
                </div>
              </div>
            ))}

          {tab === 'overview' && (
            <OverviewView
              overview={overview}
              policy={policy}
              translator={translator}
              translatorError={translatorError}
              onJump={(next) => {
                  if (next === 'dsh' || next === 'memory' || next === 'schedules') {
                    setWorkspaceTab(next === 'dsh' ? 'executor' : next)
                    setTab('workspace')
                  } else {
                    setTab(next as TabId)
                  }
                }}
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

          {tab === 'wecom' && (
            <WeComView channels={channels} bots={bots} onRefresh={refreshAll} onToast={showToast} openQrTrigger={qrTrigger} />
          )}

          {tab === 'bots' && (
            <BotsView
              bots={bots}
              catalogs={catalogs}
              onRefresh={refreshAll}
              onToast={showToast}
              openCreateTrigger={newBotTrigger}
              onOpenBotMemory={(botId) => openBot(botId)}
            />
          )}

          {tab === 'security' && (
            <SecurityLogsView policy={policy} logs={logs} onRefresh={refreshAll} onToast={showToast} />
          )}
        </div>
      </main>

      <CommandPalette open={paletteOpen} items={paletteItems} onClose={() => setPaletteOpen(false)} />

      {toast && <div className={`db-toast ${toast.isError ? 'db-toast-err' : ''}`}>{toast.msg}</div>}
    </div>
  )
}
