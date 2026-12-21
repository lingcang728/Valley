export type EnvelopeKind = 'history_put' | 'history_tombstone' | 'effective_dict'

export interface DeviceRecord {
  deviceId: string
  accountId: string
  deviceName: string
  tokenHashHex: string
  revoked: boolean
  createdAtMs: number
  revokedAtMs: number | null
}

export interface PairingSessionRecord {
  pairingToken: string
  pairingCode: string
  accountId: string
  issuerDeviceId: string
  status: 'qr_ready' | 'claimed' | 'confirmed' | 'consumed'
  targetDeviceId: string | null
  targetDeviceName: string | null
  targetEphemeralPubKeyB64: string | null
  encryptedBundleB64: string | null
  issuedDeviceToken: string | null
  expiresAtMs: number
  createdAtMs: number
}

export interface StoredEnvelope {
  serverRev: number
  accountId: string
  opId: string
  opaqueRecordKey: string
  kind: EnvelopeKind
  sourceDeviceId: string
  actorDeviceId: string
  keyVersion: number
  nonceB64: string
  ciphertextB64: string
  createdAtMs: number
}

export interface PushEnvelopeInput {
  op_id: string
  opaque_record_key: string
  kind: EnvelopeKind
  source_device_id: string
  key_version: number
  nonce_b64: string
  ciphertext_b64: string
}

export interface PushAck {
  op_id: string
  server_rev: number
  status: 'accepted' | 'duplicate'
}

export interface SyncStorage {
  findDeviceByTokenHash(tokenHashHex: string): Promise<DeviceRecord | null>
  insertDevice(device: DeviceRecord): Promise<void>
  revokeDevice(accountId: string, deviceId: string, revokedAtMs: number): Promise<boolean>

  insertPairing(session: PairingSessionRecord): Promise<void>
  findPairingByTokenOrCode(tokenOrCode: string): Promise<PairingSessionRecord | null>
  updatePairing(session: PairingSessionRecord): Promise<void>

  findEnvelopeByOpId(accountId: string, opId: string): Promise<StoredEnvelope | null>
  insertEnvelope(input: Omit<StoredEnvelope, 'serverRev'>): Promise<StoredEnvelope>
  pullEnvelopes(accountId: string, afterRev: number, limit: number): Promise<StoredEnvelope[]>
}

const FORBIDDEN_PLAINTEXT_KEYS = new Set([
  'text',
  'rawTranscript',
  'raw_transcript',
  'meta_json',
  'metaJson',
  'deepseekApiKey',
  'deepseek_api_key',
  'apiKey',
  'api_key',
  'audio',
  'wav',
  'pcm',
  'screenText',
  'screen_text',
  'diagnostics',
  'typeless',
])

const ALLOWED_KINDS = new Set<EnvelopeKind>([
  'history_put',
  'history_tombstone',
  'effective_dict',
])

export async function sha256Hex(input: string): Promise<string> {
  const bytes = new TextEncoder().encode(input)
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('')
}

function randomHex(byteLen: number): string {
  const bytes = new Uint8Array(byteLen)
  crypto.getRandomValues(bytes)
  return Array.from(bytes)
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('')
}

function randomManualCode(): string {
  const alphabet = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'
  const bytes = new Uint8Array(8)
  crypto.getRandomValues(bytes)
  const chars = Array.from(bytes, (b) => alphabet[b % alphabet.length])
  return `${chars.slice(0, 4).join('')}-${chars.slice(4).join('')}`
}

function containsForbiddenKeys(obj: unknown): string | null {
  if (!obj || typeof obj !== 'object') return null
  if (Array.isArray(obj)) {
    for (const item of obj) {
      const hit = containsForbiddenKeys(item)
      if (hit) return hit
    }
    return null
  }
  for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
    if (FORBIDDEN_PLAINTEXT_KEYS.has(k)) return k
    const nested = containsForbiddenKeys(v)
    if (nested) return nested
  }
  return null
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
    },
  })
}

