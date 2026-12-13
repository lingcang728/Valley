import { memo, useEffect, useMemo, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { FilterIcon, Layers01Icon } from '@hugeicons/core-free-icons'
import { GlassButtonGroup, GlassButtonGroupItem } from '@/components/liquid-glass'
import { GlassSearch, type GlassSearchLayer } from '@/components/liquid-glass/glass-search'
import { toast } from '@/components/liquid-glass/glass-toast'
import { createMatcher, type Segment } from '@/lib/alias'
import { isTauri, useConfig } from '@/lib/config'
import { dictionaryItems, updateDecisions, useDecisions, SEED_ENTRIES, type DictionaryDecisions } from '@/lib/dictSync'
import { PILE_LABEL, type Pile, type TriageItem } from '@/lib/triage'
import { Card, CardButton, CardSwitch, CardTabs, Empty, Row, Tag } from './ui'
import { Deck } from './deck'

/** 已经定下来的三堆（待定那一堆单独一张卡）。 */
const PILES: Pile[] = ['proper', 'merge', 'version']

interface Suggestion {
  wrong: string
  right: string
  count: number
  last: string
  app: string
}
interface LearnedEntry {
  canonical: string
  aliases: string[]
  added: string
}
interface LearnedStore {
  suggestions: Suggestion[]
  learned: LearnedEntry[]
}

const call = async (cmd: string, args: Record<string, string>) => (isTauri() ? invoke<LearnedStore>(cmd, args).catch(error => { toast(String(error)); return null }) : null)

const SAMPLE = '打开 zap bridge 看看，再用 tabless 和 liquid class 对比一下'

export function DictionaryPage() {
  const decisions = useDecisions()
  return decisions ? <DictionaryContent d={decisions} /> : <div role="status" className="m-auto text-body text-muted">正在读取词典…</div>
}

function DictionaryContent({ d }: { d: DictionaryDecisions }) {
  const setD = updateDecisions
  const [store, setStore] = useState<LearnedStore>({ suggestions: [], learned: [] })

  useEffect(() => {
    if (!isTauri()) return
    void invoke<LearnedStore>('get_learned').then(setStore).catch(() => {})
    const un = listen<LearnedStore>('learned-updated', ({ payload }) => setStore(payload))
    return () => void un.then((f) => f())
  }, [])

  const items = useMemo(() => dictionaryItems(d.canonical), [d.canonical])
  const active = useMemo(() => items.filter((it) => (it.pile === 'review' ? d.accept[it.id] === true : true)), [items, d.accept])

  const matcher = useMemo(
    () =>
      isTauri() ? null : createMatcher([
        ...active.map((it) => ({ canonical: it.canonical, aliases: it.aliases })),
        ...SEED_ENTRIES,
        ...store.learned.map((l) => ({ canonical: l.canonical, aliases: l.aliases })),
      ]),
    [active, store.learned],
  )

  const total = active.length + SEED_ENTRIES.length + store.learned.length

  const decide = (list: TriageItem[], value: boolean | undefined) => {
    if (!list.length) return
    const previous = new Map(list.map(it => [it.id, d.accept[it.id]]))
    void updateDecisions(current => {
      const accept = { ...current.accept }
      for (const it of list) {
        if (value === undefined) delete accept[it.id]
        else accept[it.id] = value
      }
      return { ...current, accept }
    }).then(saved => {
      if (!saved) return
      const label = value === undefined ? '已退回待处理' : value ? '已收入' : '已忽略'
      toast(label + ' ' + list.length + ' 条', {
        id: 'review-decision',
        action: { label: '撤销', onAction: () => void updateDecisions(current => {
          const accept = { ...current.accept }
          for (const [id, before] of previous) {
            if (accept[id] !== value) continue
            if (before === undefined) delete accept[id]
            else accept[id] = before
          }
          return { ...current, accept }
        }) },
      })
    })
  }

  return (
    <Deck
      id="dictionary"
      cards={[
        { id: 'learn', title: '学词', render: () => <LearnCard store={store} setStore={setStore} total={total} /> },
        { id: 'review', title: '待分拣', render: () => <ReviewCard items={items} d={d} decide={decide} /> },
        { id: 'terms', title: '词条', render: () => <TermsCard items={items} setD={setD} /> },
        { id: 'try', title: '试一句', render: () => <TryCard matcher={matcher} revision={[d, store]} /> },
      ]}
    />
  )
}

// ------------------------------------------------------------------ 学词

function LearnCard({ store, setStore, total }: { store: LearnedStore; setStore: (s: LearnedStore) => void; total: number }) {
  const [config, patch] = useConfig()
  const [adding, setAdding] = useState(false)
  const [right, setRight] = useState('')
  const [wrong, setWrong] = useState('')
  const act = async (cmd: string, args: Record<string, string>) => {
    const next = await call(cmd, args)
    if (next) setStore(next)
    return next
  }
  return (
    <Card title="学词" aside={<CardButton size="sm" onClick={() => setAdding(!adding)}>{adding ? '取消' : '添加词条'}</CardButton>}>
      <Row
        label="改过的词自动记住"
        help={`写入后 60 秒内，在同一个输入框里把听错的词改对，停顿约一秒后，山谷会记下 **错 → 对**。可以接着改下一个词。

- 在不同听写中重复同一更正，第二次收进词典。单字、整词重写和已有词冲突需要手动确认。输入框无法读取时，可以点「添加词条」
- 读到的文字只在内存里比对，不存盘
- 密码框不读`}
      >
        <div className="flex items-center gap-3">
          <span className="text-body text-muted tabular-nums">{total} 条生效</span>
          <CardSwitch checked={config.learn} onChange={v => void patch({ learn: v })} />
        </div>
      </Row>

      {adding && <form className="mb-3 flex flex-wrap items-center gap-2" onSubmit={async e => {
        e.preventDefault()
        if (!right.trim()) return
        if (await act('accept_suggestion', { wrong, right })) {
          setRight('')
          setWrong('')
          setAdding(false)
        }
      }}>
        <input className="well h-10 min-w-32 flex-1 px-3 text-label" aria-label="标准写法" placeholder="标准写法" value={right} maxLength={80} onChange={e => setRight(e.target.value)} />
        <input className="well h-10 min-w-32 flex-1 px-3 text-label" aria-label="听成了什么" placeholder="听成了什么（可选）" value={wrong} maxLength={80} onChange={e => setWrong(e.target.value)} />
        <CardButton type="submit" disabled={!right.trim()} size="sm">保存</CardButton>
      </form>}
      {store.suggestions.length > 0 && (
        <List>
          {store.suggestions.map((s) => (
            <li key={`${s.wrong}->${s.right}`} className="flex items-center justify-between gap-4 px-4 py-3">
              <div className="flex min-w-0 flex-wrap items-center gap-2 text-label">
                <span className="text-muted line-through">{s.wrong}</span>
                <span className="text-faint">→</span>
                <span className="font-semibold">{s.right}</span>
                <Tag tone="amber">改过 {s.count} 次</Tag>
              </div>
              <Decide onNo={() => void act('dismiss_suggestion', { wrong: s.wrong, right: s.right })} onYes={() => void act('accept_suggestion', { wrong: s.wrong, right: s.right })} no="忽略" />
            </li>
          ))}
        </List>
      )}

      {store.learned.length > 0 && (
        <List>
          {store.learned.map((l) => (
            <li key={l.canonical} className="flex items-center justify-between gap-4 px-4 py-3">
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                <span className="text-label font-semibold">{l.canonical}</span>
                {l.aliases.map((a) => (
                  <Tag key={a}>{a}</Tag>
                ))}
              </div>
              <CardButton size="sm" onClick={() => void act('remove_learned', { canonical: l.canonical })}>
                移除
              </CardButton>
            </li>
          ))}
        </List>
      )}

      {!store.suggestions.length && !store.learned.length && <Empty className="mt-3">还没有记下的改动</Empty>}
    </Card>
  )
}

// ------------------------------------------------------------------ 待分拣

type Filter = 'pending' | 'accepted' | 'ignored'

function ReviewCard({ items, d, decide }: {
  items: TriageItem[]
  d: DictionaryDecisions
  decide: (items: TriageItem[], value: boolean | undefined) => void
}) {
  const [filter, setFilter] = useState<Filter>('pending')
  const [confirm, setConfirm] = useState(false)
  const review = items.filter(it => it.pile === 'review')
  const groups = {
    pending: review.filter(it => !(it.id in d.accept)),
    accepted: review.filter(it => d.accept[it.id] === true),
    ignored: review.filter(it => d.accept[it.id] === false),
  }
  const done = review.length - groups.pending.length
  const shown = groups[filter]
  const change = (next: Filter) => {
    setConfirm(false)
    setFilter(next)
  }
  return (
    <Card title="待分拣" help="只修改你选中的词。复查时可以在已收入和已忽略之间调整。退回全部需要再次确认。"
      aside={confirm ? <>
        <CardButton size="sm" onClick={() => setConfirm(false)}>取消</CardButton>
        <CardButton size="sm" onClick={() => {
          decide(review.filter(it => it.id in d.accept), undefined)
          change('pending')
        }}>确认退回 {done} 条</CardButton>
      </> : filter === 'pending' && shown.length ? (
        <GlassButtonGroup size="sm" aria-label="批量分拣">
          <GlassButtonGroupItem onClick={() => decide(shown, false)}>全部忽略</GlassButtonGroupItem>
          <GlassButtonGroupItem onClick={() => decide(shown, true)}>全部收入</GlassButtonGroupItem>
        </GlassButtonGroup>
      ) : done > 0 && filter !== 'pending' ? <CardButton size="sm" onClick={() => setConfirm(true)}>退回全部</CardButton> : null}>
      <CardTabs aria-label="分拣状态" value={filter} onValueChange={v => change(v as Filter)} options={[
        { value: 'pending', label: '待处理 ' + groups.pending.length },
        { value: 'accepted', label: '已收入 ' + groups.accepted.length },
        { value: 'ignored', label: '已忽略 ' + groups.ignored.length },
      ]} />
      {shown.length ? <ReviewList key={filter} rows={shown} filter={filter} decide={decide} /> :
        <Empty className="mt-3">
          {filter === 'pending' ? <div className="flex flex-col items-center gap-3">
            <span>已分 {done} 条</span>
            {done > 0 && <CardButton onClick={() => change(groups.accepted.length ? 'accepted' : 'ignored')}>复查</CardButton>}
          </div> : filter === 'accepted' ? '还没有收入的词' : '还没有忽略的词'}
        </Empty>}
    </Card>
  )
}

function ReviewList({ rows, filter, decide }: {
  rows: TriageItem[]
  filter: Filter
  decide: (items: TriageItem[], value: boolean | undefined) => void
}) {
  const [first, setFirst] = useState(0)
  const rowHeight = 64
  const start = Math.min(first, Math.max(0, rows.length - 10))
  return (
    <div data-list-scroll="" className="well relative mt-3 min-h-36 flex-1 overflow-y-auto overscroll-contain"
      onScroll={e => setFirst(Math.max(0, Math.floor(e.currentTarget.scrollTop / rowHeight) - 2))}>
      <ul className="absolute inset-x-0 top-0" style={{ height: rows.length * rowHeight }}>
        {rows.slice(start, start + 10).map((it, i) => (
          <li key={it.id} aria-posinset={start+i+1} aria-setsize={rows.length}
            className="absolute inset-x-0 flex items-center justify-between gap-3 border-b border-line px-4"
            style={{ top: (start + i) * rowHeight, height: rowHeight }}>
            <span className="truncate text-label font-semibold" title={it.canonical}>{it.canonical}</span>
            {filter === 'pending' ? <Decide no="忽略" onNo={() => decide([it], false)} onYes={() => decide([it], true)} /> :
              <CardButton size="sm" onClick={() => decide([it], filter === 'ignored')}>{filter === 'ignored' ? '收入' : '忽略'}</CardButton>}
          </li>
        ))}
      </ul>
    </div>
  )
}

/** 「不要 | 收入」：均用常驻 tinted 液态玻璃，零 drawDom 重采样，翻卡不卸载、不闪烁、不掉帧。 */
function Decide({ onNo, onYes, no = '不要' }: { onNo: () => void; onYes: () => void; no?: string }) {
  return (
    <GlassButtonGroup aria-label="分拣" size="sm" className="shrink-0">
      <GlassButtonGroup className="bg-btn-neutral text-ink border border-line">
        <GlassButtonGroupItem onClick={onNo}>{no}</GlassButtonGroupItem>
      </GlassButtonGroup>
      <GlassButtonGroup className="bg-brand text-white">
        <GlassButtonGroupItem onClick={onYes}>收入</GlassButtonGroupItem>
      </GlassButtonGroup>
    </GlassButtonGroup>
  )
}

// ------------------------------------------------------------------ 词条

const TermsCard = memo(function TermsCard({ items, setD }: { items: TriageItem[]; setD: (f: (x: DictionaryDecisions) => DictionaryDecisions) => void }) {
  const [pile, setPile] = useState<Pile>('proper')
  const [selection, setSelection] = useState<{ id: string; pile: Pile } | null>(null)
  const groups = useMemo(() => {
    const groups: Record<Pile, TriageItem[]> = { proper: [], merge: [], version: [], review: [] }
    for (const it of items) groups[it.pile].push(it)
    return groups
  }, [items])
  const shown = groups[pile]

  // 搜索是组件库的 GlassSearch：每一堆是一层，空着停两秒层会冒出来；打字就长出结果，找不到显示「没有这个词」。
  const layers = useMemo<GlassSearchLayer[]>(() => [...PILES, 'review' as Pile].map((p) => ({
    value: p,
    label: PILE_LABEL[p],
    icon: <HugeiconsIcon icon={p === 'review' ? FilterIcon : Layers01Icon} />,
    items: groups[p].map((it) => ({ value: it.id, label: it.canonical, description: it.aliases.join(' · ') || undefined, keywords: it.aliases })),
  })), [groups])

  // 选中一个结果：切到它那一堆，滚到它，亮一下。
  const jump = (id: string, p: string) => {
    if (p === 'review') return
    setPile(p as Pile)
    setSelection({ id, pile: p as Pile })
  }
  useEffect(() => {
    if (!selection || selection.pile !== pile) return
    const frame = requestAnimationFrame(() => document.getElementById(`term-${selection.id}`)?.scrollIntoView({ block: 'center', behavior: 'smooth' }))
    const timer = window.setTimeout(() => setSelection(null), 1400)
    return () => {
      cancelAnimationFrame(frame)
      clearTimeout(timer)
    }
  }, [selection, pile])

  const search = (
    <GlassSearch label="搜索词条" placeholder="搜索" className="w-56" optics={{ shadow: 0.25 }} layers={layers} empty="没有这个词" onAction={(item, layer) => jump(item.value, layer.value)} />
  )

  return (
    <Card title="词条" aside={search}>
      <CardTabs aria-label="分堆" options={PILES.map((p) => ({ value: p, label: `${PILE_LABEL[p]} ${groups[p].length}` }))} value={pile} onValueChange={(v) => { setSelection(null); setPile(v as Pile) }} />
      <ul key={pile} className="list mt-3 divide-y divide-line">
        {shown.map((it) => (
          <li key={it.id} id={`term-${it.id}`} className={`flex items-center gap-2 px-5 py-3 transition-colors duration-700 ${selection?.id === it.id ? 'bg-brand-soft' : ''}`}>
            <TermLine it={it} onCanonical={pile === 'merge' ? (c) => setD((x) => ({ ...x, canonical: { ...x.canonical, [it.id]: c } })) : undefined} />
          </li>
        ))}
        {!shown.length && <li className="px-5 py-10 text-center text-body text-muted">这一堆是空的</li>}
      </ul>
    </Card>
  )
})

function TermLine({ it, onCanonical }: { it: TriageItem; onCanonical?: (c: string) => void }) {
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <span className="text-label font-semibold">{it.canonical}</span>
      {it.version && <Tag tone="blue">{[it.version.series.join(' '), it.version.version.join(' '), it.version.tier.join(' ')].filter(Boolean).join(' · ')}</Tag>}
      {it.aliases.map((a) =>
        onCanonical ? (
          <CardButton size="sm"
            key={a}
            onClick={() => onCanonical(a)}
            title="改用这个写法"
            className="h-7 cursor-pointer rounded-full px-3 text-meta text-ink-2 shadow-[inset_0_0_0_1px_var(--color-line-strong)] transition-colors hover:bg-brand-soft hover:text-brand-strong"
          >
            {a}
          </CardButton>
        ) : (
          <Tag key={a}>{a}</Tag>
        ),
      )}
    </div>
  )
}

