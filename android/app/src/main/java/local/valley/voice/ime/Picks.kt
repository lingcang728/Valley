package local.valley.voice.ime

import android.content.Context
import android.graphics.Paint
import kotlin.concurrent.thread

/** 表情和符号的内容，一行一类：类名，然后是用空格隔开的条目。表情太多，放在 `assets/emoji.txt`。 */
object Picks {
    class Group(val name: String, val items: List<String>)

    private fun groups(s: String) = s.trim().lines().map { line ->
        val parts = line.trim().split(' ')
        Group(parts[0], parts.drop(1))
    }

    val SYMBOLS = groups(
        """
        中文 ， 。 ？ ！ 、 ： ； …… “ ” ‘ ’ （ ） 《 》 【 】 「 」 『 』 〈 〉 —— ～ · ￥ 〔 〕 々 〇
        英文 , . ? ! : ; ' " ( ) [ ] { } < > @ # $ % ^ & * - _ + = / \ | ~ ` € £ ¥ ¢ § © ® ™ • – —
        数学 + - × ÷ = ≠ ≈ ± < > ≤ ≥ % ‰ ° ℃ ℉ √ ∞ π ∑ ∫ ∆ ∠ ⊥ ∥ ∵ ∴ ∈ ∩ ∪ ² ³ ½ ¼ ¾ ㎡ ㎝ ㎏ α β γ θ λ μ Ω
        序号 ① ② ③ ④ ⑤ ⑥ ⑦ ⑧ ⑨ ⑩ ⑴ ⑵ ⑶ ⑷ ⑸ ㈠ ㈡ ㈢ ㈣ ㈤ Ⅰ Ⅱ Ⅲ Ⅳ Ⅴ Ⅵ Ⅶ Ⅷ Ⅸ Ⅹ
        箭头 → ← ↑ ↓ ↔ ↕ ↗ ↘ ↙ ↖ ⇒ ⇐ ⇑ ⇓ ⇔ ➜ ➤ ▶ ◀ ▲ ▼ ■ □ ● ○ ◆ ◇ ★ ☆ ✓ ✗ ※ ♪ ♥ ♡
        """,
    )

    /** 表情全集，来自 Unicode 官方的表，用 `scripts/make-emoji.py` 更新。 */
    class Emoji(val groups: List<Group>, val tones: Map<String, List<String>>)

    private lateinit var table: () -> String
    val EMOJI: Emoji by lazy {
        val tones = HashMap<String, List<String>>()
        val glyphs = Paint()
        // 手机字体还画不出来的新表情不摆，系统更新了自己就有了。
        val groups = table().trim().lines().filter { it[0] != '#' }.map { line ->
            val parts = line.split(' ')
            Group(parts[0], parts.drop(1).mapNotNull { e ->
                val all = e.split('|').filter(glyphs::hasGlyph)
                if (all.size > 1) all.forEach { tones[it] = all.drop(1) }
                all.firstOrNull()
            })
        }
        Emoji(groups, tones)
    }

    /** 近四千个要逐个问字体，约 0.1 秒，先在后台读好，点开时不等。 */
    fun start(context: Context) {
        val app = context.applicationContext
        table = { app.assets.open("emoji.txt").use { it.readBytes().decodeToString() } }
        thread(name = "valley-emoji", priority = Thread.MIN_PRIORITY) { EMOJI }
    }
}
