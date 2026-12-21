import { useEffect, useRef, useState } from 'react'
import { useResolvedTheme, useTheme } from '../lib/theme'
import { useDesktopSync } from '../lib/desktopSync'
import type { AliasEntry } from '../lib/alias'
import {
  applyCommitAtSelection,
  evaluateCommitGuard,
  TARGET_APP_PRESETS,
  type CommitDecision,
  type FocusAnchor,
  type TargetAppId,
} from './engine/commitGuard'
import {
  runMobileFaithfulPipeline,
  runMobilePolishSimulation,
  type EffectiveDictionarySnapshot,
} from './engine/textPipeline'
import {
  buildInitialEffectiveDictionary,
  INITIAL_MOBILE_HISTORY,
  PHASE1_FAKE_SAMPLES,
  type MobileHistoryEntry,
} from './data/mobileFixtures'
import { MobileClientView, type MobileTab } from './components/MobileClientView'
import { SafeCommitSandbox, type FaultPresetId } from './components/SafeCommitSandbox'
import { SyncContractLab } from './components/SyncContractLab'
import { DeviceChecklistView } from './components/DeviceChecklistView'
import type { CancelGestureScheme, OverlayPhase } from './components/FloatingOverlay'

export type WorkbenchSection = 'sandbox' | 'sync' | 'checklist'

function useIsDesktopLayout(): boolean {
  const [isDesktop, setIsDesktop] = useState(() =>
    typeof window !== 'undefined' ? window.matchMedia('(min-width: 1024px)').matches : true,
  )
  useEffect(() => {
    const mq = window.matchMedia('(min-width: 1024px)')
    const onChange = () => setIsDesktop(mq.matches)
    onChange()
    mq.addEventListener('change', onChange)
    return () => mq.removeEventListener('change', onChange)
  }, [])
  return isDesktop
}

interface MobileWorkbenchProps {
  onSwitchToDesktop: () => void
}

