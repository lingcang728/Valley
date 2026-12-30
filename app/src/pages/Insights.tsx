// 洞察（默认首页）：开阔画布 Bento 分卡；检测到本机已安装 Typeless 时默认展开对比实验室，未安装时默认收起。
import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, ArrowUp01Icon } from '@hugeicons/core-free-icons'
import { SegmentTrack, type SegmentItem } from '@alightjs/react'
import { isTauri, useConfig } from '@/lib/config'
import { count, yuan } from '@/lib/usage'
import { ActionButton, BentoCard, Empty, Help, Stat, StatCard, Tag } from './ui'

interface DayStat {
  day: string
  source: 'valley' | 'phone' | 'typeless'
  count: number
  chars: number
  ms: number
  api_calls: number
  prompt: number
  hit: number
  completion: number
  cost: number
}

interface BucketLatency {
  label: string
  count: number
  valley_med_ms: number | null
  typeless_med_ms: number | null
}

interface PairedLatency {
  count: number
  exact_count: number
  valley_med_ms: number | null
  valley_p90_ms: number | null
  valley_asr_med_ms: number | null
  valley_polish_med_ms: number | null
  typeless_med_ms: number | null
  typeless_p90_ms: number | null
  valley_wins: number
  typeless_wins: number
  ties: number
  buckets: BucketLatency[]
}

interface DayLatency {
  day: string
  valley_count: number
  valley_med_ms: number | null
  valley_asr_med_ms: number | null
  valley_polish_med_ms: number | null
  typeless_count: number
  typeless_med_ms: number | null
  typeless_version: string | null
  paired_count: number
  paired_valley_med_ms: number | null
  paired_typeless_med_ms: number | null
  paired_valley_wins: number
  paired_ties: number
  paired_typeless_wins: number
}

interface LatencyInsights {
  paired: PairedLatency
  days: DayLatency[]
}

type LatencyScope = 'paired' | 'all'
const LATENCY_SCOPES: SegmentItem<LatencyScope>[] = [
  { value: 'paired', label: '同句双录' },
  { value: 'all', label: '各自全部' },
]

const sec = (ms: number | null | undefined) => (typeof ms === 'number' && ms > 0 ? `${(ms / 1000).toFixed(1)}s` : '—')
const shortVer = (v: string | null | undefined) => (v ? v.replace(/^win_/i, '') : '')

type Source = 'valley' | 'typeless'
const SOURCES: SegmentItem<Source>[] = [
  { value: 'valley', label: '山谷' },
  { value: 'typeless', label: 'Typeless' },
]

type DeviceScope = 'all' | 'valley' | 'phone'
const DEVICE_SCOPES: SegmentItem<DeviceScope>[] = [
  { value: 'all', label: '全部' },
  { value: 'valley', label: '电脑' },
  { value: 'phone', label: '手机' },
]

const WEEKS = 53
const WEEKDAYS = ['一', '二', '三', '四', '五', '六', '日']
const SHADES = [0, 26, 48, 74, 100]
const shade = (p: number) => (p ? `color-mix(in oklab, var(--color-brand) ${p}%, var(--color-inset))` : 'var(--color-inset)')

const pad = (n: number) => String(n).padStart(2, '0')
const keyOf = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`
const parseDay = (k: string) => { const [y, m, d] = k.split('-').map(Number); return new Date(y, m - 1, d) }
const addDays = (d: Date, n: number) => { const x = new Date(d); x.setDate(x.getDate() + n); return x }
const dayLabel = (d: Date) => `${d.getMonth() + 1}月${d.getDate()}日 周${WEEKDAYS[(d.getDay() + 6) % 7]}`
const today = () => { const t = new Date(); t.setHours(0, 0, 0, 0); return t }

function duration(ms: number): string {
  const min = Math.round(ms / 60000)
  if (min < 60) return `${min} 分钟`
  return `${Math.floor(min / 60)} 小时 ${min % 60} 分`
}

function streaks(active: Set<string>) {
  const t = today()
  let cur = 0
  let d = active.has(keyOf(t)) ? t : addDays(t, -1)
  while (active.has(keyOf(d))) { cur++; d = addDays(d, -1) }
  let best = 0
  let run = 0
  let prev: Date | null = null
  for (const k of [...active].sort()) {
    const day = parseDay(k)
    run = prev && keyOf(addDays(prev, 1)) === k ? run + 1 : 1
    best = Math.max(best, run)
    prev = day
  }
  return { cur, best }
}

const PRICE_DATE = '2026-12-15'
const HELP = `#### 数据与统计
全部来自本机历史库，山谷与 Typeless 分开统计；口述字数为终稿字数，每分钟字数 = 字数 ÷ 录音时长。

