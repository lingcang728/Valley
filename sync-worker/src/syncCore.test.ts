import test from 'node:test'
import assert from 'node:assert/strict'
import {
  handleSyncRequest,
  sha256Hex,
  type DeviceRecord,
  type PairingSessionRecord,
  type StoredEnvelope,
  type SyncStorage,
} from './syncCore.ts'

class InMemorySyncStorage implements SyncStorage {
  devices = new Map<string, DeviceRecord>()
  pairings = new Map<string, PairingSessionRecord>()
  envelopes: StoredEnvelope[] = []
  private seq: number

  constructor(initialRev = 40) {
    this.seq = initialRev
  }

  async findDeviceByTokenHash(tokenHashHex: string): Promise<DeviceRecord | null> {
    for (const d of this.devices.values()) {
      if (d.tokenHashHex === tokenHashHex) return d
    }
    return null
  }

  async insertDevice(device: DeviceRecord): Promise<void> {
    this.devices.set(device.deviceId, device)
  }

  async revokeDevice(accountId: string, deviceId: string, revokedAtMs: number): Promise<boolean> {
    const d = this.devices.get(deviceId)
    if (!d || d.accountId !== accountId) return false
    this.devices.set(deviceId, { ...d, revoked: true, revokedAtMs })
    return true
  }

  async insertPairing(session: PairingSessionRecord): Promise<void> {
    this.pairings.set(session.pairingToken, session)
  }

  async findPairingByTokenOrCode(tokenOrCode: string): Promise<PairingSessionRecord | null> {
    const direct = this.pairings.get(tokenOrCode)
    if (direct) return direct
    const upper = tokenOrCode.toUpperCase()
    for (const p of this.pairings.values()) {
      if (p.pairingCode === upper) return p
    }
    return null
  }

  async updatePairing(session: PairingSessionRecord): Promise<void> {
    this.pairings.set(session.pairingToken, session)
  }

  async findEnvelopeByOpId(accountId: string, opId: string): Promise<StoredEnvelope | null> {
    return this.envelopes.find((e) => e.accountId === accountId && e.opId === opId) ?? null
  }

  async insertEnvelope(input: Omit<StoredEnvelope, 'serverRev'>): Promise<StoredEnvelope> {
    const next: StoredEnvelope = { ...input, serverRev: ++this.seq }
    this.envelopes.push(next)
    return next
  }

  async pullEnvelopes(accountId: string, afterRev: number, limit: number): Promise<StoredEnvelope[]> {
    return this.envelopes
      .filter((e) => e.accountId === accountId && e.serverRev > afterRev)
      .slice(0, limit)
  }
}

async function seedDesktop(storage: InMemorySyncStorage, token = 'desktop-secret-token') {
  await storage.insertDevice({
    deviceId: 'pc-win-01',
    accountId: 'acct-1',
    deviceName: 'Windows Desktop',
    tokenHashHex: await sha256Hex(token),
    revoked: false,
    createdAtMs: 1_000,
    revokedAtMs: null,
  })
  return token
}

function req(path: string, method = 'GET', body?: unknown, token?: string): Request {
  const headers: Record<string, string> = {}
  if (token) headers.authorization = `Bearer ${token}`
  if (body !== undefined) headers['content-type'] = 'application/json'
  return new Request(`https://sync.valley.local${path}`, {
    method,
    headers,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  })
}

