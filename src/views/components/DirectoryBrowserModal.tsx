import { useEffect, useState } from 'react'
import { Folder, ArrowUp, FolderOpen } from 'lucide-react'
import { api } from '../../lib/api'
import type { DirectoryListingView } from '../../lib/types'

export function DirectoryBrowserModal(props: {
  open: boolean
  initialPath?: string
  onClose: () => void
  onSelect: (path: string) => void
}) {
  const [listing, setListing] = useState<DirectoryListingView | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [loading, setLoading] = useState(false)

  const load = async (target?: string) => {
    setLoading(true)
    setError(null)
    try {
      const res = await api.listDirectory(target)
      setListing(res)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setLoading(false)
    }
  }

  useEffect(() => {
    if (props.open) void load(props.initialPath)
  }, [props.open, props.initialPath])

  if (!props.open) return null

  const openNative = async () => {
    const picked = await api.pickNativeFolder()
    if (picked) {
      props.onSelect(picked)
      props.onClose()
    }
  }

  return (
    <div className="db-modal-backdrop" onClick={props.onClose}>
      <div className="db-modal" onClick={(e) => e.stopPropagation()}>
        <div className="db-row-between">
          <strong>选择工作目录</strong>
          <div className="db-row">
            <button className="db-btn db-btn-sm" onClick={() => void openNative()}>
              <FolderOpen size={13} /> 系统对话框
            </button>
            <button className="db-btn db-btn-sm" onClick={props.onClose}>关闭</button>
          </div>
        </div>
        {error && <div className="db-alert db-alert-err">{error}</div>}
        <div className="db-row">
          <button
            className="db-btn db-btn-sm"
            disabled={!listing?.parent || loading}
            onClick={() => listing?.parent && void load(listing.parent)}
          >
            <ArrowUp size={13} /> 上一级
          </button>
          <span className="db-mono" style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>
            {listing?.path ?? '加载中…'}
          </span>
        </div>
        <div className="db-list" style={{ maxHeight: 300 }}>
          {listing?.entries.map((e) => (
            <button
              key={e.path}
              type="button"
              className="db-list-item"
              onClick={() => void load(e.path)}
            >
              <div className="db-row">
                <Folder size={14} />
                <span>{e.name}</span>
              </div>
            </button>
          ))}
        </div>
        <div className="db-row" style={{ justifyContent: 'flex-end' }}>
          <button className="db-btn" onClick={props.onClose}>取消</button>
          <button
            className="db-btn db-btn-primary"
            disabled={!listing?.path}
            onClick={() => {
              if (listing?.path) {
                props.onSelect(listing.path)
                props.onClose()
              }
            }}
          >
            选中当前目录
          </button>
        </div>
      </div>
    </div>
  )
}
