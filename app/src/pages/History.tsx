// 历史：单行工具栏 + 按日分组 Bento 卡片 + 顺滑流式无限滚动；双录对比实验室按需开启，日常首屏清爽纯粹。
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowDown01Icon,
  ArrowRight01Icon,
  ArrowUp01Icon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  FilterIcon,
  PauseIcon,
  PlayIcon,
  RefreshIcon,
  Search01Icon,
} from '@hugeicons/core-free-icons'
import { ModalDialog, SegmentTrack, type SegmentItem } from '@alightjs/react'
import { toast } from '@/components/Toast'
import { isTauri, POLISH_STYLE_LABEL, type PolishStyle } from '@/lib/config'
import { diffPair, learnCandidates, type DiffPart } from '@/lib/diff'
import { count, usageDetail, yuan, type ApiUsage } from '@/lib/usage'
import { Clips } from './Clips'
import { Phone } from './Phone'
import { ActionButton, Empty, Help, Tag, TextInput, useStored, type Tone } from './ui'

type VerdictTag = 'polish_drift' | 'guard_fallback' | 'asr_gap' | 'style_diff' | 'match'

interface Verdict {
  tag: VerdictTag
  label: string
  similarity: number
  ref_coverage: number
  issue: boolean
}

interface Entry {
  id: string
  source: 'valley' | 'phone' | 'typeless'
  kind: string
  started: number
  ms: number
  body: string
  raw: string
  draft: string
  meta_json: string
  other: string | null
  reference: string | null
  other_audio: boolean
  other_meta_json: string
  verdict: Verdict | null
}

interface Summary {
  total_pairs: number
  analyzed_pairs: number
  valley_only: number
  typeless_corpus: number
  polish_drift: number
  guard_fallback: number
  asr_gap: number
  style_diff: number
  matched: number
}

interface Page {
  items: Entry[]
  total: number
  summary: Summary
  warning: string | null
}

interface ChunkTrace {
  input: string
  model_out: string
  final_text: string
  used_fallback: boolean
  note: string
  guard_reasons: string[]
  screen_terms: string[]
  retried_plain: boolean
}

interface EntryMeta {
  app_rev?: string
  prompt_ver?: string
  focus_app?: string
  polish_style?: PolishStyle
  gain_db?: number
  esc_raw?: boolean
  total_ms?: number
  asr_ms?: number
  /** 用了云端识别时才有：为什么用、花了多久、松键后多久启动的。 */
  cloud?: { why: 'manual' | 'slow' | 'failed'; ms: number; after_ms: number }
  polish_ms?: number
  typeless_paste_ms?: number
  proc_ms?: number
  app_version?: string
  segments?: Array<{ kind?: string; start_s?: number; end_s?: number; asr_ms?: number; gain_db?: number; raw_asr?: string }>
  terms_hit?: string[]
  terms_candidates?: string[]
  screen_terms?: string[]
  polish_chunks?: ChunkTrace[]
  guard_reasons?: string[]
  deep_usage?: ApiUsage | null
}

type SourceFilter = 'valley' | 'desktop' | 'phone'
type HistoryFilter = SourceFilter | 'typeless' | 'pairs' | 'issues'

const SOURCE_FILTERS: SegmentItem<SourceFilter>[] = [
  { value: 'valley', label: '全部' },
  { value: 'desktop', label: '电脑' },
  { value: 'phone', label: '手机' },
]

const BATCH_SIZE = 24

const kinds: Record<string, string> = {
  faithful: '忠实听写',
  tidy: '本地整理（已停用）',
  deep: '整理',
  voice_transcript: '听写',
  voice_translation: '翻译',
  voice_command: '指令',
}

const verdictTone: Record<VerdictTag, Tone> = {
  polish_drift: 'red',
  guard_fallback: 'amber',
  asr_gap: 'amber',
  style_diff: 'blue',
  match: 'green',
}

const HISTORY_HELP = `#### 日常视角与双录实验室
默认只展示清爽的「山谷听写」按日时间流，向下滚动自动续载。打开右上角 **双录实验室** 可查看 Typeless 历史、归因统计、同步与诊断导出。

#### 数据与存储
山谷历史库只保存文字与诊断信息，不占音频空间（「保存听写历史」开关在「设置 → 系统与关于」）。有差异的记录可直接点 **收词** 入库。`

