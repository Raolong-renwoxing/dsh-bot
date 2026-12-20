import { useEffect, useRef, useState } from 'react'
import { ArrowLeft, ChevronRight, Pencil, RefreshCw, Send } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import { resolveAvatar } from '../lib/avatars'
import type {
  AppOverview,
  AuditEntry,
  BotProfile,
  ChannelStatusSnapshot,
  DshStatusSnapshot,
  McpStatusSnapshot,
  MemoryEntryMeta,
  MergedScheduleEntry,
  PolicyConfig,
  TranslatorConfigView,
} from '../lib/types'
import { DshConnectionView } from './DshConnectionView'
import { MemoryView } from './MemoryView'
import { SchedulesView } from './SchedulesView'

export type BotTabId =
  | 'chat'
  | 'schedules'
  | 'memory'
  | 'skills'
  | 'connectors'
  | 'executor'
  | 'approvals'
  | 'activity'

const BOT_TABS: Array<{ id: Exclude<BotTabId, 'chat'>; label: string }> = [
  { id: 'schedules', label: '定时' },
  { id: 'memory', label: '记忆' },
  { id: 'skills', label: '技能' },
  { id: 'connectors', label: '连接器' },
  { id: 'executor', label: '执行器' },
  { id: 'approvals', label: '审批' },
  { id: 'activity', label: '活动' },
]

const TOOL_GROUP_LABELS: Array<{ key: keyof BotProfile['toolGroups']; label: string; hint: string }> = [
  { key: 'control', label: '控制', hint: '切换工作区与会话' },
  { key: 'memory', label: '记忆', hint: '读写长期记忆' },
  { key: 'schedule', label: '定时', hint: '创建与管理定时任务' },
  { key: 'collab', label: '协作', hint: '控制其他 Bot 链接的工具' },
  { key: 'files', label: '文件', hint: '读写工作区文件' },
]

