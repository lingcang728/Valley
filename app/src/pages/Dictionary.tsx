// 词典：统一「我的词库 / 语境提示组 / 已忽略」免重启热更新工作台。
// 底层仍透明持久化至 learned.json + vocab.json + dictionary-v2.json，界面不暴露底层存储分源，所有生效词条均可一致编辑与删除。
import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowDown01Icon,
  ArrowRight01Icon,
  ArrowUp01Icon,
  Cancel01Icon,
  Delete02Icon,
  Search01Icon,
} from '@hugeicons/core-free-icons'
import { ModalDialog, SegmentTrack, type SegmentItem } from '@alightjs/react'
import { toast } from '@/components/Toast'
import { isTauri } from '@/lib/config'
import { dictionaryItems, updateDecisions, useDecisions, type AliasEntry, type DictionaryDecisions } from '@/lib/dictSync'
import { type TriageItem } from '@/lib/triage'
import { ActionButton, Empty, Help, Tag, TextInput } from './ui'

type DictTab = 'mine' | 'context' | 'ignored'
type StorageSource = 'learned' | 'vocab' | 'import'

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
interface ContextGroup {
  triggers: string[]
  terms: string[]
}
interface VocabFile {
  entries: AliasEntry[]
  context: ContextGroup[]
}

interface UnifiedRow {
  id: string
  source: StorageSource
  canonical: string
  aliases: string[]
  item?: TriageItem
}

const VISIBLE_STEP = 48

const DICT_HELP = `#### 我的词库（免重启热生效）
所有生效专名与误听别名集中在这里，支持行内增删别名或改名，保存后立刻生效，无需重启。

#### 语境提示组
当口述里出现左侧任意触发词（如「认测 / 转落」），自动把右侧目标词放入云端 \`<terms>\` 提示，精准补足中文同音误听。`

const splitList = (raw: string): string[] => {
  const seen = new Set<string>()
  const out: string[] = []
  for (const part of raw.split(/[,，、;；\n]+/)) {
    const t = part.trim()
    if (!t) continue
    const k = t.toLowerCase()
    if (!seen.has(k)) {
      seen.add(k)
      out.push(t)
    }
  }
  return out
}

const mergeUnique = (lists: string[][], canonical: string): string[] => {
  const ck = canonical.trim().toLowerCase()
  const seen = new Set<string>()
  const out: string[] = []
  for (const list of lists) {
    for (const raw of list) {
      const t = raw.trim()
      const k = t.toLowerCase()
      if (!t || k === ck || seen.has(k)) continue
      seen.add(k)
      out.push(t)
    }
  }
  return out
}

export function DictionaryPage() {
  const decisions = useDecisions()
  return decisions ? <DictionaryContent d={decisions} /> : (
    <div role="status" className="bento-stage flex min-h-48 items-center justify-center text-body text-muted">
      正在读取词典…
    </div>
  )
}

