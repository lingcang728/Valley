import { useSyncExternalStore } from 'react'
import { toast } from '@/components/liquid-glass/glass-toast'
import { invoke } from '@tauri-apps/api/core'
import source from '@/data/typeless-dictionary.json'
import { triage } from '@/lib/triage'
import { isTauri } from '@/lib/config'
import { autoPublishEffectiveDictionary } from '@/lib/desktopSync'

export interface AliasEntry {
  canonical: string
  aliases: string[]
}

export interface DictionaryDecisions {
  accept: Record<string, boolean>
  canonical: Record<string, string>
}

const key = 'valley.dictionaryDecisions'
let base: ReturnType<typeof triage> | undefined
let snapshot: DictionaryDecisions | null = null
const subscribers = new Set<() => void>()
let initializing: Promise<void> | undefined
let queue = Promise.resolve()

function publish(next: DictionaryDecisions) {
  snapshot = next
  subscribers.forEach(f => f())
  try {
    localStorage.setItem(key, JSON.stringify(next))
  } catch {
    toast('词典本地副本保存失败')
  }
}

function subscribe(fn: () => void) {
  subscribers.add(fn)
  return () => { subscribers.delete(fn) }
}

export function useDecisions() {
  return useSyncExternalStore(subscribe, () => snapshot)
}

/** 迁移和展示共用一份分拣结果。新版词典直接打开听写页时无需计算。 */
export function dictionaryItems(canonical: DictionaryDecisions['canonical']) {
  base ??= triage(source.entries.map(e => e.term))
  return base.items.map(it => {
    const c = canonical[it.id]
    if (!c || c === it.canonical) return it
    return { ...it, canonical: c, aliases: [it.canonical, ...it.aliases].filter(a => a !== c) }
  })
}

export function buildActiveEntries(d: DictionaryDecisions): AliasEntry[] {
  return dictionaryItems(d.canonical)
    .filter((it) => (it.pile === 'review' ? d.accept[it.id] === true : true))
    .map((it) => ({ canonical: it.canonical, aliases: it.aliases }))
}

async function persist(decisions: DictionaryDecisions) {
  const entries = buildActiveEntries(decisions)
  if (isTauri()) {
    await invoke('set_dictionary', { decisions, entries })
  }
  publish(decisions)
  await autoPublishEffectiveDictionary(entries)
}

export function updateDecisions(change: (previous: DictionaryDecisions) => DictionaryDecisions) {
  const attempt = queue.then(async () => {
    if (!snapshot) return
    const next = change(snapshot)
    if (next !== snapshot) await persist(next)
  })
  queue = attempt.catch(() => { toast('词典保存失败，请重试') })
  return attempt.then(() => true, () => false)
}

async function initialize() {
  const saved = isTauri() ? await invoke<DictionaryDecisions | null>('get_decisions') : null
  if (saved) {
    publish(saved)
    // 旧版把内置别名也拼进了词条；空闲时按当前分拣重推一次，后端没变化就不写盘。
    requestIdleCallback(() => { void updateDecisions(d => ({ ...d })) })
    return
  }
  const raw = localStorage.getItem(key)
  const legacy = raw ? JSON.parse(raw) as DictionaryDecisions : { accept: {}, canonical: {} }
  if (!legacy.accept || !legacy.canonical || Object.values(legacy.accept).some(v => typeof v !== 'boolean')) {
    throw new Error('旧词典格式异常')
  }
  await persist(legacy)
}

export function syncStoredDictionaryToBackend() {
  initializing ??= initialize().catch(() => {
    initializing = undefined
    toast('词典读取失败，已保留原有记录', { action: { label: '重试', onAction: syncStoredDictionaryToBackend } })
  })
}
