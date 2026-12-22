import { MarkdownEditor } from './components/MarkdownEditor'
import { Modal } from './components/Modal'
import { useEffect, useMemo, useRef, useState } from 'react'
import { Search, Plus, Save, Trash2 } from 'lucide-react'
import { api, formatTime } from '../lib/api'
import type { BotProfile, MemoryEntryMeta } from '../lib/types'

export function MemoryView(props: {
  memories: MemoryEntryMeta[]
  bots: BotProfile[]
  onRefresh: () => Promise<void>
  onToast: (msg: string, isError?: boolean) => void
  initialBotFilter?: string | null
}) {
  const [filterScope, setFilterScope] = useState<string>('all')
  const [botFilter, setBotFilter] = useState<string>(props.initialBotFilter ?? '')
  const [query, setQuery] = useState('')
  const [selected, setSelected] = useState<MemoryEntryMeta | null>(null)
  const readSequence = useRef(0)
  const [content, setContent] = useState('')
  const [rawMode, setRawMode] = useState(true)
  const [newTopicOpen, setNewTopicOpen] = useState(false)
  const [topicDraft, setTopicDraft] = useState({ botId: props.initialBotFilter ?? props.bots[0]?.id ?? 'main', topic: '', summary: '' })

  useEffect(() => {
    if (props.initialBotFilter) {
      setFilterScope('bot')
      setBotFilter(props.initialBotFilter)
    }
  }, [props.initialBotFilter])

  const filtered = useMemo(() => {
    return props.memories.filter((m) => {
      if (filterScope !== 'all' && m.scope !== filterScope) return false
      if (filterScope === 'bot' && botFilter && m.botId !== botFilter) return false
      if (query.trim()) {
        const q = query.trim().toLowerCase()
        return (
          m.title.toLowerCase().includes(q) ||
          (m.summary?.toLowerCase().includes(q) ?? false) ||
          m.id.toLowerCase().includes(q)
        )
      }
      return true
    })
  }, [props.memories, filterScope, botFilter, query])

  const openEntry = async (m: MemoryEntryMeta) => {
    const seq = ++readSequence.current
    try {
      const res = await api.readMemory({ scope: m.scope, botId: m.botId, chatKey: m.chatKey, topic: m.topic })
      if (seq !== readSequence.current) return
      setSelected(m)
      setContent(res.raw)
    } catch (err) {
      if (seq === readSequence.current) props.onToast(String(err), true)
    }
  }

  const saveSelected = async () => {
    if (!selected) return
    try {
      await api.writeMemory({
        scope: selected.scope,
        botId: selected.botId,
        chatKey: selected.chatKey,
        topic: selected.topic,
        content,
        rawMode,
      })
      await props.onRefresh()
      props.onToast('记忆文件已保存')
    } catch (err) {
      props.onToast(err instanceof Error ? err.message : String(err), true)
    }
  }

  return (
    <div className="db-col">
      <div className="db-row-between">
        <div>
          <strong>记忆文件</strong>
          <div className="db-kpi-hint">查看并编辑当前角色的记忆。</div>
        </div>
        <button className="db-btn db-btn-primary" onClick={() => setNewTopicOpen(true)}>
          <Plus size={13} /> 新建专题记忆
        </button>
      </div>

      <div className="db-split">
        <div className="db-card" style={{ padding: 10 }}>
          <div className="db-row">
            <Search size={13} style={{ color: 'var(--text-faint)' }} />
            <input className="db-input" placeholder="筛选记忆…" value={query} onChange={(e) => setQuery(e.target.value)} />
          </div>
          {!props.initialBotFilter && <div className="db-row" style={{ flexWrap: 'wrap' }}>
            {(['all', 'team', 'bot', 'chat'] as const).map((s) => (
              <button
                key={s}
                type="button"
                className={`db-btn db-btn-sm ${filterScope === s ? 'db-btn-primary' : ''}`}
                onClick={() => setFilterScope(s)}
              >
                {s === 'all' ? '全部' : s === 'team' ? '团队' : s === 'bot' ? 'Bot' : '会话'}
              </button>
            ))}
          </div>}
          <div className="db-list">
            {!filtered.length && <div className="db-empty">{query ? '没有匹配的记忆' : '暂无记忆文件'}</div>}
            {filtered.map((m) => (
              <button
                key={m.id}
                type="button"
                className={`db-list-item ${selected?.id === m.id ? 'is-active' : ''}`}
                onClick={() => void openEntry(m)}
              >
                <div className="db-row-between">
                  <strong style={{ fontSize: 12.5 }}>{m.title}</strong>
                  <span className="db-badge">{m.scope}</span>
                </div>
                <div className="db-kpi-hint">{m.summary || m.id}</div>
              </button>
            ))}
          </div>
        </div>

        <div className="db-card">
          {!selected ? (
            <div className="db-empty">从左侧选择一份记忆文件查看或编辑</div>
          ) : (
            <>
              <div className="db-row-between">
                <div>
                  <strong>{selected.title}</strong>
                  <div className="db-mono db-kpi-hint">
                    {selected.filePath} · ~{selected.estimatedTokens} tokens · 更新于 {formatTime(selected.updatedAt)}
                  </div>
                </div>
                <div className="db-row editor-bar">
                  {selected.scope !== 'team' && (
                    <button
                      className="db-btn db-btn-sm db-btn-danger"
                      onClick={async () => {
                        if (!confirm(`确定删除记忆「${selected.title}」吗？`)) return
                        await api.deleteMemory({
                          scope: selected.scope,
                          botId: selected.botId,
                          chatKey: selected.chatKey,
                          topic: selected.topic,
                        })
                        setSelected(null)
                        await props.onRefresh()
                        props.onToast('记忆已删除')
                      }}
                    >
                      <Trash2 size={12} /> 删除
                    </button>
                  )}
                  <button className="db-btn db-btn-primary db-btn-sm" onClick={() => void saveSelected()}>
                    <Save size={12} /> 保存
                  </button>
                </div>
              </div>
              <MarkdownEditor key={selected.id} label="编辑记忆" value={content} onChange={setContent}
                showMetadata={rawMode} onShowMetadata={setRawMode} />
            </>
          )}
        </div>
      </div>

      {newTopicOpen && (
        <Modal label="新建专题记忆" onClose={() => setNewTopicOpen(false)}>
          <div className="db-modal" style={{ width: 'min(460px, 100%)' }}>
            <strong>新建专题记忆</strong>
            <div className="db-field">
              <label className="db-label">所属角色</label>
              <select className="db-select" value={topicDraft.botId} disabled={!!props.initialBotFilter}
                onChange={e => setTopicDraft({ ...topicDraft, botId: e.target.value })}>
                <option value="__assistant__">主助理</option>
                {props.bots.map(b => <option key={b.id} value={b.id}>{b.name}</option>)}
              </select>
            </div>
            <div className="db-field">
              <label className="db-label">专题标识（英文/数字，如 rust-rules）</label>
              <input className="db-input db-mono" value={topicDraft.topic} onChange={(e) => setTopicDraft({ ...topicDraft, topic: e.target.value })} />
            </div>
            <div className="db-field">
              <label className="db-label">摘要</label>
              <input className="db-input" value={topicDraft.summary} onChange={(e) => setTopicDraft({ ...topicDraft, summary: e.target.value })} />
            </div>
            <div className="db-row" style={{ justifyContent: 'flex-end' }}>
              <button className="db-btn" onClick={() => setNewTopicOpen(false)}>取消</button>
              <button
                className="db-btn db-btn-primary"
                onClick={async () => {
                  if (!topicDraft.topic.trim()) return
                  await api.writeMemory({
                    scope: 'bot',
                    botId: topicDraft.botId,
                    topic: topicDraft.topic.trim(),
                    summary: topicDraft.summary.trim() || undefined,
                    content: `# ${topicDraft.topic.trim()}\n\n`,
                    rawMode: false,
                  })
                  setNewTopicOpen(false)
                  await props.onRefresh()
                  props.onToast('专题记忆已创建')
                }}
              >
                创建
              </button>
            </div>
          </div>
        </Modal>
      )}
    </div>
  )
}
