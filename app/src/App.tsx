import { Component, memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { lessMotion, type ThemeOrigin } from '@alightjs/core'
import { IconProvider, SegmentTrack, type SegmentItem } from '@alightjs/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, MinusSignIcon, SquareIcon } from '@hugeicons/core-free-icons'
import { AlightIcon } from '@/components/AlightIcons'
import { ToastHost } from '@/components/Toast'
import { isTauri } from '@/lib/config'
import { useTheme, type ThemeChoice } from '@/lib/theme'
import { InsightsPage } from '@/pages/Insights'
import { History } from '@/pages/History'
import { DictionaryPage } from '@/pages/Dictionary'
import { SettingsPage } from '@/pages/Settings'

// 一级导航四项，居中悬浮在顶栏：默认打开即看「洞察」。
type Page = 'insights' | 'history' | 'dictionary' | 'settings'

const PAGES: SegmentItem<Page>[] = [
  { value: 'insights', label: '洞察' },
  { value: 'history', label: '历史' },
  { value: 'dictionary', label: '词典' },
  { value: 'settings', label: '设置' },
]

const PAGE_INDEX: Record<Page, number> = {
  insights: 0,
  history: 1,
  dictionary: 2,
  settings: 3,
}

const THEMES: SegmentItem<ThemeChoice>[] = [
  { value: 'light', label: '浅色', icon: 'sun' },
  { value: 'dark', label: '深色', icon: 'moon' },
  { value: 'system', label: '跟随系统', icon: 'monitor' },
]

const isPage = (v: string): v is Page => PAGES.some((p) => p.value === v)
const fromHash = (): Page => {
  const raw = location.hash.slice(1)
  if (raw === 'dictation') return 'settings'
  return isPage(raw) ? raw : 'insights'
}

const PageContent = memo(function PageContent({ page, live = true }: { page: Page; live?: boolean }) {
  if (page === 'insights') return <InsightsPage />
  if (page === 'history') return <History live={live} />
  if (page === 'dictionary') return <DictionaryPage />
  return <SettingsPage live={live} />
})

/**
 * 零卡顿并发切页舞台：
 * - 移除每帧全屏重绘的 filter: blur()，改用纯 GPU 合成层 opacity + translate3d；
 * - 已访问过的一级页面保持挂载（非激活时 display: none），再次切回零重渲染、零滚动丢失、零 IPC 闪烁。
 */
function PageStage({ page }: { page: Page }) {
  const [visited, setVisited] = useState<Page[]>(() => [page])
  const [leaving, setLeaving] = useState<{ page: Page; key: number } | null>(null)
  const prevPageRef = useRef<Page>(page)
  const layerRefs = useRef<Partial<Record<Page, HTMLDivElement | null>>>({})
  const seqRef = useRef(0)

  // 首次访问新页在渲染期立即纳入列表，保证同帧 useLayoutEffect 拿到真实 DOM 节点，彻底消除首次切页突现叠层。
  const effectiveVisited = visited.includes(page) ? visited : [...visited, page]

  const setLayerRef = useCallback((p: Page) => (el: HTMLDivElement | null) => {
    layerRefs.current[p] = el
  }, [])

  useLayoutEffect(() => {
    if (!visited.includes(page)) setVisited((cur) => (cur.includes(page) ? cur : [...cur, page]))
    const prev = prevPageRef.current
    if (prev === page) return
    const dir: 1 | -1 = PAGE_INDEX[page] >= PAGE_INDEX[prev] ? 1 : -1
    prevPageRef.current = page
    const seq = ++seqRef.current

    // 先清掉所有层残留的旧动画，防止连续快切时多层叠加跑偏。
    for (const el of Object.values(layerRefs.current)) {
      if (!el) continue
      for (const a of el.getAnimations()) a.cancel()
    }

    if (lessMotion()) {
      setLeaving(null)
      return
    }

    setLeaving({ page: prev, key: seq })

    const enterEl = layerRefs.current[page]
    if (enterEl) {
      const dx = dir * 12
      const enterAnim = enterEl.animate(
        [
          { opacity: 0, transform: `translate3d(${dx}px, 0, 0)` },
          { opacity: 1, transform: 'translate3d(0, 0, 0)' },
        ],
        { duration: 170, easing: 'cubic-bezier(0.22, 1, 0.36, 1)', fill: 'both' },
      )
      enterAnim.onfinish = () => { enterAnim.cancel() }
    }

    const leaveEl = layerRefs.current[prev]
    if (leaveEl) {
      const dx = -dir * 10
      const leaveAnim = leaveEl.animate(
        [
          { opacity: 1, transform: 'translate3d(0, 0, 0)' },
          { opacity: 0, transform: `translate3d(${dx}px, 0, 0)` },
        ],
        { duration: 110, easing: 'cubic-bezier(0.32, 0.72, 0, 1)', fill: 'forwards' },
      )
      leaveAnim.onfinish = () => {
        leaveAnim.cancel()
        setLeaving((cur) => (cur?.key === seq ? null : cur))
      }
    } else {
      setLeaving(null)
    }
  }, [page, visited])

  return (
    <main className="page-stage">
      {effectiveVisited.map((p) => {
        const isCurrent = p === page
        const isLeaving = !isCurrent && leaving?.page === p
        const hidden = !isCurrent && !isLeaving
        return (
          <div
            key={p}
            id={isCurrent ? 'main-content' : undefined}
            ref={setLayerRef(p)}
            className={`page-layer ${isLeaving ? 'is-leaving' : isCurrent && leaving ? 'is-entering' : ''}`}
            style={hidden ? { display: 'none' } : undefined}
            aria-hidden={isCurrent ? undefined : true}
            inert={!isCurrent}
          >
            <PageGuard>
              <PageContent page={p} live={isCurrent} />
            </PageGuard>
          </div>
        )
      })}
    </main>
  )
}

export function App() {
  const [page, setPage] = useState<Page>(fromHash)
  const [theme, setTheme] = useTheme()
  const themeWrapRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    if (!isTauri()) return
    const trigger = () => { void invoke('sync_trigger').catch(() => {}) }
    trigger()
    window.addEventListener('focus', trigger)
    return () => window.removeEventListener('focus', trigger)
  }, [])

  const go = (next: Page) => {
    if (next === page) return
    setPage(next)
    history.replaceState(null, '', '#' + next)
  }

  const pickTheme = (next: ThemeChoice) => {
    // 始终取目标选中胶囊按钮的几何中心，避免拖动或连续快切时从错位指针点扩散。
    const btn = themeWrapRef.current?.querySelector<HTMLElement>(`[data-value="${next}"]`)
    const box = (btn ?? themeWrapRef.current)?.getBoundingClientRect()
    const origin: ThemeOrigin | undefined = box ? { x: box.left + box.width / 2, y: box.top + box.height / 2 } : undefined
    setTheme(next, origin)
  }

  useEffect(() => {
    const on = () => setPage(fromHash())
    addEventListener('hashchange', on)
    return () => removeEventListener('hashchange', on)
  }, [])

  const startDrag = (e: React.MouseEvent<HTMLElement>) => {
    if (!isTauri() || e.button !== 0) return
    if ((e.target as HTMLElement).closest('button, a, input, [role="tablist"], .al-segment-track')) return
    if (e.detail === 2) {
      void getCurrentWindow().toggleMaximize().catch(() => {})
      return
    }
    void getCurrentWindow().startDragging().catch(() => {})
  }

  return (
    <IconProvider icon={AlightIcon}>
      <div className="shell">
        {/* 独立于 topbar 的同级毛玻璃底层：既对背后滚动正文做真高斯模糊分层，又不阻断 Alight SegmentTrack 的液态玻璃折射透镜。 */}
        <div className="topbar-frost" aria-hidden="true" />

        <header className="topbar" data-tauri-drag-region onMouseDown={startDrag}>
          <div className="flex items-center gap-2.5 justify-self-start select-none" data-tauri-drag-region>
            <img
              src="/valley-icon.svg"
              alt=""
              aria-hidden="true"
              className="size-8 shrink-0 pointer-events-none"
              draggable={false}
            />
            <span className="text-label font-semibold tracking-tight text-ink pointer-events-none">山谷</span>
          </div>

          <SegmentTrack
            variant="glass"
            ariaLabel="页面"
            items={PAGES}
            value={page}
            onChange={go}
          />

          <div className="flex items-center gap-2 justify-self-end" data-tauri-drag-region>
            <div ref={themeWrapRef}>
              <SegmentTrack
                variant="glass"
                iconOnly
                compact
                ariaLabel="外观"
                items={THEMES}
                value={theme}
                onChange={pickTheme}
              />
            </div>

            {isTauri() && (
              <div className="win-controls" role="group" aria-label="窗口控制">
                <button
                  type="button"
                  className="win-btn"
                  aria-label="最小化"
                  onClick={() => void getCurrentWindow().minimize().catch(() => {})}
                >
                  <HugeiconsIcon icon={MinusSignIcon} size={14} />
                </button>
                <button
                  type="button"
                  className="win-btn"
                  aria-label="最大化或还原"
                  onClick={() => void getCurrentWindow().toggleMaximize().catch(() => {})}
                >
                  <HugeiconsIcon icon={SquareIcon} size={12} />
                </button>
                <button
                  type="button"
                  className="win-btn win-btn-close"
                  aria-label="关闭到托盘"
                  onClick={() => void getCurrentWindow().close().catch(() => {})}
                >
                  <HugeiconsIcon icon={Cancel01Icon} size={14} />
                </button>
              </div>
            )}
          </div>
        </header>

        <PageStage page={page} />

        <ToastHost />
      </div>
    </IconProvider>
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