const dayKey = (ms: number) => {
  const d = new Date(ms)
  return `${d.getFullYear()}-${d.getMonth() + 1}-${d.getDate()}`
}
const dayLabel = (ms: number) => {
  const d = new Date(ms)
  const now = new Date()
  const diffDays = Math.floor(
    (new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() -
      new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime()) /
      86_400_000,
  )
  const base = d.toLocaleDateString('zh-CN', { year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric', month: 'long', day: 'numeric' })
  if (diffDays === 0) return `今天 · ${base}`
  if (diffDays === 1) return `昨天 · ${base}`
  return base
}
const clock = (ms: number) => new Date(ms).toLocaleTimeString('zh-CN', { hour12: false, hour: '2-digit', minute: '2-digit' })
const length = (ms: number) => Math.floor(ms / 60000) + ':' + String(Math.floor(ms / 1000) % 60).padStart(2, '0')
const sec = (ms: number) => `${(ms / 1000).toFixed(1)}s`
const validMs = (ms: number | undefined): number | null => (typeof ms === 'number' && ms > 0 && ms <= 120_000 ? ms : null)
const shortVer = (v: string | undefined) => (v ? v.replace(/^win_/i, '') : '')
const shortExe = (v: string | undefined) => (v ? v.replace(/\.exe$/i, '') : '')
const warn = (e: unknown) => { toast(String(e)) }
const copy = (text: string, msg = '已复制') => navigator.clipboard.writeText(text).then(() => { toast(msg) }).catch(warn)
const download = (id: string) => invoke<string>('history_download', { id }).then(path => { toast('已保存到 ' + path) }).catch(warn)

function parseMeta(raw: string): EntryMeta | null {
  if (!raw) return null
  try {
    return JSON.parse(raw) as EntryMeta
  } catch {
    return null
  }
}

function usePlayer() {
  const current = useRef<{ id: string; audio: HTMLAudioElement } | null>(null)
  const [playing, setPlaying] = useState('')
  const stop = useCallback(() => {
    const item = current.current
    current.current = null
    item?.audio.pause()
    if (item?.audio.src) URL.revokeObjectURL(item.audio.src)
    setPlaying('')
  }, [])
  useEffect(() => stop, [stop])
  const toggle = useCallback(async (id: string) => {
    const same = current.current?.id === id
    stop()
    if (same) return
    const audio = new Audio()
    current.current = { id, audio }
    setPlaying(id)
    try {
      const buf = await invoke<ArrayBuffer>('history_audio', { id })
      if (current.current?.audio !== audio) return
      audio.src = URL.createObjectURL(new Blob([buf], { type: 'audio/ogg' }))
      audio.onended = () => { if (current.current?.audio === audio) stop() }
      audio.onerror = () => { if (current.current?.audio === audio) { stop(); toast('播放失败，可下载原音') } }
      await audio.play()
    } catch (e) {
      if (current.current?.audio === audio) { stop(); warn(e) }
    }
  }, [stop])
  return { playing, stop, toggle }
}

function SummaryBar({ s }: { s: Summary }) {
  return (
    <div className="well flex flex-wrap items-center gap-x-5 gap-y-1.5 px-4 py-2 text-hint tabular-nums">
      <span className="text-muted">整理差异 <strong className="font-medium text-ink-2">{s.polish_drift}</strong></span>
      <span className="text-muted">护栏退回 <strong className="font-medium text-ink-2">{s.guard_fallback}</strong></span>
      <span className="text-muted">识别差异 <strong className="font-medium text-ink-2">{s.asr_gap}</strong></span>
      <span className="text-muted">风格差异 <strong className="font-medium text-ink-2">{s.style_diff}</strong></span>
      <span className="ml-auto text-meta text-muted">Typeless 库 {s.typeless_corpus.toLocaleString()}</span>
    </div>
  )
}

const stripSpacePunct = (s: string) => s.replace(/[\s，。！？、；：,.!?;:"'“”‘’（）()【】\[\]—…·-]+/g, '')

function DiffText({ parts, markClass }: { parts: DiffPart[]; markClass: string }) {
  return (
    <>
      {parts.map((p, i) =>
        p.changed ? (
          <mark key={i} className={`rounded px-0.5 text-inherit ${markClass}`}>
            {p.text}
          </mark>
        ) : (
          <span key={i}>{p.text}</span>
        ),
      )}
    </>
  )
}

function EntryRow({
  entry: e,
  expanded,
  confirmDelete,
  showLab,
  player,
  onToggleExpand,
  onAskDelete,
  onCancelDelete,
  onConfirmDelete,
  onOpenCollect,
}: {
  entry: Entry
  expanded: boolean
  confirmDelete: boolean
  showLab: boolean
  player: ReturnType<typeof usePlayer>
  onToggleExpand: () => void
  onAskDelete: () => void
  onCancelDelete: () => void
  onConfirmDelete: () => void
  onOpenCollect: (entry: Entry, origin: HTMLElement | null) => void
}) {
  const [valleyParts, refParts] = useMemo(() => {
    if (!showLab || !e.reference || !e.body) return [null, null] as const
    return diffPair(e.body, e.reference)
  }, [showLab, e.body, e.reference])

  const meta = useMemo(() => parseMeta(e.meta_json), [e.meta_json])
  const otherMeta = useMemo(() => parseMeta(e.other_meta_json), [e.other_meta_json])
  const usage = meta?.deep_usage ?? null
  const imported = e.source === 'typeless'
  const vTotal = imported ? null : validMs(meta?.total_ms)
  const vAsr = imported ? null : validMs(meta?.asr_ms)
  const vPolish = imported ? null : validMs(meta?.polish_ms)
  const tExact = imported ? null : validMs(meta?.typeless_paste_ms)
  const tProc = imported ? validMs(meta?.proc_ms) : validMs(otherMeta?.proc_ms)
  const tMs = tExact ?? tProc
  const tVer = shortVer(imported ? meta?.app_version : otherMeta?.app_version)
  const tSourceLabel = tExact !== null ? '实测上屏' : '库推算'
  const tDiff = vTotal !== null && tMs !== null ? tMs - vTotal : null
  const vTimingTitle = vTotal !== null
    ? `山谷总耗时 ${sec(vTotal)}${vAsr !== null || vPolish !== null ? `（识别 ${vAsr !== null ? sec(vAsr) : '—'} · 整理 ${vPolish !== null ? sec(vPolish) : '—'}）` : ''}`
    : ''
  const tTimingTitle = tMs !== null
    ? `Typeless ${tSourceLabel} ${sec(tMs)}${tVer ? ` · ${tVer}` : ''}`
    : ''
  const audioId = e.other_audio ? (imported ? e.id : e.other ?? '') : ''
  const playing = Boolean(audioId && player.playing === audioId)
  const canCollect = !imported && Boolean(e.reference) && e.body !== e.reference
  const styleLabel = meta?.polish_style && meta.polish_style !== 'general' ? POLISH_STYLE_LABEL[meta.polish_style] : ''
  const appName = shortExe(meta?.focus_app)

  return (
    <article className={`item-card px-5 py-4 lg:px-6 ${expanded ? 'is-editing' : ''}`}>
      <div className="group flex items-start gap-4">
        <div className="mt-0.5 w-14 shrink-0 text-hint text-ink-2 tabular-nums">
          <time>{clock(e.started)}</time>
          <div className="mt-0.5 text-meta text-faint">{length(e.ms)}</div>
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <Tag tone={imported ? 'blue' : e.source === 'phone' ? 'green' : 'neutral'}>
              {imported ? 'Typeless' : e.source === 'phone' ? '手机' : '电脑'}
            </Tag>
            <span className="text-meta text-muted">{kinds[e.kind] ?? e.kind}</span>
            {appName && styleLabel && <Tag tone="green">{appName} · {styleLabel}</Tag>}
            {!styleLabel && appName && showLab && <Tag>{appName}</Tag>}
            {showLab && e.verdict && <Tag tone={verdictTone[e.verdict.tag]}>{e.verdict.label}</Tag>}
            {vTotal !== null && (
              <span title={vTimingTitle} className="tabular-nums">
                <Tag tone={showLab && tDiff !== null && tDiff > 100 ? 'green' : 'neutral'}>{sec(vTotal)}</Tag>
              </span>
            )}
            {imported && tMs !== null && (
              <span title={tTimingTitle} className="tabular-nums">
                <Tag>{sec(tMs)}</Tag>
              </span>
            )}
            {showLab && usage && (
              <span title={usageDetail(usage)}>
                <Tag tone="blue">
                  {usage.cost_yuan !== null ? yuan(usage.cost_yuan) + ' · ' : ''}{count(usage.prompt + usage.completion)} token
                </Tag>
              </span>
            )}

            <div className="ml-auto flex items-center gap-1.5">
              {canCollect && (
                <ActionButton
                  aria-label="从双录差异收入词典"
                  title="从双录差异收入词典"
                  icon={<HugeiconsIcon icon={Add01Icon} />}
                  onClick={(ev) => onOpenCollect(e, ev.currentTarget)}
                >
                  收词
                </ActionButton>
              )}
              {e.body && (
                <ActionButton
                  iconOnly
                  aria-label="复制这条文字"
                  title="复制这条文字"
                  icon={<HugeiconsIcon icon={Copy01Icon} />}
                  onClick={() => copy(e.body)}
                />
              )}
              {audioId && (
                <ActionButton
                  iconOnly
                  aria-label={playing ? '停止' : '播放原音'}
                  title={playing ? '停止' : '播放 Typeless 原音'}
                  className={playing || expanded ? '' : 'opacity-75 group-hover:opacity-100'}
                  icon={<HugeiconsIcon icon={playing ? PauseIcon : PlayIcon} />}
                  onClick={() => void player.toggle(audioId)}
                />
              )}
              <ActionButton
                iconOnly
                aria-label={expanded ? '收起详情' : '展开诊断'}
                title={expanded ? '收起详情' : '展开诊断'}
                aria-expanded={expanded}
                className={expanded ? '' : 'opacity-75 group-hover:opacity-100'}
                icon={<HugeiconsIcon icon={expanded ? ArrowUp01Icon : ArrowDown01Icon} />}
                onClick={onToggleExpand}
              />
            </div>
          </div>

          <p className={'select-text mt-2 text-body leading-relaxed whitespace-pre-wrap break-words text-ink ' + (expanded ? '' : 'line-clamp-4')}>
            {valleyParts ? <DiffText parts={valleyParts} markClass="bg-amber-500/15" /> : e.body || '未生成文字'}
          </p>

          {showLab && e.other && e.reference && (
            <div className="well mt-3 px-4 py-2.5">
              <div className="flex flex-wrap items-center gap-2 text-meta font-semibold text-ink-2">
                <span>Typeless 参考</span>
                {tMs !== null && (
                  <span title={tTimingTitle} className="font-normal tabular-nums">
                    <Tag tone={tDiff !== null && tDiff < -100 ? 'amber' : 'neutral'}>
                      {sec(tMs)}
                      {tDiff !== null && Math.abs(tDiff) > 100
                        ? (tDiff > 0 ? ` · 慢 ${sec(tDiff)}` : ` · 快 ${sec(-tDiff)}`)
                        : tDiff !== null ? ' · 持平' : ''}
                    </Tag>
                  </span>
                )}
                <div className="ml-auto">
                  <ActionButton
                    iconOnly
                    aria-label="复制参考稿"
                    title="复制参考稿"
                    icon={<HugeiconsIcon icon={Copy01Icon} />}
                    onClick={() => copy(e.reference!)}
                  />
                </div>
              </div>
              <p className={'select-text mt-1 text-body leading-relaxed whitespace-pre-wrap break-words ' + (expanded ? '' : 'line-clamp-3')}>
                {refParts ? <DiffText parts={refParts} markClass="bg-brand-soft" /> : e.reference}
              </p>
            </div>
          )}

          {/* 展开详情：按需挂载，清晰分为「识别原话」「处理摘要」「底层参数」三层，不再平铺调试噪音 */}
          {expanded && (
            <div className="rise-in mt-3 space-y-3 border-t border-line pt-3">
              {/* 1. 原话与退回对照（仅当存在实质文字差异时展示，避免原始识别与词典处理后逐字重复） */}
              {(e.raw && stripSpacePunct(e.raw) !== stripSpacePunct(e.body)) && (
                <div className="well space-y-2 px-4 py-3">
                  <div>
                    <div className="mb-1 text-meta font-semibold text-muted">识别原话</div>
                    <p className="select-text text-hint leading-relaxed whitespace-pre-wrap break-words text-ink-2">{e.raw}</p>
                  </div>
                  {e.draft && stripSpacePunct(e.draft) !== stripSpacePunct(e.raw) && stripSpacePunct(e.draft) !== stripSpacePunct(e.body) && (
                    <div className="border-t border-line pt-2">
                      <div className="mb-1 text-meta font-semibold text-muted">词典纠错后</div>
                      <p className="select-text text-hint leading-relaxed whitespace-pre-wrap break-words text-ink-2">{e.draft}</p>
                    </div>
                  )}
                </div>
              )}

              {meta?.guard_reasons && meta.guard_reasons.length > 0 && (
                <div className="well border border-danger/25 px-4 py-2.5 text-hint text-danger">
                  <span className="font-semibold">护栏拦截：</span>
                  {meta.guard_reasons.join('；')}
                  {meta.polish_chunks?.some(c => c.used_fallback && c.model_out) && (
                    <p className="select-text mt-1.5 text-meta whitespace-pre-wrap break-words text-ink-2">
                      退回前输出：{meta.polish_chunks.filter(c => c.used_fallback && c.model_out).map(c => c.model_out).join('')}
                    </p>
                  )}
                </div>
              )}

              {/* 2. 结构化处理摘要 */}
              <div className="space-y-1.5 text-meta text-muted tabular-nums">
                {(vTotal !== null || tMs !== null) && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">耗时</span>
                    <span className="mx-1.5 text-faint">·</span>
                    {vTotal !== null && vTimingTitle}
                    {vTotal !== null && tMs !== null && ' · '}
                    {tMs !== null && tTimingTitle}
                  </div>
                )}
                {meta?.cloud && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">云端识别</span>
                    <span className="mx-1.5 text-faint">·</span>
                    千问 {sec(meta.cloud.ms)}
                    {meta.cloud.why === 'slow' && `，松手 ${sec(meta.cloud.after_ms)} 还没出字，由云端接手`}
                    {meta.cloud.why === 'failed' && '，本地识别失败，由云端接手'}
                  </div>
                )}
                {usage && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">DeepSeek</span>
                    <span className="mx-1.5 text-faint">·</span>
                    {usageDetail(usage)}
                    {usage.cost_yuan !== null && <> · 约 {yuan(usage.cost_yuan)}</>}
                  </div>
                )}
                {meta?.terms_hit && meta.terms_hit.length > 0 && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">词典命中</span>
                    <span className="mx-1.5 text-faint">·</span>
                    {meta.terms_hit.join('、')}
                  </div>
                )}
                {meta?.terms_candidates && meta.terms_candidates.length > 0 && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">音近候选</span>
                    <span className="mx-1.5 text-faint">·</span>
                    {meta.terms_candidates.join('、')}
                  </div>
                )}
                {meta?.screen_terms && meta.screen_terms.length > 0 && (
                  <div className="select-text">
                    <span className="font-medium text-ink-2">屏幕词</span>
                    <span className="mx-1.5 text-faint">·</span>
                    {meta.screen_terms.join('、')}
                  </div>
                )}
              </div>

              {/* 3. 底部操作栏 + 低调技术角标 */}
              <div className="flex flex-wrap items-center gap-2 border-t border-line pt-2.5">
                {meta && (
                  <span className="mr-auto truncate text-meta text-faint tabular-nums">
                    {[
                      meta.focus_app,
                      typeof meta.gain_db === 'number' ? `增益 +${meta.gain_db.toFixed(1)} dB` : '',
                      meta.segments && meta.segments.length > 1 ? `${meta.segments.length} 段` : '',
                      meta.esc_raw ? 'Esc 用原文' : '',
                      meta.prompt_ver,
                      meta.app_rev,
                    ].filter(Boolean).join(' · ')}
                  </span>
                )}
                {confirmDelete ? (
                  <>
                    <span className="text-hint text-ink-2">
                      {imported ? '从山谷删除这条导入记录？' : '会从所有设备删除这条记录？'}
                    </span>
                    <ActionButton onClick={onCancelDelete}>取消</ActionButton>
                    <ActionButton tone="danger" onClick={onConfirmDelete}>确认删除</ActionButton>
                  </>
                ) : (
                  <>
                    {audioId && (
                      <ActionButton onClick={() => download(audioId)} icon={<HugeiconsIcon icon={Download04Icon} />}>
                        下载原音
                      </ActionButton>
                    )}
                    <ActionButton onClick={onAskDelete} icon={<HugeiconsIcon icon={Delete02Icon} />}>
                      删除
                    </ActionButton>
                  </>
                )}
              </div>
            </div>
          )}
        </div>
      </div>
    </article>
  )
}

