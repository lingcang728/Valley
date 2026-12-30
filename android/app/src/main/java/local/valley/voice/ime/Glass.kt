package local.valley.voice.ime

import android.animation.ArgbEvaluator
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.BlurMaskFilter
import android.graphics.Canvas
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RadialGradient
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.drawable.Drawable
import android.os.SystemClock
import local.valley.voice.Page
import local.valley.voice.R

/**
 * 键盘的玻璃材质。整块键盘是一片几乎没有颜色的清透玻璃（像墨镜，只压一点中性的深浅，字才看得清），只有能按的东西像水珠一样附在上面：
 * 连续圆角，不描边，靠底下一圈软影子、上亮下暗的身子和顶上一抹会淡掉的高光显出厚度。内容页不再另垫玻璃，免得玻璃叠玻璃。
 */
class Glass(private val context: Context) {
    private val rimTop = context.getColor(R.color.glass_rim_top)
    private val press = context.getColor(R.color.glass_press)
    private val line = context.resources.displayMetrics.density.coerceAtLeast(1f)
    private val drops = HashMap<Long, Drop>()
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    private val rim = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = line * 0.7f
    }
    private val shade = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.getColor(R.color.glass_shadow)
        maskFilter = BlurMaskFilter(line * 3.5f, BlurMaskFilter.Blur.NORMAL)
    }
    private val glow = Paint(Paint.ANTI_ALIAS_FLAG)
    private val spot = RadialGradient(0f, 0f, 1f, press, context.getColor(R.color.glass_press_edge), Shader.TileMode.CLAMP)
    private val at = Matrix()

    /** 一种大小的水珠，左上角在原点。 */
    private class Drop(val shape: Path, val edge: Path, val body: Shader, val shine: Shader)

    private fun ends(tone: Key.Tone): Pair<Int, Int> = when (tone) {
        Key.Tone.LETTER -> context.getColor(R.color.glass_key_top) to context.getColor(R.color.glass_key_bottom)
        Key.Tone.FUNCTION -> context.getColor(R.color.glass_fn_top) to context.getColor(R.color.glass_fn_bottom)
        Key.Tone.PRIMARY -> context.getColor(R.color.glass_go_top) to context.getColor(R.color.glass_go_bottom)
    }

    /** [down] 是按下的程度，0 到 1；光以 [x]、[y] 为中心散开。 */
    fun draw(c: Canvas, r: RectF, radius: Float, tone: Key.Tone, down: Float, x: Float = r.centerX(), y: Float = r.centerY()) {
        val d = drop(r, radius, tone)
        val save = c.save()
        c.translate(r.left, r.top)
        // 影子只落在外面：玻璃是透的，压在里面会发脏。
        val out = c.save()
        c.clipOutPath(d.shape)
        c.translate(0f, line * 1.5f)
        c.drawPath(d.shape, shade)
        c.restoreToCount(out)
        fill.shader = d.body
        c.drawPath(d.shape, fill)
        if (down > 0f) light(c, d, down, x - r.left, y - r.top)
        rim.shader = d.shine
        c.drawPath(d.edge, rim)
        c.restoreToCount(save)
    }

    /** 只补按下的那团光，盖在已经画好的水珠上。 */
    fun shine(c: Canvas, r: RectF, radius: Float, tone: Key.Tone, down: Float, x: Float, y: Float) {
        val save = c.save()
        c.translate(r.left, r.top)
        light(c, drop(r, radius, tone), down, x - r.left, y - r.top)
        c.restoreToCount(save)
    }

    private fun light(c: Canvas, d: Drop, down: Float, x: Float, y: Float) {
        at.setScale(line * 62, line * 62)
        at.postTranslate(x, y)
        spot.setLocalMatrix(at)
        glow.shader = spot
        glow.alpha = (255 * down).toInt()
        c.drawPath(d.shape, glow)
    }

    private fun drop(r: RectF, radius: Float, tone: Key.Tone): Drop {
        val w = r.width()
        val h = r.height()
        val id = (w.toLong() shl 32) or (h.toLong() shl 8) or tone.ordinal.toLong()
        return drops.getOrPut(id) {
            val (top, bottom) = ends(tone)
            val i = rim.strokeWidth / 2
            Drop(
                Path().also { smooth(it, 0f, 0f, w, h, radius) },
                Path().also { smooth(it, i, i, w - i, h - i, radius - i) },
                // 上亮下暗，最底下又收回一点光：光穿过水珠会聚在对面。
                LinearGradient(0f, 0f, 0f, h, intArrayOf(top, bottom, ArgbEvaluator().evaluate(0.45f, bottom, top) as Int), floatArrayOf(0f, 0.72f, 1f), Shader.TileMode.CLAMP),
                // 只有上沿和两个上角有光，往下很快就没了。
                LinearGradient(0f, 0f, w * 0.12f, minOf(h * 0.42f, radius * 1.7f), rimTop, 0, Shader.TileMode.CLAMP),
            )
        }
    }

    /** 换大小以后旧的渐变就不对了。 */
    fun reset() = drops.clear()

    /** 一块不随按键画的玻璃（侧栏、圆钮、卡片）。[radiusDp] 够大就是圆。 */
    fun plate(radiusDp: Int, tone: Key.Tone = Key.Tone.FUNCTION) = object : Drawable() {
        private val mine = Glass(context)
        private val r = RectF()
        override fun onBoundsChange(b: Rect) {
            r.set(b)
            mine.reset()
        }
        override fun draw(c: Canvas) = mine.draw(c, r, minOf(radiusDp * line, r.height() / 2, r.width() / 2), tone, 0f)
        override fun getOutline(o: Outline) = o.setRoundRect(bounds, minOf(radiusDp * line, bounds.height() / 2f))
        override fun setAlpha(a: Int) {}
        override fun setColorFilter(f: ColorFilter?) {}
        @Deprecated("Deprecated in Java")
        override fun getOpacity() = PixelFormat.TRANSLUCENT
    }

    /**
     * 键盘底：上沿两角是圆的，一道细亮边顺着圆角走。
     * 玻璃自己不带颜色，看到的都是后面的东西。背后还有画面时就靠系统虚化透上来；
     * 应用把页面缩短、背后只剩纯色时，就把键盘上方的页面倒映进来，圆角外面也补上页面的颜色，免得露出一块方的。
     */
    class Backdrop(private val context: Context, private val blurred: Boolean, private val page: Page?, private val blind: Boolean) : Drawable() {
        private val line = context.resources.displayMetrics.density
        private val radius = CORNER * line
        private val flat = page?.flat == true
        private val mirror = page?.takeIf { flat || !blurred }?.let { Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG) }
        private val image = if (mirror == null) null else reflect(page!!)
        private val base = Paint(Paint.ANTI_ALIAS_FLAG)
        private val ear = Paint()
        private val hair = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = line
        }
        private val body = Path()
        private val edge = Path()
        private var fade = 255

        // 说话时底部的极光和漫上来的整面颜色。
        private val aurora = intArrayOf(R.color.voice_translate, R.color.voice_glow, R.color.voice_ask).map { context.getColor(it) }
        private val sky = aurora.map { a -> Paint(Paint.ANTI_ALIAS_FLAG).apply { shader = RadialGradient(0f, 0f, 1f, a, a and 0xFFFFFF, Shader.TileMode.CLAMP) } }
        private val wash = Paint(Paint.ANTI_ALIAS_FLAG)
        private val at = Matrix()
        private var glow = 0f
        private var level = 0f
        private var flood = 0f

        /** [glow] 极光多亮，[level] 声音多大，[color] 漫成什么颜色，[flood] 漫了多少。 */
        fun mood(glow: Float, level: Float, color: Int, flood: Float) {
            if (glow == 0f && flood == 0f && this.glow == 0f && this.flood == 0f) return
            this.glow = glow
            this.level = level
            this.flood = flood
            wash.color = color
            wash.alpha = (wash.alpha * flood).toInt()
            invalidateSelf()
        }

        override fun onBoundsChange(r: Rect) {
            if (r.isEmpty) return
            val w = r.width().toFloat()
            val h = r.height().toFloat()
            // 看不到背后是亮是暗时厚一点，字才一定看得清；只是还没看完就先透着，免得从实心跳成透明。
            val (top, bottom) = when {
                page != null || blurred && !blind -> R.color.glass_base_top to R.color.glass_base_bottom
                blurred -> R.color.glass_base_safe to R.color.glass_base_safe
                else -> R.color.keyboard_top to R.color.keyboard
            }
            base.shader = LinearGradient(0f, 0f, 0f, h, context.getColor(top), context.getColor(bottom), Shader.TileMode.CLAMP)
            hair.shader = LinearGradient(0f, 0f, 0f, radius * 0.9f, context.getColor(R.color.glass_edge), 0, Shader.TileMode.CLAMP)
            if (image != null) mirror!!.shader = BitmapShader(image, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply {
                setLocalMatrix(Matrix().apply { setScale(w / image.width, h / image.height) })
            }
            body.rewind()
            smooth(body, 0f, 0f, w, h + 2 * radius, radius)
            val i = line / 2
            edge.rewind()
            smooth(edge, i, i, w - i, h + 2 * radius, radius - i)
        }

        override fun draw(c: Canvas) {
            if (fade == 0) return
            val b = bounds
            val save = if (fade < 255) c.saveLayerAlpha(RectF(b), fade) else c.save()
            c.clipRect(b)
            if (flat) {
                val e = c.save()
                c.clipOutPath(body)
                ear.color = page!!.left
                c.drawRect(0f, 0f, b.width() / 2f, radius * 1.4f, ear)
                ear.color = page.right
                c.drawRect(b.width() / 2f, 0f, b.width().toFloat(), radius * 1.4f, ear)
                c.restoreToCount(e)
            }
            mirror?.let { c.drawPath(body, it) }
            c.drawPath(body, base)
            if (glow > 0f) speak(c, b.width().toFloat(), b.height().toFloat())
            if (flood > 0f) c.drawPath(body, wash)
            c.drawPath(edge, hair)
            c.restoreToCount(save)
        }

        /** 三团光从下沿升起来，慢慢横着飘，声音越大升得越高。 */
        private fun speak(c: Canvas, w: Float, h: Float) {
            val t = (SystemClock.uptimeMillis() % 1_000_000L) / 1000f
            sky.forEachIndexed { i, p ->
                val x = w * (0.18f + 0.32f * i) + w * 0.07f * kotlin.math.sin(t * 0.9f + i * 2f)
                val y = h * (0.34f + 0.42f * level + 0.03f * kotlin.math.sin(t * 1.3f + i))
                at.setScale(w * 0.42f, y)
                at.postTranslate(x, h)
                p.shader.setLocalMatrix(at)
                p.alpha = (255 * glow * (1 - flood * 0.8f) * (0.6f + 0.4f * level)).toInt().coerceIn(0, 255)
                c.drawPath(body, p)
            }
        }

        /** 几十个平均色放大成一片柔和的倒影，颜色是什么样就什么样。 */
        private fun reflect(p: Page): Bitmap {
            fun mix(a: Float, b: Float, t: Float) = a + (b - a) * t * t * (3 - 2 * t)
            fun part(x: Int, y: Int, shift: Int) = ((p.cells[y * Page.COLS + x] shr shift) and 255).toFloat()
            val px = IntArray(WIDE * TALL) { n ->
                val fx = (n % WIDE) * (Page.COLS - 1f) / (WIDE - 1)
                val fy = (n / WIDE) * (Page.ROWS - 1f) / (TALL - 1)
                val x = fx.toInt().coerceAtMost(Page.COLS - 2)
                val y = fy.toInt().coerceAtMost(Page.ROWS - 2)
                val v = IntArray(3) { i ->
                    val s = 16 - 8 * i
                    mix(mix(part(x, y, s), part(x + 1, y, s), fx - x), mix(part(x, y + 1, s), part(x + 1, y + 1, s), fx - x), fy - y).toInt()
                }
                (255 shl 24) or (v[0] shl 16) or (v[1] shl 8) or v[2]
            }
            return Bitmap.createBitmap(px, WIDE, TALL, Bitmap.Config.ARGB_8888)
        }

        override fun setAlpha(a: Int) {
            if (fade == a) return
            fade = a
            invalidateSelf()
        }
        override fun setColorFilter(f: ColorFilter?) {}
        @Deprecated("Deprecated in Java")
        override fun getOpacity() = PixelFormat.TRANSLUCENT

        private companion object {
            const val WIDE = 48
            const val TALL = 40
        }
    }

    companion object {
        /** Alight 的大圆角。 */
        const val CORNER = 26

        /** 连续圆角：弯从更远处就开始，和直边之间没有接缝。圆得只剩两头时就画正圆头。 */
        fun smooth(p: Path, l: Float, t: Float, r: Float, b: Float, radius: Float) {
            val half = minOf(r - l, b - t) / 2
            if (radius >= half * 0.98f) return p.addRoundRect(l, t, r, b, half, half, Path.Direction.CW)
            val e = minOf(radius * 1.28f, half)
            val k = (radius * 2.343f - e) / 3
            p.moveTo(l + e, t)
            p.lineTo(r - e, t)
            p.cubicTo(r - k, t, r, t + k, r, t + e)
            p.lineTo(r, b - e)
            p.cubicTo(r, b - k, r - k, b, r - e, b)
            p.lineTo(l + e, b)
            p.cubicTo(l + k, b, l, b - k, l, b - e)
            p.lineTo(l, t + e)
            p.cubicTo(l, t + k, l + k, t, l + e, t)
            p.close()
        }
    }
}
