package local.valley.voice.sync

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Android Keystore 硬件密钥保护实现 + 设备端 AES-256-GCM 密文信封工具。
 * - 存储文件 `valley_keystore_vault` 已在 backup_rules.xml 与 data_extraction_rules.xml 排除云/本地备份；
 * - UI 仅查询 boolean 状态，永不向界面回显明文凭据。
 */
class AndroidKeystoreVault(context: Context) : DeviceCredentialVault {

    private val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun hasDeepSeekApiKey(): Boolean = prefs.contains(KEY_DEEPSEEK_CIPHER)

    fun hasAsrApiKey(): Boolean = prefs.contains(KEY_ASR_API_CIPHER)

    fun storeAsrApiKey(apiKey: String) {
        val trimmed = apiKey.trim()
        if (trimmed.isEmpty()) {
            clearAsrApiKey()
            return
        }
        putEncrypted(KEY_ASR_API_CIPHER, trimmed.toByteArray(Charsets.UTF_8))
    }

    fun clearAsrApiKey() {
        prefs.edit().remove(KEY_ASR_API_CIPHER).apply()
    }

    internal fun readAsrApiKeyInternal(): String? =
        getDecrypted(KEY_ASR_API_CIPHER)?.toString(Charsets.UTF_8)

    fun getAsrEndpoint(defaultUrl: String): String =
        prefs.getString(KEY_ASR_ENDPOINT, null)?.takeIf { it.isNotBlank() } ?: defaultUrl

    fun setAsrEndpoint(url: String) {
        prefs.edit().putString(KEY_ASR_ENDPOINT, url.trim()).apply()
    }

    fun getAsrModel(defaultModel: String): String =
        prefs.getString(KEY_ASR_MODEL, null)?.takeIf { it.isNotBlank() } ?: defaultModel

    fun setAsrModel(model: String) {
        prefs.edit().putString(KEY_ASR_MODEL, model.trim()).apply()
    }

    override fun hasDeviceSyncToken(): Boolean = prefs.contains(KEY_SYNC_TOKEN_CIPHER)

    override fun hasContentEncryptionKey(): Boolean = prefs.contains(KEY_CONTENT_KEY_CIPHER)

    override fun storeDeepSeekApiKey(apiKey: String) {
        val trimmed = apiKey.trim()
        if (trimmed.isEmpty()) {
            clearDeepSeekApiKey()
            return
        }
        putEncrypted(KEY_DEEPSEEK_CIPHER, trimmed.toByteArray(Charsets.UTF_8))
    }

    override fun clearDeepSeekApiKey() {
        prefs.edit().remove(KEY_DEEPSEEK_CIPHER).apply()
    }

    fun storeSyncCredentials(deviceSyncToken: String, contentKeyBytes: ByteArray) {
        require(contentKeyBytes.size == 32) { "Content encryption key must be 256-bit (32 bytes)" }
        putEncrypted(KEY_SYNC_TOKEN_CIPHER, deviceSyncToken.trim().toByteArray(Charsets.UTF_8))
        putEncrypted(KEY_CONTENT_KEY_CIPHER, contentKeyBytes)
    }

    override fun revokeSyncCredentials() {
        prefs.edit()
            .remove(KEY_SYNC_TOKEN_CIPHER)
            .remove(KEY_CONTENT_KEY_CIPHER)
            .apply()
    }

    internal fun readDeepSeekApiKeyInternal(): String? =
        getDecrypted(KEY_DEEPSEEK_CIPHER)?.toString(Charsets.UTF_8)

    internal fun readDeviceSyncTokenInternal(): String? =
        getDecrypted(KEY_SYNC_TOKEN_CIPHER)?.toString(Charsets.UTF_8)

    internal fun readContentEncryptionKeyInternal(): ByteArray? =
        getDecrypted(KEY_CONTENT_KEY_CIPHER)

    private fun putEncrypted(prefKey: String, plaintext: ByteArray) {
        val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateMasterKey())
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(plaintext)
        val combined = ByteArray(1 + iv.size + ciphertext.size)
        combined[0] = iv.size.toByte()
        System.arraycopy(iv, 0, combined, 1, iv.size)
        System.arraycopy(ciphertext, 0, combined, 1 + iv.size, ciphertext.size)
        prefs.edit()
            .putString(prefKey, Base64.encodeToString(combined, Base64.NO_WRAP))
            .apply()
    }

    private fun getDecrypted(prefKey: String): ByteArray? {
        val encoded = prefs.getString(prefKey, null) ?: return null
        return runCatching {
            val combined = Base64.decode(encoded, Base64.NO_WRAP)
            val ivLen = combined[0].toInt() and 0xFF
            val iv = combined.copyOfRange(1, 1 + ivLen)
            val ciphertext = combined.copyOfRange(1 + ivLen, combined.size)
            val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, getOrCreateMasterKey(), GCMParameterSpec(128, iv))
            cipher.doFinal(ciphertext)
        }.getOrNull()
    }

    private fun getOrCreateMasterKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getKey(MASTER_KEY_ALIAS, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            MASTER_KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val MASTER_KEY_ALIAS = "valley_mobile_master_aes256"
        private const val PREFS_NAME = "valley_keystore_vault"
        private const val AES_GCM_TRANSFORMATION = "AES/GCM/NoPadding"

        private const val KEY_DEEPSEEK_CIPHER = "enc_deepseek_api_key"
        private const val KEY_ASR_API_CIPHER = "enc_asr_api_key"
        private const val KEY_ASR_ENDPOINT = "asr_endpoint_url"
        private const val KEY_ASR_MODEL = "asr_model_name"
        private const val KEY_SYNC_TOKEN_CIPHER = "enc_device_sync_token"
        private const val KEY_CONTENT_KEY_CIPHER = "enc_content_cek"
    }
}

/**
 * 纯 JVM/Android AES-256-GCM 认证加密工具，供 E2EE 历史记录与有效词表信封加解密及 JUnit 单测复用。
 */
object EnvelopeCrypto {
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private val rng = SecureRandom()

    data class SealedBytes(
        val nonce: ByteArray,
        val ciphertext: ByteArray,
    )

    fun seal(key32Bytes: ByteArray, plaintext: ByteArray, aad: ByteArray): SealedBytes {
        require(key32Bytes.size == 32) { "Key must be 32 bytes" }
        val nonce = ByteArray(12).also { rng.nextBytes(it) }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(key32Bytes, "AES"), GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        return SealedBytes(nonce = nonce, ciphertext = cipher.doFinal(plaintext))
    }

    fun open(key32Bytes: ByteArray, nonce: ByteArray, ciphertext: ByteArray, aad: ByteArray): ByteArray {
        require(key32Bytes.size == 32) { "Key must be 32 bytes" }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(key32Bytes, "AES"), GCMParameterSpec(128, nonce))
        cipher.updateAAD(aad)
        return cipher.doFinal(ciphertext)
    }
}
