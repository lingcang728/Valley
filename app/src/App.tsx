import { Component, memo, useEffect, useRef, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { ComputerIcon, Moon02Icon, Sun03Icon } from '@hugeicons/core-free-icons'
import { GlassTabs, setGlassTempo } from '@/components/liquid-glass'
import { GlassToaster } from '@/components/liquid-glass/glass-toast'
import { syncStoredDictionaryToBackend } from '@/lib/dictSync'
import { isTauri } from '@/lib/config'
import { runPageTransition, useResolvedTheme, useTheme, type ThemeChoice } from '@/lib/theme'
import { DictationPage } from '@/pages/Dictation'
import { DictionaryPage } from '@/pages/Dictionary'
import { SettingsPage } from '@/pages/Settings'
import { PageActiveContext } from '@/pages/ui'

// 组件库的快节奏：按下、放大、落位都更干脆。
setGlassTempo('quick')

// 主导航三项，在顶栏居中的胶囊里。新内容进页面里的卡，不占导航位。
type Page = 'dictation' | 'dictionary' | 'settings'

const PAGES = [
  { value: 'dictation', label: '听写' },
  { value: 'dictionary', label: '词典' },
  { value: 'settings', label: '设置' },
] as const

const THEMES = [
  { value: 'light', label: '', icon: <HugeiconsIcon icon={Sun03Icon} />, 'aria-label': '浅色' },
  { value: 'dark', label: '', icon: <HugeiconsIcon icon={Moon02Icon} />, 'aria-label': '深色' },
  { value: 'system', label: '', icon: <HugeiconsIcon icon={ComputerIcon} />, 'aria-label': '跟随系统' },
] as const

const isPage = (v: string): v is Page => PAGES.some((p) => p.value === v)
const fromHash = (): Page => (isPage(location.hash.slice(1)) ? (location.hash.slice(1) as Page) : 'dictation')

// 顶栏先滑动、随后才切换内容。等待快照时无需重绘即将离开的整副卡片。
const PageContent = memo(function PageContent({ page }: { page: Page }) {
  if (page === 'dictation') return <DictationPage />
  if (page === 'dictionary') return <DictionaryPage />
  return <SettingsPage />
})

export function App() {
  const [page, setPage] = useState<Page>(fromHash)
  const [shown, setShown] = useState<Page>(page)
  // 访问过的页面保持挂载并用 hidden 隐藏，避免每次切页反复销毁重建几十个 WebGL 玻璃画布造成显存/内存上涨。
  const [mounted, setMounted] = useState<Page[]>(() => [page])
  const [theme, setTheme] = useTheme()
  const resolvedTheme = useResolvedTheme()
  const lastTheme = useRef(resolvedTheme)
  const themeRev = useRef(0)
  const seenTheme = useRef<Partial<Record<Page, number>>>({ [page]: 0 })

  if (lastTheme.current !== resolvedTheme) {
    lastTheme.current = resolvedTheme
    themeRev.current += 1
    seenTheme.current[shown] = themeRev.current
  }

  useEffect(() => {
    const rev = themeRev.current
    const prev = seenTheme.current[shown]
    seenTheme.current[shown] = rev
    if (prev !== undefined && prev !== rev) {
      const frame = requestAnimationFrame(() => document.body.dispatchEvent(new Event('scroll')))
      return () => cancelAnimationFrame(frame)
    }
  }, [shown])

  useEffect(() => {
    // 窗口打开时把已确认的词典同步给后端（后端自己也存盘，这里只是兜底）。
    syncStoredDictionaryToBackend()
    // 首次启动只查必需文件是否存在。没有选中的页面时才引导，不覆盖用户切页。
    if (!isTauri() || location.hash) return
    let live = true
    void invoke<boolean>('model_setup_needed').then((needed) => {
      if (live && needed && !location.hash) {
        history.replaceState(null, '', '#settings')
        setMounted((prev) => (prev.includes('settings') ? prev : [...prev, 'settings']))
        setPage('settings')
        setShown('settings')
      }
    }).catch(() => { /* 设置页可手动复查。 */ })
    return () => { live = false }
  }, [])

  const go = (p: Page) => {
    if (p === page) return
    setPage(p)
    history.replaceState(null, '', '#' + p)
    runPageTransition(() => {
      setMounted((prev) => (prev.includes(p) ? prev : [...prev, p]))
      setShown(p)
    })
  }

  useEffect(() => {
    const on = () => go(fromHash())
    addEventListener('hashchange', on)
    return () => removeEventListener('hashchange', on)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [page])

  return (
    <div className="shell">
      <header className="topbar">
        <span className="justify-self-start text-[17px] font-semibold tracking-wide">山谷</span>
        <GlassTabs aria-label="页面" size="md" options={PAGES} value={page} onValueChange={(v) => go(v as Page)} />
        <GlassTabs aria-label="外观" size="sm" className="justify-self-end" options={THEMES} value={theme} onValueChange={(v) => setTheme(v as ThemeChoice)} />
      </header>

      <main className="page-stage">
        {mounted.map((p) => {
          const active = shown === p
          return (
            <div key={p} className="page-pane" hidden={!active}>
              <PageActiveContext.Provider value={active}>
                <PageGuard>
                  <PageContent page={p} />
                </PageGuard>
              </PageActiveContext.Provider>
            </div>
          )
        })}
      </main>

      {/* 词典里「不要 / 收入」的撤销提示，从右下角弹出来（组件库的 Toast）。 */}
      <GlassToaster gather={false} maxVisible={1} side="bottom" align="end" aria-label="提示" labels={{ less: '收起', clear: '清除' }} />
    </div>
  )
}

/** 一页出错只影响这一页：顶栏还在，可以换到别的页。 */
class PageGuard extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null }
  static getDerivedStateFromError(error: Error) {
    return { error }
  }
  render() {
    if (!this.state.error) return this.props.children
    return (
      <div className="card mx-auto mt-6 w-[min(640px,90%)] px-6 py-5">
        <h2 className="text-section font-semibold">这一页出错了</h2>
        <pre className="well mt-3 overflow-auto px-4 py-3 text-hint whitespace-pre-wrap">{String(this.state.error.message)}</pre>
      </div>
    )
  }
}
