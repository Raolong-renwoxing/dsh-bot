import { useEffect, useMemo, useRef, useState } from 'react'
import { CornerDownLeft, Search } from 'lucide-react'
import { Modal } from './Modal'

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
  const [active, setActive] = useState(0)
  const list = useRef<HTMLDivElement>(null)
  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase()
    return props.items.filter((item) =>
      [item.title, item.group, item.subtitle].some((value) => value?.toLowerCase().includes(q)),
    )
  }, [props.items, query])
  const index = Math.min(active, filtered.length - 1)
  useEffect(() => {
    if (!props.open) {
      setQuery('')
      setActive(0)
    }
  }, [props.open])
  useEffect(() => {
    list.current?.children[index]?.scrollIntoView({ block: 'nearest' })
  }, [index, query])

  if (!props.open) return null
  const select = (item: PaletteItem) => {
    props.onClose()
    item.action()
  }

  return (
    <Modal label="快速搜索" onClose={props.onClose}>
      <div className="db-modal command-palette">
        <div className="palette-field">
          <Search size={18} />
          <input data-initial-focus role="combobox" aria-label="快速搜索" aria-controls="palette-list"
            aria-expanded="true" aria-activedescendant={index >= 0 ? `item-${index}` : undefined}
            value={query} placeholder="搜索 Bot、页面或操作…"
            onChange={(e) => { setQuery(e.target.value); setActive(0) }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || !filtered.length) return
              if (e.key === 'Enter') {
                // Focus returns to the launcher. Prevent this key from clicking it again.
                e.preventDefault()
                select(filtered[index])
              }
              if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
                e.preventDefault()
                setActive((index + (e.key === 'ArrowDown' ? 1 : -1) + filtered.length) % filtered.length)
              }
            }}
          />
          <button className="db-kbd" onClick={props.onClose}>Esc</button>
        </div>
        <div role="listbox" id="palette-list" aria-label="搜索结果" className="db-list" ref={list}>
          {filtered.map((item, i) => (
            <button key={item.id} type="button" role="option" id={`item-${i}`} tabIndex={-1}
              aria-selected={index === i} className={`db-list-item ${index === i ? 'is-active' : ''}`}
              onMouseDown={(e) => e.preventDefault()} onClick={() => select(item)}>
              <span className="palette-group">{item.group}</span>
              <span>{item.title}</span>
              {index === i && <CornerDownLeft size={15} />}
            </button>
          ))}
        </div>
        {!filtered.length && <div className="db-empty">没有匹配的页面或操作</div>}
        <div className="palette-footer">↑ ↓ 选择　 Enter 打开</div>
      </div>
    </Modal>
  )
}
