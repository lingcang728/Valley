import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export type Mode = 'faithful' | 'tidy' | 'deep'
export type Trigger = 'toggle' | 'hold'

export interface Config {
  mode: Mode
  trigger: Trigger
  talk_keys: number[]
  paste_keys: number[]
  esc_raw: boolean
  shake_ball: boolean
  rewrite_selection: boolean
  mic: string
  pin_relay: boolean
  learn: boolean
  keep_history: boolean
  sync_typeless: boolean
  compare_only: boolean
  api_base: string
  api_key: string
  api_model: string
}

export interface PolishStatus {
  state: 'off' | 'loading' | 'ready' | 'failed'
  detail: string
}

export const DEFAULT_CONFIG: Config = {
  mode: 'faithful',
  trigger: 'toggle',
  talk_keys: [0xa2, 0xa4],
  paste_keys: [0xa2, 0xa1, 0x56],
  esc_raw: true,
  shake_ball: true,
  rewrite_selection: true,
  mic: '',
  pin_relay: true,
  learn: true,
  keep_history: true,
  sync_typeless: false,
  compare_only: false,
  api_base: '',
  api_key: '',
  api_model: '',
}

export const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

const LS_KEY = 'valley.config.v2'

function readLocalConfig(): Config {
  try {
    const raw = localStorage.getItem(LS_KEY)
    if (raw) return { ...DEFAULT_CONFIG, ...(JSON.parse(raw) as Partial<Config>) }
    // 兼容旧版分散存储的 localStorage 字段
    const legacyMode = localStorage.getItem('valley.mode')
    const legacyEsc = localStorage.getItem('valley.escUsesRaw')
    const legacyRelay = localStorage.getItem('valley.pinRelay')
    return {
      ...DEFAULT_CONFIG,
      mode: legacyMode ? (JSON.parse(legacyMode) as Mode) : DEFAULT_CONFIG.mode,
      esc_raw: legacyEsc ? Boolean(JSON.parse(legacyEsc)) : DEFAULT_CONFIG.esc_raw,
      pin_relay: legacyRelay ? Boolean(JSON.parse(legacyRelay)) : DEFAULT_CONFIG.pin_relay,
    }
  } catch {
    return DEFAULT_CONFIG
  }
}

let cachedConfig: Config = readLocalConfig()
let loadedFromBackend = false
let loading: Promise<Config> | undefined
let revision = 0
let pendingWrites = 0
let writes = Promise.resolve()
const configListeners = new Set<(c: Config) => void>()

function publishConfig(next: Config) {
  // 相同的写入回执无需再次触发三张卡渲染、写本地副本。
  if (JSON.stringify(cachedConfig) === JSON.stringify(next)) return
  cachedConfig = next
  try {
    localStorage.setItem(LS_KEY, JSON.stringify(next))
  } catch {
    // ignore storage errors
  }
  configListeners.forEach((fn) => fn(next))
}

export async function loadConfig(): Promise<Config> {
  if (!isTauri()) return cachedConfig
  // 三张常驻卡共享同一个初次读取。过期响应不能覆盖已经发生的操作。
  if (loading) return loading
  const requested = revision
  loading = invoke<Config>('get_config').then(cfg => {
    if (requested === revision) {
      loadedFromBackend = true
      publishConfig({ ...DEFAULT_CONFIG, ...cfg })
    }
    return cachedConfig
  }).catch(() => cachedConfig).finally(() => { loading = undefined })
  return loading
}

export async function patchConfig(patch: Partial<Config>): Promise<Config> {
  const requested = ++revision
  const optimistic = { ...cachedConfig, ...patch }
  publishConfig(optimistic)
  if (!isTauri()) return optimistic
  pendingWrites++
  writes = writes.then(async () => {
    try {
      const saved = await invoke<Config>('set_config', { patch })
      if (requested === revision) {
        loadedFromBackend = true
        publishConfig({ ...DEFAULT_CONFIG, ...saved })
      }
    } catch {
      if (requested === revision) {
        await loading
        if (requested === revision) await loadConfig()
      }
    } finally {
      pendingWrites--
    }
  })
  await writes
  return cachedConfig
}

