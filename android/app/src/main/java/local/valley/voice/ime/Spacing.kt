package local.valley.voice.ime

/** 汉字和英文、数字挨在一起时中间留一个空格，和语音写出来的字（`valley-text` 的 `normalize_spacing`）一个规矩。 */
object Spacing {
    private fun latin(c: Char) = c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9'
    private fun han(c: Char) = c in '\u4e00'..'\u9fff' || c in '\u3400'..'\u4dbf'

    /** 可能要留空格的字；别的字不用去问光标前面是什么。 */
    fun matters(c: Char) = latin(c) || han(c)

    fun between(a: Char, b: Char) = latin(a) && han(b) || han(a) && latin(b)
}
