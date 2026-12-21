import { Component, memo, useEffect, useRef, useState, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ComputerIcon, Moon02Icon, Sun03Icon } from '@hugeicons/core-free-icons'
import { GlassTabs, setGlassTempo } from '@/components/liquid-glass'
import { GlassToaster } from '@/components/liquid-glass/glass-toast'
import { isTauri } from '@/lib/config'
import { syncStoredDictionaryToBackend } from '@/lib/dictSync'
import { lessMotion } from '@/lib/motion'
import { runPageTransition, useResolvedTheme, useTheme, type ThemeChoice } from '@/lib/theme'
import { MobileWorkbench } from '@/mobile/MobileWorkbench'
import { DictationPage } from '@/pages/Dictation'
import { DictionaryPage } from '@/pages/Dictionary'
import { SettingsPage } from '@/pages/Settings'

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
/** 等顶栏透镜滑到位再挂新页：挂整副卡叠要占主线程，和透镜动画同帧会把透镜卡住，恢复时直接瞬移（“跳变”）。 */
function afterLensLands(done: () => void) {
  if (lessMotion() || document.hidden) return done()
  const t0 = performance.now()
  let seen = false
  const tick = () => {
    const traveling = Boolean(document.querySelector('.topbar [data-glass-traveling]'))
    seen ||= traveling
    const waited = performance.now() - t0
    // 透镜没动起来（很快就到、或被系统关了动画）最多等 120ms；动起来了等它落位，最长 450ms。
    if ((seen && !traveling) || waited > 450 || (!seen && waited > 120)) done()
    else requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)
}

const PageContent = memo(function PageContent({ page }: { page: Page }) {
  if (page === 'dictation') return <DictationPage />
  if (page === 'dictionary') return <DictionaryPage />
  return <SettingsPage />
})

function DesktopApp({ onSwitchToMobile }: { onSwitchToMobile?: () => void }) {
  const [page, setPage] = useState<Page>(fromHash)
  const [shown, setShown] = useState<Page>(page)
  const [theme, setTheme] = useTheme()
  const resolvedTheme = useResolvedTheme()
  const navSeq = useRef(0)

  useEffect(() => {
    // 窗口打开时把已确认的词典同步给后端（后端自己也存盘，这里只是兜底）。
    syncStoredDictionaryToBackend()
  }, [])

  const go = (p: Page) => {
    if (p === page) return
    setPage(p)
    history.replaceState(null, '', '#' + p)
    const seq = ++navSeq.current
    afterLensLands(() => { if (seq === navSeq.current) runPageTransition(() => setShown(p)) })
  }

  const pickTheme = (next: ThemeChoice) => {
    // 正在等待切页落位时如果立刻切换外观，把待切换页面合进同一次主题提交，避免两次过渡互相打断。
    navSeq.current++
    setTheme(next, shown !== page ? () => setShown(page) : undefined)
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
        <div className="flex items-center gap-3 justify-self-start">
          <img
            src="/valley-icon.svg"
            alt="山谷 Valley"
            className="size-9 select-none"
            draggable={false}
          />
          {onSwitchToMobile && (
            <button
              type="button"
              onClick={onSwitchToMobile}
              className="min-h-[34px] rounded-full border border-line-strong bg-card px-3 text-[13px] font-medium text-ink-2 transition-colors hover:text-ink"
            >
              移动端工作台
            </button>
          )}
        </div>
        <GlassTabs key={`pages-${resolvedTheme}`} aria-label="页面" size="md" options={PAGES} value={page} onValueChange={(v) => go(v as Page)} />
        <GlassTabs key={`themes-${resolvedTheme}`} aria-label="外观" size="sm" className="justify-self-end" options={THEMES} value={theme} onValueChange={(v) => pickTheme(v as ThemeChoice)} />
      </header>

      <main className="page-stage">
        <PageGuard key={shown}>
          <PageContent page={shown} />
        </PageGuard>
      </main>

      {/* 词典里「不要 / 收入」的撤销提示，从右下角弹出来（组件库的 Toast）。 */}
      <GlassToaster gather={false} maxVisible={1} side="bottom" align="end" aria-label="提示" labels={{ less: '收起', clear: '清除' }} />
    </div>
  )
}

export function App() {
  const inTauri = isTauri()
  const [surface, setSurface] = useState<'mobile' | 'desktop'>(() => {
    if (inTauri) return 'desktop'
    return location.hash === '#mobile' ? 'mobile' : 'desktop'
  })

  if (surface === 'desktop' || inTauri) {
    return (
      <DesktopApp
        onSwitchToMobile={
          inTauri
            ? undefined
            : () => {
                history.replaceState(null, '', '#mobile')
                setSurface('mobile')
              }
        }
      />
    )
  }

  return (
    <MobileWorkbench
      onSwitchToDesktop={() => {
        history.replaceState(null, '', '#dictation')
        setSurface('desktop')
      }}
    />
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
