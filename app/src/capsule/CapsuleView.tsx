import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Copy01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import {
  GlassButton,
  GlassButtonGroup,
  GlassButtonGroupItem,
  GlassButtonGroupText,
  GlassCard,
  followGlass,
  GLASS_REVEAL,
} from '@/components/liquid-glass'

// 胶囊：三段分开的液态玻璃——左深色 ×（取消）、右纯白 ✓（完成/复制）、
// 中段在录音态用全宽 0%→100% OKLAB 感知均匀液态过渡桥接左深右白，处理/提示态平滑切为居中雾白玻璃。
// 波形用 21 根纯 GPU scaleY 合成条，60 FPS 零布局回流、零 React 逐帧重渲染。
// 胶囊下不显示实时文字（plan.md 已定），无发光、无描边光环。

export type CapsuleState = 'hidden' | 'listening' | 'working' | 'toast' | 'error' | 'card'

export interface CapsuleViewProps {
  state: CapsuleState
  /** 实时电平 0..1 的高频 Ref（避免每 50ms 触发 React 重渲染）；缺省时用演示波形。 */
  levelRef?: RefObject<number>
  /** 可选受控电平（兼容外部直接传数值）。 */
  level?: number
  /** 是否处于可见激活态；隐藏常驻暖机时设为 false，彻底停止 rAF 动画零耗电。 */
  active?: boolean
  /** 报错文案 / 提示文案 / 结果卡片正文。 */
  text?: string
  /** 处理中的副文案（如「自然整理中」）/ 结果卡片底部提示。 */
  note?: string
  onCancel?: () => void
  onDone?: () => void
  onCopy?: () => void
  onClose?: () => void
}

const BARS = 21
const SAMPLE_MS = 46

/** 中段内容宽度：处理/报错态使用雾白玻璃底，文字自然居中，不再被迫右偏。 */
function centerWidth(state: CapsuleState, text: string, note: string): number {
  if (state === 'listening') return 164
  if (state === 'working') {
    return note ? Math.min(220, Math.max(152, 82 + note.length * 14.5)) : 124
  }
  if (state === 'error') {
    if (text === '没有听到说话') return 148
    const msg = text || '写不进去，点右边复制'
    return Math.min(248, Math.max(168, 52 + msg.length * 14.5))
  }
  return 164
}

/**
 * 波形每根竖条颜色：沿全宽 OKLAB 渐变精准保持高对比。
 * - 左段深石墨玻璃：明亮霜白（#f4f8f6）
 * - 中段低饱和雾银：切入高彩度翠绿（chroma 对比让正中绝不发灰隐身）
 * - 右段珠光白玻璃：沉稳深山谷绿（#184e3a）
 */
function waveBarColor(index: number): string {
  const t = index / (BARS - 1)
  if (t <= 0.36) return 'var(--color-capsule-wave-light)'
  if (t <= 0.50) {
    const u = (t - 0.36) / 0.14
    const eased = u * u * (3 - 2 * u)
    return `color-mix(in oklab, var(--color-capsule-wave-light), var(--color-capsule-wave-mid) ${Math.round(eased * 100)}%)`
  }
  const u = (t - 0.50) / 0.50
  const eased = u * u * (3 - 2 * u)
  return `color-mix(in oklab, var(--color-capsule-wave-mid), var(--color-capsule-wave-deep) ${Math.round(eased * 100)}%)`
}

