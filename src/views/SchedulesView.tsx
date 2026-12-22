import { Modal } from './components/Modal'
import { useState } from 'react'
import { Plus, Play, Pause, Trash2 } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import type { BotProfile, ChannelStatusSnapshot, MergedScheduleEntry } from '../lib/types'

export function SchedulesView(props: {
  botId: string
  schedules: MergedScheduleEntry[]
  bots: BotProfile[]
  channels: ChannelStatusSnapshot[]
  dshConnected: boolean
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
}) {
  const [creating, setCreating] = useState(false)
  const channel = props.channels.find((c) => c.defaultBotId === props.botId) ?? props.channels[0]
  const [draft, setDraft] = useState({
    title: '',
    prompt: '',
    kind: 'daily',
    time: '09:00',
    expression: '0 9 * * *',
    everySeconds: 3600,
    botId: props.botId,
    channelId: channel?.id ?? '',
    chatId: channel?.lastKnownChatId ?? '',
    pushMode: 'summary' as 'summary' | 'full' | 'silent',
  })

  const handleCreate = async () => {
    if (!draft.title.trim() || !draft.prompt.trim()) {
      props.onToast('请填写标题和任务指令', true)
      return
    }
    try {
      await api.createSchedule({
        title: draft.title.trim(),
        prompt: draft.prompt.trim(),
        botId: draft.botId,
        rule: {
          kind: draft.kind,
          time: draft.time,
          expression: draft.expression,
          everySeconds: draft.everySeconds,
        },
        channelId: draft.channelId || undefined,
        chatId: draft.chatId || undefined,
        chatType: 'single',
        pushMode: draft.pushMode,
      })
      setCreating(false)
      await props.onRefresh()
      props.onToast('定时任务已创建')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  return (
    <div className="db-col">
      <div className="db-row-between">
        <div>
          <strong>定时任务</strong>
          <div className="db-kpi-hint">按计划执行指令，并将结果推送到指定的企微会话。</div>
        </div>
        <button className="db-btn db-btn-primary" disabled={!props.dshConnected} onClick={() => setCreating(true)}>
          <Plus size={13} /> 新建定时任务
        </button>
      </div>

      {!props.dshConnected ? (
        <div className="db-alert db-alert-warn">请先连接执行器，再管理定时任务。</div>
      ) : props.schedules.length === 0 ? (
        <div className="db-empty">暂无定时任务</div>
      ) : (
        <div className="db-grid-cards">
          {props.schedules.map((s) => (
            <div key={s.id} className="db-card">
              <div className="db-row-between">
                <strong>{s.title}</strong>
                <span className={`db-badge ${s.status === 'active' ? 'db-badge-green' : 'db-badge-amber'}`}>
                  {s.status}
                </span>
              </div>
              <div className="db-kpi-hint">{s.ruleSummary}</div>
              <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>{s.prompt}</div>
              {s.binding && (
                <div className="db-kpi-hint">
                  推送：{s.binding.channelId} → <span className="db-mono">{s.binding.chatId}</span>（{s.binding.pushMode}）
                  {s.binding.lastPushAt && ` · 上次：${formatTime(s.binding.lastPushAt)}`}
                </div>
              )}
              <div className="db-row">
                <button
                  className="db-btn db-btn-sm"
                  onClick={async () => {
                    await api.runSchedule(s.id)
                    props.onToast('已触发立即执行')
                  }}
                >
                  <Play size={12} /> 立即执行
                </button>
                <button
                  className="db-btn db-btn-sm"
                  onClick={async () => {
                    await api.editSchedule({ id: s.id, paused: s.status === 'active' })
                    await props.onRefresh()
                  }}
                >
                  <Pause size={12} /> {s.status === 'active' ? '暂停' : '恢复'}
                </button>
                <button
                  className="db-btn db-btn-sm db-btn-danger"
                  onClick={async () => {
                    if (!confirm(`删除定时任务「${s.title}」？`)) return
                    await api.deleteSchedule(s.id)
                    await props.onRefresh()
                    props.onToast('已删除')
                  }}
                >
                  <Trash2 size={12} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {creating && (
        <Modal label="新建定时任务" onClose={() => setCreating(false)}>
          <div className="db-modal">
            <strong>新建定时任务</strong>
            <div className="db-form-grid">
              <div className="db-field">
                <label className="db-label">任务名称</label>
                <input className="db-input" value={draft.title} onChange={(e) => setDraft({ ...draft, title: e.target.value })} placeholder="例如：每日构建巡检" />
              </div>
              <div className="db-field">
                <label className="db-label">触发频率</label>
                <select className="db-select" value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value })}>
                  <option value="daily">每天</option>
                  <option value="every">每隔固定秒数</option>
                  <option value="cron">Cron 表达式</option>
                </select>
              </div>
              {draft.kind === 'daily' && (
                <div className="db-field">
                  <label className="db-label">执行时间 (HH:mm)</label>
                  <input className="db-input db-mono" value={draft.time} onChange={(e) => setDraft({ ...draft, time: e.target.value })} />
                </div>
              )}
              {draft.kind === 'every' && (
                <div className="db-field">
                  <label className="db-label">间隔秒数</label>
                  <input className="db-input db-mono" type="number" value={draft.everySeconds} onChange={(e) => setDraft({ ...draft, everySeconds: Number(e.target.value) || 3600 })} />
                </div>
              )}
              {draft.kind === 'cron' && (
                <div className="db-field">
                  <label className="db-label">Cron 表达式</label>
                  <input className="db-input db-mono" value={draft.expression} onChange={(e) => setDraft({ ...draft, expression: e.target.value })} />
                </div>
              )}
              <div className="db-field">
                <label className="db-label">推送模式</label>
                <select className="db-select" value={draft.pushMode} onChange={(e) => setDraft({ ...draft, pushMode: e.target.value as 'summary' | 'full' | 'silent' })}>
                  <option value="summary">摘要推送</option>
                  <option value="full">完整推送</option>
                  <option value="silent">静默执行</option>
                </select>
              </div>
              <div className="db-field">
                <label className="db-label">企微通道</label>
                <select className="db-select" value={draft.channelId} onChange={(e) => setDraft({ ...draft, channelId: e.target.value })}>
                  <option value="">不推送企微</option>
                  {props.channels.map((c) => (
                    <option key={c.id} value={c.id}>{c.name}</option>
                  ))}
                </select>
              </div>
              <div className="db-field">
                <label className="db-label">目标 chatId / userid</label>
                <input className="db-input db-mono" value={draft.chatId} onChange={(e) => setDraft({ ...draft, chatId: e.target.value })} />
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label">任务提示词 (Prompt)</label>
                <textarea className="db-textarea" value={draft.prompt} onChange={(e) => setDraft({ ...draft, prompt: e.target.value })} placeholder="例如：检查本机磁盘空间和 git 状态，汇总异常项" />
              </div>
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setCreating(false)}>取消</button>
              <button className="db-btn db-btn-primary" onClick={() => void handleCreate()}>创建</button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  )
}
