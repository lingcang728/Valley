// 卡叠（3 张及以上卡片的页面：听写、词典）：
// - 所有卡统一高度、垂直居中，顶边与底边齐平，绝不出现一张高一张低。
// - 第一帧卡就在最终位置，无开场飞入、无换页收起/摊开。
// - 卡只在用户拖动、横向滚轮、← / →、点侧卡、点底部胶囊箭头时转；吸附弹簧临界阻尼、不过冲。
// - 所有玻璃控件常驻挂载，不在翻卡起止时卸载重建，彻底消除问号、开关、按钮闪烁。
// - 卡上任意非控件处横向拖超过 6px 即可翻卡，纵向拖交给卡内列表滚动；松手不误触点击。
// - 底部翻卡胶囊固定在窗口底部同一位置。
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowLeft01Icon, ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { GlassButtonGroup, GlassButtonGroupItem, GlassButtonGroupText } from '@/components/liquid-glass'
import { advanceSpring, coverPose, offsetOf, pxPerCard, wheelGesture, wrapIndex } from '@/lib/coverflow'
import { lessMotion } from '@/lib/motion'
import { CardContext, usePageActive } from './ui'
import { closePopup } from '@/lib/popup'

export interface DeckCard {
  id: string
  title: string
  render: () => ReactNode
}

/** 每一页停在哪一张，换回来还停在那里。 */
const remembered = new Map<string, number>()
const centerState = { centered: true }
const sideState = { centered: false }

const DRAG_THRESHOLD = 6 // 移动超过 6px 后判定横/纵方向

/** 按在这些控件上是在操作控件或选中文本，不触发拖卡（排除卡片本身的 role="option"）。 */
const INTERACTIVE =
  'button, a, input, select, textarea, label, [role="switch"], [role="slider"], [role="radio"], [role="tab"], [role="combobox"], [role="menuitem"], [role="option"]:not(.cover-card), [data-glass-host], .select-text'

interface Gesture {
  id: number
  pointerType: string
  x: number
  y: number
  start: number
  lastX: number
  lastY: number
  time: number
  v: number
  lock: 'none' | 'x' | 'y'
  hit: number
  scrollEl: HTMLElement | null
  scrolled: boolean
}

