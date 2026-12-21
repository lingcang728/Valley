export type TargetAppId = 'wechat' | 'qq' | 'browser' | 'notes' | 'password'

export interface TargetAppPreset {
  id: TargetAppId
  name: string
  packageName: string
  windowId: number
  nodeKey: string
  placeholder: string
  initialText: string
  isSensitive: boolean
}

export const TARGET_APP_PRESETS: TargetAppPreset[] = [
  {
    id: 'wechat',
    name: '微信聊天',
    packageName: 'com.tencent.mm',
    windowId: 101,
    nodeKey: 'com.tencent.mm:id/b4a#EditText',
    placeholder: '微信消息输入区…',
    initialText: '下周排期：',
    isSensitive: false,
  },
  {
    id: 'qq',
    name: 'QQ 消息',
    packageName: 'com.tencent.mobileqq',
    windowId: 202,
    nodeKey: 'com.tencent.mobileqq:id/input#EditText',
    placeholder: 'QQ 聊天输入区…',
    initialText: '',
    isSensitive: false,
  },
  {
    id: 'browser',
    name: '浏览器表单',
    packageName: 'com.heytap.browser',
    windowId: 303,
    nodeKey: 'com.heytap.browser:id/web_input#EditText',
    placeholder: '网页评论或搜索框…',
    initialText: '',
    isSensitive: false,
  },
  {
    id: 'notes',
    name: '备忘录',
    packageName: 'com.coloros.note',
    windowId: 404,
    nodeKey: 'com.coloros.note:id/editor#EditText',
    placeholder: '新建备忘录正文…',
    initialText: '会议纪要：\n',
    isSensitive: false,
  },
  {
    id: 'password',
    name: '密码 / 支付框',
    packageName: 'com.eg.android.AlipayGphone',
    windowId: 505,
    nodeKey: 'com.eg.android.AlipayGphone:id/pwd#PasswordEditText',
    placeholder: '敏感输入区域（禁用自动上屏）',
    initialText: '',
    isSensitive: true,
  },
]

export interface FocusAnchor {
  windowId: number
  packageName: string
  appLabel: string
  nodeKey: string
  selectionStart: number
  selectionEnd: number
  isEditable: boolean
  isPasswordOrSensitive: boolean
  hasImeComposing: boolean
  imeConnectionAvailable: boolean
}

export type FallbackReason =
  | 'NO_FOCUS'
  | 'NOT_EDITABLE'
  | 'SENSITIVE_FIELD'
  | 'IME_COMPOSING'
  | 'IME_UNAVAILABLE'
  | 'WINDOW_CHANGED'
  | 'NODE_CHANGED'
  | 'SELECTION_CHANGED'
  | 'UNCERTAIN_STATE'

export type AbortReason = 'CANCELLED' | 'AUDIO_MUTED_OR_SILENT' | 'EMPTY_TEXT'

export interface CommitCheckPhase {
  phase: 'start' | 'stop' | 'preCommit'
  label: string
  passed: boolean
  detail: string
}

export type CommitDecision =
  | {
      kind: 'allow_once'
      text: string
      clipboardTouched: false
      usedLegacyFallback: false
      checks: CommitCheckPhase[]
    }
  | {
      kind: 'fallback_manual_copy'
      text: string
      reason: FallbackReason
      message: string
      clipboardTouched: false
      usedLegacyFallback: false
      checks: CommitCheckPhase[]
    }
  | {
      kind: 'abort'
      reason: AbortReason
      message: string
      clipboardTouched: false
      usedLegacyFallback: false
      checks: CommitCheckPhase[]
    }

export interface CommitGuardInput {
  sessionId: string
  text: string
  cancelled: boolean
  hasValidPcm: boolean
  start: FocusAnchor | null
  stop: FocusAnchor | null
  preCommit: FocusAnchor | null
}

function checkAnchorHealth(anchor: FocusAnchor | null): { reason: FallbackReason; message: string } | null {
  if (!anchor) return { reason: 'NO_FOCUS', message: '焦点已丢失或锁屏，已改为手动复制' }
  if (!anchor.isEditable) return { reason: 'NOT_EDITABLE', message: '当前控件不可编辑，已改为手动复制' }
  if (anchor.isPasswordOrSensitive) return { reason: 'SENSITIVE_FIELD', message: '密码/验证码/支付框禁用自动上屏' }
  if (anchor.hasImeComposing) return { reason: 'IME_COMPOSING', message: '小布输入法存在候选词，已改为手动复制' }
  if (!anchor.imeConnectionAvailable) return { reason: 'IME_UNAVAILABLE', message: '无障碍 IME 通道未就绪，已改为手动复制' }
  return null
}

