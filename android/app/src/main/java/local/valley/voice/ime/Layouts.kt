package local.valley.voice.ime

import local.valley.voice.R

/** 三种按键布局。九键是宽九宫：左边不设标点列，宽度全给字母；标点、读音、键上的字母数字都用“按住、滑、松手”来选。 */
object Layouts {
    const val GRID = 100f
    const val QWERTY = 10f
    const val COL = 27.5f
    private const val RIGHT = COL * 3
    private const val SIDE = GRID - RIGHT
    private const val SMALL = 14f

    private val FN = Key.Tone.FUNCTION

    private fun pad(id: String, i: Int, label: String, sub: String = "", instant: Boolean = false) =
        Key(id, COL * (i % 3), (i / 3).toFloat(), COL, label = label, sub = sub, instant = instant)

    fun nine(enter: String, composing: Boolean) =
        listOf("ABC", "DEF", "GHI", "JKL", "MNO", "PQRS", "TUV", "WXYZ").mapIndexed { i, s -> pad("${i + 2}", i + 1, s, "${i + 2}", instant = true) } + listOf(
            pad(SEP, 0, "，。？", if (composing) "选音" else ""),
            delete(RIGHT, 0f, SIDE),
            if (composing) Key("clear", RIGHT, 1f, SIDE, label = "重输", tone = FN, instant = true) else Key("emoji", RIGHT, 1f, SIDE, icon = R.drawable.ic_smile, tone = FN),
            Key("numbers", 0f, 3f, SMALL, label = "123", tone = FN),
            space(SMALL, RIGHT - SMALL * 2, composing),
            Key("language", RIGHT - SMALL, 3f, SMALL, label = "中英", tone = FN, instant = true),
            enter(RIGHT, 2f, SIDE, 2f, if (composing) "确定" else enter, composing),
        )

    /** 九键上一个键能打出的全部字符：大写一行、小写一行、数字一整行。 */
    fun around(k: Key): List<String> = if (k.id.length != 1 || k.id[0] !in '2'..'9') emptyList() else
        k.label.map { "$it" } + k.label.lowercase().map { "$it" } + k.id

    fun qwerty(enter: String, upper: Boolean): List<Key> {
        fun row(s: String, x0: Float, y: Float, alt: String) = s.mapIndexed { i, c ->
            val face = (if (upper) c.uppercaseChar() else c).toString()
            // 只有第一排留数字角标，别的符号按住或上滑照样出，键面上不写，免得挤。
            Key("$c", x0 + i, y, 1f, label = face, sub = if (y == 0f) "${alt[i]}" else "", long = "${alt[i]}", instant = true)
        }
        // 底行的 123、中英、发送和九宫格站在同一个位置，来回切手不用重新找。
        val small = SMALL / 10
        val side = SIDE / 10
        return row("qwertyuiop", 0f, 0f, "1234567890") + row("asdfghjkl", 0.5f, 1f, "-/:;()~'\"") + row("zxcvbnm", 1.5f, 2f, "@_#&?!…") + listOf(
            Key("shift", 0f, 2f, 1.5f, icon = R.drawable.ic_shift, tone = FN, instant = true),
            delete(8.5f, 2f, 1.5f),
            Key("numbers", 0f, 3f, small, label = "123", tone = FN),
            Key(",", small, 3f, 1.1f, label = ",", sub = "", long = ".", instant = true),
            space(small + 1.1f, 10f - side - small * 2 - 1.1f),
            Key("language", 10f - side - small, 3f, small, label = "英中", tone = FN, instant = true),
            enter(10f - side, 3f, side, 1f, enter),
        )
    }

    /** 左边一列是跟数字一起用的运算符（用户 2027-01-01 要的），角上的 × ÷ 按住或上滑出。 */
    fun numbers(enter: String) = (1..9).map { digit("$it", (it - 1) % 3, (it - 1) / 3) } + listOf(
        sign("+", 0),
        sign("-", 1),
        sign("*", 2, "×"),
        sign("/", 3, "÷"),
        delete(RIGHT, 0f, SIDE),
        Key(DOT, RIGHT, 1f, SIDE, label = ".", tone = FN),
        Key("symbols", RIGHT, 2f, SIDE, label = "符号", tone = FN, instant = true),
        Key("back", SMALL, 3f, DIGIT, label = "返回", tone = FN, instant = true),
        digit("0", 1, 3),
        Key(KeyPad.SPACE, SMALL + DIGIT * 2, 3f, DIGIT, label = "空格"),
        enter(RIGHT, 3f, SIDE, 1f, enter),
    )

