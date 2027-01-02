// 录音纪要：录一段会议（或导入音视频），边听边写成图文纪要。图文块的画法来自 Taplog 的 Intelligent UI。
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type MouseEvent, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { SegmentTrack, type SegmentItem } from '@alightjs/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowLeft01Icon, Copy01Icon, Delete02Icon, FileImportIcon, Mic01Icon, PauseIcon, PlayIcon, RefreshIcon, StopIcon } from '@hugeicons/core-free-icons'
import { toast } from '@/components/Toast'
import { isTauri } from '@/lib/config'
import { yuan } from '@/lib/usage'
import { ActionButton, Empty, Help, SelectMenu, Tag, useStored } from './ui'

const Block = lazy(() => import('@/intelligent-ui/IntelligentBlock').then((m) => ({ default: m.IntelligentBlock })))

/** 在手机包里：录音走手机麦克风，转写和写纪要由配对的电脑来做。 */
const phone = import.meta.env.MODE === 'phone'

type Range = [number, number]
interface Head {
  id: string
  title: string
  created: number
  ms: number
  state: 'recording' | 'working' | 'done'
  source: 'record' | 'import' | 'phone' | 'review'
  note: string
  brief: string
  cost: number
  paused: boolean
  percent: number
}
interface Line { id: number; a: number; b: number; text: string }
interface NoteBlock {
  id: number
  section: string
  title: string
  topic: string
  sources: { s: Range; kind: string }[]
  ui: string
  plain: { text: string; s: Range | null }[]
}
interface Item { text: string; who: string; due: string; s: Range | null }
interface Full extends Head {
  sentences: Line[]
  blocks: NoteBlock[]
  summary: { title: string; brief: string; points: Item[]; decisions: Item[]; todos: Item[]; questions: Item[] } | null
  noted: number
  missed: number
  audio: boolean
  can_write: boolean
}

const SOURCES = [
  { value: 'both', label: '麦克风和电脑声音' },
  { value: 'mic', label: '只录麦克风' },
  { value: 'system', label: '只录电脑声音' },
]
/** 把听写历史写成回顾：从今天往前数几天。 */
const REVIEWS = [
  { value: '1', label: '今天' },
  { value: '7', label: '最近 7 天' },
  { value: '30', label: '最近 30 天' },
]
const VIEWS: SegmentItem<'note' | 'text'>[] = [
  { value: 'note', label: '纪要' },
  { value: 'text', label: '转写' },
]

const SAID: typeof VIEWS = [VIEWS[0], { value: 'text', label: '原话' }]

const PHONE_HELP = `#### 在手机上录
锁屏、切到别的应用都会接着录。录之前，请先告诉在场的人。

#### 纪要在电脑上写
回到家里 Wi-Fi、电脑开着山谷时，录音会自动送到配对的电脑，转写并写成纪要，写好再传回手机。在外面时先存着，不会丢。

#### 两端都有
电脑上录的纪要也会出现在这里。电脑上删掉的，手机跟着删；手机上删掉的，电脑那份还在。`

const HELP = `#### 录什么
线上会议选「麦克风和电脑声音」，自己和对方的话都录得到。面对面开会选「只录麦克风」。录之前，请先告诉在场的人。

#### 写纪要
声音只留在这台电脑上，在本机转写。转写出来的文字会发给 DeepSeek 写成纪要，大约两三分钟写一块。没填 Key，或者模式选了「忠实听写」，就只转写。

#### 听写不受影响
录着的时候照样可以按说话键听写，那几句不会录进纪要。

#### 导入
也可以把录音或视频文件拖进来。

#### 回顾听写
把这段时间在电脑和手机上说过的话，按事情理成一份回顾。选了天数才开始，这些文字会发给 DeepSeek。`

function clock(ms: number) {
  const s = Math.max(0, Math.floor(ms / 1000))
  const mm = String(Math.floor(s / 60) % 60).padStart(2, '0')
  const ss = String(s % 60).padStart(2, '0')
  return s >= 3600 ? `${Math.floor(s / 3600)}:${mm}:${ss}` : `${mm}:${ss}`
}
function when(at: number) {
  const d = new Date(at)
  const t = d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
  return `${d.getMonth() + 1}月${d.getDate()}日 ${t}`
}
const nameOf = (m: Head) => m.title || (m.state === 'recording' ? '正在录音' : m.source === 'review' ? `${when(m.created)}的回顾` : `${when(m.created)}的录音`)
/** 回顾没有声音，句子记的是真实时刻。 */
const stamp = (m: Head, ms: number) => (m.source === 'review' ? when(ms) : clock(ms))
const length = (m: Head) => (m.source === 'review' ? '' : ` · ${clock(m.ms)}`)
const copy = (text: string) => (phone ? invoke('copy', { text }) : navigator.clipboard.writeText(text))
const say = (e: unknown) => toast(String(e))

