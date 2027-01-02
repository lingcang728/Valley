package local.valley.voice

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

/** 设置与密钥，只存在这台手机上。 */
class Store(context: Context) {
    private val prefs = context.getSharedPreferences("valley", Context.MODE_PRIVATE)

    /** 整理（联网）还是忠实听写（不联网）。 */
    var deep: Boolean
        get() = prefs.getBoolean("deep", true)
        set(v) = prefs.edit().putBoolean("deep", v).apply()

    /** 整理时参考屏幕文字（密码框不读，过滤密码/密钥/验证码/链接行）。 */
    var readScreen: Boolean
        get() = prefs.getBoolean("read_screen", true)
        set(v) = prefs.edit().putBoolean("read_screen", v).apply()

    /** 手动把说错的词改对时自动记住（默认开，与桌面一致）。 */
    var learnAuto: Boolean
        get() = prefs.getBoolean("learn_auto", true)
        set(v) = prefs.edit().putBoolean("learn_auto", v).apply()

    /** 外观模式：system / light / dark。 */
    var themeMode: String
        get() = prefs.getString("theme_mode", "system").orEmpty().ifBlank { "system" }
        set(v) = prefs.edit().putString("theme_mode", v).apply()

    var onlyWhileTyping: Boolean
        get() = prefs.getBoolean("only_typing", true)
        set(v) = prefs.edit().putBoolean("only_typing", v).apply()

    /** 用户从通知或下拉开关把球收起来了（服务还在，随时能放出来）。 */
    var ballPaused: Boolean
        get() = prefs.getBoolean("ball_paused", false)
        set(v) = prefs.edit().putBoolean("ball_paused", v).apply()

    /** 下拉面板里已经有悬浮球开关了。 */
    var tileAdded: Boolean
        get() = prefs.getBoolean("tile_added", false)
        set(v) = prefs.edit().putBoolean("tile_added", v).apply()

    /** 历史页上次选的来源：all / valley（电脑）/ phone。 */
    var historyScope: String
        get() = prefs.getString("history_scope", "all").orEmpty().ifBlank { "all" }
        set(v) = prefs.edit().putString("history_scope", v).apply()

    /** 这台手机的持久化设备编号（同步用，首次生成后不变）。 */
    val deviceId: String
        get() {
            val cur = prefs.getString("device_id", null)
            if (!cur.isNullOrBlank()) return cur
            val bytes = ByteArray(16).also { SecureRandom().nextBytes(it) }
            val hex = bytes.joinToString("") { "%02x".format(it) }
            prefs.edit().putString("device_id", hex).apply()
            return hex
        }

    var notesMigrated: Boolean
        get() = prefs.getBoolean("notes_migrated", false)
        set(v) = prefs.edit().putBoolean("notes_migrated", v).apply()

    /** 每次写入或删除历史时加一，通知界面刷新。 */
    var historyRevision: Long
        get() = prefs.getLong("history_rev", 0L)
        set(v) = prefs.edit().putLong("history_rev", v).apply()

    fun bumpHistory() {
        historyRevision = historyRevision + 1L
    }

    var wordsRevision: Long
        get() = prefs.getLong("words_rev", 0L)
        set(v) = prefs.edit().putLong("words_rev", v).apply()

    fun bumpWords() {
        wordsRevision = wordsRevision + 1L
    }

    fun rawNotesJson(): String = prefs.getString("notes", "[]") ?: "[]"

    var ballRight: Boolean
        get() = prefs.getBoolean("ball_right", true)
        set(v) = prefs.edit().putBoolean("ball_right", v).apply()

    /** 球心在屏幕高度上的比例。 */
    var ballY: Float
        get() = prefs.getFloat("ball_y", 0.5f)
        set(v) = prefs.edit().putFloat("ball_y", v).apply()

    // 界面与调度只判断是否已保存，真正使用前在后台解密。
    val hasApiKey: Boolean get() = prefs.contains("key")

    var apiKey: String
        get() = prefs.getString("key", null)?.let { runCatching { open(it) }.getOrNull() }.orEmpty()
        set(v) = prefs.edit().putString("key", v.trim().ifEmpty { null }?.let(::seal)).apply()

    /** 云端识别：off 只用本地 / auto 本地太慢才用云端（默认）/ always 一直用云端。没填千问 Key 时都等于 off。 */
    var cloudWhen: String
        get() = prefs.getString("cloud_when", "auto").orEmpty().ifBlank { "auto" }
        set(v) = prefs.edit().putString("cloud_when", v).apply()

    /** 短话松手后等这么久还没出字就启动云端，长话自动放宽。 */
    var cloudAfterMs: Int
        get() = prefs.getInt("cloud_after_ms", 1800)
        set(v) = prefs.edit().putInt("cloud_after_ms", v).apply()

    val hasAsrKey: Boolean get() = prefs.contains("asr_key")

    /** 千问识别的 Key，和 DeepSeek 的分开存。 */
    var asrKey: String
        get() = prefs.getString("asr_key", null)?.let { runCatching { open(it) }.getOrNull() }.orEmpty()
        set(v) = prefs.edit().putString("asr_key", v.trim().ifEmpty { null }?.let(::seal)).apply()

    val cloudAlways: Boolean get() = cloudWhen == "always" && hasAsrKey

    /** 历史卡片手动翻译记住的目标语言代码（首次默认英语）。 */
    var translateLang: String
        get() = prefs.getString("translate_lang", "en").orEmpty().ifBlank { "en" }
        set(v) = prefs.edit().putString("translate_lang", v).apply()

