-- 山谷 Valley E2EE 同步 D1 初始表结构
-- 严禁存储任何明文正文、meta_json、录音、屏幕上下文、诊断日志或 DeepSeek API Key。

CREATE TABLE IF NOT EXISTS devices (
  device_id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL,
  device_name TEXT NOT NULL,
  token_hash_hex TEXT NOT NULL UNIQUE,
  revoked INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL,
  revoked_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_devices_account ON devices (account_id);

CREATE TABLE IF NOT EXISTS pairing_sessions (
  pairing_token TEXT PRIMARY KEY,
  pairing_code TEXT NOT NULL UNIQUE,
  account_id TEXT NOT NULL,
  issuer_device_id TEXT NOT NULL,
  status TEXT NOT NULL, -- 'qr_ready' | 'claimed' | 'confirmed' | 'consumed'
  target_device_id TEXT,
  target_device_name TEXT,
  target_ephemeral_pub_key_b64 TEXT,
  encrypted_bundle_b64 TEXT,
  issued_device_token TEXT,
  expires_at_ms INTEGER NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pairing_code ON pairing_sessions (pairing_code);

CREATE TABLE IF NOT EXISTS sync_envelopes (
  server_rev INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  op_id TEXT NOT NULL UNIQUE,
  opaque_record_key TEXT NOT NULL,
  kind TEXT NOT NULL, -- 'history_put' | 'history_tombstone' | 'effective_dict'
  source_device_id TEXT NOT NULL,
  actor_device_id TEXT NOT NULL,
  key_version INTEGER NOT NULL,
  nonce_b64 TEXT NOT NULL,
  ciphertext_b64 TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_envelopes_account_rev ON sync_envelopes (account_id, server_rev);
