import { useSyncExternalStore } from 'react'
import { toast } from '@/components/liquid-glass/glass-toast'
import { invoke } from '@tauri-apps/api/core'
import source from '@/data/starter-dictionary.json'
import seed from '@/data/seed-aliases.json'
import type { AliasEntry } from '@/lib/alias'
import { itemsFromStored, normalize, triage, type TriageItem } from '@/lib/triage'
import { isTauri } from '@/lib/config'

export interface DictionaryDecisions {
  accept: Record<string, boolean>
  canonical: Record<string, string>
  /** Independent opt-in. Missing on existing dictionary-v2 snapshots. */
  sound_alike?: boolean
}

export interface StoredDictionary {
  entries: AliasEntry[]
  decisions: DictionaryDecisions | null
}

const key = 'valley.dictionaryDecisions'
let starterBase: ReturnType<typeof triage> | undefined
let loadedItems: TriageItem[] | null = null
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

/** 迁移和展示共用一份分拣结果。已有个人词典优先于内置示例词典。 */
export function dictionaryItems(canonical: DictionaryDecisions['canonical']): TriageItem[] {
  const items = loadedItems ?? (starterBase ??= triage(source.entries.map(e => e.term))).items
  return items.map(it => {
    const c = canonical[it.id]
    if (!c || c === it.canonical) return it
    return { ...it, canonical: c, aliases: Array.from(new Set([it.canonical, ...it.aliases].filter(a => a !== c))) }
  })
}

export function buildActiveEntries(d: DictionaryDecisions): AliasEntry[] {
  const byId = new Map<string, AliasEntry>()
  for (const it of dictionaryItems(d.canonical)) {
    if (it.pile === 'review' && d.accept[it.id] !== true) continue
    byId.set(it.id, { canonical: it.canonical, aliases: [...it.aliases] })
  }
  for (const s of SEED_ENTRIES) {
    const id = normalize(s.canonical)
    const existing = byId.get(id)
    if (!existing) {
      byId.set(id, { canonical: s.canonical, aliases: [...s.aliases] })
    } else {
      for (const a of s.aliases) {
        if (a !== existing.canonical && !existing.aliases.includes(a)) existing.aliases.push(a)
      }
    }
  }
  return Array.from(byId.values())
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
  if (isTauri()) {
    const stored = await invoke<StoredDictionary>('get_dictionary')
    if (stored.entries.length > 0 || stored.decisions !== null) {
      loadedItems = itemsFromStored(stored.entries, stored.decisions?.accept)
      if (stored.decisions) {
        publish(stored.decisions)
        return
      }
      await persist({ accept: {}, canonical: {}, sound_alike: false })
      return
    }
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
