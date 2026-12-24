package local.valley.voice

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONArray
import org.json.JSONObject
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class Note(val text: String, val at: Long)

/** 设置和最近的口述，都只存在这台手机上。 */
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

    var onlyWhileTyping: Boolean
        get() = prefs.getBoolean("only_typing", true)
        set(v) = prefs.edit().putBoolean("only_typing", v).apply()

    var ballRight: Boolean
        get() = prefs.getBoolean("ball_right", true)
        set(v) = prefs.edit().putBoolean("ball_right", v).apply()

    /** 球心在屏幕高度上的比例。 */
    var ballY: Float
        get() = prefs.getFloat("ball_y", 0.5f)
        set(v) = prefs.edit().putFloat("ball_y", v).apply()

    var apiKey: String
        get() = prefs.getString("key", null)?.let { runCatching { open(it) }.getOrNull() }.orEmpty()
        set(v) = prefs.edit().putString("key", v.trim().ifEmpty { null }?.let(::seal)).apply()

    fun notes(): List<Note> {
        val all = JSONArray(prefs.getString("notes", "[]"))
        return List(all.length()) { all.getJSONObject(it) }.map { Note(it.getString("t"), it.getLong("at")) }
    }

    fun addNote(text: String) = saveNotes((listOf(Note(text, System.currentTimeMillis())) + notes()).take(50))

    fun clearNotes() = saveNotes(emptyList())

    private fun saveNotes(notes: List<Note>) {
        val all = JSONArray()
        notes.forEach { all.put(JSONObject().put("t", it.text).put("at", it.at)) }
        prefs.edit().putString("notes", all.toString()).apply()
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
