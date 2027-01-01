package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/**
 * 「更多」：按住展开的那一层接着往下长。格子的大小、位置、样子都和那一层一样，第一屏就是它，
 * 往下滑是其余各类，一类接一类不断开，所以哪一类都不会剩半屏空着。分类在原来工具栏的位置，两头是返回和删除。
 */
@SuppressLint("ViewConstructor")
class PickPanel(
    context: Context,
    groups: List<Picks.Group>,
    /** 「常用」这一屏摆什么。 */
    private val common: () -> List<String>,
    private val pick: (String) -> Unit,
    back: () -> Unit,
    delete: () -> Unit,
    /** 分类最后面再接一个去处（26 键没有表情键，从符号这里进）。 */
    private val more: Pair<String, () -> Unit>? = null,
    /** 按住能展开哪些肤色，没有的就按不出来。 */
    private val tones: Map<String, List<String>> = emptyMap(),
) : LinearLayout(context) {
    private val glyphs = Paint()

    /** 系统字体画不出来的不摆。表情要整个问；「——」「《》」是两个字，得一个个问，整个问会说没有。 */
    private fun drawable(s: String) = glyphs.hasGlyph(s) || s.none { it.isSurrogate() || it == '\uFE0F' } && s.all { glyphs.hasGlyph("$it") }
    private val groups by lazy { if (tones.isNotEmpty()) groups else groups.map { g -> Picks.Group(g.name, g.items.filter(::drawable)) } }

    /** 一类没排满的那行用空串补齐，下一类另起一行。[starts] 是每一类从第几格开始。 */
    private var items: List<String> = emptyList()
    private var starts = IntArray(0)
    private var current = -1

    /** 展开着肤色的那一格，和插在它那行下面的几格。 */
    private var opened = -1
    private var extra = IntRange.EMPTY

    private val tile = Tile(context)
    private val faces = Faces()
    private val layout = object : GridLayoutManager(context, UNITS) {
        /** 一屏正好四行，键盘调了高矮也跟着变。 */
        override fun checkLayoutParams(lp: RecyclerView.LayoutParams): Boolean {
            lp.height = height / Layouts.SPAN
            return super.checkLayoutParams(lp)
        }
    }.apply {
        // 平时一行四个，肤色一行五个，正好五种。
        spanSizeLookup = object : GridLayoutManager.SpanSizeLookup() {
            override fun getSpanSize(position: Int) = UNITS / if (position in extra) TONES else Layouts.SPAN
        }.apply { isSpanIndexCacheEnabled = true }
    }
    private val grid = object : RecyclerView(context) {
        // 只有上沿淡出，而且真有半行露在上面才淡：四行正好摆齐时要完整，和展开层一样。
        override fun getTopFadingEdgeStrength() = ((getChildAt(0)?.top ?: 0) / -verticalFadingEdgeLength.toFloat()).coerceIn(0f, 1f)
        override fun getBottomFadingEdgeStrength() = 0f
    }.apply {
        layoutManager = layout
        adapter = faces
        itemAnimator = null
        overScrollMode = OVER_SCROLL_NEVER
        isVerticalFadingEdgeEnabled = true
        setFadingEdgeLength(context.px(14))
        setHasFixedSize(true)
        recycledViewPool.setMaxRecycledViews(0, Layouts.CELLS + Layouts.SPAN * 2)
        addOnScrollListener(object : RecyclerView.OnScrollListener() {
            override fun onScrolled(v: RecyclerView, dx: Int, dy: Int) {
                if (dy == 0) return
                // 最上面露出过半的那行是哪一类。
                val top = (0 until v.childCount).map(v::getChildAt).filter { it.bottom >= it.height / 2 }.minOfOrNull(v::getChildAdapterPosition) ?: return
                light(starts.indexOfLast { it <= top })
            }
        })
    }
    private val tabs = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL }
    private val rail = HorizontalScrollView(context).apply {
        isHorizontalScrollBarEnabled = false
        isHorizontalFadingEdgeEnabled = true
        setFadingEdgeLength(context.px(18))
        overScrollMode = OVER_SCROLL_NEVER
        addView(tabs, LayoutParams(WRAP_CONTENT, MATCH_PARENT))
    }

    init {
        orientation = VERTICAL
        // 缝里点到的不能漏给下面已经淡掉的按键。
        isClickable = true
        isSoundEffectsEnabled = false
        setPadding(context.px(3), 0, context.px(3), 0)
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            fun knob() = LayoutParams(context.px(KNOB), context.px(KNOB)).apply { setMargins(context.px(4), 0, context.px(4), 0) }
            addView(Parts.round(context, R.drawable.ic_chevron_left, "返回") { back() }, knob())
            addView(rail, LayoutParams(0, MATCH_PARENT, 1f))
            addView(Parts.repeating(Parts.round(context, R.drawable.ic_backspace, "删除") {}, delete), knob())
        }, LayoutParams(MATCH_PARENT, context.px(Board.BAR)))
        // 每格自带四周半条缝，整片再让出半条，就和 [KeyPad.place] 摆的对齐。
        addView(grid, LayoutParams(MATCH_PARENT, 0, 1f).apply { setMargins(context.px(GAP_X) / 2, context.px(GAP_Y) / 2, context.px(GAP_X) / 2, context.px(GAP_Y) / 2) })
    }

    /** 每次打开都从「常用」开始，也只在这时重排：开着的时候格子不会自己挪位。 */
    @SuppressLint("NotifyDataSetChanged")
    fun open() {
        if (tabs.childCount == 0) {
            (listOf("常用") + groups.map { it.name }).forEachIndexed { i, name -> tab(name) { jump(i) } }
            more?.let { tab(it.first, it.second) }
        }
        val all = ArrayList<String>()
        val from = ArrayList<Int>()
        for (g in listOf(common().filter(::drawable)) + groups.map { it.items }) {
            from += all.size
            all += g
            while (all.size % Layouts.SPAN != 0) all += ""
        }
        starts = from.toIntArray()
        opened = -1
        extra = IntRange.EMPTY
        if (all != items) {
            items = all
            faces.notifyDataSetChanged()
        }
        jump(0)
    }

    private fun tab(name: String, run: () -> Unit) = tabs.addView(UiKit.label(context, name, 16f, R.color.ink).apply {
        gravity = Gravity.CENTER
        setPadding(context.px(11), 0, context.px(11), 0)
        setOnClickListener {
            Feel.function(it)
            run()
        }
    }, LayoutParams(WRAP_CONTENT, context.px(KNOB)))

    /** 在按住的那行下面插一行肤色；再按一次收起，按别的就换过去。 */
    private fun spread(at: Int): Boolean {
        val list = tones[items.getOrNull(at)] ?: return false
        if (at in extra) return false
        val again = at == opened
        val i = if (!extra.isEmpty() && at > extra.last) at - extra.count() else at
        fold()
        if (again) return true
        val from = (i / Layouts.SPAN + 1) * Layouts.SPAN
        items = items.take(from) + list + items.drop(from)
        for (n in starts.indices) if (starts[n] >= from) starts[n] += list.size
        opened = i
        extra = from until from + list.size
        faces.notifyItemRangeInserted(from, list.size)
        faces.notifyItemChanged(i)
        // 在最底下一行按的，把肤色滚上来。
        val rows = (list.size + TONES - 1) / TONES
        val row = grid.height / Layouts.SPAN
        val top = layout.findViewByPosition(i)?.top ?: 0
        val hidden = top + row * (1 + rows.coerceAtMost(Layouts.SPAN - 1)) - grid.height
        if (hidden > 0) grid.post { grid.smoothScrollBy(0, hidden, Parts.LEAVE, 180) }
        return true
    }

    private fun fold() {
        if (extra.isEmpty()) return
        val gone = extra
        val was = opened
        items = items.take(gone.first) + items.drop(gone.last + 1)
        for (n in starts.indices) if (starts[n] > gone.first) starts[n] -= gone.count()
        opened = -1
        extra = IntRange.EMPTY
        faces.notifyItemRangeRemoved(gone.first, gone.count())
        faces.notifyItemChanged(was)
    }

    private fun jump(i: Int) {
        grid.stopScroll()
        fold()
        layout.scrollToPositionWithOffset(starts[i], 0)
        light(i)
    }

    /** 标出现在看的是哪一类，并把它挪到看得见的地方。 */
    private fun light(i: Int) {
        if (i == current || i < 0) return
        (tabs.getChildAt(current) as? TextView)?.apply {
            background = null
            setTextColor(context.getColor(R.color.ink))
        }
        current = i
        (tabs.getChildAt(i) as TextView).apply {
            background = Glass(context).plate(KeyPad.RADIUS, Key.Tone.PRIMARY)
            setTextColor(context.getColor(R.color.primary_ink))
            rail.smoothScrollTo((left + right - rail.width) / 2, 0)
        }
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) = tile.reset()

    private class Cell(val face: Face) : RecyclerView.ViewHolder(face)

    private inner class Faces : RecyclerView.Adapter<Cell>() {
        override fun getItemCount() = items.size
        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): Cell {
            val cell = Cell(Face(context, tile))
            cell.face.layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, MATCH_PARENT)
            cell.face.setOnClickListener {
                val s = items.getOrNull(cell.bindingAdapterPosition) ?: return@setOnClickListener
                Feel.letter(it)
                pick(s)
            }
            if (tones.isNotEmpty()) cell.face.setOnLongClickListener(object : OnLongClickListener {
                override fun onLongClick(v: View) = spread(cell.bindingAdapterPosition).also { if (it) Feel.mark(v) }
                override fun onLongClickUseDefaultHapticFeedback(v: View) = false
            })
            return cell
        }

        override fun onBindViewHolder(holder: Cell, position: Int) = holder.face.show(items[position], position == opened)
    }

    /** 一格。影子要虚化，滑动时每帧重算会掉帧，所以画好存成一张贴图。 */
    @SuppressLint("ViewConstructor")
    private class Face(context: Context, private val tile: Tile) : View(context) {
        private var s = ""
        private val b = RectF()
        private var held = false
        private var leftAt = 0L
        private var x0 = 0f
        private var y0 = 0f

        init {
            setLayerType(LAYER_TYPE_HARDWARE, null)
        }

        private var on = false

        fun show(next: String, on: Boolean) {
            s = next
            this.on = on
            held = false
            leftAt = 0L
            contentDescription = next
            visibility = if (next.isEmpty()) INVISIBLE else VISIBLE
            invalidate()
        }

        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    held = true
                    x0 = e.x
                    y0 = e.y
                    invalidate()
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    held = false
                    leftAt = SystemClock.uptimeMillis()
                    invalidate()
                }
            }
            return super.onTouchEvent(e)
        }

        override fun onDraw(c: Canvas) {
            val gx = context.px(GAP_X) / 2f
            val gy = context.px(GAP_Y) / 2f
            b.set(gx, gy, width - gx, height - gy)
            val down = if (held) 1f else (1 - (SystemClock.uptimeMillis() - leftAt) / KeyPad.FADE_MS).coerceAtLeast(0f)
            tile.draw(c, b, s, on, down, x0, y0)
            if (!held && down > 0f) postInvalidateOnAnimation()
        }
    }

    private companion object {
        const val KNOB = 38

        /** 一行分成多少份：四个一行和五个一行都除得尽。 */
        const val UNITS = 20
        const val TONES = 5
        const val GAP_X = KeyPad.GAP_X
        const val GAP_Y = KeyPad.GAP_Y
    }
}
