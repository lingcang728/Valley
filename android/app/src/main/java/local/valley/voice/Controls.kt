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
import kotlin.math.ceil
import kotlin.math.max

/** 多段切换器，能点也能按住滑过去；按字宽自适应，兼容大字体与 2～4 段。 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class Segment(
    context: Context,
    private val labels: List<String>,
    private var index: Int,
    private val compact: Boolean = false,
    private val pick: (Int) -> Unit,
) : View(context) {
    private val d = resources.displayMetrics.density
    private var at = index.toFloat()
    private var anim: ValueAnimator? = null
    private val track = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = context.getColor(R.color.inset) }
    private val thumb = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.getColor(R.color.thumb)
        setShadowLayer(3 * d, 0f, d, 0x22000000)
    }
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = (if (compact) 13.5f else 15f) * resources.displayMetrics.scaledDensity
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    init {
        describe()
    }

    fun setSelectedIndex(newIndex: Int) {
        val clamped = newIndex.coerceIn(0, (labels.size - 1).coerceAtLeast(0))
        if (clamped == index) return
        index = clamped
        at = clamped.toFloat()
        anim?.cancel()
        describe()
        invalidate()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val minCell = (if (compact) 48f else 64f) * d
        val maxText = labels.maxOfOrNull { text.measureText(it) } ?: 0f
        val padX = (if (compact) 18f else 24f) * d
        val cellW = max(minCell, maxText + padX)
        val desiredW = ceil(cellW * labels.size + 6 * d).toInt()
        val fontH = text.fontMetrics.let { it.bottom - it.top }
        val desiredH = max(ceil((if (compact) 36f else 40f) * d).toInt(), ceil(fontH + 16 * d).toInt())
        val w = resolveSize(desiredW, widthMeasureSpec)
        val h = resolveSize(desiredH, heightMeasureSpec)
        setMeasuredDimension(w, h)
    }

    override fun onDraw(c: Canvas) {
        val h = height.toFloat()
        val pad = 3 * d
        c.drawRoundRect(0f, 0f, width.toFloat(), h, h / 2, h / 2, track)
        val cell = (width - pad * 2) / labels.size.coerceAtLeast(1)
        val x = pad + at * cell
        c.drawRoundRect(x, pad, x + cell, h - pad, (h - pad * 2) / 2, (h - pad * 2) / 2, thumb)
        val fm = text.fontMetrics
        val baseline = h / 2f - (fm.ascent + fm.descent) / 2f
        labels.forEachIndexed { i, s ->
            val near = 1f - kotlin.math.abs(at - i).coerceAtMost(1f)
            text.color = mix(context.getColor(R.color.muted), context.getColor(R.color.ink), near)
            c.drawText(s, pad + cell * (i + 0.5f), baseline, text)
        }
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val pad = 3 * d
        val cell = ((width - pad * 2) / labels.size.coerceAtLeast(1)).coerceAtLeast(1f)
        val i = ((e.x - pad) / cell).toInt().coerceIn(0, labels.size - 1)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> parent?.requestDisallowInterceptTouchEvent(true)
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
            duration = 220
            interpolator = Ease.out
            addUpdateListener {
                at = it.animatedValue as Float
                invalidate()
            }
            start()
        }
    }

    private fun describe() {
        contentDescription = labels.getOrElse(index) { "" }
    }
}

@SuppressLint("ViewConstructor")
class Toggle(
    context: Context,
    private var on: Boolean,
    private val label: String,
    private val flip: (Boolean) -> Unit,
) : View(context) {
    private val d = resources.displayMetrics.density
    private var at = if (on) 1f else 0f
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        contentDescription = label
        setOnClickListener {
            on = !on
            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            flip(on)
            animateTo(if (on) 1f else 0f)
        }
    }

    fun setChecked(checked: Boolean) {
        if (on == checked) return
        on = checked
        at = if (on) 1f else 0f
        invalidate()
    }

    private fun animateTo(target: Float) {
        ValueAnimator.ofFloat(at, target).apply {
            duration = 220
            interpolator = Ease.out
            addUpdateListener { a ->
                at = a.animatedValue as Float
                invalidate()
            }
            start()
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
