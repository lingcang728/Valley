import { useRef, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, Copy01Icon, Mic01Icon, Tick02Icon } from '@hugeicons/core-free-icons'

export type OverlayPhase = 'idle' | 'listening' | 'working' | 'fallback_card' | 'toast'
export type CancelGestureScheme = 'separate_x' | 'swipe_up'

interface FloatingOverlayProps {
  phase: OverlayPhase
  gestureScheme: CancelGestureScheme
  keyboardVisible: boolean
  mode: 'faithful' | 'deep'
  fallbackText?: string
  fallbackReason?: string
  toastText?: string
  onStart: () => void
  onDone: () => void
  onCancel: () => void
  onCopyFallback: () => void
  onDismissFallback: () => void
}

const WAVE_HEIGHTS = [0.28, 0.56, 0.85, 0.42, 0.96, 0.64, 0.35, 0.78, 0.52, 0.9, 0.38]

/**
 * 依据 山谷Valley.md §2：
 * - 玻璃质感严格限定在悬浮球与录音胶囊（界面卡片、列表和底栏保持干净实面）
 * - 悬浮球贴边停靠并自动避让小布键盘
 * - 取消手势提供两种原型方案供手测对照：
 *   方案 A：左独立 × 取消 + 右 ✓ 完成
 *   方案 B：轻点球完成 + 向上拖动/触发取消
 */
