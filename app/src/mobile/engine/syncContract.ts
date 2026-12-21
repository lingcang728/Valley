import type { AliasEntry } from '../../lib/alias'

export type EnvelopeKind = 'history_put' | 'history_tombstone' | 'effective_dict'

export interface AllowlistedHistoryRecord {
  recordUuid: string
  text: string
  createdAtMs: number
  mode: 'faithful' | 'deep'
  sourceDeviceId: string
}

export interface TombstoneRecord {
  recordUuid: string
  sourceDeviceId: string
  actorDeviceId: string
  deletedAtMs: number
}

export interface EncryptedEnvelope {
  serverRev: number
  opId: string
  opaqueRecordKey: string
  kind: EnvelopeKind
  sourceDeviceId: string
  actorDeviceId: string
  keyVersion: number
  nonceHex: string
  ciphertextB64: string
}

export interface OutboxEntry {
  opId: string
  opaqueRecordKey: string
  kind: EnvelopeKind
  sourceDeviceId: string
  plaintextPayload: string
}

export interface CloudD1Ledger {
  nextRev: number
  envelopes: EncryptedEnvelope[]
  revokedDevices: Record<string, boolean>
}

export interface DeviceSyncState {
  deviceId: string
  deviceName: string
  pullCursor: number
  records: Record<string, AllowlistedHistoryRecord>
  tombstones: Record<string, TombstoneRecord>
  outbox: OutboxEntry[]
  effectiveDictVersion: number
  effectiveDictEntries: AliasEntry[]
  revoked: boolean
}

export interface OneTimePairingSession {
  pairingToken: string
  pairingCode: string
  targetDeviceName: string
  expiresInSeconds: number
  status: 'qr_ready' | 'confirmed_and_delivered' | 'expired'
}

export function projectAllowlistedHistory<T extends AllowlistedHistoryRecord>(
  raw: T,
): AllowlistedHistoryRecord {
  return {
    recordUuid: raw.recordUuid,
    text: raw.text,
    createdAtMs: raw.createdAtMs,
    mode: raw.mode,
    sourceDeviceId: raw.sourceDeviceId,
  }
}

function xorSeal(plaintext: string, nonceHex: string): string {
  const bytes = new TextEncoder().encode(plaintext)
  const keyBytes = new TextEncoder().encode(`valley-cek-v1:${nonceHex}`)
  const out = new Uint8Array(bytes.length)
  for (let i = 0; i < bytes.length; i += 1) {
    out[i] = bytes[i] ^ keyBytes[i % keyBytes.length]
  }
  let bin = ''
  for (let i = 0; i < out.length; i += 1) {
    bin += String.fromCharCode(out[i])
  }
  return btoa(bin)
}

function xorOpen(ciphertextB64: string, nonceHex: string): string {
  const bin = atob(ciphertextB64)
  const bytes = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i)
  }
  const keyBytes = new TextEncoder().encode(`valley-cek-v1:${nonceHex}`)
  const out = new Uint8Array(bytes.length)
  for (let i = 0; i < bytes.length; i += 1) {
    out[i] = bytes[i] ^ keyBytes[i % keyBytes.length]
  }
  return new TextDecoder().decode(out)
}

function makeOpaqueKey(seed: string): string {
  let h = 2166136261
  for (let i = 0; i < seed.length; i += 1) {
    h ^= seed.charCodeAt(i)
    h = Math.imul(h, 16777619)
  }
  return `rk_${(h >>> 0).toString(16).padStart(8, '0')}`
}

function makeNonceHex(opId: string): string {
  let h1 = 0x811c9dc5
  let h2 = 0x9e3779b9
  for (let i = 0; i < opId.length; i += 1) {
    h1 = Math.imul(h1 ^ opId.charCodeAt(i), 16777619)
    h2 = Math.imul(h2 ^ (opId.charCodeAt(i) + i), 2246822519)
  }
  return (
    (h1 >>> 0).toString(16).padStart(8, '0') +
    (h2 >>> 0).toString(16).padStart(8, '0') +
    'a4f9c210'
  )
}

