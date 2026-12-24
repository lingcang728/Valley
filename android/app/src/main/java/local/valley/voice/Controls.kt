package local.valley.voice

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.os.SystemClock
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.LinearLayout
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min

/**
 * 与桌面 Alight `SegmentTrack` 手势与数学完全对齐的多段轨道控件：
 * - 选中值 `index` 与滑块实时位置 `(thumbLeftDp, thumbWidthDp)` 分离；
 * - 按下立即接管未结束动画，从当前可见位置继续；
 * - 明确横向拖动才拦父级滚动，纵向交给列表；
 * - 拖动经过中间项绝不触发 `pick`，只在松手时最多触发一次；系统取消不提交。
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
open class Segment(
    context: Context,
    private val labels: List<String>,
    private var index: Int,
    private val compact: Boolean = false,
    private val pick: (Int) -> Unit,
) : View(context) {
    protected val d = resources.displayMetrics.density
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()

    protected open val padDp: Float get() = 3f
    protected open val glassStyle: Boolean get() = false

    private var stops: List<SegmentStops.Stop> = emptyList()
    protected var thumbLeftDp = 0f
    protected var thumbWidthDp = 0f
    private var anim: ValueAnimator? = null

    private var downX = 0f
    private var downY = 0f
    private var dragOffsetDp = 0f
    private var dragging = false
    private var verticalYielded = false
    private var lastMoveX = 0f
    private var lastMoveTime = 0L
    private var velocityDpMs = 0.0

    private val trackPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = d
    }
    private val thumbPaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = (if (compact) 13.5f else 15f) * resources.displayMetrics.scaledDensity
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }
    private val rect = RectF()

    init {
        setLayerType(LAYER_TYPE_SOFTWARE, null)
        refreshColors()
        describe()
    }

    protected open fun refreshColors() {
        if (glassStyle) {
            trackPaint.color = context.getColor(R.color.dock_bg)
            trackPaint.setShadowLayer(12 * d, 0f, 4 * d, context.getColor(R.color.dock_shadow))
            strokePaint.color = context.getColor(R.color.dock_stroke)
            thumbPaint.color = context.getColor(R.color.dock_thumb)
            thumbPaint.setShadowLayer(4 * d, 0f, d, context.getColor(R.color.dock_shadow))
        } else {
            trackPaint.color = context.getColor(R.color.inset)
            trackPaint.clearShadowLayer()
            thumbPaint.color = context.getColor(R.color.thumb)
            thumbPaint.setShadowLayer(3 * d, 0f, d, 0x22000000)
        }
    }

    fun selectedIndex(): Int = index

    fun setSelectedIndex(newIndex: Int, animate: Boolean = false) {
        val clamped = newIndex.coerceIn(0, (labels.size - 1).coerceAtLeast(0))
        val changed = clamped != index
        index = clamped
        describe()
        if (stops.isNotEmpty()) {
            val target = stops[clamped]
            if (animate && changed) {
                animateThumbTo(target.left.toFloat(), target.width.toFloat())
            } else {
                anim?.cancel()
                thumbLeftDp = target.left.toFloat()
                thumbWidthDp = target.width.toFloat()
                invalidate()
            }
        } else {
            invalidate()
        }
    }

    protected open fun computeStops(innerWidthDp: Float): List<SegmentStops.Stop> {
        val n = labels.size.coerceAtLeast(1)
        val cell = innerWidthDp.toDouble() / n
        return SegmentStops.fromWidths(DoubleArray(n) { cell })
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val minCell = (if (compact) 46f else 64f) * d
        val maxText = labels.maxOfOrNull { textPaint.measureText(it) } ?: 0f
        val padX = (if (compact) 16f else 24f) * d
        val cellW = max(minCell, maxText + padX)
        val desiredW = ceil(cellW * labels.size + padDp * 2f * d).toInt()
        val fontH = textPaint.fontMetrics.let { it.bottom - it.top }
        val desiredH = max(ceil((if (compact) 36f else 40f) * d).toInt(), ceil(fontH + 16 * d).toInt())
        setMeasuredDimension(resolveSize(desiredW, widthMeasureSpec), resolveSize(desiredH, heightMeasureSpec))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        val innerDp = max(1f, w / d - padDp * 2f)
        stops = computeStops(innerDp)
        if (stops.isNotEmpty()) {
            val cur = stops[index.coerceIn(0, stops.lastIndex)]
            anim?.cancel()
            thumbLeftDp = cur.left.toFloat()
            thumbWidthDp = cur.width.toFloat()
        }
    }

    override fun onDraw(c: Canvas) {
        if (stops.isEmpty()) return
        val w = width.toFloat()
        val h = height.toFloat()
        val padPx = padDp * d
        val r = h / 2f
        val insetShadow = if (glassStyle) 2 * d else 0f
        rect.set(insetShadow, insetShadow, w - insetShadow, h - insetShadow)
        c.drawRoundRect(rect, r, r, trackPaint)
        if (glassStyle) {
            c.drawRoundRect(rect, r, r, strokePaint)
        }

        val tx = padPx + thumbLeftDp * d
        val tw = thumbWidthDp * d
        val tr = (h - padPx * 2f) / 2f
        rect.set(tx, padPx, tx + tw, h - padPx)
        c.drawRoundRect(rect, tr, tr, thumbPaint)

        drawItems(c, padPx, h)
    }

    protected open fun drawItems(c: Canvas, padPx: Float, h: Float) {
        val fm = textPaint.fontMetrics
        val baseline = h / 2f - (fm.ascent + fm.descent) / 2f
        val thumbCenterDp = thumbLeftDp + thumbWidthDp / 2f
        val activeInk = context.getColor(if (glassStyle) R.color.accent_ink_soft else R.color.ink)
        val mutedInk = context.getColor(R.color.muted)
        stops.forEachIndexed { i, s ->
            val dist = abs(thumbCenterDp - s.center.toFloat())
            val near = (1f - dist / max(1f, s.width.toFloat())).coerceIn(0f, 1f)
            textPaint.color = mix(mutedInk, activeInk, near)
            c.drawText(labels[i], padPx + s.center.toFloat() * d, baseline, textPaint)
        }
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (stops.isEmpty()) return false
        val padPx = padDp * d
        val now = SystemClock.uptimeMillis()
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                // 立即接管尚未结束的动画，从当前可见位置继续。
                anim?.cancel()
                downX = e.x
                downY = e.y
                lastMoveX = e.x
                lastMoveTime = now
                velocityDpMs = 0.0
                dragging = false
                verticalYielded = false
                val pointerDp = (e.x - padPx) / d
                val thumbCenterDp = thumbLeftDp + thumbWidthDp / 2f
                // 若按在滑块上，保留指针相对滑块中心的偏移；否则直接把滑块拉向手指。
                dragOffsetDp = if (pointerDp in thumbLeftDp..(thumbLeftDp + thumbWidthDp)) {
                    thumbCenterDp - pointerDp
                } else {
                    0f
                }
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (verticalYielded) return false
                val dx = e.x - downX
                val dy = e.y - downY
                if (!dragging) {
                    if (abs(dy) > touchSlop && abs(dy) > abs(dx)) {
                        verticalYielded = true
                        parent?.requestDisallowInterceptTouchEvent(false)
                        return false
                    }
                    if (abs(dx) > touchSlop) {
                        dragging = true
                        parent?.requestDisallowInterceptTouchEvent(true)
                    } else {
                        return true
                    }
                }
                val dt = (now - lastMoveTime).coerceAtLeast(1L)
                val instVel = ((e.x - lastMoveX) / d).toDouble() / dt.toDouble()
                velocityDpMs = velocityDpMs * 0.45 + instVel * 0.55
                lastMoveX = e.x
                lastMoveTime = now

                val centerDp = ((e.x - padPx) / d + dragOffsetDp).toDouble()
                val thumb = SegmentStops.dragThumb(stops, centerDp, velocityDpMs)
                thumbLeftDp = thumb.left.toFloat()
                thumbWidthDp = thumb.width.toFloat()
                invalidate()
                return true
            }
            MotionEvent.ACTION_UP -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                val targetStop = if (dragging) {
                    val releaseVel = if (now - lastMoveTime > SegmentStops.VELOCITY_STALE_MS) 0.0 else velocityDpMs
                    val centerDp = ((e.x - padPx) / d + dragOffsetDp).toDouble()
                    SegmentStops.snapStop(stops, centerDp, releaseVel)
                } else {
                    val pointerDp = ((e.x - padPx) / d).toDouble()
                    SegmentStops.snapStop(stops, pointerDp, 0.0)
                }
                dragging = false
                commitStop(targetStop)
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                dragging = false
                val cur = stops[index.coerceIn(0, stops.lastIndex)]
                animateThumbTo(cur.left.toFloat(), cur.width.toFloat())
                return true
            }
        }
        return super.onTouchEvent(e)
    }

    private fun commitStop(target: SegmentStops.Stop) {
        val changed = target.index != index
        index = target.index
        describe()
        animateThumbTo(target.left.toFloat(), target.width.toFloat())
        if (changed) {
            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            pick(target.index)
        }
    }

    private fun animateThumbTo(targetLeft: Float, targetWidth: Float) {
        anim?.cancel()
        val startLeft = thumbLeftDp
        val startWidth = thumbWidthDp
        if (abs(startLeft - targetLeft) < 0.1f && abs(startWidth - targetWidth) < 0.1f) {
            thumbLeftDp = targetLeft
            thumbWidthDp = targetWidth
            invalidate()
            return
        }
        anim = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = 210
            interpolator = Ease.out
            addUpdateListener { a ->
                val t = a.animatedValue as Float
                thumbLeftDp = startLeft + (targetLeft - startLeft) * t
                thumbWidthDp = startWidth + (targetWidth - startWidth) * t
                invalidate()
            }
            start()
        }
    }

    private fun describe() {
        contentDescription = labels.getOrElse(index) { "" }
    }
}

/**
 * 悬浮玻璃底栏（64 dp 高，四项等宽，图文同轨，复用 [Segment] 同一套 Alight 拖动物理）。
 */