export function FloatingOverlay({
  phase,
  gestureScheme,
  keyboardVisible,
  mode,
  fallbackText = '',
  fallbackReason = '',
  toastText = '',
  onStart,
  onDone,
  onCancel,
  onCopyFallback,
  onDismissFallback,
}: FloatingOverlayProps) {
  const [dragCancelOffset, setDragCancelOffset] = useState(0)
  const pointerStartY = useRef<number | null>(null)

  // 小布键盘展开时，悬浮球与胶囊上抬避让
  const bottomOffsetClass = keyboardVisible ? 'bottom-[82px]' : 'bottom-[68px]'

  if (phase === 'fallback_card') {
    return (
      <div
        role="region"
        aria-label="安全降级手动复制结果卡"
        className={`absolute inset-x-3 z-30 transition-transform duration-200 ${bottomOffsetClass}`}
      >
        <div className="rounded-[20px] border border-line-strong bg-card/95 p-4 shadow-[0_14px_34px_-12px_rgba(22,44,34,0.28)] backdrop-blur-md dark:bg-card/95 dark:shadow-[0_18px_40px_-10px_rgba(0,0,0,0.7)]">
          <div className="flex items-start justify-between gap-3">
            <p className="min-w-0 text-[14px] font-medium text-danger">
              {fallbackReason || '已转为手动复制'}
            </p>
            <button
              type="button"
              onClick={onDismissFallback}
              aria-label="关闭结果卡"
              className="flex size-10 shrink-0 items-center justify-center rounded-full text-muted transition-colors hover:bg-inset hover:text-ink"
            >
              <HugeiconsIcon icon={Cancel01Icon} size={18} />
            </button>
          </div>

          <div className="mt-2.5 max-h-28 overflow-y-auto rounded-[12px] bg-inset px-3.5 py-2.5 text-[15px] leading-[1.6] text-ink select-text">
            {fallbackText}
          </div>

          <div className="mt-3 flex items-center gap-2.5">
            <button
              type="button"
              onClick={onCopyFallback}
              className="flex min-h-[48px] flex-1 items-center justify-center gap-2 rounded-[14px] bg-brand px-4 text-[15px] font-medium text-white transition-transform active:scale-[0.98] hover:bg-brand-strong"
            >
              <HugeiconsIcon icon={Copy01Icon} size={18} />
              <span>手动复制</span>
            </button>
            <button
              type="button"
              onClick={onDismissFallback}
              className="flex min-h-[48px] items-center justify-center rounded-[14px] border border-line-strong bg-surface px-4 text-[15px] font-medium text-ink-2 transition-colors hover:text-ink"
            >
              收起
            </button>
          </div>
        </div>
      </div>
    )
  }

  if (phase === 'toast' && toastText) {
    return (
      <div
        role="status"
        className={`pointer-events-none absolute inset-x-3 z-30 flex justify-center transition-all duration-200 ${bottomOffsetClass}`}
      >
        <div className="pointer-events-auto inline-flex min-h-[44px] max-w-full items-center gap-2 rounded-full border border-white/55 bg-white/82 px-4 py-2 text-[14px] font-medium text-ink shadow-[0_10px_28px_-10px_rgba(22,44,34,0.28)] backdrop-blur-xl dark:border-white/15 dark:bg-[#232629]/88 dark:text-ink">
          <HugeiconsIcon icon={Tick02Icon} size={16} className="shrink-0 text-brand" />
          <span className="truncate">{toastText}</span>
        </div>
      </div>
    )
  }

  if (phase === 'listening' || phase === 'working') {
    const isListening = phase === 'listening'
    const capsuleContent = isListening ? (
      <>
        <span className="flex h-5 items-center gap-[3px]" aria-hidden="true">
          {WAVE_HEIGHTS.map((h, i) => (
            <span
              key={i}
              className="w-[3px] rounded-full bg-brand transition-transform"
              style={{
                height: `${Math.round(h * 18)}px`,
                animation: `valley-mobile-wave 860ms ease-in-out ${i * 65}ms infinite alternate`,
              }}
            />
          ))}
        </span>
        <span className="text-[14px] font-medium text-[#1f5f48] whitespace-nowrap">
          {gestureScheme === 'swipe_up' ? '轻点完成' : mode === 'deep' ? '整理听写' : '离线听写'}
        </span>
      </>
    ) : (
      <span className="flex items-center gap-2 whitespace-nowrap text-[#16201b]">
        <span className="flex items-center gap-1" aria-hidden="true">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className="capsule-dot size-1.5 rounded-full bg-brand"
              style={{ animationDelay: `${i * 150}ms` }}
            />
          ))}
        </span>
        <span>{mode === 'deep' ? '整理中' : '识别中'}</span>
      </span>
    )

    const capsuleClass =
      'flex h-12 min-w-[164px] items-center justify-center gap-2 rounded-full border border-white/60 bg-white/82 px-4 text-[14px] font-medium text-[#16201b] shadow-[0_12px_30px_-10px_rgba(22,44,34,0.28)] backdrop-blur-xl'

    return (
      <div
        className={`absolute inset-x-3 z-30 flex flex-col items-center gap-2 transition-all duration-200 ${bottomOffsetClass}`}
      >

        <div
          role="group"
          aria-label="山谷悬浮录音胶囊"
          className="flex items-center gap-2"
          style={{ transform: `translateY(${Math.max(-44, Math.min(0, dragCancelOffset))}px)` }}
          onPointerDown={(e) => {
            if (gestureScheme === 'swipe_up' && isListening) {
              pointerStartY.current = e.clientY
            }
          }}
          onPointerMove={(e) => {
            if (pointerStartY.current !== null && gestureScheme === 'swipe_up' && isListening) {
              const dy = e.clientY - pointerStartY.current
              setDragCancelOffset(Math.min(0, dy))
            }
          }}
          onPointerUp={() => {
            if (pointerStartY.current !== null) {
              const triggered = dragCancelOffset < -28
              pointerStartY.current = null
              setDragCancelOffset(0)
              if (triggered) onCancel()
            }
          }}
        >
          {/* 独立取消按钮 */}
          <button
            type="button"
            aria-label="取消录音"
            onClick={onCancel}
            className="flex size-12 items-center justify-center rounded-full border border-white/20 bg-[#1a1c1e]/88 text-white shadow-[0_8px_24px_-8px_rgba(0,0,0,0.45)] backdrop-blur-xl transition-transform active:scale-95"
          >
            <HugeiconsIcon icon={Cancel01Icon} size={18} />
          </button>

          {/* 液态玻璃中段胶囊：方案 B 可点击完成，方案 A 为纯波形状态条 */}
          {gestureScheme === 'swipe_up' && isListening ? (
            <button
              type="button"
              aria-label="完成录音"
              onClick={onDone}
              className={`${capsuleClass} transition-transform active:scale-[0.98]`}
            >
              {capsuleContent}
            </button>
          ) : (
            <div role="status" aria-live="polite" className={capsuleClass}>
              {capsuleContent}
            </div>
          )}

          {/* 方案 A 的独立完成按钮 */}
          {gestureScheme === 'separate_x' && (
            <button
              type="button"
              aria-label="完成录音"
              disabled={!isListening}
              onClick={onDone}
              className="flex size-12 items-center justify-center rounded-full border border-white/65 bg-brand text-white shadow-[0_8px_24px_-8px_rgba(47,122,93,0.55)] backdrop-blur-xl transition-transform active:scale-95 disabled:opacity-50"
            >
              <HugeiconsIcon icon={Tick02Icon} size={20} />
            </button>
          )}
        </div>
      </div>
    )
  }

  // 静息贴边悬浮球（仅此球和胶囊使用玻璃材质）
  return (
    <div className={`absolute right-3 z-30 transition-all duration-200 ${bottomOffsetClass}`}>
      <button
        type="button"
        aria-label="点击悬浮球开始说话"
        onClick={onStart}
        className="group flex size-[54px] items-center justify-center rounded-full border border-white/45 bg-brand/92 text-white shadow-[0_12px_28px_-8px_rgba(31,95,72,0.58),inset_0_1px_0_rgba(255,255,255,0.4)] backdrop-blur-xl transition-transform duration-150 hover:scale-[1.03] active:scale-95"
      >
        <HugeiconsIcon icon={Mic01Icon} size={24} />
      </button>
    </div>
  )
}
