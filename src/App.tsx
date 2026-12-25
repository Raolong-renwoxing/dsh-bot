import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { CheckCircle2, PanelLeftClose, PanelLeftOpen, X } from 'lucide-react'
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
  PolicyConfig,
  TranslatorConfigView,
} from './lib/types'
import { CommandPalette, type PaletteItem } from './views/components/CommandPalette'
import { TitleBar, handleWindowDragMouseDown } from './views/components/TitleBar'
import { BotWorkspaceView, type BotTabId } from './views/BotWorkspaceView'
import { TranslatorSetupCard } from './views/TranslatorSetupCard'
import { WeComView } from './views/WeComView'
import { BotsView } from './views/BotsView'
import { SecurityLogsView } from './views/SecurityLogsView'
import './styles/app.css'
import './styles/agent.css'
import { AgentModels } from './views/AgentModels'
import { agent, active, editable, type AgentData } from './lib/agent'

const brandIcon = new URL('../src-tauri/icons/128x128.png', import.meta.url).href

type TabId = 'workspace' | 'overview' | 'wecom' | 'bots' | 'security'

const ASSISTANT = '__assistant__'
const SETTINGS_ITEMS = [
  { id: 'overview', label: '主控 Agent 设置', subtitle: '主聊天、长期记忆与兼容设置' },
  { id: 'wecom', label: '企业微信', subtitle: '绑定一个企业微信机器人，作为主助理的手机入口' },
  { id: 'bots', label: '执行配置', subtitle: '设置连接器的工作目录、执行模型和权限' },
  { id: 'security', label: '安全与日志', subtitle: '管理运行策略，查看审计记录' },
] as const

