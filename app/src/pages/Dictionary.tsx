import { memo, useEffect, useMemo, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { FilterIcon, Layers01Icon } from '@hugeicons/core-free-icons'
import { GlassButtonGroup, GlassButtonGroupItem } from '@/components/liquid-glass'
import { GlassInput } from '@/components/liquid-glass/glass-input'
import { GlassSearch, type GlassSearchLayer } from '@/components/liquid-glass/glass-search'
import { toast } from '@/components/liquid-glass/glass-toast'
import { isTauri, useConfig } from '@/lib/config'
import { autoPublishEffectiveDictionary } from '@/lib/desktopSync'
import { buildActiveEntries, dictionaryItems, updateDecisions, useDecisions, type DictionaryDecisions } from '@/lib/dictSync'
import { PILE_LABEL, type Pile, type TriageItem } from '@/lib/triage'
import { Card, CardButton, CardSwitch, CardTabs, Empty, Tag } from './ui'
import { Deck } from './deck'

/** 词条卡的分堆：导入分拣的三堆 + 学到的 + 忽略的。导入待确认的放在「待确认」卡。 */
type Shelf = 'proper' | 'merge' | 'version' | 'learned' | 'ignored'
const SHELF_LABEL: Record<Shelf, string> = { ...PILE_LABEL, learned: '学到的', ignored: '已忽略' } as Record<Shelf, string>
const SHELVES: Shelf[] = ['proper', 'merge', 'version', 'learned', 'ignored']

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
  deleted?: boolean
}
interface LearnedStore {
  suggestions: Suggestion[]
  learned: LearnedEntry[]
}
interface Segment {
  text: string
  hit?: string
}

const call = async (cmd: string, args: Record<string, string>) => (isTauri() ? invoke<LearnedStore>(cmd, args).catch(error => { toast(String(error)); return null }) : null)

const SAMPLE = '打开 zap bridge 看看，再用 tabless 和 liquid class 对比一下'

export function DictionaryPage() {
  const decisions = useDecisions()
  return decisions ? <DictionaryContent d={decisions} /> : <div role="status" className="m-auto text-body text-muted">正在读取词典…</div>
}

function DictionaryContent({ d }: { d: DictionaryDecisions }) {
  const [store, setStore] = useState<LearnedStore>({ suggestions: [], learned: [] })

  useEffect(() => {
    if (!isTauri()) return
    void invoke<LearnedStore>('get_learned').then(setStore).catch(() => {})
    const un = listen<LearnedStore>('learned-updated', ({ payload }) => setStore(payload))
    return () => void un.then((f) => f())
  }, [])

  const items = useMemo(() => dictionaryItems(d.canonical), [d.canonical])

  /** 导入词条的收入/忽略，一律带撤销。 */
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
      const label = value === undefined ? '已退回待确认' : value ? '已收入' : '已忽略'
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

  const publishMergedDictionary = (learnedList: LearnedEntry[]) => {
    const base = buildActiveEntries(d)
    const byKey = new Map(base.map((e) => [e.canonical.toLowerCase(), { canonical: e.canonical, aliases: [...e.aliases] }]))
    for (const l of learnedList) {
      if (l.deleted) continue
      const k = l.canonical.toLowerCase()
      const existing = byKey.get(k)
      if (!existing) {
        byKey.set(k, { canonical: l.canonical, aliases: [...l.aliases] })
      } else {
        for (const a of l.aliases) {
          if (a !== existing.canonical && !existing.aliases.includes(a)) existing.aliases.push(a)
        }
      }
    }
    return autoPublishEffectiveDictionary(Array.from(byKey.values()))
  }

  /** 学词建议和学到的词：Tauri 走 Rust learned.json，浏览器预览同步本地状态并自动加密发布词表。 */
  const act = async (cmd: string, args: Record<string, string>, done?: string, undo?: () => void) => {
    let next: LearnedStore | null = null
    if (isTauri()) {
      next = await call(cmd, args)
    } else {
      const learned = [...store.learned]
      const suggestions = [...store.suggestions]
      if (cmd === 'accept_suggestion') {
        const right = args.right?.trim()
        const wrong = args.wrong?.trim()
        if (right) {
          const idx = learned.findIndex((e) => e.canonical === right)
          if (idx >= 0) {
            const aliases = wrong && !learned[idx].aliases.includes(wrong)
              ? [...learned[idx].aliases, wrong]
              : learned[idx].aliases
            learned[idx] = { ...learned[idx], aliases, deleted: false }
          } else {
            learned.unshift({
              canonical: right,
              aliases: wrong ? [wrong] : [],
              added: new Date().toISOString(),
            })
          }
        }
      } else if (cmd === 'remove_learned' || cmd === 'undo_learned') {
        const target = args.canonical ?? args.right
        const idx = learned.findIndex((e) => e.canonical === target)
        if (idx >= 0) learned.splice(idx, 1)
      }
      next = { suggestions, learned }
    }
    if (!next) return null
    setStore(next)
    const published = await publishMergedDictionary(next.learned)
    if (done) {
      const suffix = published ? ` · 已下发 v${published.version}` : ''
      toast(`${done}${suffix}`, {
        id: 'learn-decision',
        ...(undo ? { action: { label: '撤销', onAction: undo } } : {}),
      })
    }
    return next
  }

  return (
    <Deck
      id="dictionary"
      cards={[
        { id: 'pending', title: '待确认', render: () => <PendingCard store={store} items={items} d={d} decide={decide} act={act} /> },
        { id: 'terms', title: '词条', render: () => <TermsCard items={items} d={d} learned={store.learned} decide={decide} act={act} /> },
        { id: 'try', title: '试一句', render: () => <TryCard revision={[d, store]} /> },
      ]}
    />
  )
}

