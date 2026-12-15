import { useEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  ArrowDown01Icon,
  ArrowLeft02Icon,
  ArrowUp01Icon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  PauseIcon,
  PlayIcon,
  RefreshIcon,
  Search01Icon,
} from '@hugeicons/core-free-icons'
import { GlassInput } from '@/components/liquid-glass/glass-input'
import { toast } from '@/components/liquid-glass/glass-toast'
import { isTauri, useConfig, vkName } from '@/lib/config'
import { diffPair, type DiffPart } from '@/lib/diff'
import { count, usageDetail, yuan, type ApiUsage } from '@/lib/usage'
import { CardButton, CardSwitch, CardTabs, Help, Row, Tag, type Tone } from './ui'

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
  source: 'valley' | 'typeless'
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
  gain_db?: number
  early_reused?: boolean
  esc_raw?: boolean
  segments?: Array<{ kind?: string; start_s?: number; end_s?: number; asr_ms?: number; gain_db?: number; raw_asr?: string }>
  terms_hit?: string[]
  terms_candidates?: string[]
  screen_terms?: string[]
  polish_chunks?: ChunkTrace[]
  guard_reasons?: string[]
  deep_usage?: ApiUsage | null
}

// 默认「山谷全部」：说完就能看到（约等于听写收尾用时）；Typeless 那份同步进来后会自动贴在同一张卡上。
// 「双录对照」要等 Typeless 写完库、20 秒一轮的同步配上对才出现，不适合当默认。
const filters = [
  { value: 'valley', label: '山谷全部' },
  { value: 'pairs', label: '双录对照' },
  { value: 'issues', label: '需关注' },
] as const

const kinds: Record<string, string> = {
  faithful: '忠实听写',
  tidy: '自然整理',
  deep: '深度润色',
}

const verdictTone: Record<VerdictTag, Tone> = {
  polish_drift: 'red',
  guard_fallback: 'amber',
  asr_gap: 'amber',
  style_diff: 'blue',
  match: 'green',
}

const HISTORY_HELP = `#### 数据与存储
山谷只保存文字与全链路诊断信息，不保存音频文件。双录配对后直接只读本机 Typeless 录音用于播放与下载。

#### 归因标签
- **润色改偏**：原始识别比终稿更接近参考稿，说明润色改坏了。
- **护栏退回**：润色被护栏拦截退回原文。
- **识别差异**：核心词与参考稿差异较大，常见于专名漏词或轻声误听。
- **风格差异**：核心词都在，只是 Typeless 做了更大幅度精简或分段。
- **基本一致**：两边文本高度吻合。

#### 给 Agent 排查
点右上角**复制给 Agent**可一键导出近期诊断摘要；全量 1 万余条 Typeless 存量语料留在底层库中，不在此处分页铺开，供离线脚本和 Agent 直接读取。`

const day = (ms: number) => new Date(ms).toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric' })
const clock = (ms: number) => new Date(ms).toLocaleTimeString('zh-CN', { hour12: false, hour: '2-digit', minute: '2-digit' })
const length = (ms: number) => Math.floor(ms / 60000) + ':' + String(Math.floor(ms / 1000) % 60).padStart(2, '0')
const warn = (e: unknown) => { toast(String(e)) }
const copy = (text: string, msg = '已复制') => navigator.clipboard.writeText(text).then(() => { toast(msg) }).catch(warn)
const download = (id: string) => invoke<string>('history_download', { id }).then(path => { toast('已保存到 ' + path) }).catch(warn)
const iconStyle = '!size-8 !px-0 bg-btn-neutral text-ink-2'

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
  const stop = () => {
    const item = current.current
    current.current = null
    item?.audio.pause()
    if (item?.audio.src) URL.revokeObjectURL(item.audio.src)
    setPlaying('')
  }
  useEffect(() => stop, [])
  const toggle = async (id: string) => {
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
  }
  return { playing, stop, toggle }
}

