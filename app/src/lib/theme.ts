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

function transition(kind: Change, apply: () => void) {
  closePopup()
  pending.set(kind, apply)
  const seq = ++sequence
  active?.skipTransition()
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
  if (!document.startViewTransition || lessMotion() || document.hidden) {
    commit()
    return
  }
  root.dataset[theme ? 'themeTransition' : 'pageTransition'] = ''
  const cleanup = () => {
    if (seq !== sequence) return
    active = undefined
    delete root.dataset.pageTransition
    delete root.dataset.themeTransition
  }
  try {
    const vt = document.startViewTransition(commit)
    active = vt
    void vt.ready.catch(() => {})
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

  const select = useCallback((next: ThemeChoice) => {
    localStorage.setItem(KEY, next)
    const resolved = resolveTheme(next)
    transitionToTheme(resolved, () => setChoice(next))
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