export function CapsuleView({
  state,
  levelRef,
  level,
  active = true,
  text = '',
  note = '',
  onCancel,
  onDone,
  onCopy,
  onClose,
}: CapsuleViewProps) {
  const root = useRef<HTMLDivElement>(null)
  const visible = state !== 'hidden' && active
  const renderState: Exclude<CapsuleState, 'hidden'> = state === 'hidden' ? 'listening' : state

  useLayoutEffect(() => {
    if (visible && root.current) followGlass(root.current)
  }, [renderState, visible])

  if (renderState === 'card') {
    return (
      <div
        ref={root}
        className={`transition-opacity duration-150 ${visible ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
      >
        <GlassCard className="rise-in w-[420px] rounded-[24px] px-4 py-3.5">
          <p className="m-0 max-h-[4.8em] overflow-y-auto text-[15px] leading-[1.6] text-ink select-text">{text}</p>
          <div className="mt-3 flex items-center gap-2">
            <span className="min-w-0 flex-1 truncate text-[13.5px] text-muted">{note}</span>
            <GlassButton size="sm" onClick={onClose}>
              关闭
            </GlassButton>
            <GlassButton size="sm" material="tinted" className="bg-ink text-white" onClick={onCopy}>
              复制
            </GlassButton>
          </div>
        </GlassCard>
      </div>
    )
  }

  if (renderState === 'toast') {
    const body = (
      <span className="flex items-center gap-2 px-1.5 text-[14.5px] font-medium whitespace-nowrap text-ink">
        <HugeiconsIcon icon={Tick02Icon} className="text-valley" />
        {text}
      </span>
    )
    return (
      <div
        ref={root}
        className={`transition-opacity duration-150 ${visible ? 'rise-in opacity-100' : 'pointer-events-none opacity-0'}`}
      >
        <GlassButtonGroup aria-label="山谷提示" size="lg">
          <GlassButtonGroupText>{body}</GlassButtonGroupText>
        </GlassButtonGroup>
      </div>
    )
  }

  const nothing = renderState === 'error' && text === '没有听到说话'
  const showCopy = renderState === 'error' && !nothing
  const isListening = renderState === 'listening'
  const width = centerWidth(renderState, text, note)

  const faceNode = (
    <span
      className={`flex items-center justify-center overflow-hidden transition-[width] ${GLASS_REVEAL}`}
      style={{ width }}
    >
      <Face
        state={renderState}
        levelRef={levelRef}
        level={level}
        running={visible && isListening}
        text={text}
        note={note}
        nothing={nothing}
      />
    </span>
  )

  return (
    <div
      ref={root}
      className={`transition-opacity duration-150 ${visible ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
    >
      <GlassButtonGroup aria-label="录音胶囊" size="lg">
        <GlassButtonGroup className="bg-neutral-900/85 text-white">
          <GlassButtonGroupItem aria-label="取消" reveal="取消" onClick={onCancel}>
            <HugeiconsIcon icon={Cancel01Icon} />
          </GlassButtonGroupItem>
        </GlassButtonGroup>
        {/* 底层全宽液态渐变胶囊 + 顶层 material="clear" 真液态玻璃折射（不动组件库）。 */}
        <span className="relative inline-flex shrink-0 items-center rounded-full">
          <span
            aria-hidden
            className={`pointer-events-none absolute inset-[1px] rounded-full ${isListening ? 'capsule-mid-bg' : 'capsule-mid-bg-soft'}`}
          />
          <GlassButtonGroup material="clear" tint={isListening ? 0.06 : 0.1} className="pointer-events-none text-ink">
            <GlassButtonGroupText className="!px-3.5 !opacity-100">{faceNode}</GlassButtonGroupText>
          </GlassButtonGroup>
        </span>
        <GlassButtonGroup className="bg-white text-ink">
          {showCopy ? (
            <GlassButtonGroupItem aria-label="复制" reveal="复制" onClick={onCopy}>
              <HugeiconsIcon icon={Copy01Icon} />
            </GlassButtonGroupItem>
          ) : (
            <GlassButtonGroupItem aria-label="完成" reveal="完成" disabled={!isListening} onClick={onDone}>
              <HugeiconsIcon icon={Tick02Icon} />
            </GlassButtonGroupItem>
          )}
        </GlassButtonGroup>
      </GlassButtonGroup>
    </div>
  )
}

function Face({
  state,
  levelRef,
  level,
  running,
  text,
  note,
  nothing,
}: {
  state: Exclude<CapsuleState, 'hidden' | 'card' | 'toast'>
  levelRef?: RefObject<number>
  level?: number
  running: boolean
  text: string
  note: string
  nothing: boolean
}) {
  if (state === 'listening') return <Wave levelRef={levelRef} level={level} running={running} />
  if (state === 'working') {
    return (
      <span key="dots" className="rise-in flex h-6 items-center justify-center gap-2.5">
        <span className="flex items-center gap-1.5">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="capsule-dot size-[6.5px] rounded-full"
              style={{
                background: 'var(--color-capsule-wave-deep)',
                animationDelay: `${i * 150}ms`,
              }}
            />
          ))}
        </span>
        {note && <span className="text-[14px] font-semibold whitespace-nowrap text-ink">{note}</span>}
      </span>
    )
  }
  if (nothing) {
    return <span key="nothing" className="rise-in text-[14.5px] font-medium whitespace-nowrap text-ink">没有听到说话</span>
  }
  return <span key="error" className="rise-in text-[14.5px] font-medium whitespace-nowrap text-danger">{text || '写不进去，点右边复制'}</span>
}

