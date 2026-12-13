import { useEffect, useRef, type PointerEvent } from 'react'
import { invoke } from '@tauri-apps/api/core'

// 不调用系统 startDragging，避免抢走目标窗口的键盘焦点。
export function useOverlayDrag(id: number, expanded: boolean, activate?: () => void) {
  const drag = useRef<{ pointer: number; x: number; y: number; dx: number; dy: number; moved: boolean } | null>(null)
  const frame = useRef(0)
  const reset = () => {
    drag.current = null
    cancelAnimationFrame(frame.current)
    frame.current = 0
  }
  useEffect(() => reset, [id, expanded])
  const move = (e: PointerEvent<HTMLElement>) => {
    const d = drag.current
    if (!d || d.pointer !== e.pointerId || !(e.buttons & 1)) return
    if (Math.hypot(e.screenX - d.x, e.screenY - d.y) >= 5) d.moved = true
    if (!d.moved || frame.current) return
    frame.current = requestAnimationFrame(() => {
      frame.current = 0
      if (drag.current !== d) return
      void invoke('overlay_move', { id, expanded, dx: d.dx, dy: d.dy })
    })
  }
  const handlers = {
    onPointerDownCapture(e: PointerEvent<HTMLElement>) {
      if (!id || e.button !== 0 || !e.isPrimary) return
      e.preventDefault()
      e.currentTarget.setPointerCapture(e.pointerId)
      drag.current = { pointer: e.pointerId, x: e.screenX, y: e.screenY,
        dx: e.clientX - innerWidth / 2, dy: e.clientY - innerHeight / 2, moved: false }
    },
    onPointerMoveCapture: move,
    onPointerUpCapture(e: PointerEvent<HTMLElement>) {
      const d = drag.current
      if (!d || d.pointer !== e.pointerId || e.button !== 0) return
      reset()
      if (!d.moved && Math.hypot(e.screenX - d.x, e.screenY - d.y) < 5) activate?.()
    },
    onPointerCancel: reset,
    onLostPointerCapture: reset,
  }
  return { drag, handlers }
}
