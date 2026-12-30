import '../styles.css'
import './capsule.css'

import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { RecordingBall } from './RecordingBall'
import { CapsuleView, type CapsuleState } from './CapsuleView'

// 透明胶囊窗口固定浅色视觉变量
document.documentElement.dataset.theme = 'light'

interface CapsulePayload {
  state: CapsuleState | 'ball'
  orb?: number
  generation?: number
  drag_id?: number
  floating?: boolean
  /** Typeless 也在录或在整理（它的录音条被山谷藏起来了）。 */
  typeless?: boolean
  text: string
  note: string
}

function CapsuleApp() {
  const [payload, setPayload] = useState<CapsulePayload>({ state: 'hidden', text: '', note: '' })
  const [typeless, setTypeless] = useState(false)
  const levelRef = useRef({ value: 0, at: -Infinity })

  useEffect(() => {
    let since = 0
    let heard = false
    const unlistenCapsule = listen<CapsulePayload>('capsule', ({ payload: next }) => {
      since = performance.now()
      heard = false
      if (next.state === 'listening') levelRef.current = { value: 0, at: -Infinity }
      if (next.typeless !== undefined) setTypeless(next.typeless)
      setPayload(next)
    })
    const unlistenTypeless = listen<boolean>('typeless', ({ payload: on }) => setTypeless(on))
    const unlistenLevel = listen<number>('level', ({ payload: v }) => {
      if (!heard && v > 0) {
        heard = true
        setPayload(p => p.note === '检查麦克风静音' ? {...p, note: ''} : p)
      } else if (!heard && performance.now() - since >= 2200) {
        since = Infinity
        setPayload(p => p.state === 'listening' && !p.note ? {...p, note: '检查麦克风静音'} : p)
      }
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
      void unlistenTypeless.then((f) => f())
      document.removeEventListener('keydown', onKey)
    }
  }, [])

  if (payload.orb && (payload.state === 'ball' || payload.state === 'listening' || payload.state === 'working')) {
    return <RecordingBall key={payload.orb} id={payload.orb} state={payload.state} level={levelRef} />
  }
  if (payload.state === 'ball') return null
  const isUndoToast = payload.state === 'toast' && (payload.note.startsWith('undo\x1f') || payload.note.startsWith('undo2\x1f'))
  if (payload.note !== 'retry' && payload.floating && (payload.state === 'error' || (payload.state === 'toast' && !isUndoToast))) {
    return (
      <div className="floating-note">
        <button
          type="button"
          className="capsule-pill-light max-w-[calc(100vw-24px)] cursor-pointer text-hint font-medium text-ink"
          onClick={() => void invoke('capsule_close', { id: payload.generation })}
        >
          <span className="truncate">{payload.text}</span>
        </button>
      </div>
    )
  }
  return (
    <CapsuleView
      generation={payload.generation}
      dragId={payload.drag_id}
      state={payload.state}
      active={payload.state !== 'hidden'}
      typeless={typeless}
      levelRef={levelRef}
      text={payload.text}
      note={payload.note}
      onRetry={() => void invoke('capsule_retry',{id:payload.generation})}
      onCancel={() => void invoke('capsule_cancel')}
      onDone={() => void invoke('capsule_done')}
      onCopy={() => invoke<boolean>('capsule_copy', { id: payload.generation, text: payload.text }).catch(() => false)}
      onClose={() => void invoke('capsule_close', { id: payload.generation })}
    />
  )
}

createRoot(document.getElementById('capsule-root')!).render(<CapsuleApp />)