function CollectDialog({
  entry,
  origin,
  onClose,
}: {
  entry: Entry
  origin: HTMLElement | null
  onClose: () => void
}) {
  const candidates = useMemo(() => learnCandidates(entry.raw || entry.body, entry.reference || ''), [entry.raw, entry.body, entry.reference])
  const [wrong, setWrong] = useState('')
  const [right, setRight] = useState('')
  const [saving, setSaving] = useState(false)

  const submit = async (ev: FormEvent) => {
    ev.preventDefault()
    const r = right.trim()
    const w = wrong.trim()
    if (!r || saving) return
    setSaving(true)
    try {
      await invoke('accept_suggestion', { wrong: w, right: r })
      toast(`已收入 ${r}`, {
        id: 'learn-decision',
        ...(w ? { action: { label: '撤销', onAction: () => { void invoke('undo_learned', { wrong: w, right: r }).catch(warn) } } } : {}),
      })
      onClose()
    } catch (err) {
      warn(err)
    } finally {
      setSaving(false)
    }
  }

  return (
    <ModalDialog labelledby="collect-term-title" maxWidth={540} origin={origin} onClose={onClose}>
      <form className="space-y-4 p-1.5" onSubmit={(ev) => void submit(ev)}>
        <div className="flex items-start gap-3">
          <span className="inline-grid size-9 shrink-0 place-items-center rounded-2xl bg-brand-soft text-brand-strong">
            <HugeiconsIcon icon={Add01Icon} size={18} />
          </span>
          <div className="min-w-0">
            <h3 id="collect-term-title" className="text-section font-semibold text-ink">从双录差异收入词典</h3>
            <p className="mt-0.5 text-meta text-muted">选中下方错词片段或手动调整，保存后下次自动纠正</p>
          </div>
        </div>

        {candidates.length > 0 ? (
          <div className="space-y-2">
            <div className="text-meta font-medium text-muted">点选检测到的替词片段</div>
            <div className="flex flex-wrap gap-2">
              {candidates.map((c, i) => {
                const picked = wrong === c.wrong && right === c.right
                return (
                  <button
                    key={i}
                    type="button"
                    onClick={() => { setWrong(c.wrong); setRight(c.right) }}
                    className={`inline-flex cursor-pointer items-center gap-1.5 rounded-full border px-3 py-1.5 text-hint transition-all active:scale-95 ${
                      picked
                        ? 'border-brand/50 bg-brand-soft shadow-xs'
                        : 'border-line bg-surface hover:border-brand/35 hover:bg-brand-soft/45'
                    }`}
                  >
                    <span className="rounded-md bg-ink/[0.06] px-1.5 py-0.5 text-meta text-muted line-through decoration-amber-600/70 dark:decoration-amber-400/70">
                      {c.wrong}
                    </span>
                    <HugeiconsIcon icon={ArrowRight01Icon} size={13} className="text-faint" />
                    <span className="rounded-md bg-brand-soft px-1.5 py-0.5 text-meta font-semibold text-brand-strong">
                      {c.right}
                    </span>
                  </button>
                )
              })}
            </div>
          </div>
        ) : (
          <div className="well grid gap-2.5 p-3 text-meta sm:grid-cols-2">
            <div className="min-w-0">
              <div className="mb-1 font-medium text-muted">山谷原话</div>
              <p className="select-text line-clamp-3 leading-relaxed text-ink-2">{entry.raw || entry.body}</p>
            </div>
            {entry.reference && (
              <div className="min-w-0 border-t border-line pt-2 sm:border-t-0 sm:border-l sm:pt-0 sm:pl-3">
                <div className="mb-1 font-medium text-muted">Typeless 参考</div>
                <p className="select-text line-clamp-3 leading-relaxed text-ink-2">{entry.reference}</p>
              </div>
            )}
          </div>
        )}

        <div className="well p-4">
          <div className="grid items-end gap-3 sm:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]">
            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-hint font-medium text-ink-2">
                <span className="size-1.5 rounded-full bg-amber-500/80" />
                听成了什么（可选）
              </label>
              <TextInput
                placeholder="如 三股脉络"
                value={wrong}
                maxLength={80}
                onValueChange={setWrong}
              />
            </div>

            <div className="hidden pb-2 sm:flex">
              <span className="inline-grid size-7 place-items-center rounded-full bg-brand-soft text-brand-strong">
                <HugeiconsIcon icon={ArrowRight01Icon} size={15} />
              </span>
            </div>

            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-hint font-medium text-ink-2">
                <span className="size-1.5 rounded-full bg-brand" />
                标准写法
              </label>
              <TextInput
                placeholder="如 山谷 Valley"
                value={right}
                maxLength={80}
                onValueChange={setRight}
                autoFocus
              />
            </div>
          </div>

          {right.trim() && (
            <div className="mt-3 flex flex-wrap items-center gap-2 border-t border-line pt-2.5 text-meta text-muted">
              <span>生效规则</span>
              {wrong.trim() ? (
                <>
                  <span className="rounded-md bg-ink/[0.06] px-2 py-0.5 text-muted line-through decoration-amber-600/70 dark:decoration-amber-400/70">
                    {wrong.trim()}
                  </span>
                  <HugeiconsIcon icon={ArrowRight01Icon} size={13} className="text-brand" />
                </>
              ) : null}
              <span className="rounded-md bg-brand-soft px-2 py-0.5 font-semibold text-brand-strong">
                {right.trim()}
              </span>
            </div>
          )}
        </div>

        <div className="flex justify-end gap-2 pt-1">
          <ActionButton onClick={onClose}>取消</ActionButton>
          <ActionButton type="submit" tone="primary" disabled={!right.trim() || saving}>
            {saving ? '保存中…' : '收入词典'}
          </ActionButton>
        </div>
      </form>
    </ModalDialog>
  )
}