function compareAnchors(a: FocusAnchor, b: FocusAnchor): { reason: FallbackReason; message: string } | null {
  if (a.windowId !== b.windowId || a.packageName !== b.packageName) {
    return { reason: 'WINDOW_CHANGED', message: '录音期间切换了应用或窗口，已改为手动复制' }
  }
  if (a.nodeKey !== b.nodeKey) {
    return { reason: 'NODE_CHANGED', message: '输入控件发生变化，已改为手动复制' }
  }
  if (a.selectionStart !== b.selectionStart || a.selectionEnd !== b.selectionEnd) {
    return { reason: 'SELECTION_CHANGED', message: '光标选区发生变化，已改为手动复制' }
  }
  return null
}

export function evaluateCommitGuard(input: CommitGuardInput): CommitDecision {
  const { text, cancelled, hasValidPcm, start, stop, preCommit } = input

  if (cancelled) {
    return {
      kind: 'abort',
      reason: 'CANCELLED',
      message: '已取消本次听写',
      clipboardTouched: false,
      usedLegacyFallback: false,
      checks: [
        { phase: 'start', label: '开始录音', passed: true, detail: '已启动会话' },
        { phase: 'stop', label: '停止录音', passed: false, detail: '用户取消' },
        { phase: 'preCommit', label: '交付前复核', passed: false, detail: '已中止上屏' },
      ],
    }
  }

  if (!hasValidPcm) {
    return {
      kind: 'abort',
      reason: 'AUDIO_MUTED_OR_SILENT',
      message: '未采到有效非静音声音，已安全中止',
      clipboardTouched: false,
      usedLegacyFallback: false,
      checks: [
        { phase: 'start', label: '开始录音', passed: Boolean(start), detail: '进入采样' },
        { phase: 'stop', label: '停止录音', passed: false, detail: '无有效 PCM 波形' },
        { phase: 'preCommit', label: '交付前复核', passed: false, detail: '中止上屏' },
      ],
    }
  }

  const trimmed = text.trim()
  if (!trimmed) {
    return {
      kind: 'abort',
      reason: 'EMPTY_TEXT',
      message: '未识别到有效文字',
      clipboardTouched: false,
      usedLegacyFallback: false,
      checks: [
        { phase: 'start', label: '开始录音', passed: Boolean(start), detail: '已采样' },
        { phase: 'stop', label: '停止录音', passed: Boolean(stop), detail: '转写为空' },
        { phase: 'preCommit', label: '交付前复核', passed: false, detail: '跳过上屏' },
      ],
    }
  }

  const startErr = checkAnchorHealth(start)
  const stopErr = checkAnchorHealth(stop) ?? (start && stop ? compareAnchors(start, stop) : null)
  const preErr =
    checkAnchorHealth(preCommit) ??
    (start && preCommit ? compareAnchors(start, preCommit) : null) ??
    (stop && preCommit ? compareAnchors(stop, preCommit) : null)

  const checks: CommitCheckPhase[] = [
    {
      phase: 'start',
      label: '开始录音',
      passed: !startErr,
      detail: startErr ? startErr.message : `${start?.appLabel ?? ''} 锚点已锁定`,
    },
    {
      phase: 'stop',
      label: '停止录音',
      passed: !stopErr,
      detail: stopErr ? stopErr.message : '窗口、控件与光标一致',
    },
    {
      phase: 'preCommit',
      label: '交付前复核',
      passed: !preErr,
      detail: preErr ? preErr.message : '允许单次 commitText',
    },
  ]

  const firstFailure = startErr ?? stopErr ?? preErr
  if (firstFailure) {
    return {
      kind: 'fallback_manual_copy',
      text: trimmed,
      reason: firstFailure.reason,
      message: firstFailure.message,
      clipboardTouched: false,
      usedLegacyFallback: false,
      checks,
    }
  }

  return {
    kind: 'allow_once',
    text: trimmed,
    clipboardTouched: false,
    usedLegacyFallback: false,
    checks,
  }
}

export function applyCommitAtSelection(
  currentText: string,
  selStart: number,
  selEnd: number,
  inserted: string,
): { nextText: string; nextCursor: number } {
  const safeStart = Math.max(0, Math.min(currentText.length, selStart))
  const safeEnd = Math.max(safeStart, Math.min(currentText.length, selEnd))
  const nextText = currentText.slice(0, safeStart) + inserted + currentText.slice(safeEnd)
  return {
    nextText,
    nextCursor: safeStart + inserted.length,
  }
}
