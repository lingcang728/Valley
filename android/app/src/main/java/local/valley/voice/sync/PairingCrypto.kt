package local.valley.voice.sync

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.SecureRandom
import java.security.spec.ECGenParameterSpec
import java.security.spec.X509EncodedKeySpec
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

@Serializable
data class EncryptedPairingBundle(
    val v: Int = 1,
    val alg: String = ALG_ID,
    @SerialName("issuer_pub_spki_b64") val issuerPubSpkiB64: String,
    @SerialName("salt_b64") val saltB64: String,
    @SerialName("iv_b64") val ivB64: String,
    @SerialName("ciphertext_b64") val ciphertextB64: String,
) {
    companion object {
        const val ALG_ID = "P256-ECDH-HKDF-SHA256-AES256GCM"
    }
}

/**
 * 原生 P-256 ECDH + HKDF-SHA256 (RFC 5869) + AES-256-GCM 配对密钥封装器。
 * 与桌面端 WebCrypto (`pairingCrypto.ts`) 字节级互通：
 * - 公钥采用标准 X.509 SPKI DER Base64 编码；
 * - HKDF info 与 AES-GCM AAD 均绑定一次性 `pairingToken`，防止跨会话重放与篡改。
 */
object PairingCrypto {
    private val json = Json { ignoreUnknownKeys = true; encodeDefaults = true }
    private val rng = SecureRandom()

    fun generateEphemeralP256KeyPair(): KeyPair {
        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec("secp256r1"), rng)
        return kpg.generateKeyPair()
    }

    fun exportPublicKeySpkiB64(keyPair: KeyPair): String =
        Base64.getEncoder().encodeToString(keyPair.public.encoded)

    /**
     * 签发方（桌面端/测试桩）使用接收方临时公钥封装 32 字节 CEK。
     */
    fun wrapCekForTarget(
        cek32Bytes: ByteArray,
        targetPubSpkiB64: String,
        pairingToken: String,
    ): String {
        require(cek32Bytes.size == 32) { "CEK must be 32 bytes (AES-256)" }
        val issuerPair = generateEphemeralP256KeyPair()
        val sharedSecret = deriveEcdhSharedSecret(issuerPair, targetPubSpkiB64)
        val salt = ByteArray(32).also { rng.nextBytes(it) }
        val kek = hkdfSha256(
            ikm = sharedSecret,
            salt = salt,
            info = "valley-pairing-cek-v1:$pairingToken".toByteArray(Charsets.UTF_8),
            length = 32,
        )
        val iv = ByteArray(12).also { rng.nextBytes(it) }
        val aad = "valley-pairing-bundle-v1:$pairingToken".toByteArray(Charsets.UTF_8)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(kek, "AES"), GCMParameterSpec(128, iv))
        cipher.updateAAD(aad)
        val ciphertext = cipher.doFinal(cek32Bytes)

        val bundle = EncryptedPairingBundle(
            issuerPubSpkiB64 = exportPublicKeySpkiB64(issuerPair),
            saltB64 = Base64.getEncoder().encodeToString(salt),
            ivB64 = Base64.getEncoder().encodeToString(iv),
            ciphertextB64 = Base64.getEncoder().encodeToString(ciphertext),
        )
        return Base64.getEncoder().encodeToString(json.encodeToString(bundle).toByteArray(Charsets.UTF_8))
    }

    /**
     * 接收方（Android）使用本机临时私钥解封 32 字节 CEK。
     */
    fun unwrapCek(
        encryptedBundleB64: String,
        targetKeyPair: KeyPair,
        pairingToken: String,
    ): ByteArray {
        val bundleJson = String(Base64.getDecoder().decode(encryptedBundleB64), Charsets.UTF_8)
        val bundle = json.decodeFromString<EncryptedPairingBundle>(bundleJson)
        require(bundle.v == 1 && bundle.alg == EncryptedPairingBundle.ALG_ID) {
            "Unsupported pairing bundle version or algorithm"
        }

        val sharedSecret = deriveEcdhSharedSecret(targetKeyPair, bundle.issuerPubSpkiB64)
        val salt = Base64.getDecoder().decode(bundle.saltB64)
        val iv = Base64.getDecoder().decode(bundle.ivB64)
        val ciphertext = Base64.getDecoder().decode(bundle.ciphertextB64)

        val kek = hkdfSha256(
            ikm = sharedSecret,
            salt = salt,
            info = "valley-pairing-cek-v1:$pairingToken".toByteArray(Charsets.UTF_8),
            length = 32,
        )
        val aad = "valley-pairing-bundle-v1:$pairingToken".toByteArray(Charsets.UTF_8)

        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(kek, "AES"), GCMParameterSpec(128, iv))
        cipher.updateAAD(aad)
        val cek = cipher.doFinal(ciphertext)
        require(cek.size == 32) { "Unwrapped CEK must be 32 bytes" }
        return cek
    }

    private fun deriveEcdhSharedSecret(localPair: KeyPair, peerPubSpkiB64: String): ByteArray {
        val peerBytes = Base64.getDecoder().decode(peerPubSpkiB64)
        val peerKey = KeyFactory.getInstance("EC").generatePublic(X509EncodedKeySpec(peerBytes))
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(localPair.private)
        ka.doPhase(peerKey, true)
        return ka.generateSecret()
    }

    internal fun hkdfSha256(ikm: ByteArray, salt: ByteArray, info: ByteArray, length: Int): ByteArray {
        val prk = hmacSha256(key = salt, data = ikm)
        val result = ByteArray(length)
        var t = ByteArray(0)
        var offset = 0
        var counter = 1
        while (offset < length) {
            val input = ByteArray(t.size + info.size + 1)
            System.arraycopy(t, 0, input, 0, t.size)
            System.arraycopy(info, 0, input, t.size, info.size)
            input[t.size + info.size] = counter.toByte()
            t = hmacSha256(key = prk, data = input)
            val copyLen = minOf(t.size, length - offset)
            System.arraycopy(t, 0, result, offset, copyLen)
            offset += copyLen
            counter += 1
        }
        return result
    }

    private fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }
}
