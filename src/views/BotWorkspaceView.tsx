import { useState } from 'react'
import { ArrowLeft, ChevronRight, Pencil, RefreshCw, ShieldCheck } from 'lucide-react'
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
  // Conversation timeline: user instructions, control-layer operations
  // and DSH replies, from real audit entries only.
  const timeline = props.logs
    .filter((l) => {
      if (l.category === 'timeline-user' || l.category === 'timeline-dsh' || l.category === 'timeline-summary' || l.category === 'timeline-control') {
        return !l.detail?.botId || l.detail.botId === bot.id
      }
      return ['routing', 'escape', 'approval'].includes(l.category)
    })
    .slice()
    .reverse()
  const timelineKind = (category: string) =>
    category === 'timeline-user'
      ? { label: '你的指令', cls: 'is-user' }
      : category === 'timeline-dsh'
        ? { label: 'DSH 回复', cls: 'is-dsh' }
        : { label: '控制层', cls: 'is-control' }
  const folded = timeline.length > 12 ? timeline.slice(0, timeline.length - 12) : []
  const visibleTimeline = folded.length > 0 ? timeline.slice(-12) : timeline
  const summaryLines = folded
    .flatMap((l) => l.summary.split('\n'))
    .map((x) => x.trim())
    .filter((x) => /决定|确认|测试|通过|待办|下一步|不要|必须/.test(x) && x.length < 160)
    .slice(0, 6)
  const memoryCandidates = timeline
    .filter((l) => /决定|待办|关键约束|不要|必须/.test(l.summary))
    .slice(-3)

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
            {bot.isMain && <span className="db-badge db-badge-blue">主 Bot</span>}
          </div>
          <p className="bot-header-desc">
            {bot.description || bot.role || '控制层：接收企微指令，翻译成控制命令，投递到链接的编程工具。'}
          </p>
        </div>
        <div className="db-row">
          <button type="button" className="db-btn db-btn-sm" onClick={() => void props.onRefresh()} aria-label="刷新状态">
            <RefreshCw size={13} />
          </button>
          <button type="button" className="db-btn db-btn-sm" onClick={props.onEditBot}>
            <Pencil size={13} /> 编辑 Bot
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
          <div className="quiet-col">
            <p className="quiet-lead">
              {online
                ? `控制链路已就绪：企微 → ${bot.name} → DSH。在企微里下自然语言指令，翻译官会转成控制命令，先拨项目/会话指针，再把任务投递到目标会话。比如「去 camera 项目把水平仪 bug 修了」。`
                : `控制链路还差连接：${!executorOnline ? 'DSH 执行器未在线' : ''}${!executorOnline && !wecomOnline ? '、' : ''}${!wecomOnline ? '企微机器人未连上这个 Bot' : ''}。连好后企微指令才能经 Bot 控制 DSH。`}
            </p>
            <div className="quiet-rows">
              <div className="quiet-row">
                <span>DSH 执行器（被控制端）</span>
                <span className={executorOnline ? 'quiet-ok' : 'quiet-muted'}>{executorOnline ? '在线' : '离线'}</span>
              </div>
              <div className="quiet-row">
                <span>企微入口</span>
                <span className={wecomOnline ? 'quiet-ok' : 'quiet-muted'}>
                  {botChannels.length === 0 ? '未绑定' : wecomOnline ? '在线' : '未连接'}
                </span>
              </div>
              <div className="quiet-row">
                <span>翻译官小模型</span>
                <span className={translatorReady ? 'quiet-ok' : 'quiet-muted'}>{translatorReady ? '已就绪' : '未配置，走规则翻译'}</span>
              </div>
            </div>

            {pending.length > 0 && (
              <div className="approval-row">
                <ShieldCheck size={18} />
                <div className="approval-row-main">
                  <strong>需要你的确认</strong>
                  <span>{pending[0].title} — {pending[0].reason}</span>
                </div>
                <span className="db-kpi-hint">在企微里回复即可确认{pending.length > 1 ? `，共 ${pending.length} 条` : ''}</span>
              </div>
            )}

            <div className="quiet-col" style={{ gap: 8 }}>
              <strong>正在执行的会话/任务{running.length > 0 ? `（${running.length}）` : ''}</strong>
              {running.length === 0 ? (
                <span className="quiet-muted">现在没有正在执行的任务。批准执行后任务会先出现在这里（已投递待回复），DSH 开始跑后变成执行中。</span>
              ) : (
                <div className="quiet-rows">
                  {running.map((r) => (
                    <div className="quiet-row" key={r.sessionId}>
                      <span>{r.title}{r.cwd ? `（${r.cwd}）` : ''}</span>
                      <span className="quiet-ok">{r.state === 'running' ? '执行中' : '已投递待回复'}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>

            <div className="chat-hint-input" aria-disabled="true">
              指令入口在企微；这里是控制面，看链路状态、审批与任务记录
            </div>
            <div className="quiet-col" style={{ gap: 10 }}>
              <strong>对话时间线</strong>
              <span className="quiet-row-hint">你的指令经控制层投递，任务由 DSH 完成；这里镜像三类真实消息，不是和 Bot 闲聊。对话长了会自动压缩成摘要存入 Bot 记忆，新会话只注入摘要与相关记忆命中，不读历史原文。</span>
              {timeline.length === 0 && <span className="quiet-muted">还没有记录。在企微里给这个 Bot 发第一条指令后，这里会出现时间线。</span>}
              {folded.length > 0 && (
                <details className="timeline-fold">
                  <summary>已压缩折叠 {folded.length} 条旧消息{summaryLines.length > 0 ? '，摘要要点如下' : ''}</summary>
                  {summaryLines.map((x, i) => (
                    <div className="timeline-summary-line" key={i}>· {x}</div>
                  ))}
                  {folded.map((l, i) => (
                    <div className={`timeline-item ${timelineKind(l.category).cls}`} key={`f-${l.ts}-${i}`}>
                      <span className="timeline-kind">{timelineKind(l.category).label}</span>
                      <span className="timeline-body">{l.summary}</span>
                      <span className="quiet-muted">{formatTime(l.ts)}</span>
                    </div>
                  ))}
                </details>
              )}
              {visibleTimeline.map((l, i) => (
                <div className={`timeline-item ${timelineKind(l.category).cls}`} key={`${l.ts}-${i}`}>
                  <span className="timeline-kind">{timelineKind(l.category).label}</span>
                  <span className="timeline-body">{l.summary}</span>
                  <span className="quiet-muted">{formatTime(l.ts)}</span>
                </div>
              ))}
              {memoryCandidates.length > 0 && (
                <div className="quiet-col" style={{ gap: 6 }}>
                  <strong>待确认记忆候选</strong>
                  {memoryCandidates.map((l, i) => (
                    <div className="timeline-item is-control" key={`m-${l.ts}-${i}`}>
                      <span className="timeline-body">{l.summary.slice(0, 160)}<span className="quiet-row-hint">来源：{timelineKind(l.category).label} · {formatTime(l.ts)}，未确认前不写长期记忆</span></span>
                      <button
                        type="button"
                        className="db-btn db-btn-sm"
                        onClick={() => {
                          void api
                            .writeMemory({
                              scope: 'bot',
                              botId: bot.id,
                              topic: 'timeline-extract',
                              content: `# 时间线提取\n\n- ${l.summary}\n\n> 来源：${timelineKind(l.category).label}，${l.ts}，经用户在对话时间线确认存入。`,
                              summary: '对话时间线提取的记忆',
                              tags: ['timeline-extract'],
                            })
                            .then(() => props.onToast('已存入 Bot 记忆'))
                            .catch((e) => props.onToast(String(e), true))
                        }}
                      >
                        存入记忆
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
            {!online && (
              <div className="db-row">
                <button type="button" className="db-btn db-btn-primary" onClick={() => props.onJump('overview')}>
                  去完成连接
                </button>
              </div>
            )}
          </div>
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
              <p className="quiet-lead">现在没有等你确认的操作。危险动作出现时会在这里和企微里同时提醒，你在企微里回复即可批准或拒绝。</p>
            ) : (
              <>
                <p className="quiet-lead">有 {pending.length} 条操作等你确认，在企微里回复即可。</p>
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
