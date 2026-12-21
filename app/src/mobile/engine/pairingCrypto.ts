export const PAIRING_CRYPTO_ALG = 'P256-ECDH-HKDF-SHA256-AES256GCM'

export interface EncryptedPairingBundle {
  v: 1
  alg: typeof PAIRING_CRYPTO_ALG
  issuer_pub_spki_b64: string
  salt_b64: string
  iv_b64: string
  ciphertext_b64: string
}

function bytesToBase64(bytes: Uint8Array): string {
  let bin = ''
  for (let i = 0; i < bytes.length; i += 1) {
    bin += String.fromCharCode(bytes[i])
  }
  return btoa(bin)
}

function base64ToBytes(b64: string): Uint8Array<ArrayBuffer> {
  const bin = atob(b64)
  const buf = new ArrayBuffer(bin.length)
  const out = new Uint8Array(buf)
  for (let i = 0; i < bin.length; i += 1) {
    out[i] = bin.charCodeAt(i)
  }
  return out
}

export async function generateEphemeralP256KeyPair(): Promise<CryptoKeyPair> {
  return crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    true,
    ['deriveBits'],
  )
}

export async function exportPublicKeySpkiB64(publicKey: CryptoKey): Promise<string> {
  const spki = await crypto.subtle.exportKey('spki', publicKey)
  return bytesToBase64(new Uint8Array(spki))
}

async function deriveKek(
  privateKey: CryptoKey,
  peerPubSpkiB64: string,
  salt: Uint8Array<ArrayBuffer>,
  pairingToken: string,
): Promise<CryptoKey> {
  const peerKey = await crypto.subtle.importKey(
    'spki',
    base64ToBytes(peerPubSpkiB64),
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    [],
  )
  const sharedBits = await crypto.subtle.deriveBits(
    { name: 'ECDH', public: peerKey },
    privateKey,
    256,
  )
  const hkdfKey = await crypto.subtle.importKey(
    'raw',
    sharedBits,
    { name: 'HKDF' },
    false,
    ['deriveKey'],
  )
  return crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-256',
      salt,
      info: new TextEncoder().encode(`valley-pairing-cek-v1:${pairingToken}`),
    },
    hkdfKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt'],
  )
}

/**
 * 桌面端使用 WebCrypto 原生 P-256 ECDH + HKDF-SHA256 + AES-256-GCM 封装 32 字节 CEK。
 * 与 Android 端 `PairingCrypto.kt` 字节级互通。
 */
export async function wrapCekForTarget(
  cek32Bytes: Uint8Array<ArrayBuffer>,
  targetPubSpkiB64: string,
  pairingToken: string,
): Promise<{ encryptedBundleB64: string; bundle: EncryptedPairingBundle }> {
  if (cek32Bytes.byteLength !== 32) {
    throw new Error('CEK must be 32 bytes')
  }
  const issuerPair = await generateEphemeralP256KeyPair()
  const salt = new Uint8Array(new ArrayBuffer(32))
  crypto.getRandomValues(salt)
  const iv = new Uint8Array(new ArrayBuffer(12))
  crypto.getRandomValues(iv)

  const kek = await deriveKek(issuerPair.privateKey, targetPubSpkiB64, salt, pairingToken)
  const aad = new TextEncoder().encode(`valley-pairing-bundle-v1:${pairingToken}`)
  const encrypted = await crypto.subtle.encrypt(
    { name: 'AES-GCM', iv, additionalData: aad },
    kek,
    cek32Bytes,
  )

  const bundle: EncryptedPairingBundle = {
    v: 1,
    alg: PAIRING_CRYPTO_ALG,
    issuer_pub_spki_b64: await exportPublicKeySpkiB64(issuerPair.publicKey),
    salt_b64: bytesToBase64(salt),
    iv_b64: bytesToBase64(iv),
    ciphertext_b64: bytesToBase64(new Uint8Array(encrypted)),
  }
  const encryptedBundleB64 = bytesToBase64(new TextEncoder().encode(JSON.stringify(bundle)))
  return { encryptedBundleB64, bundle }
}

/**
 * 接收方使用本机临时 P-256 私钥解封 32 字节 CEK。
 */
export async function unwrapCekFromBundle(
  encryptedBundleB64: string,
  targetPrivateKey: CryptoKey,
  pairingToken: string,
): Promise<Uint8Array<ArrayBuffer>> {
  const bundleJson = new TextDecoder().decode(base64ToBytes(encryptedBundleB64))
  const bundle = JSON.parse(bundleJson) as EncryptedPairingBundle
  if (bundle.v !== 1 || bundle.alg !== PAIRING_CRYPTO_ALG) {
    throw new Error('Unsupported pairing bundle version or algorithm')
  }

  const salt = base64ToBytes(bundle.salt_b64)
  const iv = base64ToBytes(bundle.iv_b64)
  const ciphertext = base64ToBytes(bundle.ciphertext_b64)
  const kek = await deriveKek(targetPrivateKey, bundle.issuer_pub_spki_b64, salt, pairingToken)
  const aad = new TextEncoder().encode(`valley-pairing-bundle-v1:${pairingToken}`)

  const plain = await crypto.subtle.decrypt(
    { name: 'AES-GCM', iv, additionalData: aad },
    kek,
    ciphertext,
  )
  const out = new Uint8Array(plain)
  if (out.byteLength !== 32) {
    throw new Error('Unwrapped CEK must be 32 bytes')
  }
  return out
}

export function randomCek32Bytes(): Uint8Array<ArrayBuffer> {
  const buf = new ArrayBuffer(32)
  const cek = new Uint8Array(buf)
  crypto.getRandomValues(cek)
  return cek
}

export function cekFingerprintHex(cek: Uint8Array): string {
  return Array.from(cek.slice(0, 6))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('')
}
