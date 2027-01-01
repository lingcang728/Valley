package local.valley.voice.ime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import local.valley.voice.Flag
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 「更多」面板里的一格，大小和玻璃都照着 [KeyPad] 按住展开的那一层。 */
class Tile(private val context: Context) {
    private val glass = Glass(context)
    private val radius = context.px(KeyPad.RADIUS).toFloat()
    private val scaled = context.resources.displayMetrics.run { scaledDensity.coerceAtMost(density * 1.15f) }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = UiKit.weight(500)
        color = context.getColor(R.color.ink)
    }
    private val box = Rect()

    /** [on] 是正展开着肤色的那个；[down] 是按下的亮光，以 [x]、[y] 为中心。 */
    fun draw(c: Canvas, b: RectF, s: String, on: Boolean, down: Float, x: Float, y: Float) {
        glass.draw(c, b, radius, if (on) Key.Tone.PRIMARY else Key.Tone.LETTER, down, x, y)
        // 一个表情可能由好几个字符拼成，不能当成长词缩小。
        val face = s.isNotEmpty() && (s[0].isSurrogate() || '\uFE0F' in s)
        text.textSize = scaled * if (!face && s.length > 2) 17f else 27f
        val room = b.width() - context.px(8)
        text.measureText(s).let { if (it > room) text.textSize *= room / it }
        // 全角标点的墨只占半边，按墨迹居中。
        var off = 0f
        if (s.length == 1) {
            text.getTextBounds(s, 0, 1, box)
            if (!box.isEmpty) off = text.measureText(s) / 2 - box.exactCenterX()
        }
        Flag.text(context, c, s, b.centerX() + off, b.centerY() - (text.ascent() + text.descent()) / 2, text)
    }

    fun reset() = glass.reset()
}