const TAPERS = Array.from({ length: BARS }, (_, i) => Math.sin(((i + 0.5) / BARS) * Math.PI) ** 0.55)
const COLORS = Array.from({ length: BARS }, (_, i) => waveBarColor(i))

/**
 * 60 FPS GPU 合成滚动波形：
 * - 直接操作 transform: scaleY()，零布局回流、零 React 逐帧重渲染；
 * - 采样节拍间做平滑插值，说话时流动丝滑跟手，无阶梯卡顿。
 */
function Wave({ levelRef, level, running }: { levelRef?: RefObject<number>; level?: number; running: boolean }) {
  const barEls = useRef<(HTMLSpanElement | null)[]>([])
  const latestProp = useRef(level)
  latestProp.current = level

  useEffect(() => {
    const hist = new Float32Array(BARS)
    const shown = new Float32Array(BARS)
    for (let i = 0; i < BARS; i++) {
      const seed = 0.16 + 0.52 * Math.abs(Math.sin((i + 1) / 3.1) * Math.sin((i + 1) / 6.7 + 0.8))
      hist[i] = levelRef || latestProp.current !== undefined ? 0.1 : seed
      shown[i] = hist[i]
      const el = barEls.current[i]
      if (el) {
        const h = 0.16 + 0.84 * Math.min(1, shown[i]) * TAPERS[i]
        el.style.transform = `scaleY(${h.toFixed(3)})`
      }
    }
    if (!running) return

    let raf = 0
    let lastSample = performance.now()
    let lastFrame = lastSample
    let step = 0

    const frame = (now: number) => {
      const dt = Math.min(50, Math.max(4, now - lastFrame))
      lastFrame = now

      if (now - lastSample >= SAMPLE_MS) {
        lastSample = now
        step += 1
        const demo = 0.18 + 0.72 * Math.abs(Math.sin(step / 3.2) * Math.sin(step / 7.1 + 1.1))
        const raw = levelRef ? levelRef.current : latestProp.current !== undefined ? latestProp.current : demo
        const v = Math.min(1, Math.max(0, raw))
        for (let i = 0; i < BARS - 1; i++) hist[i] = hist[i + 1]
        // 给最新一拍混入轻微自然声波纹理，轻声时也能看出呼吸感
        hist[BARS - 1] = v
      }

      const alpha = 1 - Math.exp(-dt / 34)
      for (let i = 0; i < BARS; i++) {
        shown[i] += (hist[i] - shown[i]) * alpha
        const h = 0.15 + 0.85 * Math.min(1, shown[i]) * TAPERS[i]
        const el = barEls.current[i]
        if (el) {
          el.style.transform = `scaleY(${h.toFixed(3)})`
        }
      }
      raf = requestAnimationFrame(frame)
    }

    raf = requestAnimationFrame(frame)
    return () => cancelAnimationFrame(raf)
  }, [running, levelRef])

  return (
    <span key="wave" className="rise-in flex h-7 items-center gap-[3.5px]">
      {COLORS.map((color, i) => (
        <span
          key={i}
          ref={(el) => {
            barEls.current[i] = el
          }}
          className="capsule-wave-bar"
          style={{
            background: color,
            opacity: 0.78 + 0.22 * TAPERS[i],
            transform: 'scaleY(0.2)',
          }}
        />
      ))}
    </span>
  )
}
