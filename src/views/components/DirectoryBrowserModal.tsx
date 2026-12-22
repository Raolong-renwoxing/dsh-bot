import { usePage } from './ChoiceCard'
import { Modal } from './Modal'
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
    if (props.open) {
      setListing(null)
      void load(props.initialPath)
    }
  }, [props.open, props.initialPath])

  const page = usePage(listing?.entries ?? [], listing?.path ?? '')
  if (!props.open) return null

  const openNative = async () => {
    try {
      const picked = await api.pickNativeFolder()
      if (picked) {
        props.onSelect(picked)
        props.onClose()
      }
    } catch (err) {
      setError(String(err))
    }
  }

  return (
    <Modal label="选择工作目录" onClose={props.onClose}>
      <div className="db-modal">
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
            {listing?.path ?? (loading ? '加载中…' : '无法读取目录')}
          </span>
        </div>
        <div ref={page.list} className="db-list" style={{ maxHeight: 300 }}>
          {!loading && listing?.entries.length === 0 && <div className="db-empty">当前目录没有子文件夹</div>}
          {page.visible.map((e) => (
            <button
              key={e.path}
              disabled={loading}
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
        {page.pager}
        <div className="db-row" style={{ justifyContent: 'flex-end' }}>
          <button className="db-btn" onClick={props.onClose}>取消</button>
          <button
            className="db-btn db-btn-primary"
            disabled={!listing?.path || loading}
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
    </Modal>
  )
}
