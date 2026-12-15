import { useLayoutEffect, useRef, type RefObject } from 'react'
import { WaveEnvelope, WaveHistory } from './wave'

export type Meter = { value: number; at: number }

// 原生电平事件直接驱动波纹，CSS 在两次采样间插值。预览才用演示数据。
export function useWave(running: boolean, meter?: RefObject<Meter>, level?: number, rewrite = false) {
  const root = useRef<HTMLSpanElement>(null)
  const latest = useRef(level)
  latest.current = level
  useLayoutEffect(() => {
    if (!running || !root.current) return
    const bars = Array.from(root.current.children) as HTMLElement[]
    const radius = (bars.length - 1) / 2
    const history = new WaveHistory()
    const envelope = new WaveEnvelope()
    let last = -Infinity
    const draw = () => {
      const now = performance.now()
      const sample = meter?.current
      if (sample) {
        if (sample.at === last && now - last <= 200) return
        if (sample.at !== last) history.push(envelope.push(sample.value, sample.at), sample.at)
        last = sample.at
      } else {
        history.push(latest.current ?? (0.18 + 0.72 * Math.abs(Math.sin(now / 132) * Math.sin(now / 288))), now)
      }
      bars.forEach((bar, i) => {
        const transform = 'scaleY(' + history.smoothHeight(Math.abs(i - radius), radius, now).toFixed(3) + ')'
        if (bar.style.transform !== transform) bar.style.transform = transform
      })
    }
    draw()
    const event = () => draw()
    if (meter) window.addEventListener('valley-level', event)
    const timer = window.setInterval(draw, meter ? 160 : 40)
    return () => {
      window.removeEventListener('valley-level', event)
      window.clearInterval(timer)
    }
  }, [running, meter, rewrite])
  return root
}