function Preferences() {
  const [cfg, patch] = useConfig()
  const shadow = cfg.keep_history && cfg.compare_only
  return (
    <section className="well mb-3 px-5">
      <Row
        label="保存听写历史"
        help="只保存文字与诊断现场，不占音频空间。关闭后保留已有记录并自动退出影子双录。选区改写不入历史。"
      >
        <CardSwitch
          checked={cfg.keep_history}
          onChange={v => void patch(v ? { keep_history: true } : { keep_history: false, compare_only: false, sync_typeless: false })}
        />
      </Row>
      <Row
        label="影子双录模式"
        help="和 Typeless 设为同一组说话键与触发方式。开启后自动联动：山谷后台静默记录且不上屏、不改剪贴板，同时每 20 秒同步本机 Typeless 文本用于对照配对。关闭即恢复山谷正常听写上屏。"
      >
        <span className="text-hint text-muted">{cfg.talk_keys.map(vkName).join(' + ')} · {cfg.trigger === 'hold' ? '按住' : '按一下切换'}</span>
        <CardSwitch
          checked={shadow}
          onChange={v => void patch(v ? { keep_history: true, compare_only: true, sync_typeless: true } : { compare_only: false, sync_typeless: false })}
        />
      </Row>
    </section>
  )
}

function SummaryBar({ s, onPickIssues }: { s: Summary; onPickIssues: () => void }) {
  const issues = s.polish_drift + s.guard_fallback + s.asr_gap
  return (
    <div className="well mb-3 flex flex-wrap items-center gap-x-5 gap-y-1.5 px-4 py-2.5 text-hint tabular-nums">
      <span className="text-ink-2">双录 <strong className="font-semibold text-ink">{s.total_pairs}</strong></span>
      <button
        type="button"
        onClick={onPickIssues}
        className="cursor-pointer text-ink-2 transition-colors hover:text-ink"
      >
        需关注 <strong className={issues ? 'font-semibold text-danger' : 'font-semibold text-brand-strong'}>{issues}</strong>
      </button>
      <span className="text-muted">润色改偏 <strong className="font-medium text-ink-2">{s.polish_drift}</strong></span>
      <span className="text-muted">护栏退回 <strong className="font-medium text-ink-2">{s.guard_fallback}</strong></span>
      <span className="text-muted">识别差异 <strong className="font-medium text-ink-2">{s.asr_gap}</strong></span>
      <span className="text-muted">风格差异 <strong className="font-medium text-ink-2">{s.style_diff}</strong></span>
      <span className="ml-auto text-meta text-muted">语料库 {s.typeless_corpus.toLocaleString()}</span>
    </div>
  )
}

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

