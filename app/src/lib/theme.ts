// Page and theme requests share a single pending DOM update. Chromium may run a
// skipped transition's callback later, so only the active job can consume it.
import { closePopup } from './popup'
import { useCallback, useEffect, useState, useSyncExternalStore } from 'react'
import { flushSync } from 'react-dom'
import { lessMotion } from './motion'

export type ThemeChoice = 'light' | 'dark' | 'system'
export type ResolvedTheme = 'light' | 'dark'

const KEY = 'valley.theme'
const media = () => matchMedia('(prefers-color-scheme: dark)')

const readChoice = (): ThemeChoice => {
  const v = localStorage.getItem(KEY)
  return v === 'light' || v === 'dark' ? v : 'system'
}

const resolveTheme = (choice: ThemeChoice): ResolvedTheme => (choice === 'dark' || (choice === 'system' && media().matches) ? 'dark' : 'light')

let currentResolved: ResolvedTheme = 'light'
const listeners = new Set<() => void>()
const notifyResolved = (next: ResolvedTheme) => {
  if (currentResolved === next) return
  currentResolved = next
  listeners.forEach((fn) => fn())
}

type Change = 'page' | 'theme'
const pending = new Map<Change, () => void>()
let active: ViewTransition | undefined
let sequence = 0
let checkFrame = 0
let waitTimer = 0

function releaseGlassWait() {
  if (checkFrame) cancelAnimationFrame(checkFrame)
  if (waitTimer) clearTimeout(waitTimer)
  checkFrame = 0
  waitTimer = 0
  delete document.documentElement.dataset.waitGlass
}

// 只在过渡开始时刷新一次清玻璃，沿用现有淡变延迟。检查未画出的可见控件，
// 避免隐藏侧卡、滚动区外的按钮或不可用的 WebGL 令换页一直等待。
function refreshGlass(theme: boolean, seq: number) {
  if (seq !== sequence || !active) return
  document.body.dispatchEvent(new Event('scroll'))
  const scope = theme ? document.body : document.querySelector('.page-stage')
  if (!scope) return
  const deadline = performance.now() + 32
  const check = () => {
    if (seq !== sequence || !active) return
    if (!document.hidden && performance.now() < deadline) {
      for (const host of scope.querySelectorAll('[data-glass-host]:not([data-glass-ready])')) {
        if (host.closest<HTMLElement>('.cover-card')?.style.visibility === 'hidden') continue
        const box = host.getBoundingClientRect()
        const clip = host.closest('[data-list-scroll], [data-cover-body]')?.getBoundingClientRect()
        if (box.width && box.height && box.right > 0 && box.left < innerWidth &&
          box.bottom > (clip?.top ?? 0) && box.top < (clip?.bottom ?? innerHeight)) {
          if (!waitTimer) {
            document.documentElement.dataset.waitGlass = ''
            waitTimer = window.setTimeout(releaseGlassWait, Math.max(0, deadline - performance.now()))
          }
          checkFrame = requestAnimationFrame(check)
          return
        }
      }
    }
    releaseGlassWait()
  }
  checkFrame = requestAnimationFrame(check)
}

function transition(kind: Change, apply: () => void) {
  closePopup()
  pending.set(kind, apply)
  const seq = ++sequence
  const hadActive = Boolean(active)
  active?.skipTransition()
  releaseGlassWait()
  active = undefined
  const root = document.documentElement
  delete root.dataset.pageTransition
  delete root.dataset.themeTransition
  const theme = pending.has('theme')
  const commit = () => {
    if (seq !== sequence) return
    const updates = Array.from(pending.values())
    pending.clear()
    flushSync(() => updates.forEach(update => update()))
  }
  // 快速连续切换时，若上一段 View Transition 正在运行，直接跳过并同步提交：
  // 在 Chromium/WebView2 里紧接着 skipTransition() 同帧再调 startViewTransition()
  // 会截到未合成的旧帧或白屏，且让顶栏短暂卡住。
  if (hadActive || !document.startViewTransition || lessMotion() || document.hidden) {
    commit()
    return
  }
  root.dataset[theme ? 'themeTransition' : 'pageTransition'] = ''
  const cleanup = () => {
    if (seq !== sequence) return
    releaseGlassWait()
    active = undefined
    delete root.dataset.pageTransition
    delete root.dataset.themeTransition
  }
  try {
    const vt = document.startViewTransition(commit)
    active = vt
    void vt.ready.then(() => refreshGlass(theme, seq)).catch(() => {})
    void vt.finished.then(cleanup, cleanup)
  } catch {
    cleanup()
    commit()
  }
}

export function runPageTransition(commit: () => void) {
  transition('page', commit)
}

/** 立即写入 <html data-theme>（用于首帧挂载前，避免闪白）。 */
export const applyStoredTheme = () => {
  const next = resolveTheme(readChoice())
  document.documentElement.dataset.theme = next
  notifyResolved(next)
}

/** 订阅当前生效主题（供 Switch 颜色和 GlassTabs 重新初始化使用）。 */
export function useResolvedTheme(): ResolvedTheme {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb)
      return () => void listeners.delete(cb)
    },
    () => currentResolved,
    () => 'light',
  )
}

function transitionToTheme(next: ResolvedTheme, commit?: () => void) {
  if (!pending.has('theme') && document.documentElement.dataset.theme === next) {
    commit?.()
    return
  }
  transition('theme', () => {
    document.documentElement.dataset.theme = next
    notifyResolved(next)
    commit?.()
  })
}

export function useTheme() {
  const [choice, setChoice] = useState<ThemeChoice>(readChoice)

  const select = useCallback((next: ThemeChoice, onCommit?: () => void) => {
    localStorage.setItem(KEY, next)
    const resolved = resolveTheme(next)
    transitionToTheme(resolved, () => {
      setChoice(next)
      onCommit?.()
    })
  }, [])

  // 跟随系统时，系统明暗切换也走同一套 200ms 整屏同步淡变。
  useEffect(() => {
    if (choice !== 'system') return
    const m = media()
    const on = () => { if (readChoice() === 'system') transitionToTheme(resolveTheme('system')) }
    m.addEventListener('change', on)
    return () => m.removeEventListener('change', on)
  }, [choice])

  return [choice, select] as const
}
