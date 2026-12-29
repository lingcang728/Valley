import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Copy01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { useOverlayDrag } from './useOverlayDrag'
import { useWave, type Meter } from './useWave'

// 录音胶囊（定稿外观，零 WebGL）：
// 左深石墨 ×（取消）、右纯白 ✓（完成/复制）、中段全宽 OKLAB 深→白渐变桥接左深右白，
// 处理/提示态切为居中雾白玻璃；波形 21 根 GPU scaleY 合成条，无实时文字、无外发光。

export type CapsuleState = 'hidden' | 'listening' | 'working' | 'toast' | 'error' | 'card'

export interface CapsuleViewProps {
  state: CapsuleState
  /** 实时电平 0..1 的高频 Ref（避免每 50ms 触发 React 重渲染）；缺省时用演示波形。 */
  levelRef?: RefObject<Meter>
  /** 可选受控电平（兼容外部直接传数值）。 */
  level?: number
  /** 隐藏时停止波纹订阅和定时器。 */
  active?: boolean
  /** 是否运行波形动画（默认 true；封面侧卡可设为 false 保持可见但静止省电）。 */
  animate?: boolean
  /** Typeless 也在录或在整理：左边画一个小黑球（它自己的录音条被山谷藏起来了）。 */
  typeless?: boolean
  /** 假桌面预览模式（不调用原生 panel_resize / copy）。 */
  preview?: boolean
  /** 报错文案 / 提示文案 / 结果卡片正文。 */
  text?: string
  /** 处理中的副文案（如「整理中」）/ 结果卡片顶部状态。 */
  note?: string
  onCancel?: () => void
  onDone?: () => void
  onRetry?: () => void
  onCopy?: () => Promise<boolean>
  onClose?: () => void
  generation?: number
  dragId?: number
}