function DictionaryContent({ d }: { d: DictionaryDecisions }) {
  const [store, setStore] = useState<LearnedStore>({ suggestions: [], learned: [] })
  const [vocab, setVocab] = useState<VocabFile>({ entries: [], context: [] })
  const [tab, setTab] = useState<DictTab>('mine')
  const [query, setQuery] = useState('')
  const [visibleLimit, setVisibleLimit] = useState(VISIBLE_STEP)
  const [pendingOpen, setPendingOpen] = useState(true)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [addOpen, setAddOpen] = useState(false)
  const [ctxEdit, setCtxEdit] = useState<{ index: number | 'new'; origin: HTMLElement | null } | null>(null)
  const addBtnRef = useRef<HTMLButtonElement | null>(null)
  const ctxBtnRef = useRef<HTMLButtonElement | null>(null)

  useEffect(() => {
    if (!isTauri()) return
    void invoke<LearnedStore>('get_learned').then(setStore).catch(() => {})
    void invoke<VocabFile>('get_vocab').then(setVocab).catch(() => {})
    const unLearned = listen<LearnedStore>('learned-updated', ({ payload }) => setStore(payload))
    const unVocab = listen<VocabFile>('vocab-updated', ({ payload }) => setVocab(payload))
    return () => {
      void unLearned.then(f => f())
      void unVocab.then(f => f())
    }
  }, [])

  // 搜索或切换页签时重置展示上限，保持列表轻量顺滑
  useEffect(() => {
    setVisibleLimit(VISIBLE_STEP)
  }, [tab, query])

  const items = useMemo(() => dictionaryItems(d.canonical), [d.canonical])

  const decide = (list: TriageItem[], value: boolean | undefined) => {
    if (!list.length) return
    const previous = new Map(list.map((it) => [it.id, d.accept[it.id]]))
    void updateDecisions((current) => {
      const accept = { ...current.accept }
      for (const it of list) {
        if (value === undefined) delete accept[it.id]
        else accept[it.id] = value
      }
      return { ...current, accept }
    }).then((saved) => {
      if (!saved) return
      const label = value === undefined ? '已退回待确认' : value ? '已收入' : '已忽略'
      toast(`${label} ${list.length} 条`, {
        id: 'review-decision',
        action: {
          label: '撤销',
          onAction: () => void updateDecisions((current) => {
            const accept = { ...current.accept }
            for (const [id, before] of previous) {
              if (accept[id] !== value) continue
              if (before === undefined) delete accept[id]
              else accept[id] = before
            }
            return { ...current, accept }
          }),
        },
      })
    })
  }

  const callLearned = async (cmd: string, args: Record<string, unknown>, done?: string, undo?: () => void) => {
    if (!isTauri()) return null
    try {
      const next = await invoke<LearnedStore>(cmd, args)
      setStore(next)
      if (done) toast(done, { id: 'learn-decision', ...(undo ? { action: { label: '撤销', onAction: undo } } : {}) })
      return next
    } catch (e) {
      toast(String(e))
      return null
    }
  }

  const acceptTerm = (wrong: string, right: string) =>
    callLearned('accept_suggestion', { wrong, right }, `已收入 ${right}`, wrong ? () => void callLearned('undo_learned', { wrong, right }) : undefined)

  const review = useMemo(() => items.filter((it) => it.pile === 'review' && !(it.id in d.accept)), [items, d.accept])
  const pendingCount = store.suggestions.length + review.length

  // 统一合并为「我的词库」：同名去重并合入别名，界面不再割裂成三套来源
  const { mineRows, ignoredRows } = useMemo(() => {
    const mine: UnifiedRow[] = []
    const byKey = new Map<string, number>()
    const ignored: UnifiedRow[] = []

    const pushOrMerge = (row: UnifiedRow) => {
      const key = row.canonical.trim().toLowerCase()
      const idx = byKey.get(key)
      if (idx === undefined) {
        byKey.set(key, mine.length)
        mine.push(row)
      } else {
        const cur = mine[idx]!
        cur.aliases = mergeUnique([cur.aliases, row.aliases], cur.canonical)
        if (!cur.item && row.item) cur.item = row.item
      }
    }

    for (const l of store.learned) {
      if (!l.deleted) {
        pushOrMerge({ id: `learned:${l.canonical}`, source: 'learned', canonical: l.canonical, aliases: l.aliases })
      }
    }
    for (const v of vocab.entries) {
      pushOrMerge({ id: `vocab:${v.canonical}`, source: 'vocab', canonical: v.canonical, aliases: v.aliases })
    }
    for (const it of items) {
      if (it.pile !== 'review' || d.accept[it.id] === true) {
        pushOrMerge({ id: it.id, source: 'import', canonical: it.canonical, aliases: it.aliases, item: it })
      } else if (d.accept[it.id] === false) {
        ignored.push({ id: it.id, source: 'import', canonical: it.canonical, aliases: it.aliases, item: it })
      }
    }
    return { mineRows: mine, ignoredRows: ignored }
  }, [store.learned, vocab.entries, items, d.accept])

  const tabItems = useMemo<SegmentItem<DictTab>[]>(
    () => [
      { value: 'mine', label: `我的词库 ${mineRows.length}`, short: `词库 ${mineRows.length}` },
      { value: 'context', label: `语境提示组 ${vocab.context.length}`, short: `语境 ${vocab.context.length}` },
      { value: 'ignored', label: `已忽略 ${ignoredRows.length}`, short: `忽略 ${ignoredRows.length}` },
    ],
    [mineRows.length, vocab.context.length, ignoredRows.length],
  )

  const needle = query.trim().toLowerCase()
  const shownMine = useMemo(() => {
    if (!needle) return mineRows
    return mineRows.filter(
      r => r.canonical.toLowerCase().includes(needle) || r.aliases.some(a => a.toLowerCase().includes(needle)),
    )
  }, [mineRows, needle])

  const shownContext = useMemo(() => {
    if (!needle) return vocab.context.map((g, idx) => ({ g, idx }))
    return vocab.context
      .map((g, idx) => ({ g, idx }))
      .filter(({ g }) =>
        g.triggers.some(t => t.toLowerCase().includes(needle)) ||
        g.terms.some(t => t.toLowerCase().includes(needle)),
      )
  }, [vocab.context, needle])

  const shownIgnored = useMemo(() => {
    if (!needle) return ignoredRows
    return ignoredRows.filter(
      r => r.canonical.toLowerCase().includes(needle) || r.aliases.some(a => a.toLowerCase().includes(needle)),
    )
  }, [ignoredRows, needle])

  const visibleMine = shownMine.slice(0, visibleLimit)

  const saveRow = async (row: UnifiedRow, canonical: string, aliases: string[]) => {
    try {
      if (row.source === 'vocab') {
        const next = await invoke<VocabFile>('save_vocab_entry', {
          canonical,
          aliases,
          prevCanonical: row.canonical,
        })
        setVocab(next)
      } else {
        // 已学词条或导入词条统一写入 learned 热更新层；若原导入词条改名则同步更新标准词映射
        const next = await invoke<LearnedStore>('save_learned_entry', {
          canonical,
          aliases,
          prevCanonical: row.source === 'learned' ? row.canonical : undefined,
        })
        setStore(next)
        if (row.item && canonical !== row.canonical) {
          void updateDecisions((x) => ({ ...x, canonical: { ...x.canonical, [row.item!.id]: canonical } }))
        }
      }
      toast(`已保存并热生效：${canonical}`)
      setEditingId(null)
    } catch (e) {
      toast(String(e))
    }
  }

  const removeRow = async (row: UnifiedRow) => {
    try {
      if (row.source === 'vocab') {
        const next = await invoke<VocabFile>('remove_vocab_entry', { canonical: row.canonical })
        setVocab(next)
        toast(`已移除 ${row.canonical}`)
      } else if (row.source === 'learned') {
        await callLearned('remove_learned', { canonical: row.canonical }, `已移除 ${row.canonical}`)
      } else if (row.item) {
        decide([row.item], false)
      }
      if (editingId === row.id) setEditingId(null)
    } catch (e) {
      toast(String(e))
    }
  }

  const saveContextGroup = async (index: number | 'new', nextGroup: ContextGroup) => {
    const groups = [...vocab.context]
    if (index === 'new') groups.unshift(nextGroup)
    else groups[index] = nextGroup
    try {
      const next = await invoke<VocabFile>('save_context_groups', { groups })
      setVocab(next)
      setCtxEdit(null)
      toast('语境提示组已热生效')
    } catch (e) {
      toast(String(e))
    }
  }

  const removeContextGroup = async (index: number) => {
    const groups = vocab.context.filter((_, i) => i !== index)
    try {
      const next = await invoke<VocabFile>('save_context_groups', { groups })
      setVocab(next)
      toast('已删除语境提示组')
    } catch (e) {
      toast(String(e))
    }
  }

  return (
    <div className="bento-stage flex flex-col gap-4">
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        <h2 className="text-section font-semibold text-ink">词典</h2>
        <Help title="词典">{DICT_HELP}</Help>

        <div className="ml-auto flex flex-wrap items-center gap-2">
          <TextInput
            className="w-56"
            size="sm"
            start={<HugeiconsIcon icon={Search01Icon} />}
            aria-label="搜索词条"
            placeholder="搜索标准词、别名或触发词"
            value={query}
            onValueChange={setQuery}
          />
          {tab === 'context' ? (
            <ActionButton
              ref={ctxBtnRef}
              tone="primary"
              icon={<HugeiconsIcon icon={Add01Icon} />}
              onClick={(e) => setCtxEdit({ index: 'new', origin: e.currentTarget })}
            >
              新增提示组
            </ActionButton>
          ) : (
            <ActionButton
              ref={addBtnRef}
              tone="primary"
              icon={<HugeiconsIcon icon={Add01Icon} />}
              onClick={() => setAddOpen(true)}
            >
              添加词条
            </ActionButton>
          )}
        </div>
      </header>

      {/* 待确认横幅：有待办时自动浮现，清空后完全收起 */}
      {pendingCount > 0 && (
        <section className="card stagger-in px-5 py-3.5 lg:px-6">
          <div className="flex flex-wrap items-center gap-2.5">
            <span className="text-label font-semibold text-ink">待确认</span>
            <Tag tone="amber">{pendingCount} 条</Tag>
            {review.length > 0 && pendingOpen && (
              <div className="ml-1 flex items-center gap-2">
                <ActionButton onClick={() => decide(review, false)}>全部忽略</ActionButton>
                <ActionButton tone="primary" onClick={() => decide(review, true)}>全部收入</ActionButton>
              </div>
            )}
            <ActionButton
              tone="quiet"
              className="ml-auto"
              icon={<HugeiconsIcon icon={pendingOpen ? ArrowUp01Icon : ArrowDown01Icon} />}
              onClick={() => setPendingOpen(v => !v)}
            >
              {pendingOpen ? '收起' : '展开处理'}
            </ActionButton>
          </div>

          {pendingOpen && (
            <ul className="rise-in mt-3 max-h-60 space-y-2 overflow-y-auto py-0.5 pr-1">
              {store.suggestions.map((s) => (
                <li key={`s:${s.wrong}->${s.right}`} className="item-card flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                  <div className="flex min-w-0 flex-wrap items-center gap-2 text-body">
                    <span className="text-muted line-through">{s.wrong}</span>
                    <span className="text-faint">→</span>
                    <span className="font-semibold text-ink">{s.right}</span>
                    <Tag tone="amber">改过 {s.count} 次</Tag>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <ActionButton onClick={() => void callLearned('dismiss_suggestion', { wrong: s.wrong, right: s.right }, `已忽略 ${s.wrong} → ${s.right}`)}>
                      忽略
                    </ActionButton>
                    <ActionButton tone="primary" onClick={() => void acceptTerm(s.wrong, s.right)}>
                      收入
                    </ActionButton>
                  </div>
                </li>
              ))}
              {review.map((it) => (
                <li key={it.id} className="item-card flex items-center justify-between gap-3 px-4 py-2.5">
                  <div className="min-w-0 flex-1">
                    <span className="truncate text-body font-semibold text-ink" title={it.reasons.join('；') || it.canonical}>
                      {it.canonical}
                    </span>
                    {it.reasons.length > 0 && (
                      <span className="ml-2 text-meta text-muted">{it.reasons[0]}</span>
                    )}
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <ActionButton onClick={() => decide([it], false)}>忽略</ActionButton>
                    <ActionButton tone="primary" onClick={() => decide([it], true)}>收入</ActionButton>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>
      )}

      {/* 主导航分段 */}
      <div className="flex flex-wrap items-center justify-between gap-3 px-0.5">
        <SegmentTrack
          variant="inset"
          compact
          ariaLabel="词典视图"
          items={tabItems}
          value={tab}
          onChange={(v) => { setTab(v); setEditingId(null) }}
        />
      </div>

      {/* 视角 1：我的词库（统一词条操作，按需挂载单个编辑器、分批渲染，彻底零卡顿） */}
      {tab === 'mine' && (
        !shownMine.length ? (
          <div className="card p-6">
            <Empty>{needle ? '没有找到匹配的词条' : '还没有词条，点右上角「添加词条」开始'}</Empty>
          </div>
        ) : (
          <div className="space-y-3">
            <ul className="space-y-2.5">
              {visibleMine.map(row => {
                const isEditing = editingId === row.id
                const v = row.item?.version
                return (
                  <li
                    key={row.id}
                    className={`item-card px-5 py-3.5 lg:px-6 ${isEditing ? 'is-editing' : ''}`}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                        <span className="text-label font-semibold text-ink">{row.canonical}</span>
                        {v && (
                          <Tag tone="blue">
                            {[v.series.join(' '), v.version.join(' '), v.tier.join(' ')].filter(Boolean).join(' · ')}
                          </Tag>
                        )}
                        {/* 编辑展开时隐藏顶行只读别名，避免同一组别名在上下重复出现两遍 */}
                        {!isEditing && row.aliases.map(a => <Tag key={a}>{a}</Tag>)}
                      </div>

                      <div className="flex shrink-0 items-center gap-1.5">
                        <ActionButton
                          tone={isEditing ? 'quiet' : 'default'}
                          icon={<HugeiconsIcon icon={isEditing ? ArrowUp01Icon : ArrowDown01Icon} />}
                          onClick={() => setEditingId(isEditing ? null : row.id)}
                        >
                          {isEditing ? '收起' : '编辑'}
                        </ActionButton>
                        <ActionButton
                          iconOnly
                          aria-label={`移除 ${row.canonical}`}
                          title={`移除 ${row.canonical}`}
                          icon={<HugeiconsIcon icon={Delete02Icon} />}
                          onClick={() => void removeRow(row)}
                        />
                      </div>
                    </div>

                    {isEditing && (
                      <div className="rise-in">
                        <InlineTermEditor
                          canonical={row.canonical}
                          aliases={row.aliases}
                          onCancel={() => setEditingId(null)}
                          onSave={(c, a) => void saveRow(row, c, a)}
                        />
                      </div>
                    )}
                  </li>
                )
              })}
            </ul>

            {shownMine.length > visibleMine.length && (
              <div className="flex justify-center py-2">
                <ActionButton tone="quiet" onClick={() => setVisibleLimit(n => n + VISIBLE_STEP)}>
                  显示更多（已显示 {visibleMine.length} / {shownMine.length} 条）
                </ActionButton>
              </div>
            )}
          </div>
        )
      )}

      {/* 视角 2：语境提示组（vocab.json context 可视化免重启编辑） */}
      {tab === 'context' && (
        <div className="space-y-2.5">
          {!shownContext.length ? (
            <div className="card p-6">
              <Empty>{needle ? '没有匹配的语境提示组' : '暂无语境提示组，点右上角「新增提示组」创建'}</Empty>
            </div>
          ) : (
            shownContext.map(({ g, idx }, gi) => (
              <section
                key={idx}
                className="item-card stagger-in flex flex-wrap items-center justify-between gap-4 px-5 py-4 lg:px-6"
                style={{ '--i': Math.min(gi, 6) } as React.CSSProperties}
              >
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-3">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="mr-1 text-meta text-muted">触发</span>
                    {g.triggers.map(t => <Tag key={t}>{t}</Tag>)}
                  </div>
                  <HugeiconsIcon icon={ArrowRight01Icon} size={15} className="shrink-0 text-faint" />
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="mr-1 text-meta text-muted">提示</span>
                    {g.terms.map(t => <Tag key={t} tone="green">{t}</Tag>)}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <ActionButton onClick={(e) => setCtxEdit({ index: idx, origin: e.currentTarget })}>编辑</ActionButton>
                  <ActionButton
                    iconOnly
                    aria-label="删除提示组"
                    icon={<HugeiconsIcon icon={Delete02Icon} />}
                    onClick={() => void removeContextGroup(idx)}
                  />
                </div>
              </section>
            ))
          )}
        </div>
      )}

      {/* 视角 3：已忽略 */}
      {tab === 'ignored' && (
        !shownIgnored.length ? (
          <div className="card p-6">
            <Empty>{needle ? '没有匹配的已忽略词条' : '没有已忽略的词条'}</Empty>
          </div>
        ) : (
          <ul className="space-y-2.5">
            {shownIgnored.map(row => (
              <li key={row.id} className="item-card flex flex-wrap items-center justify-between gap-3 px-5 py-3.5 lg:px-6">
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                  <span className="text-label font-medium text-muted">{row.canonical}</span>
                  {row.aliases.map(a => <Tag key={a}>{a}</Tag>)}
                </div>
                {row.item && (
                  <ActionButton tone="primary" onClick={() => decide([row.item!], true)}>恢复收入</ActionButton>
                )}
              </li>
            ))}
          </ul>
        )
      )}

      {addOpen && (
        <AddTermDialog
          origin={addBtnRef.current}
          onSubmit={async (canonical, aliases) => {
            try {
              const next = await invoke<LearnedStore>('save_learned_entry', { canonical, aliases })
              setStore(next)
              toast(`已收入我的词库并热生效：${canonical}`)
              setAddOpen(false)
            } catch (e) {
              toast(String(e))
            }
          }}
          onClose={() => setAddOpen(false)}
        />
      )}

      {ctxEdit && (
        <ContextGroupDialog
          origin={ctxEdit.origin}
          initial={ctxEdit.index === 'new' ? { triggers: [], terms: [] } : vocab.context[ctxEdit.index]}
          onSubmit={(g) => void saveContextGroup(ctxEdit.index, g)}
          onClose={() => setCtxEdit(null)}
        />
      )}
    </div>
  )
}

function InlineTermEditor({
  canonical: initCanonical,
  aliases: initAliases,
  onCancel,
  onSave,
}: {
  canonical: string
  aliases: string[]
  onCancel: () => void
  onSave: (canonical: string, aliases: string[]) => void
}) {
  const [canonical, setCanonical] = useState(initCanonical)
  const [aliases, setAliases] = useState<string[]>(initAliases)
  const [draftAlias, setDraftAlias] = useState('')

  const addDraft = () => {
    const extra = splitList(draftAlias)
    if (!extra.length) return
    setAliases(prev => {
      const seen = new Set(prev.map(x => x.toLowerCase()))
      const next = [...prev]
      for (const a of extra) {
        if (!seen.has(a.toLowerCase()) && a.toLowerCase() !== canonical.trim().toLowerCase()) {
          seen.add(a.toLowerCase())
          next.push(a)
        }
      }
      return next
    })
    setDraftAlias('')
  }

  const commit = () => {
    const c = canonical.trim()
    if (!c) return
    const extra = splitList(draftAlias)
    const merged = [...aliases]
    for (const a of extra) {
      if (!merged.some(x => x.toLowerCase() === a.toLowerCase()) && a.toLowerCase() !== c.toLowerCase()) {
        merged.push(a)
      }
    }
    onSave(c, merged)
  }

  return (
    <div className="mt-3.5 space-y-3 border-t border-line pt-3.5">
      <div className="grid gap-3 sm:grid-cols-[220px_minmax(0,1fr)]">
        <div>
          <label className="mb-1.5 block text-meta font-medium text-muted">标准写法</label>
          <TextInput
            size="sm"
            aria-label="标准写法"
            value={canonical}
            maxLength={80}
            onValueChange={setCanonical}
          />
        </div>
        <div>
          <label className="mb-1.5 block text-meta font-medium text-muted">新增误听别名（回车或逗号添加）</label>
          <div className="flex items-center gap-2">
            <TextInput
              size="sm"
              className="min-w-0 flex-1"
              placeholder="如 Chatfly、A light"
              value={draftAlias}
              onValueChange={setDraftAlias}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault()
                  addDraft()
                } else if (e.key === 'Escape') {
                  onCancel()
                }
              }}
            />
            <ActionButton onClick={addDraft}>加别名</ActionButton>
          </div>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-3 pt-0.5">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
          {aliases.length === 0 && <span className="text-meta text-faint">暂无别名（仅作为标准词召回）</span>}
          {aliases.map(a => (
            <span key={a} className="chip-pop inline-flex h-7 items-center gap-1 rounded-full bg-ink/[0.065] px-2.5 text-meta font-medium text-ink-2 ring-1 ring-line">
              {a}
              <button
                type="button"
                aria-label={`移除别名 ${a}`}
                className="inline-flex size-4 cursor-pointer items-center justify-center rounded-full text-faint transition-colors hover:bg-ink/10 hover:text-ink"
                onClick={() => setAliases(prev => prev.filter(x => x !== a))}
              >
                <HugeiconsIcon icon={Cancel01Icon} size={11} />
              </button>
            </span>
          ))}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <ActionButton onClick={onCancel}>取消</ActionButton>
          <ActionButton tone="primary" disabled={!canonical.trim()} onClick={commit}>
            保存并生效
          </ActionButton>
        </div>
      </div>
    </div>
  )
}

function AddTermDialog({
  origin,
  onSubmit,
  onClose,
}: {
  origin: HTMLElement | null
  onSubmit: (canonical: string, aliases: string[]) => Promise<void>
  onClose: () => void
}) {
  const [right, setRight] = useState('')
  const [wrong, setWrong] = useState('')
  const [busy, setBusy] = useState(false)

  const handle = async (e: FormEvent) => {
    e.preventDefault()
    if (!right.trim() || busy) return
    setBusy(true)
    try {
      await onSubmit(right.trim(), splitList(wrong))
    } finally {
      setBusy(false)
    }
  }

  return (
    <ModalDialog labelledby="add-term-title" maxWidth={520} origin={origin} onClose={onClose}>
      <form className="space-y-4 p-1.5" onSubmit={(e) => void handle(e)}>
        <div className="flex items-start gap-3">
          <span className="inline-grid size-9 shrink-0 place-items-center rounded-2xl bg-brand-soft text-brand-strong">
            <HugeiconsIcon icon={Add01Icon} size={18} />
          </span>
          <div className="min-w-0 flex-1">
            <h3 id="add-term-title" className="text-section font-semibold text-ink">添加词条</h3>
            <p className="mt-0.5 text-meta text-muted">支持逗号分隔多个误听别名，保存后立即热生效</p>
          </div>
        </div>

        <div className="well p-4">
          <div className="grid items-end gap-3 sm:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)]">
            <div>
              <label className="mb-1.5 flex items-center gap-1.5 text-hint font-medium text-ink-2">
                <span className="size-1.5 rounded-full bg-muted" />
                常见误听（可选）
              </label>
              <TextInput
                placeholder="如 三股脉络、A light"
                value={wrong}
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
                placeholder="如 Alight、山谷 Valley"
                value={right}
                maxLength={80}
                onValueChange={setRight}
                autoFocus
              />
            </div>
          </div>
        </div>

        <div className="flex justify-end gap-2 pt-1">
          <ActionButton onClick={onClose}>取消</ActionButton>
          <ActionButton type="submit" tone="primary" disabled={!right.trim() || busy}>
            {busy ? '保存中…' : '保存并生效'}
          </ActionButton>
        </div>
      </form>
    </ModalDialog>
  )
}

function ContextGroupDialog({
  origin,
  initial,
  onSubmit,
  onClose,
}: {
  origin: HTMLElement | null
  initial: ContextGroup
  onSubmit: (group: ContextGroup) => void
  onClose: () => void
}) {
  const [triggersText, setTriggersText] = useState(initial.triggers.join('、'))
  const [termsText, setTermsText] = useState(initial.terms.join('、'))
  const triggers = splitList(triggersText)
  const terms = splitList(termsText)

  const submit = (e: FormEvent) => {
    e.preventDefault()
    if (!triggers.length || !terms.length) return
    onSubmit({ triggers, terms })
  }

  return (
    <ModalDialog labelledby="ctx-group-title" maxWidth={520} origin={origin} onClose={onClose}>
      <form className="space-y-4 p-1.5" onSubmit={submit}>
        <div>
          <h3 id="ctx-group-title" className="text-section font-semibold text-ink">语境提示组</h3>
          <p className="mt-0.5 text-meta text-muted">逗号或顿号分隔多个词；保存后立即热重载，无需重启</p>
        </div>

        <div className="space-y-3">
          <div>
            <label className="mb-1.5 block text-hint font-medium text-ink-2">当口述出现这些触发词</label>
            <TextInput
              placeholder="如 认测、转落、山谷管理"
              value={triggersText}
              onValueChange={setTriggersText}
              autoFocus
            />
          </div>
          <div>
            <label className="mb-1.5 block text-hint font-medium text-ink-2">向云端整理提示这些目标词</label>
            <TextInput
              placeholder="如 深度润色、转录、山谷Valley"
              value={termsText}
              onValueChange={setTermsText}
            />
          </div>
        </div>

        {(triggers.length > 0 || terms.length > 0) && (
          <div className="well flex flex-wrap items-center gap-1.5 px-3.5 py-2.5 text-meta">
            {triggers.slice(0, 6).map(t => <Tag key={`tr-${t}`}>{t}</Tag>)}
            {triggers.length > 0 && terms.length > 0 && <HugeiconsIcon icon={ArrowRight01Icon} size={13} className="text-faint" />}
            {terms.slice(0, 6).map(t => <Tag key={`tm-${t}`} tone="green">{t}</Tag>)}
          </div>
        )}

        <div className="flex justify-end gap-2 pt-1">
          <ActionButton onClick={onClose}>取消</ActionButton>
          <ActionButton type="submit" tone="primary" disabled={!triggers.length || !terms.length}>
            保存并热生效
          </ActionButton>
        </div>
      </form>
    </ModalDialog>
  )
}
