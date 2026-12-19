import { useLayoutEffect, useRef, useState, type RefObject } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { useOverlayDrag } from './useOverlayDrag'
import { useWave, type Meter } from './useWave'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Copy01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import {
  GlassButton,
  GlassButtonGroup,
  GlassButtonGroupItem,
  GlassButtonGroupText,
  GlassCard,
  followGlass,
} from '@/components/liquid-glass'

// 胶囊：三段分开的液态玻璃——左深色 ×（取消）、右纯白 ✓（完成/复制）、
// 中段在录音态用全宽 0%→100% OKLAB 感知均匀液态过渡桥接左深右白，处理/提示态平滑切为居中雾白玻璃。
// 波形用 21 根纯 GPU scaleY 合成条，按原生采样节奏更新，零布局回流、零 React 逐帧重渲染。
// 胶囊下不显示实时文字（AGENTS.md §2 已定），无发光、无描边光环。

export type CapsuleState = 'hidden' | 'listening' | 'working' | 'toast' | 'error' | 'card'

export interface CapsuleViewProps {
  state: CapsuleState
  /** 实时电平 0..1 的高频 Ref（避免每 50ms 触发 React 重渲染）；缺省时用演示波形。 */
  levelRef?: RefObject<Meter>
  /** 可选受控电平（兼容外部直接传数值）。 */
  level?: number
  /** 隐藏时停止波纹订阅和定时器。 */
  active?: boolean
  /** Typeless 也在录或在整理：左边画一个小球（它自己的录音条被山谷藏起来了）。 */
  typeless?: boolean
  /** 报错文案 / 提示文案 / 结果卡片正文。 */
  text?: string
  /** 处理中的副文案（如「自然整理中」）/ 结果卡片底部提示。 */
  note?: string
  onCancel?: () => void
  onDone?: () => void
  onCopy?: () => void
  onClose?: () => void
  generation?: number
  dragId?: number
}

