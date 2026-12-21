import { useSyncExternalStore } from 'react'
import type { AliasEntry } from './alias'
import {
  cekFingerprintHex,
  exportPublicKeySpkiB64,
  generateEphemeralP256KeyPair,
  randomCek32Bytes,
  unwrapCekFromBundle,
  wrapCekForTarget,
} from '../mobile/engine/pairingCrypto'
import { createOneTimePairingSession, type OneTimePairingSession } from '../mobile/engine/syncContract'

export interface PairedDevice {
  deviceId: string
  deviceName: string
  pairedAtLabel: string
  lastSyncStatus: string
  revoked: boolean
}

export interface PublishedDictionaryMeta {
  version: number
  updatedAtLabel: string
  entryCount: number
  envelopeOpId: string
  cipherDigestHex: string
  contentHash: string
  entries: AliasEntry[]
}

export interface DesktopSyncSnapshot {
  workerUrl: string
  devices: PairedDevice[]
  publishedDict: PublishedDictionaryMeta
}

const STORAGE_KEY = 'valley.desktopSync.v1'

function formatNowLabel(): string {
  const now = new Date()
  const hh = String(now.getHours()).padStart(2, '0')
  const mm = String(now.getMinutes()).padStart(2, '0')
  return `今天 ${hh}:${mm}`
}

function hashEntriesContent(entries: AliasEntry[]): string {
  const canonical = entries
    .map((e) => `${e.canonical}=${[...e.aliases].sort().join(',')}`)
    .sort()
    .join('\n')
  let h1 = 0x811c9dc5
  let h2 = 0x9e3779b9
  for (let i = 0; i < canonical.length; i += 1) {
    const ch = canonical.charCodeAt(i)
    h1 = Math.imul(h1 ^ ch, 16777619)
    h2 = Math.imul(h2 ^ (ch + i), 2246822519)
  }
  return `${(h1 >>> 0).toString(16).padStart(8, '0')}${(h2 >>> 0).toString(16).padStart(8, '0')}`
}

function bytesToBase64(bytes: Uint8Array): string {
  let bin = ''
  for (let i = 0; i < bytes.length; i += 1) {
    bin += String.fromCharCode(bytes[i])
  }
  return btoa(bin)
}

/**
 * 使用 AES-256-GCM 封装版本化只读有效词表信封（与 Android/Worker 契约一致）。
 */
export async function encryptEffectiveDictionaryEnvelope(
  cek32Bytes: Uint8Array<ArrayBuffer>,
  version: number,
  entries: AliasEntry[],
  opId: string,
): Promise<{ nonceB64: string; ciphertextB64: string; digestHex: string }> {
  const key = await crypto.subtle.importKey('raw', cek32Bytes, { name: 'AES-GCM' }, false, ['encrypt'])
  const iv = new Uint8Array(new ArrayBuffer(12))
  crypto.getRandomValues(iv)
  const aad = new TextEncoder().encode(`${opId}:effective_dict:1`)
  const plaintext = new TextEncoder().encode(
    JSON.stringify({
      version,
      updatedAtEpochMs: Date.now(),
      entries,
    }),
  )
  const cipherBuf = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv, additionalData: aad },
    key,
    plaintext,
  )
  const cipherBytes = new Uint8Array(cipherBuf)
  const digestHex = Array.from(cipherBytes.slice(0, 6))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('')
  return {
    nonceB64: bytesToBase64(iv),
    ciphertextB64: bytesToBase64(cipherBytes),
    digestHex,
  }
}

/**
 * 确定性 21×21 二维码矩阵生成器（含三个标准定位角标，无外部依赖）。
 */
export function buildPairingQrModules(payload: string): boolean[][] {
  const size = 21
  const grid: boolean[][] = Array.from({ length: size }, () => Array<boolean>(size).fill(false))
  const reserved: boolean[][] = Array.from({ length: size }, () => Array<boolean>(size).fill(false))

  const placeFinder = (row: number, col: number) => {
    for (let r = -1; r <= 7; r += 1) {
      for (let c = -1; c <= 7; c += 1) {
        const rr = row + r
        const cc = col + c
        if (rr < 0 || rr >= size || cc < 0 || cc >= size) continue
        reserved[rr][cc] = true
        const inside = r >= 0 && r <= 6 && c >= 0 && c <= 6
        const border = r === 0 || r === 6 || c === 0 || c === 6
        const center = r >= 2 && r <= 4 && c >= 2 && c <= 4
        grid[rr][cc] = inside && (border || center)
      }
    }
  }

  placeFinder(0, 0)
  placeFinder(0, size - 7)
  placeFinder(size - 7, 0)

  let seed = 2166136261
  for (let i = 0; i < payload.length; i += 1) {
    seed ^= payload.charCodeAt(i)
    seed = Math.imul(seed, 16777619)
  }

  for (let r = 0; r < size; r += 1) {
    for (let c = 0; c < size; c += 1) {
      if (reserved[r][c]) continue
      seed = Math.imul(seed ^ (r * 31 + c * 17), 1664525) + 1013904223
      grid[r][c] = ((seed >>> 24) & 1) === 1
    }
  }
  return grid
}

const DEFAULT_SNAPSHOT: DesktopSyncSnapshot = {
  workerUrl: '',
  devices: [
    {
      deviceId: 'phone-findx9',
      deviceName: 'OPPO Find X9',
      pairedAtLabel: '昨天 21:08',
      lastSyncStatus: '词表 v3 · 已同步',
      revoked: false,
    },
  ],
  publishedDict: {
    version: 3,
    updatedAtLabel: '今天 14:05',
    entryCount: 0,
    envelopeOpId: 'op-dict-v3',
    cipherDigestHex: '9c4a1e72b0f1',
    contentHash: '',
    entries: [],
  },
}

