package local.valley.voice

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo

/** 两段切换器，能点也能按住滑过去。 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class Segment(context: Context, private val labels: List<String>, private var index: Int, private val pick: (Int) -> Unit) : View(context) {
    private val d = resources.displayMetrics.density
    private var at = index.toFloat()
    private var anim: ValueAnimator? = null
    private val track = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = context.getColor(R.color.inset) }
    private val thumb = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.getColor(R.color.thumb)
        setShadowLayer(3 * d, 0f, d, 0x26000000)
    }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 15 * resources.displayMetrics.scaledDensity
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    init {
        describe()
    }

    override fun onMeasure(w: Int, h: Int) = setMeasuredDimension((68 * d * labels.size + 6 * d).toInt(), (40 * d).toInt())

    override fun onDraw(c: Canvas) {
        val h = height.toFloat()
        c.drawRoundRect(0f, 0f, width.toFloat(), h, h / 2, h / 2, track)
        val cell = (width - 6 * d) / labels.size
        val x = 3 * d + at * cell
        c.drawRoundRect(x, 3 * d, x + cell, h - 3 * d, h / 2, h / 2, thumb)
        labels.forEachIndexed { i, s ->
            val near = 1f - kotlin.math.abs(at - i).coerceAtMost(1f)
            text.color = mix(context.getColor(R.color.muted), context.getColor(R.color.ink), near)
            c.drawText(s, 3 * d + cell * (i + 0.5f), h / 2 + text.textSize * 0.36f, text)
        }
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val cell = (width - 6 * d) / labels.size
        val i = ((e.x - 3 * d) / cell).toInt().coerceIn(0, labels.size - 1)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> parent.requestDisallowInterceptTouchEvent(true)
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP -> select(i)
        }
        return true
    }

    private fun select(i: Int) {
        if (i == index) return
        index = i
        performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        describe()
        pick(i)
        anim?.cancel()
        anim = ValueAnimator.ofFloat(at, i.toFloat()).apply {
            duration = 240
            interpolator = Ease.out
            addUpdateListener {
                at = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    private fun describe() {
        contentDescription = labels[index]
    }
}

@SuppressLint("ViewConstructor")
class Toggle(context: Context, private var on: Boolean, private val label: String, private val flip: (Boolean) -> Unit) : View(context) {
    private val d = resources.displayMetrics.density
    private var at = if (on) 1f else 0f
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        contentDescription = label
        setOnClickListener {
            on = !on
            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            flip(on)
            ValueAnimator.ofFloat(at, if (on) 1f else 0f).apply {
                duration = 220
                interpolator = Ease.out
                addUpdateListener { a ->
                    at = a.animatedValue as Float
                    invalidate()
                }
                start()
            }
        }
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = "android.widget.Switch"
        info.isCheckable = true
        info.isChecked = on
    }

    override fun onMeasure(w: Int, h: Int) = setMeasuredDimension((52 * d).toInt(), (44 * d).toInt())

    override fun onDraw(c: Canvas) {
        val r = 15 * d
        val cy = height / 2f
        paint.color = mix(context.getColor(R.color.inset), context.getColor(R.color.accent), at)
        c.drawRoundRect(0f, cy - r, width.toFloat(), cy + r, r, r, paint)
        paint.color = mix(context.getColor(R.color.muted), 0xFFFFFFFF.toInt(), at)
        c.drawCircle(r + at * (width - 2 * r), cy, (10 + 2 * at) * d, paint)
    }
}