const BARS = 21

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
  typeless = false,
  text = '',
  note = '',
  onCancel,
  onDone,
  onCopy,
  onClose,
  generation = 0,
  dragId = 0,
}: CapsuleViewProps) {
  const root = useRef<HTMLDivElement>(null)
  const { handlers } = useOverlayDrag(dragId, false)
  const visible = state !== 'hidden' && active
  const renderState: Exclude<CapsuleState, 'hidden'> = state === 'hidden' ? 'listening' : state

  useLayoutEffect(() => {
    if (visible && root.current) followGlass(root.current)
  }, [renderState, visible, typeless])

  if (renderState === 'card') {
    return <ResultPanel key={generation} id={generation} text={text} note={note} onClose={onClose} onCopy={onCopy} />
  }

  if (renderState === 'toast') {
    const body = (
      <span className="flex items-center gap-2 px-1.5 text-[14.5px] font-medium whitespace-nowrap text-ink">
        <HugeiconsIcon icon={Tick02Icon} className="text-valley" />
        {text}
      </span>
    )
    // 学词提示带撤销：note 形如 "undo\x1f错词\x1f正词"（lib.rs::show_learned_toast）。
    const [tag, wrong, right] = note.split('\x1f')
    const undo = tag === 'undo' && wrong && right
    return (
      <div
        ref={root}
        className={`transition-opacity duration-150 ${visible ? 'rise-in opacity-100' : 'pointer-events-none opacity-0'}`}
      >
        <GlassButtonGroup aria-label="山谷提示" size="lg">
          <GlassButtonGroupText>{body}</GlassButtonGroupText>
          {undo && (
            <GlassButtonGroupItem
              aria-label="撤销学词"
              className="text-[14.5px] font-semibold"
              onClick={() => {
                void invoke('undo_learned', { wrong, right }).finally(() => invoke('capsule_close', { id: generation }))
              }}
            >
              撤销
            </GlassButtonGroupItem>
          )}
        </GlassButtonGroup>
      </div>
    )
  }

  const nothing = renderState === 'error' && text === '没有听到说话'
  const showCopy = renderState === 'error' && !nothing && note !== 'no-copy'
  const isListening = renderState === 'listening'
  const compact = isListening || renderState === 'working'
  const withTypeless = typeless && compact

  const faceNode = (
    <span className={`flex items-center justify-center overflow-hidden ${compact ? 'w-[136px]' : 'max-w-[300px] px-2'}`}>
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
      className={`flex items-center gap-1.5 transition-opacity duration-150 ${visible ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
    >
      {/* 左边小球 = Typeless 也在录；右边留同宽的空位，胶囊仍在窗口正中。 */}
      {withTypeless && (
        <GlassButtonGroup aria-label="Typeless 也在录" size="sm" className="rise-in bg-neutral-900/85 text-white">
          <GlassButtonGroupText className="!w-7 !px-0 !opacity-100">
            <span aria-hidden className="capsule-dot size-1.5 rounded-full bg-current" />
          </GlassButtonGroupText>
        </GlassButtonGroup>
      )}
      <GlassButtonGroup aria-label="录音胶囊" size="sm" className="!gap-1.5">
        <GlassButtonGroup size="sm" className="bg-neutral-900/85 text-white">
          <GlassButtonGroupItem aria-label="取消" className="!w-7 !px-0" onClick={onCancel}>
            <HugeiconsIcon icon={Cancel01Icon} />
          </GlassButtonGroupItem>
        </GlassButtonGroup>
        {/* 底层全宽液态渐变胶囊 + 顶层 material="clear" 真液态玻璃折射（不动组件库）。 */}
        <span {...handlers} className={`relative inline-flex shrink-0 touch-none items-center rounded-full ${dragId ? 'cursor-grab active:cursor-grabbing' : ''}`}>
          <span
            aria-hidden
            className={`pointer-events-none absolute inset-[1px] rounded-full ${isListening ? 'capsule-mid-bg' : 'capsule-mid-bg-soft'}`}
          />
          <GlassButtonGroup size="sm" material="clear" tint={isListening ? 0.06 : 0.1} className="pointer-events-none text-ink">
            <GlassButtonGroupText className="!px-2 !opacity-100">{faceNode}</GlassButtonGroupText>
          </GlassButtonGroup>
        </span>
        <GlassButtonGroup size="sm" className="bg-white text-ink">
          {showCopy ? (
            <GlassButtonGroupItem aria-label="复制" className="!w-7 !px-0" onClick={onCopy}>
              <HugeiconsIcon icon={Copy01Icon} />
            </GlassButtonGroupItem>
          ) : (
            <GlassButtonGroupItem aria-label="完成" className="!w-7 !px-0" disabled={!isListening} onClick={onDone}>
              <HugeiconsIcon icon={Tick02Icon} />
            </GlassButtonGroupItem>
          )}
        </GlassButtonGroup>
      </GlassButtonGroup>
      {withTypeless && <span aria-hidden className="w-8 shrink-0" />}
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
  if (state === 'listening') return <>
    {/* 文字占实际字宽，剩余宽度给波形。三字「仅记录」比两字「改写」多占一格。 */}
    {note && <span className="mr-1.5 shrink-0 text-meta font-semibold whitespace-nowrap text-white">{note}</span>}
    <Wave rewrite={!!note} levelRef={levelRef} level={level} running={running} />
  </>
  if (state === 'working') {
    return (
      <span key="dots" className="flex h-6 items-center justify-center gap-1.5">
        <span className="flex items-center gap-1">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="capsule-dot size-1 rounded-full"
              style={{
                background: 'var(--color-capsule-wave-deep)',
                animationDelay: `${i * 150}ms`,
              }}
            />
          ))}
        </span>
        {note && <span className="truncate text-meta font-semibold text-ink">{note}</span>}
      </span>
    )
  }
  if (nothing) {
    return <span key="nothing" className="rise-in text-[14.5px] font-medium whitespace-nowrap text-ink">没有听到说话</span>
  }
  return <span key="error" className="truncate text-meta font-medium text-danger">{text || '写不进去，点右边复制'}</span>
}

const TAPERS = Array.from({ length: BARS }, (_, i) => Math.sin(((i + 0.5) / BARS) * Math.PI) ** 0.55)
const COLORS = Array.from({ length: BARS }, (_, i) => waveBarColor(i))

function Wave({ rewrite, levelRef, level, running }: { rewrite: boolean; levelRef?: RefObject<Meter>; level?: number; running: boolean }) {
  const root = useWave(running, levelRef, level, rewrite)
  return (
    <span ref={root} className="flex h-5 min-w-0 items-center gap-[3px]" aria-hidden>
      {(rewrite ? COLORS.slice(2, -2) : COLORS).map((color, i) => (
        <span key={i} className="capsule-wave-bar"
          style={{ background: color, opacity: 0.78 + 0.22 * TAPERS[rewrite ? i + 2 : i] }} />
      ))}
    </span>
  )
}

function ResultPanel({ id, text, note, onClose, onCopy }: Pick<CapsuleViewProps, 'text' | 'note' | 'onClose' | 'onCopy'> & { id: number }) {
  const [expanded, setExpanded] = useState(false)
  const { handlers } = useOverlayDrag(id, expanded)
  const toggle = async () => {
    await invoke('panel_resize', { id, expanded: !expanded })
    setExpanded(!expanded)
  }
  return (
    <div className="result-panel" onMouseDown={e => { if (!(e.target as Element).closest('p')) e.preventDefault() }}>
      <GlassCard className={expanded ? 'w-[420px] rounded-[24px] p-4' : 'w-[296px] rounded-full p-2'}>
        <div className="flex items-center gap-1">
          <span {...handlers} className="flex h-9 min-w-0 flex-1 cursor-grab touch-none items-center pl-2 active:cursor-grabbing">
            <span className="truncate text-meta text-ink">{note || '听写结果'}</span>
          </span>
          <GlassButton size="sm" pull={false} className="!px-3" onClick={toggle}>{expanded ? '收起' : '展开'}</GlassButton>
          <GlassButton size="sm" pull={false} material="tinted" className="bg-ink !px-3 text-white" onClick={onCopy}>复制</GlassButton>
          <GlassButton aria-label="关闭" size="sm" pull={false} className="size-8 !px-0" onClick={onClose}>
            <HugeiconsIcon icon={Cancel01Icon} />
          </GlassButton>
        </div>
        {expanded && <p className="mt-2 h-[120px] overflow-y-auto px-2 text-body whitespace-pre-wrap text-ink select-text [overflow-wrap:anywhere]">{text}</p>}
      </GlassCard>
    </div>
  )
}
