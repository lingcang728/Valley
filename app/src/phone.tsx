// 手机上的录音纪要：和电脑端同一页，打进安卓包（`MinutesActivity.kt`）。
// 这里把页面要的 Tauri 接口接到手机本机：请求发到一个假域名，由应用截下来回答，不联网。
import { createRoot } from 'react-dom/client'
import { installGlassTips, installMotionInterrupt } from '@alightjs/core'
import { IconProvider } from '@alightjs/react'
import './styles.css'
import { AlightIcon } from '@/components/AlightIcons'
import { ToastHost } from '@/components/Toast'
import { MinutesPage } from '@/pages/Minutes'

type Handler = (e: unknown) => void
const handlers = new Map<number, Handler>()
let seq = 0

async function invoke(cmd: string, args: Record<string, unknown> = {}) {
  if (cmd === 'plugin:event|listen') {
    const fn = handlers.get(args.handler as number)
    if (args.event === 'minutes-changed' && fn) addEventListener('minutes', () => fn({ event: 'minutes-changed', payload: null }))
    return 0
  }
  if (cmd.startsWith('plugin:')) return null
  const r = await fetch(`/api/${cmd}?a=${encodeURIComponent(JSON.stringify(args))}`, { headers: { 'X-Valley': '1' } })
  if (cmd === 'minutes_audio' && !r.headers.get('content-type')?.includes('json')) return r.arrayBuffer()
  const v = await r.json() as { ok?: unknown; error?: string }
  if (v.error) throw v.error
  return v.ok
}

Object.assign(window, {
  __TAURI_INTERNALS__: {
    invoke,
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
    transformCallback: (fn: Handler) => { handlers.set(++seq, fn); return seq },
    unregisterCallback: (id: number) => handlers.delete(id),
  },
  __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
})

document.documentElement.dataset.theme = new URLSearchParams(location.search).get('theme') === 'dark' ? 'dark' : 'light'
installMotionInterrupt()
installGlassTips()

createRoot(document.getElementById('root')!).render(
  <IconProvider icon={AlightIcon}>
    <div className="phone-page">
      <MinutesPage live />
    </div>
    <ToastHost />
  </IconProvider>,
)