function List({ children }: { children: ReactNode }) {
  return <ul className="list mt-2 divide-y divide-line">{children}</ul>
}

// ------------------------------------------------------------------ 试一句

function TryCard({ matcher, revision }: { matcher: ReturnType<typeof createMatcher> | null; revision: unknown[] }) {
  const [text, setText] = useState(SAMPLE)
  const [parts, setParts] = useState<Segment[]>([])
  const [error, setError] = useState(false)
  useEffect(() => {
    if (matcher) {
      setParts(matcher.segment(text))
      return
    }
    let stale = false
    const timer = window.setTimeout(() => {
      void invoke<Segment[]>('preview_dictionary', { text }).then(result => {
        if (!stale) { setParts(result); setError(false) }
      }).catch(() => { if (!stale) { setParts([]); setError(true) } })
    }, 65)
    return () => { stale = true; clearTimeout(timer) }
  }, [matcher, text, revision])
  const changed = parts.filter(s => s.hit && s.hit !== s.text).length
  return (
    <Card title="试一句" aside={text && <Tag tone={changed ? 'green' : 'neutral'}>{changed ? `改了 ${changed} 处` : '没有要改的'}</Tag>}>
      <input
        value={text}
        onChange={(e) => setText(e.target.value)}
        placeholder="写一句识别出来的原话"
        className="h-11 w-full rounded-xl bg-surface px-4 text-label text-ink shadow-[inset_0_0_0_1px_var(--color-line-strong)] outline-none placeholder:text-faint focus:shadow-[inset_0_0_0_1.5px_var(--color-brand)]"
      />
      <div className="well mt-3 flex flex-1 flex-col px-4 py-4">
        {text ? (
          <p className="m-0 cursor-text text-label leading-8 select-text">
                          {error ? '读取词典失败' : parts.map((s, i) => s.hit && s.hit !== s.text ?
                <mark key={i} title={'原来是「' + s.text + '」'} className="rounded-md bg-brand-soft px-1 py-0.5 font-medium text-brand-strong">{s.hit}</mark>
                : <span key={i}>{s.hit ?? s.text}</span>)}
          </p>
        ) : (
          <div className="flex flex-1 items-center justify-center text-body text-muted">输入一句听写原文试试词典替换</div>
        )}
      </div>
    </Card>
  )
}