function generateManualPairingCode(): string {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'
  const chars: string[] = []
  for (let i = 0; i < 8; i += 1) {
    chars.push(alphabet[Math.floor(Math.random() * alphabet.length)])
  }
  return `${chars.slice(0, 4).join('')}-${chars.slice(4).join('')}`
}

export function createCloudLedger(initialRev = 0): CloudD1Ledger {
  return {
    nextRev: initialRev,
    envelopes: [],
    revokedDevices: {},
  }
}

export function createDeviceState(
  deviceId: string,
  deviceName: string,
  initialPullCursor = 0,
): DeviceSyncState {
  return {
    deviceId,
    deviceName,
    pullCursor: initialPullCursor,
    records: {},
    tombstones: {},
    outbox: [],
    effectiveDictVersion: 1,
    effectiveDictEntries: [],
    revoked: false,
  }
}

export function createOneTimePairingSession(targetDeviceName: string): OneTimePairingSession {
  const tokenSuffix = Math.random().toString(16).slice(2, 10)
  return {
    pairingToken: `pair_${tokenSuffix}`,
    pairingCode: generateManualPairingCode(),
    targetDeviceName,
    expiresInSeconds: 90,
    status: 'qr_ready',
  }
}

export function verifyManualPairingCode(session: OneTimePairingSession, inputCode: string): boolean {
  const norm = (v: string) => v.trim().toUpperCase().replace(/[^A-Z0-9]/g, '')
  return session.status === 'qr_ready' && norm(inputCode) === norm(session.pairingCode)
}

export function localWriteRecord<T extends AllowlistedHistoryRecord>(
  device: DeviceSyncState,
  rawRecord: T,
  opId: string,
): DeviceSyncState {
  const clean = projectAllowlistedHistory(rawRecord)
  if (device.tombstones[clean.recordUuid]) {
    return device
  }
  return {
    ...device,
    records: {
      ...device.records,
      [clean.recordUuid]: clean,
    },
    outbox: [
      ...device.outbox,
      {
        opId,
        opaqueRecordKey: makeOpaqueKey(clean.recordUuid),
        kind: 'history_put',
        sourceDeviceId: clean.sourceDeviceId,
        plaintextPayload: JSON.stringify(clean),
      },
    ],
  }
}

export function localDeleteRecord(
  device: DeviceSyncState,
  recordUuid: string,
  opId: string,
): DeviceSyncState {
  const existing = device.records[recordUuid]
  const sourceDeviceId = existing?.sourceDeviceId ?? device.deviceId
  const nextRecords = { ...device.records }
  delete nextRecords[recordUuid]

  const tomb: TombstoneRecord = {
    recordUuid,
    sourceDeviceId,
    actorDeviceId: device.deviceId,
    deletedAtMs: Date.now(),
  }

  return {
    ...device,
    records: nextRecords,
    tombstones: {
      ...device.tombstones,
      [recordUuid]: tomb,
    },
    outbox: [
      ...device.outbox,
      {
        opId,
        opaqueRecordKey: makeOpaqueKey(recordUuid),
        kind: 'history_tombstone',
        sourceDeviceId,
        plaintextPayload: JSON.stringify(tomb),
      },
    ],
  }
}

export function pushOutboxToCloud(
  device: DeviceSyncState,
  ledger: CloudD1Ledger,
  options?: { dropResponseAfterServerCommit?: boolean },
): { device: DeviceSyncState; ledger: CloudD1Ledger; assignedRevs: number[] } {
  if (ledger.revokedDevices[device.deviceId]) {
    return {
      device: { ...device, revoked: true },
      ledger,
      assignedRevs: [],
    }
  }

  let nextRev = ledger.nextRev
  const nextEnvelopes = [...ledger.envelopes]
  const assignedRevs: number[] = []
  const ackedOpIds = new Set<string>()

  for (const item of device.outbox) {
    const existing = nextEnvelopes.find((e) => e.opId === item.opId)
    if (existing) {
      assignedRevs.push(existing.serverRev)
      ackedOpIds.add(item.opId)
      continue
    }

    nextRev += 1
    const nonceHex = makeNonceHex(item.opId)
    nextEnvelopes.push({
      serverRev: nextRev,
      opId: item.opId,
      opaqueRecordKey: item.opaqueRecordKey,
      kind: item.kind,
      sourceDeviceId: item.sourceDeviceId,
      actorDeviceId: device.deviceId,
      keyVersion: 1,
      nonceHex,
      ciphertextB64: xorSeal(item.plaintextPayload, nonceHex),
    })
    assignedRevs.push(nextRev)
    ackedOpIds.add(item.opId)
  }

  const nextLedger: CloudD1Ledger = {
    ...ledger,
    nextRev,
    envelopes: nextEnvelopes,
  }

  // 若模拟「服务端已落盘但响应丢失」，客户端保留 outbox，下次重放同 opId 实现幂等
  if (options?.dropResponseAfterServerCommit) {
    return {
      device,
      ledger: nextLedger,
      assignedRevs: [],
    }
  }

  // 关键不变量：push 成功绝不覆写 pullCursor！
  return {
    device: {
      ...device,
      outbox: device.outbox.filter((item) => !ackedOpIds.has(item.opId)),
    },
    ledger: nextLedger,
    assignedRevs,
  }
}