function Status({ m }: { m: Head }) {
  if (m.state === 'recording') return <Tag tone="red">{m.paused ? '已暂停' : '正在录'}</Tag>
  if (phone && m.state === 'done' && !m.brief && !m.note && m.source === 'phone' && !('updated' in m)) return <Tag>等电脑来写</Tag>
  if (m.state === 'working') return <Tag tone="green">{m.percent > 0 && m.percent < 100 ? `转写中 ${m.percent}%` : '正在写'}</Tag>
  return null
}

/** 录着的时候：时间、音量、暂停和结束。 */
function Recorder({ m }: { m: Head }) {
  const [now, setNow] = useState<{ level: number; ms: number }>({ level: 0, ms: m.ms })
  const bar = useRef<HTMLDivElement | null>(null)
  useEffect(() => {
    const t = setInterval(() => {
      void invoke<[number, number] | null>('minutes_level', { id: m.id }).then((v) => {
        if (!v) return
        if (bar.current) bar.current.style.transform = `scaleX(${Math.min(1, Math.sqrt(v[0]) * 1.15)})`
        setNow((o) => (Math.floor(o.ms / 1000) === Math.floor(v[1] / 1000) ? o : { level: v[0], ms: v[1] }))
      }).catch(() => {})
    }, 120)
    return () => clearInterval(t)
  }, [m.id])
  return (
    <div className="flex flex-wrap items-center gap-4">
      <span className={`size-2.5 rounded-full bg-danger ${m.paused ? 'opacity-35' : ''}`} aria-hidden="true" />
      <span className="display-num text-display font-semibold tabular-nums">{clock(now.ms)}</span>
      <div className="well h-2 min-w-32 flex-1 overflow-hidden rounded-full" role="presentation">
        <div ref={bar} className="h-full origin-left rounded-full bg-brand transition-transform duration-100" style={{ transform: 'scaleX(0)' }} />
      </div>
      <ActionButton size="md" icon={<HugeiconsIcon icon={m.paused ? PlayIcon : PauseIcon} />} onClick={() => void invoke('minutes_pause', { id: m.id, on: !m.paused }).catch(say)}>
        {m.paused ? '继续' : '暂停'}
      </ActionButton>
      <ActionButton size="md" tone="primary" icon={<HugeiconsIcon icon={StopIcon} />} onClick={() => void invoke('minutes_stop', { id: m.id }).catch(say)}>
        结束
      </ActionButton>
    </div>
  )
}

/** 原声。点纪要里的一处，就从那句话开始放。 */
function usePlayer(id: string, ready: boolean) {
  const el = useRef<HTMLAudioElement | null>(null)
  const url = useRef('')
  const [at, setAt] = useState(0)
  const [on, setOn] = useState(false)
  useEffect(() => () => {
    el.current?.pause()
    el.current = null
    if (url.current) URL.revokeObjectURL(url.current)
    url.current = ''
  }, [id])
  const open = useCallback(async () => {
    if (el.current) return el.current
    const bytes = await invoke<ArrayBuffer>('minutes_audio', { id })
    url.current = URL.createObjectURL(new Blob([bytes], { type: 'audio/mp4' }))
    const a = new Audio(url.current)
    a.ontimeupdate = () => setAt(a.currentTime * 1000)
    a.onplay = () => setOn(true)
    a.onpause = () => setOn(false)
    el.current = a
    return a
  }, [id])
  const seek = useCallback(async (ms: number) => {
    if (!ready) return
    try {
      const a = await open()
      a.currentTime = ms / 1000
      setAt(ms)
      await a.play()
    } catch (e) { say(e) }
  }, [open, ready])
  const toggle = useCallback(async () => {
    try {
      const a = await open()
      if (a.paused) await a.play()
      else a.pause()
    } catch (e) { say(e) }
  }, [open])
  return { at, on, seek, toggle }
}

