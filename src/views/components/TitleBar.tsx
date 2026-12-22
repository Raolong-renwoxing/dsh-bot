import { useEffect, useState, type MouseEvent } from 'react'
import { Copy, Minus, Square, X } from 'lucide-react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { api, isTauri } from '../../lib/api'

const NO_DRAG_SELECTOR =
  'button, a, input, select, textarea, label, summary, [role="button"], [role="link"], [contenteditable="true"], [data-no-drag]'

/**
 * Shared mousedown handler for frameless window drag zones.
 * Uses the native `start_window_drag` command instead of `data-tauri-drag-region`
 * so quick clicks never wedge tao's Windows `dragging` state flag.
 */
export function handleWindowDragMouseDown(e: MouseEvent<HTMLElement>) {
  if (!isTauri() || e.button !== 0) return
  const target = e.target as HTMLElement | null
  if (target?.closest(NO_DRAG_SELECTOR)) return

  e.preventDefault()
  if (e.detail === 2) {
    void getCurrentWindow().toggleMaximize().catch(() => {})
    return
  }
  if (e.detail === 1) {
    void api.startWindowDrag().catch(() => {
      void getCurrentWindow().startDragging().catch(() => {})
    })
  }
}

export function TitleBar() {
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    if (!isTauri()) return
    const win = getCurrentWindow()
    let unlisten: (() => void) | undefined
    void win.isMaximized().then(setMaximized).catch(() => {})
    void win
      .onResized(() => {
        void win.isMaximized().then(setMaximized).catch(() => {})
      })
      .then((fn) => {
        unlisten = fn
      })
      .catch(() => {})
    return () => {
      unlisten?.()
    }
  }, [])

  if (!isTauri()) return null

  const win = getCurrentWindow()

  return (
    <header className="titlebar" aria-label="窗口标题栏">
      <div
        className="titlebar-left"
        onMouseDown={handleWindowDragMouseDown}
      />
      <div
        className="titlebar-right"
        onMouseDown={handleWindowDragMouseDown}
      >
        <div className="titlebar-drag-fill" />
        <div className="titlebar-controls" data-no-drag>
          <button
            type="button"
            className="titlebar-btn"
            aria-label="最小化"
            title="最小化"
            onClick={() => void win.minimize()}
          >
            <Minus size={14} strokeWidth={1.7} />
          </button>
          <button
            type="button"
            className="titlebar-btn"
            aria-label={maximized ? '向下还原' : '最大化'}
            title={maximized ? '向下还原' : '最大化'}
            onClick={() => void win.toggleMaximize()}
          >
            {maximized ? <Copy size={12} strokeWidth={1.7} /> : <Square size={12} strokeWidth={1.7} />}
          </button>
          <button
            type="button"
            className="titlebar-btn is-close"
            aria-label="关闭"
            title="关闭"
            onClick={() => void win.close()}
          >
            <X size={15} strokeWidth={1.7} />
          </button>
        </div>
      </div>
    </header>
  )
}