const BARS = 21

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
  animate = true,
  typeless = false,
  preview = false,
  text = '',
  note = '',
  onCancel,
  onDone,
  onRetry,
  onCopy,
  onClose,
  generation = 0,
  dragId = 0,
}: CapsuleViewProps) {
  const { handlers } = useOverlayDrag(dragId, false)
  const midRef = useRef<HTMLSpanElement | null>(null)
  const prevStateRef = useRef<CapsuleState>(state)
  const visible = state !== 'hidden' && active
  const renderState: Exclude<CapsuleState, 'hidden'> = state === 'hidden' ? 'listening' : state

  // 高频态切换弹性微缩放（listening ↔ working ↔ error）
  useLayoutEffect(() => {
    const prev = prevStateRef.current
    prevStateRef.current = state
    if (!visible || prev === state || prev === 'hidden' || renderState === 'card' || renderState === 'toast') return
    const el = midRef.current
    if (!el || typeof matchMedia !== 'undefined' && matchMedia('(prefers-reduced-motion: reduce)').matches) return
    for (const a of el.getAnimations()) a.cancel()
    el.animate(
      [
        { transform: 'scale(0.97)' },
        { transform: 'scale(1.012)', offset: 0.65 },
        { transform: 'scale(1)' },
      ],
      { duration: 200, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    )
  }, [state, visible, renderState])

  if (renderState === 'card') {
    return (
      <ResultPanel
        key={generation}
        id={generation}
        text={text}
        note={note}
        preview={preview}
        onClose={onClose}
        onCopy={onCopy}
      />
    )
  }

  if (renderState === 'toast') {
    // 改词学词提示带一键撤销：新版为 "undo2\x1f<receiptsJson>"，兼容旧版 "undo\x1f错词\x1f正词"。
    const parts = note.split('\x1f')
    const isV2 = parts[0] === 'undo2' && Boolean(parts[1])
    const isV1 = parts[0] === 'undo' && Boolean(parts[1]) && Boolean(parts[2])
    const hasUndo = isV2 || isV1
    return (
      <div className={`transition-opacity duration-150 ${visible ? 'rise-in opacity-100' : 'pointer-events-none opacity-0'}`}>
        <div role="status" aria-label="山谷提示" className="capsule-pill-light gap-2.5 pr-2">
          <span className="flex items-center gap-2 text-hint font-medium whitespace-nowrap text-ink">
            <HugeiconsIcon icon={Tick02Icon} size={16} className="shrink-0 text-valley" />
            {text}
          </span>
          {hasUndo && (
            <button
              type="button"
              aria-label="撤销本次学词"
              className="capsule-act-subtle font-semibold text-brand-strong"
              onClick={() => {
                if (preview) return
                const payload = isV2 ? { receipts: parts[1] } : { wrong: parts[1], right: parts[2] }
                void invoke('undo_learned', payload)
                  .catch(() => {})
                  .finally(() => { void invoke('capsule_close', { id: generation }) })
              }}
            >
              撤销
            </button>
          )}
        </div>
      </div>
    )
  }

  const nothing = renderState === 'error' && text === '没有听到说话'
  const showCopy = renderState === 'error' && !nothing && note !== 'no-copy'
  const isListening = renderState === 'listening'
  const compact = isListening || renderState === 'working'
  const withTypeless = typeless && compact

  return (
    <div
      className={`flex items-center gap-1.5 transition-opacity duration-150 ${visible ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
    >
      {/* 左边小球 = Typeless 也在录；右边留同宽空位，胶囊保持窗口正中。 */}
      {withTypeless && (
        <span aria-label="Typeless 也在录" className="capsule-btn-dark rise-in pointer-events-none">
          <span aria-hidden className="capsule-dot size-1.5 rounded-full bg-current" />
        </span>
      )}

      <div role="group" aria-label="录音胶囊" className="flex items-center gap-1.5">
        <button type="button" aria-label="取消" className="capsule-btn-dark" onClick={onCancel}>
          <HugeiconsIcon icon={Cancel01Icon} size={14} />
        </button>

        <span
          ref={midRef}
          {...handlers}
          className={`inline-flex h-[30px] shrink-0 touch-none items-center justify-center rounded-full px-2.5 ${
            isListening
              ? 'capsule-mid-bg'
              : renderState === 'working'
                ? 'capsule-mid-bg capsule-mid-bg-working'
                : 'capsule-mid-bg-soft'
          } ${dragId ? 'cursor-grab active:cursor-grabbing' : ''}`}
        >
          <span className={`flex items-center justify-center overflow-hidden ${compact ? 'w-[136px]' : 'max-w-[300px] px-1.5'}`}>
            <Face
              state={renderState}
              levelRef={levelRef}
              level={level}
              running={visible && animate && isListening}
              text={text}
              note={note}
              nothing={nothing}
            />
          </span>
        </span>

        {note === 'retry' ? (
          <button type="button" className="capsule-btn-light text-meta" onClick={onRetry}>重试</button>
        ) : showCopy ? (
          <button type="button" aria-label="复制" className="capsule-btn-light" onClick={onCopy}>
            <HugeiconsIcon icon={Copy01Icon} size={14} />
          </button>
        ) : (
          <button type="button" aria-label="完成" className="capsule-btn-light" disabled={!isListening} onClick={onDone}>
            <HugeiconsIcon icon={Tick02Icon} size={15} />
          </button>
        )}
      </div>

      {withTypeless && <span aria-hidden className="w-[30px] shrink-0" />}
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
  levelRef?: RefObject<Meter>
  level?: number
  running: boolean
  text: string
  note: string
  nothing: boolean
}) {
  if (state === 'listening') {
    return (
      <>
        {note && <span className="mr-1.5 shrink-0 text-meta font-semibold whitespace-nowrap text-white">{note}</span>}
        <Wave rewrite={!!note} levelRef={levelRef} level={level} running={running} />
      </>
    )
  }
  if (state === 'working') {
    // 居中排布呼吸点与「整理中」，背景左右承接黑×白✓，中间留宽亮雾白保证高对比度与视觉居中。
    return (
      <span key="dots" className="flex h-6 w-full items-center justify-center gap-2">
        <span className="flex items-center gap-1" aria-hidden>
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="capsule-dot size-1.5 rounded-full bg-brand"
              style={{ animationDelay: `${i * 160}ms` }}
            />
          ))}
        </span>
        {note && <span className="truncate text-meta font-semibold tracking-tight text-[#16221e]">{note}</span>}
      </span>
    )
  }
  if (nothing) {
    return <span key="nothing" className="rise-in text-hint font-medium whitespace-nowrap text-ink">没有听到说话</span>
  }
  return <span key="error" className="rise-in truncate text-meta font-medium text-danger">{text || '写不进去，点右边复制'}</span>
}

const TAPERS = Array.from({ length: BARS }, (_, i) => Math.sin(((i + 0.5) / BARS) * Math.PI) ** 0.55)
const COLORS = Array.from({ length: BARS }, (_, i) => waveBarColor(i))

function Wave({ rewrite, levelRef, level, running }: { rewrite: boolean; levelRef?: RefObject<Meter>; level?: number; running: boolean }) {
  const root = useWave(running, levelRef, level, rewrite)
  return (
    <span ref={root} className="flex h-5 min-w-0 items-center gap-[3px]" aria-hidden>
      {(rewrite ? COLORS.slice(2, -2) : COLORS).map((color, i) => (
        <span
          key={i}
          className="capsule-wave-bar"
          style={{ background: color, opacity: 0.78 + 0.22 * TAPERS[rewrite ? i + 2 : i] }}
        />
      ))}
    </span>
  )
}

/**
 * 结果卡（无输入框 / 切窗 / 剪贴板失败时的安全交付形态）：
 * 独立 .capsule-result-card 避免与单行 Toast 样式冲突；
 * 收起态 392px（窗口 424×84），展开态 444px（窗口 476×256），四周充足阴影留白绝不裁切；
 * 三枚操作按钮严格 28px 等高，展开/收起带顺滑弹性形变。
 */
function ResultPanel({
  id,
  text = '',
  note = '',
  preview = false,
  onClose,
  onCopy,
}: Pick<CapsuleViewProps, 'text' | 'note' | 'preview' | 'onClose' | 'onCopy'> & { id: number }) {
  const [expanded, setExpanded] = useState(false)
  const [copyStatus, setCopyStatus] = useState<'idle' | 'copied' | 'failed'>('idle')
  const cardRef = useRef<HTMLDivElement | null>(null)
  const prevExpandedRef = useRef(false)
  const copyTimerRef = useRef<number | undefined>(undefined)
  const { handlers } = useOverlayDrag(preview ? 0 : id, expanded)

  useEffect(() => () => { window.clearTimeout(copyTimerRef.current) }, [])

  // 收起 ↔ 展开的弹性形变
  useLayoutEffect(() => {
    const prev = prevExpandedRef.current
    prevExpandedRef.current = expanded
    if (prev === expanded) return
    const el = cardRef.current
    if (!el || (typeof matchMedia !== 'undefined' && matchMedia('(prefers-reduced-motion: reduce)').matches)) return
    for (const a of el.getAnimations()) a.cancel()
    el.animate(
      expanded
        ? [
            { transform: 'scale(0.95, 0.88)', opacity: 0.86 },
            { transform: 'scale(1.01, 1.01)', opacity: 1, offset: 0.68 },
            { transform: 'scale(1, 1)', opacity: 1 },
          ]
        : [
            { transform: 'scale(1.02, 1.04)', opacity: 0.9 },
            { transform: 'scale(1, 1)', opacity: 1 },
          ],
      { duration: 240, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    )
  }, [expanded])

  const toggle = async () => {
    const next = !expanded
    if (!preview) {
      await invoke('panel_resize', { id, expanded: next })
    }
    setExpanded(next)
  }

  const handleCopy = async () => {
    const ok = preview
      ? await navigator.clipboard?.writeText(text).then(() => true, () => false)
      : await onCopy?.()
    window.clearTimeout(copyTimerRef.current)
    setCopyStatus(ok ? 'copied' : 'failed')
    if (ok && preview) {
      copyTimerRef.current = window.setTimeout(() => setCopyStatus('idle'), 850)
    }
  }

  const charCount = text.length

  return (
    <div
      data-theme="light"
      className="result-panel flex items-center justify-center p-3"
      onMouseDown={(e) => { if (!(e.target as Element).closest('p')) e.preventDefault() }}
    >
      <div
        ref={cardRef}
        className={`capsule-result-card rise-in transition-[width,border-radius,padding] duration-200 ease-[cubic-bezier(0.22,1,0.36,1)] ${
          expanded
            ? 'w-[444px] rounded-[24px] px-4 py-3.5'
            : 'w-[392px] rounded-full px-2 py-1.5'
        }`}
      >
        <div className="flex min-w-0 items-center gap-2">
          <span
            {...handlers}
            className={`flex h-7 min-w-0 flex-1 items-center gap-2 pl-2.5 ${
              preview ? '' : 'cursor-grab touch-none active:cursor-grabbing'
            }`}
          >
            <span className="size-1.5 shrink-0 rounded-full bg-brand" aria-hidden />
            <span className="truncate text-meta font-semibold text-[#16221e]">{copyStatus === 'failed' ? '复制失败，请重试' : note || '听写结果'}</span>
          </span>

          <div className="flex shrink-0 items-center gap-1">
            <button
              type="button"
              className="capsule-act-subtle"
              onClick={() => void toggle()}
            >
              {expanded ? '收起' : '展开'}
            </button>
            <button
              type="button"
              className="capsule-act-primary"
              onClick={handleCopy}
            >
              {copyStatus === 'copied' ? (
                <>
                  <HugeiconsIcon icon={Tick02Icon} size={13} />
                  已复制
                </>
              ) : (
                <>
                  <HugeiconsIcon icon={Copy01Icon} size={13} />
                  复制
                </>
              )}
            </button>
            <button
              type="button"
              aria-label="关闭"
              className="capsule-act-close"
              onClick={onClose}
            >
              <HugeiconsIcon icon={Cancel01Icon} size={14} />
            </button>
          </div>
        </div>

        {expanded && (
          <div className="rise-in mt-2.5 flex flex-col gap-2 border-t border-line pt-2.5">
            <p className="select-text max-h-[136px] min-h-[72px] overflow-y-auto px-1 text-body leading-relaxed whitespace-pre-wrap text-ink [overflow-wrap:anywhere]">
              {text}
            </p>
            <div className="flex items-center justify-between px-1 text-meta text-muted tabular-nums">
              <span>共 {charCount} 字</span>
              <span>可直接 Ctrl+V 粘贴</span>
            </div>
          </div>
        )}
      </div>
    </div>
  )
}
