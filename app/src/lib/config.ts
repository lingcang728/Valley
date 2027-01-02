import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

/** faithful 忠实听写（纯本地）/ deep 整理（DeepSeek API）。本地整理 2026-12-15 删了。 */
export type Mode = 'faithful' | 'deep'
/** 云端识别：off 不用 / auto 本地太慢才用 / always 一直用。 */
export type CloudWhen = 'off' | 'auto' | 'always'
export type Trigger = 'toggle' | 'hold'
export type TypelessMode = 'off' | 'shadow' | 'both'
export type PolishStyle = 'general' | 'agent' | 'chat' | 'formal' | 'faithful'

export interface AppStyleRule {
  name: string
  apps: string[]
  style: PolishStyle
}

export const POLISH_STYLE_LABEL: Record<PolishStyle, string> = {
  general: '默认通用',
  agent: '编程与 Agent',
  chat: '即时聊天',
  formal: '正式写作',
  faithful: '纯本地听写',
}

export const DEFAULT_APP_RULES: AppStyleRule[] = [
  {
    name: '编程与 Agent 指令',
    apps: ['Cursor', 'Code', 'Windsurf', 'WindowsTerminal', 'claude', 'codex', 'idea64'],
    style: 'agent',
  },
  {
    name: '即时聊天',
    apps: ['Weixin', 'WeChat', 'QQ', 'Telegram', 'Discord'],
    style: 'chat',
  },
  {
    name: '文档与正式写作',
    apps: ['Obsidian', 'Notion', 'WINWORD', 'Feishu'],
    style: 'formal',
  },
]

export interface Config {
  mode: Mode
  trigger: Trigger
  app_styles_enabled: boolean
  app_rules: AppStyleRule[]
  talk_keys: number[]
  paste_keys: number[]
  esc_raw: boolean
  shake_ball: boolean
  mic: string
  learn: boolean
  keep_history: boolean
  clip_history: boolean
  clip_sync: boolean
  inbox_dir: string
  inbox_hours: number
  phone_notes: boolean
  autostart: boolean
  typeless: boolean
  typeless_mode: TypelessMode
  sync_typeless: boolean
  api_base: string
  api_key: string
  api_model: string
  cloud_when: CloudWhen
  cloud_key: string
  cloud_after_ms: number
}

export const DEFAULT_CONFIG: Config = {
  mode: 'deep',
  trigger: 'toggle',
  app_styles_enabled: true,
  app_rules: DEFAULT_APP_RULES,
  talk_keys: [0xa2, 0xa4],
  paste_keys: [0xa2, 0xa1, 0x56],
  esc_raw: true,
  shake_ball: true,
  mic: '',
  learn: true,
  keep_history: true,
  clip_history: true,
  clip_sync: true,
  inbox_dir: '',
  inbox_hours: 12,
  phone_notes: true,
  autostart: true,
  typeless: true,
  typeless_mode: 'shadow',
  sync_typeless: true,
  api_base: 'https://api.deepseek.com',
  api_key: '',
  api_model: 'deepseek-flash',
  cloud_when: 'auto',
  cloud_key: '',
  cloud_after_ms: 1800,
}

export const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window

const LS_KEY = 'valley.config.v2'

function normalizeConfig(saved: Partial<Config>): Config {
  const typeless_mode: TypelessMode =
    saved.typeless_mode === 'off' || saved.typeless_mode === 'shadow' || saved.typeless_mode === 'both'
      ? saved.typeless_mode
      : typeof saved.typeless === 'boolean'
        ? (saved.typeless ? 'shadow' : 'off')
        : DEFAULT_CONFIG.typeless_mode
  const typeless = typeless_mode !== 'off'
  const keep_history = saved.keep_history ?? DEFAULT_CONFIG.keep_history
  return {
    ...DEFAULT_CONFIG,
    ...saved,
    app_styles_enabled: saved.app_styles_enabled ?? DEFAULT_CONFIG.app_styles_enabled,
    app_rules: Array.isArray(saved.app_rules) ? saved.app_rules : DEFAULT_CONFIG.app_rules,
    typeless,
    typeless_mode,
    sync_typeless: keep_history && typeless,
  }
}

function readLocalConfig(): Config {
  try {
    const raw = localStorage.getItem(LS_KEY)
    if (!raw) return DEFAULT_CONFIG
    const saved = JSON.parse(raw) as Partial<Config>
    // 本地副本只为首屏不闪，真值在 Rust。读出来的 API key 一律清空：publishConfig 遇到相同配置不重写，
    // 不清空的话，旧副本里残留的 key 会一直留在 WebView 存储里。
    return { ...normalizeConfig(saved), mode: saved.mode === 'faithful' ? 'faithful' : 'deep', api_key: '', cloud_key: '' }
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
    // API key 不进 WebView 的本地存储，只在 Rust 的 config.json 里。
    localStorage.setItem(LS_KEY, JSON.stringify({ ...next, api_key: '', cloud_key: '' }))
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
      publishConfig(normalizeConfig(cfg))
    }
    return cachedConfig
  }).catch(() => cachedConfig).finally(() => { loading = undefined })
  return loading
}

export async function patchConfig(patch: Partial<Config>): Promise<Config> {
  const requested = ++revision
  const optimistic = normalizeConfig({ ...cachedConfig, ...patch })
  publishConfig(optimistic)
  if (!isTauri()) return optimistic
  pendingWrites++
  writes = writes.then(async () => {
    try {
      const saved = await invoke<Config>('set_config', { patch })
      if (requested === revision) {
        loadedFromBackend = true
        publishConfig(normalizeConfig(saved))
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