type Act = (cmd: string, args: Record<string, string>, done?: string, undo?: () => void) => Promise<LearnedStore | null>
type DecideFn = (items: TriageItem[], value: boolean | undefined) => void

// ------------------------------------------------------------------ 待确认（学词建议 + 导入待分拣）

const LEARN_HELP = `写入后 60 秒内，在同一个输入框里把听错的词改对，停顿约一秒，山谷会记下 **错 → 对**，胶囊会提示「已学会」，可以撤销。

- 两个字以上的词，第一次改就生效
- 单字、整句重写、和已有词冲突的改动不自动生效，放在这里等你确认
- 输入框读不到时，点「添加」手动加
- 读到的文字只在内存里比对，不存盘；密码框不读`

function PendingCard({ store, items, d, decide, act }: {
  store: LearnedStore
  items: TriageItem[]
  d: DictionaryDecisions
  decide: DecideFn
  act: Act
}) {
  const [config, patch] = useConfig()
  const [adding, setAdding] = useState(false)
  const [right, setRight] = useState('')
  const [wrong, setWrong] = useState('')
  const review = useMemo(() => items.filter(it => it.pile === 'review' && !(it.id in d.accept)), [items, d.accept])
  const empty = !store.suggestions.length && !review.length
  type PendingRow = { kind: 'suggestion'; s: Suggestion } | { kind: 'header' } | { kind: 'import'; it: TriageItem }
  const rows: PendingRow[] = [
    ...store.suggestions.map(s => ({ kind: 'suggestion' as const, s })),
    ...(review.length ? [{ kind: 'header' as const }, ...review.map(it => ({ kind: 'import' as const, it }))] : []),
  ]

  const accept = (w: string, r: string) =>
    act('accept_suggestion', { wrong: w, right: r }, `已收入 ${r}`, w ? () => void act('undo_learned', { wrong: w, right: r }) : undefined)

  return (
    <Card title="待确认" help={LEARN_HELP} aside={<>
      <span>学词</span>
      <CardSwitch checked={config.learn} onChange={v => void patch({ learn: v })} />
      <CardButton size="sm" onClick={() => setAdding(!adding)}>{adding ? '取消' : '添加'}</CardButton>
    </>}>
      {adding && <form className="mb-3 flex flex-wrap items-center gap-2" onSubmit={async e => {
        e.preventDefault()
        if (!right.trim()) return
        if (await accept(wrong.trim(), right.trim())) {
          setRight('')
          setWrong('')
          setAdding(false)
        }
      }}>
        <GlassInput
          className="glass-fallback min-w-36 flex-1 w-auto !shrink"
          inputClassName="text-label"
          size="md"
          clearLabel="清空"
          aria-label="标准写法"
          placeholder="标准写法"
          value={right}
          maxLength={80}
          onValueChange={setRight}
        />
        <GlassInput
          className="glass-fallback min-w-36 flex-1 w-auto !shrink"
          inputClassName="text-label"
          size="md"
          clearLabel="清空"
          aria-label="听成了什么"
          placeholder="听成了什么（可选）"
          value={wrong}
          maxLength={80}
          onValueChange={setWrong}
        />
        <CardButton type="submit" disabled={!right.trim()} size="sm">保存</CardButton>
      </form>}

      {empty ? <Empty>没有要确认的词</Empty> : (
        <VirtualRows count={rows.length} keyOf={i => {
          const r = rows[i]
          return r.kind === 'suggestion' ? `s:${r.s.wrong}->${r.s.right}` : r.kind === 'header' ? 'header' : r.it.id
        }} render={i => {
          const r = rows[i]
          if (r.kind === 'suggestion') {
            const s = r.s
            return <>
              <div className="flex min-w-0 flex-wrap items-center gap-2 text-label">
                <span className="text-muted line-through">{s.wrong}</span>
                <span className="text-faint">→</span>
                <span className="font-semibold">{s.right}</span>
                <Tag tone="amber">改过 {s.count} 次</Tag>
              </div>
              <Decide no="忽略"
                onNo={() => void act('dismiss_suggestion', { wrong: s.wrong, right: s.right }, `已忽略 ${s.wrong} → ${s.right}`)}
                onYes={() => void accept(s.wrong, s.right)} />
            </>
          }
          if (r.kind === 'header') return <>
            <span className="text-hint font-semibold text-muted">Typeless 导入 · {review.length}</span>
            <GlassButtonGroup size="sm" aria-label="批量分拣">
              <GlassButtonGroupItem onClick={() => decide(review, false)}>全部忽略</GlassButtonGroupItem>
              <GlassButtonGroupItem onClick={() => decide(review, true)}>全部收入</GlassButtonGroupItem>
            </GlassButtonGroup>
          </>
          const it = r.it
          return <>
            <span className="truncate text-label font-semibold" title={it.reasons.join('；') || it.canonical}>{it.canonical}</span>
            <Decide no="忽略" onNo={() => decide([it], false)} onYes={() => decide([it], true)} />
          </>
        }} />
      )}
    </Card>
  )
}