export default function App() {
  const [collapsed, setCollapsed] = useState(()=>window.innerWidth<1000)
  const [data,setData]=useState<AgentData>()
  const [drawer,setDrawer]=useState('')
  const [modelName,setModelName]=useState('')
  const taskSeq=useRef(0)
  const refreshTasks=useCallback(async()=>{
    if(!isTauri()) return
    const seq=++taskSeq.current
    const d=await agent.tasks()
    if(seq===taskSeq.current)setData(d)
  },[])
  const refreshModel=useCallback(()=>{
    if(isTauri())void agent.models('list').then(list=>setModelName(list.find(x=>x.active)?.model||'')).catch(()=>{})
  },[])

  useEffect(()=>{
    const narrow=window.matchMedia('(max-width: 740px)')
    const onResize=()=>{ if(narrow.matches)setCollapsed(true) }
    narrow.addEventListener('change',onResize)
    return ()=>narrow.removeEventListener('change',onResize)
  },[])
  const [light, setLight] = useState(() => typeof document !== 'undefined' && document.documentElement.dataset.theme === 'light')
  const toggleTheme = () => {
    const theme = light ? 'dark' : 'light'
    document.documentElement.dataset.theme = theme
    try { localStorage.setItem('dsh.theme', theme) } catch { /* Session only. */ }
    setLight(!light)
  }
  const [tab, setTab] = useState<TabId>('workspace')
  const [memoryBotId, setMemoryBotId] = useState<string | null>(ASSISTANT)
  const [workspaceTab, setWorkspaceTab] = useState<BotTabId>('chat')
  const [overview, setOverview] = useState<AppOverview | null>(null)
  const taskData=data && data.chatKey===(overview?.desktopChatKeys?.[ASSISTANT]??'__local__:single:desktop:__assistant__') ? data : undefined
  const tasks=taskData?.tasks??[]
  const [dshStatus, setDshStatus] = useState<DshStatusSnapshot | null>(null)
  const [mcpStatus, setMcpStatus] = useState<McpStatusSnapshot | null>(null)
  const [dshLogs, setDshLogs] = useState<string[]>([])
  const [channels, setChannels] = useState<ChannelStatusSnapshot[]>([])
  const [bots, setBots] = useState<BotProfile[]>([])
  const [memories, setMemories] = useState<MemoryEntryMeta[]>([])
  const [policy, setPolicy] = useState<PolicyConfig | null>(null)
  const [logs, setLogs] = useState<AuditEntry[]>([])
  const [catalogs, setCatalogs] = useState<CatalogsView | null>(null)
  const [translator, setTranslator] = useState<TranslatorConfigView | null>(null)
  const [translatorError, setTranslatorError] = useState<string | null>(null)
  const [toast, setToast] = useState<{ msg: string; isError?: boolean } | null>(null)
  const [paletteOpen, setPaletteOpen] = useState(false)
  const [qrTrigger, setQrTrigger] = useState(0)
  const drafts = useRef(new Map<string, string>())
  const refreshSequence = useRef(0)
  const appliedSequence = useRef(0)
  const refreshTimerRef = useRef<number | null>(null)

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
    const sequence = ++refreshSequence.current
    void refreshTranslator()
    void refreshTasks().catch(()=>{})
    refreshModel()
    // Fast local state & audit logs update immediately without waiting for slow DSH catalogs.
    void api.listCatalogs().then(setCatalogs).catch(() => {})
    const results = await Promise.allSettled([
      api.getOverview(),
      api.getDshStatus(),
      api.getMcpStatus(),
      api.getDshLogs(),
      api.listChannels(),
      api.listBots(),
      api.listMemories(),
      api.getPolicy(),
      api.listAuditLogs(300),
    ])
    if (sequence < appliedSequence.current) return
    appliedSequence.current = sequence
    const [ov, ds, ms, dl, chs, bs, msList, pol, aud] = results
    if (ov.status === 'fulfilled') setOverview(ov.value)
    if (ds.status === 'fulfilled') setDshStatus(ds.value)
    if (ms.status === 'fulfilled') setMcpStatus(ms.value)
    if (dl.status === 'fulfilled') setDshLogs(dl.value)
    if (chs.status === 'fulfilled') setChannels(chs.value)
    if (bs.status === 'fulfilled') setBots(bs.value)
    if (msList.status === 'fulfilled') setMemories(msList.value)
    if (pol.status === 'fulfilled') setPolicy(pol.value)
    if (aud.status === 'fulfilled') setLogs(aud.value)
    const firstErr = results.find((r): r is PromiseRejectedResult => r.status === 'rejected')
    if (firstErr) {
      const err = firstErr.reason
      showToast(err instanceof Error ? err.message : String(err), true)
    }
  }, [showToast, refreshTranslator])

  useEffect(() => {
    void refreshAll()
    if (!isTauri()) return
    let unState: (() => void) | undefined
    let unLog: (() => void) | undefined
    const scheduleRefresh = () => {
      if (refreshTimerRef.current !== null) return
      refreshTimerRef.current = window.setTimeout(() => {
        refreshTimerRef.current = null
        void refreshAll()
      }, 120)
    }
    void api.onStateChanged(reason=>{
      if(reason==='task-updated'){void refreshTasks().catch(()=>{});return}
      if(reason==='agent-models'){refreshModel();return}
      scheduleRefresh()
    }).then((u) => { unState = u })
    void api.onDshLog((line) => {
      setDshLogs((prev) => [...prev.slice(-249), line])
    }).then((u) => { unLog = u })
    return () => {
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current)
        refreshTimerRef.current = null
      }
      unState?.()
      unLog?.()
    }
  }, [refreshAll])

  useEffect(() => {
    if (window.matchMedia('(max-width: 740px)').matches) setCollapsed(true)
    if (tab !== 'wecom') setQrTrigger(0)
    document.querySelector('.content-scroll')?.scrollTo(0, 0)
  }, [tab, workspaceTab])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !document.querySelector('[role="dialog"]')) setCollapsed(true)
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault()
        if (!document.querySelector('[role="dialog"]') || paletteOpen) setPaletteOpen(!paletteOpen)
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [paletteOpen])

  const executor = bots.find(b => b.connectorId === 'dsh')
  const openWorkspace = useCallback((section: BotTabId, botId?: string) => {
    setMemoryBotId(botId ?? ASSISTANT)
    setWorkspaceTab(section)
    setTab('workspace')
    if (section === 'chat') { setDrawer(''); if(window.innerWidth<1000)setCollapsed(true) }
  }, [])

  const paletteItems = useMemo<PaletteItem[]>(() => [
    { id: 'chat', group: '对话', title: '主助理', action: () => openWorkspace('chat') },
    { id: 'executor', group: '设置', title: 'DSH 连接器', action: () => openWorkspace('executor') },
    ...SETTINGS_ITEMS.map(t => ({
      id: t.id, group: '设置', title: t.label, subtitle: t.subtitle, action: () => setTab(t.id),
    })),
    ...(channels.length ? [] : [{ id: 'qr', group: '设置', title: '扫码绑定企业微信', action: () => {
      setTab('wecom')
      setQrTrigger(n => n + 1)
    } }]),
  ], [openWorkspace, channels.length])

  const currentSettings = SETTINGS_ITEMS.find(n => n.id === tab)
  const executorOnline = dshStatus?.state === 'connected'
  const isChatMode = tab === 'workspace' && workspaceTab === 'chat'

  const session = overview?.desktopSessions?.find(s => s.botId === ASSISTANT)
  // Watch only the small session snapshot. Do not refetch logs, settings and catalogs on every tick.
  useEffect(() => {
    if (!isTauri() || !executorOnline || !isChatMode || !session) return
    let stopped = false
    let timer: number
    const tick = async () => {
      if (!document.hidden) {
        try {
          const sessions = await api.desktopSessions()
          if (!stopped) setOverview(prev => prev && { ...prev, desktopSessions: sessions })
        } catch { /* keep the last snapshot through a transient disconnect */ }
      }
      if (!stopped) schedule()
    }
    const schedule = () => { timer = window.setTimeout(tick, session.running || session.planPending ? 3000 : 15000) }
    schedule()
    return () => { stopped = true; window.clearTimeout(timer) }
  }, [isChatMode, executorOnline, session?.sessionId, session?.running, session?.planPending])

  return (
    <div className={`app-frame${collapsed ? ' is-collapsed' : ''}`}>
      <TitleBar />
      <div className="app-shell">
        {!collapsed && <button className="drawer-backdrop" aria-label="关闭导航" onClick={() => setCollapsed(true)} />}
        {!collapsed && (
          <aside className="sidebar" id="navigation">
            <div className="brand" onMouseDown={handleWindowDragMouseDown}>
              <span>DSH Bot</span>
              <button className="icon-btn collapse-btn" aria-label="收起侧栏" title="收起侧栏"
                aria-expanded="true" onClick={() => setCollapsed(true)}><PanelLeftClose size={19} /></button>
            </div>
            <div className="sidebar-scroll" onClick={e => {
              if ((e.target as Element).closest('button') && window.matchMedia('(max-width: 740px)').matches) setCollapsed(true)
            }}>
              <nav aria-label="对话">
                <button className="nav-link" aria-current={isChatMode ? 'page' : undefined}
                  onClick={() => openWorkspace('chat')}>主控对话</button>
                <button className="nav-link" onClick={()=>{openWorkspace('chat');setDrawer('all')}}>任务中心　{tasks.filter(t=>active(t)||editable(t)).length||''}</button>
                <button className="nav-link" onClick={()=>openWorkspace('memory')}>记忆</button>
                {tasks.length>0&&<div className="sidebar-section-head">最近任务</div>}
                {tasks.slice(0,6).map(t=><button className="nav-link ag-recent" key={t.id} title={t.plan.goal} onClick={()=>{openWorkspace('chat');setDrawer(t.id)}}>{active(t)?'● ':''}{t.plan.goal}</button>)}
              </nav>
              <div className="sidebar-section-head">设置</div>
              <nav aria-label="设置">
                {SETTINGS_ITEMS.filter(t => t.id !== 'bots').map(t => (
                  <button className="nav-link" key={t.id} aria-current={tab === t.id ? 'page' : undefined}
                    onClick={() => setTab(t.id)}>{t.label}</button>
                ))}
                <button className="nav-link" aria-current={tab === 'bots' || (tab === 'workspace' && workspaceTab === 'executor') ? 'page' : undefined}
                  onClick={() => openWorkspace('executor')}>DSH 连接器</button>
              </nav>
            </div>
            <div className="sidebar-footer">
              <button className="sidebar-search" onClick={() => setPaletteOpen(true)}>搜索<kbd className="db-kbd">Ctrl K</kbd></button>
              <button className="header-detail" onClick={toggleTheme}>{light ? '深色' : '浅色'}</button>
            </div>
          </aside>
        )}
        <main className="main-area">
          {collapsed && <button type="button" className="icon-btn expand-sidebar" title="展开侧栏" aria-label="展开侧栏"
            aria-expanded="false" onClick={() => setCollapsed(false)}><PanelLeftOpen size={20} /></button>}
          {currentSettings && (
            <header className="topbar" onMouseDown={handleWindowDragMouseDown}>
              <div>
                <div className="topbar-title">{currentSettings.label}</div>
                <div className="topbar-sub">{currentSettings.subtitle}</div>
              </div>
              <div className="header-actions">
                {tab === 'bots' && <button className="header-detail" onClick={() => openWorkspace('executor')}>返回连接器</button>}
                <button className="header-detail" onClick={() => openWorkspace('chat')}>返回对话</button>
              </div>
            </header>
          )}

          <div className={`content-scroll ${isChatMode ? 'is-chat-mode' : ''}`}>
            {!isTauri() && (
              <div className="db-alert db-alert-warn" style={{ marginBottom: 14 }}>
                当前是浏览器预览，配置不会保存；请在桌面应用里打开使用。
              </div>
            )}

            {tab === 'workspace' && (
                <BotWorkspaceView
                  key={overview?.desktopChatKeys?.[ASSISTANT] ?? '__local__:single:desktop:__assistant__'}
                  assistantAvatar={brandIcon}
                  data={taskData} drawer={drawer} openDrawer={setDrawer} catalogs={catalogs} modelName={modelName} refreshTasks={refreshTasks}
                  memoryBotId={memoryBotId ?? ASSISTANT}
                  bot={executor}
                  session={session}
                  bots={bots}
                  overview={overview}
                  dshStatus={dshStatus}
                  mcpStatus={mcpStatus}
                  dshLogs={dshLogs}
                  memories={memories}
                  logs={logs}
                  onRefresh={refreshAll}
                  onToast={showToast}
                  onJump={setTab}
                  tab={workspaceTab}
                  onSelectTab={openWorkspace}
                  drafts={drafts.current}
                />
            )}

            {tab === 'overview' && (
              <div className="db-col">
                <section className="ag-settings">
                  <h2>小鲸 · 主聊天</h2>
                  <p>桌面和企微共用此设置。{data?.rig?'Rig 使用下方主控模型查询和操作 DSH，执行模型仍由 DSH 管理。请选择支持工具调用的模型。':'切换模式会保留原有记录，分别续接各自的上下文。'}</p>
                  <label>聊天模式　<select value={data?.rig ? 'rig' : data?.native ? 'native' : 'planner'} disabled={!data || data.mainBusy || !!data.activity}
                    onChange={async e => {
                      try {
                        await agent.models<string>('runtime', {mode:e.target.value})
                        await refreshTasks()
                      } catch(error) { showToast(String(error),true) }
                    }}>
                    <option value="rig">Rig · DSH 主控</option>
                    <option value="native">DSH 原生聊天</option>
                    <option value="planner">旧版方案协商</option>
                  </select></label>
                  {data?.native && <p>用「/记住 内容」保存偏好，「/项目记住 内容」仅在当前项目生效。切换项目后，回到该项目可续接原主会话。</p>}
                </section>
                {(data?.rig || !data?.native) && <AgentModels rig={data?.rig} toast={showToast}/>}
                <details><summary className="quiet-link">兼容设置 · 原有指令路由及回复润色</summary>
                <TranslatorSetupCard config={translator} loadError={translatorError}
                  onSaved={cfg => { setTranslator(cfg); setTranslatorError(null) }}
                  onRetryLoad={() => void refreshTranslator()} onToast={showToast} /></details>
                <button className="quiet-link" onClick={() => openWorkspace('memory')}>查看主助理记忆</button>
              </div>
            )}

            {tab === 'wecom' && (
              <WeComView channels={channels} onRefresh={refreshAll} onToast={showToast} openQrTrigger={qrTrigger} />
            )}

            {tab === 'bots' && (
              <BotsView
                bots={bots}
                catalogs={catalogs}
                onRefresh={refreshAll}
                onToast={showToast}
                onOpenBotMemory={(botId) => openWorkspace('memory', botId)}
              />
            )}

            {tab === 'security' && (
              <SecurityLogsView policy={policy} logs={logs} onRefresh={refreshAll} onToast={showToast} />
            )}
          </div>
        </main>

        <CommandPalette open={paletteOpen} items={paletteItems} onClose={() => setPaletteOpen(false)} />

        {toast && (
          <div className={`db-toast ${toast.isError ? 'db-toast-err' : ''}`} role="status">
            {toast.isError ? <X size={16} /> : <CheckCircle2 size={16} />}{toast.msg}
            <button className="icon-btn" onClick={() => setToast(null)} aria-label="关闭提示"><X size={14} /></button>
          </div>
        )}
      </div>
    </div>
  )
}