type View = 'dictation' | 'clips' | 'phone'
const VIEWS: SegmentItem<View>[] = [
  { value: 'dictation', label: '听写' },
  { value: 'clips', label: '剪贴板' },
  { value: 'phone', label: '手机' },
]

/** 历史页分两边：说过的话和复制过的东西。 */
export function History({ live = true }: { live?: boolean }) {
  const [view, setView] = useStored<View>('history.view', 'dictation')
  const tabs = <SegmentTrack variant="inset" ariaLabel="历史内容" items={VIEWS} value={view} onChange={setView} />
  if (view === 'phone') return <Phone live={live} tabs={tabs} />
  return view === 'clips' ? <Clips live={live} tabs={tabs} /> : <Dictations live={live} tabs={tabs} />
}

function Dictations({ live, tabs }: { live: boolean; tabs: ReactNode }) {
  const [labOpen, setLabOpen] = useStored<boolean>('history.labOpen', false)
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('valley')
  const [labFilter, setLabFilter] = useState<HistoryFilter>('valley')
  const [query, setQuery] = useState('')
  const [items, setItems] = useState<Entry[]>([])
  const [total, setTotal] = useState(0)
  const [summary, setSummary] = useState<Summary | null>(null)
  const [warning, setWarning] = useState<string | null>(null)
  const [error, setError] = useState('')
  const [loading, setLoading] = useState(false)
  const [loadingMore, setLoadingMore] = useState(false)
  const [nextPage, setNextPage] = useState(0)
  const [openId, setOpenId] = useState('')
  const [confirmId, setConfirmId] = useState('')
  const [collecting, setCollecting] = useState<{ entry: Entry; origin: HTMLElement | null } | null>(null)
  const [revision, setRevision] = useState(0)
  const sentinelRef = useRef<HTMLDivElement | null>(null)
  const reqIdRef = useRef(0)
  const player = usePlayer()
  const { stop: stopPlayer } = player

  useEffect(() => {
    if (!live) {
      stopPlayer()
    }
  }, [live, stopPlayer])

  const activeFilter: HistoryFilter = labOpen ? labFilter : sourceFilter
  const hasMore = items.length < total

  useEffect(() => {
    if (!isTauri()) return
    const off = listen('history-changed', () => setRevision(n => n + 1))
    return () => { void off.then(fn => fn()) }
  }, [])

  // 筛选条件、搜索词或数据版本变化时刷新首批（保留清爽滚动，避免多页状态错乱）
  useEffect(() => {
    if (!isTauri()) {
      setError('请在山谷桌面端查看本机历史')
      return
    }
    const myReq = ++reqIdRef.current
    stopPlayer()
    setOpenId('')
    setConfirmId('')
    const timer = setTimeout(() => {
      setLoading(true)
      invoke<Page>('history_page', { filter: activeFilter, page: 0, query, limit: BATCH_SIZE })
        .then(res => {
          if (myReq !== reqIdRef.current) return
          setItems(res.items)
          setTotal(res.total)
          setSummary(res.summary)
          setWarning(res.warning)
          setNextPage(1)
          setError('')
        })
        .catch(e => { if (myReq === reqIdRef.current) setError(String(e)) })
        .finally(() => { if (myReq === reqIdRef.current) setLoading(false) })
    }, query ? 160 : 0)
    return () => clearTimeout(timer)
  }, [activeFilter, query, revision, stopPlayer])

  const loadMore = useCallback(() => {
    if (!isTauri() || loading || loadingMore || !hasMore) return
    const myReq = reqIdRef.current
    setLoadingMore(true)
    invoke<Page>('history_page', { filter: activeFilter, page: nextPage, query, limit: BATCH_SIZE })
      .then(res => {
        if (myReq !== reqIdRef.current) return
        setItems(prev => {
          const seen = new Set(prev.map(x => x.id))
          return [...prev, ...res.items.filter(x => !seen.has(x.id))]
        })
        setTotal(res.total)
        setSummary(res.summary)
        setWarning(res.warning)
        setNextPage(p => p + 1)
      })
      .catch(e => { if (myReq === reqIdRef.current) warn(e) })
      .finally(() => { if (myReq === reqIdRef.current) setLoadingMore(false) })
  }, [activeFilter, hasMore, loading, loadingMore, nextPage, query])

  // IntersectionObserver 自动触底续载
  useEffect(() => {
    const el = sentinelRef.current
    if (!el || !hasMore || loading) return
    const scrollRoot = el.closest('.page-layer')
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some(e => e.isIntersecting)) loadMore()
      },
      { root: scrollRoot, rootMargin: '260px 0px' },
    )
    io.observe(el)
    return () => io.disconnect()
  }, [hasMore, loadMore, loading, items.length])

  // 按日分组为独立 Bento 卡片
  const groups = useMemo(() => {
    const out: Array<{ key: string; label: string; rows: Entry[] }> = []
    for (const row of items) {
      const k = dayKey(row.started)
      const last = out[out.length - 1]
      if (last && last.key === k) last.rows.push(row)
      else out.push({ key: k, label: dayLabel(row.started), rows: [row] })
    }
    return out
  }, [items])

  const sync = async () => {
    try {
      const n = await invoke<number>('history_sync')
      toast(n ? '已同步 ' + n + ' 条 Typeless 记录' : 'Typeless 记录已是最新')
      setLabOpen(true)
      setLabFilter('typeless')
      setQuery('')
      setRevision(r => r + 1)
    } catch (e) { warn(e) }
  }

  const copyBrief = async () => {
    try {
      const md = await invoke<string>('history_agent_brief', { limit: 30 })
      await copy(md, '已复制近期诊断摘要，可直接发给 Agent')
    } catch (e) { warn(e) }
  }

  const remove = async (id: string) => {
    try {
      await invoke('history_delete', { id })
      player.stop()
      setConfirmId('')
      setOpenId('')
      setItems(prev => prev.filter(x => x.id !== id))
      setTotal(t => Math.max(0, t - 1))
    } catch (e) { warn(e) }
  }

  const labFilterItems = useMemo<SegmentItem<HistoryFilter>[]>(() => {
    const pairsN = summary?.total_pairs ?? 0
    const issuesN = summary ? summary.polish_drift + summary.guard_fallback + summary.asr_gap : 0
    return [
      { value: 'valley', label: '山谷全部', short: '山谷' },
      { value: 'typeless', label: 'Typeless' },
      { value: 'pairs', label: pairsN ? `双录 ${pairsN}` : '双录对照', short: '双录' },
      { value: 'issues', label: issuesN ? `需关注 ${issuesN}` : '需关注', short: '需关注' },
    ]
  }, [summary])

  return (
    <div className="bento-stage flex flex-col gap-4">
      {/* 单行清爽悬浮工具栏 */}
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        {tabs}
        <Help title="历史">{HISTORY_HELP}</Help>
        <Tag>{total.toLocaleString()} 条</Tag>

        <div className="ml-auto flex flex-wrap items-center gap-2">
          {!labOpen && (
            <SegmentTrack
              variant="inset"
              compact
              ariaLabel="记录来源"
              items={SOURCE_FILTERS}
              value={sourceFilter}
              onChange={setSourceFilter}
            />
          )}
          <TextInput
            className="w-56"
            size="sm"
            start={<HugeiconsIcon icon={Search01Icon} />}
            aria-label="搜索历史"
            placeholder="搜索文字"
            value={query}
            onValueChange={setQuery}
          />
          <ActionButton
            tone={labOpen ? 'primary' : 'default'}
            icon={<HugeiconsIcon icon={FilterIcon} />}
            onClick={() => setLabOpen(v => !v)}
          >
            双录实验室
          </ActionButton>
        </div>
      </header>

      {/* 双录实验室抽屉：单一筛选条，按需挂载零重排 */}
      {labOpen && (
        <div className="card rise-in space-y-3 px-5 py-4">
          <div className="flex flex-wrap items-center gap-2.5">
            <SegmentTrack
              variant="inset"
              compact
              ariaLabel="历史视角"
              items={labFilterItems}
              value={labFilter}
              onChange={setLabFilter}
            />
            <div className="ml-auto flex flex-wrap items-center gap-2">
              <ActionButton onClick={() => void copyBrief()} icon={<HugeiconsIcon icon={Copy01Icon} />}>
                复制给 Agent
              </ActionButton>
              <ActionButton onClick={() => void sync()} icon={<HugeiconsIcon icon={RefreshIcon} />}>
                同步 Typeless
              </ActionButton>
            </div>
          </div>
          {summary && <SummaryBar s={summary} />}
        </div>
      )}

      {(error || warning) && (
        <div role="alert" className="card px-5 py-3 text-hint text-danger">
          {error || warning}
        </div>
      )}

      {/* 按日分组 Bento 卡片流 */}
      {!error && !items.length && (
        <div className="card px-6 py-10">
          <Empty>
            {loading
              ? '正在读取历史记录…'
              : query
                ? '没有匹配的记录'
                : activeFilter === 'issues'
                  ? '近期双录里没有需要关注的异常差异'
                  : activeFilter === 'pairs'
                    ? '在「设置 → 系统与关于 → Typeless 协同」开启跟录后，共用说话键录制并等待配对'
                    : activeFilter === 'typeless'
                      ? '点「同步 Typeless」导入这台电脑上的听写历史'
                      : '还没有山谷听写记录'}
          </Empty>
        </div>
      )}

      <div className="space-y-6">
        {groups.map((g, gi) => (
          <section
            key={g.key}
            className="stagger-in space-y-2.5"
            style={{ '--i': Math.min(gi, 6) } as React.CSSProperties}
          >
            <header className="flex items-center gap-2.5 px-1.5">
              <h3 className="text-hint font-semibold text-ink-2">{g.label}</h3>
              <span className="inline-flex h-5 items-center rounded-full bg-ink/[0.07] px-2 text-meta font-medium text-muted tabular-nums">
                {g.rows.length} 条
              </span>
            </header>
            <div className="space-y-2.5">
              {g.rows.map(e => (
                <EntryRow
                  key={e.id}
                  entry={e}
                  expanded={openId === e.id}
                  confirmDelete={confirmId === e.id}
                  showLab={labOpen}
                  player={player}
                  onToggleExpand={() => { setOpenId(openId === e.id ? '' : e.id); setConfirmId('') }}
                  onAskDelete={() => setConfirmId(e.id)}
                  onCancelDelete={() => setConfirmId('')}
                  onConfirmDelete={() => void remove(e.id)}
                  onOpenCollect={(entry, origin) => setCollecting({ entry, origin })}
                />
              ))}
            </div>
          </section>
        ))}
      </div>

      {/* 流式续载哨兵 */}
      {items.length > 0 && (
        <div ref={sentinelRef} className="flex items-center justify-center py-4 text-hint text-muted tabular-nums">
          {hasMore ? (
            <ActionButton tone="quiet" disabled={loadingMore} onClick={loadMore}>
              {loadingMore ? '正在加载更多…' : `继续加载（已显示 ${items.length} / ${total.toLocaleString()} 条）`}
            </ActionButton>
          ) : (
            <span>已显示全部 {total.toLocaleString()} 条记录</span>
          )}
        </div>
      )}

      {collecting && (
        <CollectDialog
          entry={collecting.entry}
          origin={collecting.origin}
          onClose={() => setCollecting(null)}
        />
      )}
    </div>
  )
}
