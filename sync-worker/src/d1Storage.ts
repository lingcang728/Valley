import type {
  DeviceRecord,
  EnvelopeKind,
  PairingSessionRecord,
  StoredEnvelope,
  SyncStorage,
} from './syncCore'

interface D1PreparedStatementLike {
  bind(...values: unknown[]): D1PreparedStatementLike
  first<T = Record<string, unknown>>(): Promise<T | null>
  all<T = Record<string, unknown>>(): Promise<{ results: T[] }>
  run(): Promise<{ meta?: { last_row_id?: number; changes?: number } }>
}

export interface D1DatabaseLike {
  prepare(query: string): D1PreparedStatementLike
}

export class D1SyncStorage implements SyncStorage {
  constructor(private readonly db: D1DatabaseLike) {}

  async findDeviceByTokenHash(tokenHashHex: string): Promise<DeviceRecord | null> {
    const row = await this.db
      .prepare(
        `SELECT device_id, account_id, device_name, token_hash_hex, revoked, created_at_ms, revoked_at_ms
         FROM devices WHERE token_hash_hex = ? LIMIT 1`,
      )
      .bind(tokenHashHex)
      .first<Record<string, unknown>>()
    if (!row) return null
    return {
      deviceId: String(row.device_id),
      accountId: String(row.account_id),
      deviceName: String(row.device_name),
      tokenHashHex: String(row.token_hash_hex),
      revoked: Number(row.revoked) === 1,
      createdAtMs: Number(row.created_at_ms),
      revokedAtMs: row.revoked_at_ms === null ? null : Number(row.revoked_at_ms),
    }
  }

  async insertDevice(device: DeviceRecord): Promise<void> {
    await this.db
      .prepare(
        `INSERT INTO devices (device_id, account_id, device_name, token_hash_hex, revoked, created_at_ms, revoked_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?)`,
      )
      .bind(
        device.deviceId,
        device.accountId,
        device.deviceName,
        device.tokenHashHex,
        device.revoked ? 1 : 0,
        device.createdAtMs,
        device.revokedAtMs,
      )
      .run()
  }

  async revokeDevice(accountId: string, deviceId: string, revokedAtMs: number): Promise<boolean> {
    const res = await this.db
      .prepare(`UPDATE devices SET revoked = 1, revoked_at_ms = ? WHERE account_id = ? AND device_id = ?`)
      .bind(revokedAtMs, accountId, deviceId)
      .run()
    return (res.meta?.changes ?? 0) > 0
  }

  async insertPairing(session: PairingSessionRecord): Promise<void> {
    await this.db
      .prepare(
        `INSERT INTO pairing_sessions (
          pairing_token, pairing_code, account_id, issuer_device_id, status,
          target_device_id, target_device_name, target_ephemeral_pub_key_b64,
          encrypted_bundle_b64, issued_device_token, expires_at_ms, created_at_ms
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .bind(
        session.pairingToken,
        session.pairingCode,
        session.accountId,
        session.issuerDeviceId,
        session.status,
        session.targetDeviceId,
        session.targetDeviceName,
        session.targetEphemeralPubKeyB64,
        session.encryptedBundleB64,
        session.issuedDeviceToken,
        session.expiresAtMs,
        session.createdAtMs,
      )
      .run()
  }

  async findPairingByTokenOrCode(tokenOrCode: string): Promise<PairingSessionRecord | null> {
    const normalizedCode = tokenOrCode.toUpperCase()
    const row = await this.db
      .prepare(
        `SELECT * FROM pairing_sessions WHERE pairing_token = ? OR pairing_code = ? LIMIT 1`,
      )
      .bind(tokenOrCode, normalizedCode)
      .first<Record<string, unknown>>()
    if (!row) return null
    return {
      pairingToken: String(row.pairing_token),
      pairingCode: String(row.pairing_code),
      accountId: String(row.account_id),
      issuerDeviceId: String(row.issuer_device_id),
      status: String(row.status) as PairingSessionRecord['status'],
      targetDeviceId: row.target_device_id ? String(row.target_device_id) : null,
      targetDeviceName: row.target_device_name ? String(row.target_device_name) : null,
      targetEphemeralPubKeyB64: row.target_ephemeral_pub_key_b64 ? String(row.target_ephemeral_pub_key_b64) : null,
      encryptedBundleB64: row.encrypted_bundle_b64 ? String(row.encrypted_bundle_b64) : null,
      issuedDeviceToken: row.issued_device_token ? String(row.issued_device_token) : null,
      expiresAtMs: Number(row.expires_at_ms),
      createdAtMs: Number(row.created_at_ms),
    }
  }

  async updatePairing(session: PairingSessionRecord): Promise<void> {
    await this.db
      .prepare(
        `UPDATE pairing_sessions
         SET status = ?, target_device_id = ?, target_device_name = ?,
             target_ephemeral_pub_key_b64 = ?, encrypted_bundle_b64 = ?, issued_device_token = ?
         WHERE pairing_token = ?`,
      )
      .bind(
        session.status,
        session.targetDeviceId,
        session.targetDeviceName,
        session.targetEphemeralPubKeyB64,
        session.encryptedBundleB64,
        session.issuedDeviceToken,
        session.pairingToken,
      )
      .run()
  }

  async findEnvelopeByOpId(accountId: string, opId: string): Promise<StoredEnvelope | null> {
    const row = await this.db
      .prepare(`SELECT * FROM sync_envelopes WHERE account_id = ? AND op_id = ? LIMIT 1`)
      .bind(accountId, opId)
      .first<Record<string, unknown>>()
    return row ? this.mapEnvelope(row) : null
  }

  async insertEnvelope(input: Omit<StoredEnvelope, 'serverRev'>): Promise<StoredEnvelope> {
    const res = await this.db
      .prepare(
        `INSERT INTO sync_envelopes (
          account_id, op_id, opaque_record_key, kind, source_device_id, actor_device_id,
          key_version, nonce_b64, ciphertext_b64, created_at_ms
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .bind(
        input.accountId,
        input.opId,
        input.opaqueRecordKey,
        input.kind,
        input.sourceDeviceId,
        input.actorDeviceId,
        input.keyVersion,
        input.nonceB64,
        input.ciphertextB64,
        input.createdAtMs,
      )
      .run()

    return {
      ...input,
      serverRev: Number(res.meta?.last_row_id ?? 0),
    }
  }

  async pullEnvelopes(accountId: string, afterRev: number, limit: number): Promise<StoredEnvelope[]> {
    const { results } = await this.db
      .prepare(
        `SELECT * FROM sync_envelopes
         WHERE account_id = ? AND server_rev > ?
         ORDER BY server_rev ASC
         LIMIT ?`,
      )
      .bind(accountId, afterRev, limit)
      .all<Record<string, unknown>>()
    return results.map((r) => this.mapEnvelope(r))
  }

  private mapEnvelope(row: Record<string, unknown>): StoredEnvelope {
    return {
      serverRev: Number(row.server_rev),
      accountId: String(row.account_id),
      opId: String(row.op_id),
      opaqueRecordKey: String(row.opaque_record_key),
      kind: String(row.kind) as EnvelopeKind,
      sourceDeviceId: String(row.source_device_id),
      actorDeviceId: String(row.actor_device_id),
      keyVersion: Number(row.key_version),
      nonceB64: String(row.nonce_b64),
      ciphertextB64: String(row.ciphertext_b64),
      createdAtMs: Number(row.created_at_ms),
    }
  }
}