test('Worker pairing supports both QR token and manual pairing code and rejects replay', async () => {
  const storage = new InMemorySyncStorage(40)
  const pcToken = await seedDesktop(storage)

  // Desktop creates one-time pairing session
  const createRes = await handleSyncRequest(req('/v1/pairing/create', 'POST', {}, pcToken), storage)
  assert.equal(createRes.status, 200)
  const created = (await createRes.json()) as { pairing_token: string; pairing_code: string }
  assert.ok(created.pairing_token.startsWith('pair_'))
  assert.match(created.pairing_code, /^[A-Z2-9]{4}-[A-Z2-9]{4}$/)

  // Android claims using manual pairing code
  const claimRes = await handleSyncRequest(
    req('/v1/pairing/claim', 'POST', {
      pairing_code: created.pairing_code.toLowerCase(),
      target_device_name: 'OPPO Find X9',
      target_ephemeral_pub_key_b64: 'eph-pub-key-b64',
    }),
    storage,
  )
  assert.equal(claimRes.status, 200)
  const claimed = (await claimRes.json()) as { pairing_token: string; target_device_id: string }

  // Replay claim must be rejected (409)
  const replayClaim = await handleSyncRequest(
    req('/v1/pairing/claim', 'POST', {
      pairing_token: created.pairing_token,
      target_ephemeral_pub_key_b64: 'attacker-key',
    }),
    storage,
  )
  assert.equal(replayClaim.status, 409)

  // Desktop polls /v1/pairing/status and retrieves target ephemeral P-256 public key
  const statusRes = await handleSyncRequest(
    req(`/v1/pairing/status?pairing_token=${encodeURIComponent(claimed.pairing_token)}`, 'GET', undefined, pcToken),
    storage,
  )
  assert.equal(statusRes.status, 200)
  const statusJson = (await statusRes.json()) as {
    status: string
    target_device_name: string
    target_ephemeral_pub_key_b64: string
  }
  assert.equal(statusJson.status, 'claimed')
  assert.equal(statusJson.target_device_name, 'OPPO Find X9')
  assert.equal(statusJson.target_ephemeral_pub_key_b64, 'eph-pub-key-b64')

  // Desktop confirms and delivers encrypted bundle
  const confirmRes = await handleSyncRequest(
    req(
      '/v1/pairing/confirm',
      'POST',
      {
        pairing_token: claimed.pairing_token,
        encrypted_bundle_b64: 'encrypted-cek-bundle',
      },
      pcToken,
    ),
    storage,
  )
  assert.equal(confirmRes.status, 200)

  // Android polls once and gets its own device token + encrypted bundle
  const pollRes = await handleSyncRequest(
    req('/v1/pairing/poll', 'POST', {
      pairing_token: claimed.pairing_token,
      target_device_id: claimed.target_device_id,
    }),
    storage,
  )
  assert.equal(pollRes.status, 200)
  const delivered = (await pollRes.json()) as { device_id: string; device_token: string; encrypted_bundle_b64: string }
  assert.ok(delivered.device_token.startsWith('vsync_'))
  assert.equal(delivered.encrypted_bundle_b64, 'encrypted-cek-bundle')

  // Second poll must fail (410 consumed)
  const secondPoll = await handleSyncRequest(
    req('/v1/pairing/poll', 'POST', {
      pairing_token: claimed.pairing_token,
      target_device_id: claimed.target_device_id,
    }),
    storage,
  )
  assert.equal(secondPoll.status, 410)
})

