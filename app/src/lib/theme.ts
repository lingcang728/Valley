import { useCallback, useEffect, useState, useSyncExternalStore } from 'react'
import { flushSync } from 'react-dom'
import { revealTheme, type ThemeOrigin } from '@alightjs/core'

export type ThemeChoice = 'light' | 'dark' | 'system'
export type ResolvedTheme = 'light' | 'dark'

const KEY = 'valley.theme'
const media = () => matchMedia('(prefers-color-scheme: dark)')

const readChoice = (): ThemeChoice => {
  const v = localStorage.getItem(KEY)
  return v === 'light' || v === 'dark' ? v : 'system'
}

const resolveTheme = (choice: ThemeChoice): ResolvedTheme =>
  choice === 'dark' || (choice === 'system' && media().matches) ? 'dark' : 'light'

let currentResolved: ResolvedTheme = 'light'
const listeners = new Set<() => void>()

const notifyResolved = (next: ResolvedTheme) => {
  if (currentResolved === next) return
  currentResolved = next
  listeners.forEach((fn) => fn())
}

const commitThemeDom = (next: ResolvedTheme) => {
  document.documentElement.dataset.theme = next
  notifyResolved(next)
}

/** 立即写入 <html data-theme>（用于首帧挂载前，避免闪白）。 */
export const applyStoredTheme = () => {
  commitThemeDom(resolveTheme(readChoice()))
}

export function useResolvedTheme(): ResolvedTheme {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb)
      return () => { listeners.delete(cb) }
    },
    () => currentResolved,
    () => 'light',
  )
}

export function useTheme() {
  const [choice, setChoice] = useState<ThemeChoice>(readChoice)

  const select = useCallback((next: ThemeChoice, origin?: ThemeOrigin) => {
    localStorage.setItem(KEY, next)
    const resolved = resolveTheme(next)
    if (resolved === document.documentElement.dataset.theme) {
      setChoice(next)
      return
    }
    revealTheme(() => {
      flushSync(() => {
        commitThemeDom(resolved)
        setChoice(next)
      })
    }, origin)
  }, [])

  // 跟随系统时，系统明暗切换同步生效。
  useEffect(() => {
    if (choice !== 'system') return
    const m = media()
    const on = () => {
      if (readChoice() !== 'system') return
      const resolved = resolveTheme('system')
      if (resolved === document.documentElement.dataset.theme) return
      revealTheme(() => {
        commitThemeDom(resolved)
      })
    }
    m.addEventListener('change', on)
    return () => m.removeEventListener('change', on)
  }, [choice])

  return [choice, select] as const
}
