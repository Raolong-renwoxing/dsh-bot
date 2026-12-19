import { useEffect, useRef, useState } from 'react'
import { QrCode, Plus, Download, RefreshCw, Send, Pencil, Trash2 } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import type { BotProfile, ChannelStatusSnapshot, WeComQrState } from '../lib/types'

interface ChannelDraft {
  id?: string
  name: string
  enabled: boolean
  botId: string
  secret: string
  hasExistingSecret: boolean
  routingMode: 'dedicated' | 'portal'
  defaultBotId: string
  groupPolicy: 'open' | 'allowlist' | 'disabled'
  groupAllowFromText: string
  allowAllUsers: boolean
  allowedUserIdsText: string
}

export function WeComView(props: {
  channels: ChannelStatusSnapshot[]
  bots: BotProfile[]
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
  openQrTrigger?: number
}) {
  const [editing, setEditing] = useState<ChannelDraft | null>(null)
  const [qrOpen, setQrOpen] = useState(false)
  const [qr, setQr] = useState<WeComQrState | null>(null)
  const [busyId, setBusyId] = useState<string | null>(null)
  const pollRef = useRef<ReturnType<typeof setInterval> | null>(null)

  useEffect(() => {
    if (!props.openQrTrigger) return
    void startQrFlow()
  }, [props.openQrTrigger])

  useEffect(() => () => stopPolling(), [])

  const stopPolling = () => {
    if (pollRef.current) {
      clearInterval(pollRef.current)
      pollRef.current = null
    }
  }

  const startQrFlow = async () => {
    stopPolling()
    setQrOpen(true)
    setQr({ loginId: '', status: 'pending', message: '正在向企业微信申请创建二维码…', expiresAt: '' })
    try {
      const state = await api.startWeComQr()
      setQr(state)
      pollRef.current = setInterval(async () => {
        try {
          const next = await api.pollWeComQr(state.loginId)
          setQr(next)
          if (next.status === 'success' && next.botId && next.secret) {
            stopPolling()
            setQrOpen(false)
            setEditing({
              name: `企业微信机器人 ${props.channels.length + 1}`,
              enabled: true,
              botId: next.botId,
              secret: next.secret,
              hasExistingSecret: false,
              routingMode: 'portal',
              defaultBotId: props.bots[0]?.id ?? 'main',
              groupPolicy: 'allowlist',
              groupAllowFromText: '',
              allowAllUsers: false,
              allowedUserIdsText: '',
            })
            props.onToast('扫码创建成功！保存后在企微里给机器人发一条消息完成绑定。')
          } else if (next.status === 'expired' || next.status === 'error') {
            stopPolling()
          }
        } catch {
          // Keep polling quietly
        }
      }, 2200)
    } catch (err) {
      setQr({
        loginId: '',
        status: 'error',
        message: `申请二维码失败：${err instanceof Error ? err.message : String(err)}（你也可以手动填写）`,
        expiresAt: '',
      })
    }
  }

  const openManualCreate = () => {
    setEditing({
      name: `企业微信机器人 ${props.channels.length + 1}`,
      enabled: true,
      botId: '',
      secret: '',
      hasExistingSecret: false,
      routingMode: 'portal',
      defaultBotId: props.bots[0]?.id ?? 'main',
      groupPolicy: 'allowlist',
      groupAllowFromText: '',
      allowAllUsers: false,
      allowedUserIdsText: '',
    })
  }

  const openEdit = (ch: ChannelStatusSnapshot) => {
    setEditing({
      id: ch.id,
      name: ch.name,
      enabled: ch.enabled,
      botId: '',
      secret: '',
      hasExistingSecret: ch.hasSecret,
      routingMode: ch.routingMode,
      defaultBotId: ch.defaultBotId || props.bots[0]?.id || 'main',
      groupPolicy: ch.groupPolicy,
      groupAllowFromText: ch.groupAllowFrom.join('\n'),
      allowAllUsers: ch.allowAllUsers,
      allowedUserIdsText: ch.allowedUserIds.join('\n'),
    })
  }

  const handleSave = async () => {
    if (!editing) return
    try {
      await api.upsertChannel({
        ...(editing.id ? { id: editing.id } : {}),
        name: editing.name,
        enabled: editing.enabled,
        ...(editing.botId.trim() ? { botId: editing.botId.trim() } : {}),
        ...(editing.secret.trim() ? { secret: editing.secret.trim() } : {}),
        routingMode: editing.routingMode,
        defaultBotId: editing.defaultBotId,
        groupPolicy: editing.groupPolicy,
        groupAllowFrom: splitLines(editing.groupAllowFromText),
        allowAllUsers: editing.allowAllUsers,
        allowedUserIds: splitLines(editing.allowedUserIdsText),
      })
      setEditing(null)
      await props.onRefresh()
      props.onToast('企微通道已保存并热重载')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const handleImportLegacy = async () => {
    try {
      const count = await api.importLegacyChannels()
      await props.onRefresh()
      props.onToast(count > 0 ? `成功导入 ${count} 个旧版企微通道配置` : '未在旧 DSH Profile 中发现可导入的企微配置')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const stateLabel = (s: ChannelStatusSnapshot['state']) =>
    s === 'connected' ? '已连接' : s === 'connecting' ? '连接中' : s === 'error' ? '异常' : '未连接'

  return (
    <div className="db-col">
      <div className="db-row-between">
        <div>
          <strong>企业微信智能机器人通道</strong>
          <div className="db-kpi-hint">原生 Rust WebSocket 长连接引擎：免公网 IP、AES 媒体解密、流式气泡与模板卡片审批。</div>
        </div>
        <div className="db-row">
          <button className="db-btn" onClick={() => void handleImportLegacy()}>
            <Download size={13} /> 导入旧配置
          </button>
          <button className="db-btn" onClick={openManualCreate}>
            <Plus size={13} /> 手动配置
          </button>
          <button className="db-btn db-btn-primary" onClick={() => void startQrFlow()}>
            <QrCode size={13} /> 扫码一键创建
          </button>
        </div>
      </div>

      {props.channels.length === 0 ? (
        <div className="db-empty">
          <div style={{ marginBottom: 8 }}>还没有配置企业微信机器人通道</div>
          <div className="db-kpi-hint" style={{ marginBottom: 14 }}>
            提示：同一 botId 仅允许一条长连接。若旧 DSH 插件曾绑定同一机器人，请先在旧插件中停用再在此启用。
          </div>
          <button className="db-btn db-btn-primary" onClick={() => void startQrFlow()}>立即扫码创建</button>
        </div>
      ) : (
        <div className="db-grid-cards">
          {props.channels.map((ch) => (
            <div key={ch.id} className="db-card">
              <div className="db-row-between">
                <div className="db-row">
                  <span className={`db-dot db-dot-${ch.state}`} />
                  <strong>{ch.name}</strong>
                </div>
                <span className={`db-badge ${ch.state === 'connected' ? 'db-badge-green' : ch.state === 'error' ? 'db-badge-red' : ch.state === 'connecting' ? 'db-badge-amber' : ''}`}>
                  {stateLabel(ch.state)}
                </span>
              </div>
              <div className="db-kpi-hint" style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <div>Bot ID：<span className="db-mono">{ch.maskedBotId || '未填写'}</span> · Secret：{ch.hasSecret ? '已保存' : '缺失'}</div>
                <div>路由：{ch.routingMode === 'portal' ? '单入口门户' : '专属通道'} · 默认 Bot：<span className="db-mono">{ch.defaultBotId || 'main'}</span></div>
                <div>更新：{formatTime(ch.lastStatusAt)} {ch.lastTrafficAt ? `· 流量：${formatTime(ch.lastTrafficAt)}` : ''}</div>
                <div>巡检：{ch.healthSummary}</div>
              </div>
              {ch.disconnectedByOther && (
                <div className="db-alert db-alert-err">检测到另一处连接顶号，已暂停自动重连以避免互踢。关闭旧连接后点击「重连」。</div>
              )}
              {ch.lastError && !ch.disconnectedByOther && (
                <div className="db-alert db-alert-err">{ch.lastError}</div>
              )}
              <div className="db-row" style={{ flexWrap: 'wrap' }}>
                <button
                  className="db-btn db-btn-sm"
                  disabled={busyId === ch.id}
                  onClick={async () => {
                    setBusyId(ch.id)
                    try {
                      const r = await api.reconnectChannel(ch.id)
                      await props.onRefresh()
                      props.onToast(r.message, !r.ok)
                    } finally {
                      setBusyId(null)
                    }
                  }}
                >
                  <RefreshCw size={12} /> 重连
                </button>
                <button
                  className="db-btn db-btn-sm"
                  disabled={busyId === ch.id}
                  onClick={async () => {
                    setBusyId(ch.id)
                    try {
                      const r = await api.testSendChannel(ch.id)
                      props.onToast(r.message, !r.ok)
                    } finally {
                      setBusyId(null)
                    }
                  }}
                >
                  <Send size={12} /> 测试发送
                </button>
                <button className="db-btn db-btn-sm" onClick={() => openEdit(ch)}>
                  <Pencil size={12} /> 编辑
                </button>
                <button
                  className="db-btn db-btn-sm db-btn-danger"
                  onClick={async () => {
                    if (!confirm(`确定删除企微通道「${ch.name}」吗？`)) return
                    await api.deleteChannel(ch.id)
                    await props.onRefresh()
                    props.onToast(`已删除：${ch.name}`)
                  }}
                >
                  <Trash2 size={12} /> 删除
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {qrOpen && (
        <div className="db-modal-backdrop" onClick={() => { stopPolling(); setQrOpen(false) }}>
          <div className="db-modal" style={{ width: 'min(420px, 100%)', alignItems: 'center', textAlign: 'center' }} onClick={(e) => e.stopPropagation()}>
            <strong>扫码一键创建企业微信智能机器人</strong>
            {qr?.qrDataUrl ? (
              <img src={qr.qrDataUrl} alt="WeCom QR" style={{ width: 224, height: 224, borderRadius: 10, background: '#fff', padding: 8 }} />
            ) : (
              <div className="db-empty" style={{ width: 224, height: 150, display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
                {qr?.status === 'error' ? '二维码加载失败' : '正在生成…'}
              </div>
            )}
            <div className="db-kpi-hint">{qr?.message}</div>
            <div className="db-row">
              <button className="db-btn" onClick={() => void startQrFlow()}>刷新二维码</button>
              <button className="db-btn" onClick={() => { stopPolling(); setQrOpen(false); openManualCreate() }}>手动填写</button>
              <button className="db-btn" onClick={() => { stopPolling(); setQrOpen(false) }}>关闭</button>
            </div>
          </div>
        </div>
      )}

      {editing && (
        <div className="db-modal-backdrop" onClick={() => setEditing(null)}>
          <div className="db-modal" onClick={(e) => e.stopPropagation()}>
            <div className="db-row-between">
              <strong>{editing.id ? '编辑企业微信通道' : '新建企业微信通道'}</strong>
              <button className="db-btn db-btn-sm" onClick={() => setEditing(null)}>关闭</button>
            </div>
            <div className="db-form-grid">
              <div className="db-field">
                <label className="db-label">显示名称</label>
                <input className="db-input" value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.target.value })} />
              </div>
              <div className="db-field">
                <label className="db-label">默认接待 Bot</label>
                <select className="db-select" value={editing.defaultBotId} onChange={(e) => setEditing({ ...editing, defaultBotId: e.target.value })}>
                  {props.bots.map((b) => (
                    <option key={b.id} value={b.id}>{b.name} ({b.role})</option>
                  ))}
                </select>
              </div>
              <div className="db-field">
                <label className="db-label">Bot ID {editing.id ? '（留空保留原值）' : ''}</label>
                <input className="db-input db-mono" value={editing.botId} onChange={(e) => setEditing({ ...editing, botId: e.target.value })} placeholder={editing.id ? '保持不变' : '填写 Bot ID'} />
              </div>
              <div className="db-field">
                <label className="db-label">Secret {editing.hasExistingSecret ? '（留空保留原密钥）' : ''}</label>
                <input className="db-input db-mono" type="password" value={editing.secret} onChange={(e) => setEditing({ ...editing, secret: e.target.value })} placeholder={editing.hasExistingSecret ? '••••••••（已保存）' : '填写长连接 Secret'} />
              </div>
              <div className="db-field">
                <label className="db-label">路由模式</label>
                <select className="db-select" value={editing.routingMode} onChange={(e) => setEditing({ ...editing, routingMode: e.target.value as 'dedicated' | 'portal' })}>
                  <option value="portal">单入口门户（调度全部 Bot）</option>
                  <option value="dedicated">专属通道（固定绑定默认 Bot）</option>
                </select>
              </div>
              <div className="db-field">
                <label className="db-label">群聊策略</label>
                <select className="db-select" value={editing.groupPolicy} onChange={(e) => setEditing({ ...editing, groupPolicy: e.target.value as 'open' | 'allowlist' | 'disabled' })}>
                  <option value="open">响应所有群 (open)</option>
                  <option value="allowlist">仅白名单群 (allowlist)</option>
                  <option value="disabled">禁用群聊 (disabled)</option>
                </select>
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label">允许使用的企微 userid（每行一个）</label>
                <textarea className="db-textarea" style={{ minHeight: 68 }} value={editing.allowedUserIdsText} onChange={(e) => setEditing({ ...editing, allowedUserIdsText: e.target.value })} placeholder="zhangsan&#10;lisi" />
              </div>
              {editing.groupPolicy === 'allowlist' && (
                <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                  <label className="db-label">允许的群 chatid（每行一个）</label>
                  <textarea className="db-textarea" style={{ minHeight: 60 }} value={editing.groupAllowFromText} onChange={(e) => setEditing({ ...editing, groupAllowFromText: e.target.value })} />
                </div>
              )}
              <label className="db-row" style={{ cursor: 'pointer' }}>
                <input type="checkbox" checked={editing.enabled} onChange={(e) => setEditing({ ...editing, enabled: e.target.checked })} />
                <span>启用此通道</span>
              </label>
              <label className="db-row" style={{ cursor: 'pointer' }}>
                <input type="checkbox" checked={editing.allowAllUsers} onChange={(e) => setEditing({ ...editing, allowAllUsers: e.target.checked })} />
                <span>放行所有用户（仅调试）</span>
              </label>
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setEditing(null)}>取消</button>
              <button className="db-btn db-btn-primary" onClick={() => void handleSave()}>保存并应用</button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}

function splitLines(text: string): string[] {
  return text.split(/[\r\n,]+/).map((s) => s.trim()).filter(Boolean)
}
