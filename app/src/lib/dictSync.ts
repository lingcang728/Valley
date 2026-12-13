import { useSyncExternalStore } from 'react'
import { toast } from '@/components/liquid-glass/glass-toast'
import { invoke } from '@tauri-apps/api/core'
import source from '@/data/starter-dictionary.json'
import seed from '@/data/seed-aliases.json'
import type { AliasEntry } from '@/lib/alias'
import { triage } from '@/lib/triage'
import { isTauri } from '@/lib/config'

export interface DictionaryDecisions {
  accept: Record<string, boolean>
  canonical: Record<string, string>
  /** Independent opt-in. Missing on existing dictionary-v2 snapshots. */
  sound_alike?: boolean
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

/** 常被写歪的写法（seed-aliases.json），永远生效。 */
export const SEED_ENTRIES: AliasEntry[] = seed.entries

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
    .concat(SEED_ENTRIES)
}

async function persist(decisions: DictionaryDecisions) {
  if (isTauri()) {
    await invoke('set_dictionary', { decisions, entries: buildActiveEntries(decisions) })
  }
  publish(decisions)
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
    return
  }
  const raw = localStorage.getItem(key)
  const legacy = raw ? JSON.parse(raw) as DictionaryDecisions : { accept: {}, canonical: {} }
  if (!legacy.accept || !legacy.canonical || Object.values(legacy.accept).some(v => typeof v !== 'boolean')) {
    throw new Error('旧词典格式异常')
  }
  await persist({ ...legacy, sound_alike: legacy.sound_alike === true })
}

export function syncStoredDictionaryToBackend() {
  initializing ??= initialize().catch(() => {
    initializing = undefined
    toast('词典读取失败，已保留原有记录', { action: { label: '重试', onAction: syncStoredDictionaryToBackend } })
  })
}
