import { isValidElement, memo, useEffect, useState, type ReactNode } from 'react'
import Markdown, { type Components } from 'react-markdown'
import remarkBreaks from 'remark-breaks'
import remarkGfm from 'remark-gfm'
import { Check, Copy, ExternalLink, Image as ImageIcon, TriangleAlert } from 'lucide-react'
import { openUrl } from '@tauri-apps/plugin-opener'
import { isTauri } from '../../lib/api'

export function CopyButton({ value, label, compact }: { value: string; label: string; compact?: boolean }) {
  const [state, setState] = useState<'idle' | 'done' | 'failed'>('idle')
  useEffect(() => {
    if (state === 'idle') return
    const timer = window.setTimeout(() => setState('idle'), 1800)
    return () => window.clearTimeout(timer)
  }, [state])
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setState('done')
    } catch {
      setState('failed')
    }
  }
  const text = state === 'done' ? '已复制' : state === 'failed' ? '复制失败' : label
  const Icon = state === 'done' ? Check : state === 'failed' ? TriangleAlert : Copy
  return (
    <button type="button" className={`copy-btn is-${state}`} onClick={copy} title={text} aria-label={text}>
      <Icon size={14} />
      {!compact && <span>{state === 'idle' ? '复制' : text}</span>}
    </button>
  )
}

function WebLink({ children, href, title }: { children: ReactNode; href?: string; title?: string }) {
  if (!href || !/^https?:\/\//i.test(href)) return <>{children}</>
  return (
    <a href={href} title={title || href} target="_blank" rel="noreferrer noopener"
      onClick={(event) => {
        if (!isTauri()) return
        event.preventDefault()
        void openUrl(href).catch(() => window.alert('无法打开链接，请复制后在浏览器中访问。'))
      }}>
      {children}<ExternalLink size={12} />
    </a>
  )
}

const plugins = [remarkGfm, remarkBreaks]
const components: Components = {
  pre({ children }) {
    if (!isValidElement<{ className?: string; children?: string }>(children)) {
      return <pre>{children}</pre>
    }
    const code = children.props.children?.replace(/\n$/, '') ?? ''
    const lang = children.props.className?.match(/language-(\S+)/)?.[1] || 'text'
    return (
      <div className="im-code-block">
        <div className="im-code-head">
          <span>{lang}</span>
          <CopyButton value={code} label="复制代码" />
        </div>
        <pre tabIndex={0}>{children}</pre>
      </div>
    )
  },
  table({ children }) {
    return <div className="table-scroll" tabIndex={0}><table>{children}</table></div>
  },
  a({ children, href, title }) {
    return <WebLink href={href} title={title}>{children}</WebLink>
  },
  // Never fetch remote images automatically from messages or memory files.
  img({ alt, src }) {
    return <span title={src}><ImageIcon size={14} /> {alt || '图片'}</span>
  },
}

export const RichMessage = memo(function RichMessage({ content }: { content: string }) {
  return (
    <div className="im-rich">
      <Markdown remarkPlugins={plugins} components={components}>{content}</Markdown>
    </div>
  )
})