    /** 键盘按住说话滑到「翻译」时译成什么语言。 */
    var voiceLang: String
        get() = prefs.getString("voice_lang", "en").orEmpty().ifBlank { "en" }
        set(v) = prefs.edit().putString("voice_lang", v).apply()

    val paired: Boolean get() = prefs.contains("lan_peer")
    var lanPeer: String
        get() = prefs.getString("lan_peer", null)?.let { runCatching { open(it) }.getOrNull() }.orEmpty()
        set(value) = prefs.edit().putString("lan_peer", value.takeIf { it.isNotBlank() }?.let(::seal)).apply()

    var lanLast: Long
        get() = prefs.getLong("lan_last", 0L)
        set(value) = prefs.edit().putLong("lan_last", value).apply()

    /** 手机本地识别档位：full 满血 Cohere 2.0（默认）/ fast 极速轻量模型。 */
    var modelTier: String
        get() = prefs.getString("model_tier", "full").orEmpty().ifBlank { "full" }
        set(v) = prefs.edit().putString("model_tier", v).apply()

    /** 在同一 Wi-Fi 且电脑山谷在线时借用电脑显卡识别（默认开）。 */
    var lanAsr: Boolean
        get() = prefs.getBoolean("lan_asr", true)
        set(v) = prefs.edit().putBoolean("lan_asr", v).apply()

    /** 山谷键盘记下复制过的文字和图片（默认开）。 */
    var clipHistory: Boolean
        get() = prefs.getBoolean("clip_history", true)
        set(v) = prefs.edit().putBoolean("clip_history", v).apply()

    /** 和配对的电脑互通剪贴板（默认开）。 */
    var clipSync: Boolean
        get() = prefs.getBoolean("clip_sync", true)
        set(v) = prefs.edit().putBoolean("clip_sync", v).apply()

    /** 截完图自动到电脑剪贴板。读照片的授权没给之前不起作用。 */
    var shots: Boolean
        get() = prefs.getBoolean("shots", true)
        set(v) = prefs.edit().putBoolean("shots", v).apply()

    /** 电脑上能翻看这台手机的照片。同样要先给授权。 */
    var photos: Boolean
        get() = prefs.getBoolean("photos", true)
        set(v) = prefs.edit().putBoolean("photos", v).apply()

    /** 手机通知显示到电脑（默认关，要单独给通知使用权）。 */
    var notes: Boolean
        get() = prefs.getBoolean("phone_notes", false)
        set(v) = prefs.edit().putBoolean("phone_notes", v).apply()

    /** 手机上留最近 7 天的听写录音（默认开）。 */
    var keepAudio: Boolean
        get() = prefs.getBoolean("keep_audio", true)
        set(v) = prefs.edit().putBoolean("keep_audio", v).apply()

    /** 旧版升级后清理已停用的云同步配置与令牌，完整保留已有配对凭据与全部本地数据。 */
    fun clearLegacyCloudPrefs() {
        val keys = listOf("sync_enabled", "sync_auto", "sync_url", "sync_token")
        if (keys.none { prefs.contains(it) }) return
        prefs.edit().apply {
            keys.forEach { remove(it) }
        }.apply()
    }

    var syncRevision: Long
        get() = prefs.getLong("sync_rev", 0L)
        set(v) = prefs.edit().putLong("sync_rev", v).apply()

    fun bumpSync() {
        syncRevision = syncRevision + 1L
    }

    /** 记录用户曾启用过悬浮球无障碍，用于在系统强杀掉线后主动补发提醒。 */
    var a11yEverEnabled: Boolean
        get() = prefs.getBoolean("a11y_ever_enabled", false)
        set(v) = prefs.edit().putBoolean("a11y_ever_enabled", v).apply()

    /** 本次掉线是否已发过提醒通知（服务重连后自动归零，避免重复打扰）。 */
    var a11yDropNotified: Boolean
        get() = prefs.getBoolean("a11y_drop_notified", false)
        set(v) = prefs.edit().putBoolean("a11y_drop_notified", v).apply()

    var serviceRevision: Long
        get() = prefs.getLong("service_rev", 0L)
        set(v) = prefs.edit().putLong("service_rev", v).apply()

    fun bumpServiceState() {
        serviceRevision = serviceRevision + 1L
    }

    fun onChange(listener: android.content.SharedPreferences.OnSharedPreferenceChangeListener, on: Boolean) =
        if (on) prefs.registerOnSharedPreferenceChangeListener(listener) else prefs.unregisterOnSharedPreferenceChangeListener(listener)

    // Key 用系统密钥库里取不出来的钥匙加密，备份或拷走文件都解不开。
    private fun master(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(
                KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .build()
            )
            generateKey()
        }
    }

    private fun seal(plain: String): String {
        val c = Cipher.getInstance(AES).apply { init(Cipher.ENCRYPT_MODE, master()) }
        return Base64.encodeToString(c.iv + c.doFinal(plain.toByteArray()), Base64.NO_WRAP)
    }

    private fun open(sealed: String): String {
        val b = Base64.decode(sealed, Base64.NO_WRAP)
        val c = Cipher.getInstance(AES).apply { init(Cipher.DECRYPT_MODE, master(), GCMParameterSpec(128, b, 0, 12)) }
        return String(c.doFinal(b, 12, b.size - 12))
    }

    private companion object {
        const val ALIAS = "valley"
        const val AES = "AES/GCM/NoPadding"
    }
}
