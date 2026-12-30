// 词典：统一 `words.json` 免重启热更新工作台（我的词库 / 语境提示组 / 已忽略）。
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
import { ActionButton, Empty, Help, Tag, TextInput } from './ui'

interface Snippet {id: string; triggers: string[]; expansion: string; deleted: boolean}
type DictTab = 'snippet' | 'mine' | 'context' | 'ignored'
type WordState = 'active' | 'review' | 'ignored'

interface WordEntry {
  id: string
  canonical: string
  aliases: string[]
  state: WordState
  updated: number
  deleted: boolean
  device: string
}

interface SyncContextGroup {
  id: string
  triggers: string[]
  terms: string[]
  updated: number
  deleted: boolean
  device: string
}

interface SyncSuggestion {
  id: string
  wrong: string
  right: string
  count: number
  last: string
  app: string
  updated: number
  deleted: boolean
  device: string
}

interface WordsFile {
  version: number
  words: WordEntry[]
  snippets?: Snippet[]
  contexts: SyncContextGroup[]
  suggestions: SyncSuggestion[]
}

const EMPTY_WORDS: WordsFile = { version: 1, words: [], contexts: [], suggestions: [] }
const VISIBLE_STEP = 48

const DICT_HELP = `#### 我的词库（免重启热生效）
所有生效专名与误听别名统一存在 \`words.json\` 中，支持行内增删别名、改名与删除，保存后立刻生效并同步到其他设备。

#### 语境提示组
当口述里出现左侧任意触发词（如「认测 / 转落」），自动把右侧目标词放入云端 \`<terms>\` 提示，补足中文同音误听。`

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

