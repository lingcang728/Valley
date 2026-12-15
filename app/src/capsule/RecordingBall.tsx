import { useEffect, useRef, type RefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { Mic01Icon } from '@hugeicons/core-free-icons'
import { GlassButton } from '@/components/liquid-glass'

import { useOverlayDrag } from './useOverlayDrag'
import { useWave, type Meter } from './useWave'

type BallProps = {
  id: number
  state: 'ball' | 'listening' | 'working'
  rewrite: boolean
  compact?: boolean
  level: RefObject<Meter>
}

export function RecordingBall({ id, state, rewrite, level, compact = false }: BallProps) {
  const idle = state === 'ball'
  const listening = state === 'listening'
  const editing = useRef(rewrite).current
  const meter = useWave(listening, level)
  const label = compact
    ? (listening ? '山谷仅记历史，点击完成山谷录音，右键取消' : '山谷正在处理，右键取消')
    : idle ? (rewrite ? '开始改写选区' : '开始说话') : listening ? '完成录音' : '处理中，右键取消'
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
  return <div className="recording-ball touch-none" data-phase={state} {...handlers}
    onContextMenu={e => { e.preventDefault(); dismiss() }}>
    <GlassButton aria-label={label} tabIndex={-1} size={compact ? 'sm' : 'lg'} material="tinted" pull={false}
      className={`${compact ? 'size-8' : 'size-12'} !px-0 bg-brand text-white [&_svg]:!size-6`}
      onKeyDown={e => { if (e.key === 'Enter' || e.key === ' ') activate() }}>
      <span className={`relative grid ${compact ? 'size-6' : 'size-10'} place-items-center`} aria-hidden>
        {!compact && <span className="ball-face ball-ready">
          {editing ? <span className="text-hint">改写</span> : <HugeiconsIcon icon={Mic01Icon} />}
        </span>}
        <span className="ball-face ball-signal flex-col">
          <span ref={meter} className={editing || compact ? 'flex h-4 items-center gap-0.5' : 'flex h-6 items-center gap-0.5'}>
            {Array.from({ length: compact ? 5 : 7 }, (_, i) => <span key={i} className="capsule-wave-bar bg-current" />)}
          </span>
          {editing && <span className="mt-0.5 text-meta leading-none">改写</span>}
        </span>
        <span className="ball-face ball-busy gap-1">
          {[0, 1, 2].map(i => <span key={i} className="capsule-dot size-1.5 rounded-full bg-current"
            style={{ animationDelay: i * 150 + 'ms' }} />)}
        </span>
      </span>
    </GlassButton>
  </div>
}