#### 花费与耗时
DeepSeek 花费按 token 与 ${PRICE_DATE} 官网价估算（工作日高峰两倍），以实际账单为准。检测到本机安装 Typeless 时默认展开对比实验室，未安装则默认收起。`

export function InsightsPage() {
  const [config] = useConfig()
  const [data, setData] = useState<DayStat[]>()
  const [latency, setLatency] = useState<LatencyInsights>()
  const [typelessInstalled, setTypelessInstalled] = useState<boolean | null>(null)
  const [error, setError] = useState('')
  const [source, setSource] = useState<Source>('valley')
  const [deviceScope, setDeviceScope] = useState<DeviceScope>('all')
  const [revision, setRevision] = useState(0)

  useEffect(() => {
    if (!isTauri()) return
    const off = listen('history-changed', () => setRevision(n => n + 1))
    void invoke<{ typeless_installed: boolean }>('get_app_info')
      .then((res) => setTypelessInstalled(Boolean(res.typeless_installed)))
      .catch(() => setTypelessInstalled(false))
    return () => { void off.then(fn => fn()) }
  }, [])

  useEffect(() => {
    if (!isTauri()) { setError('请在山谷桌面端查看本机数据'); return }
    let live = true
    Promise.all([
      invoke<DayStat[]>('history_insights'),
      invoke<LatencyInsights>('history_latency'),
    ])
      .then(([daysRes, latRes]) => {
        if (!live) return
        setData(daysRes)
        setLatency(latRes)
        setError('')
      })
      .catch(e => { if (live) setError(String(e)) })
    return () => { live = false }
  }, [revision])

  const matchDevice = useMemo(
    () => (s: DayStat['source']) =>
      deviceScope === 'all' ? (s === 'valley' || s === 'phone') : s === deviceScope,
    [deviceScope],
  )

  const days = useMemo(() => {
    const map = new Map<string, DayStat>()
    for (const d of data ?? []) {
      const match = source === 'typeless' ? d.source === 'typeless' : matchDevice(d.source)
      if (!match) continue
      const prev = map.get(d.day)
      if (!prev) {
        map.set(d.day, { ...d, source: source === 'typeless' ? 'typeless' : 'valley' })
      } else {
        prev.count += d.count
        prev.chars += d.chars
        prev.ms += d.ms
        prev.api_calls += d.api_calls
        prev.prompt += d.prompt
        prev.hit += d.hit
        prev.completion += d.completion
        prev.cost += d.cost
      }
    }
    return map
  }, [data, source, matchDevice])
  const valley = useMemo(() => {
    const map = new Map<string, DayStat>()
    for (const d of data ?? []) {
      if (!matchDevice(d.source)) continue
      const prev = map.get(d.day)
      if (!prev) {
        map.set(d.day, { ...d })
      } else {
        prev.count += d.count
        prev.chars += d.chars
        prev.ms += d.ms
        prev.api_calls += d.api_calls
        prev.prompt += d.prompt
        prev.hit += d.hit
        prev.completion += d.completion
        prev.cost += d.cost
      }
    }
    return [...map.values()]
  }, [data, matchDevice])
  const hasTypelessData = useMemo(() => (data ?? []).some(d => d.source === 'typeless' && d.count > 0), [data])

  const totals = useMemo(() => {
    let chars = 0, ms = 0, n = 0
    for (const d of days.values()) { chars += d.chars; ms += d.ms; n += d.count }
    return { chars, ms, n, wpm: ms > 0 ? chars / (ms / 60000) : 0 }
  }, [days])
  const streak = useMemo(() => streaks(new Set([...days.values()].filter(d => d.count > 0).map(d => d.day))), [days])
  const todayKey = keyOf(today())
  const todayStat = days.get(todayKey)
  const hasPaired = Boolean(latency && latency.paired.count > 0)
  const showLab = hasPaired || config.typeless_mode !== 'off'

  return (
    <div className="bento-stage space-y-4">
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        <h2 className="text-section font-semibold text-ink">洞察</h2>
        <Help title="洞察">{HELP}</Help>
        {streak.cur > 0 && <Tag tone="green">连续 {streak.cur} 天</Tag>}
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {source === 'valley' && (
            <SegmentTrack
              variant="inset"
              compact
              ariaLabel="设备来源"
              items={DEVICE_SCOPES}
              value={deviceScope}
              onChange={setDeviceScope}
            />
          )}
          {hasTypelessData && (
            <SegmentTrack
              variant="inset"
              compact
              ariaLabel="数据来源"
              items={SOURCES}
              value={source}
              onChange={setSource}
            />
          )}
        </div>
      </header>

      {error && (
        <div role="alert" className="card px-5 py-3.5 text-hint text-danger">
          {error}
        </div>
      )}

      {/* 第一排：4 张独立 Bento 核心指标卡 */}
      <div className="grid grid-cols-2 gap-3.5 lg:grid-cols-4">
        <StatCard
          index={0}
          label="口述字数"
          value={data ? count(totals.chars) : '…'}
          meta={todayStat?.chars ? `今日 +${count(todayStat.chars)} 字` : '今日暂无记录'}
          tone="brand"
          roll
        />
        <StatCard
          index={1}
          label="总口述时长"
          value={data ? duration(totals.ms) : '…'}
          meta={todayStat?.ms ? `今日 ${duration(todayStat.ms)}` : '来自本机历史库'}
          roll
        />
        <StatCard
          index={2}
          label="每分钟字数"
          value={data ? count(totals.wpm) : '…'}
          meta="终稿字数 ÷ 录音时长"
          roll
        />
        <StatCard
          index={3}
          label="听写次数"
          value={data ? count(totals.n) : '…'}
          meta={
            todayStat?.count
              ? `今日 ${count(todayStat.count)} 次`
              : source === 'typeless'
                ? 'Typeless 记录'
                : deviceScope === 'valley'
                  ? '电脑记录'
                  : deviceScope === 'phone'
                    ? '手机记录'
                    : '山谷记录'
          }
          roll
        />
      </div>

      {/* 第二排：年度活跃热力图独立卡 */}
      <Heatmap days={days} streak={streak} />

      {/* 第三排：趋势与花费双栏 Bento 卡（视觉重心与高度完全平衡） */}
      <div className="grid gap-4 lg:grid-cols-2">
        <Words30Card days={days} />
        <SpendCard days={valley} />
      </div>

      {/* 第四排：Typeless 对比实验室（检测到已装 Typeless 默认展开，未装默认收起） */}
      {showLab && <LatencyLab data={latency} defaultOpen={typelessInstalled ?? false} />}
    </div>
  )
}

// ------------------------------------------------------------------ 热力图

function Heatmap({ days, streak }: { days: Map<string, DayStat>; streak: { cur: number; best: number } }) {
  const [hover, setHover] = useState<string | null>(null)
  const { cells, months, cuts } = useMemo(() => {
    const t = today()
    const start = addDays(t, -((t.getDay() + 6) % 7) - (WEEKS - 1) * 7)
    const cells = Array.from({ length: WEEKS * 7 }, (_, i) => {
      const date = addDays(start, i)
      return { date, key: keyOf(date), future: date > t }
    })
    const months: Array<{ col: number; label: string }> = []
    for (let w = 0; w < WEEKS; w++) {
      const m = cells[w * 7].date.getMonth()
      if (!w || m !== cells[(w - 1) * 7].date.getMonth()) months.push({ col: w, label: `${m + 1}月` })
    }
    if (months.length > 1 && months[1].col < 3) months.shift()
    const vals = cells.map(c => days.get(c.key)?.chars ?? 0).filter(v => v > 0).sort((a, b) => a - b)
    const q = (p: number) => vals[Math.min(vals.length - 1, Math.floor(p * vals.length))] ?? 0
    return { cells, months, cuts: [q(0.25), q(0.5), q(0.75)] }
  }, [days])

  const level = (v: number) => (v <= 0 ? 0 : 1 + cuts.filter(c => v > c).length)
  const activeInWindow = cells.filter(c => (days.get(c.key)?.count ?? 0) > 0).length
  const hovered = hover ? days.get(hover) : undefined

  return (
    <BentoCard
      index={4}
      title="活跃"
      actions={
        <div className="flex flex-wrap items-center gap-x-5 gap-y-1 text-hint text-muted tabular-nums">
          <span>近一年 <strong className="font-semibold text-ink">{activeInWindow}</strong> 天</span>
          <span>连续 <strong className="font-semibold text-ink">{streak.cur}</strong> 天</span>
          <span>最长 <strong className="font-semibold text-ink">{streak.best}</strong> 天</span>
        </div>
      }
    >
      <div className="flex gap-2.5">
        <div className="grid shrink-0 grid-rows-[auto_repeat(7,minmax(0,1fr))] gap-[3px] pt-px text-meta leading-none text-faint">
          <span className="h-4" />
          {WEEKDAYS.map((w, i) => <span key={w} className="flex items-center">{i % 2 === 0 ? w : ''}</span>)}
        </div>
        <div className="min-w-0 flex-1">
          <div className="relative mb-[3px] h-4 text-meta leading-none text-faint">
            {months.map(m => (
              <span key={m.col} className="absolute top-0" style={{ left: `${(m.col / WEEKS) * 100}%` }}>{m.label}</span>
            ))}
          </div>
          <div
            className="grid gap-[3px]"
            style={{ gridTemplateColumns: `repeat(${WEEKS}, minmax(0, 1fr))`, gridTemplateRows: 'repeat(7, auto)', gridAutoFlow: 'column' }}
            onMouseLeave={() => setHover(null)}
          >
            {cells.map(c => {
              const v = days.get(c.key)?.chars ?? 0
              return (
                <span
                  key={c.key}
                  className={
                    'aspect-square rounded-[4px] transition-transform duration-100 ' +
                    (c.future ? 'invisible ' : '') +
                    (hover === c.key ? 'scale-110 outline-2 outline-offset-1 outline-ink-2' : '')
                  }
                  style={{ background: shade(SHADES[level(v)]) }}
                  onMouseEnter={() => setHover(c.key)}
                  aria-label={`${dayLabel(c.date)}：${count(v)} 字`}
                />
              )
            })}
          </div>
        </div>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-3 text-hint text-muted">
        <span className="mr-auto min-h-[1.5em] tabular-nums">
          {hover
            ? `${dayLabel(parseDay(hover))} · ${hovered ? `${count(hovered.chars)} 字 · ${count(hovered.count)} 次` : '没有记录'}`
            : '悬停任意方格查看当天字数'}
        </span>
        <span className="flex items-center gap-1.5 text-meta">
          更少
          {SHADES.map(p => <span key={p} className="size-3 rounded-[3px]" style={{ background: shade(p) }} />)}
          更多
        </span>
      </div>
    </BentoCard>
  )
}

// ------------------------------------------------------------------ 近 30 天柱状图

function last30(days: Map<string, DayStat> | DayStat[]) {
  const map = days instanceof Map ? days : new Map(days.map(d => [d.day, d]))
  const t = today()
  return Array.from({ length: 30 }, (_, i) => {
    const date = addDays(t, i - 29)
    return { date, stat: map.get(keyOf(date)) }
  })
}

function Bars({
  days,
  value,
  format,
  detail,
  aside,
}: {
  days: Map<string, DayStat> | DayStat[]
  value: (d: DayStat) => number
  format: (v: number) => string
  detail?: (d: DayStat) => string
  aside?: ReactNode
}) {
  const [hover, setHover] = useState<number | null>(null)
  const rows = useMemo(() => last30(days), [days])
  const max = Math.max(0, ...rows.map(r => (r.stat ? value(r.stat) : 0)))
  const h = hover !== null ? rows[hover] : null

  return (
    <div className="flex flex-1 flex-col">
      {aside && <div className="mb-2">{aside}</div>}
      <div className="relative h-36">
        {max > 0 && <span className="absolute top-0 left-0 text-meta text-faint tabular-nums">{format(max)}</span>}
        <div className="absolute inset-x-0 top-0 border-t border-dashed border-line" />
        <div className="absolute inset-0 flex items-end gap-[3px] border-b border-line-strong" onMouseLeave={() => setHover(null)}>
          {rows.map((r, i) => {
            const v = r.stat ? value(r.stat) : 0
            return (
              <div key={i} className="flex h-full flex-1 items-end" onMouseEnter={() => setHover(i)}>
                <div
                  className={
                    'bar-grow w-full rounded-t-[4px] transition-colors duration-150 ' +
                    (hover === i ? 'bg-brand-strong' : 'bg-brand/85 hover:bg-brand-strong')
                  }
                  style={{
                    height: max > 0 && v > 0 ? `max(3px, ${(v / max) * 82}%)` : 0,
                    '--i': i,
                  } as React.CSSProperties}
                />
              </div>
            )
          })}
        </div>
      </div>
      <div className="mt-1.5 flex justify-between text-meta text-faint tabular-nums">
        <span>{rows[0].date.getMonth() + 1}/{rows[0].date.getDate()}</span>
        <span>今天</span>
      </div>
      <p className="mt-1.5 min-h-[1.5em] text-hint text-muted tabular-nums">
        {h ? `${dayLabel(h.date)} · ${h.stat ? format(value(h.stat)) + (detail ? ' · ' + detail(h.stat) : '') : '没有记录'}` : ''}
      </p>
    </div>
  )
}

// ------------------------------------------------------------------ 近 30 天口述字数

function Words30Card({ days }: { days: Map<string, DayStat> }) {
  const s = useMemo(() => {
    const rows = last30(days)
    let total = 0, active = 0, peak = 0, n = 0
    for (const r of rows) {
      if (!r.stat || !r.stat.chars) continue
      total += r.stat.chars
      n += r.stat.count
      active++
      if (r.stat.chars > peak) peak = r.stat.chars
    }
    return { total, active, avg: active > 0 ? total / active : 0, peak, n }
  }, [days])

  return (
    <BentoCard
      index={5}
      title="近 30 天口述字数"
      actions={s.n > 0 ? <Tag tone="green">{count(s.n)} 次</Tag> : undefined}
      bodyClassName="flex flex-col gap-3"
    >
      <Bars
        days={days}
        value={d => d.chars}
        format={v => count(v) + ' 字'}
        detail={d => `${count(d.count)} 次 · ${duration(d.ms)}`}
      />
      <div className="grid grid-cols-3 gap-2.5">
        <Stat label="30 天合计" value={count(s.total)} tone="brand" roll />
        <Stat label="活跃日均" value={s.active ? count(s.avg) : '—'} roll />
        <Stat label="单日峰值" value={s.peak ? count(s.peak) : '—'} roll />
      </div>
      <p className="text-meta text-muted tabular-nums">
        近 30 天共活跃 {s.active} 天 · 平均每天 {s.active ? (s.n / s.active).toFixed(1) : '0'} 次口述
      </p>
    </BentoCard>
  )
}

// ------------------------------------------------------------------ DeepSeek 花费

function SpendCard({ days }: { days: DayStat[] }) {
  const s = useMemo(() => {
    const month = keyOf(today()).slice(0, 7)
    let total = 0, monthCost = 0, calls = 0, prompt = 0, hit = 0, completion = 0
    for (const d of days) {
      total += d.cost; calls += d.api_calls; prompt += d.prompt; hit += d.hit; completion += d.completion
      if (d.day.startsWith(month)) monthCost += d.cost
    }
    return { total, monthCost, calls, prompt, hit, completion }
  }, [days])

  const hitRate = s.prompt > 0 ? Math.round((s.hit / s.prompt) * 100) : 0

  return (
    <BentoCard
      index={6}
      title="DeepSeek 花费"
      actions={s.calls > 0 ? <Tag tone="blue">累计 {yuan(s.total)}</Tag> : undefined}
      bodyClassName="flex flex-col gap-3"
    >
      {!s.calls ? (
        <Empty className="min-h-44">还没有用量记录。使用整理模式后，这里会显示 token 与估算花费。</Empty>
      ) : (
        <>
          <Bars
            days={days}
            value={d => d.cost}
            format={yuan}
            detail={d => `${count(d.api_calls)} 次 · ${count(d.prompt + d.completion)} token`}
          />
          <div className="grid grid-cols-3 gap-2.5">
            <Stat label="本月" value={yuan(s.monthCost)} tone="brand" roll />
            <Stat label="每次平均" value={yuan(s.total / s.calls)} roll />
            <Stat label="缓存命中" value={s.prompt ? hitRate + '%' : '—'} roll />
          </div>
          {s.prompt > 0 && (
            <div className="space-y-1.5">
              <div className="h-1.5 overflow-hidden rounded-full bg-inset">
                <div
                  className="h-full rounded-full bg-brand transition-[width] duration-500 ease-[var(--ease-out)]"
                  style={{ width: `${hitRate}%` }}
                />
              </div>
              <p className="text-meta text-muted tabular-nums">
                {count(s.calls)} 次整理 · 输入 {count(s.prompt)} / 输出 {count(s.completion)} token
              </p>
            </div>
          )}
        </>
      )}
    </BentoCard>
  )
}

// ------------------------------------------------------------------ Typeless 对比实验室

const LAB_STORAGE_KEY = 'valley.insights.labOpen.v3'

function readSavedLabOpen(): boolean | null {
  try {
    const raw = localStorage.getItem(LAB_STORAGE_KEY)
    return raw === null ? null : JSON.parse(raw) === true
  } catch {
    return null
  }
}

function LatencyLab({ data, defaultOpen }: { data?: LatencyInsights; defaultOpen: boolean }) {
  const [override, setOverride] = useState<boolean | null>(readSavedLabOpen)
  const open = override ?? defaultOpen
  const toggleOpen = () => {
    const next = !open
    setOverride(next)
    try { localStorage.setItem(LAB_STORAGE_KEY, JSON.stringify(next)) } catch {}
  }
  const [scope, setScope] = useState<LatencyScope>('paired')
  const [hover, setHover] = useState<number | null>(null)

  const hasAny = Boolean(data && (data.paired.count > 0 || data.days.some(d => d.valley_count > 0 || d.typeless_count > 0)))
  const effectiveScope: LatencyScope = data && data.paired.count === 0 ? 'all' : scope

  const rows = useMemo(() => {
    const map = new Map((data?.days ?? []).map(d => [d.day, d]))
    const t = today()
    return Array.from({ length: 30 }, (_, i) => {
      const date = addDays(t, i - 29)
      return { date, stat: map.get(keyOf(date)) }
    })
  }, [data])

  const values = useMemo(
    () =>
      rows.map(r => {
        const s = r.stat
        if (!s) return { v: 0, t: 0 }
        return effectiveScope === 'paired'
          ? { v: s.paired_valley_med_ms ?? 0, t: s.paired_typeless_med_ms ?? 0 }
          : { v: s.valley_med_ms ?? 0, t: s.typeless_med_ms ?? 0 }
      }),
    [rows, effectiveScope],
  )
  const maxMs = Math.max(0, ...values.flatMap(x => [x.v, x.t]))

  if (!data) return null
  const p = data.paired
  const winRate = p.count > 0 ? Math.round((p.valley_wins / p.count) * 100) + '%' : '—'
  // 全部历史会盖住最近的变化，所以主看近 7 天，全部只作参照。
  const week = rows.slice(-7).reduce(
    (a, r) => ({ n: a.n + (r.stat?.paired_count ?? 0), wins: a.wins + (r.stat?.paired_valley_wins ?? 0) }),
    { n: 0, wins: 0 },
  )
  const weekRate = week.n > 0 ? Math.round((week.wins / week.n) * 100) + '%' : '—'
  const h = hover !== null ? rows[hover] : null
  const hs = h?.stat

  const summaryLine = p.count > 0
    ? `同句双录 ${count(p.count)} 对 · 山谷中位数 ${sec(p.valley_med_ms)} vs Typeless ${sec(p.typeless_med_ms)} · 山谷更快：近 7 天 ${weekRate}，全部 ${winRate}`
    : '按需展开查看山谷与 Typeless 历史转录耗时对比'

  const hoverSummary = () => {
    if (!h) {
      if (p.count > 0) {
        return `同句双录 ${count(p.count)} 对（山谷快 ${p.valley_wins} · 持平 ${p.ties} · Typeless 快 ${p.typeless_wins}） · P90：山谷 ${sec(p.valley_p90_ms)} / Typeless ${sec(p.typeless_p90_ms)}`
      }
      return '在历史页开启「双录实验室」并同步 Typeless 后，可按同句双录对比'
    }
    if (!hs) return `${dayLabel(h.date)} · 没有耗时记录`
    const ver = shortVer(hs.typeless_version)
    const verText = ver ? ` · ${ver}` : ''
    if (effectiveScope === 'paired') {
      if (!hs.paired_count) return `${dayLabel(h.date)} · 当天没有双录配对`
      const split = hs.valley_asr_med_ms && hs.valley_polish_med_ms
        ? `（识别 ${sec(hs.valley_asr_med_ms)} + 整理 ${sec(hs.valley_polish_med_ms)}）`
        : ''
      return `${dayLabel(h.date)} · 同句 ${hs.paired_count} 对（山谷快 ${hs.paired_valley_wins} · 持平 ${hs.paired_ties} · Typeless 快 ${hs.paired_typeless_wins}） · 山谷 ${sec(hs.paired_valley_med_ms)}${split} · Typeless ${sec(hs.paired_typeless_med_ms)}${verText}`
    }
    const parts: string[] = []
    if (hs.valley_count > 0) {
      const split = hs.valley_asr_med_ms && hs.valley_polish_med_ms
        ? `，识别 ${sec(hs.valley_asr_med_ms)} + 整理 ${sec(hs.valley_polish_med_ms)}`
        : ''
      parts.push(`山谷 ${sec(hs.valley_med_ms)}（${hs.valley_count} 次${split}）`)
    }
    if (hs.typeless_count > 0) {
      parts.push(`Typeless ${sec(hs.typeless_med_ms)}（${hs.typeless_count} 次${verText}）`)
    }
    return parts.length ? `${dayLabel(h.date)} · ${parts.join(' · ')}` : `${dayLabel(h.date)} · 没有耗时记录`
  }

  return (
    <section className="card stagger-in px-5 py-4 lg:px-6" style={{ '--i': 7 } as React.CSSProperties}>
      <div className="flex flex-wrap items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-label font-semibold text-ink">Typeless 对比实验室</h3>
            <Tag>实验视角</Tag>
          </div>
          <p className="mt-0.5 truncate text-hint text-muted tabular-nums">{summaryLine}</p>
        </div>
        <ActionButton
          icon={<HugeiconsIcon icon={open ? ArrowUp01Icon : ArrowDown01Icon} />}
          onClick={toggleOpen}
        >
          {open ? '收起实验室' : '展开实验室'}
        </ActionButton>
      </div>

      {open && (
        <div className="rise-in mt-4 space-y-4 border-t border-line pt-4">
          {!hasAny ? (
            <Empty>还没有可对比的耗时记录。完成听写或同步 Typeless 历史后，这里会显示双方耗时与近 30 天趋势。</Empty>
          ) : (
            <>
              <div className="flex flex-wrap items-center gap-3">
                <div className="flex items-center gap-3 text-meta text-muted">
                  <span className="flex items-center gap-1.5">
                    <span className="size-2.5 rounded-[3px] bg-brand/85" />
                    山谷
                  </span>
                  <span className="flex items-center gap-1.5">
                    <span className="size-2.5 rounded-[3px] bg-sky/75" />
                    Typeless
                  </span>
                </div>
                {p.count > 0 && (
                  <div className="ml-auto">
                    <SegmentTrack
                      variant="inset"
                      compact
                      ariaLabel="耗时统计范围"
                      items={LATENCY_SCOPES}
                      value={effectiveScope}
                      onChange={(v) => { setScope(v); setHover(null) }}
                    />
                  </div>
                )}
              </div>

              {p.count > 0 && (
                <>
                  <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
                    <Stat label="山谷中位数" value={sec(p.valley_med_ms)} tone="brand" roll />
                    <Stat label="Typeless 中位数" value={sec(p.typeless_med_ms)} roll />
                    <Stat label={`近 7 天山谷更快（${count(week.n)} 对）`} value={weekRate} roll />
                    <Stat
                      label="识别 + 整理"
                      value={p.valley_asr_med_ms || p.valley_polish_med_ms ? `${sec(p.valley_asr_med_ms)} + ${sec(p.valley_polish_med_ms)}` : '—'}
                      roll
                    />
                  </div>

                  <div className="grid gap-3 md:grid-cols-3">
                    {p.buckets.map(b => (
                      <div key={b.label} className="well flex items-baseline justify-between gap-2 px-4 py-2.5 tabular-nums">
                        <div>
                          <div className="text-meta text-muted">{b.label}</div>
                          <div className="mt-0.5 flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-hint">
                            <span className="font-semibold text-brand-strong">山谷 {sec(b.valley_med_ms)}</span>
                            <span className="text-faint">vs</span>
                            <span className="font-semibold text-ink-2">Typeless {sec(b.typeless_med_ms)}</span>
                          </div>
                        </div>
                        <span className="shrink-0 text-meta text-faint">{b.count} 对</span>
                      </div>
                    ))}
                  </div>
                </>
              )}

              <div className="flex flex-col">
                <div className="relative h-36">
                  {maxMs > 0 && <span className="absolute top-0 left-0 text-meta text-faint tabular-nums">{sec(maxMs)}</span>}
                  <div className="absolute inset-x-0 top-0 border-t border-dashed border-line" />
                  <div className="absolute inset-0 flex items-end gap-[3px] border-b border-line-strong" onMouseLeave={() => setHover(null)}>
                    {values.map((item, i) => {
                      const active = hover === i
                      return (
                        <div key={i} className="flex h-full flex-1 items-end gap-px" onMouseEnter={() => setHover(i)}>
                          <div
                            className={'flex-1 rounded-t-[3px] transition-colors ' + (active ? 'bg-brand-strong' : 'bg-brand/85')}
                            style={{ height: maxMs > 0 && item.v > 0 ? `max(2px, ${(item.v / maxMs) * 82}%)` : 0 }}
                          />
                          <div
                            className={'flex-1 rounded-t-[3px] transition-colors ' + (active ? 'bg-sky' : 'bg-sky/55')}
                            style={{ height: maxMs > 0 && item.t > 0 ? `max(2px, ${(item.t / maxMs) * 82}%)` : 0 }}
                          />
                        </div>
                      )
                    })}
                  </div>
                </div>
                <div className="mt-1 hidden gap-[3px] text-center text-meta text-faint tabular-nums md:flex">
                  {rows.map((r, i) => (
                    <span key={i} className={'min-w-0 flex-1 ' + (hover === i ? 'text-ink' : '')}>
                      {(effectiveScope === 'paired' ? r.stat?.paired_count : r.stat?.valley_count) || ''}
                    </span>
                  ))}
                </div>
                <div className="mt-1 flex justify-between text-meta text-faint tabular-nums">
                  <span>{rows[0].date.getMonth() + 1}/{rows[0].date.getDate()}</span>
                  <span>近 30 天每天中位数，柱下是当天{effectiveScope === 'paired' ? '双录对数' : '山谷条数'}</span>
                  <span>今天</span>
                </div>
                <p className="mt-1.5 min-h-[1.5em] text-hint text-muted tabular-nums">{hoverSummary()}</p>
              </div>
            </>
          )}
        </div>
      )}
    </section>
  )
}
