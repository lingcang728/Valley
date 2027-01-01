package local.valley.voice

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.text.Editable
import android.text.Spannable
import android.text.SpannableString
import android.text.Spanned
import android.text.TextWatcher
import android.text.style.ReplacementSpan
import android.widget.EditText
import android.widget.TextView
import kotlin.math.roundToInt

/**
 * 国行系统的表情字体给 🇹🇼 留了位置却画成空白，连「有没有这个字形」都答有；微信里却看得到。
 * 所以这里也自带一张同画风的旗图（Noto Emoji），只在系统真画不出来时顶上，位置大小照着别的国旗量的。
 */
object Flag {
    private const val TW = "\uD83C\uDDF9\uD83C\uDDFC"

    /** 字号为 1 时占多宽，和旗面的四边（相对起笔处和基线）。 */
    private const val ADVANCE = 1.25f
    private val BOX = RectF(0.045f, -0.77f, 1.205f, 0.09f)

    private val blank by lazy {
        val bitmap = Bitmap.createBitmap(64, 64, Bitmap.Config.ARGB_8888)
        Canvas(bitmap).drawText(TW, 4f, 44f, Paint().apply { textSize = 32f })
        val px = IntArray(64 * 64).also { bitmap.getPixels(it, 0, 64, 0, 0, 64, 64) }
        px.none { it ushr 24 > 16 }
    }
    private var image: Bitmap? = null
    private val soft = Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG)

    private fun paint(context: Context, c: Canvas, x: Float, y: Float, em: Float, alpha: Int) {
        val flag = image ?: BitmapFactory.decodeResource(context.resources, R.drawable.flag_tw, BitmapFactory.Options().apply { inScaled = false }).also { image = it }
        soft.alpha = alpha
        c.drawBitmap(flag, null, RectF(x + BOX.left * em, y + BOX.top * em, x + BOX.right * em, y + BOX.bottom * em), soft)
    }

    /** 代替 `drawText`：单独一面旗就画图，别的照旧。[p] 要是居中对齐的。 */
    fun text(context: Context, c: Canvas, s: String, x: Float, y: Float, p: Paint) {
        if (s == TW && blank) paint(context, c, x - ADVANCE / 2 * p.textSize, y, p.textSize, p.alpha) else c.drawText(s, x, y, p)
    }

    private class Span(private val context: Context) : ReplacementSpan() {
        override fun getSize(p: Paint, s: CharSequence?, from: Int, to: Int, m: Paint.FontMetricsInt?): Int {
            m?.let(p::getFontMetricsInt)
            return (ADVANCE * p.textSize).roundToInt()
        }

        override fun draw(c: Canvas, s: CharSequence?, from: Int, to: Int, x: Float, top: Int, y: Int, bottom: Int, p: Paint) =
            paint(context, c, x, y.toFloat(), p.textSize, p.alpha)
    }

    private fun mark(context: Context, s: Spannable) {
        var at = s.indexOf(TW)
        while (at >= 0) {
            // 前面连着别的国旗时，两两配对后真是这一面才算。
            var back = at
            while (back >= 2 && s[back - 2] == '\uD83C' && s[back - 1] in '\uDDE6'..'\uDDFF') back -= 2
            val whole = (at - back) % 4 == 0
            if (whole && s.getSpans(at, at + TW.length, Span::class.java).isEmpty()) s.setSpan(Span(context), at, at + TW.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            at = s.indexOf(TW, at + if (whole) TW.length else 2)
        }
    }

    fun dress(context: Context, s: CharSequence?): CharSequence? =
        if (s == null || !s.contains(TW) || !blank) s else SpannableString(s).also { mark(context, it) }

    /** 输入框边打边换；删掉半面的就不再当旗。 */
    fun watch(input: EditText) {
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
            override fun afterTextChanged(s: Editable) {
                for (span in s.getSpans(0, s.length, Span::class.java)) if (s.substring(s.getSpanStart(span), s.getSpanEnd(span)) != TW) s.removeSpan(span)
                if (s.contains(TW) && blank) mark(input.context, s)
            }
        })
    }

    /** 应用里的文字都用它，哪里出现这面旗都看得到。 */
    @SuppressLint("AppCompatCustomView")
    class Label(context: Context) : TextView(context) {
        override fun setText(s: CharSequence?, type: BufferType?) = super.setText(dress(context, s), type)
    }
}
