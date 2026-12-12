import '../styles.css'
import './capsule.css'

import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { setGlassTempo } from '@/components/liquid-glass'
import { CapsuleView, type CapsuleState } from './CapsuleView'

setGlassTempo('quick')

interface CapsulePayload {
  state: CapsuleState
  text: string
  note: string
}

function CapsuleApp() {
  const [payload, setPayload] = useState<CapsulePayload>({ state: 'hidden', text: '', note: '' })
  // 电平直接写进 Ref，由 CapsuleView 的 60fps rAF 消费，彻底消除每 50ms 一次的 React 重渲染。
  const levelRef = useRef(0)

  useEffect(() => {
    const unlistenCapsule = listen<CapsulePayload>('capsule', ({ payload: next }) => {
      if (next.state === 'listening') levelRef.current = 0
      setPayload(next)
    })
    const unlistenLevel = listen<number>('level', ({ payload: v }) => {
      levelRef.current = levelRef.current * 0.3 + v * 0.7
    })
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') void invoke('capsule_close')
    }
    document.addEventListener('keydown', onKey)
    return () => {
      void unlistenCapsule.then((f) => f())
      void unlistenLevel.then((f) => f())
      document.removeEventListener('keydown', onKey)
    }
  }, [])

  return (
    <CapsuleView
      state={payload.state}
      active={payload.state !== 'hidden'}
      levelRef={levelRef}
      text={payload.text}
      note={payload.note}
      onCancel={() => void invoke('capsule_cancel')}
      onDone={() => void invoke('capsule_done')}
      onCopy={() => void invoke('capsule_copy')}
      onClose={() => void invoke('capsule_close')}
    />
  )
}

createRoot(document.getElementById('capsule-root')!).render(<CapsuleApp />)
