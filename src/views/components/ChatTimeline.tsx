import { Fragment, memo, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { ArrowDown, CheckCircle2, FolderOpen } from 'lucide-react'
import type { AuditEntry } from '../../lib/types'
import { formatTime } from '../../lib/api'
import { CopyButton, RichMessage } from './RichMessage'

function dayLabel(date: Date) {
  const today = new Date()
  if (today.toDateString() === date.toDateString()) return '今天'
  const yesterday = new Date(today)
  yesterday.setDate(today.getDate() - 1)
  if (yesterday.toDateString() === date.toDateString()) return '昨天'
  return date.toLocaleDateString('zh-CN', {
    year: date.getFullYear() === today.getFullYear() ? undefined : 'numeric',
    month: 'long', day: 'numeric',
  })
}

const chatTime = new Intl.DateTimeFormat('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })

type MessageProps = Pick<AuditEntry, 'ts' | 'category' | 'summary' | 'level'> & {
  name: string
  avatar: string
}

// Pass only display fields so draft updates and repeated audit snapshots can reuse each row.
const Message = memo(function Message({ name, avatar, ...entry }: MessageProps) {
  const date = new Date(entry.ts)
  const time = (
    <time dateTime={entry.ts} title={formatTime(entry.ts)}>
      {Number.isNaN(date.getTime()) ? '—' : chatTime.format(date)}
    </time>
  )
  const copy = <CopyButton label="复制消息" value={entry.summary} compact />
  if (entry.category === 'timeline-user') {
    return (
      <article className="im-row is-me">
        <div className="im-user-message">{entry.summary}</div>
        <div className="im-source">{copy}{time}</div>
      </article>
    )
  }
  const dsh = entry.category === 'timeline-dsh'
  if (!dsh && entry.level === 'info' && /^已在 .+ 新建对话$/.test(entry.summary)) {
    return <div className="im-row im-receipt"><FolderOpen size={14} /><span>{entry.summary}</span>{time}</div>
  }
  if (!dsh && entry.level === 'info' && (
    entry.summary.endsWith('10 分钟内有效。') ||
    entry.summary.startsWith('会话已开启：')
  )) {
    const project = entry.summary.match(/- 项目：\*\*(.+?)\*\*/)?.[1]
    const label = entry.summary.startsWith('会话已开启') ? '已开启对话' : '对话设置'
    return (
      <details className="im-row guide-history">
        <summary>{label}{project && ` · ${project}`}{time}</summary>
        <RichMessage content={entry.summary} />
      </details>
    )
  }
  if (!dsh && entry.level === 'info' && /^(已批准，正在执行|任务已投递到 DSH)/.test(entry.summary)
    && !entry.summary.includes('\n') && entry.summary.length < 64) {
    return (
      <div className="im-row im-receipt">
        <CheckCircle2 size={14} /><span>{entry.summary.startsWith('已批准') ? '已确认' : '任务已发送'}</span>{time}
      </div>
    )
  }
  return (
    <article className="im-row">
      <img className="im-avatar" src={avatar} alt="" />
      <div className="im-col">
        <div className="im-source">
          <strong>{name}</strong>
          {dsh && <span className="im-mentions">@用户 @主助理</span>}
          {time}{copy}
        </div>
        <div className={entry.level === 'info' ? 'im-response' : 'im-response is-warn'}>
          <RichMessage content={entry.summary} />
        </div>
      </div>
    </article>
  )
})

export { GuideCard } from './ChoiceCard'

export function ChatTimeline({ entries, cards=[], name, avatar, executorAvatar, pendingKey, children }: {
  entries: AuditEntry[]
  cards?: {id:string;ts:string;card:ReactNode}[]
  executorAvatar: string
  name: string
  avatar: string
  pendingKey?: string
  children: ReactNode
}) {
  const scrollRef = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const [showJump, setShowJump] = useState(false)
  const last = entries[entries.length - 1]
  const slots=new Map<number,ReactNode[]>()
  for(const c of cards){
    const i=entries.findIndex(e=>Date.parse(e.ts)>Date.parse(c.ts))
    const slot=i<0?entries.length:i
    slots.set(slot,[...(slots.get(slot)??[]),c.card])
  }

  const checkPosition = () => {
    const el = scrollRef.current
    if (!el) return
    follow.current = el.scrollHeight - el.clientHeight - el.scrollTop < 24
    setShowJump(!follow.current)
  }
  // Keep the last message visible as the window, sidebar or composer changes size.
  // Leave the scroll position alone while the user is reading older messages.
  useLayoutEffect(() => {
    const el = scrollRef.current
    if (!el) return
    const observer = new ResizeObserver(() => {
      if (follow.current) el.scrollTop = el.scrollHeight
      checkPosition()
    })
    observer.observe(el)
    return () => observer.disconnect()
  }, [])
  useLayoutEffect(() => {
    const el = scrollRef.current
    if (!el) return
    if (follow.current || last?.category === 'timeline-user') {
      const row = el.querySelector<HTMLElement>('.im-chat > :last-child')
      // Keep the beginning of a long new answer in view.
      el.scrollTop = row && row.clientHeight > el.clientHeight - 32
        ? row.offsetTop - 16
        : el.scrollHeight
    }
    checkPosition()
  }, [last?.ts, last?.category, pendingKey])

  return (
    <div className="im-thread">
      <div className="im-chat-scroll" ref={scrollRef} onScroll={checkPosition} role="log" aria-label="对话记录">
        <div className="im-chat">
          {!entries.length && !cards.length && !pendingKey && (
            <div className="im-empty">
              <img width={92} height={92} src={avatar} alt="" />
              <h2>你好，我是{name}</h2>
              <p>告诉我目标，我会建议项目、会话和模型。你可以随时调整，点击「开始执行」后再交给 DSH。</p>
            </div>
          )}
          {entries.map((entry, i) => {
            if (entry.detail?.guideId && entry.detail.guideId === pendingKey) return null
            if (entry.category === 'timeline-control' && entry.summary.startsWith('已批准，正在执行') &&
              entries[i + 1]?.category === 'timeline-control' && entries[i + 1].summary.startsWith('任务已投递到 DSH')) return null
            const date = new Date(entry.ts)
            const newDay = !i || new Date(entries[i - 1].ts).toDateString() !== date.toDateString()
            return (
              <Fragment key={`${entry.ts}-${entry.category}-${i}`}>
                {slots.get(i)}
                {newDay && <div className="im-day">{dayLabel(date)}</div>}
                <Message ts={entry.ts} category={entry.category} level={entry.level}
                  summary={entry.summary} name={entry.category === 'timeline-dsh' ? 'DSH' : name}
                  avatar={entry.category === 'timeline-dsh' ? executorAvatar : avatar} />
              </Fragment>
            )
          })}
          {slots.get(entries.length)}
          {children}
        </div>
      </div>
      {showJump && (
        <button className="jump-latest" onClick={() => {
          const el = scrollRef.current
          if (el) el.scrollTop = el.scrollHeight
          checkPosition()
        }} aria-label="回到最新消息" title="回到最新消息"><ArrowDown size={17} /></button>
      )}
    </div>
  )
}