export function useConfig() {
  const [config, setConfig] = useState<Config>(cachedConfig)

  useEffect(() => {
    const on = (c: Config) => setConfig(c)
    configListeners.add(on)
    setConfig(cachedConfig)
    if (!loadedFromBackend && !pendingWrites && isTauri()) void loadConfig()
    return () => {
      configListeners.delete(on)
    }
  }, [])

  return [config, patchConfig] as const
}

let cachedPolish: PolishStatus = { state: 'off', detail: '' }
const polishListeners = new Set<(s: PolishStatus) => void>()
let polishSubscribed = false

export function usePolishStatus(): PolishStatus {
  const [status, setStatus] = useState<PolishStatus>(cachedPolish)

  useEffect(() => {
    const on = (s: PolishStatus) => setStatus(s)
    polishListeners.add(on)
    if (isTauri()) {
      void invoke<PolishStatus>('get_polish_status')
        .then((s) => {
          cachedPolish = s
          polishListeners.forEach((fn) => fn(s))
        })
        .catch(() => {})
      if (!polishSubscribed) {
        polishSubscribed = true
        void listen<PolishStatus>('polish-status', ({ payload }) => {
          cachedPolish = payload
          polishListeners.forEach((fn) => fn(payload))
        })
      }
    }
    return () => {
      polishListeners.delete(on)
    }
  }, [])

  return status
}

const VK_MAP: Record<number, string> = {
  0x08: 'Backspace',
  0x09: 'Tab',
  0x0d: 'Enter',
  0x10: 'Shift',
  0x11: 'Ctrl',
  0x12: 'Alt',
  0x14: 'CapsLock',
  0x1b: 'Esc',
  0x20: 'Space',
  0x21: 'PageUp',
  0x22: 'PageDown',
  0x23: 'End',
  0x24: 'Home',
  0x25: '←',
  0x26: '↑',
  0x27: '→',
  0x28: '↓',
  0x2d: 'Insert',
  0x2e: 'Delete',
  0x5b: '左 Win',
  0x5c: '右 Win',
  0xa0: '左 Shift',
  0xa1: '右 Shift',
  0xa2: '左 Ctrl',
  0xa3: '右 Ctrl',
  0xa4: '左 Alt',
  0xa5: '右 Alt',
  0xba: ';',
  0xbb: '=',
  0xbc: ',',
  0xbd: '-',
  0xbe: '.',
  0xbf: '/',
  0xc0: '`',
  0xdb: '[',
  0xdc: '\\',
  0xdd: ']',
  0xde: "'",
}

export function vkName(vk: number): string {
  if (VK_MAP[vk]) return VK_MAP[vk]
  if (vk >= 0x70 && vk <= 0x87) return `F${vk - 0x6f}`
  if ((vk >= 0x30 && vk <= 0x39) || (vk >= 0x41 && vk <= 0x5a)) return String.fromCharCode(vk)
  return `0x${vk.toString(16).toUpperCase()}`
}

function isPlainTypingKey(vk: number): boolean {
  return (
    (vk >= 0x30 && vk <= 0x39) ||
    (vk >= 0x41 && vk <= 0x5a) ||
    vk === 0x20 ||
    vk === 0x0d ||
    vk === 0x08 ||
    (vk >= 0xba && vk <= 0xdf)
  )
}

function sameKeySet(a: number[], b: number[]): boolean {
  if (a.length !== b.length) return false
  const sa = [...a].sort((x, y) => x - y)
  const sb = [...b].sort((x, y) => x - y)
  return sa.every((v, i) => v === sb[i])
}

export function validateHotkey(keys: number[], otherKeys: number[]): string | null {
  if (!keys.length) return null
  if (keys.length === 1 && isPlainTypingKey(keys[0])) {
    return '不能用单个字母、数字、空格或回车当快捷键，以免打字时误触发'
  }
  if (sameKeySet(keys, otherKeys)) {
    return '说话键和粘贴上一条不能设为同一组快捷键'
  }
  return null
}
