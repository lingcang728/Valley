import { useEffect, type RefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { Mic01Icon } from '@hugeicons/core-free-icons'
import { useOverlayDrag } from './useOverlayDrag'
import { useWave, type Meter } from './useWave'

type BallProps = {
  id: number
  state: 'ball' | 'listening' | 'working'
  level: RefObject<Meter>
}

export function RecordingBall({ id, state, level }: BallProps) {
  const idle = state === 'ball'
  const listening = state === 'listening'
  const meter = useWave(listening, level)
  const label = idle ? '开始说话' : listening ? '完成录音' : '处理中，右键取消'
  const dismiss = () => void invoke(idle ? 'ball_dismiss' : 'capsule_cancel', { id })
  const activate = () => {
    if (idle) void invoke('ball_start', { id })
    else if (listening) void invoke('capsule_done')
  }

  const { drag, handlers } = useOverlayDrag(id, false, activate)

  useEffect(() => {
    if (!idle) return
    let timer = 0
    const enter = () => window.clearTimeout(timer)
    const leave = () => {
      enter()
      if (!drag.current) timer = window.setTimeout(() => void invoke('ball_dismiss', { id }), 2000)
    }
    if (!document.documentElement.matches(':hover')) {
      timer = window.setTimeout(() => {
        if (!drag.current && !document.documentElement.matches(':hover')) void invoke('ball_dismiss', { id })
      }, 4000)
    }
    document.documentElement.addEventListener('mouseenter', enter)
    document.documentElement.addEventListener('mouseleave', leave)
    return () => {
      enter()
      document.documentElement.removeEventListener('mouseenter', enter)
      document.documentElement.removeEventListener('mouseleave', leave)
    }
  }, [idle, id])

  return (
    <div
      className="recording-ball touch-none"
      data-phase={state}
      {...handlers}
      onContextMenu={(e) => {
        e.preventDefault()
        dismiss()
      }}
    >
      <button
        type="button"
        aria-label={label}
        tabIndex={-1}
        className="capsule-ball-btn"
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') activate()
        }}
      >
        <span className="relative grid size-10 place-items-center" aria-hidden>
          <span className="ball-face ball-ready">
            <HugeiconsIcon icon={Mic01Icon} size={22} />
          </span>
          <span className="ball-face ball-signal flex-col">
            <span ref={meter} className="flex h-6 items-center gap-0.5">
              {Array.from({ length: 7 }, (_, i) => (
                <span key={i} className="capsule-wave-bar bg-current" />
              ))}
            </span>
          </span>
          <span className="ball-face ball-busy gap-1">
            {[0, 1, 2].map((i) => (
              <span
                key={i}
                className="capsule-dot size-1.5 rounded-full bg-current"
                style={{ animationDelay: `${i * 150}ms` }}
              />
            ))}
          </span>
        </span>
      </button>
    </div>
  )
}