    private const val DIGIT = (RIGHT - SMALL) / 3
    private fun digit(s: String, x: Int, y: Int) = Key(s, SMALL + DIGIT * x, y.toFloat(), DIGIT, label = s, instant = true)
    private fun sign(s: String, y: Int, more: String = "") = Key(s, 0f, y.toFloat(), SMALL, label = s, sub = more, long = more, tone = FN, instant = true)

    private fun delete(x: Float, y: Float, w: Float) = Key(KeyPad.DELETE, x, y, w, icon = R.drawable.ic_backspace, tone = FN)

    /** 空格上画着声波：按住说话。[composing] 时只管选首选，按下就选。 */
    private fun space(x: Float, w: Float, composing: Boolean = false) = Key(KeyPad.SPACE, x, 3f, w, instant = composing)

    private fun enter(x: Float, y: Float, w: Float, h: Float, label: String, plain: Boolean = false) =
        Key("enter", x, y, w, h, label = label, tone = if (plain) FN else Key.Tone.PRIMARY, instant = true)

    const val SEP = "sep"
    const val DOT = "."
    const val MORE = "更多"

    /** 展开的一层：四行四列，把整片键都盖住。 */
    const val SPAN = 4
    const val CELLS = SPAN * SPAN

    /** 手指按在左上角那格：往下一格是句号，往右一格是问号。 */
    val PUNCTUATION = listOf("，", "？", "…", "——", "。", "！", "：", "～", "、", "“”", "（）", "《》", "；", "‘’", "·", MORE)

    /**
     * 按用得多的调整标点那一层：默认的位置都不动，手指记得住；完整面板里常用、这里又没有的，才换掉最少用的那几格。
     * [often] 是常用的，从多到少；[score] 是用得多不多。
     */
    fun marks(often: List<String>, score: (String) -> Float): List<String> {
        val out = PUNCTUATION.toMutableList()
        val spare = (1 until CELLS - 1).sortedWith(compareBy({ score(out[it]) }, { -it })).iterator()
        for (s in often.filter { it !in PUNCTUATION }.take(5)) {
            val i = spare.next()
            if (score(s) > score(out[i])) out[i] = s
        }
        return out
    }

    /**
     * 「更多」的第一屏：照搬展开那一层的位置 [fan]，只把「更多」那格让给下一个常用的。
     * 常用的更多就接着往下排满行，不够一屏用 [rest] 补，总是满的。
     */
    fun common(fan: List<String>, often: List<String>, rest: List<String>): List<String> {
        val own = (fan - MORE + often).distinct()
        return (own + rest).distinct().take(maxOf(CELLS, own.size / SPAN * SPAN))
    }

    val PAIRS = setOf("“”", "‘’", "（）", "《》")
    val OPERATORS = listOf("+", "-", "×", "÷", "(", ")", "=", ".", "%", "/", ":", ",", "<", ">", "~", "#")

    /** 按住 123：左边数字滑到就打一个，右边一列换键盘。 */
    fun boards(other: String) = listOf("1", "2", "3", other, "4", "5", "6", "符号", "7", "8", "9", "设置", ".", "0", "@", "数字")

    /** 表情从右边的键展开，越常用的离手指越近。 */
    fun faces(often: List<String>): List<String> {
        val all = (often + FACES).distinct()
        val near = listOf(6, 3, 11, 2, 10, 5, 1, 9, 7, 14, 4, 0, 8, 13, 12)
        return List(CELLS) { i -> if (i == CELLS - 1) MORE else all[near.indexOf(i)] }
    }

    private val FACES = listOf("😂", "👍", "❤️", "😭", "🙏", "🎉", "👌", "😊", "🥰", "🤔", "😅", "👏", "🌹", "💪", "😎")
}
