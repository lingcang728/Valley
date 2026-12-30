package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Paint
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 分类选取的整面板，表情和符号共用：左边竖排分类和返回，右边一片格子，删除在右下角。 */
@SuppressLint("ViewConstructor")
class PickPanel(
    context: Context,
    private val kind: String,
    private val prefs: ImePrefs,
    source: List<Picks.Group>,
    private val columns: Int,
    sp: Float,
    private val pick: (String) -> Unit,
    back: () -> Unit,
    delete: () -> Unit,
    /** 分类最下面再接一个去处（26 键没有表情键，从符号这里进）。 */
    private val more: Pair<String, () -> Unit>? = null,
) : LinearLayout(context) {
    // 系统字体画不出来的表情不摆出来。
    private val groups by lazy { Paint().let { p -> source.map { g -> Picks.Group(g.name, g.items.filter(p::hasGlyph)) } } }
    private val cells: Cells = Cells(context, 48, sp) { choose(it) }
    private val grid = RecyclerView(context).apply {
        layoutManager = GridLayoutManager(context, columns)
        adapter = cells
        itemAnimator = null
        overScrollMode = OVER_SCROLL_NEVER
        clipToPadding = false
        setPadding(context.px(4), context.px(4), context.px(4), context.px(60))
    }
    private val tabs = LinearLayout(context).apply { orientation = VERTICAL }

    init {
        val gap = context.px(5)
        setPadding(gap + context.px(3), context.px(8), gap + context.px(3), 0)
        addView(LinearLayout(context).apply {
            orientation = VERTICAL
            addView(ScrollView(context).apply {
                isVerticalScrollBarEnabled = false
                overScrollMode = OVER_SCROLL_NEVER
                addView(tabs)
            }, LayoutParams(MATCH_PARENT, 0, 1f))
            addView(Parts.button(context, "返回") { back() }, LayoutParams(MATCH_PARENT, context.px(KEY)).apply { topMargin = context.px(8) })
        }, LayoutParams(context.px(RAIL), MATCH_PARENT))
        addView(FrameLayout(context).apply {
            addView(grid, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(Parts.eraser(context, delete), FrameLayout.LayoutParams(context.px(RAIL + 8), context.px(KEY - 8), Gravity.END or Gravity.BOTTOM).apply { setMargins(0, 0, context.px(6), context.px(6)) })
        }, LayoutParams(0, MATCH_PARENT, 1f).apply { marginStart = gap })
    }

    private fun choose(i: Int) {
        val s = cells.items[i]
        pick(s)
        prefs.used(kind, s)
    }

    /** 打开时停在「最近」；最近用的还凑不满一行就停在第一类，免得一片空。 */
    fun open() {
        if (tabs.childCount == 0) {
            (listOf("最近") + groups.map { it.name }).forEachIndexed { i, name -> tab(name) { show(i) } }
            more?.let { tab(it.first, it.second) }
        }
        show(if (prefs.recent(kind).size < columns) 1 else 0)
    }

    private fun tab(name: String, run: () -> Unit) = tabs.addView(UiKit.label(context, name, 16f, R.color.ink).apply {
        gravity = Gravity.CENTER
        setOnClickListener {
            Feel.function(it)
            run()
        }
    }, LayoutParams(MATCH_PARENT, context.px(47)))

    private fun show(i: Int) {
        cells.set(if (i == 0) prefs.recent(kind) else groups[i - 1].items)
        grid.scrollToPosition(0)
        for (n in 0 until tabs.childCount) (tabs.getChildAt(n) as TextView).apply {
            setTextColor(context.getColor(if (n == i) R.color.primary_ink else R.color.ink))
            background = if (n == i) Glass(context).plate(KeyPad.RADIUS, Key.Tone.PRIMARY) else null
        }
    }

    private companion object {
        const val RAIL = 54
        const val KEY = 56
    }
}
