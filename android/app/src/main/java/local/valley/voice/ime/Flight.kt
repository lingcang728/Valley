package local.valley.voice.ime

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.Gravity
import android.view.View
import android.widget.PopupWindow
import androidx.core.graphics.ColorUtils
import local.valley.voice.R
import local.valley.voice.UiKit
import kotlin.math.PI
import kotlin.math.hypot
import kotlin.math.sin
import kotlin.random.Random

/**
 * 说完那一下：键盘里的粒子噗地炸开，飞到光标处凝成那行字。
 * 画在一层盖满屏幕、不挡触摸的透明窗上。应用不报光标位置时不飞。
 */
class Flight(private val anchor: View, private val swarm: VoiceCapsule) {
    private var popup: PopupWindow? = null

    /** 所有粒子凝成 [text]。返回该等多久再真正写字，飞不了就是 0。 */
    fun land(caret: RectF?, text: String): Long {
        close()
        if (caret == null || caret.height() < 8 || anchor.windowToken == null || !ValueAnimator.areAnimatorsEnabled()) return 0
        val screen = anchor.resources.displayMetrics
        val next = Sky(anchor.context, swarm.grains(), RectF(caret), ::close)
        if (!next.aim(text)) return 0
        val inWindow = IntArray(2).also(anchor::getLocationInWindow)
        val onScreen = IntArray(2).also(anchor::getLocationOnScreen)
        val p = PopupWindow(next, screen.widthPixels, onScreen[1] + anchor.height).apply {
            isTouchable = false
            isFocusable = false
            isClippingEnabled = false
            animationStyle = 0
        }
        if (runCatching { p.showAtLocation(anchor, Gravity.NO_GRAVITY, inWindow[0] - onScreen[0], inWindow[1] - onScreen[1]) }.isFailure) return 0
        popup = p
        return LAND_MS
    }

    fun close() {
        popup?.let { runCatching { it.dismiss() } }
        popup = null
    }

    @SuppressLint("ViewConstructor")
    private class Sky(context: Context, private val here: FloatArray, private val caret: RectF, private val gone: () -> Unit) : View(context) {
        private val density = resources.displayMetrics.density
        private val a = context.getColor(R.color.accent_ink_soft)
        private val b = context.getColor(R.color.spark)
        private val ink = context.getColor(R.color.ink)
        private val dot = Paint(Paint.ANTI_ALIAS_FLAG)
        private var to = FloatArray(0)
        private var puff = FloatArray(0)
        private var left = 0f
        private var span = 1f
        private var startAt = 0L

        /** 给每个落点配一颗粒子和它炸开的方向；画不出字就不飞。 */
        fun aim(text: String): Boolean {
            to = glyphs(caret, text, resources.displayMetrics.widthPixels - 12 * density) ?: return false
            var cx = 0f
            var cy = 0f
            for (i in here.indices step 2) {
                cx += here[i]
                cy += here[i + 1]
            }
            cx /= here.size / 2
            cy /= here.size / 2
            puff = FloatArray(to.size)
            for (i in to.indices step 2) {
                val j = i % here.size
                val dx = here[j] - cx
                val dy = here[j + 1] - cy
                val far = hypot(dx, dy).coerceAtLeast(1f)
                val push = density * (26 + 46 * Random.nextFloat())
                puff[i] = dx / far * push
                puff[i + 1] = dy / far * push
            }
            val xs = to.indices.step(2).map { to[it] }
            left = xs.min()
            span = (xs.max() - left).coerceAtLeast(1f)
            return true
        }

        override fun onDraw(c: Canvas) {
            val now = SystemClock.uptimeMillis()
            if (startAt == 0L) startAt = now
            val t = (now - startAt) / WRITE_MS
            if (t >= 1f) {
                post(gone)
                return
            }
            val fade = ((t - 0.78f) / 0.22f).coerceIn(0f, 1f)
            // 先噗地散开，再从左到右依次落下。
            val burst = (t / 0.2f).coerceIn(0f, 1f).let { 1 - (1 - it) * (1 - it) }
            for (i in to.indices step 2) {
                val j = i % here.size
                val p = ((t - 0.14f - 0.16f * (to[i] - left) / span) / 0.44f).coerceIn(0f, 1f)
                val e = p * p * (3 - 2 * p)
                val x0 = here[j] + puff[i] * burst
                val y0 = here[j + 1] + puff[i + 1] * burst
                val bend = sin(e * PI).toFloat() * density * 26 * (if (i % 4 == 0) 1 else -1)
                dot.color = ColorUtils.blendARGB(if (i % 8 == 0) b else a, ink, e * e)
                dot.alpha = (235 * (1 - fade)).toInt()
                c.drawCircle(x0 + (to[i] - x0) * e + bend, y0 + (to[i + 1] - y0) * e, density * (1.6f - 0.95f * e), dot)
            }
            postInvalidateOnAnimation()
        }

        /** 把第一行字按光标高度画出来，取有墨的点当落点。 */
        private fun glyphs(caret: RectF, text: String, edge: Float): FloatArray? {
            val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                textSize = caret.height() * 0.8f
                typeface = UiKit.weight(400)
                color = Color.WHITE
            }
            val line = text.trim().substringBefore('\n')
            val room = edge - caret.left
            if (room < caret.height()) return null
            val n = paint.breakText(line, true, room, null)
            if (n == 0) return null
            val w = paint.measureText(line, 0, n).toInt().coerceAtLeast(1)
            val h = caret.height().toInt()
            val map = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            Canvas(map).drawText(line, 0, n, 0f, h / 2f - (paint.ascent() + paint.descent()) / 2, paint)
            val px = IntArray(w * h).also { map.getPixels(it, 0, w, 0, 0, w, h) }
            map.recycle()
            val inked = px.indices.filter { px[it] ushr 24 > 140 }
            if (inked.isEmpty()) return null
            val count = minOf(MAX, inked.size)
            return FloatArray(count * 2).also { out ->
                for (i in 0 until count) {
                    val k = inked[Random.nextInt(inked.size)]
                    out[i * 2] = caret.left + k % w
                    out[i * 2 + 1] = caret.top + k / w
                }
            }
        }
    }

    private companion object {
        const val LAND_MS = 260L
        const val WRITE_MS = 620f
        const val MAX = 640
    }
}
