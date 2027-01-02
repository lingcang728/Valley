package local.valley.voice.ime

import android.content.Context
import android.content.SharedPreferences
import kotlin.math.pow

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

    /** 说话时跟着声音震。 */
    var pulse: Boolean
        get() = p.getBoolean("pulse", true)
        set(v) = edit { putBoolean("pulse", v) }

    /** 中文和英文、数字之间自动留空格。 */
    var spacing: Boolean
        get() = p.getBoolean("spacing", true)
        set(v) = edit { putBoolean("spacing", v) }

    /** 选完一个词，接着猜下一个。 */
    var guess: Boolean
        get() = p.getBoolean("guess", true)
        set(v) = edit { putBoolean("guess", v) }

    /** 模糊音档位，见 [Pinyin.loose]。 */
    var loose: Int
        get() = p.getInt("loose", 0).coerceIn(0, 3)
        set(v) = edit { putInt("loose", v) }

    /** 候选字大小：0 标准，1 大，2 特大。 */
    var size: Int
        get() = p.getInt("size", 0).coerceIn(0, 2)
        set(v) = edit { putInt("size", v) }

    /** 说完那句话末尾留不留句号。 */
    var stop: Boolean
        get() = p.getBoolean("stop", true)
        set(v) = edit { putBoolean("stop", v) }

    /** 说完写好字就替用户点发送。 */
    var send: Boolean
        get() = p.getBoolean("send", false)
        set(v) = edit { putBoolean("send", v) }

    var sound: Boolean
        get() = p.getBoolean("sound", false)
        set(v) = edit { putBoolean("sound", v) }

    /** 工具栏上的工具，按摆放顺序。 */
    var tools: List<Tool>
        get() = p.getString("tools", null)?.split(',')?.mapNotNull { id -> Tool.entries.find { it.name == id } } ?: Tool.DEFAULT
        set(v) = edit { putString("tools", v.joinToString(",") { it.name }) }

    private val scores = HashMap<String, LinkedHashMap<String, Float>>()

    /** 用一次加一分，同时大家都打点折：常用的排前面，好久不用的自己慢慢退下去。 */
    private fun scores(kind: String) = scores.getOrPut(kind) {
        val saved = p.getString("often_$kind", null)
        val out = LinkedHashMap<String, Float>()
        // 旧版只记了先后，按先后折成分数接着用。
        if (saved == null) p.getString("recent_$kind", null)?.split(' ')?.filter { it.isNotEmpty() }?.forEachIndexed { i, s -> out[s] = 0.97f.pow(i) }
        else saved.split(' ').forEach { e -> e.substringBeforeLast('\t', "").takeIf { it.isNotEmpty() }?.let { out[it] = e.substringAfterLast('\t').toFloatOrNull() ?: 0f } }
        out
    }

    /** 常用的排前面；[least] 是至少几分才算。 */
    fun often(kind: String, least: Float = 0f): List<String> = scores(kind).entries.filter { it.value >= least }.sortedByDescending { it.value }.map { it.key }

    fun score(kind: String, s: String) = scores(kind)[s] ?: 0f

    /** 密码框、无痕输入里用过的不记。 */
    fun used(kind: String, s: String) {
        if (!Pinyin.learning) return
        val all = scores(kind)
        for (e in all.entries) e.setValue(e.value * 0.97f)
        all[s] = (all[s] ?: 0f) + 1
        while (all.size > 40) all.remove(all.entries.filter { it.key != s }.minBy { it.value }.key)
        edit { putString("often_$kind", all.entries.joinToString(" ") { "${it.key}\t${it.value}" }) }
    }

    companion object {
        val HEIGHTS = 75..135
        val INSETS = 0..90
        val LIFTS = 0..60
        const val HAND_DP = 76
        const val MAX_TOOLS = 4
    }
}
