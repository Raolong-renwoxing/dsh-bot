import { useState } from 'react'
import { Eye, Pencil } from 'lucide-react'
import { RichMessage } from './RichMessage'

export function MarkdownEditor({ label, value, onChange, showMetadata, onShowMetadata }: {
  label: string
  value: string
  onChange: (text: string) => void
  showMetadata?: boolean
  onShowMetadata?: (enabled: boolean) => void
}) {
  const [preview, setPreview] = useState(false)
  const prefix = onShowMetadata ? value.match(/^---\r?\n[\s\S]*?\r?\n---(?:\r?\n|$)/)?.[0] ?? '' : ''
  const body = value.slice(prefix.length)
  return (
    <>
      <div className="db-row-between">
        <div className="db-segmented">
          <button className={`db-seg-btn ${preview ? '' : 'is-active'}`} aria-pressed={!preview} onClick={() => setPreview(false)}>
            <Pencil size={13} /> 编辑
          </button>
          <button className={`db-seg-btn ${preview ? 'is-active' : ''}`} aria-pressed={preview} onClick={() => setPreview(true)}>
            <Eye size={14} /> 预览
          </button>
        </div>
        {onShowMetadata && !preview && (
          <label className="db-row db-kpi-hint">
            <input type="checkbox" checked={showMetadata} onChange={e => onShowMetadata(e.target.checked)} />
            显示文件头
          </label>
        )}
      </div>
      {preview ? (
        <div className="markdown-preview">
          {body.trim() ? <RichMessage content={body} /> : <div className="db-empty">暂无正文</div>}
        </div>
      ) : (
        <textarea className="db-textarea db-mono" aria-label={label} style={{ minHeight: 310 }}
          value={showMetadata ? value : body}
          onChange={e => onChange((showMetadata ? '' : prefix) + e.target.value)}
        />
      )}
    </>
  )
}