async function authenticateBearer(
  request: Request,
  storage: SyncStorage,
): Promise<{ device: DeviceRecord } | { error: Response }> {
  const header = request.headers.get('authorization') ?? ''
  if (!header.startsWith('Bearer ')) {
    return { error: jsonResponse({ error: 'missing_bearer_token' }, 401) }
  }
  const rawToken = header.slice('Bearer '.length).trim()
  if (!rawToken) {
    return { error: jsonResponse({ error: 'empty_bearer_token' }, 401) }
  }
  const hash = await sha256Hex(rawToken)
  const device = await storage.findDeviceByTokenHash(hash)
  if (!device || device.revoked) {
    return { error: jsonResponse({ error: 'invalid_or_revoked_device' }, 401) }
  }
  return { device }
}

/**
 * 山谷 Valley E2EE 同步 Worker 路由核心。
 * 严格遵循：
 * - 服务端零明文，任何携带明文字段的上传请求直接 400 拒绝；
 * - 幂等 op_id + 逐条 ACK；
 * - 独立分页 pull_cursor（客户端不得拿 push server_rev 覆盖 pull_cursor）；
 * - 一次性短时效扫码 + 手动配对码双通道，单次消耗后立即失效；
 * - 单设备独立令牌吊销。
 */
export async function handleSyncRequest(
  request: Request,
  storage: SyncStorage,
  nowMs: () => number = () => Date.now(),
): Promise<Response> {
  const url = new URL(request.url)
  const path = url.pathname
  const method = request.method.toUpperCase()

  if (method === 'GET' && path === '/health') {
    return jsonResponse({ ok: true, service: 'valley-sync-worker' })
  }

  // 1. 桌面端创建一次性配对会话（同时提供二维码 token 与 8 位手动配对码）
  if (method === 'POST' && path === '/v1/pairing/create') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const now = nowMs()
    const pairingToken = `pair_${randomHex(16)}`
    const pairingCode = randomManualCode()
    const expiresAtMs = now + 90_000

    await storage.insertPairing({
      pairingToken,
      pairingCode,
      accountId: auth.device.accountId,
      issuerDeviceId: auth.device.deviceId,
      status: 'qr_ready',
      targetDeviceId: null,
      targetDeviceName: null,
      targetEphemeralPubKeyB64: null,
      encryptedBundleB64: null,
      issuedDeviceToken: null,
      expiresAtMs,
      createdAtMs: now,
    })

    return jsonResponse({
      pairing_token: pairingToken,
      pairing_code: pairingCode,
      expires_at_ms: expiresAtMs,
      expires_in_seconds: 90,
    })
  }

  // 2. Android 端通过「扫码 token」或「手动配对码」认领会话并提交临时公钥
  if (method === 'POST' && path === '/v1/pairing/claim') {
    const body = (await request.json().catch(() => null)) as Record<string, unknown> | null
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400)
    const forbidden = containsForbiddenKeys(body)
    if (forbidden) return jsonResponse({ error: 'forbidden_plaintext_field', field: forbidden }, 400)

    const tokenOrCode = String(body.pairing_token ?? body.pairing_code ?? '').trim()
    const targetDeviceName = String(body.target_device_name ?? 'Android Device').trim().slice(0, 64)
    const ephemeralPub = String(body.target_ephemeral_pub_key_b64 ?? '').trim()

    if (!tokenOrCode || !ephemeralPub) {
      return jsonResponse({ error: 'missing_pairing_fields' }, 400)
    }

    const session = await storage.findPairingByTokenOrCode(tokenOrCode)
    if (!session) return jsonResponse({ error: 'pairing_not_found' }, 404)
    if (nowMs() > session.expiresAtMs) return jsonResponse({ error: 'pairing_expired' }, 410)
    if (session.status !== 'qr_ready') {
      return jsonResponse({ error: 'pairing_already_used' }, 409)
    }

    const targetDeviceId = `dev_${randomHex(8)}`
    await storage.updatePairing({
      ...session,
      status: 'claimed',
      targetDeviceId,
      targetDeviceName,
      targetEphemeralPubKeyB64: ephemeralPub,
    })

    return jsonResponse({
      pairing_token: session.pairingToken,
      target_device_id: targetDeviceId,
      status: 'claimed',
    })
  }

  // 2.5 桌面端查询配对状态，获取手机端提交的临时 P-256 公钥后封装 CEK
  if (method === 'GET' && path === '/v1/pairing/status') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const token = String(url.searchParams.get('pairing_token') ?? '').trim()
    if (!token) return jsonResponse({ error: 'missing_pairing_token' }, 400)

    const session = await storage.findPairingByTokenOrCode(token)
    if (!session || session.accountId !== auth.device.accountId) {
      return jsonResponse({ error: 'pairing_not_found' }, 404)
    }
    if (nowMs() > session.expiresAtMs && session.status !== 'consumed') {
      return jsonResponse({ error: 'pairing_expired' }, 410)
    }

    return jsonResponse({
      pairing_token: session.pairingToken,
      pairing_code: session.pairingCode,
      status: session.status,
      target_device_id: session.targetDeviceId,
      target_device_name: session.targetDeviceName,
      target_ephemeral_pub_key_b64: session.targetEphemeralPubKeyB64,
    })
  }

  // 3. 桌面端确认目标设备并加密交付密钥材料（签发新设备独立令牌）
  if (method === 'POST' && path === '/v1/pairing/confirm') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const body = (await request.json().catch(() => null)) as Record<string, unknown> | null
    if (!body) return jsonResponse({ error: 'invalid_json' }, 400)
    const forbidden = containsForbiddenKeys(body)
    if (forbidden) return jsonResponse({ error: 'forbidden_plaintext_field', field: forbidden }, 400)

    const token = String(body.pairing_token ?? '').trim()
    const encryptedBundleB64 = String(body.encrypted_bundle_b64 ?? '').trim()
    if (!token || !encryptedBundleB64) {
      return jsonResponse({ error: 'missing_confirm_fields' }, 400)
    }

    const session = await storage.findPairingByTokenOrCode(token)
    if (!session || session.accountId !== auth.device.accountId) {
      return jsonResponse({ error: 'pairing_not_found' }, 404)
    }
    if (nowMs() > session.expiresAtMs) return jsonResponse({ error: 'pairing_expired' }, 410)
    if (session.status !== 'claimed' || !session.targetDeviceId) {
      return jsonResponse({ error: 'pairing_not_claimed' }, 409)
    }

    const newDeviceToken = `vsync_${randomHex(24)}`
    const tokenHashHex = await sha256Hex(newDeviceToken)
    await storage.insertDevice({
      deviceId: session.targetDeviceId,
      accountId: auth.device.accountId,
      deviceName: session.targetDeviceName ?? 'Android Device',
      tokenHashHex,
      revoked: false,
      createdAtMs: nowMs(),
      revokedAtMs: null,
    })

    await storage.updatePairing({
      ...session,
      status: 'confirmed',
      encryptedBundleB64,
      issuedDeviceToken: newDeviceToken,
    })

    return jsonResponse({
      status: 'confirmed',
      target_device_id: session.targetDeviceId,
    })
  }

  // 4. Android 端单次取回加密密钥包与独立设备令牌（取完即标记 consumed 并清除敏感字段）
  if (method === 'POST' && path === '/v1/pairing/poll') {
    const body = (await request.json().catch(() => null)) as Record<string, unknown> | null
    const token = String(body?.pairing_token ?? '').trim()
    const targetDeviceId = String(body?.target_device_id ?? '').trim()
    if (!token || !targetDeviceId) return jsonResponse({ error: 'missing_poll_fields' }, 400)

    const session = await storage.findPairingByTokenOrCode(token)
    if (!session || session.targetDeviceId !== targetDeviceId) {
      return jsonResponse({ error: 'pairing_not_found' }, 404)
    }
    if (nowMs() > session.expiresAtMs) return jsonResponse({ error: 'pairing_expired' }, 410)
    if (session.status === 'claimed') {
      return jsonResponse({ status: 'pending_confirmation' }, 202)
    }
    if (session.status !== 'confirmed' || !session.encryptedBundleB64 || !session.issuedDeviceToken) {
      return jsonResponse({ error: 'pairing_consumed' }, 410)
    }

    const responsePayload = {
      status: 'delivered',
      device_id: session.targetDeviceId,
      device_token: session.issuedDeviceToken,
      encrypted_bundle_b64: session.encryptedBundleB64,
    }

    await storage.updatePairing({
      ...session,
      status: 'consumed',
      encryptedBundleB64: null,
      issuedDeviceToken: null,
    })

    return jsonResponse(responsePayload)
  }

  // 5. 幂等批量推送密文信封（历史记录、墓碑、只读有效词表）
  if (method === 'POST' && path === '/v1/sync/push') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const body = (await request.json().catch(() => null)) as { operations?: unknown } | null
    if (!body || !Array.isArray(body.operations)) {
      return jsonResponse({ error: 'invalid_operations_array' }, 400)
    }
    const forbidden = containsForbiddenKeys(body)
    if (forbidden) {
      return jsonResponse({ error: 'forbidden_plaintext_field', field: forbidden }, 400)
    }

    const acks: PushAck[] = []
    for (const rawOp of body.operations) {
      const op = rawOp as Partial<PushEnvelopeInput>
      if (
        !op ||
        typeof op.op_id !== 'string' ||
        !op.op_id.trim() ||
        typeof op.opaque_record_key !== 'string' ||
        !op.opaque_record_key.trim() ||
        typeof op.kind !== 'string' ||
        !ALLOWED_KINDS.has(op.kind as EnvelopeKind) ||
        typeof op.source_device_id !== 'string' ||
        typeof op.key_version !== 'number' ||
        typeof op.nonce_b64 !== 'string' ||
        typeof op.ciphertext_b64 !== 'string' ||
        !op.nonce_b64.trim() ||
        !op.ciphertext_b64.trim()
      ) {
        return jsonResponse({ error: 'invalid_envelope_schema' }, 400)
      }

      const existing = await storage.findEnvelopeByOpId(auth.device.accountId, op.op_id)
      if (existing) {
        acks.push({ op_id: existing.opId, server_rev: existing.serverRev, status: 'duplicate' })
        continue
      }

      const stored = await storage.insertEnvelope({
        accountId: auth.device.accountId,
        opId: op.op_id,
        opaqueRecordKey: op.opaque_record_key,
        kind: op.kind as EnvelopeKind,
        sourceDeviceId: op.source_device_id,
        actorDeviceId: auth.device.deviceId,
        keyVersion: op.key_version,
        nonceB64: op.nonce_b64,
        ciphertextB64: op.ciphertext_b64,
        createdAtMs: nowMs(),
      })
      acks.push({ op_id: stored.opId, server_rev: stored.serverRev, status: 'accepted' })
    }

    return jsonResponse({ acks })
  }

  // 6. 独立 pull_cursor 分页拉取密文信封
  if (method === 'GET' && path === '/v1/sync/pull') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const afterRev = Math.max(0, Number(url.searchParams.get('after_rev') ?? '0') || 0)
    const rawLimit = Number(url.searchParams.get('limit') ?? '100') || 100
    const limit = Math.min(200, Math.max(1, rawLimit))

    const rows = await storage.pullEnvelopes(auth.device.accountId, afterRev, limit + 1)
    const hasMore = rows.length > limit
    const page = hasMore ? rows.slice(0, limit) : rows
    const nextPullCursor = page.length > 0 ? page[page.length - 1].serverRev : afterRev

    return jsonResponse({
      envelopes: page.map((e) => ({
        server_rev: e.serverRev,
        op_id: e.opId,
        opaque_record_key: e.opaqueRecordKey,
        kind: e.kind,
        source_device_id: e.sourceDeviceId,
        actor_device_id: e.actorDeviceId,
        key_version: e.keyVersion,
        nonce_b64: e.nonceB64,
        ciphertext_b64: e.ciphertextB64,
        created_at_ms: e.createdAtMs,
      })),
      next_pull_cursor: nextPullCursor,
      has_more: hasMore,
    })
  }

  // 7. 单设备独立吊销
  if (method === 'POST' && path === '/v1/devices/revoke') {
    const auth = await authenticateBearer(request, storage)
    if ('error' in auth) return auth.error

    const body = (await request.json().catch(() => null)) as { device_id?: string } | null
    const targetId = String(body?.device_id ?? '').trim()
    if (!targetId) return jsonResponse({ error: 'missing_device_id' }, 400)

    const revoked = await storage.revokeDevice(auth.device.accountId, targetId, nowMs())
    if (!revoked) return jsonResponse({ error: 'device_not_found' }, 404)
    return jsonResponse({ revoked: true, device_id: targetId })
  }

  return jsonResponse({ error: 'not_found' }, 404)
}
