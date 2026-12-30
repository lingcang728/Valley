package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.view.Gravity
import android.view.MotionEvent
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.LinearLayout
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px
import kotlin.math.hypot

/** 调大小：键盘照常露着，拖四边和中间的手柄，边拖边变。 */
@SuppressLint("ViewConstructor")
class SizeOverlay(context: Context, private val prefs: ImePrefs, private val rowDp: Int, private val changed: () -> Unit, done: () -> Unit) : FrameLayout(context) {
    private enum class Grip { TOP, BOTTOM, LEFT, RIGHT, MOVE }

    private val scrim = Paint().apply { color = context.getColor(R.color.sheet_scrim) }
    private val ball = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = context.getColor(R.color.glass_go_top) }
    private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.getColor(R.color.primary_ink)
        style = Paint.Style.STROKE
        strokeWidth = context.px(2).toFloat()
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private var grip: Grip? = null
    private var x0 = 0f
    private var y0 = 0f
    private var start = IntArray(4)

    init {
        setWillNotDraw(false)
        addView(LinearLayout(context).apply {
            addView(Parts.button(context, "重置", radiusDp = 21) {
                prefs.height = 100
                prefs.left = 0
                prefs.right = 0
                prefs.lift = 0
                changed()
            }.apply { background = UiKit.shape(context, R.color.surface_high, 21) }, LinearLayout.LayoutParams(context.px(92), context.px(42)).apply { marginEnd = context.px(14) })
            addView(Parts.button(context, "完成", Key.Tone.PRIMARY, 21) { done() }, LinearLayout.LayoutParams(context.px(92), context.px(42)))
        }, LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM).apply { bottomMargin = context.px(68) })
    }

    private fun at(g: Grip): Pair<Float, Float> {
        val l = context.px(prefs.left).toFloat()
        val r = width - context.px(prefs.right).toFloat()
        val b = height - context.px(prefs.lift).toFloat()
        val e = context.px(28)
        val my = b * 0.46f
        return when (g) {
            Grip.TOP -> (l + r) / 2 to e.toFloat()
            Grip.BOTTOM -> (l + r) / 2 to b - e
            Grip.LEFT -> l + e to my
            Grip.RIGHT -> r - e to my
            Grip.MOVE -> (l + r) / 2 to my
        }
    }

    override fun onDraw(c: Canvas) {
        val round = context.px(Glass.CORNER).toFloat()
        c.drawRoundRect(0f, 0f, width.toFloat(), height + round, round, round, scrim)
        for (g in Grip.entries) {
            val (x, y) = at(g)
            val r = context.px(if (g == Grip.MOVE) 25 else if (g == grip) 20 else 17).toFloat()
            c.drawCircle(x, y, r, ball)
            if (g != Grip.LEFT && g != Grip.RIGHT) for (s in intArrayOf(-1, 1)) tip(c, x, y, 0f, s * r * 0.55f)
            if (g != Grip.TOP && g != Grip.BOTTOM) for (s in intArrayOf(-1, 1)) tip(c, x, y, s * r * 0.55f, 0f)
        }
    }

    /** 一个小箭头尖。 */
    private fun tip(c: Canvas, x: Float, y: Float, dx: Float, dy: Float) {
        val a = context.px(4)
        val px = x + dx
        val py = y + dy
        if (dx == 0f) {
            val back = if (dy > 0) -a else a
            c.drawLine(px, py, px - a, py + back, line)
            c.drawLine(px, py, px + a, py + back, line)
        } else {
            val back = if (dx > 0) -a else a
            c.drawLine(px, py, px + back, py - a, line)
            c.drawLine(px, py, px + back, py + a, line)
        }
    }

    // 键盘从底边长高，拖上沿时视图自己也在动，所以一律按屏幕坐标算。
    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                grip = Grip.entries.minBy { at(it).let { (x, y) -> hypot(e.x - x, e.y - y) } }.takeIf { at(it).let { (x, y) -> hypot(e.x - x, e.y - y) } < context.px(44) }
                x0 = e.rawX
                y0 = e.rawY
                start = intArrayOf(prefs.height, prefs.left, prefs.right, prefs.lift)
                if (grip != null) Feel.function(this)
            }
            MotionEvent.ACTION_MOVE -> drag((e.rawX - x0) / resources.displayMetrics.density, (e.rawY - y0) / resources.displayMetrics.density)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> grip = null
        }
        invalidate()
        return true
    }

    private fun step(v: Float, by: Int) = Math.round(v / by) * by

    private fun drag(dx: Float, dy: Float) {
        val before = listOf(prefs.height, prefs.left, prefs.right, prefs.lift)
        when (grip ?: return) {
            Grip.TOP -> prefs.height = step(start[0] - dy * 100 / (rowDp * KeyPad.ROWS), 3)
            Grip.BOTTOM -> prefs.lift = step(start[3] - dy, 4)
            Grip.LEFT -> prefs.left = step(start[1] + dx, 4)
            Grip.RIGHT -> prefs.right = step(start[2] - dx, 4)
            Grip.MOVE -> {
                // 整块挪：左边让出多少，右边就收回多少，键盘宽度不变。
                val d = step(dx, 4).coerceIn(-start[1], start[2])
                prefs.left = start[1] + d
                prefs.right = start[2] - d
                prefs.lift = step(start[3] - dy, 4)
            }
        }
        if (before == listOf(prefs.height, prefs.left, prefs.right, prefs.lift)) return
        Feel.step(this)
        changed()
    }
}
