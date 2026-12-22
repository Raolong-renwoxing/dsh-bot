import { useLayoutEffect, useRef, useState } from 'react'
import { ArrowLeft, Check, ChevronLeft, ChevronRight, ListChecks, Search, X } from 'lucide-react'
import type { DesktopGuide } from '../../lib/types'

const PAGE_SIZE = 10

export function usePage<T>(items: T[], resetKey: string) {
  const [index, setIndex] = useState(0)
  const pages = Math.ceil(items.length / PAGE_SIZE)
  const page = Math.max(0, Math.min(index, pages - 1))
  const list = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => setIndex(0), [resetKey])
  useLayoutEffect(() => { list.current?.scrollTo(0, 0) }, [resetKey, page])
  const pager = pages > 1 && (
    <div className="choice-pager">
      <button type="button" aria-label="上一页" disabled={!page} onClick={() => setIndex(page - 1)}><ChevronLeft size={16} /></button>
      <span aria-live="polite">{page + 1} / {pages}</span>
      <button type="button" aria-label="下一页" disabled={page + 1 >= pages} onClick={() => setIndex(page + 1)}><ChevronRight size={16} /></button>
    </div>
  )
  return { list, pager, visible: items.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE) }
}

export function GuideCard({ guide, onReply, busy }: {
  guide: DesktopGuide; onReply: (value: string) => void; busy: boolean
}) {
  const [filter, setFilter] = useState('')
  const multi = guide.multiSelect && guide.options.length > 0
  const selected = guide.selected ?? []
  const choices = guide.options.map(([name, hint], index) => ({ name, hint, index }))
    .filter(({ name, hint }) => (name + hint).toLowerCase().includes(filter.trim().toLowerCase()))
  const { list, visible, pager } = usePage(choices, filter + guide.question)
  useLayoutEffect(() => setFilter(''), [guide.question])
  return (
    <section className="im-row step-choice" aria-label={guide.question} aria-busy={busy}>
      <header>
        <ListChecks size={20} />
        <strong>{guide.question}</strong>
        {!!guide.options.length && <small>{multi ? '已选 ' + selected.length + ' 项' : choices.length + ' 项'}</small>}
      </header>
      {guide.options.length > PAGE_SIZE && (
        <label className="choice-search">
          <Search size={15} />
          <input aria-label="筛选选项" placeholder="搜索全部选项" value={filter} onChange={e => setFilter(e.target.value)} />
          {filter && <button aria-label="清空搜索" onClick={() => setFilter('')}><X size={14} /></button>}
        </label>
      )}
      {guide.options.length ? <div ref={list} className="choice-grid">
        {visible.map(({ name, hint, index }) => {
          const checked = selected.includes(index)
          return (
            <button key={index} disabled={busy} aria-pressed={multi ? checked : undefined}
              title={[name, hint].filter(Boolean).join('\n')} onClick={() => onReply(String(index + 1))}>
              <b>{checked ? <Check size={15} /> : index + 1}</b>
              <span>{name || '未命名'}{hint && <small>{hint}</small>}</span>
              {!multi && <ChevronRight size={15} />}
            </button>
          )
        })}
        {!choices.length && <div className="db-empty">没有匹配的选项</div>}
      </div> : <span>请在下方输入框回复。</span>}
      <footer>
        {guide.canBack && <button disabled={busy} onClick={() => onReply('上一步')}><ArrowLeft size={14} />上一步</button>}
        <button disabled={busy} onClick={() => onReply('取消')}>取消</button>
        {pager}
        {multi && <button className="db-btn db-btn-primary" disabled={busy || !selected.length} onClick={() => onReply('done')}>提交选择</button>}
      </footer>
    </section>
  )
}