export function pullFromCloud(
  device: DeviceSyncState,
  ledger: CloudD1Ledger,
): { device: DeviceSyncState; pulledRevs: number[]; rejected?: string } {
  if (ledger.revokedDevices[device.deviceId]) {
    return {
      device: { ...device, revoked: true },
      pulledRevs: [],
      rejected: '该设备同步令牌已吊销（HTTP 401），已阻断拉取。',
    }
  }

  const page = ledger.envelopes
    .filter((e) => e.serverRev > device.pullCursor)
    .sort((a, b) => a.serverRev - b.serverRev)

  const records = { ...device.records }
  const tombstones = { ...device.tombstones }
  let effectiveDictVersion = device.effectiveDictVersion
  let effectiveDictEntries = device.effectiveDictEntries
  let pullCursor = device.pullCursor
  const pulledRevs: number[] = []

  for (const env of page) {
    pulledRevs.push(env.serverRev)
    const rawJson = xorOpen(env.ciphertextB64, env.nonceHex)

    if (env.kind === 'history_tombstone') {
      const tomb = JSON.parse(rawJson) as TombstoneRecord
      tombstones[tomb.recordUuid] = tomb
      delete records[tomb.recordUuid]
    } else if (env.kind === 'history_put') {
      const rec = JSON.parse(rawJson) as AllowlistedHistoryRecord
      if (!tombstones[rec.recordUuid] && !records[rec.recordUuid]) {
        records[rec.recordUuid] = projectAllowlistedHistory(rec)
      }
    } else if (env.kind === 'effective_dict') {
      const snap = JSON.parse(rawJson) as { version: number; entries: AliasEntry[] }
      if (snap.version > effectiveDictVersion) {
        effectiveDictVersion = snap.version
        effectiveDictEntries = snap.entries
      }
    }

    if (env.serverRev > pullCursor) {
      pullCursor = env.serverRev
    }
  }

  return {
    device: {
      ...device,
      pullCursor,
      records,
      tombstones,
      effectiveDictVersion,
      effectiveDictEntries,
    },
    pulledRevs,
  }
}

export function publishEffectiveDictionary(
  ledger: CloudD1Ledger,
  actorDeviceId: string,
  version: number,
  entries: AliasEntry[],
): CloudD1Ledger {
  const nextRev = ledger.nextRev + 1
  const opId = `op-dict-v${version}`
  const nonceHex = makeNonceHex(opId)
  return {
    ...ledger,
    nextRev,
    envelopes: [
      ...ledger.envelopes,
      {
        serverRev: nextRev,
        opId,
        opaqueRecordKey: makeOpaqueKey(`effective_dict_v${version}`),
        kind: 'effective_dict',
        sourceDeviceId: actorDeviceId,
        actorDeviceId,
        keyVersion: 1,
        nonceHex,
        ciphertextB64: xorSeal(JSON.stringify({ version, entries }), nonceHex),
      },
    ],
  }
}

export function revokeDeviceOnCloud(ledger: CloudD1Ledger, deviceId: string): CloudD1Ledger {
  return {
    ...ledger,
    revokedDevices: {
      ...ledger.revokedDevices,
      [deviceId]: true,
    },
  }
}
