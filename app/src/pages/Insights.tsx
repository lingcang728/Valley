// 洞察：口述字数、时长、活跃热力图、近 30 天趋势和 DeepSeek 花费。数字全部来自本机历史库，不估、不编。
import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowLeft02Icon } from '@hugeicons/core-free-icons'
import { count, yuan } from '@/lib/usage'
import { CardButton, CardTabs, Help, Stat } from './ui'

interface DayStat {
  day: string
  source: 'valley' | 'typeless'
  count: number
  chars: number
  ms: number
  api_calls: number
  prompt: number
  hit: number
  completion: number
  cost: number
}

type Source = 'valley' | 'typeless'
const SOURCES = [
  { value: 'valley', label: '山谷' },
  { value: 'typeless', label: 'Typeless' },
] as const

const WEEKS = 53
const WEEKDAYS = ['一', '二', '三', '四', '五', '六', '日']
/** 热力图五档：0 是空底，1~4 由底色向山谷绿过渡（只用主题 token）。 */
const SHADES = [0, 28, 50, 75, 100]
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
const HELP = `#### 数据从哪来
全部来自本机历史库：山谷自己的听写，以及同步进来的 Typeless 记录。上面的标签切换看哪一边；开着「Typeless 当老师」时，两边记的是同一段话。

#### 怎么算
- **口述字数**：终稿的字数（含标点）。
- **每分钟字数**：口述字数 ÷ 录音总时长。
- **连续天数**：到今天（今天还没说就到昨天）为止，每天都有记录的天数。

#### DeepSeek 花费
每次深度润色后按 DeepSeek 返回的 token 数和官网价格估算（价格表核对于 ${PRICE_DATE}）。缓存命中、未命中、输出分开计价；北京时间工作日 9–12 点、14–18 点按高峰价（闲时两倍）。法定节假日官网算闲时，这里仍按高峰算，所以节假日会偏高。实际扣费以 DeepSeek 后台账单为准。这项从本版开始记录，之前的听写没有用量数据。`

