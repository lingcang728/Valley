package local.valley.voice.ime

import android.animation.ArgbEvaluator
import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.animation.PathInterpolator
import local.valley.voice.Dictation
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.VoiceService
import local.valley.voice.px
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.pow

/**
 * 说话时盖在整块键盘上的一层：粒子排成波形跟着声音起伏，底部一片极光跟着声音涨落。
 * 按着说：往左滑整面漫成蓝色就是翻译，往右滑漫成琥珀色就是问一问，上滑变红是撤回，松手生效。能去的地方都是玻璃按钮；点一下开始的那种中间有「点一下说完」，左上角有「取消」。起落快慢和电脑上那颗胶囊一样（`app/src/capsule/wave.ts`）。
 */
@SuppressLint("ViewConstructor")
class VoiceCapsule(context: Context, private val on: Host) : View(context) {
    interface Host {
        /** [job] 是 [VoiceService.TYPE]、[VoiceService.TRANSLATE] 或 [VoiceService.ASK]。 */
        fun done(job: Int)
        fun cancel()
        /** 玻璃底的极光和颜色，见 [Glass.Backdrop.mood]。 */
        fun mood(glow: Float, level: Float, color: Int, flood: Float)
    }

    /** 手指滑到了哪边：没滑就是说完上字，左翻译，右问一问，往上是撤回。 */
    enum class Zone { END, TRANSLATE, ASK, CANCEL }

    /** 正按着空格说话。 */
    var holding = false
    var zone = Zone.END
        private set(v) {
            if (field != v) Feel.function(this)
            field = v
        }
    var particles = true
    private var phase = Dictation.Phase.IDLE.ordinal
    private var from = 0f
    private var open = 0f
    private var grow: ValueAnimator? = null