function Player({ ms, p }: { ms: number; p: ReturnType<typeof usePlayer> }) {
  return (
    <div className="flex min-w-64 flex-1 items-center gap-3">
      <ActionButton iconOnly aria-label={p.on ? '暂停' : '播放原声'} icon={<HugeiconsIcon icon={p.on ? PauseIcon : PlayIcon} />} onClick={() => void p.toggle()} />
      <input type="range" aria-label="播放位置" className="minutes-seek min-w-0 flex-1" style={{ '--at': `${(Math.min(p.at, ms) / Math.max(1, ms)) * 100}%` } as CSSProperties} min={0} max={Math.max(1, ms)} step={200} value={Math.min(p.at, ms)} onChange={(e) => void p.seek(Number(e.target.value))} />
      <span className="text-meta text-muted tabular-nums">{clock(p.at)} / {clock(ms)}</span>
    </div>
  )
}

function Group({ title, items, jump }: { title: string; items: Item[]; jump: (s: Range | null) => void }) {
  if (!items.length) return null
  return (
    <section className="space-y-1.5">
      <h3 className="text-label font-semibold text-ink">{title}</h3>
      <ul className="-mx-2.5 space-y-1">
        {items.map((i, n) => (
          <li key={n}>
            <button type="button" disabled={!i.s} onClick={() => jump(i.s)} className="w-full rounded-lg px-2.5 py-1 text-left text-body text-ink-2 enabled:cursor-pointer enabled:hover:bg-ink/5">
              {i.who && !i.text.includes(i.who) && <span className="font-semibold text-ink">{i.who}：</span>}
              {i.text}
              {i.due && !i.text.includes(i.due) && <span className="text-muted">（{i.due}）</span>}
            </button>
          </li>
        ))}
      </ul>
    </section>
  )
}

/** 一份纪要写成 Markdown，复制出去用。 */
function markdown(d: Full): string {
  const list = (t: string, items: Item[] = [], box = false) =>
    items.length ? `\n## ${t}\n\n${items.map((i) => `- ${box ? '[ ] ' : ''}${i.who && !i.text.includes(i.who) ? `${i.who}：` : ''}${i.text}${i.due && !i.text.includes(i.due) ? `（${i.due}）` : ''}`).join('\n')}\n` : ''
  const s = d.summary
  return [
    `# ${nameOf(d)}\n\n${when(d.created)}${length(d)}\n`,
    s?.brief ? `\n${s.brief}\n` : '',
    list('要点', s?.points), list('决定', s?.decisions), list('待办', s?.todos, true), list('还没定', s?.questions),
    d.blocks.length ? `\n## 详细\n${d.blocks.map((b) => `${b.section ? `\n### ${b.section}\n` : ''}\n**${b.title}**\n\n${b.plain.map((p) => `- ${p.text}`).join('\n')}\n`).join('')}` : '',
  ].join('')
}

