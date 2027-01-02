package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 可以点的一格一格文字，候选用它。[rowDp] 为 0 时横排、宽度随字。 */
class Cells(private val context: Context, private val rowDp: Int, private val sp: Float = 19f, private val pick: (Int) -> Unit) : RecyclerView.Adapter<Cells.Cell>() {
    var items: List<String> = emptyList()
        private set
    /** 首选用品牌色。 */
    var lead = false
    var ink = R.color.ink

    /** 字比平常大几号。 */
    var grow = 0f
        @SuppressLint("NotifyDataSetChanged")
        set(v) {
            if (field == v) return
            field = v
            notifyDataSetChanged()
        }

    /** 长按一格。返回假就当没长按，松手照常算点。 */
    var hold: ((Int) -> Boolean)? = null

    /** 每格垫个底、挨近一点，看得出是能单独点的。[chosen] 是点中的那个。 */
    var tiled = false
    var chosen = -1
        @SuppressLint("NotifyDataSetChanged")
        set(v) {
            if (field == v) return
            field = v
            notifyDataSetChanged()
        }
    private val gap = context.px(2)
    private fun tile(on: Boolean) = android.graphics.drawable.InsetDrawable(
        android.graphics.drawable.GradientDrawable().apply {
            cornerRadius = context.px(9).toFloat()
            // 底色用字色兑淡，玻璃底深浅都看得清。
            setColor(context.getColor(if (on) R.color.accent_ink_soft else R.color.ink) and 0xFFFFFF or ((if (on) 0x40 else 0x16) shl 24))
        }, gap, context.px(3), gap, context.px(3),
    )

    class Cell(val label: TextView) : RecyclerView.ViewHolder(label)

    @SuppressLint("NotifyDataSetChanged")
    fun set(next: List<String>) {
        if (next == items) return
        items = next
        notifyDataSetChanged()
    }

    fun add(more: List<String>) {
        if (more.isEmpty()) return
        val at = items.size
        items = items + more
        notifyItemRangeInserted(at, more.size)
    }

    override fun getItemCount() = items.size

    @SuppressLint("ClickableViewAccessibility")
    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Cell {
        val pad = context.px(if (rowDp > 0) 2 else 13)
        val cell = Cell(UiKit.label(context, "", sp, R.color.ink).apply {
            gravity = Gravity.CENTER
            isSingleLine = true
            ellipsize = TextUtils.TruncateAt.END
            background = UiKit.ripple(context, radiusDp = 12)
            setPadding(pad, 0, pad, 0)
            layoutParams = if (rowDp > 0) RecyclerView.LayoutParams(MATCH_PARENT, context.px(rowDp)) else RecyclerView.LayoutParams(WRAP_CONTENT, MATCH_PARENT)
        })
        cell.label.setOnClickListener {
            val i = cell.bindingAdapterPosition
            if (i >= 0) {
                Feel.letter(it)
                pick(i)
            }
        }
        if (hold != null) cell.label.setOnLongClickListener(object : View.OnLongClickListener {
            override fun onLongClick(v: View): Boolean {
                val i = cell.bindingAdapterPosition
                return (i >= 0 && hold?.invoke(i) == true).also { if (it) Feel.mark(v) }
            }

            override fun onLongClickUseDefaultHapticFeedback(v: View) = false
        })
        // 按下就缩一点，松手弹回来，不等系统判完是不是滚动。
        if (rowDp > 0) cell.label.setOnTouchListener { v, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> v.animate().scaleX(0.84f).scaleY(0.84f).setDuration(50).start()
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> v.animate().scaleX(1f).scaleY(1f).setDuration(220).setInterpolator(Parts.SPRING).start()
            }
            false
        }
        return cell
    }

    override fun onBindViewHolder(holder: Cell, position: Int) {
        holder.label.text = items[position]
        holder.label.setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, sp + grow)
        if (rowDp > 0) Parts.centre(holder.label)
        if (tiled) {
            holder.label.background = tile(position == chosen)
            // 换底图会把内边距一起冲掉，得重新给；一个字的词也要够手指点。
            holder.label.setPadding(context.px(14), 0, context.px(14), 0)
        }
        holder.label.setTextColor(context.getColor(if (lead && position == 0 || position == chosen) R.color.accent_ink_soft else ink))
    }
}