    private val wave = Wave()
    private var frameAt = 0L
    private var settle = 0f

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        typeface = UiKit.weight(600)
        textSize = context.resources.displayMetrics.density * 16
    }
    private val hint = context.getColor(R.color.ink)
    private val sparkA = context.getColor(R.color.accent_ink_soft)
    private val sparkB = context.getColor(R.color.spark)

    private val swarm = Swarm(context.resources.displayMetrics.density)

    /** 按下空格后第一次挪动的位置，左右上下都从这里算，按在空格哪头都一样。 */
    private var start: Pair<Float, Float>? = null
    private var glow = 0f
    private var flood = 0f
    private var loud = 0f
    private var side = Zone.TRANSLATE
    private val washes = mapOf(Zone.TRANSLATE to R.color.voice_translate, Zone.ASK to R.color.voice_ask, Zone.CANCEL to R.color.voice_cancel).mapValues { context.getColor(it.value) }
    private val grainsOn = mapOf(Zone.TRANSLATE to R.color.voice_translate_ink, Zone.ASK to R.color.voice_ask_ink, Zone.CANCEL to R.color.voice_cancel_ink).mapValues { context.getColor(it.value) }
    private val blend = ArgbEvaluator()
    private val corner = IntArray(2)

    init {
        visibility = GONE
        // 说长段话时手不碰屏幕，别让系统熄屏（藏起来时不起作用）。
        keepScreenOn = true
    }

    val recording get() = phase == Dictation.Phase.RECORDING.ordinal

    fun show(next: Int, origin: Float) {
        phase = next
        contentDescription = if (recording) "正在听" else busyLabel()
        if (visibility != VISIBLE) {
            from = origin
            wave.clear()
            settle = if (recording) 0f else 1f
            zone = Zone.END
            start = null
            swarm.become(shape(), true)
            visibility = VISIBLE
            animateTo(1f)
        } else swarm.become(shape())
        invalidate()
    }

    private fun shape() = when (phase) {
        Dictation.Phase.RECORDING.ordinal -> Swarm.Shape.WAVE
        VoiceService.POLISHING, VoiceService.CLOUD -> Swarm.Shape.HELIX
        VoiceService.TRANSLATING, VoiceService.THINKING -> Swarm.Shape.KNOT
        else -> Swarm.Shape.GLOBE
    }

    fun hide() {
        phase = Dictation.Phase.IDLE.ordinal
        holding = false
        if (visibility == VISIBLE) animateTo(0f)
    }

    /** 粒子此刻在屏幕上的位置，用来接着飞进输入框。 */
    fun grains(): FloatArray {
        getLocationOnScreen(corner)
        return FloatArray(Swarm.N * 2) { if (it % 2 == 0) swarm.px[it / 2] + corner[0] else swarm.py[it / 2] + corner[1] }
    }

    fun level(v: Float) = wave.push(v, SystemClock.uptimeMillis())

    private fun animateTo(to: Float) {
        grow?.cancel()
        grow = ValueAnimator.ofFloat(open, to).apply {
            duration = if (to > 0) 260 else 170
            interpolator = if (to > 0) SPRING else EASE
            addUpdateListener {
                open = it.animatedValue as Float
                if (to == 0f && open == 0f) {
                    visibility = GONE
                    glow = 0f
                    flood = 0f
                    on.mood(0f, 0f, 0, 0f)
                } else invalidate()
            }
            start()
        }
    }

    // ------------------------------------------------------------------ 画

    override fun onDraw(c: Canvas) {
        val now = SystemClock.uptimeMillis()
        val dt = (now - frameAt).coerceIn(0, 48) / 1000f
        frameAt = now
        val show = open.coerceIn(0f, 1f)
        moods(show, dt, now)
        if (recording) controls(c, show)
        // 从点的那个键张开。
        val cx = from + (width / 2f - from) * show
        // 听的时候底下有按钮，波形在上半截；说完按钮没了，形状连同字一起滑到整块正中。
        settle += ((if (recording) 0f else 1f) - settle) * (1 - exp(-dt / 0.09f))
        val tall = bandTop() * (0.4f + 0.1f * (1 - settle))
        val middle = height / 2f - context.px(BELOW) / 2f
        val cy = bandTop() * 0.68f + (middle - bandTop() * 0.68f) * settle
        val wide = (width / 2f - context.px(22)) * show
        if (particles && ValueAnimator.areAnimatorsEnabled()) {
            val to = grainsOn.getValue(side)
            swarm.draw(c, cx, cy, wide, tall * show, dt, 0, blend.evaluate(flood, sparkA, to) as Int, blend.evaluate(flood, sparkB, to) as Int) { wave.at(it, now) }
        } else bars(c, cx, cy, wide, now)
        if (!recording) {
            text.color = hint
            text.alpha = (255 * show).toInt()
            c.drawText(busyLabel(), width / 2f, cy + tall + context.px(BELOW), text)
        }
        if (!holding) button(c, Spot.CANCEL, "取消", show)
        if (visibility == VISIBLE) postInvalidateOnAnimation()
    }

    /** 关了粒子，或者系统关了动画，就画普通的条。 */
    private fun bars(c: Canvas, cx: Float, cy: Float, wide: Float, now: Long) {
        val w = context.px(4).toFloat()
        val tall = context.px(56)
        paint.color = sparkA
        for (i in -BARS..BARS) {
            val h = maxOf(w, tall * if (recording) 0.15f + 0.85f * wave.at(abs(i) / BARS.toFloat(), now) else 0.12f)
            val x = cx + wide * 0.9f * i / BARS
            c.drawRoundRect(x - w / 2, cy - h / 2, x + w / 2, cy + h / 2, w / 2, w / 2, paint)
        }
    }

    private fun busyLabel() = when (phase) {
        VoiceService.POLISHING -> "整理中"
        VoiceService.CLOUD -> "转云端"
        VoiceService.TRANSLATING -> "翻译中"
        VoiceService.THINKING -> "正在想"
        else -> "识别中"
    }

    private fun bandTop() = height * 0.77f - context.px(12 + LANE)

    /** 极光和整面颜色都画在玻璃底上，连圆角和最底下那条一起染。 */
    private fun moods(show: Float, dt: Float, now: Long) {
        fun ease(from: Float, to: Float, tau: Float) = from + (to - from) * (1 - exp(-dt / tau))
        if (zone != Zone.END) side = zone
        glow = ease(glow, if (recording) 1f else 0.35f, 0.16f)
        loud = ease(loud, if (recording) wave.at(0f, now) else 0f, 0.09f)
        flood = ease(flood, if (recording && zone != Zone.END) 1f else 0f, 0.075f)
        if (flood < 0.004f) flood = 0f
        on.mood(glow * show, loud, washes.getValue(side), flood * show)
    }

    private fun controls(c: Canvas, show: Float) {
        val density = resources.displayMetrics.density
        val y = height * 0.84f + (1 - show) * context.px(40)
        fun say(s: String, x: Float, size: Float, color: Int, alpha: Float) {
            if (alpha <= 0.01f) return
            text.textSize = size * density
            text.color = color
            text.alpha = (255 * alpha * show).toInt().coerceIn(0, 255)
            c.drawText(s, x, y - (text.ascent() + text.descent()) / 2, text)
        }
        // 没选边时两侧各一个去处；选了边，按钮退掉，中间的大字随颜色一起浮出来。
        button(c, Spot.TRANSLATE, "‹ 翻译", show * (1 - flood))
        button(c, Spot.ASK, "问一问 ›", show * (1 - flood))
        if (!holding) button(c, Spot.END, "点一下说完", show * (1 - flood))
        val name = when (side) {
            Zone.TRANSLATE -> "翻译"
            Zone.ASK -> "问一问"
            else -> "撤回"
        }
        say(name, width / 2f, 22f + 6 * flood, hint, flood)
        text.textSize = density * 16
    }

    /** 说话时屏幕上的几颗按钮。 */
    private enum class Spot { TRANSLATE, END, ASK, CANCEL }

    private val glass = Glass(context)
    private val go = context.getColor(R.color.primary_ink)
    private val pill = RectF()
    private var pressed: Spot? = null
    private var pressX = 0f
    private var pressY = 0f

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) = glass.reset()

    private fun place(s: Spot): RectF {
        val edge = context.px(12).toFloat()
        if (s == Spot.CANCEL) return pill.apply { set(edge, edge, edge + context.px(72), edge + context.px(40)) }
        val y = height * 0.84f
        val half = context.px(24)
        val side = minOf(context.px(96).toFloat(), width * 0.27f)
        when (s) {
            Spot.TRANSLATE -> pill.set(edge, y - half, edge + side, y + half)
            Spot.ASK -> pill.set(width - edge - side, y - half, width - edge, y + half)
            else -> pill.set(edge + side + context.px(10), y - half, width - edge - side - context.px(10), y + half)
        }
        return pill
    }

    private fun button(c: Canvas, s: Spot, name: String, alpha: Float) {
        if (alpha <= 0.01f) return
        val r = place(s)
        // 和字一起从下面升上来。
        if (s != Spot.CANCEL) r.offset(0f, (1 - open.coerceIn(0f, 1f)) * context.px(40))
        val m = context.px(8)
        val layer = if (alpha < 0.99f) c.saveLayerAlpha(r.left - m, r.top - m, r.right + m, r.bottom + m, (255 * alpha).toInt()) else c.save()
        glass.draw(c, r, r.height() / 2, if (s == Spot.END) Key.Tone.PRIMARY else Key.Tone.FUNCTION, if (pressed == s) 1f else 0f, pressX, pressY)
        text.color = if (s == Spot.END) go else hint
        text.textSize = resources.displayMetrics.density * 16
        c.drawText(name, r.centerX(), r.centerY() - (text.ascent() + text.descent()) / 2, text)
        c.restoreToCount(layer)
    }

    /** 点按模式没有滑动：点在哪颗按钮上就去哪，别处都算说完。上下左右多让一点，不用点得很准。 */
    private fun spot(x: Float, y: Float): Spot? {
        val m = context.px(8).toFloat()
        val all = if (recording) listOf(Spot.CANCEL, Spot.TRANSLATE, Spot.ASK) else listOf(Spot.CANCEL)
        return all.find { place(it).apply { inset(-m, -m) }.contains(x, y) } ?: Spot.END.takeIf { recording }
    }

    /** 按着空格的手指挪到了这里（本视图坐标）。 */
    fun move(x: Float, y: Float) {
        val (sx, sy) = start ?: (x to y).also { start = it }
        val dx = x - sx
        val up = sy - y
        // 选中以后退回来要多退一点，停在边界上才不会来回跳。
        val far = context.px(if (zone == Zone.TRANSLATE || zone == Zone.ASK) FAR - 14 else FAR)
        zone = when {
            up > context.px(if (zone == Zone.CANCEL) UP - 20 else UP) -> Zone.CANCEL
            dx < -far -> Zone.TRANSLATE
            dx > far -> Zone.ASK
            else -> Zone.END
        }
    }

    private fun act(z: Zone) = when (z) {
        Zone.END -> on.done(VoiceService.TYPE)
        Zone.TRANSLATE -> on.done(VoiceService.TRANSLATE)
        Zone.ASK -> on.done(VoiceService.ASK)
        Zone.CANCEL -> on.cancel()
    }

    /** 只是点了一下：不算按着，改成再点一下结束。 */
    fun release() {
        holding = false
    }

    /** 松手。 */
    fun drop() {
        holding = false
        Feel.mark(this)
        act(zone)
        zone = Zone.END
        start = null
    }

    // ------------------------------------------------------------------ 点

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (phase == Dictation.Phase.IDLE.ordinal) return true
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                pressed = spot(e.x, e.y)
                pressX = e.x
                pressY = e.y
            }
            MotionEvent.ACTION_CANCEL -> pressed = null
            MotionEvent.ACTION_UP -> {
                val s = pressed
                pressed = null
                if (s == null || s != spot(e.x, e.y)) return true
                if (s == Spot.CANCEL) Feel.function(this) else Feel.mark(this)
                when (s) {
                    Spot.CANCEL -> on.cancel()
                    Spot.TRANSLATE -> act(Zone.TRANSLATE)
                    Spot.ASK -> act(Zone.ASK)
                    Spot.END -> act(Zone.END)
                }
            }
        }
        return true
    }

    /** `app/src/capsule/wave.ts` 的包络和左右对称的历史。 */
    private class Wave {
        private val samples = FloatArray(11)
        private var last = 0L
        var now = 0f
            private set

        fun clear() {
            samples.fill(0f)
            now = 0f
            last = 0L
        }

        fun push(raw: Float, at: Long) {
            val dt = at - last
            last = at
            if (dt > 200) {
                now = 0f
                samples.fill(0f)
            }
            val tau = if (raw > now) 40.0 else 115.0
            now += (raw - now) * (1 - Math.exp(-dt.coerceIn(0, 50) / tau)).toFloat()
            samples.copyInto(samples, 1, 0, samples.size - 1)
            samples[0] = now
        }

        /** 离中心 [far]（0 到 1）处的高度：越外面是越早的声音，相邻两格之间连着过渡。 */
        fun at(far: Float, at: Long): Float {
            val x = far.coerceIn(0f, 1f) * (samples.size - 1)
            val i = x.toInt().coerceAtMost(samples.size - 2)
            val f = x - i
            val k = f * f * (3 - 2 * f)
            return height(i, at) * (1 - k) + height(i + 1, at) * k
        }

        private fun height(d: Int, at: Long): Float {
            val v = if (at - last <= 200) samples[d] else 0f
            return v * (1 - 0.5f * (d / (samples.size - 1f)).pow(1.5f))
        }
    }

    private companion object {
        const val BARS = 12
        const val LANE = 50

        /** 横着滑多远算选了边，往上滑多远算撤回。 */
        const val FAR = 44
        const val UP = 96

        /** 忙的时候，字在形状下面多远。 */
        const val BELOW = 34
        val SPRING = PathInterpolator(0.2f, 1.25f, 0.35f, 1f)
        val EASE = PathInterpolator(0.4f, 0f, 0.6f, 1f)
    }
}