/** 只挂可见的十来行：每行两个玻璃按钮，几十行一起挂会让翻卡和问号都卡。 */
function VirtualRows({ count, keyOf, render }: { count: number; keyOf: (i: number) => string; render: (i: number) => ReactNode }) {
  const [first, setFirst] = useState(0)
  const rowHeight = 64
  const start = Math.min(first, Math.max(0, count - 12))
  return (
    <div data-list-scroll="" className="list relative min-h-36 flex-1 overflow-y-auto overscroll-contain"
      onScroll={e => setFirst(Math.max(0, Math.floor(e.currentTarget.scrollTop / rowHeight) - 2))}>
      <ul className="absolute inset-x-0 top-0" style={{ height: count * rowHeight }}>
        {Array.from({ length: Math.min(12, count - start) }, (_, k) => start + k).map(i => (
          <li key={keyOf(i)} aria-posinset={i + 1} aria-setsize={count}
            className="absolute inset-x-0 flex items-center justify-between gap-3 border-b border-line px-4"
            style={{ top: i * rowHeight, height: rowHeight }}>
            {render(i)}
          </li>
        ))}
      </ul>
    </div>
  )
}

/** 「忽略 | 收入」：均用常驻 tinted 液态玻璃，零 drawDom 重采样，翻卡不卸载、不闪烁、不掉帧。 */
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

interface Row {
  id: string
  canonical: string
  aliases: string[]
  item?: TriageItem
}