@SuppressLint("ViewConstructor")
class GlassDock(
    context: Context,
    private val titles: List<String>,
    initialIndex: Int,
    onSelect: (Int) -> Unit,
) : Segment(context, titles, initialIndex, compact = false, pick = onSelect) {
    override val padDp: Float get() = 5f
    override val glassStyle: Boolean get() = true

    private val iconPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = 1.9f * d
    }
    private val labelPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textSize = 12f * resources.displayMetrics.scaledDensity
        textAlign = Paint.Align.CENTER
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }
    private val iconRect = RectF()

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val h = ceil(64f * d).toInt()
        setMeasuredDimension(w, resolveSize(h, heightMeasureSpec))
    }

    override fun drawItems(c: Canvas, padPx: Float, h: Float) {
        val thumbCenterDp = thumbLeftDp + thumbWidthDp / 2f
        val activeInk = context.getColor(R.color.accent_ink_soft)
        val mutedInk = context.getColor(R.color.muted)
        val n = titles.size.coerceAtLeast(1)
        val cellDp = max(1f, (width / d - padDp * 2f) / n)

        val iconSize = 21f * d
        val iconTop = h * 0.20f
        val fm = labelPaint.fontMetrics
        val labelY = h * 0.77f - (fm.ascent + fm.descent) / 2f

        for (i in titles.indices) {
            val centerDp = cellDp * (i + 0.5f)
            val dist = abs(thumbCenterDp - centerDp)
            val near = (1f - dist / cellDp).coerceIn(0f, 1f)
            val col = mix(mutedInk, activeInk, near)
            val cx = padPx + centerDp * d
            drawNavIcon(c, i, cx - iconSize / 2f, iconTop, iconSize, col)
            labelPaint.color = col
            c.drawText(titles[i], cx, labelY, labelPaint)
        }
    }

    private fun drawNavIcon(c: Canvas, kind: Int, ox: Float, oy: Float, s: Float, color: Int) {
        iconPaint.color = color
        iconPaint.style = Paint.Style.STROKE
        when (kind) {
            0 -> {
                c.drawLine(ox + s * 0.22f, oy + s * 0.78f, ox + s * 0.22f, oy + s * 0.48f, iconPaint)
                c.drawLine(ox + s * 0.50f, oy + s * 0.78f, ox + s * 0.50f, oy + s * 0.22f, iconPaint)
                c.drawLine(ox + s * 0.78f, oy + s * 0.78f, ox + s * 0.78f, oy + s * 0.36f, iconPaint)
            }
            1 -> {
                c.drawCircle(ox + s * 0.50f, oy + s * 0.50f, s * 0.36f, iconPaint)
                c.drawLine(ox + s * 0.50f, oy + s * 0.50f, ox + s * 0.50f, oy + s * 0.30f, iconPaint)
                c.drawLine(ox + s * 0.50f, oy + s * 0.50f, ox + s * 0.66f, oy + s * 0.58f, iconPaint)
            }
            2 -> {
                iconRect.set(ox + s * 0.20f, oy + s * 0.16f, ox + s * 0.80f, oy + s * 0.84f)
                c.drawRoundRect(iconRect, 2.5f * d, 2.5f * d, iconPaint)
                c.drawLine(ox + s * 0.34f, oy + s * 0.38f, ox + s * 0.66f, oy + s * 0.38f, iconPaint)
                c.drawLine(ox + s * 0.34f, oy + s * 0.54f, ox + s * 0.60f, oy + s * 0.54f, iconPaint)
                c.drawLine(ox + s * 0.34f, oy + s * 0.70f, ox + s * 0.52f, oy + s * 0.70f, iconPaint)
            }
            else -> {
                c.drawLine(ox + s * 0.16f, oy + s * 0.28f, ox + s * 0.84f, oy + s * 0.28f, iconPaint)
                c.drawLine(ox + s * 0.16f, oy + s * 0.52f, ox + s * 0.84f, oy + s * 0.52f, iconPaint)
                c.drawLine(ox + s * 0.16f, oy + s * 0.76f, ox + s * 0.84f, oy + s * 0.76f, iconPaint)
                iconPaint.style = Paint.Style.FILL
                c.drawCircle(ox + s * 0.36f, oy + s * 0.28f, 2.4f * d, iconPaint)
                c.drawCircle(ox + s * 0.66f, oy + s * 0.52f, 2.4f * d, iconPaint)
                c.drawCircle(ox + s * 0.42f, oy + s * 0.76f, 2.4f * d, iconPaint)
                iconPaint.style = Paint.Style.STROKE
            }
        }
    }
}

