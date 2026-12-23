import { useSyncExternalStore } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon } from '@hugeicons/core-free-icons'

export interface ToastAction {
  label: string
  onAction: () => void
}

export interface ToastOptions {
  id?: string
  duration?: number
  action?: ToastAction
}

export interface ToastItem {
  id: string
  message: string
  action?: ToastAction
}

const DEFAULT_DURATION = 4200

export function createToastStore() {
  let items: ToastItem[] = []
  let seq = 0
  const timers = new Map<string, ReturnType<typeof setTimeout>>()
  const listeners = new Set<() => void>()

  const notify = () => { listeners.forEach((fn) => fn()) }

  const dismiss = (id?: string) => {
    if (!id) {
      timers.forEach((t) => clearTimeout(t))
      timers.clear()
      if (!items.length) return
      items = []
      notify()
      return
    }
    const timer = timers.get(id)
    if (timer) {
      clearTimeout(timer)
      timers.delete(id)
    }
    const next = items.filter((item) => item.id !== id)
    if (next.length === items.length) return
    items = next
    notify()
  }

  const push = (message: string, opts: ToastOptions = {}) => {
    const id = opts.id || `toast-${++seq}`
    const prevTimer = timers.get(id)
    if (prevTimer) clearTimeout(prevTimer)
    const entry: ToastItem = { id, message, action: opts.action }
    // 同 id 原位更新；最多保留 2 条，避免堆积遮挡界面。
    const without = items.filter((item) => item.id !== id)
    items = [...without.slice(-1), entry]
    const ms = opts.duration ?? DEFAULT_DURATION
    if (ms > 0) {
      timers.set(id, setTimeout(() => dismiss(id), ms))
    }
    notify()
    return id
  }

  const subscribe = (fn: () => void) => {
    listeners.add(fn)
    return () => { listeners.delete(fn) }
  }

  const getSnapshot = () => items

  return { push, dismiss, subscribe, getSnapshot }
}

export const toastStore = createToastStore()

export function toast(message: string, opts?: ToastOptions) {
  return toastStore.push(message, opts)
}

export function dismissToast(id?: string) {
  toastStore.dismiss(id)
}

export function ToastHost() {
  const items = useSyncExternalStore(toastStore.subscribe, toastStore.getSnapshot, toastStore.getSnapshot)
  if (!items.length) return null
  return (
    <div
      role="region"
      aria-label="提示"
      aria-live="polite"
      className="pointer-events-none fixed right-5 bottom-5 z-[120] flex flex-col items-end gap-2"
    >
      {items.map((item) => (
        <div
          key={item.id}
          className="al-glass-control rise-in pointer-events-auto flex max-w-[min(420px,calc(100vw-2.5rem))] items-center gap-3 rounded-full py-2 pr-2.5 pl-4 text-hint font-medium text-ink"
        >
          <span className="min-w-0 truncate">{item.message}</span>
          {item.action && (
            <button
              type="button"
              className="valley-btn valley-btn-default valley-btn-sm !h-7 !min-h-7 !px-3 !text-meta text-brand-strong"
              onClick={() => {
                const fn = item.action?.onAction
                dismissToast(item.id)
                fn?.()
              }}
            >
              {item.action.label}
            </button>
          )}
          <button
            type="button"
            aria-label="关闭提示"
            className="inline-flex size-7 shrink-0 items-center justify-center rounded-full text-muted transition-colors hover:bg-ink/8 hover:text-ink"
            onClick={() => dismissToast(item.id)}
          >
            <HugeiconsIcon icon={Cancel01Icon} size={14} />
          </button>
        </div>
      ))}
    </div>
  )
}
