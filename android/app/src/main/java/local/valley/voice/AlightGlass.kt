package local.valley.voice

import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ColorFilter
import android.graphics.LinearGradient
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RadialGradient
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sign

/** 原生轻量 Alight 材质与手势几何。所有表面均为单遍 Canvas 绘制，无离屏模糊。 */
object AlightGlass {
    const val CARD_RADIUS_DP = 22
    const val INSET_RADIUS_DP = 14
    const val SHEET_RADIUS_DP = 28
    const val PILL_RADIUS_DP = 999
    const val LIFT_PAD_X_DP = 5.0
    const val LIFT_PAD_Y_DP = 3.5

    data class LensRect(val x: Double, val y: Double, val w: Double, val h: Double)

    fun liftRect(
        thumbLeft: Double,
        thumbWidth: Double,
        thumbTop: Double,
        thumbHeight: Double,
        trackWidth: Double,
        pad: Double,
    ): LensRect {
        val row = thumbHeight + pad * 2.0
        val h = (row + LIFT_PAD_Y_DP * 2.0).roundToInt().toDouble()
        val cx = thumbLeft + thumbWidth / 2.0
        val room = 2.0 * min(cx, trackWidth - cx)
        val want = max(h, thumbWidth + LIFT_PAD_X_DP * 2.0)
        val w = max(thumbWidth, min(want, room)).roundToInt().toDouble()
        return LensRect(cx - w / 2.0, thumbTop + thumbHeight / 2.0 - h / 2.0, w, h)
    }

    fun rubberStretch(over: Double, maxStretch: Double): Double {
        if (over == 0.0 || maxStretch <= 0.0) return 0.0
        val reach = abs(over)
        return sign(over) * maxStretch * (1.0 - 1.0 / ((reach / maxStretch) * 0.55 + 1.0))
    }

    fun stretchLimit(trackWidth: Double): Double = min(14.0, trackWidth * 0.04)
    fun flickDeform(velocityDpMs: Double): Double = sign(velocityDpMs) * min(0.028, abs(velocityDpMs) * 0.010)
    fun squashY(scaleX: Float): Float = 1f - (scaleX - 1f) * 0.35f

    fun isDark(context: Context): Boolean =
        (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    fun cardDrawable(context: Context, radiusDp: Int = CARD_RADIUS_DP, heroTint: Boolean = false): Drawable =
        SurfaceDrawable(
            context = context,
            radiusDp = radiusDp,
            topColor = context.getColor(if (heroTint) R.color.hero_card_top else R.color.card_top),
            bottomColor = context.getColor(if (heroTint) R.color.hero_card_bottom else R.color.card_bottom),
            rimColor = context.getColor(R.color.card_rim),
            highlightStart = context.getColor(R.color.card_highlight_start),
            highlightEnd = context.getColor(R.color.card_highlight_end),
        )

    fun primaryPillDrawable(context: Context, radiusDp: Int = PILL_RADIUS_DP): Drawable = SurfaceDrawable(
        context, radiusDp,
        context.getColor(R.color.primary_top), context.getColor(R.color.primary_bottom),
        context.getColor(R.color.primary_stroke),
        context.getColor(R.color.primary_highlight_start), context.getColor(R.color.primary_highlight_end),
    )

    fun softPillDrawable(context: Context, radiusDp: Int = PILL_RADIUS_DP): Drawable = SurfaceDrawable(
        context, radiusDp,
        context.getColor(R.color.tonal_top), context.getColor(R.color.tonal_bottom),
        context.getColor(R.color.tonal_stroke),
        context.getColor(R.color.card_highlight_start), context.getColor(R.color.card_highlight_end),
    )

    fun canvasDrawable(context: Context): Drawable = CanvasBackdropDrawable(context)
    fun bottomScrimDrawable(context: Context): Drawable = BottomScrimDrawable(context)

    /** M3 Inset-Grouped 连续分组列表行背景：仅首尾圆角，中间行无缝衔接。 */
    fun groupedRowRipple(context: Context, isFirst: Boolean, isLast: Boolean, radiusDp: Int = CARD_RADIUS_DP): RippleDrawable {
        val r = radiusDp * context.resources.displayMetrics.density
        val tl = if (isFirst) r else 0f
        val tr = if (isFirst) r else 0f
        val br = if (isLast) r else 0f
        val bl = if (isLast) r else 0f
        val radii = floatArrayOf(tl, tl, tr, tr, br, br, bl, bl)
        val bg = GradientDrawable().apply {
            cornerRadii = radii
            setColor(context.getColor(R.color.card))
        }
        val mask = GradientDrawable().apply {
            cornerRadii = radii
            setColor(-1)
        }
        return RippleDrawable(ColorStateList.valueOf(context.getColor(R.color.outline)), bg, mask)
    }

    private class SurfaceDrawable(
        context: Context,
        private val radiusDp: Int,
        topColor: Int,
        bottomColor: Int,
        rimColor: Int,
        private val highlightStart: Int,
        private val highlightEnd: Int,
    ) : Drawable() {
        private val density = context.resources.displayMetrics.density
        private val rect = RectF()
        private val clipPath = Path()
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val rimPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = (0.75f * density).coerceAtLeast(1f)
            color = rimColor
        }
        private val highlightPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val topColor = topColor
        private val bottomColor = bottomColor

        override fun onBoundsChange(bounds: Rect) {
            rect.set(bounds)
            fillPaint.shader = LinearGradient(0f, rect.top, 0f, rect.bottom, topColor, bottomColor, Shader.TileMode.CLAMP)
            highlightPaint.shader = LinearGradient(rect.left, 0f, rect.right, 0f, highlightStart, highlightEnd, Shader.TileMode.CLAMP)
            clipPath.reset()
            clipPath.addRoundRect(rect, radius(bounds.height()), radius(bounds.height()), Path.Direction.CW)
        }

        override fun draw(canvas: Canvas) {
            val r = radius(bounds.height())
            canvas.drawRoundRect(rect, r, r, fillPaint)
            if (highlightStart != Color.TRANSPARENT || highlightEnd != Color.TRANSPARENT) {
                val save = canvas.save()
                canvas.clipPath(clipPath)
                canvas.drawRect(rect.left, rect.top, rect.right, rect.top + 1f, highlightPaint)
                canvas.restoreToCount(save)
            }
            val inset = rimPaint.strokeWidth / 2f
            val rim = RectF(rect.left + inset, rect.top + inset, rect.right - inset, rect.bottom - inset)
            canvas.drawRoundRect(rim, (r - inset).coerceAtLeast(0f), (r - inset).coerceAtLeast(0f), rimPaint)
        }

        private fun radius(height: Int): Float = if (radiusDp >= PILL_RADIUS_DP) height / 2f else radiusDp * density

        override fun getOutline(outline: Outline) {
            outline.setRoundRect(bounds.left, bounds.top, bounds.right, bounds.bottom, radius(bounds.height()))
        }

        override fun setAlpha(alpha: Int) {
            fillPaint.alpha = alpha
            rimPaint.alpha = alpha
            highlightPaint.alpha = alpha
        }

        override fun setColorFilter(colorFilter: ColorFilter?) {
            fillPaint.colorFilter = colorFilter
            rimPaint.colorFilter = colorFilter
            highlightPaint.colorFilter = colorFilter
        }

        override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
    }

