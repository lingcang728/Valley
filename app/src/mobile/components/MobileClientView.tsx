import { useMemo, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  BookOpen01Icon,
  Copy01Icon,
  Delete02Icon,
  Mic01Icon,
  Settings01Icon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import { createMatcher } from '../../lib/alias'
import { normalizeValleyText, type EffectiveDictionarySnapshot } from '../engine/textPipeline'
import type { MobileHistoryEntry } from '../data/mobileFixtures'
import { FloatingOverlay, type CancelGestureScheme, type OverlayPhase } from './FloatingOverlay'

export type MobileTab = 'dictation' | 'dictionary' | 'settings'

interface MobileClientViewProps {
  activeTab: MobileTab
  onTabChange: (tab: MobileTab) => void
  mode: 'faithful' | 'deep'
  onModeChange: (mode: 'faithful' | 'deep') => void
  gestureScheme: CancelGestureScheme
  onGestureSchemeChange: (scheme: CancelGestureScheme) => void
  hasKeystoreKey: boolean
  onToggleKeystoreKey: () => void
  isOffline: boolean
  onToggleOffline: () => void
  accessibilityReady: boolean
  onToggleAccessibility: () => void
  keyboardVisible: boolean
  overlayPhase: OverlayPhase
  fallbackText?: string
  fallbackReason?: string
  toastText?: string
  history: MobileHistoryEntry[]
  dictionary: EffectiveDictionarySnapshot
  onStartDictation: () => void
  onDoneDictation: () => void
  onCancelDictation: () => void
  onCopyText: (text: string, sourceLabel?: string) => void
  onDeleteHistory: (id: string) => void
  onDismissFallback: () => void
  onOpenMobileSandbox?: () => void
  isCompactViewport?: boolean
}

const TABS: Array<{ id: MobileTab; label: string; icon: typeof Mic01Icon }> = [
  { id: 'dictation', label: '听写', icon: Mic01Icon },
  { id: 'dictionary', label: '词典', icon: BookOpen01Icon },
  { id: 'settings', label: '设置', icon: Settings01Icon },
]

/**
 * 山谷 Android 原生客户端交互原型。
 * 严格遵循 山谷Valley.md §2：
 * - 底栏三项：听写 / 词典 / 设置
 * - 单列、山谷绿与石墨灰、正文 15px / 最小 13px、触控 >= 48px
 * - 说明默认折叠、主操作放下半屏、玻璃材质仅限悬浮球与录音胶囊
 * - 历史本机可浏览，跨端记录仅支持手动复制，绝不自动上屏
 */
export function MobileClientView({
  activeTab,
  onTabChange,
  mode,
  onModeChange,
  gestureScheme,
  onGestureSchemeChange,
  hasKeystoreKey,
  onToggleKeystoreKey,
  isOffline,
  onToggleOffline,
  accessibilityReady,
  onToggleAccessibility,
  keyboardVisible,
  overlayPhase,
  fallbackText,
  fallbackReason,
  toastText,
  history,
  dictionary,
  onStartDictation,
  onDoneDictation,
  onCancelDictation,
  onCopyText,
  onDeleteHistory,
  onDismissFallback,
  onOpenMobileSandbox,
  isCompactViewport = false,
}: MobileClientViewProps) {
  const [dictQuery, setDictQuery] = useState('')
  const [tryInput, setTryInput] = useState('嗯，打开 zap bridge 看一下 git hub 上的 plan点md')
  const [copiedId, setCopiedId] = useState<string | null>(null)

  const matcher = useMemo(() => createMatcher(dictionary.entries), [dictionary.entries])

  const filteredEntries = useMemo(() => {
    const q = dictQuery.trim().toLowerCase()
    if (!q) return dictionary.entries
    return dictionary.entries.filter(
      (e) =>
        e.canonical.toLowerCase().includes(q) ||
        e.aliases.some((a) => a.toLowerCase().includes(q)),
    )
  }, [dictQuery, dictionary.entries])

  const previewSegments = useMemo(() => {
    if (!tryInput.trim()) return []
    const normalized = normalizeValleyText(tryInput)
    return matcher.segment(normalized)
  }, [tryInput, matcher])

  const previewHitCount = previewSegments.filter((s) => s.hit && s.hit !== s.text).length

  const handleCopyRow = (id: string, text: string, label: string) => {
    onCopyText(text, label)
    setCopiedId(id)
    window.setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1500)
  }

  return (
    <div
      className={`relative flex flex-col overflow-hidden bg-canvas text-ink ${
        isCompactViewport
          ? 'min-h-[100dvh] w-full'
          : 'h-[760px] w-full rounded-[28px] border border-line-strong shadow-[0_24px_60px_-28px_rgba(22,44,34,0.26)] dark:shadow-[0_28px_64px_-22px_rgba(0,0,0,0.78)]'
      }`}
    >
      {/* 顶部单行栏 */}
      <div className="flex h-[52px] shrink-0 items-center justify-between border-b border-line bg-card px-4">
        <div className="flex items-center gap-2 min-w-0">
          <img src="/valley-icon.svg" alt="" className="size-6 shrink-0 select-none" draggable={false} />
          <span className="truncate text-[16px] font-semibold tracking-tight text-ink">
            {activeTab === 'dictation' ? '山谷听写' : activeTab === 'dictionary' ? '词典' : '设置'}
          </span>
        </div>
        <div className="flex items-center gap-2 shrink-0 text-[14px] text-muted">
          <span>{isOffline ? '离线' : '在线'}</span>
          {isCompactViewport && onOpenMobileSandbox && (
            <button
              type="button"
              onClick={onOpenMobileSandbox}
              className="min-h-[40px] px-2 text-[14px] font-medium text-brand-strong whitespace-nowrap"
            >
              安全沙盒
            </button>
          )}
        </div>
      </div>

      {/* 主单列滚动画布 */}
      <div className={`flex-1 overflow-y-auto px-4 pt-3.5 ${keyboardVisible ? 'pb-40' : 'pb-28'}`}>
        {activeTab === 'dictation' && (
          <div className="flex min-h-full flex-col justify-between gap-4">
            {/* 上半屏：最近记录 */}
            <section aria-label="听写历史记录" className="space-y-2.5">
              <h2 className="text-[15px] font-semibold text-ink-2">最近记录</h2>

              <ul className="max-h-[260px] divide-y divide-line overflow-y-auto rounded-[16px] border border-line bg-card">
                {history.map((item) => (
                  <li key={item.id} className="flex items-start justify-between gap-3 px-4 py-3.5">
                    <div className="min-w-0 flex-1">
                      <p className="text-[15px] leading-[1.6] text-ink select-text">{item.text}</p>
                      <p className="mt-1 text-[13px] text-muted">
                        <span>{item.timeLabel}</span>
                        {item.delivery === 'manual_copy_fallback' && (
                          <>
                            <span aria-hidden="true"> · </span>
                            <span className="text-danger">已降级复制</span>
                          </>
                        )}
                      </p>
                    </div>
                    <div className="flex shrink-0 items-center">
                      <button
                        type="button"
                        aria-label={`复制记录：${item.text.slice(0, 12)}`}
                        onClick={() => handleCopyRow(item.id, item.text, '已复制')}
                        className="flex size-11 items-center justify-center rounded-[12px] text-muted transition-colors hover:bg-inset hover:text-ink active:scale-95"
                      >
                        <HugeiconsIcon icon={copiedId === item.id ? Tick02Icon : Copy01Icon} size={18} className={copiedId === item.id ? 'text-brand' : ''} />
                      </button>
                      <button
                        type="button"
                        aria-label={`删除记录：${item.text.slice(0, 12)}`}
                        onClick={() => onDeleteHistory(item.id)}
                        className="flex size-11 items-center justify-center rounded-[12px] text-muted transition-colors hover:bg-inset hover:text-danger active:scale-95"
                      >
                        <HugeiconsIcon icon={Delete02Icon} size={18} />
                      </button>
                    </div>
                  </li>
                ))}
                {history.length === 0 && (
                  <li className="px-4 py-8 text-center text-[15px] text-muted">暂无历史记录</li>
                )}
              </ul>
            </section>

            {/* 下半屏主操作区 */}
            <section aria-label="听写主操作" className="space-y-3 rounded-[20px] border border-line bg-card p-4">
              <div role="radiogroup" aria-label="听写模式" className="grid grid-cols-2 gap-1.5 rounded-[14px] bg-inset p-1">
                <button
                  type="button"
                  role="radio"
                  aria-checked={mode === 'faithful'}
                  onClick={() => onModeChange('faithful')}
                  className={`min-h-[48px] rounded-[11px] px-3 text-[15px] font-medium transition-colors whitespace-nowrap ${
                    mode === 'faithful' ? 'bg-card text-ink shadow-sm' : 'text-muted hover:text-ink'
                  }`}
                >
                  忠实听写
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={mode === 'deep'}
                  onClick={() => onModeChange('deep')}
                  className={`min-h-[48px] rounded-[11px] px-3 text-[15px] font-medium transition-colors whitespace-nowrap ${
                    mode === 'deep' ? 'bg-card text-ink shadow-sm' : 'text-muted hover:text-ink'
                  }`}
                >
                  整理
                </button>
              </div>

              <button
                type="button"
                onClick={overlayPhase === 'listening' ? onDoneDictation : onStartDictation}
                disabled={overlayPhase === 'working'}
                className="flex min-h-[50px] w-full items-center justify-center gap-2 rounded-[14px] bg-brand px-4 text-[15px] font-medium text-white transition-transform active:scale-[0.98] hover:bg-brand-strong disabled:opacity-60"
              >
                <HugeiconsIcon icon={overlayPhase === 'listening' ? Tick02Icon : Mic01Icon} size={19} />
                <span>{overlayPhase === 'listening' ? '完成听写' : overlayPhase === 'working' ? '处理中…' : '开始听写'}</span>
              </button>
            </section>
          </div>
        )}

        {activeTab === 'dictionary' && (
          <div className="space-y-3.5">
            <div className="flex items-baseline justify-between rounded-[16px] border border-line bg-card px-4 py-3.5">
              <span className="text-[15px] font-semibold text-ink">有效词表 v{dictionary.version}</span>
              <span className="text-[14px] text-muted tabular-nums">{dictionary.entries.length} 条</span>
            </div>

            <div className="rounded-[16px] border border-line bg-card p-3.5 space-y-2.5">
              <div className="flex items-baseline justify-between">
                <label htmlFor="mobile-dict-try" className="text-[15px] font-semibold text-ink">
                  试一句
                </label>
                <span className="text-[14px] text-brand-strong tabular-nums">
                  {previewHitCount > 0 ? `命中 ${previewHitCount} 处` : '无替换'}
                </span>
              </div>
              <input
                id="mobile-dict-try"
                type="text"
                value={tryInput}
                onChange={(e) => setTryInput(e.target.value)}
                placeholder="输入一句听写原文"
                className="min-h-[48px] w-full rounded-[12px] border border-line-strong bg-inset px-3.5 text-[15px] text-ink outline-none focus-visible:ring-2 focus-visible:ring-brand"
              />
              <div className="rounded-[12px] bg-inset px-3.5 py-2.5 text-[15px] leading-[1.6] text-ink select-text">
                {previewSegments.length ? (
                  previewSegments.map((seg, idx) =>
                    seg.hit && seg.hit !== seg.text ? (
                      <mark
                        key={idx}
                        title={`原词：${seg.text}`}
                        className="rounded bg-brand-soft px-1 py-0.5 font-medium text-brand-strong"
                      >
                        {seg.hit}
                      </mark>
                    ) : (
                      <span key={idx}>{seg.hit ?? seg.text}</span>
                    ),
                  )
                ) : (
                  <span className="text-muted">输入一句查看替换结果</span>
                )}
              </div>
            </div>

            <div className="space-y-2">
              <input
                type="search"
                aria-label="筛选词条"
                value={dictQuery}
                onChange={(e) => setDictQuery(e.target.value)}
                placeholder="搜索词条…"
                className="min-h-[48px] w-full rounded-[14px] border border-line bg-card px-3.5 text-[15px] text-ink outline-none focus-visible:ring-2 focus-visible:ring-brand"
              />
              <ul className="divide-y divide-line overflow-hidden rounded-[16px] border border-line bg-card">
                {filteredEntries.map((entry) => (
                  <li key={entry.canonical} className="px-4 py-3">
                    <div className="text-[15px] font-semibold text-ink">{entry.canonical}</div>
                    {entry.aliases.length > 0 && (
                      <div className="mt-0.5 text-[13px] text-muted">
                        {entry.aliases.join(' · ')}
                      </div>
                    )}
                  </li>
                ))}
                {filteredEntries.length === 0 && (
                  <li className="px-4 py-8 text-center text-[15px] text-muted">没有匹配的词条</li>
                )}
              </ul>
            </div>
          </div>
        )}

        {activeTab === 'settings' && (
          <div className="space-y-3">
            <section className="rounded-[16px] border border-line bg-card p-4 space-y-3">
              <h2 className="text-[15px] font-semibold text-ink">取消手势</h2>
              <div role="radiogroup" aria-label="取消手势方案" className="grid grid-cols-2 gap-2">
                <button
                  type="button"
                  role="radio"
                  aria-checked={gestureScheme === 'separate_x'}
                  onClick={() => onGestureSchemeChange('separate_x')}
                  className={`min-h-[48px] rounded-[12px] border px-3 py-2 text-[14px] font-medium transition-colors ${
                    gestureScheme === 'separate_x'
                      ? 'border-brand bg-brand-soft text-brand-strong'
                      : 'border-line bg-surface text-ink-2'
                  }`}
                >
                  独立 × 取消
                </button>
                <button
                  type="button"
                  role="radio"
                  aria-checked={gestureScheme === 'swipe_up'}
                  onClick={() => onGestureSchemeChange('swipe_up')}
                  className={`min-h-[48px] rounded-[12px] border px-3 py-2 text-[14px] font-medium transition-colors ${
                    gestureScheme === 'swipe_up'
                      ? 'border-brand bg-brand-soft text-brand-strong'
                      : 'border-line bg-surface text-ink-2'
                  }`}
                >
                  上滑取消
                </button>
              </div>
            </section>

            <section className="divide-y divide-line overflow-hidden rounded-[16px] border border-line bg-card">
              <SettingToggleRow
                title="无障碍输入通道"
                checked={accessibilityReady}
                onToggle={onToggleAccessibility}
              />
              <SettingToggleRow
                title="DeepSeek 凭据"
                checked={hasKeystoreKey}
                onToggle={onToggleKeystoreKey}
              />
              <SettingToggleRow
                title="离线模式"
                checked={isOffline}
                onToggle={onToggleOffline}
              />
            </section>
          </div>
        )}
      </div>

      {/* 悬浮球与录音胶囊（仅此层使用玻璃材质） */}
      <FloatingOverlay
        phase={overlayPhase}
        gestureScheme={gestureScheme}
        keyboardVisible={keyboardVisible}
        mode={mode}
        fallbackText={fallbackText}
        fallbackReason={fallbackReason}
        toastText={toastText}
        onStart={onStartDictation}
        onDone={onDoneDictation}
        onCancel={onCancelDictation}
        onCopyFallback={() => {
          if (fallbackText) onCopyText(fallbackText, '已复制')
          onDismissFallback()
        }}
        onDismissFallback={onDismissFallback}
      />

      {/* 固定底栏：听写 / 词典 / 设置 */}
      <nav
        aria-label="移动端主导航"
        className={`z-20 grid h-[58px] shrink-0 grid-cols-3 border-t border-line bg-card px-2 ${
          isCompactViewport ? 'fixed inset-x-0 bottom-0' : 'relative'
        }`}
      >
        {TABS.map((tab) => {
          const active = activeTab === tab.id
          return (
            <button
              key={tab.id}
              type="button"
              aria-current={active ? 'page' : undefined}
              onClick={() => onTabChange(tab.id)}
              className={`flex min-h-[48px] flex-col items-center justify-center gap-0.5 rounded-[12px] transition-colors ${
                active ? 'font-semibold text-brand' : 'text-muted hover:text-ink'
              }`}
            >
              <HugeiconsIcon icon={tab.icon} size={20} />
              <span className="text-[13px] leading-none whitespace-nowrap">{tab.label}</span>
            </button>
          )
        })}
      </nav>
    </div>
  )
}

function SettingToggleRow({
  title,
  checked,
  onToggle,
}: {
  title: string
  checked: boolean
  onToggle: () => void
}) {
  return (
    <div className="flex min-h-[58px] items-center justify-between gap-3 px-4 py-3">
      <div className="min-w-0 text-[15px] font-medium text-ink">{title}</div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={title}
        onClick={onToggle}
        className={`relative inline-flex h-7 w-12 shrink-0 items-center rounded-full transition-colors ${
          checked ? 'bg-brand' : 'bg-line-strong'
        }`}
      >
        <span
          className={`inline-block size-5 rounded-full bg-white shadow transition-transform ${
            checked ? 'translate-x-6' : 'translate-x-1'
          }`}
        />
      </button>
    </div>
  )
}

