import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, KeyboardIcon, Mic01Icon, Shield01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import {
  TARGET_APP_PRESETS,
  type CommitDecision,
  type TargetAppId,
} from '../engine/commitGuard'
import { PHASE1_FAKE_SAMPLES } from '../data/mobileFixtures'
import type { OverlayPhase } from './FloatingOverlay'

export type FaultPresetId =
  | 'normal'
  | 'xiaobu_composing'
  | 'switch_chat'
  | 'focus_lost'
  | 'selection_moved'
  | 'sensitive_field'
  | 'revoked_accessibility'
  | 'pcm_muted'

export const FAULT_PRESETS: Array<{ id: FaultPresetId; label: string; shortNote: string }> = [
  { id: 'normal', label: '正常同框写入', shortNote: '三阶段锚点一致' },
  { id: 'xiaobu_composing', label: '小布有候选词', shortNote: '组词中降级' },
  { id: 'switch_chat', label: '录音中切聊天', shortNote: '窗口变更拦截' },
  { id: 'focus_lost', label: '焦点丢失 / 锁屏', shortNote: '无焦点降级' },
  { id: 'selection_moved', label: '选区发生变化', shortNote: '光标移动拦截' },
  { id: 'sensitive_field', label: '敏感密码框', shortNote: '禁用自动上屏' },
  { id: 'revoked_accessibility', label: '撤销无障碍权限', shortNote: 'IME 通道断开' },
  { id: 'pcm_muted', label: 'ColorOS 静音(零PCM)', shortNote: '无有效波形中止' },
]

interface SafeCommitSandboxProps {
  targetAppId: TargetAppId
  onSelectTargetApp: (id: TargetAppId) => void
  targetText: string
  onTargetTextChange: (value: string, selStart: number, selEnd: number) => void
  selection: { start: number; end: number }
  onSelectionChange: (start: number, end: number) => void
  keyboardVisible: boolean
  onToggleKeyboard: () => void
  faultPreset: FaultPresetId
  onSelectFaultPreset: (id: FaultPresetId) => void
  sampleId: string
  onSelectSample: (id: string) => void
  clipboardContent: string
  lastDecision: CommitDecision | null
  lastPipelineSummary: {
    modeNote: string
    hits: string[]
    overlapsTrimmed: number
  } | null
  overlayPhase: OverlayPhase
  onStartDictation: () => void
  onDoneDictation: () => void
  onCancelDictation: () => void
  onResetTargetText: () => void
}