export function DictionaryPage() {
  const [data, setData] = useState<WordsFile | null>(null)
  const [error, setError] = useState('')
  const [tab, setTab] = useState<DictTab>('mine')
  const [query, setQuery] = useState('')
  const [visibleLimit, setVisibleLimit] = useState(VISIBLE_STEP)
  const [pendingOpen, setPendingOpen] = useState(true)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [addOpen, setAddOpen] = useState(false)
  const [snippet, editSnippet] = useState<{item: Partial<Snippet>; origin: HTMLElement; triggerText: string} | null>(null)
  const [ctxEdit, setCtxEdit] = useState<{ group: SyncContextGroup | null; origin: HTMLElement | null } | null>(null)
  const addBtnRef = useRef<HTMLButtonElement | null>(null)
  const ctxBtnRef = useRef<HTMLButtonElement | null>(null)

  useEffect(() => {
    if (!isTauri()) {
      setData(EMPTY_WORDS)
      return
    }
    void invoke<WordsFile>('get_words')
      .then((res) => {
        setData(res)
        setError('')
      })
      .catch((e) => {
        setData(EMPTY_WORDS)
        setError(String(e))
      })
    const off = listen<WordsFile>('words-updated', ({ payload }) => setData(payload))
    return () => { void off.then((f) => f()) }
  }, [])

  useEffect(() => {
    setVisibleLimit(VISIBLE_STEP)
  }, [tab, query])

  const file = data ?? EMPTY_WORDS

  const { mineRows, reviewWords, ignoredRows, liveContexts, liveSnippets, liveSuggestions } = useMemo(() => {
    const mine: WordEntry[] = []
    const review: WordEntry[] = []
    const ignored: WordEntry[] = []
    for (const w of file.words) {
      if (w.deleted) continue
      if (w.state === 'active') mine.push(w)
      else if (w.state === 'review') review.push(w)
      else ignored.push(w)
    }
    return {
      mineRows: mine,
      reviewWords: review,
      ignoredRows: ignored,
      liveContexts: file.contexts.filter((c) => !c.deleted),
      liveSnippets: (file.snippets ?? []).filter((s) => !s.deleted),
      liveSuggestions: file.suggestions.filter((s) => !s.deleted),
    }
  }, [file])

  const pendingCount = liveSuggestions.length + reviewWords.length

  const tabItems = useMemo<SegmentItem<DictTab>[]>(
    () => [
      { value: 'mine', label: `我的词库 ${mineRows.length}`, short: `词库 ${mineRows.length}` },
      { value: 'context', label: `语境提示组 ${liveContexts.length}`, short: `语境 ${liveContexts.length}` },
      { value: 'snippet', label: `快捷短语 ${liveSnippets.length}`, short: `短语 ${liveSnippets.length}` },
      { value: 'ignored', label: `已忽略 ${ignoredRows.length}`, short: `忽略 ${ignoredRows.length}` },
    ],
    [mineRows.length, liveContexts.length, liveSnippets.length, ignoredRows.length],
  )

  const needle = query.trim().toLowerCase()
  const shownMine = useMemo(() => {
    if (!needle) return mineRows
    return mineRows.filter(
      (r) => r.canonical.toLowerCase().includes(needle) || r.aliases.some((a) => a.toLowerCase().includes(needle)),
    )
  }, [mineRows, needle])

  const shownContext = useMemo(() => {
    if (!needle) return liveContexts
    return liveContexts.filter(
      (g) =>
        g.triggers.some((t) => t.toLowerCase().includes(needle)) ||
        g.terms.some((t) => t.toLowerCase().includes(needle)),
    )
  }, [liveContexts, needle])

  const shownIgnored = useMemo(() => {
    if (!needle) return ignoredRows
    return ignoredRows.filter(
      (r) => r.canonical.toLowerCase().includes(needle) || r.aliases.some((a) => a.toLowerCase().includes(needle)),
    )
  }, [ignoredRows, needle])

  const shownSnippets = useMemo(() => {
    if (!needle) return liveSnippets
    return liveSnippets.filter((s) =>
      [...s.triggers, s.expansion].some((v) => v.toLowerCase().includes(needle)),
    )
  }, [liveSnippets, needle])

  const visibleMine = shownMine.slice(0, visibleLimit)

  const callWords = async (cmd: string, args: Record<string, unknown>, done?: string, undo?: () => void) => {
    if (!isTauri()) return null
    try {
      const next = await invoke<WordsFile>(cmd, args)
      setData(next)
      if (done) toast(done, { id: 'words-op', ...(undo ? { action: { label: '撤销', onAction: undo } } : {}) })
      return next
    } catch (e) {
      toast(String(e))
      return null
    }
  }

  const acceptTerm = (wrong: string, right: string) =>
    callWords(
      'accept_suggestion',
      { wrong, right },
      `已收入 ${right}`,
      wrong ? () => void callWords('undo_learned', { wrong, right }) : undefined,
    )

  const saveRow = async (row: WordEntry, canonical: string, aliases: string[]) => {
    const res = await callWords(
      'save_word',
      { canonical, aliases, state: 'active', prevId: row.id },
      `已保存并热生效：${canonical}`,
    )
    if (res) setEditingId(null)
  }

  const removeRow = async (row: WordEntry) => {
    const res = await callWords(
      'delete_word',
      { id: row.id },
      `已删除 ${row.canonical}（会从所有设备删除）`,
      () => void callWords('save_word', { canonical: row.canonical, aliases: row.aliases, state: row.state }),
    )
    if (res && editingId === row.id) setEditingId(null)
  }

  const setReviewBatch = async (list: WordEntry[], state: WordState) => {
    for (const w of list) {
      await callWords('set_word_state', { id: w.id, state })
    }
    toast(`${state === 'active' ? '已收入' : '已忽略'} ${list.length} 条`)
  }

  if (data === null) {
    return (
      <div role="status" className="bento-stage flex min-h-48 items-center justify-center text-body text-muted">
        正在读取词典…
      </div>
    )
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
          {tab === 'snippet' ? (
            <ActionButton tone="primary" onClick={e=>editSnippet({item:{},origin:e.currentTarget,triggerText:''})}>新增短语</ActionButton>
          ) : tab === 'context' ? (
            <ActionButton
              ref={ctxBtnRef}
              tone="primary"
              icon={<HugeiconsIcon icon={Add01Icon} />}
              onClick={(e) => setCtxEdit({ group: null, origin: e.currentTarget })}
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

      {error && (
        <div role="alert" className="card px-5 py-3.5 text-hint text-danger">
          {error}
        </div>
      )}

      {/* 待确认横幅：有待办时自动浮现，清空后完全收起 */}
      {pendingCount > 0 && (
        <section className="card stagger-in px-5 py-3.5 lg:px-6">
          <div className="flex flex-wrap items-center gap-2.5">
            <span className="text-label font-semibold text-ink">待确认</span>
            <Tag tone="amber">{pendingCount} 条</Tag>
            {reviewWords.length > 0 && pendingOpen && (
              <div className="ml-1 flex items-center gap-2">
                <ActionButton onClick={() => void setReviewBatch(reviewWords, 'ignored')}>全部忽略</ActionButton>
                <ActionButton tone="primary" onClick={() => void setReviewBatch(reviewWords, 'active')}>全部收入</ActionButton>
              </div>
            )}
            <ActionButton
              tone="quiet"
              className="ml-auto"
              icon={<HugeiconsIcon icon={pendingOpen ? ArrowUp01Icon : ArrowDown01Icon} />}
              onClick={() => setPendingOpen((v) => !v)}
            >
              {pendingOpen ? '收起' : '展开处理'}
            </ActionButton>
          </div>

          {pendingOpen && (
            <ul className="rise-in mt-3 max-h-60 space-y-2 overflow-y-auto py-0.5 pr-1">
              {liveSuggestions.map((s) => (
                <li key={s.id} className="item-card flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                  <div className="flex min-w-0 flex-wrap items-center gap-2 text-body">
                    <span className="text-muted line-through">{s.wrong}</span>
                    <span className="text-faint">→</span>
                    <span className="font-semibold text-ink">{s.right}</span>
                    <Tag tone="amber">改过 {s.count} 次</Tag>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <ActionButton onClick={() => void callWords('dismiss_suggestion', { wrong: s.wrong, right: s.right }, `已忽略 ${s.wrong} → ${s.right}`)}>
                      忽略
                    </ActionButton>
                    <ActionButton tone="primary" onClick={() => void acceptTerm(s.wrong, s.right)}>
                      收入
                    </ActionButton>
                  </div>
                </li>
              ))}
              {reviewWords.map((w) => (
                <li key={w.id} className="item-card flex items-center justify-between gap-3 px-4 py-2.5">
                  <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5">
                    <span className="truncate text-body font-semibold text-ink">{w.canonical}</span>
                    {w.aliases.map((a) => <Tag key={a}>{a}</Tag>)}
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <ActionButton onClick={() => void callWords('set_word_state', { id: w.id, state: 'ignored' }, `已忽略 ${w.canonical}`)}>忽略</ActionButton>
                    <ActionButton tone="primary" onClick={() => void callWords('set_word_state', { id: w.id, state: 'active' }, `已收入 ${w.canonical}`)}>收入</ActionButton>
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

      {/* 视角 1：我的词库 */}
      {tab === 'mine' && (
        !shownMine.length ? (
          <div className="card p-6">
            <Empty>{needle ? '没有找到匹配的词条' : '还没有词条，点右上角「添加词条」开始'}</Empty>
          </div>
        ) : (
          <div className="space-y-3">
            <ul className="space-y-2.5">
              {visibleMine.map((row) => {
                const isEditing = editingId === row.id
                return (
                  <li
                    key={row.id}
                    className={`item-card px-5 py-3.5 lg:px-6 ${isEditing ? 'is-editing' : ''}`}
                  >
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
                        <span className="text-label font-semibold text-ink">{row.canonical}</span>
                        {!isEditing && row.aliases.map((a) => <Tag key={a}>{a}</Tag>)}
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
                          aria-label={`删除 ${row.canonical}`}
                          title={`删除 ${row.canonical}（会从所有设备删除）`}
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
                <ActionButton tone="quiet" onClick={() => setVisibleLimit((n) => n + VISIBLE_STEP)}>
                  显示更多（已显示 {visibleMine.length} / {shownMine.length} 条）
                </ActionButton>
              </div>
            )}
          </div>
        )
      )}

      {tab === 'snippet' && (
        !shownSnippets.length ? (
          <div className="card p-6">
            <Empty>{needle ? '没有匹配的快捷短语' : '点「新增短语」设置整句口令'}</Empty>
          </div>
        ) : (
          <div className="space-y-3">
            {shownSnippets.map((s) => (
              <div key={s.id} className="card flex items-center gap-3 p-4">
                <div className="min-w-0 flex-1"><strong>{s.triggers.join('、')}</strong><p className="truncate">{s.expansion}</p></div>
                <ActionButton onClick={(e) => editSnippet({ item: s, origin: e.currentTarget, triggerText: s.triggers.join('、') })}>编辑</ActionButton>
                <ActionButton onClick={() => void callWords('save_snippet', { id: s.id, triggers: [], expansion: '' }, '已删除快捷短语')}>删除</ActionButton>
              </div>
            ))}
          </div>
        )
      )}
      {snippet && <ModalDialog labelledby="snippet-title" origin={snippet.origin} maxWidth={520} onClose={()=>editSnippet(null)}>
        <form className="space-y-4 p-2" onSubmit={async e=>{
          e.preventDefault()
          const fields=new FormData(e.currentTarget)
          const triggers=splitList(snippet.triggerText)
          const expansion=String(fields.get('expansion'))
          if (triggers.length && expansion.trim() && await callWords('save_snippet',{id:snippet.item.id??null,triggers,expansion},'快捷短语已生效')) editSnippet(null)
        }}>
          <h3 id="snippet-title" className="text-section font-semibold">快捷短语</h3>
          <TextInput name="triggers" aria-label="整句口令" placeholder="整句口令，用顿号分隔" value={snippet.triggerText} onValueChange={triggerText=>editSnippet({...snippet,triggerText})} required />
          <textarea className="well w-full resize-y p-3 text-body" required rows={6} name="expansion" placeholder="展开正文" defaultValue={snippet.item.expansion}/>
          <div className="flex justify-end gap-2"><ActionButton type="button" onClick={()=>editSnippet(null)}>取消</ActionButton><ActionButton type="submit" tone="primary">保存</ActionButton></div>
        </form>
      </ModalDialog>}
      {/* 视角 2：语境提示组 */}
      {tab === 'context' && (
        <div className="space-y-2.5">
          {!shownContext.length ? (
            <div className="card p-6">
              <Empty>{needle ? '没有匹配的语境提示组' : '暂无语境提示组，点右上角「新增提示组」创建'}</Empty>
            </div>
          ) : (
            shownContext.map((g, gi) => (
              <section
                key={g.id}
                className="item-card stagger-in flex flex-wrap items-center justify-between gap-4 px-5 py-4 lg:px-6"
                style={{ '--i': Math.min(gi, 6) } as React.CSSProperties}
              >
                <div className="flex min-w-0 flex-1 flex-wrap items-center gap-3">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="mr-1 text-meta text-muted">触发</span>
                    {g.triggers.map((t) => <Tag key={t}>{t}</Tag>)}
                  </div>
                  <HugeiconsIcon icon={ArrowRight01Icon} size={15} className="shrink-0 text-faint" />
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="mr-1 text-meta text-muted">提示</span>
                    {g.terms.map((t) => <Tag key={t} tone="green">{t}</Tag>)}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <ActionButton onClick={(e) => setCtxEdit({ group: g, origin: e.currentTarget })}>编辑</ActionButton>
                  <ActionButton
                    iconOnly
                    aria-label="删除提示组"
                    title="删除提示组（会从所有设备删除）"
                    icon={<HugeiconsIcon icon={Delete02Icon} />}
                    onClick={() => void callWords('delete_context_group', { id: g.id }, '已删除语境提示组')}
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
            {shownIgnored.map((row) => (
              <li key={row.id} className="item-card flex flex-wrap items-center justify-between gap-3 px-5 py-3.5 lg:px-6">
                <div className="flex min-w-0 flex-wrap items-center gap-2">
                  <span className="text-label font-medium text-muted">{row.canonical}</span>
                  {row.aliases.map((a) => <Tag key={a}>{a}</Tag>)}
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <ActionButton tone="primary" onClick={() => void callWords('set_word_state', { id: row.id, state: 'active' }, `已恢复收入 ${row.canonical}`)}>
                    恢复收入
                  </ActionButton>
                  <ActionButton
                    iconOnly
                    aria-label={`删除 ${row.canonical}`}
                    icon={<HugeiconsIcon icon={Delete02Icon} />}
                    onClick={() => void removeRow(row)}
                  />
                </div>
              </li>
            ))}
          </ul>
        )
      )}

      {addOpen && (
        <AddTermDialog
          origin={addBtnRef.current}
          onSubmit={async (canonical, aliases) => {
            const res = await callWords('save_word', { canonical, aliases, state: 'active' }, `已收入我的词库并热生效：${canonical}`)
            if (res) setAddOpen(false)
          }}
          onClose={() => setAddOpen(false)}
        />
      )}

      {ctxEdit && (
        <ContextGroupDialog
          origin={ctxEdit.origin}
          initial={ctxEdit.group ? { triggers: ctxEdit.group.triggers, terms: ctxEdit.group.terms } : { triggers: [], terms: [] }}
          onSubmit={async ({ triggers, terms }) => {
            const res = await callWords(
              'save_context_group',
              { id: ctxEdit.group?.id ?? null, triggers, terms },
              '语境提示组已热生效',
            )
            if (res) setCtxEdit(null)
          }}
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
    setAliases((prev) => {
      const seen = new Set(prev.map((x) => x.toLowerCase()))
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
      if (!merged.some((x) => x.toLowerCase() === a.toLowerCase()) && a.toLowerCase() !== c.toLowerCase()) {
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
          {aliases.map((a) => (
            <span key={a} className="chip-pop inline-flex h-7 items-center gap-1 rounded-full bg-ink/[0.065] px-2.5 text-meta font-medium text-ink-2 ring-1 ring-line">
              {a}
              <button
                type="button"
                aria-label={`移除别名 ${a}`}
                className="inline-flex size-4 cursor-pointer items-center justify-center rounded-full text-faint transition-colors hover:bg-ink/10 hover:text-ink"
                onClick={() => setAliases((prev) => prev.filter((x) => x !== a))}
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
  initial: { triggers: string[]; terms: string[] }
  onSubmit: (group: { triggers: string[]; terms: string[] }) => void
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
            {triggers.slice(0, 6).map((t) => <Tag key={`tr-${t}`}>{t}</Tag>)}
            {triggers.length > 0 && terms.length > 0 && <HugeiconsIcon icon={ArrowRight01Icon} size={13} className="text-faint" />}
            {terms.slice(0, 6).map((t) => <Tag key={`tm-${t}`} tone="green">{t}</Tag>)}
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