function EntryCard({
  entry: e,
  expanded,
  confirmDelete,
  player,
  onToggleExpand,
  onAskDelete,
  onCancelDelete,
  onConfirmDelete,
}: {
  entry: Entry
  expanded: boolean
  confirmDelete: boolean
  player: ReturnType<typeof usePlayer>
  onToggleExpand: () => void
  onAskDelete: () => void
  onCancelDelete: () => void
  onConfirmDelete: () => void
}) {
  const [valleyParts, refParts] = useMemo(() => {
    if (!e.reference || !e.body) return [null, null] as const
    return diffPair(e.body, e.reference)
  }, [e.body, e.reference])

  const meta = useMemo(() => parseMeta(e.meta_json), [e.meta_json])
  const usage = meta?.deep_usage ?? null
  const audioId = e.other && e.other_audio ? e.other : ''
  const playing = Boolean(audioId && player.playing === audioId)

  return (
    <div className="flex items-start gap-4 border-b border-line py-3.5">
      <div className="mt-1 w-14 shrink-0 text-hint text-ink-2 tabular-nums">
        <time>{clock(e.started)}</time>
        <div className="mt-0.5 text-meta text-muted">{length(e.ms)}</div>
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-hint font-semibold text-brand-strong">山谷</span>
          <span className="text-meta text-muted">{kinds[e.kind] ?? e.kind}</span>
          {e.verdict && <Tag tone={verdictTone[e.verdict.tag]}>{e.verdict.label}</Tag>}
          {!e.other && <Tag>未配对</Tag>}
          {usage && (
            <span title={usageDetail(usage)}>
              <Tag tone="blue">
                {usage.cost_yuan !== null ? yuan(usage.cost_yuan) + ' · ' : ''}{count(usage.prompt + usage.completion)} token
              </Tag>
            </span>
          )}
          <div className="ml-auto flex gap-1.5">
            {e.body && (
              <CardButton className={iconStyle} material="tinted" aria-label="复制山谷文字" title="复制山谷文字" onClick={() => copy(e.body)}>
                <HugeiconsIcon icon={Copy01Icon} />
              </CardButton>
            )}
            {audioId && (
              <CardButton
                className={iconStyle}
                material="tinted"
                aria-label={playing ? '停止' : '播放原音'}
                title={playing ? '停止' : '播放 Typeless 原音'}
                onClick={() => void player.toggle(audioId)}
              >
                <HugeiconsIcon icon={playing ? PauseIcon : PlayIcon} />
              </CardButton>
            )}
            <CardButton
              material="tinted"
              className={iconStyle}
              aria-label={expanded ? '收起详情' : '展开诊断'}
              title={expanded ? '收起详情' : '展开诊断'}
              aria-expanded={expanded}
              onClick={onToggleExpand}
            >
              <HugeiconsIcon icon={expanded ? ArrowUp01Icon : ArrowDown01Icon} />
            </CardButton>
          </div>
        </div>

        <p className={'select-text mt-1.5 text-body leading-relaxed whitespace-pre-wrap break-words ' + (expanded ? '' : 'line-clamp-3')}>
          {valleyParts ? <DiffText parts={valleyParts} markClass="bg-rose-500/15" /> : e.body || '未生成文字'}
        </p>

        {e.other && e.reference && (
          <div className="well mt-2.5 px-4 py-2.5">
            <div className="flex items-center gap-2 text-meta font-semibold text-ink-2">
              <span className="mr-auto">Typeless 参考</span>
              <CardButton className={iconStyle} material="tinted" aria-label="复制参考稿" title="复制参考稿" onClick={() => copy(e.reference!)}>
                <HugeiconsIcon icon={Copy01Icon} />
              </CardButton>
            </div>
            <p className={'select-text mt-1 text-body leading-relaxed whitespace-pre-wrap break-words ' + (expanded ? '' : 'line-clamp-3')}>
              {refParts ? <DiffText parts={refParts} markClass="bg-brand-soft" /> : e.reference}
            </p>
          </div>
        )}

        {expanded && (
          <div className="mt-3 space-y-2.5 border-t border-line pt-3">
            {usage && (
              <div className="select-text text-hint text-ink-2">
                <span className="font-semibold text-muted">DeepSeek 用量：</span>
                {usageDetail(usage)}
                {usage.cost_yuan !== null && <> · 约 {yuan(usage.cost_yuan)}</>}
              </div>
            )}
            {meta && (
              <div className="flex flex-wrap gap-1.5">
                {meta.app_rev && <Tag>{meta.app_rev}</Tag>}
                {meta.prompt_ver && <Tag>{meta.prompt_ver}</Tag>}
                {meta.focus_app && <Tag>{meta.focus_app}</Tag>}
                {typeof meta.gain_db === 'number' && <Tag>增益 +{meta.gain_db.toFixed(1)} dB</Tag>}
                {meta.segments && meta.segments.length > 0 && <Tag>{meta.segments.length} 段</Tag>}
                {meta.early_reused && <Tag tone="blue">命中试算</Tag>}
                {meta.esc_raw && <Tag tone="amber">Esc 用原文</Tag>}
              </div>
            )}
            {meta?.terms_hit && meta.terms_hit.length > 0 && (
              <div className="select-text text-hint text-ink-2">
                <span className="font-semibold text-muted">词典命中：</span>
                {meta.terms_hit.join('、')}
              </div>
            )}
            {meta?.terms_candidates && meta.terms_candidates.length > 0 && (
              <div className="select-text text-hint text-ink-2">
                <span className="font-semibold text-muted">音近候选：</span>
                {meta.terms_candidates.join('、')}
              </div>
            )}
            {meta?.screen_terms && meta.screen_terms.length > 0 && (
              <div className="select-text text-hint text-ink-2">
                <span className="font-semibold text-muted">注入屏幕词：</span>
                {meta.screen_terms.join('、')}
              </div>
            )}
            {meta?.guard_reasons && meta.guard_reasons.length > 0 && (
              <div className="select-text text-hint text-danger">
                <span className="font-semibold">护栏拦截：</span>
                {meta.guard_reasons.join('；')}
              </div>
            )}
            {meta?.polish_chunks?.some(c => c.used_fallback && c.model_out) && (
              <div className="select-text text-body whitespace-pre-wrap break-words">
                <h4 className="mb-1 text-hint font-semibold text-muted">退回前的模型输出</h4>
                {meta.polish_chunks.filter(c => c.used_fallback && c.model_out).map(c => c.model_out).join('')}
              </div>
            )}
            {e.raw && (
              <div className="select-text text-body whitespace-pre-wrap break-words">
                <h4 className="mb-1 text-hint font-semibold text-muted">原始识别</h4>
                {e.raw}
              </div>
            )}
            {e.draft && e.draft !== e.body && e.draft !== e.raw && (
              <div className="select-text text-body whitespace-pre-wrap break-words">
                <h4 className="mb-1 text-hint font-semibold text-muted">词典处理后</h4>
                {e.draft}
              </div>
            )}
            <div className="flex flex-wrap items-center gap-2 pt-1">
              {confirmDelete ? (
                <>
                  <span className="text-hint">从山谷删除这条记录？</span>
                  <CardButton onClick={onCancelDelete}>取消</CardButton>
                  <CardButton className="text-danger" onClick={onConfirmDelete}>确认删除</CardButton>
                </>
              ) : (
                <>
                  {audioId && (
                    <CardButton onClick={() => download(audioId)} icon={<HugeiconsIcon icon={Download04Icon} />}>
                      下载原音
                    </CardButton>
                  )}
                  <CardButton className="ml-auto" onClick={onAskDelete} icon={<HugeiconsIcon icon={Delete02Icon} />}>
                    删除
                  </CardButton>
                </>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  )
}

export function History({ back }: { back: () => void }) {
  const [filter, setFilter] = useState<'pairs' | 'issues' | 'valley'>('valley')
  const [query, setQuery] = useState('')
  const [page, setPage] = useState(0)
  const [data, setData] = useState<Page>()
  const [error, setError] = useState('')
  const [open, setOpen] = useState('')
  const [confirm, setConfirm] = useState('')
  const [settings, setSettings] = useState(false)
  const [revision, setRevision] = useState(0)
  const scroll = useRef<HTMLDivElement>(null)
  const player = usePlayer()
  const refresh = () => setRevision(n => n + 1)

  useEffect(() => {
    if (!isTauri()) return
    const off = listen('history-changed', refresh)
    return () => { void off.then(fn => fn()) }
  }, [])

  useEffect(() => {
    setOpen('')
    setConfirm('')
    player.stop()
    scroll.current?.scrollTo(0, 0)
  }, [page, filter, query])

  useEffect(() => {
    if (!isTauri()) {
      setError('请在山谷桌面端查看本机历史')
      return
    }
    let live = true
    const timer = setTimeout(() => {
      invoke<Page>('history_page', { filter, page, query })
        .then(result => {
          if (!live) return
          if (!result.items.length && page > 0) {
            setPage(page - 1)
            return
          }
          setData(result)
          setError('')
        })
        .catch(e => { if (live) setError(String(e)) })
    }, query ? 160 : 0)
    return () => {
      live = false
      clearTimeout(timer)
    }
  }, [page, filter, query, revision])

  const sync = async () => {
    try {
      const count = await invoke<number>('history_sync')
      toast(count ? '已同步 ' + count + ' 条 Typeless 记录' : 'Typeless 记录已是最新')
      refresh()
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
      setConfirm('')
      setOpen('')
      refresh()
    } catch (e) { warn(e) }
  }

  const pages = Math.max(1, Math.ceil((data?.total ?? 0) / 12))

  return (
    <section className="card mx-auto my-5 flex min-h-0 w-[min(1060px,95%)] flex-1 flex-col px-5 py-4 lg:px-8 lg:py-6">
      <header className="mb-3 flex flex-wrap items-center gap-2">
        <CardButton className="!size-8 !px-0" aria-label="返回听写" onClick={back}>
          <HugeiconsIcon icon={ArrowLeft02Icon} />
        </CardButton>
        <h2 className="ml-1 text-section font-semibold">历史记录</h2>
        <Help title="历史记录">{HISTORY_HELP}</Help>
        <div className="ml-auto flex flex-wrap gap-2">
          <CardButton onClick={() => void copyBrief()} icon={<HugeiconsIcon icon={Copy01Icon} />}>
            复制给 Agent
          </CardButton>
          <CardButton onClick={() => void sync()} icon={<HugeiconsIcon icon={RefreshIcon} />}>
            同步 Typeless
          </CardButton>
          <CardButton onClick={() => setSettings(!settings)} aria-expanded={settings}>
            {settings ? '收起设置' : '记录设置'}
          </CardButton>
        </div>
      </header>

      {settings && <Preferences />}
      {data?.summary && (
        <SummaryBar
          s={data.summary}
          onPickIssues={() => { setFilter('issues'); setPage(0) }}
        />
      )}

      <div className="mb-2.5 flex flex-wrap items-center justify-between gap-2">
        <CardTabs
          size="sm"
          aria-label="历史视角"
          options={filters}
          value={filter}
          onValueChange={v => { setFilter(v as 'pairs' | 'issues' | 'valley'); setPage(0) }}
        />
        <GlassInput
          className="w-48"
          size="sm"
          start={<HugeiconsIcon icon={Search01Icon} />}
          aria-label="搜索历史"
          placeholder="搜索文字"
          clearLabel="清空"
          value={query}
          onValueChange={v => { setQuery(v); setPage(0) }}
        />
      </div>

      {(error || data?.warning) && (
        <p role="alert" className="py-2 text-hint text-danger">{error || data?.warning}</p>
      )}

      <div ref={scroll} className="min-h-0 flex-1 overflow-y-auto pr-2">
        {!error && !data?.items.length && (
          <div className="flex h-full items-center justify-center text-body text-muted">
            {!data
              ? '正在读取…'
              : query
                ? '没有匹配的记录'
                : filter === 'issues'
                  ? '近期双录里没有需要关注的异常差异'
                  : filter === 'pairs'
                    ? '开启影子双录后，这里会自动展示与 Typeless 的对照'
                    : '还没有山谷听写记录'}
          </div>
        )}
        {data?.items.map((e, i, rows) => (
          <article key={e.id}>
            {(!i || day(rows[i - 1].started) !== day(e.started)) && (
              <h3 className="mt-3 mb-1 text-hint font-semibold text-muted">{day(e.started)}</h3>
            )}
            <EntryCard
              entry={e}
              expanded={open === e.id}
              confirmDelete={confirm === e.id}
              player={player}
              onToggleExpand={() => { setOpen(open === e.id ? '' : e.id); setConfirm('') }}
              onAskDelete={() => setConfirm(e.id)}
              onCancelDelete={() => setConfirm('')}
              onConfirmDelete={() => void remove(e.id)}
            />
          </article>
        ))}
      </div>

      <footer className="mt-3 flex items-center gap-3 text-hint text-muted tabular-nums">
        <span className="mr-auto">共 {data?.total.toLocaleString() ?? '…'} 条</span>
        <CardButton disabled={!page} onClick={() => setPage(page - 1)}>上一页</CardButton>
        {page + 1} / {pages}
        <CardButton disabled={page + 1 >= pages} onClick={() => setPage(page + 1)}>下一页</CardButton>
      </footer>
    </section>
  )
}
