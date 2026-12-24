package local.valley.voice

import android.animation.ArgbEvaluator
import android.graphics.Canvas
import android.graphics.Paint
import android.view.animation.PathInterpolator

object Ease {
    val out = PathInterpolator(0.2f, 0.8f, 0.2f, 1f)
}

/** 对勾，[p] 从 0 到 1 一笔画出来。 */
fun drawCheck(c: Canvas, cx: Float, cy: Float, s: Float, p: Float, paint: Paint) {
    val ax = cx - s * 0.85f
    val ay = cy + s * 0.05f
    val bx = cx - s * 0.22f
    val by = cy + s * 0.66f
    val ex = cx + s * 0.9f
    val ey = cy - s * 0.62f
    val first = (p / 0.35f).coerceAtMost(1f)
    c.drawLine(ax, ay, ax + (bx - ax) * first, ay + (by - ay) * first, paint)
    val second = ((p - 0.35f) / 0.65f).coerceIn(0f, 1f)
    if (second > 0f) c.drawLine(bx, by, bx + (ex - bx) * second, by + (ey - by) * second, paint)
}

private val argb = ArgbEvaluator()

fun mix(a: Int, b: Int, t: Float) = argb.evaluate(t.coerceIn(0f, 1f), a, b) as Int