export function SafeCommitSandbox({
  targetAppId,
  onSelectTargetApp,
  targetText,
  onTargetTextChange,
  selection,
  onSelectionChange,
  keyboardVisible,
  onToggleKeyboard,
  faultPreset,
  onSelectFaultPreset,
  sampleId,
  onSelectSample,
  clipboardContent,
  lastDecision,
  lastPipelineSummary,
  overlayPhase,
  onStartDictation,
  onDoneDictation,
  onCancelDictation,
  onResetTargetText,
}: SafeCommitSandboxProps) {
  const activeApp = TARGET_APP_PRESETS.find((a) => a.id === targetAppId) ?? TARGET_APP_PRESETS[0]
  const activeSample = PHASE1_FAKE_SAMPLES.find((s) => s.id === sampleId) ?? PHASE1_FAKE_SAMPLES[0]
  const composingActive = faultPreset === 'xiaobu_composing'

  return (
    <div className="space-y-5">
      {/* 1. 目标应用输入框 */}
      <section className="rounded-[22px] border border-line bg-card p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-[19px] font-semibold tracking-tight text-ink">
            安全上屏沙盒
          </h1>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onToggleKeyboard}
              className={`inline-flex min-h-[40px] items-center gap-1.5 rounded-[12px] border px-3 text-[14px] font-medium transition-colors whitespace-nowrap ${
                keyboardVisible
                  ? 'border-brand bg-brand-soft text-brand-strong'
                  : 'border-line bg-surface text-ink-2 hover:text-ink'
              }`}
            >
              <HugeiconsIcon icon={KeyboardIcon} size={16} />
              <span>{keyboardVisible ? '小布键盘：展开' : '小布键盘：收起'}</span>
            </button>
            <button
              type="button"
              onClick={onResetTargetText}
              className="inline-flex min-h-[40px] items-center rounded-[12px] border border-line bg-surface px-3 text-[14px] font-medium text-ink-2 transition-colors hover:text-ink whitespace-nowrap"
            >
              重置
            </button>
          </div>
        </div>

        <div
          role="tablist"
          aria-label="目标应用切换"
          className="mt-4 flex flex-wrap gap-1.5 rounded-[14px] bg-inset p-1"
        >
          {TARGET_APP_PRESETS.map((app) => {
            const selected = app.id === targetAppId
            return (
              <button
                key={app.id}
                type="button"
                role="tab"
                aria-selected={selected}
                onClick={() => onSelectTargetApp(app.id)}
                className={`min-h-[40px] flex-1 rounded-[10px] px-3 text-[14px] font-medium transition-colors whitespace-nowrap ${
                  selected ? 'bg-card text-ink shadow-sm' : 'text-muted hover:text-ink'
                }`}
              >
                {app.name}
              </button>
            )
          })}
        </div>

        <div className="mt-4 rounded-[16px] border border-line-strong bg-surface p-4">
          <label htmlFor="target-app-input" className="sr-only">
            {activeApp.name}输入框
          </label>
          <textarea
            id="target-app-input"
            rows={3}
            value={targetText}
            placeholder={activeApp.placeholder}
            onChange={(e) =>
              onTargetTextChange(
                e.target.value,
                e.target.selectionStart ?? e.target.value.length,
                e.target.selectionEnd ?? e.target.value.length,
              )
            }
            onSelect={(e) => {
              const el = e.currentTarget
              onSelectionChange(el.selectionStart ?? 0, el.selectionEnd ?? 0)
            }}
            className={`w-full resize-none rounded-[12px] border border-line bg-card px-3.5 py-2.5 text-[15px] leading-[1.6] text-ink outline-none focus-visible:ring-2 focus-visible:ring-brand ${
              activeApp.isSensitive ? 'font-mono tracking-widest' : ''
            }`}
          />

          {keyboardVisible && (
            <div className="mt-3 flex items-center justify-between rounded-[12px] border border-line bg-inset px-3.5 py-2.5 text-[14px]">
              <span className="font-medium text-ink-2">小布输入法</span>
              <span className={composingActive ? 'font-medium text-danger' : 'text-muted'}>
                {composingActive ? '候选词激活（shangu）' : '空闲'}
              </span>
            </div>
          )}

          {clipboardContent && (
            <div className="mt-2.5 text-[14px] text-muted">
              剪贴板：「{clipboardContent.slice(0, 28)}{clipboardContent.length > 28 ? '…' : ''}」
            </div>
          )}
        </div>

        <div className="mt-4 flex flex-wrap items-center gap-2.5">
          {overlayPhase === 'listening' ? (
            <>
              <button
                type="button"
                onClick={onDoneDictation}
                className="inline-flex min-h-[44px] items-center gap-2 rounded-[12px] bg-brand px-4 text-[14px] font-medium text-white transition-colors hover:bg-brand-strong whitespace-nowrap"
              >
                <HugeiconsIcon icon={Tick02Icon} size={17} />
                <span>完成并复核</span>
              </button>
              <button
                type="button"
                onClick={onCancelDictation}
                className="inline-flex min-h-[44px] items-center gap-1.5 rounded-[12px] border border-line-strong bg-surface px-4 text-[14px] font-medium text-ink-2 hover:text-ink whitespace-nowrap"
              >
                <HugeiconsIcon icon={Cancel01Icon} size={16} />
                <span>取消</span>
              </button>
            </>
          ) : (
            <button
              type="button"
              onClick={onStartDictation}
              disabled={overlayPhase === 'working'}
              className="inline-flex min-h-[44px] items-center gap-2 rounded-[12px] bg-brand px-4 text-[14px] font-medium text-white transition-colors hover:bg-brand-strong disabled:opacity-60 whitespace-nowrap"
            >
              <HugeiconsIcon icon={Mic01Icon} size={17} />
              <span>{overlayPhase === 'working' ? '复核中…' : '开始假文本试录'}</span>
            </button>
          )}
        </div>
      </section>

      {/* 2. 边界条件 + 样本 */}
      <div className="grid gap-5 xl:grid-cols-2">
        <section className="rounded-[22px] border border-line bg-card p-5">
          <h2 className="text-[16px] font-semibold text-ink">边界条件</h2>
          <div className="mt-3 grid grid-cols-2 gap-2">
            {FAULT_PRESETS.map((preset) => {
              const active = faultPreset === preset.id
              return (
                <button
                  key={preset.id}
                  type="button"
                  onClick={() => onSelectFaultPreset(preset.id)}
                  className={`flex min-h-[46px] items-center rounded-[12px] border px-3.5 py-2 text-left text-[14px] font-medium transition-colors ${
                    active
                      ? 'border-brand bg-brand-soft text-brand-strong'
                      : 'border-line bg-surface text-ink-2 hover:text-ink'
                  }`}
                >
                  {preset.label}
                </button>
              )
            })}
          </div>
        </section>

        <section className="rounded-[22px] border border-line bg-card p-5">
          <h2 className="text-[16px] font-semibold text-ink">假文本样本</h2>
          <div className="mt-3 space-y-2">
            {PHASE1_FAKE_SAMPLES.map((sample) => {
              const active = sample.id === activeSample.id
              return (
                <button
                  key={sample.id}
                  type="button"
                  onClick={() => onSelectSample(sample.id)}
                  className={`flex min-h-[48px] w-full items-center justify-between rounded-[12px] border px-3.5 py-2.5 text-left transition-colors ${
                    active
                      ? 'border-brand bg-brand-soft text-brand-strong'
                      : 'border-line bg-surface text-ink hover:border-line-strong'
                  }`}
                >
                  <span className="text-[14px] font-medium">{sample.label}</span>
                  <span className="text-[14px] text-muted tabular-nums">{sample.chunks.length} 段</span>
                </button>
              )
            })}
          </div>
        </section>
      </div>

      {/* 3. 三阶段复核结果 */}
      <section aria-label="三阶段安全复核结果" className="rounded-[22px] border border-line bg-card p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <HugeiconsIcon icon={Shield01Icon} size={18} className="text-brand" />
            <h2 className="text-[16px] font-semibold text-ink">安全复核结果</h2>
          </div>
          {lastDecision && (
            <span
              className={`text-[14px] font-semibold ${
                lastDecision.kind === 'allow_once' ? 'text-brand-strong' : 'text-danger'
              }`}
            >
              {lastDecision.kind === 'allow_once'
                ? '单次上屏通过'
                : lastDecision.kind === 'fallback_manual_copy'
                  ? '已降级手动复制'
                  : '已中止'}
            </span>
          )}
        </div>

        {!lastDecision ? (
          <p className="mt-3 text-[14px] text-muted">
            完成一次试录后显示复核结果
          </p>
        ) : (
          <div className="mt-3.5 space-y-3">
            <div className="grid gap-3 md:grid-cols-3">
              {lastDecision.checks.map((c) => (
                <div key={c.phase} className="flex items-center justify-between rounded-[14px] border border-line bg-surface px-4 py-3.5">
                  <span className="text-[14px] font-semibold text-ink">{c.label}</span>
                  <span className={`text-[14px] font-medium ${c.passed ? 'text-brand-strong' : 'text-danger'}`}>
                    {c.passed ? '通过' : '拦截'}
                  </span>
                </div>
              ))}
            </div>

            {lastPipelineSummary && lastPipelineSummary.hits.length > 0 && (
              <div className="rounded-[12px] bg-inset px-3.5 py-2.5 text-[14px] text-ink-2">
                词典命中：{lastPipelineSummary.hits.join('、')}
              </div>
            )}
          </div>
        )}
      </section>
    </div>
  )
}

