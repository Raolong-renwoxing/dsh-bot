import { useEffect, useMemo, useState } from 'react'

export interface PaletteItem {
  id: string
  group: string
  title: string
  subtitle?: string
  action: () => void
}

export function CommandPalette(props: {
  open: boolean
  items: PaletteItem[]
  onClose: () => void
}) {
  const [query, setQuery] = useState('')

  useEffect(() => {
    if (props.open) setQuery('')
  }, [props.open])

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    if (!q) return props.items
    return props.items.filter(
      (i) =>
        i.title.toLowerCase().includes(q) ||
        i.group.toLowerCase().includes(q) ||
        (i.subtitle?.toLowerCase().includes(q) ?? false),
    )
  }, [props.items, query])

  if (!props.open) return null

  return (
    <div className="db-modal-backdrop" onClick={props.onClose}>
      <div className="db-modal" style={{ width: 'min(520px, 100%)', padding: 12 }} onClick={(e) => e.stopPropagation()}>
        <input
          className="db-input"
          autoFocus
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="搜索页面、操作、Bot、记忆…"
          onKeyDown={(e) => {
            if (e.key === 'Escape') props.onClose()
            if (e.key === 'Enter' && filtered[0]) {
              filtered[0].action()
              props.onClose()
            }
          }}
        />
        <div className="db-list" style={{ maxHeight: 320 }}>
          {filtered.length === 0 ? (
            <div className="db-kpi-hint" style={{ padding: 16, textAlign: 'center' }}>没有匹配项</div>
          ) : (
            filtered.map((item) => (
              <button
                key={item.id}
                type="button"
                className="db-list-item"
                onClick={() => {
                  item.action()
                  props.onClose()
                }}
              >
                <div className="db-row-between">
                  <strong>{item.title}</strong>
                  <span className="db-badge">{item.group}</span>
                </div>
                {item.subtitle && <div className="db-kpi-hint">{item.subtitle}</div>}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  )
}