export function InsightsPage({ back }: { back: () => void }) {
  const [data, setData] = useState<DayStat[]>()
  const [error, setError] = useState('')
  const [source, setSource] = useState<Source>('valley')
  const [revision, setRevision] = useState(0)

  useEffect(() => {
    if (!isTauri()) return
    const off = listen('history-changed', () => setRevision(n => n + 1))
    return () => { void off.then(fn => fn()) }
  }, [])

  useEffect(() => {
    if (!isTauri()) { setError('请在山谷桌面端查看本机数据'); return }
    let live = true
    invoke<DayStat[]>('history_insights')
      .then(r => { if (live) { setData(r); setError('') } })
      .catch(e => { if (live) setError(String(e)) })
    return () => { live = false }
  }, [revision])

  const days = useMemo(() => new Map((data ?? []).filter(d => d.source === source).map(d => [d.day, d])), [data, source])
  const valley = useMemo(() => (data ?? []).filter(d => d.source === 'valley'), [data])

  const totals = useMemo(() => {
    let chars = 0, ms = 0, n = 0
    for (const d of days.values()) { chars += d.chars; ms += d.ms; n += d.count }
    return { chars, ms, n, wpm: ms > 0 ? chars / (ms / 60000) : 0 }
  }, [days])
  const streak = useMemo(() => streaks(new Set([...days.values()].filter(d => d.count > 0).map(d => d.day))), [days])

  return (
    <section className="card mx-auto my-5 flex min-h-0 w-[min(1060px,95%)] flex-1 flex-col px-5 py-4 lg:px-8 lg:py-6">
      <header className="mb-3 flex flex-wrap items-center gap-2">
        <CardButton className="!size-8 !px-0" aria-label="返回听写" onClick={back}>
          <HugeiconsIcon icon={ArrowLeft02Icon} />
        </CardButton>
        <h2 className="ml-1 text-section font-semibold">洞察</h2>
        <Help title="洞察">{HELP}</Help>
        <div className="ml-auto">
          <CardTabs size="sm" aria-label="数据来源" options={SOURCES} value={source} onValueChange={v => setSource(v as Source)} />
        </div>
      </header>

      {error && <p role="alert" className="py-2 text-hint text-danger">{error}</p>}

      <div className="min-h-0 flex-1 space-y-6 overflow-y-auto pr-2 pb-2">
        <div className="grid grid-cols-2 gap-3 md:grid-cols-4">
          <Stat label="口述字数" value={data ? count(totals.chars) : '…'} tone="brand" />
          <Stat label="总口述时长" value={data ? duration(totals.ms) : '…'} />
          <Stat label="每分钟字数" value={data ? count(totals.wpm) : '…'} />
          <Stat label="听写次数" value={data ? count(totals.n) : '…'} />
        </div>

        <Heatmap days={days} streak={streak} />

        <div className="grid gap-6 lg:grid-cols-2">
          <Bars
            title="近 30 天口述字数"
            days={days}
            value={d => d.chars}
            format={v => count(v) + ' 字'}
            detail={d => `${count(d.count)} 次 · ${duration(d.ms)}`}
          />
          <Spend days={valley} />
        </div>

      </div>
    </section>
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
    // 每个月第一次出现的那一列标月份。
    const months: Array<{ col: number; label: string }> = []
    for (let w = 0; w < WEEKS; w++) {
      const m = cells[w * 7].date.getMonth()
      if (!w || m !== cells[(w - 1) * 7].date.getMonth()) months.push({ col: w, label: `${m + 1}月` })
    }
    if (months.length > 1 && months[1].col < 3) months.shift()
    // 档位按有记录那些天的四分位切，个人的多与少才看得出来。
    const vals = cells.map(c => days.get(c.key)?.chars ?? 0).filter(v => v > 0).sort((a, b) => a - b)
    const q = (p: number) => vals[Math.min(vals.length - 1, Math.floor(p * vals.length))] ?? 0
    return { cells, months, cuts: [q(0.25), q(0.5), q(0.75)] }
  }, [days])

  const level = (v: number) => (v <= 0 ? 0 : 1 + cuts.filter(c => v > c).length)
  const activeInWindow = cells.filter(c => (days.get(c.key)?.count ?? 0) > 0).length
  const hovered = hover ? days.get(hover) : undefined

  return (
    <section>
      <div className="mb-3 flex flex-wrap items-baseline gap-x-6 gap-y-1">
        <h3 className="text-label font-semibold">活跃</h3>
        <span className="text-hint text-muted">近一年 <b className="font-semibold text-ink tabular-nums">{activeInWindow}</b> 天</span>
        <span className="text-hint text-muted">连续 <b className="font-semibold text-ink tabular-nums">{streak.cur}</b> 天</span>
        <span className="text-hint text-muted">最长连续 <b className="font-semibold text-ink tabular-nums">{streak.best}</b> 天</span>
      </div>
      <div className="flex gap-2">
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
                  className={'aspect-square rounded-[3px] ' + (c.future ? 'invisible' : '') + (hover === c.key ? ' outline-2 outline-offset-1 outline-ink-2' : '')}
                  style={{ background: shade(SHADES[level(v)]) }}
                  onMouseEnter={() => setHover(c.key)}
                  aria-label={`${dayLabel(c.date)}：${count(v)} 字`}
                />
              )
            })}
          </div>
        </div>
      </div>
      <div className="mt-2.5 flex flex-wrap items-center gap-3 text-hint text-muted">
        <span className="mr-auto min-h-[1.5em] tabular-nums">
          {hover
            ? `${dayLabel(parseDay(hover))} · ${hovered ? `${count(hovered.chars)} 字 · ${count(hovered.count)} 次` : '没有记录'}`
            : ''}
        </span>
        <span className="flex items-center gap-1 text-meta">
          更少
          {SHADES.map(p => <span key={p} className="size-3 rounded-[3px]" style={{ background: shade(p) }} />)}
          更多
        </span>
      </div>
    </section>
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
  title,
  days,
  value,
  format,
  detail,
  aside,
}: {
  title: string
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
    <section className="flex flex-col">
      <div className="mb-3 flex items-baseline gap-3">
        <h3 className="text-label font-semibold">{title}</h3>
        {aside}
      </div>
      <div className="relative h-36">
        {max > 0 && <span className="absolute top-0 left-0 text-meta text-faint tabular-nums">{format(max)}</span>}
        <div className="absolute inset-x-0 top-0 border-t border-dashed border-line" />
        <div className="absolute inset-0 flex items-end gap-[2px] border-b border-line-strong" onMouseLeave={() => setHover(null)}>
          {rows.map((r, i) => {
            const v = r.stat ? value(r.stat) : 0
            return (
              <div key={i} className="flex h-full flex-1 items-end" onMouseEnter={() => setHover(i)}>
                <div
                  className={'w-full rounded-t-[4px] ' + (hover === i ? 'bg-brand-strong' : 'bg-brand')}
                  style={{ height: max > 0 && v > 0 ? `max(2px, ${(v / max) * 82}%)` : 0 }}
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
      <p className="mt-1 min-h-[1.55em] text-hint text-muted tabular-nums">
        {h ? `${dayLabel(h.date)} · ${h.stat ? format(value(h.stat)) + (detail ? ' · ' + detail(h.stat) : '') : '没有记录'}` : ''}
      </p>
    </section>
  )
}

// ------------------------------------------------------------------ Typeless 老师

const TEACHER_HELP = `#### 怎么算
只算开着「Typeless 当老师」的山谷听写。

- **每千字修正**：老师在输入框里就地换掉的处数 ÷ 这些听写的字数 × 1000。
- **每千字音近差异**：老师挑出的读音对得上的不同处（换了的加只记成提示的）。删口癖、换说法、分段不算。
- **改回拉黑**：老师换过、被你改回去的写法，以后不再换。

#### 什么时候可以关掉 Typeless
连续 4 周每千字修正低于 1 处，就说明山谷自己听对了，老师可以退休。`

const per1k = (n: number, chars: number) => (chars > 0 ? (n / chars) * 1000 : 0)
const oneDecimal = (v: number) => v.toFixed(1)

// ------------------------------------------------------------------ DeepSeek 花费

function Spend({ days }: { days: DayStat[] }) {
  const s = useMemo(() => {
    const month = keyOf(today()).slice(0, 7)
    let total = 0, monthCost = 0, calls = 0, prompt = 0, hit = 0, completion = 0
    for (const d of days) {
      total += d.cost; calls += d.api_calls; prompt += d.prompt; hit += d.hit; completion += d.completion
      if (d.day.startsWith(month)) monthCost += d.cost
    }
    return { total, monthCost, calls, prompt, hit, completion }
  }, [days])

  if (!s.calls) {
    return (
      <section className="flex flex-col">
        <h3 className="mb-3 text-label font-semibold">DeepSeek 花费</h3>
        <div className="well flex flex-1 items-center justify-center px-6 py-10 text-center text-body text-muted">
          还没有用量记录。用一次深度润色，这里就会出现 token 和花费。
        </div>
      </section>
    )
  }

  return (
    <div className="flex flex-col gap-3">
      <Bars
        title="DeepSeek 花费"
        days={days}
        value={d => d.cost}
        format={yuan}
        detail={d => `${count(d.api_calls)} 次 · ${count(d.prompt + d.completion)} token`}
      />
      <div className="grid grid-cols-3 gap-3">
        <Stat label="本月" value={yuan(s.monthCost)} tone="brand" />
        <Stat label="每次平均" value={yuan(s.total / s.calls)} />
        <Stat label="缓存命中" value={s.prompt ? Math.round((s.hit / s.prompt) * 100) + '%' : '—'} />
      </div>
      <p className="text-hint text-muted tabular-nums">
        累计 {yuan(s.total)} · {count(s.calls)} 次 · 输入 {count(s.prompt)} / 输出 {count(s.completion)} token
      </p>
    </div>
  )
}
