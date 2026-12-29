import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { CheckmarkCircle02Icon } from '@hugeicons/core-free-icons'
import { isTauri } from '@/lib/config'
import catalog from '../../../scripts/models.json'
import { ActionButton, Row, Tag } from './ui'

type Id = keyof typeof catalog
type Source = 'huggingface' | 'modelscope'

interface Status {
  backend?: string
  weight: 'missing' | 'invalid' | 'different' | 'installed'
  path: string
  target: string
  managed: boolean
  blocked: boolean
  missingEngine: string[]
  job: { active: boolean; cancelling: boolean; received: number; source: Source | null; error: string | null }
}

const gb = (bytes: number) => (bytes / 1_000_000_000).toFixed(2) + ' GB'

interface ModelSnapshot {
  status?: Status
  error: string
  busy: boolean
  installing: boolean
  message: string
}

// 模块级共享状态：展开/收起卡片或切页时不重复触发校验，下载进度实时同步。
let snap: ModelSnapshot = { error: '', busy: false, installing: false, message: '' }
const subs = new Set<(s: ModelSnapshot) => void>()
let pollTimer: ReturnType<typeof setTimeout> | undefined
let inflight = false
let seq = 0

function emit(patch: Partial<ModelSnapshot>) {
  snap = { ...snap, ...patch }
  subs.forEach((fn) => fn(snap))
}

async function readStatus(force: boolean) {
  if (!isTauri()) return
  clearTimeout(pollTimer)
  const my = ++seq
  inflight = true
  try {
    const next = await invoke<Status>('model_status', { id: 'asr' satisfies Id, force })
    if (my !== seq) return
    emit({ status: next, error: '', busy: false })
    if (next.job.active || (!next.backend && (next.weight === 'installed' || next.weight === 'different') && seq < 90)) {
      pollTimer = setTimeout(() => { void readStatus(false) }, next.job.active ? 400 : 1100)
    }
  } catch (e) {
    if (my === seq) emit({ error: String(e), busy: false })
  } finally {
    if (my === seq) inflight = false
  }
}

export function useAsrModel() {
  const [state, setState] = useState<ModelSnapshot>(snap)

  useEffect(() => {
    subs.add(setState)
    setState(snap)
    if (isTauri() && !snap.status && !inflight) {
      void readStatus(false)
    }
    return () => { subs.delete(setState) }
  }, [])

  const check = () => {
    emit({ busy: true, message: '' })
    void readStatus(true)
  }

  const cancel = async () => {
    emit({ busy: true })
    try {
      await invoke('cancel_model_download', { id: 'asr' satisfies Id })
      void readStatus(false)
    } catch (e) {
      emit({ error: String(e), busy: false })
    }
  }

  const setup = async () => {
    emit({ message: '', error: '', installing: true, busy: true })
    try {
      const current = snap.status
      const needEngine = !current || current.missingEngine.length > 0
      const ready = current?.weight === 'installed' || current?.weight === 'different'
      if (needEngine) {
        await invoke('install_engine')
      }
      if (!ready && !current?.blocked) {
        await invoke('download_model', { id: 'asr' satisfies Id, source: 'huggingface' satisfies Source })
      }
      emit({ installing: false })
      await readStatus(false)
    } catch (e) {
      emit({ message: String(e), installing: false, busy: false })
    }
  }

  return { ...state, check, cancel, setup }
}

/** 识别模型行：已就绪显示 Cohere Transcribe 2.0 + 绿色勾勾；未下载时点「下载」自动安装引擎与模型。 */
export function ModelRow({ label, help }: { label: string; help?: string }) {
  const { status, error, busy, installing, message, check, cancel, setup } = useAsrModel()
  const job = status?.job
  const missingEngine = Boolean(status?.missingEngine.length)
  const ready = status?.weight === 'installed' || status?.weight === 'different'
  const installed = Boolean(status && ready && !missingEngine)
  const disabled = busy || installing
  const issue = error || message || job?.error || (status?.blocked ? '同名模型校验失败，已保留原件' : '')

  return (
    <>
      <Row label={label} help={help}>
        {installing ? (
          <Tag>正在安装引擎…</Tag>
        ) : job?.active ? (
          <>
            <span className="text-meta text-ink-2 tabular-nums">
              {gb(job.received)} / {gb(catalog.asr.bytes)}
            </span>
            <ActionButton disabled={busy || job.cancelling} onClick={() => void cancel()}>
              取消
            </ActionButton>
          </>
        ) : installed ? (
          <>
            <span className="text-body text-ink-2">{catalog.asr.name}{status?.backend?.startsWith('vulkan') ? ' · Vulkan 加速' : status?.backend?.startsWith('cpu') ? ' · CPU 模式' : ''}</span>
            <span className="inline-flex items-center text-brand-strong" title="已下载" aria-label="已下载">
              <HugeiconsIcon icon={CheckmarkCircle02Icon} size={18} />
            </span>
          </>
        ) : status?.blocked && !missingEngine ? (
          <>
            <Tag tone="amber">模型异常</Tag>
            <ActionButton disabled={disabled} onClick={check}>
              重新检查
            </ActionButton>
          </>
        ) : !isTauri() ? (
          <span className="text-body text-ink-2">{catalog.asr.name}</span>
        ) : !status && !error ? (
          <>
            <span className="text-body text-ink-2">{catalog.asr.name}</span>
            <span className="text-meta text-muted">检查中…</span>
          </>
        ) : (
          <>
            <span className="text-body text-ink-2">{catalog.asr.name}</span>
            <ActionButton tone="primary" disabled={disabled} onClick={() => void setup()}>
              下载
            </ActionButton>
          </>
        )}
      </Row>
      {issue && <p role="alert" className="pb-2 text-hint text-danger break-words">{issue}</p>}
    </>
  )
}