/**
 * 可点按也可横向拖动的开关（Alight `GlassSwitch` 对齐）：
 * - 拖动过半（`>= 0.5`）松手才切换，未过半弹回；
 * - `ACTION_CANCEL` 弹回原值且绝不触发 `flip`；
 * - 拖动结束后不会重复触发一次点击。
 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
class Toggle(
    context: Context,
    private var on: Boolean,
    private val label: String,
    private val flip: (Boolean) -> Unit,
) : View(context) {
    private val d = resources.displayMetrics.density
    private val slop = ViewConfiguration.get(context).scaledTouchSlop.toFloat()
    private var at = if (on) 1f else 0f
    private var anim: ValueAnimator? = null
    private var downX = 0f
    private var downY = 0f
    private var startAt = 0f
    private var dragging = false
    private var verticalYielded = false
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

    init {
        contentDescription = label
        isClickable = true
        isFocusable = true
    }

    fun isChecked(): Boolean = on

    fun toggleFromRow() {
        commit(!on)
    }

    fun setChecked(checked: Boolean) {
        if (on == checked) return
        on = checked
        anim?.cancel()
        at = if (on) 1f else 0f
        invalidate()
    }

    override fun performClick(): Boolean {
        super.performClick()
        commit(!on)
        return true
    }

    override fun onTouchEvent(e: MotionEvent): Boolean {
        val travel = max(1f, width - 30f * d)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                anim?.cancel()
                downX = e.x
                downY = e.y
                startAt = at
                dragging = false
                verticalYielded = false
                return true
            }
            MotionEvent.ACTION_MOVE -> {
                if (verticalYielded) return false
                val dx = e.x - downX
                val dy = e.y - downY
                if (!dragging) {
                    if (abs(dy) > slop && abs(dy) > abs(dx)) {
                        verticalYielded = true
                        parent?.requestDisallowInterceptTouchEvent(false)
                        return false
                    }
                    if (abs(dx) > slop * 0.7f) {
                        dragging = true
                        parent?.requestDisallowInterceptTouchEvent(true)
                    } else {
                        return true
                    }
                }
                at = (startAt + dx / travel).coerceIn(0f, 1f)
                invalidate()
                return true
            }
            MotionEvent.ACTION_UP -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                val target = if (dragging) at >= 0.5f else !on
                dragging = false
                commit(target)
                return true
            }
            MotionEvent.ACTION_CANCEL -> {
                parent?.requestDisallowInterceptTouchEvent(false)
                dragging = false
                animateTo(if (on) 1f else 0f)
                return true
            }
        }
        return super.onTouchEvent(e)
    }

    private fun commit(next: Boolean) {
        val changed = next != on
        on = next
        animateTo(if (on) 1f else 0f)
        if (changed) {
            performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            flip(on)
        }
    }

    private fun animateTo(target: Float) {
        anim?.cancel()
        anim = ValueAnimator.ofFloat(at, target).apply {
            duration = 200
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
        val radius = (if (dragging) 11.5f else 10f + 2f * at) * d
        c.drawCircle(r + at * (width - 2 * r), cy, radius, paint)
    }
}

/**
 * 整行标签可点的开关行（Alight `SwitchRow` 对齐）：
 * - 点击文字区域直接切换开关；
 * - 可选问号按钮独立响应，不误触发开关。
 */
fun switchRow(
    context: Context,
    title: String,
    checked: Boolean,
    help: (() -> Unit)? = null,
    onChange: (Boolean) -> Unit,
): Pair<LinearLayout, Toggle> {
    val toggle = Toggle(context, checked, title, onChange)
    val row = UiKit.row(context).apply {
        minimumHeight = context.px(54)
        setPadding(context.px(16), context.px(8), context.px(14), context.px(8))
        background = UiKit.ripple(context)
        val lbl = UiKit.label(context, title, UiKit.FS_BODY, R.color.ink)
        addView(lbl, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = context.px(6) })
        if (help != null) {
            val helpBtn = UiKit.label(context, "?", UiKit.FS_META, R.color.muted, bold = true).apply {
                contentDescription = "${title}说明"
                gravity = Gravity.CENTER
                minWidth = context.px(32)
                minHeight = context.px(32)
                background = UiKit.ripple(context, R.color.inset, radiusDp = 16)
                setOnClickListener { help() }
            }
            addView(helpBtn, LinearLayout.LayoutParams(context.px(32), context.px(32)).apply {
                marginEnd = context.px(10)
            })
        }
        addView(toggle)
        setOnClickListener { toggle.toggleFromRow() }
    }
    return row to toggle
}