test('Worker enforces PC=40 / Phone=41 / PC push=42 -> PC still pulls 41, idempotent op_id, zero plaintext, and single-device revocation', async () => {
  const storage = new InMemorySyncStorage(40)
  const pcToken = await seedDesktop(storage)
  const phoneToken = 'phone-secret-token'
  await storage.insertDevice({
    deviceId: 'phone-findx9',
    accountId: 'acct-1',
    deviceName: 'OPPO Find X9',
    tokenHashHex: await sha256Hex(phoneToken),
    revoked: false,
    createdAtMs: 1_100,
    revokedAtMs: null,
  })

  // Plaintext rejection check
  const badRes = await handleSyncRequest(
    req(
      '/v1/sync/push',
      'POST',
      {
        operations: [
          {
            op_id: 'op-bad',
            opaque_record_key: 'rk_bad',
            kind: 'history_put',
            source_device_id: 'phone-findx9',
            key_version: 1,
            nonce_b64: 'nonce',
            ciphertext_b64: 'cipher',
            text: 'FORBIDDEN PLAINTEXT',
          },
        ],
      },
      phoneToken,
    ),
    storage,
  )
  assert.equal(badRes.status, 400)

  // Phone pushes rev=41
  const phonePush = await handleSyncRequest(
    req(
      '/v1/sync/push',
      'POST',
      {
        operations: [
          {
            op_id: 'op-phone-41',
            opaque_record_key: 'rk_41',
            kind: 'history_put',
            source_device_id: 'phone-findx9',
            key_version: 1,
            nonce_b64: 'n41',
            ciphertext_b64: 'c41',
          },
        ],
      },
      phoneToken,
    ),
    storage,
  )
  assert.equal(phonePush.status, 200)
  const pAck = (await phonePush.json()) as { acks: Array<{ server_rev: number; status: string }> }
  assert.equal(pAck.acks[0].server_rev, 41)
  assert.equal(pAck.acks[0].status, 'accepted')

  // Replay same op_id (lost ACK scenario) -> duplicate, zero extra envelope
  const replayPush = await handleSyncRequest(
    req(
      '/v1/sync/push',
      'POST',
      {
        operations: [
          {
            op_id: 'op-phone-41',
            opaque_record_key: 'rk_41',
            kind: 'history_put',
            source_device_id: 'phone-findx9',
            key_version: 1,
            nonce_b64: 'n41',
            ciphertext_b64: 'c41',
          },
        ],
      },
      phoneToken,
    ),
    storage,
  )
  const rAck = (await replayPush.json()) as { acks: Array<{ server_rev: number; status: string }> }
  assert.equal(rAck.acks[0].server_rev, 41)
  assert.equal(rAck.acks[0].status, 'duplicate')
  assert.equal(storage.envelopes.length, 1)

  // PC pushes rev=42 (keeps its own pull_cursor = 40)
  const pcPush = await handleSyncRequest(
    req(
      '/v1/sync/push',
      'POST',
      {
        operations: [
          {
            op_id: 'op-pc-42',
            opaque_record_key: 'rk_42',
            kind: 'effective_dict',
            source_device_id: 'pc-win-01',
            key_version: 1,
            nonce_b64: 'n42',
            ciphertext_b64: 'c42',
          },
        ],
      },
      pcToken,
    ),
    storage,
  )
  const pcAck = (await pcPush.json()) as { acks: Array<{ server_rev: number }> }
  assert.equal(pcAck.acks[0].server_rev, 42)

  // PC pulls after_rev=40 -> MUST receive phone's rev=41 AND rev=42, advancing next_pull_cursor to 42
  const pcPull = await handleSyncRequest(req('/v1/sync/pull?after_rev=40&limit=50', 'GET', undefined, pcToken), storage)
  assert.equal(pcPull.status, 200)
  const pulled = (await pcPull.json()) as {
    envelopes: Array<{ server_rev: number; op_id: string }>
    next_pull_cursor: number
  }
  assert.deepEqual(
    pulled.envelopes.map((e) => e.server_rev),
    [41, 42],
  )
  assert.equal(pulled.next_pull_cursor, 42)

  // Revoke phone only -> phone gets 401, PC still works
  const revokeRes = await handleSyncRequest(
    req('/v1/devices/revoke', 'POST', { device_id: 'phone-findx9' }, pcToken),
    storage,
  )
  assert.equal(revokeRes.status, 200)

  const phoneAfterRevoke = await handleSyncRequest(
    req('/v1/sync/pull?after_rev=40', 'GET', undefined, phoneToken),
    storage,
  )
  assert.equal(phoneAfterRevoke.status, 401)

  const pcStillWorks = await handleSyncRequest(
    req('/v1/sync/pull?after_rev=42', 'GET', undefined, pcToken),
    storage,
  )
  assert.equal(pcStillWorks.status, 200)
})
