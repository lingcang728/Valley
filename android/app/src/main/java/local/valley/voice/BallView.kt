package local.valley.voice

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Shader
import android.graphics.Typeface
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.animation.LinearInterpolator
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * 贴边的小球，从头到尾就这一个圆：录音时里面是声音条，整理时里面写着“整理中”，不变大也不挪位。
 * 点一下开始，再点一下结束；拖动换位置。没人碰就缩小、变淡、往边上靠。
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class BallView(context: Context, private val on: Callbacks) : FrameLayout(context) {
    interface Callbacks {
        fun tap()
        fun cancel()
        fun level(): Float
        fun dragBy(dx: Int, dy: Int)
        fun dragEnd()
    }

    enum class State { IDLE, LISTENING, WORKING, POLISHING, CLOUD }

    private val busyText: String
        get() = when (state) {
            State.POLISHING -> "整理中"
            State.CLOUD -> "转云端"
            else -> "识别中"
        }

    private val State.busy: Boolean
        get() = this == State.WORKING || this == State.POLISHING || this == State.CLOUD

    var right = true
        set(v) {
            field = v
            invalidate()
        }

    var dragging = false
        private set

    private val d = resources.displayMetrics.density
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private var downX = 0f
    private var downY = 0f
    private var sentX = 0
    private var sentY = 0

    private var state = State.IDLE

    /** 录音中/识别整理中长按 0.45 秒触发震动并取消本次口述；外观仍是同一个圆球。 */
    private var longPressTriggered = false
    private val longPressRunnable = Runnable {
        if (!dragging && (state == State.LISTENING || state.busy)) {
            longPressTriggered = true
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            on.cancel()
        }
    }

    /** 声音条和字各自的显隐，切换时交叉淡入淡出。 */
    private var listen = 0f
    private var work = 0f
    private var frameAt = 0L

    /** 0 是正常，1 是完全歇着。 */
    private var rest = 0f
    private var restAnim: ValueAnimator? = null

    /** 出现/消失用缩放+淡入淡出，避免键盘弹起时突然蹦出来。 */
    private var appear = 0f
    private var appearAnim: ValueAnimator? = null
    private var hidePending = false
    private val goRest = Runnable { if (state == State.IDLE) animateRest(1f) }

    private var tick = 0f
    private var ticking = false
    private val bars = FloatArray(5)

    private val mark = context.getDrawable(R.drawable.mark)!!.mutate()
    private val disc = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        shader = LinearGradient(0f, -BALL_R * d, 0f, BALL_R * d, 0xFF2D3439.toInt(), 0xFF181C1F.toInt(), Shader.TileMode.CLAMP)
    }
    private val rim = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = d
        shader = LinearGradient(0f, -BALL_R * d, 0f, BALL_R * d, 0x4DFFFFFF, 0x12FFFFFF, Shader.TileMode.CLAMP)
    }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val label = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 12 * d
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        color = INK
    }

    // 转圈单独交给硬件合成。推理期间不再逐帧重绘文字、渐变和球面。
    private val spinner = object : View(context) {
        private val arc = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = MINT
            strokeCap = Paint.Cap.ROUND
            style = Paint.Style.STROKE
            strokeWidth = 2f * d
        }

        init {
            visibility = INVISIBLE
        }

        override fun onDraw(c: Canvas) {
            val r = (BALL_R - 1.6f) * d
            val x = width / 2f
            val y = height / 2f
            c.drawArc(x - r, y - r, x + r, y + r, -90f, 80f, false, arc)
        }
    }

    init {
        setWillNotDraw(false)
        addView(spinner, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        applyState(State.IDLE)
    }

    fun show(s: State) {
        if (state == s) return
        applyState(s)
    }

    private fun applyState(s: State) {
        val wasBusy = state.busy
        state = s
        val busy = s.busy
        if (!busy) {
            spinner.animate().cancel()
            spinner.visibility = INVISIBLE
        } else if (!wasBusy || spinner.visibility != VISIBLE) {
            spinner.animate().cancel()
            spinner.visibility = VISIBLE
            spinner.rotation = 0f
            spinner.animate().rotationBy(360f * 300).setDuration(360_000L)
                .setInterpolator(LinearInterpolator()).start()
        }
        contentDescription = when (s) {
            State.IDLE -> "山谷，点一下开始说话"
            State.LISTENING -> "正在录音，点一下结束"
            State.WORKING -> "识别中"
            State.POLISHING -> "整理中"
            State.CLOUD -> "转云端"
        }
        if (s == State.LISTENING) bars.fill(0f)
        wake()
    }

    /** 平滑出现；如果正在消失会立刻取消隐藏并回弹到完整大小。 */
    fun appearIn() {
        hidePending = false
        appearAnim?.cancel()
        if (appear >= 0.999f) return
        appearAnim = ValueAnimator.ofFloat(appear, 1f).apply {
            duration = 190
            interpolator = Ease.out
            addUpdateListener {
                appear = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    /** 平滑缩回并淡出，结束后回调以便移除窗口。 */
    fun disappear(onEnd: () -> Unit) {
        if (hidePending) return
        hidePending = true
        appearAnim?.cancel()
        appearAnim = ValueAnimator.ofFloat(appear, 0f).apply {
            duration = 130
            interpolator = Ease.out
            addUpdateListener {
                appear = it.animatedValue as Float
                invalidate()
            }
            addListener(object : AnimatorListenerAdapter() {
                override fun onAnimationEnd(animation: Animator) {
                    if (hidePending) {
                        hidePending = false
                        onEnd()
                    }
                }
            })
            start()
        }
    }

    /** 字写进去了：小球上打个勾。 */
    fun done() {
        ticking = true
        ValueAnimator.ofFloat(0f, 1f).apply {
            duration = 900
            startDelay = 120
            addUpdateListener {
                tick = it.animatedValue as Float
                if (tick >= 1f) {
                    tick = 0f
                    ticking = false
                }
                invalidate()
            }
            start()
        }
    }

    private fun wake() {
        removeCallbacks(goRest)
        animateRest(0f)
        if (state == State.IDLE) postDelayed(goRest, 2500)
        frameAt = 0L
        invalidate()
    }

    private fun animateRest(to: Float) {
        restAnim?.cancel()
        if (rest == to) return
        restAnim = ValueAnimator.ofFloat(rest, to).apply {
            duration = if (to > 0) 420 else 160
            interpolator = Ease.out
            addUpdateListener {
                rest = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    override fun onDetachedFromWindow() {
        hidePending = false
        removeCallbacks(goRest)
        removeCallbacks(longPressRunnable)
        restAnim?.cancel()
        appearAnim?.cancel()
        spinner.animate().cancel()
        super.onDetachedFromWindow()
    }

    // 贴边的地方也是系统“侧滑返回”的地盘，不声明的话拖动会被系统抢走。
    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        if (changed) systemGestureExclusionRects = listOf(Rect(0, 0, r - l, b - t))
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val dx = e.rawX - downX
        val dy = e.rawY - downY
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                wake()
                downX = e.rawX
                downY = e.rawY
                sentX = 0
                sentY = 0
                dragging = false
                longPressTriggered = false
                removeCallbacks(longPressRunnable)
                if (state == State.LISTENING || state.busy) {
                    postDelayed(longPressRunnable, 450L)
                }
            }
            MotionEvent.ACTION_MOVE -> if (dragging || hypot(dx, dy) > slop) {
                if (!dragging) removeCallbacks(longPressRunnable)
                dragging = true
                // 按总位移取整再减去已走的，小数不会越积越偏。
                val x = dx.roundToInt()
                val y = dy.roundToInt()
                on.dragBy(x - sentX, y - sentY)
                sentX = x
                sentY = y
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                removeCallbacks(longPressRunnable)
                val longPressed = longPressTriggered
                longPressTriggered = false
                val dragged = dragging
                dragging = false
                if (!longPressed) {
                    if (dragged) on.dragEnd() else if (e.actionMasked == MotionEvent.ACTION_UP) performClick()
                }
                wake()
            }
        }
        return true
    }

    override fun performClick(): Boolean {
        super.performClick()
        performHapticFeedback(HapticFeedbackConstants.CONFIRM)
        on.tap()
        return true
    }

    override fun onDraw(c: Canvas) {
        val now = System.nanoTime() / 1_000_000
        val dt = if (frameAt == 0L) 8f else (now - frameAt).coerceIn(1, 50).toFloat()
        frameAt = now
        val moving = step(dt, now / 1000.0)

        val r = BALL_R * d
        val alpha = (1f - 0.45f * rest) * appear
        val scale = (0.72f + 0.28f * appear) * (1f - 0.2f * rest)
        c.save()
        c.translate(width / 2f + rest * 10 * d * if (right) 1 else -1, height / 2f)
        c.scale(scale, scale)
        disc.alpha = (255 * alpha).toInt()
        rim.alpha = disc.alpha
        c.drawCircle(0f, 0f, r, disc)
        c.drawCircle(0f, 0f, r - d / 2, rim)

        val idle = if (ticking) 0f else 1f - maxOf(listen, work)
        if (idle > 0f) {
            val w = (r * 0.62f).toInt()
            val h = (w * 246f / 472f).toInt()
            mark.setBounds(-w, -h, w, h)
            mark.alpha = (255 * alpha * idle).toInt()
            mark.draw(c)
        }
        if (listen > 0f) drawBars(c, listen)
        if (work > 0f) {
            label.alpha = (255 * work).toInt()
            c.drawText(busyText, 0f, 4.3f * d, label)
        }
        if (tick > 0f && state == State.IDLE) {
            line.color = MINT
            line.strokeWidth = 2.6f * d
            line.alpha = (255 * ((1f - tick) * 4f).coerceAtMost(1f) * (1f - work)).toInt()
            drawCheck(c, 0f, 0f, 8 * d, Ease.out.getInterpolation((tick * 3f).coerceAtMost(1f)), line)
        }
        c.restore()
        if (moving) postInvalidateOnAnimation()
    }

    /** 往目标走一步，返回还要不要继续画。歇着的时候一帧都不画。 */
    private fun step(dt: Float, t: Double): Boolean {
        val listenTo = if (state == State.LISTENING) 1f else 0f
        val workTo = if (state.busy) 1f else 0f
        listen = toward(listen, listenTo, dt / 160f)
        work = toward(work, workTo, dt / 160f)
        if (listen > 0f) {
            val level = if (state == State.LISTENING) on.level() else 0f
            for (i in bars.indices) {
                val wobble = (0.72 + 0.28 * sin(t * (7.0 + i * 1.3) + i * 1.9)).toFloat()
                val to = level * SHAPE[i] * wobble
                // 起得快，落得慢，看着跟得上又不抖。
                bars[i] += (to - bars[i]) * (dt / if (to > bars[i]) 45f else 130f).coerceAtMost(1f)
            }
        }
        return state == State.LISTENING || listen != listenTo || work != workTo
    }

    private fun toward(v: Float, to: Float, by: Float) = if (abs(to - v) <= by) to else if (to > v) v + by else v - by

    private fun drawBars(c: Canvas, alpha: Float) {
        line.color = MINT
        line.alpha = (255 * alpha).toInt()
        line.strokeWidth = 3.4f * d
        for (i in bars.indices) {
            val x = (i - 2) * 6.4f * d
            val h = 0.05f * d + 10.5f * d * bars[i]
            c.drawLine(x, -h, x, h, line)
        }
    }

    companion object {
        const val BALL_R = 24f
        const val WINDOW = 60
        private const val INK = 0xFFF2F6F4.toInt()
        private const val MINT = 0xFF8FD3B3.toInt()
        private val SHAPE = floatArrayOf(0.5f, 0.82f, 1f, 0.82f, 0.5f)
    }
}