export function MobileWorkbench({ onSwitchToDesktop }: MobileWorkbenchProps) {
  const [, setTheme] = useTheme()
  const resolvedTheme = useResolvedTheme()
  const isDesktop = useIsDesktopLayout()

  // 桌面端右栏模块切换；移动端默认全屏展示 Android 客户端，可按需切进安全沙盒
  const [section, setSection] = useState<WorkbenchSection>('sandbox')
  const [mobileShowSandbox, setMobileShowSandbox] = useState(false)
  const [mobileTab, setMobileTab] = useState<MobileTab>('dictation')

  // 移动端设置与安全状态
  const [mode, setMode] = useState<'faithful' | 'deep'>('faithful')
  const [gestureScheme, setGestureScheme] = useState<CancelGestureScheme>('separate_x')
  const [hasKeystoreKey, setHasKeystoreKey] = useState(false)
  const [isOffline, setIsOffline] = useState(true)
  const [accessibilityReady, setAccessibilityReady] = useState(true)

  // 目标应用沙盒状态
  const [targetAppId, setTargetAppId] = useState<TargetAppId>('wechat')
  const [targetTexts, setTargetTexts] = useState<Record<TargetAppId, string>>(() =>
    Object.fromEntries(TARGET_APP_PRESETS.map((p) => [p.id, p.initialText])) as Record<TargetAppId, string>,
  )
  const [selection, setSelection] = useState<{ start: number; end: number }>({
    start: TARGET_APP_PRESETS[0].initialText.length,
    end: TARGET_APP_PRESETS[0].initialText.length,
  })
  const [keyboardVisible, setKeyboardVisible] = useState(true)
  const [faultPreset, setFaultPreset] = useState<FaultPresetId>('normal')
  const [sampleId, setSampleId] = useState<string>(PHASE1_FAKE_SAMPLES[0].id)
  const [clipboardContent, setClipboardContent] = useState('')

  // 悬浮球与录音会话状态
  const [overlayPhase, setOverlayPhase] = useState<OverlayPhase>('idle')
  const [fallbackState, setFallbackState] = useState<{ text: string; reason: string } | null>(null)
  const [toastText, setToastText] = useState('')
  const [lastDecision, setLastDecision] = useState<CommitDecision | null>(null)
  const [lastPipelineSummary, setLastPipelineSummary] = useState<{
    modeNote: string
    hits: string[]
    overlapsTrimmed: number
  } | null>(null)

  const desktopSync = useDesktopSync()
  const [history, setHistory] = useState<MobileHistoryEntry[]>(INITIAL_MOBILE_HISTORY)
  const [dictionary, setDictionary] = useState<EffectiveDictionarySnapshot>(() => buildInitialEffectiveDictionary())

  useEffect(() => {
    const pub = desktopSync.publishedDict
    if (pub.entries.length > 0 && pub.version > dictionary.version) {
      setDictionary({
        version: pub.version,
        updatedAt: pub.updatedAtLabel,
        sourceLabel: '桌面端自动加密下发（手机只读消费）',
        entries: pub.entries,
      })
    }
  }, [desktopSync.publishedDict, dictionary.version])

  const sessionStartAnchorRef = useRef<FocusAnchor | null>(null)
  const sessionIdRef = useRef(0)
  const toastTimerRef = useRef<number | null>(null)
  const workTimerRef = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current)
      if (workTimerRef.current) window.clearTimeout(workTimerRef.current)
    }
  }, [])

  const showToast = (msg: string) => {
    setToastText(msg)
    setOverlayPhase('toast')
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current)
    toastTimerRef.current = window.setTimeout(() => {
      setOverlayPhase((cur) => (cur === 'toast' ? 'idle' : cur))
    }, 2200)
  }

  const activePreset = TARGET_APP_PRESETS.find((p) => p.id === targetAppId) ?? TARGET_APP_PRESETS[0]
  const currentTargetText = targetTexts[targetAppId] ?? ''

  const buildAnchor = (phase: 'start' | 'stop' | 'preCommit'): FocusAnchor | null => {
    if (faultPreset === 'focus_lost' && phase !== 'start') {
      return null
    }
    const switchedApp = faultPreset === 'switch_chat' && phase !== 'start'
    const app = switchedApp ? TARGET_APP_PRESETS[1] : activePreset
    const isSensitive = app.isSensitive || faultPreset === 'sensitive_field'
    const movedSelection =
      faultPreset === 'selection_moved' && phase === 'preCommit'
        ? { start: 0, end: Math.min(2, currentTargetText.length) }
        : selection

    return {
      windowId: app.windowId,
      packageName: app.packageName,
      appLabel: app.name,
      nodeKey: app.nodeKey,
      selectionStart: movedSelection.start,
      selectionEnd: movedSelection.end,
      isEditable: true,
      isPasswordOrSensitive: isSensitive,
      hasImeComposing: faultPreset === 'xiaobu_composing' && phase !== 'start',
      imeConnectionAvailable: accessibilityReady && faultPreset !== 'revoked_accessibility',
    }
  }

  const handleSelectTargetApp = (id: TargetAppId) => {
    setTargetAppId(id)
    const nextText = targetTexts[id] ?? ''
    setSelection({ start: nextText.length, end: nextText.length })
    if (id === 'password') {
      setFaultPreset('sensitive_field')
    } else if (faultPreset === 'sensitive_field') {
      setFaultPreset('normal')
    }
  }

  const handleSelectFaultPreset = (id: FaultPresetId) => {
    setFaultPreset(id)
    if (id === 'sensitive_field') {
      setTargetAppId('password')
      setSelection({ start: (targetTexts.password ?? '').length, end: (targetTexts.password ?? '').length })
    } else if (targetAppId === 'password') {
      setTargetAppId('wechat')
      setSelection({ start: (targetTexts.wechat ?? '').length, end: (targetTexts.wechat ?? '').length })
    }
    if (id === 'xiaobu_composing') {
      setKeyboardVisible(true)
    }
  }

  const handleStartDictation = () => {
    if (workTimerRef.current) window.clearTimeout(workTimerRef.current)
    sessionIdRef.current += 1
    sessionStartAnchorRef.current = buildAnchor('start')
    setFallbackState(null)
    setOverlayPhase('listening')
  }

  const handleCancelDictation = () => {
    if (workTimerRef.current) window.clearTimeout(workTimerRef.current)
    const sessionId = `mob-${sessionIdRef.current}`
    const start = sessionStartAnchorRef.current
    const decision = evaluateCommitGuard({
      sessionId,
      text: '',
      cancelled: true,
      hasValidPcm: true,
      start,
      stop: buildAnchor('stop'),
      preCommit: buildAnchor('preCommit'),
    })
    setLastDecision(decision)
    setOverlayPhase('idle')
    showToast('已取消本次录音')
  }

  const handleDoneDictation = () => {
    const sessionId = `mob-${sessionIdRef.current}`
    const startAnchor = sessionStartAnchorRef.current
    const stopAnchor = buildAnchor('stop')
    setOverlayPhase('working')

    workTimerRef.current = window.setTimeout(() => {
      const sample = PHASE1_FAKE_SAMPLES.find((s) => s.id === sampleId) ?? PHASE1_FAKE_SAMPLES[0]
      const faithful = runMobileFaithfulPipeline(sample.chunks, dictionary.entries)
      const polished = runMobilePolishSimulation({
        faithfulText: faithful.text,
        mode,
        hasKeystoreApiKey: hasKeystoreKey,
        isOffline,
      })
      const preCommitAnchor = buildAnchor('preCommit')
      const hasValidPcm = faultPreset !== 'pcm_muted'

      const decision = evaluateCommitGuard({
        sessionId,
        text: polished.finalText,
        cancelled: false,
        hasValidPcm,
        start: startAnchor,
        stop: stopAnchor,
        preCommit: preCommitAnchor,
      })

      setLastDecision(decision)
      setLastPipelineSummary({
        modeNote: polished.note,
        hits: faithful.hits,
        overlapsTrimmed: faithful.overlapsTrimmed,
      })

      if (decision.kind === 'allow_once') {
        const applied = applyCommitAtSelection(
          currentTargetText,
          selection.start,
          selection.end,
          decision.text,
        )
        setTargetTexts((prev) => ({ ...prev, [targetAppId]: applied.nextText }))
        setSelection({ start: applied.nextCursor, end: applied.nextCursor })
        setHistory((prev) => [
          {
            id: `hist-${Date.now()}`,
            text: decision.text,
            timeLabel: '刚刚',
            mode: polished.usedPolish ? 'deep' : 'faithful',
            source: 'local',
            targetApp: activePreset.name,
            delivery: 'committed_once',
          },
          ...prev,
        ])
        const fallbackBrief =
          mode === 'deep' && !polished.usedPolish
            ? isOffline
              ? ' · 离线，已用忠实稿'
              : ' · 未配置 Key，已用忠实稿'
            : ''
        showToast(`已写入「${activePreset.name}」${fallbackBrief}`)
      } else if (decision.kind === 'fallback_manual_copy') {
        setFallbackState({ text: decision.text, reason: decision.message })
        setOverlayPhase('fallback_card')
        setHistory((prev) => [
          {
            id: `hist-${Date.now()}`,
            text: decision.text,
            timeLabel: '刚刚',
            mode: polished.usedPolish ? 'deep' : 'faithful',
            source: 'local',
            targetApp: activePreset.name,
            delivery: 'manual_copy_fallback',
            guardNote: decision.message,
          },
          ...prev,
        ])
      } else {
        setOverlayPhase('idle')
        showToast(decision.message)
      }
    }, 240)
  }

  const handleManualCopy = (text: string, label = '已手动复制到剪贴板') => {
    setClipboardContent(text)
    if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(text).catch(() => {})
    }
    showToast(label)
  }

  const handleDeleteHistory = (id: string) => {
    setHistory((prev) => prev.filter((item) => item.id !== id))
    showToast(isOffline ? '已删除（联网后同步墓碑）' : '已删除并同步墓碑')
  }

  const handlePublishDictionary = (version: number, entries: AliasEntry[]) => {
    setDictionary({
      version,
      updatedAt: '刚刚同步',
      sourceLabel: '电脑端 E2EE 下发（手机只读消费）',
      entries,
    })
  }

  return (
    <div className="flex h-[100dvh] flex-col overflow-y-auto overflow-x-hidden bg-canvas text-ink">
      {/* 桌面端顶栏：严格遵守 3 区单行契约（Brand | 4 项单行导航 | 1 项主操作） */}
      <header className="sticky top-0 z-40 hidden h-[64px] items-center justify-between gap-8 border-b border-line bg-card/92 px-6 backdrop-blur-md lg:flex">
        <a
          href="#mobile"
          onClick={(e) => {
            e.preventDefault()
            setSection('sandbox')
          }}
          className="flex items-center gap-2.5 text-[17px] font-semibold tracking-tight text-ink whitespace-nowrap shrink-0"
        >
          <img src="/valley-icon.svg" alt="" className="size-7 select-none" draggable={false} />
          <span>山谷 Valley</span>
        </a>

        <nav aria-label="移动端工作台导航" className="flex items-center gap-7 text-[15px] font-medium text-ink-2">
          <button
            type="button"
            onClick={() => setSection('sandbox')}
            className={`relative py-1 transition-colors whitespace-nowrap shrink-0 ${
              section === 'sandbox' ? 'font-semibold text-ink' : 'hover:text-ink'
            }`}
          >
            安全上屏
            {section === 'sandbox' && <span className="absolute inset-x-0 -bottom-[19px] h-[2px] bg-brand" />}
          </button>
          <button
            type="button"
            onClick={() => setSection('sync')}
            className={`relative py-1 transition-colors whitespace-nowrap shrink-0 ${
              section === 'sync' ? 'font-semibold text-ink' : 'hover:text-ink'
            }`}
          >
            同步契约
            {section === 'sync' && <span className="absolute inset-x-0 -bottom-[19px] h-[2px] bg-brand" />}
          </button>
          <button
            type="button"
            onClick={() => setSection('checklist')}
            className={`relative py-1 transition-colors whitespace-nowrap shrink-0 ${
              section === 'checklist' ? 'font-semibold text-ink' : 'hover:text-ink'
            }`}
          >
            Find X9 清单
            {section === 'checklist' && <span className="absolute inset-x-0 -bottom-[19px] h-[2px] bg-brand" />}
          </button>
          <button
            type="button"
            onClick={onSwitchToDesktop}
            className="py-1 text-muted transition-colors hover:text-ink whitespace-nowrap shrink-0"
          >
            Windows 桌面端
          </button>
        </nav>

        <div className="flex items-center shrink-0">
          <button
            type="button"
            onClick={() => setTheme(resolvedTheme === 'dark' ? 'light' : 'dark')}
            className="min-h-[40px] rounded-[11px] border border-line-strong bg-surface px-4 text-[14px] font-medium text-ink transition-colors hover:bg-inset whitespace-nowrap shrink-0"
          >
            {resolvedTheme === 'dark' ? '切浅色外观' : '切深色外观'}
          </button>
        </div>
      </header>

      {/* 桌面端 1440px 双栏完整工作台 vs 移动端 390px 满屏原生体验（按断点单分支挂载，避免隐藏副本导致重复 ID） */}
      {isDesktop ? (
        <main className="flex-1">
          <div className="mx-auto grid max-w-[1380px] grid-cols-[400px_minmax(0,1fr)] items-start gap-6 px-6 py-6">
            {/* 左栏：山谷 Android 客户端实时原型 */}
            <div className="sticky top-[88px]">
              <MobileClientView
                activeTab={mobileTab}
                onTabChange={setMobileTab}
                mode={mode}
                onModeChange={setMode}
                gestureScheme={gestureScheme}
                onGestureSchemeChange={setGestureScheme}
                hasKeystoreKey={hasKeystoreKey}
                onToggleKeystoreKey={() => setHasKeystoreKey((v) => !v)}
                isOffline={isOffline}
                onToggleOffline={() => setIsOffline((v) => !v)}
                accessibilityReady={accessibilityReady}
                onToggleAccessibility={() => setAccessibilityReady((v) => !v)}
                keyboardVisible={keyboardVisible}
                overlayPhase={overlayPhase}
                fallbackText={fallbackState?.text}
                fallbackReason={fallbackState?.reason}
                toastText={toastText}
                history={history}
                dictionary={dictionary}
                onStartDictation={handleStartDictation}
                onDoneDictation={handleDoneDictation}
                onCancelDictation={handleCancelDictation}
                onCopyText={handleManualCopy}
                onDeleteHistory={handleDeleteHistory}
                onDismissFallback={() => {
                  setFallbackState(null)
                  setOverlayPhase('idle')
                }}
              />
            </div>

            {/* 右栏：安全上屏沙盒 / E2EE 同步契约 / Find X9 实机清单 */}
            <div className="min-w-0">
              {section === 'sandbox' && (
                <SafeCommitSandbox
                  targetAppId={targetAppId}
                  onSelectTargetApp={handleSelectTargetApp}
                  targetText={currentTargetText}
                  onTargetTextChange={(val, start, end) => {
                    setTargetTexts((prev) => ({ ...prev, [targetAppId]: val }))
                    setSelection({ start, end })
                  }}
                  selection={selection}
                  onSelectionChange={(start, end) => setSelection({ start, end })}
                  keyboardVisible={keyboardVisible}
                  onToggleKeyboard={() => setKeyboardVisible((v) => !v)}
                  faultPreset={faultPreset}
                  onSelectFaultPreset={handleSelectFaultPreset}
                  sampleId={sampleId}
                  onSelectSample={setSampleId}
                  clipboardContent={clipboardContent}
                  lastDecision={lastDecision}
                  lastPipelineSummary={lastPipelineSummary}
                  overlayPhase={overlayPhase}
                  onStartDictation={handleStartDictation}
                  onDoneDictation={handleDoneDictation}
                  onCancelDictation={handleCancelDictation}
                  onResetTargetText={() => {
                    const initial = activePreset.initialText
                    setTargetTexts((prev) => ({ ...prev, [targetAppId]: initial }))
                    setSelection({ start: initial.length, end: initial.length })
                  }}
                />
              )}
              {section === 'sync' && (
                <SyncContractLab onPublishDictionaryToMobile={handlePublishDictionary} />
              )}
              {section === 'checklist' && <DeviceChecklistView />}
            </div>
          </div>
        </main>
      ) : (
        <main className="flex-1">
          {!mobileShowSandbox ? (
            <MobileClientView
              isCompactViewport
              activeTab={mobileTab}
              onTabChange={setMobileTab}
              mode={mode}
              onModeChange={setMode}
              gestureScheme={gestureScheme}
              onGestureSchemeChange={setGestureScheme}
              hasKeystoreKey={hasKeystoreKey}
              onToggleKeystoreKey={() => setHasKeystoreKey((v) => !v)}
              isOffline={isOffline}
              onToggleOffline={() => setIsOffline((v) => !v)}
              accessibilityReady={accessibilityReady}
              onToggleAccessibility={() => setAccessibilityReady((v) => !v)}
              keyboardVisible={false}
              overlayPhase={overlayPhase}
              fallbackText={fallbackState?.text}
              fallbackReason={fallbackState?.reason}
              toastText={toastText}
              history={history}
              dictionary={dictionary}
              onStartDictation={handleStartDictation}
              onDoneDictation={handleDoneDictation}
              onCancelDictation={handleCancelDictation}
              onCopyText={handleManualCopy}
              onDeleteHistory={handleDeleteHistory}
              onDismissFallback={() => {
                setFallbackState(null)
                setOverlayPhase('idle')
              }}
              onOpenMobileSandbox={() => setMobileShowSandbox(true)}
            />
          ) : (
            <div className="min-h-[100dvh] bg-canvas px-4 pt-3 pb-10">
              <div className="mb-3 flex items-center justify-between gap-2">
                <button
                  type="button"
                  onClick={() => setMobileShowSandbox(false)}
                  className="min-h-[44px] rounded-[12px] border border-line bg-card px-3.5 text-[14px] font-medium text-ink"
                >
                  返回移动端主界面
                </button>
                <button
                  type="button"
                  onClick={() => setTheme(resolvedTheme === 'dark' ? 'light' : 'dark')}
                  className="min-h-[44px] rounded-[12px] border border-line bg-card px-3.5 text-[14px] font-medium text-ink-2"
                >
                  {resolvedTheme === 'dark' ? '浅色' : '深色'}
                </button>
              </div>
              <SafeCommitSandbox
                targetAppId={targetAppId}
                onSelectTargetApp={handleSelectTargetApp}
                targetText={currentTargetText}
                onTargetTextChange={(val, start, end) => {
                  setTargetTexts((prev) => ({ ...prev, [targetAppId]: val }))
                  setSelection({ start, end })
                }}
                selection={selection}
                onSelectionChange={(start, end) => setSelection({ start, end })}
                keyboardVisible={keyboardVisible}
                onToggleKeyboard={() => setKeyboardVisible((v) => !v)}
                faultPreset={faultPreset}
                onSelectFaultPreset={handleSelectFaultPreset}
                sampleId={sampleId}
                onSelectSample={setSampleId}
                clipboardContent={clipboardContent}
                lastDecision={lastDecision}
                lastPipelineSummary={lastPipelineSummary}
                overlayPhase={overlayPhase}
                onStartDictation={handleStartDictation}
                onDoneDictation={handleDoneDictation}
                onCancelDictation={handleCancelDictation}
                onResetTargetText={() => {
                  const initial = activePreset.initialText
                  setTargetTexts((prev) => ({ ...prev, [targetAppId]: initial }))
                  setSelection({ start: initial.length, end: initial.length })
                }}
              />
            </div>
          )}
        </main>
      )}
    </div>
  )
}
