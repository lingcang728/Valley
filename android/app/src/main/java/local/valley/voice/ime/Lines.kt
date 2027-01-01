package local.valley.voice.ime

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.R
import local.valley.voice.px

/** 选词界面的棋盘线。[board] 时每格画右边和下边，首选四角画上棋盘落子处那种折角；否则只画竖线和上沿。 */
class Lines(private val context: Context, private val board: Boolean) : RecyclerView.ItemDecoration() {
    private val line = Paint().apply {
        color = context.getColor(R.color.board_line)
        strokeWidth = context.resources.displayMetrics.density * 0.8f
    }
    private val mark = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.getColor(R.color.accent_ink_soft)
        strokeWidth = context.resources.displayMetrics.density * 1.4f
        strokeCap = Paint.Cap.ROUND
    }

    override fun onDrawOver(c: Canvas, parent: RecyclerView, state: RecyclerView.State) {
        // 上面还有一行（换词、读音那一行之上的格子）就隔开；贴着外框时不画，免得压住圆角。
        if (!board || parent.top > 0) c.drawLine(0f, 0f, parent.width.toFloat(), 0f, line)
        for (i in 0 until parent.childCount) {
            val v = parent.getChildAt(i)
            val l = v.left.toFloat()
            val t = v.top.toFloat()
            val r = v.right.toFloat()
            val b = v.bottom.toFloat()
            if (r < parent.width - 2) c.drawLine(r, t, r, b, line)
            if (!board) continue
            c.drawLine(l, b, r, b, line)
            if (parent.getChildAdapterPosition(v) != 0) continue
            val g = context.px(5).toFloat()
            val n = context.px(7).toFloat()
            for ((x, sx) in listOf(l + g to 1, r - g to -1)) for ((y, sy) in listOf(t + g to 1, b - g to -1)) {
                c.drawLine(x, y, x + n * sx, y, mark)
                c.drawLine(x, y, x, y + n * sy, mark)
            }
        }
    }

    companion object {
        fun frame(context: Context): Drawable = GradientDrawable().apply {
            cornerRadius = context.px(6).toFloat()
            setStroke(context.px(1), context.getColor(R.color.board_line))
        }
    }
}
