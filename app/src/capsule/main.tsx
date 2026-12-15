import '../styles.css'
import './capsule.css'

import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { GlassButton, setGlassTempo } from '@/components/liquid-glass'
import { RecordingBall } from './RecordingBall'
import { CapsuleView, type CapsuleState } from './CapsuleView'

setGlassTempo('quick')

interface CapsulePayload {
  state: CapsuleState | 'ball'
  orb?: number
  generation?: number
  drag_id?: number
  history_ball?: boolean
  floating?: boolean
  text: string
  note: string
}

function CapsuleApp() {
  const [payload, setPayload] = useState<CapsulePayload>({ state: 'hidden', text: '', note: '' })
  // 电平直接写进 Ref，只有波纹条订阅采样。
  const levelRef = useRef({ value: 0, at: -Infinity })

  useEffect(() => {
    const unlistenCapsule = listen<CapsulePayload>('capsule', ({ payload: next }) => {
      if (next.state === 'listening') levelRef.current = { value: 0, at: -Infinity }
      setPayload(next)
    })
    const unlistenLevel = listen<number>('level', ({ payload: v }) => {
      levelRef.current = { value: v, at: performance.now() }
      window.dispatchEvent(new Event('valley-level'))
    })
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') void invoke('capsule_cancel')
    }
    document.addEventListener('keydown', onKey)
    return () => {
      void unlistenCapsule.then((f) => f())
      void unlistenLevel.then((f) => f())
      document.removeEventListener('keydown', onKey)
    }
  }, [])

  if (payload.history_ball && payload.drag_id && (payload.state === 'listening' || payload.state === 'working')) {
    return <RecordingBall key={payload.drag_id} id={payload.drag_id} state={payload.state} compact rewrite={false} level={levelRef} />
  }
  if (payload.orb && (payload.state === 'ball' || payload.state === 'listening' || payload.state === 'working')) {
    return <RecordingBall key={payload.orb} id={payload.orb} state={payload.state} rewrite={payload.note === '改写'} level={levelRef} />
  }
  if (payload.state === 'ball') return null
  if (payload.floating && (payload.state === 'error' || payload.state === 'toast')) {
    return <div className="floating-note">
      <GlassButton size="sm" pull={false} className="max-w-[calc(100vw-24px)] text-hint text-ink"
        onClick={() => void invoke('capsule_close', { id: payload.generation })}>
        <span className="truncate">{payload.text}</span>
      </GlassButton>
    </div>
  }
  return (
    <CapsuleView
      generation={payload.generation}
      dragId={payload.drag_id}
      state={payload.state}
      active={payload.state !== 'hidden'}
      levelRef={levelRef}
      text={payload.text}
      note={payload.note}
      onCancel={() => void invoke('capsule_cancel')}
      onDone={() => void invoke('capsule_done')}
      onCopy={() => void invoke('capsule_copy', { id: payload.generation })}
      onClose={() => void invoke('capsule_close', { id: payload.generation })}
    />
  )
}

createRoot(document.getElementById('capsule-root')!).render(<CapsuleApp />)