export function BotWorkspaceView(props: {
  bot: BotProfile
  bots: BotProfile[]
  channels: ChannelStatusSnapshot[]
  overview: AppOverview | null
  dshStatus: DshStatusSnapshot | null
  mcpStatus: McpStatusSnapshot | null
  dshLogs: string[]
  memories: MemoryEntryMeta[]
  schedules: MergedScheduleEntry[]
  logs: AuditEntry[]
  policy: PolicyConfig | null
  translator: TranslatorConfigView | null
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
  onJump: (tab: 'overview' | 'wecom' | 'bots' | 'security') => void
  onEditBot: () => void
  initialTab?: BotTabId
}) {
  const [layer, setLayer] = useState<'flow' | 'detail'>(
    props.initialTab && props.initialTab !== 'chat' ? 'detail' : 'flow',
  )
  const [tab, setTab] = useState<Exclude<BotTabId, 'chat'>>(
    props.initialTab && props.initialTab !== 'chat' ? props.initialTab : 'schedules',
  )
  const { bot } = props
  const avatar = resolveAvatar(bot.avatar.avatarId)
  const botChannels = props.channels.filter((c) => c.defaultBotId === bot.id)
  const wecomOnline = botChannels.some((c) => c.state === 'connected')
  const executorOnline = props.dshStatus?.state === 'connected'
  const online = wecomOnline && executorOnline
  const pending = props.overview?.pendingApprovals ?? []
  const running = props.overview?.runningSessions ?? []
  const botSchedules = props.schedules.filter((s) => !s.binding || s.binding.botId === bot.id)
  const translatorReady = Boolean(props.translator?.enabled && props.translator.hasApiKey)
  // IM mirror of the WeCom conversation: user messages right,
  // bot/DSH replies left. Nothing else on this page — no chain
  // status, no running block, no summary folding, no memory
  // candidates (compression lives in Bot memory, not here).
  const timeline = props.logs
    .filter(
      (l) =>
        (l.category === 'timeline-user' ||
          l.category === 'timeline-dsh' ||
          l.category === 'timeline-control') &&
        (!l.detail?.botId || l.detail.botId === bot.id),
    )
    .slice()
    .reverse()
  const sourceLabel = (category: string) =>
    category === 'timeline-dsh' ? 'DSH 会话' : 'bot 控制层'
  const [draft, setDraft] = useState('')
  const [sending, setSending] = useState(false)
  const chatRef = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = chatRef.current
    if (el) el.scrollTop = el.scrollHeight
  }, [timeline.length, layer])
  const routePending = (props.overview?.pendingRouteConfirmations ?? []).filter(
    (p) => p.botId === bot.id,
  )
  const [resolving, setResolving] = useState<string | null>(null)
  const resolveCard = async (confirmId: string, approve: boolean) => {
    if (resolving) return
    setResolving(confirmId)
    try {
      await api.resolveRouteConfirmation(confirmId, approve)
    } catch (e) {
      props.onToast(e instanceof Error ? e.message : String(e), true)
    } finally {
      setResolving(null)
      await props.onRefresh()
    }
  }
  const send = async () => {
    const text = draft.trim()
    if (!text || sending) return
    setSending(true)
    try {
      await api.sendDesktopMessage(bot.id, text)
      setDraft('')
      await props.onRefresh()
    } catch (e) {
      props.onToast(e instanceof Error ? e.message : String(e), true)
    } finally {
      setSending(false)
    }
  }

  return (
    <div className="bot-workspace">
      <header className="bot-header">
        <button
          type="button"
          className="bot-header-entry"
          onClick={() => setLayer(layer === 'flow' ? 'detail' : 'flow')}
          aria-label={layer === 'flow' ? `进入 ${bot.name} 的详情与配置` : `返回 ${bot.name} 的指令流`}
          title={layer === 'flow' ? '点击头像进入详情与配置' : '点击头像返回指令流'}
        >
          <img className="bot-header-avatar" src={avatar.src} alt={`${bot.name} 的头像：${avatar.name}`} />
        </button>
        <div className="bot-header-main">
          <div className="db-row">
            <button
              type="button"
              className="bot-header-name-btn"
              onClick={() => setLayer(layer === 'flow' ? 'detail' : 'flow')}
              title={layer === 'flow' ? '进入详情与配置' : '返回指令流'}
            >
              <h1 className="bot-header-name">{bot.name}</h1>
              <ChevronRight size={18} className="bot-header-chevron" />
            </button>
            <span className={`online-pill ${online ? 'is-online' : ''}`}>
              <span className={`db-dot ${online ? 'db-dot-connected' : 'db-dot-disconnected'}`} />
              {online ? '在线' : '待连接'}
            </span>
          </div>
          {(running.length > 0 || !online) && (
            <p className="bot-header-desc">
              {running.length > 0 ? `${running.length} 个任务执行中` : '待连接'}
            </p>
          )}
        </div>
        <div className="db-row">
          <button type="button" className="db-btn db-btn-sm" onClick={() => void props.onRefresh()} aria-label="刷新状态">
            <RefreshCw size={13} />
          </button>
          <button type="button" className="db-btn db-btn-sm" onClick={props.onEditBot} aria-label="编辑 Bot" title="编辑 Bot">
            <Pencil size={13} />
          </button>
        </div>
      </header>

      {layer === 'detail' && (
        <>
          <button type="button" className="quiet-link detail-back" onClick={() => setLayer('flow')}>
            <ArrowLeft size={14} /> 返回指令流
          </button>
          <nav className="bot-tabs" aria-label={`${bot.name} 的详情页签`}>
        {BOT_TABS.map((t) => (
          <button
            key={t.id}
            type="button"
            className={`bot-tab ${tab === t.id ? 'is-active' : ''}`}
            aria-pressed={tab === t.id}
            onClick={() => setTab(t.id)}
          >
            {t.label}
            {t.id === 'approvals' && pending.length > 0 && <span className="bot-tab-badge">{pending.length}</span>}
          </button>
            ))}
          </nav>
        </>
      )}

      <section className="bot-panel">
        {layer === 'flow' && (
          <>
          <div className="im-chat" ref={chatRef}>
            {timeline.length === 0 && (
              <p className="im-empty">还没有对话。在下面输入框发第一条指令，或在企微里发，这里都会同步显示。</p>
            )}
            {timeline.map((l, i) =>
              l.category === 'timeline-user' ? (
                <div className="im-row is-me" key={`${l.ts}-${i}`}>
                  <div className="im-bubble is-me">{l.summary}</div>
                  <span className="im-time">{formatTime(l.ts)}</span>
                </div>
              ) : (
                <div className="im-row" key={`${l.ts}-${i}`}>
                  <img className="im-avatar" src={avatar.src} alt="" />
                  <div className="im-col">
                    <span className="im-source">{sourceLabel(l.category)} · {formatTime(l.ts)}</span>
                    <div className="im-bubble">{l.summary}</div>
                  </div>
                </div>
              ),
            )}
            {routePending.map((p) => (
              <div className="im-row" key={p.confirmId}>
                <img className="im-avatar" src={avatar.src} alt="" />
                <div className="im-col">
                  <span className="im-source">bot 控制层 · 待确认</span>
                  <div className={`im-confirm-card${p.guardOverride ? ' is-danger' : ''}`}>
                    <p>{p.heading.replace(/\*\*/g, '').replace(/`/g, '')}</p>
                    <div className="im-confirm-actions">
                      <button
                        type="button"
                        className="im-confirm-approve"
                        disabled={resolving !== null}
                        onClick={() => void resolveCard(p.confirmId, true)}
                      >
                        {p.guardOverride ? '确认切换' : '批准执行'}
                      </button>
                      <button
                        type="button"
                        className="im-confirm-cancel"
                        disabled={resolving !== null}
                        onClick={() => void resolveCard(p.confirmId, false)}
                      >
                        取消
                      </button>
                    </div>
                    <span className="im-confirm-hint">企微里也可以点，任一端处理后另一端自动失效</span>
                  </div>
                </div>
              </div>
            ))}
          </div>
          <div className="im-composer">
            <textarea
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && !e.shiftKey) {
                  e.preventDefault()
                  void send()
                }
              }}
              placeholder={`给 ${bot.name} 发指令，和企微里一样`}
              rows={2}
              aria-label="输入指令"
            />
            <button type="button" className="im-send" onClick={() => void send()} disabled={sending || !draft.trim()} aria-label="发送">
              <Send size={16} />
            </button>
          </div>
          </>
        )}

        {layer === 'detail' && tab === 'schedules' && (
          <SchedulesView
            schedules={botSchedules}
            bots={props.bots}
            channels={props.channels}
            dshConnected={executorOnline}
            onRefresh={props.onRefresh}
            onToast={props.onToast}
          />
        )}

        {layer === 'detail' && tab === 'memory' && (
          <MemoryView
            key={bot.id}
            memories={props.memories}
            bots={props.bots}
            onRefresh={props.onRefresh}
            onToast={props.onToast}
            initialBotFilter={bot.id}
          />
        )}

        {layer === 'detail' && tab === 'skills' && (
          <div className="quiet-col">
            <p className="quiet-lead">技能说明书系统还没上线。现在能控制的是{bot.name}被授权的工具组，改动在编辑 Bot 里。</p>
            <div className="quiet-rows">
              {TOOL_GROUP_LABELS.map((g) => (
                <div className="quiet-row" key={g.key}>
                  <span>{g.label}<span className="quiet-row-hint">{g.hint}</span></span>
                  <span className={bot.toolGroups[g.key] ? 'quiet-ok' : 'quiet-muted'}>
                    {bot.toolGroups[g.key] ? '已开启' : '未开启'}
                  </span>
                </div>
              ))}
              <div className="quiet-row">
                <span>权限档位</span>
                <span className="quiet-muted">{bot.permissionPreset}</span>
              </div>
            </div>
            <div>
              <button type="button" className="db-btn" onClick={props.onEditBot}>编辑 Bot 调整授权</button>
            </div>
          </div>
        )}

        {layer === 'detail' && tab === 'connectors' && (
          <div className="quiet-col">
            <p className="quiet-lead">连接器是控制链路的接口：企微是指令入口，翻译官把自然语言转成控制命令，DSH 是被控制的编程工具。</p>
            <div className="quiet-rows">
              {botChannels.length === 0 ? (
                <div className="quiet-row"><span>企微机器人</span><span className="quiet-muted">未绑定</span></div>
              ) : (
                botChannels.map((c) => (
                  <div className="quiet-row" key={c.id}>
                    <span>企微机器人 · {c.name}</span>
                    <span className={c.state === 'connected' ? 'quiet-ok' : 'quiet-muted'}>
                      {c.state === 'connected' ? '在线' : c.healthSummary || '未连接'}
                    </span>
                  </div>
                ))
              )}
              <div className="quiet-row">
                <span>理解模型{props.translator ? ` · ${props.translator.provider} / ${props.translator.model}` : ''}</span>
                <span className={translatorReady ? 'quiet-ok' : 'quiet-muted'}>{translatorReady ? '已就绪' : '未配置'}</span>
              </div>
              <div className="quiet-row">
                <span>执行器连接</span>
                <span className={executorOnline ? 'quiet-ok' : 'quiet-muted'}>{executorOnline ? '在线' : '离线'}</span>
              </div>
            </div>
            <div className="db-row">
              <button type="button" className="db-btn" onClick={() => props.onJump('wecom')}>管理企微机器人</button>
              <button type="button" className="db-btn" onClick={() => props.onJump('overview')}>配置理解模型</button>
            </div>
          </div>
        )}

        {layer === 'detail' && tab === 'executor' && (
          <DshConnectionView
            dshStatus={props.dshStatus}
            mcpStatus={props.mcpStatus}
            logs={props.dshLogs}
            onRefresh={props.onRefresh}
            onToast={props.onToast}
          />
        )}

        {layer === 'detail' && tab === 'approvals' && (
          <div className="quiet-col">
            {pending.length === 0 ? (
              <p className="quiet-lead">现在没有等你确认的操作。确认卡会同时出现在对话页和企微里，任一端批准或取消即可。</p>
            ) : (
              <>
                <p className="quiet-lead">有 {pending.length} 条操作等你确认。</p>
                <div className="quiet-rows">
                  {pending.map((a) => (
                    <div className="quiet-row" key={a.id}>
                      <span>{a.title}<span className="quiet-row-hint">{a.reason}</span></span>
                      <span className="quiet-muted">{formatTime(a.createdAt)}</span>
                    </div>
                  ))}
                </div>
              </>
            )}
            {props.policy && (
              <p className="db-kpi-hint">审批超时 {props.policy.approvalTimeoutSecs} 秒，超时自动放弃。策略在高级设置里调整。</p>
            )}
          </div>
        )}

        {layer === 'detail' && tab === 'activity' && (
          <div className="quiet-col">
            {props.logs.length === 0 ? (
              <p className="quiet-lead">还没有活动记录。指令投递、指针切换和审批结果会记在这里。</p>
            ) : (
              <div className="quiet-rows">
                {props.logs.slice(0, 30).map((l, i) => (
                  <div className="quiet-row" key={`${l.ts}-${i}`}>
                    <span>{l.summary}<span className="quiet-row-hint">{l.actor} · {l.category}</span></span>
                    <span className="quiet-muted">{formatTime(l.ts)}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </section>
    </div>
  )
}
