import { permissionName } from './components/SessionTools'
import { MarkdownEditor } from './components/MarkdownEditor'
import { Modal } from './components/Modal'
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
  editBot?: BotProfile | null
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

  useEffect(() => {
    if (props.editBot) openEdit(props.editBot)
  }, [props.editBot])

  const saveBot = async () => {
    if (!editing || !editing.name.trim()) {
      props.onToast('请填写 配置名称', true)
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
      props.onToast('执行配置已保存')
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
          <strong>连接器执行配置</strong>
          <div className="db-kpi-hint">仅影响对应的连接器。主助理负责确认意图和分派任务。</div>
        </div>
        <button className="db-btn db-btn-primary" onClick={openCreate}>
          <Plus size={13} /> 新建执行配置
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
              {b.isMain && <span className="db-badge db-badge-blue">默认执行配置</span>}
            </div>
            {b.description && <div className="db-kpi-hint">{b.description}</div>}
            <div className="db-kpi-hint">
              连接器：{b.connectorId ? CONNECTORS.find((c) => c.id === b.connectorId)?.label ?? b.connectorId : '未绑定'}
              {' · '}权限：<span className="db-mono">{permissionName(b.permissionPreset)}</span>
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
                  aria-label={`删除 ${b.name}`}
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
        <Modal label="执行配置" onClose={() => setEditing(null)}>
          <div className="db-modal">
            <div className="db-row-between">
              <strong>{editing.id ? '编辑执行配置' : '新建执行配置'}</strong>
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
              <details className="fold-panel" style={{ gridColumn: '1 / -1' }}>
                <summary>高级设置 · 模型、权限和工作目录</summary>
                <div className="db-form-grid">
                  <div className="db-field">
                    <label className="db-label">连接器</label>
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
                      每个连接器使用一份执行配置。改绑前请先解绑并保存。
                    </div>
                  </div>
                  <div className="db-field">
                    <label className="db-label">默认模型</label>
                    <select className="db-select" value={editing.modelKey} onChange={(e) => setEditing({ ...editing, modelKey: e.target.value })}>
                      <option value="">跟随 DSH 默认</option>
                      {editing.modelKey && !props.catalogs?.models.some((m) => `${m.provider}/${m.model}` === editing.modelKey) && (
                        <option value={editing.modelKey}>{editing.modelKey}</option>
                      )}
                      {(props.catalogs?.models ?? []).map((m) => (
                        <option key={`${m.provider}/${m.model}`} value={`${m.provider}/${m.model}`}>
                          {m.name} ({m.provider})
                        </option>
                      ))}
                    </select>
                  </div>
                  <div className="db-field">
                    <label className="db-label">新对话的默认权限</label>
                    <select className="db-select" value={editing.permissionPreset} onChange={(e) => setEditing({ ...editing, permissionPreset: e.target.value as PermissionPresetId })}>
                      {!props.catalogs?.permissionPresets.some((p) => p.id === editing.permissionPreset) && (
                        <option value={editing.permissionPreset}>{permissionName(editing.permissionPreset)}</option>
                      )}
                      {(props.catalogs?.permissionPresets ?? []).filter(p => ['read-only', 'workspace-write', 'danger-full-access'].includes(p.id)).map((p) => (
                        <option key={p.id} value={p.id}>{permissionName(p.id)}</option>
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
                </div>
                {editing.permissionPreset === 'danger-full-access' &&
                  <div className="db-alert db-alert-warn">完全访问可修改工作区以外的文件，请谨慎使用。</div>}
              </details>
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
                <details className="fold-panel">
                  <summary>工具与协作权限</summary>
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
                      <span>{{ control: '控制', memory: '记忆', schedule: '定时', collab: '协作', files: '文件' }[k]}</span>
                    </label>
                  ))}
                </div>
                </details>
              </div>
              <label className="db-row" style={{ cursor: 'pointer' }}>
                <input type="checkbox" checked={editing.isMain} onChange={(e) => setEditing({ ...editing, isMain: e.target.checked })} />
                <span>设为默认执行配置，用于连接器间协作</span>
              </label>
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setEditing(null)}>取消</button>
              <button className="db-btn db-btn-primary" onClick={() => void saveBot()}>保存</button>
            </div>
          </div>
        </Modal>
      )}

      {soulModal && (
        <Modal label="编辑人设" onClose={() => setSoulModal(null)}>
          <div className="db-modal" style={{ width: 'min(740px, 100%)' }}>
            <div className="db-row-between">
              <div>
                <strong>编辑 {soulModal.name} 的 SOUL.md</strong>
                <div className="db-mono db-kpi-hint">{soulModal.path}</div>
              </div>
              <button className="db-btn db-btn-sm" onClick={() => setSoulModal(null)}>关闭</button>
            </div>
            <MarkdownEditor label="编辑人设" value={soulModal.content}
              onChange={(content) => setSoulModal({ ...soulModal, content })} />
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
        </Modal>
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