    private class CanvasBackdropDrawable(context: Context) : Drawable() {
        private val density = context.resources.displayMetrics.density
        private val canvasColor = context.getColor(R.color.canvas)
        private val glowColor = context.getColor(R.color.canvas_glow)
        private val basePaint = Paint().apply { color = canvasColor }
        private val glowPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        override fun onBoundsChange(bounds: Rect) {
            val radius = max(bounds.width() * 0.72f, 220f * density)
            glowPaint.shader = RadialGradient(
                bounds.exactCenterX(), bounds.top.toFloat(), radius,
                glowColor, withAlpha(glowColor, 0f), Shader.TileMode.CLAMP,
            )
        }
        override fun draw(canvas: Canvas) {
            canvas.drawRect(bounds, basePaint)
            val save = canvas.save()
            canvas.clipRect(bounds.left.toFloat(), bounds.top.toFloat(), bounds.right.toFloat(), bounds.top + 220f * density)
            canvas.drawRect(bounds, glowPaint)
            canvas.restoreToCount(save)
        }
        override fun setAlpha(alpha: Int) { basePaint.alpha = alpha; glowPaint.alpha = alpha }
        override fun setColorFilter(colorFilter: ColorFilter?) { basePaint.colorFilter = colorFilter; glowPaint.colorFilter = colorFilter }
        override fun getOpacity(): Int = PixelFormat.OPAQUE
    }

    private class BottomScrimDrawable(context: Context) : Drawable() {
        private val canvasColor = context.getColor(R.color.canvas)
        private val paint = Paint()
        override fun onBoundsChange(bounds: Rect) {
            paint.shader = LinearGradient(
                0f, bounds.top.toFloat(), 0f, bounds.bottom.toFloat(),
                intArrayOf(withAlpha(canvasColor, 0f), withAlpha(canvasColor, 0.78f), withAlpha(canvasColor, 0.98f), withAlpha(canvasColor, 0.98f)),
                floatArrayOf(0f, 0.55f, 0.82f, 1f), Shader.TileMode.CLAMP,
            )
        }
        override fun draw(canvas: Canvas) = canvas.drawRect(bounds, paint)
        override fun setAlpha(alpha: Int) { paint.alpha = alpha }
        override fun setColorFilter(colorFilter: ColorFilter?) { paint.colorFilter = colorFilter }
        override fun getOpacity(): Int = PixelFormat.TRANSLUCENT
    }

    private fun withAlpha(color: Int, alpha: Float): Int = Color.argb(
        (alpha.coerceIn(0f, 1f) * 255).roundToInt(), Color.red(color), Color.green(color), Color.blue(color),
    )
}