const TermsCard = memo(function TermsCard({ items, d, learned, decide, act }: {
  items: TriageItem[]
  d: DictionaryDecisions
  learned: LearnedEntry[]
  decide: DecideFn
  act: Act
}) {
  const [shelf, setShelf] = useState<Shelf>('proper')
  const [selection, setSelection] = useState<{ id: string; shelf: Shelf } | null>(null)
  const groups = useMemo(() => {
    const groups: Record<Shelf, Row[]> = { proper: [], merge: [], version: [], learned: [], ignored: [] }
    for (const it of items) {
      const row = { id: it.id, canonical: it.canonical, aliases: it.aliases, item: it }
      if (it.pile !== 'review') groups[it.pile as Shelf].push(row)
      else if (d.accept[it.id] === true) groups.proper.push(row)
      else if (d.accept[it.id] === false) groups.ignored.push(row)
    }
    for (const l of learned) if (!l.deleted) groups.learned.push({ id: 'learned:' + l.canonical, canonical: l.canonical, aliases: l.aliases })
    return groups
  }, [items, d.accept, learned])
  const shown = groups[shelf]

  // 搜索是组件库的 GlassSearch：每一堆是一层，空着停两秒层会冒出来；打字就长出结果，找不到显示「没有这个词」。
  const layers = useMemo<GlassSearchLayer[]>(() => SHELVES.map((p) => ({
    value: p,
    label: SHELF_LABEL[p],
    icon: <HugeiconsIcon icon={p === 'ignored' ? FilterIcon : Layers01Icon} />,
    items: groups[p].map((it) => ({ value: it.id, label: it.canonical, description: it.aliases.join(' · ') || undefined, keywords: it.aliases })),
  })), [groups])

  // 选中一个结果：切到它那一堆，滚到它，亮一下。
  const jump = (id: string, p: string) => {
    setShelf(p as Shelf)
    setSelection({ id, shelf: p as Shelf })
  }
  useEffect(() => {
    if (!selection || selection.shelf !== shelf) return
    const frame = requestAnimationFrame(() => document.getElementById(`term-${selection.id}`)?.scrollIntoView({ block: 'center', behavior: 'smooth' }))
    const timer = window.setTimeout(() => setSelection(null), 1400)
    return () => {
      cancelAnimationFrame(frame)
      clearTimeout(timer)
    }
  }, [selection, shelf])

  const rename = (it: TriageItem, c: string) => void updateDecisions((x) => ({ ...x, canonical: { ...x.canonical, [it.id]: c } }))

  const search = (
    <GlassSearch label="搜索词条" placeholder="搜索" className="w-48" optics={{ shadow: 0.25 }} layers={layers} empty="没有这个词" onAction={(item, layer) => jump(item.value, layer.value)} />
  )

  return (
    <Card title="词条" aside={search}>
      <CardTabs size="sm" aria-label="分堆" options={SHELVES.map((p) => ({ value: p, label: `${SHELF_LABEL[p]} ${groups[p].length}` }))} value={shelf} onValueChange={(v) => { setSelection(null); setShelf(v as Shelf) }} />
      <ul key={shelf} className="list mt-3 divide-y divide-line">
        {shown.map((r) => (
          <li key={r.id} id={`term-${r.id}`} className={`flex items-center justify-between gap-3 px-5 py-3 transition-colors duration-700 ${selection?.id === r.id ? 'bg-brand-soft' : ''}`}>
            <TermLine row={r} onCanonical={shelf === 'merge' && r.item ? (c) => rename(r.item!, c) : undefined} />
            {shelf === 'learned' && (
              <CardButton size="sm" onClick={() => void act('remove_learned', { canonical: r.canonical }, `已移除 ${r.canonical}`)}>移除</CardButton>
            )}
            {shelf === 'ignored' && r.item && <CardButton size="sm" onClick={() => decide([r.item!], true)}>收入</CardButton>}
            {shelf === 'proper' && r.item?.pile === 'review' && <CardButton size="sm" onClick={() => decide([r.item!], false)}>忽略</CardButton>}
          </li>
        ))}
        {!shown.length && <li className="px-5 py-10 text-center text-body text-muted">{shelf === 'learned' ? '还没有学到的词' : '这一堆是空的'}</li>}
      </ul>
    </Card>
  )
})

function TermLine({ row, onCanonical }: { row: Row; onCanonical?: (c: string) => void }) {
  const v = row.item?.version
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <span className="text-label font-semibold">{row.canonical}</span>
      {v && <Tag tone="blue">{[v.series.join(' '), v.version.join(' '), v.tier.join(' ')].filter(Boolean).join(' · ')}</Tag>}
      {row.aliases.map((a) =>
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

// ------------------------------------------------------------------ 试一句

function TryCard({ revision }: { revision: unknown[] }) {
  const [text, setText] = useState(SAMPLE)
  const [parts, setParts] = useState<Segment[]>([])
  const [error, setError] = useState('')
  useEffect(() => {
    if (!isTauri()) { setError('在山谷桌面端里才能试'); return }
    let stale = false
    const timer = window.setTimeout(() => {
      void invoke<Segment[]>('preview_dictionary', { text }).then(result => {
        if (!stale) { setParts(result); setError('') }
      }).catch(() => { if (!stale) { setParts([]); setError('读取词典失败') } })
    }, 65)
    return () => { stale = true; clearTimeout(timer) }
  }, [text, revision])
  const changed = parts.filter(s => s.hit && s.hit !== s.text).length
  return (
    <Card title="试一句" aside={text && !error && <Tag tone={changed ? 'green' : 'neutral'}>{changed ? `改了 ${changed} 处` : '没有要改的'}</Tag>}>
      <GlassInput
        className="glass-fallback w-full"
        inputClassName="text-label"
        size="lg"
        clearLabel="清空"
        aria-label="试一句"
        placeholder="写一句识别出来的原话"
        value={text}
        onValueChange={setText}
      />
      <div className="well mt-3 flex flex-1 flex-col px-4 py-4">
        {text ? (
          <p className="m-0 cursor-text text-label leading-8 select-text">
            {error || parts.map((s, i) => s.hit && s.hit !== s.text ?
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