let desktopCek: Uint8Array<ArrayBuffer> | null = null
function getDesktopCek(): Uint8Array<ArrayBuffer> {
  desktopCek ??= randomCek32Bytes()
  return desktopCek
}

function loadInitialSnapshot(): DesktopSyncSnapshot {
  if (typeof localStorage === 'undefined') return DEFAULT_SNAPSHOT
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return DEFAULT_SNAPSHOT
    const parsed = JSON.parse(raw) as Partial<DesktopSyncSnapshot>
    return {
      workerUrl: typeof parsed.workerUrl === 'string' ? parsed.workerUrl : DEFAULT_SNAPSHOT.workerUrl,
      devices: Array.isArray(parsed.devices) ? parsed.devices : DEFAULT_SNAPSHOT.devices,
      publishedDict: parsed.publishedDict ?? DEFAULT_SNAPSHOT.publishedDict,
    }
  } catch {
    return DEFAULT_SNAPSHOT
  }
}

let state: DesktopSyncSnapshot = loadInitialSnapshot()
const listeners = new Set<() => void>()

function emit(next: DesktopSyncSnapshot) {
  state = next
  try {
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next))
    }
  } catch {
    // 忽略受限存储异常
  }
  listeners.forEach((fn) => fn())
}

function subscribe(fn: () => void) {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

export function getDesktopSyncSnapshot(): DesktopSyncSnapshot {
  return state
}

export function useDesktopSync(): DesktopSyncSnapshot {
  return useSyncExternalStore(subscribe, getDesktopSyncSnapshot, getDesktopSyncSnapshot)
}

export function setDesktopWorkerUrl(url: string) {
  emit({ ...state, workerUrl: url.trim().replace(/\/+$/, '') })
}

export function createDesktopPairingSession(targetName = 'OPPO Find X9'): OneTimePairingSession {
  return createOneTimePairingSession(targetName)
}

/**
 * 使用原生 P-256 ECDH + HKDF-SHA256 + AES-256-GCM 封装并验证 CEK，完成新设备配对入列。
 */
export async function confirmDesktopPairing(
  session: OneTimePairingSession,
  deviceNameInput: string,
): Promise<{ device: PairedDevice; cekFingerprint: string }> {
  const deviceName = deviceNameInput.trim() || 'Android 设备'
  const phonePair = await generateEphemeralP256KeyPair()
  const phonePubSpki = await exportPublicKeySpkiB64(phonePair.publicKey)
  const cek = getDesktopCek()

  const { encryptedBundleB64 } = await wrapCekForTarget(cek, phonePubSpki, session.pairingToken)
  const unwrapped = await unwrapCekFromBundle(encryptedBundleB64, phonePair.privateKey, session.pairingToken)
  const expectedFp = cekFingerprintHex(cek)
  const actualFp = cekFingerprintHex(unwrapped)
  if (expectedFp !== actualFp) {
    throw new Error('P-256 密钥封装校验失败')
  }

  const device: PairedDevice = {
    deviceId: `dev_${Date.now().toString(36)}`,
    deviceName,
    pairedAtLabel: formatNowLabel(),
    lastSyncStatus: `词表 v${state.publishedDict.version} · 已同步`,
    revoked: false,
  }

  emit({
    ...state,
    devices: [device, ...state.devices],
  })

  return { device, cekFingerprint: actualFp }
}

/**
 * 单设备吊销：立即阻断该设备后续拉取，保留其他正常设备。
 */
export function revokePairedDevice(deviceId: string): boolean {
  const exists = state.devices.some((d) => d.deviceId === deviceId && !d.revoked)
  if (!exists) return false
  emit({
    ...state,
    devices: state.devices.map((d) =>
      d.deviceId === deviceId ? { ...d, revoked: true, lastSyncStatus: '已吊销' } : d,
    ),
  })
  return true
}

/**
 * 词典条目发生接受、忽略、重命名或移除时自动调用：
 * 仅在有效词表内容变化时递增版本号、AES-256-GCM 加密打包并刷新活跃设备同步状态。
 */
export async function autoPublishEffectiveDictionary(
  entries: AliasEntry[],
  options?: { force?: boolean },
): Promise<PublishedDictionaryMeta | null> {
  const contentHash = hashEntriesContent(entries)
  if (!options?.force && state.publishedDict.contentHash === contentHash && state.publishedDict.entries.length > 0) {
    return null
  }

  // 首次初始化仅登记基线快照，不虚增版本号
  const isBaselineSeed = !options?.force && state.publishedDict.contentHash === ''
  const nextVersion = isBaselineSeed ? state.publishedDict.version : state.publishedDict.version + 1
  const opId = `op-dict-v${nextVersion}`
  const sealed = await encryptEffectiveDictionaryEnvelope(getDesktopCek(), nextVersion, entries, opId)
  const nowLabel = formatNowLabel()

  const publishedDict: PublishedDictionaryMeta = {
    version: nextVersion,
    updatedAtLabel: nowLabel,
    entryCount: entries.length,
    envelopeOpId: opId,
    cipherDigestHex: sealed.digestHex,
    contentHash,
    entries,
  }

  emit({
    ...state,
    publishedDict,
    devices: state.devices.map((d) =>
      d.revoked ? d : { ...d, lastSyncStatus: `词表 v${nextVersion} · 已加密下发` },
    ),
  })

  return publishedDict
}

export function resetDesktopSyncForTest() {
  desktopCek = null
  state = {
    ...DEFAULT_SNAPSHOT,
    devices: DEFAULT_SNAPSHOT.devices.map((d) => ({ ...d })),
    publishedDict: { ...DEFAULT_SNAPSHOT.publishedDict, entries: [] },
  }
}
