package local.valley.voice

import android.content.Context
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sign

/**
 * 原生安卓 Material 3 材质容器与手势阻尼数学工具：
 * - 彻底移除全屏实时截屏模糊（BackdropBlur）与 AGSL 折射透镜（LiquidLens），根治拖动卡顿与重影；
 * - 深浅双主题全部采用不透明五阶 Tonal Surface（晨雾青谷 / 沉稳岩灰），依靠明度阶梯与极细分隔线拉开层次；
 * - 保留经过 196 组回归用例校验的纯几何/橡皮筋数学函数。
 */
object AlightGlass {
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
        return LensRect(
            x = cx - w / 2.0,
            y = thumbTop + thumbHeight / 2.0 - h / 2.0,
            w = w,
            h = h,
        )
    }

    fun rubberStretch(over: Double, maxStretch: Double): Double {
        if (over == 0.0 || maxStretch <= 0.0) return 0.0
        val reach = abs(over)
        return sign(over) * maxStretch * (1.0 - 1.0 / ((reach / maxStretch) * 0.55 + 1.0))
    }

    fun stretchLimit(trackWidth: Double): Double = min(14.0, trackWidth * 0.04)

    fun flickDeform(velocityDpMs: Double): Double =
        sign(velocityDpMs) * min(0.028, abs(velocityDpMs) * 0.010)

    fun squashY(scaleX: Float): Float = 1f - (scaleX - 1f) * 0.35f

    fun isDark(context: Context): Boolean =
        (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES

    /** 干净克制的 M3 不透明卡片底：无高光斜渐变、无暗色发光粗白边。 */
    fun cardDrawable(context: Context, radiusDp: Int = 18): GradientDrawable {
        val d = context.resources.displayMetrics.density
        return GradientDrawable().apply {
            cornerRadius = radiusDp * d
            setColor(context.getColor(R.color.card))
            setStroke((0.75f * d).roundToInt().coerceAtLeast(1), context.getColor(R.color.line))
        }
    }

    /** M3 Inset-Grouped 连续分组列表行背景：仅首尾圆角，中间行无缝衔接。 */
    fun groupedRowRipple(context: Context, isFirst: Boolean, isLast: Boolean, radiusDp: Int = 18): RippleDrawable {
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

    /** M3 Filled 主按钮（深色低饱和深松青 `#2F8566`，浅色青瓷绿 `#2C8A68`）。 */
    fun primaryPillDrawable(context: Context, radiusDp: Int = 20): GradientDrawable {
        val d = context.resources.displayMetrics.density
        return GradientDrawable().apply {
            cornerRadius = radiusDp * d
            setColor(context.getColor(R.color.accent))
        }
    }

    /** M3 Tonal 次要胶囊按钮。 */
    fun softPillDrawable(context: Context, radiusDp: Int = 20): GradientDrawable {
        val d = context.resources.displayMetrics.density
        return GradientDrawable().apply {
            cornerRadius = radiusDp * d
            setColor(context.getColor(R.color.surface_high))
            setStroke((0.75f * d).roundToInt().coerceAtLeast(1), context.getColor(R.color.line))
        }
    }
}
