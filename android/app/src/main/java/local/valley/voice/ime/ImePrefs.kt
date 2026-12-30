package local.valley.voice.ime

import android.content.Context
import android.content.SharedPreferences

/** 键盘自己的设置和记忆，只在 `:ime` 进程读写。 */
class ImePrefs(context: Context) {
    private val p = context.getSharedPreferences("ime", Context.MODE_PRIVATE)

    private inline fun edit(body: SharedPreferences.Editor.() -> Unit) = p.edit().apply(body).apply()

    var english: Boolean
        get() = p.getBoolean("english", false)
        set(v) = edit { putBoolean("english", v) }

    /** 按键区高度，100 是默认。 */
    var height: Int
        get() = p.getInt("height", 100).coerceIn(HEIGHTS)
        set(v) = edit { putInt("height", v.coerceIn(HEIGHTS)) }

    /** 键盘左、右、下边让出多少 dp。 */
    var left: Int
        get() = p.getInt("left", 0).coerceIn(INSETS)
        set(v) = edit { putInt("left", v.coerceIn(INSETS)) }
    var right: Int
        get() = p.getInt("right", 0).coerceIn(INSETS)
        set(v) = edit { putInt("right", v.coerceIn(INSETS)) }
    var lift: Int
        get() = p.getInt("lift", 0).coerceIn(LIFTS)
        set(v) = edit { putInt("lift", v.coerceIn(LIFTS)) }

    /** 单手：0 关，1 靠右，-1 靠左。 */
    var hand: Int
        get() = p.getInt("hand", 0)
        set(v) = edit { putInt("hand", v) }

    /** 震感：0 关，1 轻，2 中，3 重。 */
    var feel: Int
        get() = p.getInt("feel", 2)
        set(v) = edit { putInt("feel", v) }

    var toolsRight: Boolean
        get() = p.getBoolean("tools_right", true)
        set(v) = edit { putBoolean("tools_right", v) }

    var particles: Boolean
        get() = p.getBoolean("particles", true)
        set(v) = edit { putBoolean("particles", v) }

    /** 工具栏上的工具，按摆放顺序。 */
    var tools: List<Tool>
        get() = p.getString("tools", null)?.split(',')?.mapNotNull { id -> Tool.entries.find { it.name == id } } ?: Tool.DEFAULT
        set(v) = edit { putString("tools", v.joinToString(",") { it.name }) }

    fun recent(kind: String): List<String> = p.getString("recent_$kind", null)?.split(' ')?.filter { it.isNotEmpty() }.orEmpty()

    fun used(kind: String, s: String) = edit { putString("recent_$kind", (listOf(s) + (recent(kind) - s)).take(32).joinToString(" ")) }

    companion object {
        val HEIGHTS = 75..135
        val INSETS = 0..90
        val LIFTS = 0..60
        const val HAND_DP = 76
        const val MAX_TOOLS = 4
    }
}
