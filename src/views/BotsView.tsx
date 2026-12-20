import { useEffect, useState } from 'react'
import { Plus, FileText, Brain, Trash2, FolderOpen } from 'lucide-react'
import { api } from '../lib/api'
import type { BotProfile, CatalogsView, PermissionPresetId } from '../lib/types'
import { DirectoryBrowserModal } from './components/DirectoryBrowserModal'
import { BUILT_IN_AVATARS, DEFAULT_AVATAR_ID, resolveAvatar } from '../lib/avatars'

interface BotDraft {
  id?: string
  name: string
  role: string
  description: string
  emoji: string
  color: string
  avatarId: string
  isMain: boolean
  /** '' = unbound. One bot, one connector; occupied ones are disabled. */
  connectorId: string
  modelKey: string
  defaultCwd: string
  permissionPreset: PermissionPresetId
  toolGroups: BotProfile['toolGroups']
}

const CONNECTORS: Array<{ id: string; label: string; open: boolean }> = [
  { id: 'dsh', label: 'DSH', open: true },
  { id: 'claude-code', label: 'Claude Code', open: false },
  { id: 'codex', label: 'Codex', open: false },
]

export function BotsView(props: {
  bots: BotProfile[]
  catalogs: CatalogsView | null
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
  openCreateTrigger?: number
  onOpenBotMemory: (botId: string) => void
}) {
  const [editing, setEditing] = useState<BotDraft | null>(null)
  const [soulModal, setSoulModal] = useState<{ id: string; name: string; content: string; path: string } | null>(null)
  const [dirOpen, setDirOpen] = useState(false)

  useEffect(() => {
    if (!props.openCreateTrigger) return
    openCreate()
  }, [props.openCreateTrigger])

  const openCreate = () => {
    setEditing({
      name: '',
      role: '专业助理',
      description: '',
      emoji: '🧠',
      color: '#38bdf8',
      avatarId: DEFAULT_AVATAR_ID,
      isMain: false,
      connectorId: '',
      modelKey: '',
      defaultCwd: '',
      permissionPreset: 'workspace-write',
      toolGroups: { control: true, memory: true, schedule: true, collab: true, files: true },
    })
  }

  const openEdit = (b: BotProfile) => {
    setEditing({
      id: b.id,
      name: b.name,
      role: b.role,
      description: b.description,
      emoji: b.avatar.emoji,
      color: b.avatar.color,
      avatarId: resolveAvatar(b.avatar.avatarId).id,
      isMain: b.isMain,
      connectorId: b.connectorId ?? '',
      modelKey: b.defaultModel ? `${b.defaultModel.provider}/${b.defaultModel.model}` : '',
      defaultCwd: b.defaultCwd ?? '',
      permissionPreset: b.permissionPreset,
      toolGroups: { ...b.toolGroups },
    })
  }

  const saveBot = async () => {
    if (!editing || !editing.name.trim()) {
      props.onToast('请填写 Bot 名称', true)
      return
    }
    const model = editing.modelKey
      ? (() => {
          const slash = editing.modelKey.indexOf('/')
          return slash > 0
            ? { provider: editing.modelKey.slice(0, slash), model: editing.modelKey.slice(slash + 1) }
            : undefined
        })()
      : undefined
    try {
      await api.saveBot({
        ...(editing.id ? { id: editing.id } : {}),
        name: editing.name.trim(),
        role: editing.role.trim(),
        description: editing.description.trim(),
        avatar: { emoji: editing.emoji || '🤖', color: editing.color || '#3b82f6', avatarId: resolveAvatar(editing.avatarId).id },
        isMain: editing.isMain,
        ...(editing.connectorId
          ? { connectorId: editing.connectorId }
          : editing.id
            ? { unbindConnector: true }
            : {}),
        ...(model ? { defaultModel: model } : {}),
        defaultCwd: editing.defaultCwd.trim(),
        permissionPreset: editing.permissionPreset,
        toolGroups: editing.toolGroups,
      })
      setEditing(null)
      await props.onRefresh()
      props.onToast('Bot 配置已保存')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  const openSoul = async (b: BotProfile) => {
    const res = await api.readBotSoul(b.id)
    setSoulModal({ id: b.id, name: b.name, content: res.content, path: res.path })
  }

  return (
    <div className="db-col">
      <div className="db-row-between">
        <div>
          <strong>多 Bot 数字员工团队</strong>
          <div className="db-kpi-hint">每个 Bot 拥有独立 SOUL.md、默认模型、工作目录、权限预设和工具组开关。</div>
        </div>
        <button className="db-btn db-btn-primary" onClick={openCreate}>
          <Plus size={13} /> 新建成员 Bot
        </button>
      </div>

      <div className="db-grid-cards">
        {props.bots.map((b) => (
          <div key={b.id} className="db-card">
            <div className="db-row-between">
              <div className="db-row">
                <img
                  className="db-bot-avatar"
                  src={resolveAvatar(b.avatar.avatarId).src}
                  alt={`${b.name} 的头像：${resolveAvatar(b.avatar.avatarId).name}`}
                  width={44}
                  height={44}
                />
                <div>
                  <strong>{b.name}</strong>
                  <div className="db-kpi-hint">{b.role} · <span className="db-mono">{b.id}</span></div>
                </div>
              </div>
              {b.isMain && <span className="db-badge db-badge-blue">Main Bot</span>}
            </div>
            {b.description && <div className="db-kpi-hint">{b.description}</div>}
            <div className="db-kpi-hint">
              连接器：{b.connectorId ? CONNECTORS.find((c) => c.id === b.connectorId)?.label ?? b.connectorId : '未绑定'}
              {' · '}权限：<span className="db-mono">{b.permissionPreset}</span>
              {b.defaultCwd ? ` · 目录：${b.defaultCwd}` : ''}
            </div>
            <div className="db-row" style={{ flexWrap: 'wrap' }}>
              <button className="db-btn db-btn-sm" onClick={() => void openSoul(b)}>
                <FileText size={12} /> SOUL.md
              </button>
              <button className="db-btn db-btn-sm" onClick={() => props.onOpenBotMemory(b.id)}>
                <Brain size={12} /> 记忆
              </button>
              <button className="db-btn db-btn-sm" onClick={() => openEdit(b)}>编辑</button>
              {!b.isMain && (
                <button
                  className="db-btn db-btn-sm db-btn-danger"
                  onClick={async () => {
                    if (!confirm(`确定删除 Bot「${b.name}」吗？`)) return
                    await api.deleteBot(b.id)
                    await props.onRefresh()
                    props.onToast(`已删除：${b.name}`)
                  }}
                >
                  <Trash2 size={12} />
                </button>
              )}
            </div>
          </div>
        ))}
      </div>

      {editing && (
        <div className="db-modal-backdrop" onClick={() => setEditing(null)}>
          <div className="db-modal" onClick={(e) => e.stopPropagation()}>
            <div className="db-row-between">
              <strong>{editing.id ? '编辑 Bot' : '新建成员 Bot'}</strong>
              <button className="db-btn db-btn-sm" onClick={() => setEditing(null)}>关闭</button>
            </div>
            <div className="db-form-grid">
              <div className="db-field">
                <label className="db-label">名称</label>
                <input className="db-input" value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.target.value })} />
              </div>
              <div className="db-field">
                <label className="db-label">角色定位</label>
                <input className="db-input" value={editing.role} onChange={(e) => setEditing({ ...editing, role: e.target.value })} />
              </div>
              <div className="db-field">
                <label className="db-label">连接器（一 Bot 一连接器）</label>
                <select
                  className="db-select"
                  value={editing.connectorId}
                  onChange={(e) => setEditing({ ...editing, connectorId: e.target.value })}
                >
                  <option value="">{editing.id ? '未绑定（解绑）' : '未绑定'}</option>
                  {CONNECTORS.map((c) => {
                    const owner = props.bots.find((b) => b.connectorId === c.id && b.id !== editing.id)
                    const disabled = !c.open || !!owner
                    return (
                      <option key={c.id} value={c.id} disabled={disabled}>
                        {c.label}
                        {!c.open ? '（敬请期待）' : owner ? `（已被「${owner.name}」配置）` : ''}
                      </option>
                    )
                  })}
                </select>
                <div className="db-kpi-hint">
                  已配置过的连接器不能再配给别的 Bot；已绑定的 Bot 先选「未绑定（解绑）」保存，才能改绑。本版只开放 DSH。
                </div>
              </div>
              <div className="db-field">
                <label className="db-label">默认模型</label>
                <select className="db-select" value={editing.modelKey} onChange={(e) => setEditing({ ...editing, modelKey: e.target.value })}>
                  <option value="">跟随 DSH 默认</option>
                  {(props.catalogs?.models ?? []).map((m) => (
                    <option key={`${m.provider}/${m.model}`} value={`${m.provider}/${m.model}`}>
                      {m.name} ({m.provider})
                    </option>
                  ))}
                </select>
              </div>
              <div className="db-field">
                <label className="db-label">权限预设</label>
                <select className="db-select" value={editing.permissionPreset} onChange={(e) => setEditing({ ...editing, permissionPreset: e.target.value as PermissionPresetId })}>
                  {(props.catalogs?.permissionPresets ?? []).map((p) => (
                    <option key={p.id} value={p.id}>{p.name}</option>
                  ))}
                </select>
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label">默认工作目录</label>
                <div className="db-row">
                  <input className="db-input db-mono" value={editing.defaultCwd} onChange={(e) => setEditing({ ...editing, defaultCwd: e.target.value })} placeholder="留空使用默认目录" />
                  <button className="db-btn db-btn-sm" onClick={() => setDirOpen(true)}>
                    <FolderOpen size={13} /> 浏览
                  </button>
                </div>
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label">简介</label>
                <input className="db-input" value={editing.description} onChange={(e) => setEditing({ ...editing, description: e.target.value })} />
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label" id="bot-avatar-label">头像</label>
                <div className="db-row" style={{ alignItems: 'center', marginBottom: 8 }}>
                  <img
                    className="db-bot-avatar db-bot-avatar-lg"
                    src={resolveAvatar(editing.avatarId).src}
                    alt={`已选头像：${resolveAvatar(editing.avatarId).name}`}
                    width={56}
                    height={56}
                  />
                  <div>
                    <strong>{resolveAvatar(editing.avatarId).name}</strong>
                    <div className="db-kpi-hint">{resolveAvatar(editing.avatarId).role} · 点下面任意一只即可更换</div>
                  </div>
                </div>
                <div className="db-avatar-grid" role="group" aria-labelledby="bot-avatar-label">
                  {BUILT_IN_AVATARS.map((a) => (
                    <button
                      key={a.id}
                      type="button"
                      className={`db-avatar-option${editing.avatarId === a.id ? ' db-avatar-option-selected' : ''}`}
                      aria-pressed={editing.avatarId === a.id}
                      aria-label={`选择头像 ${a.name}（${a.role}）`}
                      title={`${a.name} · ${a.role}`}
                      onClick={() => setEditing({ ...editing, avatarId: a.id })}
                    >
                      <img src={a.src} alt="" width={52} height={52} loading="lazy" />
                      <span>{a.name}</span>
                      <small>{a.role}</small>
                    </button>
                  ))}
                </div>
              </div>
              <div className="db-field" style={{ gridColumn: '1 / -1' }}>
                <label className="db-label">MCP 工具组开关</label>
                <div className="db-row" style={{ flexWrap: 'wrap', gap: 14 }}>
                  {(['control', 'memory', 'schedule', 'collab', 'files'] as const).map((k) => (
                    <label key={k} className="db-row" style={{ cursor: 'pointer' }}>
                      <input
                        type="checkbox"
                        checked={editing.toolGroups[k]}
                        onChange={(e) =>
                          setEditing({ ...editing, toolGroups: { ...editing.toolGroups, [k]: e.target.checked } })
                        }
                      />
                      <span>{k}</span>
                    </label>
                  ))}
                </div>
              </div>
              <label className="db-row" style={{ cursor: 'pointer' }}>
                <input type="checkbox" checked={editing.isMain} onChange={(e) => setEditing({ ...editing, isMain: e.target.checked })} />
                <span>设为 Main Bot（主控调度权限）</span>
              </label>
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setEditing(null)}>取消</button>
              <button className="db-btn db-btn-primary" onClick={() => void saveBot()}>保存</button>
            </div>
          </div>
        </div>
      )}

      {soulModal && (
        <div className="db-modal-backdrop" onClick={() => setSoulModal(null)}>
          <div className="db-modal" style={{ width: 'min(740px, 100%)' }} onClick={(e) => e.stopPropagation()}>
            <div className="db-row-between">
              <div>
                <strong>编辑 {soulModal.name} 的 SOUL.md</strong>
                <div className="db-mono db-kpi-hint">{soulModal.path}</div>
              </div>
              <button className="db-btn db-btn-sm" onClick={() => setSoulModal(null)}>关闭</button>
            </div>
            <textarea
              className="db-textarea db-mono"
              style={{ minHeight: 340 }}
              value={soulModal.content}
              onChange={(e) => setSoulModal({ ...soulModal, content: e.target.value })}
            />
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setSoulModal(null)}>取消</button>
              <button
                className="db-btn db-btn-primary"
                onClick={async () => {
                  await api.writeBotSoul(soulModal.id, soulModal.content)
                  setSoulModal(null)
                  props.onToast('SOUL.md 已保存')
                }}
              >
                保存人设
              </button>
            </div>
          </div>
        </div>
      )}

      <DirectoryBrowserModal
        open={dirOpen}
        initialPath={editing?.defaultCwd}
        onClose={() => setDirOpen(false)}
        onSelect={(p) => editing && setEditing({ ...editing, defaultCwd: p })}
      />
    </div>
  )
}
