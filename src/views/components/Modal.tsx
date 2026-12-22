import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

/** Keep tab navigation inside the top dialog, including the nested folder picker. */
export function Modal({ label, onClose, children }: {
  label: string
  onClose: () => void
  children: ReactNode
}) {
  const ref = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const modal = ref.current!
    const previous = document.activeElement
    const controls = () => Array.from(modal.querySelectorAll<HTMLElement>(
      'button:not(:disabled), input:not(:disabled), textarea:not(:disabled), select:not(:disabled), a[href], [tabindex="0"]',
    )).filter(el => el.tabIndex >= 0 && el.getClientRects().length)
    const initial = modal.querySelector<HTMLElement>('[data-initial-focus]') ?? modal
    initial.focus({ preventScroll: true })
    const trapFocus = (event: KeyboardEvent) => {
      if (event.key !== 'Tab' || !modal.contains(event.target as Node)) return
      const items = controls()
      const first = items[0]
      const last = items[items.length - 1]
      if (!first || event.target === modal || event.target === (event.shiftKey ? first : last)) {
        event.preventDefault()
        const next = event.shiftKey ? last : first
        next?.focus()
      }
    }
    modal.addEventListener('keydown', trapFocus)
    return () => {
      modal.removeEventListener('keydown', trapFocus)
      if (previous instanceof HTMLElement) previous.focus({ preventScroll: true })
    }
  }, [])

  return createPortal(
    <div className="db-modal-backdrop" role="dialog" aria-modal="true" aria-label={label}
      ref={ref} tabIndex={-1}
      onClick={(e) => { if (e.target === e.currentTarget) onClose() }}
      onKeyDown={(e) => {
        if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
          e.stopPropagation()
          onClose()
        }
      }}>
      {children}
    </div>, document.body,
  )
}