export function Deck({ id, cards }: { id: string; cards: DeckCard[] }) {
  const pageActive = usePageActive()
  const n = cards.length
  const contents = useMemo(() => cards.map(card => card.render()), [cards])
  const initial = wrapIndex(remembered.get(id) ?? 0, n)
  const stage = useRef<HTMLDivElement>(null)
  const els = useRef<(HTMLElement | null)[]>([])
  const suppressClickUntil = useRef(0)

  const m = useRef({
    pos: initial,
    target: initial,
    vel: 0,
    raf: 0,
    last: 0,
    w: 614,
    dragging: false,
  })
  const [centered, setCentered] = useState(initial)
  const previous = useRef<ReturnType<typeof coverPose>[]>([])
  const [size, setSize] = useState({ w: 614, h: 480, left: 0, top: 60 })

  /** 把每张卡摆到此刻的位置。 */
  const paint = useCallback(() => {
    const s = m.current
    for (let i = 0; i < n; i++) {
      const el = els.current[i]
      if (!el) continue
      const d = offsetOf(i, s.pos, n)
      const p = coverPose(d, s.w, n)
      const last = previous.current[i]
      if (!p.visible) {
        if (last?.visible === false) continue
        // 把背面隐藏卡移出视口，让 liquid-glass 的 IntersectionObserver 暂停其 WebGL 视图。
        el.style.transform = 'translate3d(-9999px, 0, 0)'
        el.style.opacity = '0'
        el.style.visibility = 'hidden'
        el.style.zIndex = String(p.zIndex)
        previous.current[i] = p
        continue
      }
      if (!last || !last.visible || p.x !== last.x || p.z !== last.z || p.rotate !== last.rotate || p.scale !== last.scale) {
        el.style.transform = `translate3d(${p.x}px, 0, ${p.z}px) rotateY(${p.rotate}deg) scale(${p.scale})`
      }
      if (!last || !last.visible || p.opacity !== last.opacity) el.style.opacity = String(p.opacity)
      if (!last || p.visible !== last.visible) el.style.visibility = 'visible'
      if (!last || p.zIndex !== last.zIndex) el.style.zIndex = String(p.zIndex)
      if (!last || !last.visible || p.veil !== last.veil) el.lastElementChild?.setAttribute('style', 'opacity:' + p.veil)
      if (!last || !last.visible || (p.x < 0) !== (last.x < 0)) el.classList.toggle('is-left', p.x < 0)
      previous.current[i] = p
    }
  }, [n])

  const tick = useCallback(
    (now: number) => {
      const s = m.current
      const dt = Math.min(34, s.last ? now - s.last : 16.7) / 1000
      s.last = now
      let busy = false
      if (!s.dragging) {
        const next = advanceSpring(s.pos, s.target, s.vel, dt)
        s.pos = next.pos
        s.vel = next.vel
        if (Math.abs(s.pos - s.target) < 0.004 && Math.abs(s.vel) < 0.03) {
          s.pos = s.target
          s.vel = 0
        } else busy = true
      }
      paint()
      if (busy) {
        s.raf = requestAnimationFrame(tick)
        return
      }
      s.raf = 0
      s.last = 0
      // 拖住不动时停帧，下一次 pointermove 或松手再唤醒。
      if (s.dragging) return
      const at = wrapIndex(Math.round(s.target), n)
      remembered.set(id, at)
      setCentered(at)
    },
    [id, n, paint],
  )

  const wake = useCallback(() => {
    const s = m.current
    if (!s.raf) s.raf = requestAnimationFrame(tick)
  }, [tick])

  /** 吸附到某一格；fling 是松手时的速度（格/秒）。 */
  const animateTo = useCallback(
    (index: number, fling = 0) => {
      const s = m.current
      closePopup()
      const goal = Math.round(index)
      if (Math.abs(s.pos - goal) < 0.001 && Math.abs(fling) < 0.01 && !s.raf) {
        s.pos = s.target = goal
        s.vel = 0
        const at = wrapIndex(goal, n)
        remembered.set(id, at)
        setCentered(at)
        paint()
        return
      }
      s.target = goal
      if (lessMotion()) {
        s.pos = s.target
        s.vel = 0
        paint()
        const at = wrapIndex(s.target, n)
        setCentered(at)
        remembered.set(id, at)
        return
      }
      s.vel = Math.sign(fling) === Math.sign(goal - s.pos) ? Math.sign(fling) * Math.min(Math.abs(fling), 12) : 0
      wake()
    },
    [id, n, paint, wake],
  )
  const turnTo = (i: number) => animateTo(m.current.pos + offsetOf(i, m.current.pos, n))
  const step = useCallback((dir: -1 | 1) => {
    const { pos, target } = m.current
    if ((target - pos) * dir < 0.55) animateTo(target + dir)
  }, [animateTo])

  // 尺寸：所有卡采用同一宽高，在舞台内垂直居中，顶边与底边完全齐平。
  useLayoutEffect(() => {
    const el = stage.current
    if (!el || !pageActive) return
    const measure = () => {
      const W = el.clientWidth
      const H = el.clientHeight
      if (W === 0 || H === 0) return
      const w = Math.round(Math.min(640, Math.max(380, W * 0.52)))
      const h = Math.round(Math.max(320, Math.min(464, H - 32)))
      const left = Math.round((W - w) / 2)
      const top = Math.round(Math.max(8, (H - h) / 2))
      m.current.w = w
      setSize(prev => prev.w === w && prev.h === h && prev.left === left && prev.top === top ? prev : { w, h, left, top })
      paint()
    }
    measure()
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [paint, pageActive])

  useEffect(() => {
    const s = m.current
    return () => {
      cancelAnimationFrame(s.raf)
      s.raf = 0
    }
  }, [])

  // ---------------------------------------------------------------- 手势

  const gesture = useRef<Gesture | null>(null)

  const onDown = (e: React.PointerEvent) => {
    if (e.button !== 0 || !e.isPrimary || !stage.current || !stage.current.contains(e.target as Node)) return
    const t = e.target as Element
    const hitEl = t.closest<HTMLElement>('[data-cover-index]')
    const hit = hitEl ? Number(hitEl.dataset.coverIndex) : -1
    // 按在正中卡的真实控件或可复制文本上时，交给控件本身，不翻卡。
    if (hit === centered && t.closest(INTERACTIVE)) return
    const bodyEl = hit === centered ? t.closest<HTMLElement>('[data-list-scroll], [data-cover-body]') : null
    const scrollEl = bodyEl && bodyEl.scrollHeight > bodyEl.clientHeight + 1 ? bodyEl : null
    gesture.current = {
      id: e.pointerId,
      pointerType: e.pointerType,
      x: e.clientX,
      y: e.clientY,
      start: m.current.pos,
      lastX: e.clientX,
      lastY: e.clientY,
      time: e.timeStamp,
      v: 0,
      lock: 'none',
      hit,
      scrollEl,
      scrolled: false,
    }
  }

  const onMove = (e: React.PointerEvent) => {
    const g = gesture.current
    if (!g || g.id !== e.pointerId) return
    const dx = e.clientX - g.x
    const dy = e.clientY - g.y
    if (g.lock === 'none') {
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return
      if (Math.abs(dy) > Math.abs(dx)) {
        g.lock = 'y'
        g.lastY = e.clientY
        return
      }
      // 横向位移大于纵向：锁定为翻卡拖动。
      g.lock = 'x'
      g.x = e.clientX
      g.lastX = e.clientX
      g.time = e.timeStamp
      const s = m.current
      closePopup()
      g.start = s.pos
      s.dragging = true
      s.vel = 0
      stage.current?.classList.add('is-dragging')
      stage.current?.setPointerCapture(e.pointerId)
      wake()
      return
    }
    if (g.lock === 'y') {
      // 鼠标在可滚动卡片内竖着拖时，顺手滚动列表（触屏由 touch-action: pan-y 原生滚动）。
      if (g.pointerType === 'mouse' && g.scrollEl) {
        const deltaY = e.clientY - g.lastY
        if (deltaY !== 0) {
          g.scrollEl.scrollTop -= deltaY
          g.scrolled = true
        }
        g.lastY = e.clientY
      }
      return
    }
    const s = m.current
    const dt = Math.max(1, e.timeStamp - g.time)
    g.v = (e.clientX - g.lastX) / dt
    g.lastX = e.clientX
    g.time = e.timeStamp
    s.pos = g.start - Math.max(-1, Math.min(1, (e.clientX - g.x) / pxPerCard(s.w)))
    wake()
  }

  const onUp = (e: React.PointerEvent) => {
    const g = gesture.current
    if (!g || g.id !== e.pointerId) return
    gesture.current = null
    const s = m.current
    if (stage.current?.hasPointerCapture(e.pointerId)) stage.current.releasePointerCapture(e.pointerId)
    stage.current?.classList.remove('is-dragging')

    if (g.lock === 'x') {
      s.dragging = false
      // 拖完松手，吞掉接下来可能落到底下元素的 click，绝不误点。
      suppressClickUntil.current = performance.now() + 360
      const per = pxPerCard(s.w)
      const flick = e.timeStamp - g.time < 90 ? g.v : 0
      const origin = Math.round(g.start)
      const goal = Math.max(origin - 1, Math.min(origin + 1, Math.round(s.pos - (flick * 150) / per)))
      animateTo(goal, (-(flick * 1000) / per) * 0.35)
      return
    }
    if (g.lock === 'y') {
      if (g.scrolled) suppressClickUntil.current = performance.now() + 260
      return
    }
    // 轻点侧卡：翻到那一张。
    if (e.type === 'pointerup' && g.hit >= 0 && g.hit !== centered) {
      suppressClickUntil.current = performance.now() + 300
      turnTo(g.hit)
    }
  }

  const onClickCapture = (e: React.MouseEvent) => {
    if (performance.now() < suppressClickUntil.current) {
      e.preventDefault()
      e.stopPropagation()
    }
  }

  // 滚轮：横向随时翻；竖向在正中卡正文和标题区交给卡内滚动，其余区域翻卡。
  useEffect(() => {
    const el = stage.current
    if (!el) return
    const gestureStep = wheelGesture()
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || e.defaultPrevented || m.current.dragging) return
      const sideways = Math.abs(e.deltaX) > Math.abs(e.deltaY)
      const hit = (e.target as Element).closest<HTMLElement>('.cover-card.is-centered')
      if (!sideways && hit) {
        const body = hit.querySelector<HTMLElement>('[data-cover-body]')
        if ((e.target as Element).closest('[data-list-scroll]') || (body && body.scrollHeight > body.clientHeight + 1)) return
      }
      const delta = sideways ? e.deltaX : e.deltaY
      if (!delta) return
      e.preventDefault()
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? el.clientWidth : 1
      const dir = gestureStep(delta * unit, e.timeStamp)
      if (!dir) return
      const s = m.current
      const remaining = s.target - s.pos
      if (Math.sign(remaining) === dir && Math.abs(remaining) > 0.45) return
      animateTo(s.target + dir)
    }
    el.addEventListener('wheel', onWheel, { passive: false })
    return () => el.removeEventListener('wheel', onWheel)
  }, [animateTo])

  const onKey = (e: React.KeyboardEvent) => {
    if ((e.target as Element).closest(INTERACTIVE)) return
    if (e.key === 'ArrowRight') {
      e.preventDefault()
      step(1)
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault()
      step(-1)
    }
  }

  // 键盘 ← / → 在整页都能翻（焦点不在输入框、控件或弹层里时）。
  useEffect(() => {
    if (!pageActive) return
    const on = (e: KeyboardEvent) => {
      if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return
      if (e.defaultPrevented || document.querySelector('[role=dialog], [data-glass-popup][data-open]')) return
      const t = e.target as Element
      if (t !== document.body && t !== stage.current) return
      if (e.key === 'ArrowRight') step(1)
      else if (e.key === 'ArrowLeft') step(-1)
    }
    addEventListener('keydown', on)
    return () => removeEventListener('keydown', on)
  }, [step, pageActive])

  const cap = cards[centered]

  return (
    <div className="deck">
      <div
        ref={stage}
        className="cover-stage"
        role="listbox"
        tabIndex={0}
        aria-label="卡片，左右翻"
        onPointerDown={onDown}
        onPointerMove={onMove}
        onPointerUp={onUp}
        onPointerCancel={onUp}
        onClickCapture={onClickCapture}
        onKeyDown={onKey}
      >
        {cards.map((c, i) => {
          const isCentered = i === centered
          return (
            <article
              key={c.id}
              ref={(el) => {
                els.current[i] = el
              }}
              data-cover-index={i}
              role="option"
              aria-selected={isCentered}
              aria-label={c.title}
              className={`cover-card ${isCentered ? 'is-centered' : 'is-side'}`}
              style={{
                width: size.w,
                height: size.h,
                left: size.left,
                top: size.top,
              }}
            >
              <CardContext.Provider value={pageActive && isCentered ? centerState : sideState}>{contents[i]}</CardContext.Provider>
              <span className="cover-veil" data-glass-skip="" aria-hidden />
            </article>
          )
        })}
      </div>

      {/* 固定在窗口底部的翻卡胶囊：换卡、换页都停在原地。 */}
      <div className="cover-bar">
        <GlassButtonGroup aria-label="翻卡" size="md" material="clear" className="glass-fallback">
          <GlassButtonGroupItem aria-label="上一张" onClick={() => step(-1)}>
            <HugeiconsIcon icon={ArrowLeft01Icon} />
          </GlassButtonGroupItem>
          <GlassButtonGroupText className="!opacity-100 min-w-36 gap-2">
            <span className="w-14 text-center font-semibold">{cap?.title}</span>
            <span className="w-10 text-center text-meta tabular-nums opacity-60">
              {centered + 1} / {n}
            </span>
          </GlassButtonGroupText>
          <GlassButtonGroupItem aria-label="下一张" onClick={() => step(1)}>
            <HugeiconsIcon icon={ArrowRight01Icon} />
          </GlassButtonGroupItem>
        </GlassButtonGroup>
      </div>
    </div>
  )
}
