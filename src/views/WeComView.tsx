import { Modal } from './components/Modal'
import { useEffect, useRef, useState } from 'react'
import { QrCode, Plus, Download, RefreshCw, Send, Pencil, Trash2 } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import type { ChannelStatusSnapshot, WeComQrState } from '../lib/types'

interface ChannelDraft {
  id?: string
  name: string
  enabled: boolean
  botId: string
  secret: string
  hasExistingSecret: boolean
  allowAllUsers: boolean
  allowedUserIds: string
  groupPolicy: ChannelStatusSnapshot['groupPolicy']
  groupAllowFrom: string
}

const initialAccess = { allowAllUsers: false, allowedUserIds: '', groupPolicy: 'disabled' as const, groupAllowFrom: '' }
const splitIds = (s: string) => s.split(/[\s,，;；]+/).filter(Boolean)

export function WeComView(props: {
  channels: ChannelStatusSnapshot[]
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
    if (!props.openQrTrigger || props.channels.length) return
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
              name: '企业微信机器人',
              enabled: true,
              botId: next.botId,
              secret: next.secret,
              hasExistingSecret: false,
              ...initialAccess,
            })
            props.onToast('扫码成功，保存后即可启用手机入口。')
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
      name: '企业微信机器人',
      enabled: true,
      botId: '',
      secret: '',
      hasExistingSecret: false,
      ...initialAccess,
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
      allowAllUsers: ch.allowAllUsers,
      allowedUserIds: ch.allowedUserIds.join(', '),
      groupPolicy: ch.groupPolicy,
      groupAllowFrom: ch.groupAllowFrom.join(', '),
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
        groupPolicy: editing.groupPolicy,
        groupAllowFrom: splitIds(editing.groupAllowFrom),
        allowAllUsers: editing.allowAllUsers,
        allowedUserIds: splitIds(editing.allowedUserIds),
      })
      setEditing(null)
      await props.onRefresh()
      props.onToast(editing.enabled ? '已保存企业微信机器人' : '企微已停用，当前使用本地对话')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const chooseChat = async (ch: ChannelStatusSnapshot, desktopChatId: string) => {
    if (!desktopChatId || desktopChatId === ch.desktopChatId) return
    setBusyId(ch.id)
    try {
      await api.upsertChannel({ id: ch.id, name: ch.name, enabled: ch.enabled, desktopChatId })
      await props.onRefresh()
      props.onToast('已同步所选单聊')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    } finally {
      setBusyId(null)
    }
  }

  const handleImportLegacy = async () => {
    try {
      const count = await api.importLegacyChannels()
      await props.onRefresh()
      props.onToast(count > 0 ? '已导入，请检查访问权限并启用机器人' : '未在旧 DSH Profile 中发现可导入的企微配置')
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
          <strong>手机入口</strong>
          <div className="db-kpi-hint">整个应用只绑定一个机器人。唯一的单聊会自动与桌面同步，群聊保持独立。</div>
        </div>
        {!props.channels.length && <div className="db-row">
          <button className="db-btn" onClick={() => void handleImportLegacy()}>
            <Download size={13} /> 导入旧配置
          </button>
          <button className="db-btn" onClick={openManualCreate}>
            <Plus size={13} /> 手动配置
          </button>
          <button className="db-btn db-btn-primary" onClick={() => void startQrFlow()}>
            <QrCode size={13} /> 扫码一键创建
          </button>
        </div>}
      </div>
      {props.channels.length > 1 && <div className="db-alert db-alert-warn">发现多个旧配置，已暂停连接。请删除多余的配置，只保留一个机器人。</div>}
      {props.channels.length === 0 ? (
        <div className="db-empty">
          <div style={{ marginBottom: 8 }}>还没有配置企业微信机器人</div>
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
              {ch.enabled && (ch.directChatIds.length > 1 || (ch.directChatIds.length === 1 && !ch.desktopChatId)
                ? <div className="db-field">
                    <label className="db-label" htmlFor="desktop-chat">与桌面同步的单聊</label>
                    {!ch.desktopChatId && <span className="db-kpi-hint">请选择你在手机上使用的单聊。选择前，桌面消息只保存在本地。</span>}
                    <select id="desktop-chat" className="db-select" value={ch.desktopChatId ?? ''}
                      disabled={busyId === ch.id} onChange={e => void chooseChat(ch, e.target.value)}>
                      <option value="" disabled>选择已有单聊</option>
                      {ch.directChatIds.map(id => <option key={id} value={id}>{id}</option>)}
                    </select>
                  </div>
                : <div className="db-kpi-hint">{ch.desktopChatId
                  ? '桌面共享单聊 · ' + ch.desktopChatId
                  : '用已授权的企微账号给机器人发消息，即可自动同步这条单聊。'}</div>)}
              <details className="db-kpi-hint fold-panel">
                <summary>连接详情</summary>
                <div>Bot ID：<span className="db-mono">{ch.maskedBotId || '未填写'}</span> · Secret：{ch.hasSecret ? '已保存' : '缺失'}</div>
                <div>接待人 · 主助理</div>
                <div>更新：{formatTime(ch.lastStatusAt)} {ch.lastTrafficAt ? `· 流量：${formatTime(ch.lastTrafficAt)}` : ''}</div>
                <div>巡检：{ch.healthSummary}</div>
              </details>
              {ch.disconnectedByOther && (
                <div className="db-alert db-alert-err">检测到另一处连接顶号，已暂停自动重连以避免互踢。关闭旧连接后点击「重连」。</div>
              )}
              {ch.lastError && !ch.disconnectedByOther && (
                <div className="db-alert db-alert-err">{ch.lastError}</div>
              )}
              <div className="db-row" style={{ flexWrap: 'wrap' }}>
                <button
                  className="db-btn db-btn-sm"
                  disabled={!ch.enabled || busyId === ch.id}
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
                  disabled={!ch.desktopChatId || busyId === ch.id}
                  onClick={async () => {
                    setBusyId(ch.id)
                    try {
                      const r = await api.testSendChannel(ch.id)
                      props.onToast(r.message, !r.ok)
                    } catch (err) {
                      props.onToast(err instanceof Error ? err.message : String(err), true)
                    } finally {
                      setBusyId(null)
                    }
                  }}
                >
                  <Send size={12} /> 测试发送
                </button>
                <button className="db-btn db-btn-sm" disabled={props.channels.length > 1} onClick={() => openEdit(ch)}>
                  <Pencil size={12} /> 编辑
                </button>
                <button
                  className="db-btn db-btn-sm db-btn-danger"
                  onClick={async () => {
                    if (!confirm(`确定删除企微机器人「${ch.name}」吗？`)) return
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
        <Modal label="扫码添加机器人" onClose={() => { stopPolling(); setQrOpen(false) }}>
          <div className="db-modal" style={{ width: 'min(420px, 100%)', alignItems: 'center', textAlign: 'center' }}>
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
        </Modal>
      )}

      {editing && (
        <Modal label="企微机器人配置" onClose={() => setEditing(null)}>
          <div className="db-modal">
            <div className="db-row-between">
              <strong>{editing.id ? '编辑企业微信机器人' : '新建企业微信机器人'}</strong>
              <button className="db-btn db-btn-sm" onClick={() => setEditing(null)}>关闭</button>
            </div>
            <div className="db-form-grid">
              <div className="db-field">
                <label className="db-label">显示名称</label>
                <input className="db-input" value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.target.value })} />
              </div>
              <div className="db-field">
                <label className="db-label">接待人</label>
                <span>主助理</span>
              </div>
              <div className="db-field">
                <label className="db-label">Bot ID</label>
                <input className="db-input db-mono" disabled={!!editing.id && editing.hasExistingSecret} value={editing.botId} onChange={(e) => setEditing({ ...editing, botId: e.target.value })} placeholder={editing.id ? '保留当前机器人' : '填写 Bot ID'} />
              </div>
              <div className="db-field">
                <label className="db-label">Secret {editing.hasExistingSecret ? '（留空保留原密钥）' : ''}</label>
                <input className="db-input db-mono" type="password" value={editing.secret} onChange={(e) => setEditing({ ...editing, secret: e.target.value })} placeholder={editing.hasExistingSecret ? '••••••••（已保存）' : '填写长连接 Secret'} />
              </div>
              <details className="fold-panel" style={{ gridColumn: '1 / -1' }} open={!editing.id || undefined}>
                <summary>访问权限</summary>
                <label className="db-row">
                  <input type="checkbox" checked={editing.allowAllUsers} onChange={e => setEditing({ ...editing, allowAllUsers: e.target.checked })} />
                  允许所有能联系机器人的用户使用主助理
                </label>
                {!editing.allowAllUsers && <label className="db-field">
                  <span className="db-label">允许使用的成员（可选，多个账号用逗号分隔）</span>
                  <input className="db-input" value={editing.allowedUserIds} onChange={e => setEditing({ ...editing, allowedUserIds: e.target.value })} placeholder="留空时仅沿用全局授权" />
                </label>}
                <label className="db-field">
                  <span className="db-label">群聊权限</span>
                  <select className="db-select" value={editing.groupPolicy} onChange={e => setEditing({ ...editing, groupPolicy: e.target.value as ChannelDraft['groupPolicy'] })}>
                    <option value="disabled">禁用群聊</option>
                    <option value="allowlist">只响应指定群聊</option>
                    <option value="open">响应所有群聊</option>
                  </select>
                </label>
                {editing.groupPolicy === 'allowlist' && <input aria-label="允许的群聊" className="db-input" value={editing.groupAllowFrom} onChange={e => setEditing({ ...editing, groupAllowFrom: e.target.value })} placeholder="群聊 ID，用逗号分隔" />}
              </details>
              <label className="db-row" style={{ cursor: 'pointer' }}>
                <input type="checkbox" checked={editing.enabled} onChange={(e) => setEditing({ ...editing, enabled: e.target.checked })} />
                <span>启用手机入口</span>
              </label>
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setEditing(null)}>取消</button>
              <button className="db-btn db-btn-primary" onClick={() => void handleSave()}>保存并应用</button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  )
}