function Detail({ id, rev, back }: { id: string; rev: number; back: () => void }) {
  const [d, setD] = useState<Full | null>(null)
  const [view, setView] = useState<'note' | 'text'>('note')
  const [title, setTitle] = useState<string | null>(null)
  const [sure, setSure] = useState(false)
  const player = usePlayer(id, !!d?.audio)
  const root = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    let dead = false
    void invoke<Full>('minutes_get', { id }).then((v) => { if (!dead) setD(v) }).catch((e) => { say(e); back() })
    return () => { dead = true }
  }, [id, rev, back])

  const lines = useMemo(() => new Map(d?.sentences.map((s) => [s.id, s])), [d])
  const jump = useCallback((s: Range | null) => {
    const from = s && lines.get(s[0])
    if (from) void player.seek(from.a)
  }, [lines, player])

  // 正在放哪一句，转写里就标出哪一句。
  const now = d?.sentences.find((s) => player.at >= s.a && player.at < s.b)?.id
  useLayoutEffect(() => {
    if (view === 'text' && player.on) root.current?.querySelector(`[data-line="${now}"]`)?.scrollIntoView({ block: 'nearest' })
  }, [now, player.on, view])

  if (!d) return null
  const busy = d.state !== 'done'
  // 写纪要只在电脑上做，手机同步来的那份里这个标记是电脑的。
  const canWrite = !phone && d.can_write
  const unwritten = !phone && !busy && d.sentences.length > 0 && (!d.summary || d.noted < (d.sentences.at(-1)?.id ?? 0) && !d.blocks.length)
  const clicked = (e: MouseEvent) => {
    const hit = (e.target as HTMLElement).closest('[data-s]')
    const m = /^(\d+)(?:-(\d+))?/.exec(hit?.getAttribute('data-s') ?? '')
    if (m && !(e.target as HTMLElement).closest('button, input, label')) jump([Number(m[1]), Number(m[2] ?? m[1])])
  }
  const rewrite = (again: boolean) => void invoke('minutes_write', { id, again }).catch(say)

  return (
    <div ref={root} className="bento-stage mx-auto flex w-full max-w-[880px] flex-col gap-4">
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        <ActionButton iconOnly tone="quiet" aria-label="返回" icon={<HugeiconsIcon icon={ArrowLeft01Icon} />} onClick={back} />
        {phone ? <h1 className="min-w-0 flex-1 text-section font-semibold text-ink">{nameOf(d)}</h1> : <input
          aria-label="标题"
          className="min-w-0 flex-1 text-ellipsis rounded-lg bg-transparent px-1.5 py-1 text-section font-semibold text-ink outline-none focus:bg-ink/5"
          value={title ?? nameOf(d)}
          onFocus={() => setTitle(nameOf(d))}
          onChange={(e) => setTitle(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Enter' && !e.nativeEvent.isComposing) e.currentTarget.blur() }}
          onBlur={() => {
            if (title !== null && title.trim() && title.trim() !== nameOf(d)) void invoke('minutes_rename', { id, title }).catch(say)
            setTitle(null)
          }}
        />}
        <Status m={d} />
        {!busy && (
          <>
            {d.sentences.length > 0 && <ActionButton iconOnly={phone} aria-label="复制" icon={<HugeiconsIcon icon={Copy01Icon} />} onClick={() => {
              const text = view === 'text' || !d.blocks.length && !d.summary ? d.sentences.map((s) => s.text).join('\n') : markdown(d)
              void copy(text).then(() => toast(view === 'text' ? '已复制转写' : '已复制纪要'), say)
            }}>{phone ? null : '复制'}</ActionButton>}
            {d.blocks.length > 0 && canWrite && <ActionButton icon={<HugeiconsIcon icon={RefreshIcon} />} onClick={() => rewrite(true)}>重写</ActionButton>}
            <ActionButton iconOnly={phone && !sure} aria-label="删除" icon={<HugeiconsIcon icon={Delete02Icon} />} tone={sure ? 'danger' : 'default'} onBlur={() => setSure(false)} onClick={() => {
              if (!sure) { setSure(true); return }
              void invoke('minutes_delete', { id }).then(back, say)
            }}>{sure ? (phone ? '只删手机上的' : d.source === 'review' ? '确定删除' : '连录音一起删') : phone ? null : '删除'}</ActionButton>
          </>
        )}
      </header>

      {d.state === 'recording' && <div className="card px-6 py-5"><Recorder m={d} /></div>}

      <div className="flex flex-wrap items-center gap-4 px-1">
        <SegmentTrack variant="glass" ariaLabel="看什么" items={d.source === 'review' ? SAID : VIEWS} value={view} onChange={setView} />
        {d.audio && <Player ms={d.ms} p={player} />}
        <span className="ml-auto text-meta text-muted tabular-nums">{when(d.created)}{!d.audio && length(d)}{d.cost > 0 && ` · ${yuan(d.cost)}`}</span>
      </div>

      {(d.note || unwritten) && (
        <div role="status" className="card flex flex-wrap items-center gap-3 px-5 py-3.5 text-body text-ink-2">
          <span className="min-w-0 flex-1">{d.note || (d.can_write ? '这段录音还没有写成纪要。' : '只转写了，没有写纪要。在设置里填好 DeepSeek Key 并选「深度整理」，就可以写。')}</span>
          {!busy && d.missed > 0 && d.audio && <ActionButton onClick={() => void invoke('minutes_rehear', { id }).catch(say)}>重新转写</ActionButton>}
          {!busy && canWrite && d.sentences.length > 0 && !d.summary && <ActionButton tone="primary" onClick={() => rewrite(false)}>写纪要</ActionButton>}
        </div>
      )}

      {view === 'note' ? (
        <>
          {d.summary && (
            <article className="card space-y-4 px-5 py-5 md:px-7 md:py-6">
              <p className="text-body text-ink">{d.summary.brief}</p>
              <div className="grid gap-x-8 gap-y-5 md:grid-cols-2">
                <Group title="要点" items={d.summary.points} jump={jump} />
                <div className="space-y-5">
                  <Group title="决定" items={d.summary.decisions} jump={jump} />
                  <Group title="待办" items={d.summary.todos} jump={jump} />
                  <Group title="还没定" items={d.summary.questions} jump={jump} />
                </div>
              </div>
            </article>
          )}
          {d.blocks.map((b) => (
            <div key={b.id} className="contents">
              {b.section && <h2 className="px-2 pt-3 text-section font-semibold text-ink">{b.section}</h2>}
              <article className="card space-y-3.5 px-5 py-5 md:px-7 md:py-6">
                <header className="flex items-baseline gap-3">
                  <h3 className="min-w-0 flex-1 text-label font-semibold text-ink">{b.title}</h3>
                  {b.sources[0] && lines.get(b.sources[0].s[0]) && (
                    <button type="button" disabled={!d.audio} onClick={() => jump(b.sources[0].s)} className="shrink-0 rounded-md px-1.5 text-meta text-muted tabular-nums enabled:cursor-pointer enabled:hover:text-brand">
                      {stamp(d, lines.get(b.sources[0].s[0])!.a)}
                    </button>
                  )}
                </header>
                <div className={`iu-body select-text ${d.audio ? 'can-play' : ''}`} onClick={clicked}>
                  <Suspense fallback={null}><Block blockId={`${id}-${b.id}`} source={b.ui} fallback={<Plain b={b} />} /></Suspense>
                </div>
              </article>
            </div>
          ))}
          {phone && !busy && !('updated' in d) && <div className="card px-6 py-10"><Empty>连上家里 Wi-Fi、电脑开着山谷时，会自动转写并写成纪要</Empty></div>}
          {!d.blocks.length && !d.note && busy && <div className="card px-6 py-10"><Empty>{phone ? (d.state === 'recording' ? '结束以后，电脑会把它写成纪要' : '电脑正在写') : d.can_write ? d.source === 'review' ? '正在理这段时间说过的话，写好一块出一块' : '说上两三分钟，第一块纪要就会出现在这里' : '正在转写'}</Empty></div>}
        </>
      ) : (
        <article className="card px-5 py-5 select-text">
          {d.sentences.map((s) => (
            <p key={s.id} data-line={s.id} onClick={() => { if (!getSelection()?.toString()) jump([s.id, s.id]) }} className={`flex gap-4 rounded-lg px-2.5 py-1 text-body ${d.audio ? 'cursor-pointer hover:bg-ink/5' : ''} ${s.id === now && player.at > 0 ? 'bg-brand-soft' : ''}`}>
              <span className={`${d.source === 'review' ? 'w-28' : 'w-14'} shrink-0 text-right text-meta leading-[1.9] text-faint tabular-nums select-none`}>{stamp(d, s.a)}</span>
              <span className="min-w-0 flex-1 text-ink">{s.text}</span>
            </p>
          ))}
          {!d.sentences.length && <Empty>{phone ? '电脑转写好以后会出现在这里' : busy ? '听到第一句话就会出现在这里' : '没有转写'}</Empty>}
        </article>
      )}
    </div>
  )
}

/** 图画不出来时的纯文字。 */
function Plain({ b }: { b: NoteBlock }): ReactNode {
  return <ul className="list-disc space-y-1 pl-5">{b.plain.map((p, n) => <li key={n} data-s={p.s ? p.s.join('-') : undefined}>{p.text}</li>)}</ul>
}

export function MinutesPage({ live }: { live: boolean }) {
  const [items, setItems] = useState<Head[]>([])
  const [loaded, setLoaded] = useState(false)
  const [open, setOpen] = useState('')
  const [rev, setRev] = useState(0)
  const [busy, setBusy] = useState(false)
  const [over, setOver] = useState(false)
  const [source, setSource] = useStored('valley.minutes.source', 'both')
  const back = useCallback(() => setOpen(''), [])

  useEffect(() => {
    if (!isTauri()) return
    // 转写时一段接一段地更新，攒一下再刷新。
    let t = 0
    const off = listen('minutes-changed', () => { clearTimeout(t); t = window.setTimeout(() => setRev((n) => n + 1), 150) })
    return () => { clearTimeout(t); void off.then((f) => f()) }
  }, [])

  useEffect(() => {
    if (!live || !isTauri()) return
    void invoke<Head[]>('minutes_list').then((v) => { setItems(v); setLoaded(true) }).catch(say)
  }, [live, rev])

  const take = useCallback(async (path?: string) => {
    try {
      const id = await invoke<string | null>('minutes_import', { path })
      if (id) setOpen(id)
    } catch (e) { say(e) }
  }, [])

  useEffect(() => {
    if (!live || !isTauri() || phone) return
    const off = getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      if (p.type === 'drop') { setOver(false); if (p.paths[0]) void take(p.paths[0]) }
      else setOver(p.type !== 'leave')
    })
    return () => { void off.then((f) => f()) }
  }, [live, take])

  // 手机的返回手势：先从一份纪要退回列表。
  useEffect(() => {
    if (!phone) return
    Object.assign(window, { valleyBack: () => { if (!open) return false; setOpen(''); return true } })
    void invoke<string>('minutes_failed').then((e) => { if (e) toast(e) })
  }, [open, rev])

  const review = async (days: number) => {
    try { setOpen(await invoke<string>('minutes_review', { days })) } catch (e) { say(e) }
  }

  const recording = items.find((m) => m.state === 'recording')
  const start = async () => {
    setBusy(true)
    try {
      const id = await invoke<string | null>('minutes_record', { source })
      if (id) setOpen(id)
    } catch (e) { say(e) }
    setBusy(false)
  }

  if (open) return <Detail key={open} id={open} rev={rev} back={back} />

  return (
    <div className="bento-stage flex flex-col gap-4">
      {phone && (
        <header className="flex items-center gap-1 pt-1">
          <ActionButton iconOnly tone="quiet" aria-label="返回" icon={<HugeiconsIcon icon={ArrowLeft01Icon} />} onClick={() => void invoke('close')} />
          <h1 className="text-section font-semibold">录音纪要</h1>
        </header>
      )}
      <section className={`card px-6 py-5 ${over ? 'ring-2 ring-brand' : ''}`}>
        {recording ? <Recorder m={recording} /> : (
          <div className="flex flex-wrap items-center gap-2.5">
            <ActionButton size="md" tone="primary" disabled={busy || !isTauri()} icon={<HugeiconsIcon icon={Mic01Icon} />} onClick={() => void start()}>开始录音</ActionButton>
            {!phone && <SelectMenu label="录什么声音" value={source} options={SOURCES} onChange={setSource} />}
            {!phone && <SelectMenu label="回顾多久的听写" className="ml-auto" display="回顾听写" value="" options={REVIEWS} onChange={(days) => void review(Number(days))} />}
            {!phone && <ActionButton disabled={!isTauri()} icon={<HugeiconsIcon icon={FileImportIcon} />} onClick={() => void take()}>{over ? '松手导入' : '导入录音或视频'}</ActionButton>}
            <span className={phone ? 'ml-auto' : 'contents'}><Help title="录音纪要">{phone ? PHONE_HELP : HELP}</Help></span>
          </div>
        )}
      </section>

      {!isTauri() && <div className="card px-6 py-10"><Empty>请在山谷桌面端使用录音纪要</Empty></div>}
      {loaded && !items.length && <div className="card px-6 py-10"><Empty>{phone ? '录一段会议，电脑会把它写成图文纪要' : '录一段会议，或者导入录音、视频，这里会出现图文纪要'}</Empty></div>}
      <div className="grid grid-cols-1 gap-2.5 md:grid-cols-2">
        {items.map((m) => (
          <button key={m.id} type="button" onClick={() => setOpen(m.id)} className="item-card flex cursor-pointer flex-col gap-1.5 px-5 py-4 text-left">
            <span className="flex w-full items-center gap-2">
              <span className="min-w-0 flex-1 truncate text-label font-semibold text-ink">{nameOf(m)}</span>
              <Status m={m} />
            </span>
            {(m.brief || m.note) && <span className="line-clamp-2 text-body text-ink-2">{m.brief || m.note}</span>}
            <span className="text-meta text-muted tabular-nums">{when(m.created)}{length(m)}{m.source === 'review' ? ' · 听写回顾' : m.source === 'phone' ? ' · 手机' : m.source === 'import' ? ' · 导入' : ''}</span>
          </button>
        ))}
      </div>
    </div>
  )
}
