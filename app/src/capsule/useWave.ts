import { useLayoutEffect, useRef, type RefObject } from 'react'
import { WaveEnvelope, WaveHistory } from './wave'

export type Meter = { value: number; at: number }

const PREVIEW_WAVE = [0.22, 0.36, 0.5, 0.64, 0.44, 0.72, 0.88, 0.58, 0.8, 0.96, 0.84, 0.68, 0.9, 0.52, 0.7, 0.44, 0.56, 0.38, 0.28, 0.22, 0.18]

// 原生电平事件直接驱动波纹，CSS 在两次采样间插值。预览静止态画一帧波形，悬停时再播放动画。
export function useWave(running: boolean, meter?: RefObject<Meter>, level?: number, rewrite = false) {
  const root = useRef<HTMLSpanElement>(null)
  const latest = useRef(level)
  latest.current = level
  useLayoutEffect(() => {
    if (!root.current) return
    const bars = Array.from(root.current.children) as HTMLElement[]
    if (!running) {
      if (!meter) {
        const offset = rewrite ? 2 : 0
        bars.forEach((bar, i) => {
          const h = PREVIEW_WAVE[i + offset] ?? 0.24
          const transform = 'scaleY(' + h.toFixed(3) + ')'
          if (bar.style.transform !== transform) bar.style.transform = transform
        })
      }
      return
    }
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
    const timer = window.setInterval(draw, meter ? 160 : 90)
    return () => {
      window.removeEventListener('valley-level', event)
      window.clearInterval(timer)
    }
  }, [running, meter, rewrite])
  return root
}
