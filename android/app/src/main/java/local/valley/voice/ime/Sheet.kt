package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.GridLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import local.valley.voice.R
import local.valley.voice.Segment
import local.valley.voice.UiKit
import local.valley.voice.px

/** 工具箱和它里面的各页：顶上返回和标题，下面内容，换掉整块键盘。 */
@SuppressLint("ViewConstructor")
class Sheet(context: Context, title: String, back: () -> Unit) : LinearLayout(context) {
    /** 一格工具：图标在上、名字在下，[on] 时是品牌色。 */
    class Tile(val title: String, val icon: Int, val on: Boolean = false, val run: (View) -> Unit)

    init {
        orientation = VERTICAL
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(context.px(6), context.px(6), 0, 0)
            addView(Parts.icon(context, R.drawable.ic_chevron_left, "返回") { back() }, LayoutParams(context.px(42), context.px(42)))
            addView(UiKit.label(context, title, UiKit.FS_SECTION, R.color.ink))
        }, LayoutParams(MATCH_PARENT, context.px(52)))
    }

    private fun body(v: View) = addView(ScrollView(context).apply {
        isVerticalScrollBarEnabled = false
        overScrollMode = OVER_SCROLL_NEVER
        isFillViewport = true
        addView(v)
    }, LayoutParams(MATCH_PARENT, 0, 1f))

    fun tiles(list: List<Tile>, columns: Int = 4) = apply {
        body(GridLayout(context).apply {
            columnCount = columns
            setPadding(context.px(10), context.px(2), context.px(10), context.px(10))
            for (t in list) addView(tile(t), GridLayout.LayoutParams(GridLayout.spec(GridLayout.UNDEFINED), GridLayout.spec(GridLayout.UNDEFINED, 1f)).apply {
                width = 0
                height = context.px(82)
                setMargins(context.px(5), context.px(4), context.px(5), context.px(4))
            })
        })
    }

    private fun tile(t: Tile): View = LinearLayout(context).apply {
        orientation = VERTICAL
        gravity = Gravity.CENTER
        background = Parts.ground(context, 18, if (t.on) Key.Tone.PRIMARY else Key.Tone.FUNCTION)
        contentDescription = t.title
        val ink = if (t.on) R.color.primary_ink else R.color.ink
        addView(UiKit.vectorIcon(context, t.icon, 25, ink), LayoutParams(context.px(25), context.px(25)))
        addView(UiKit.label(context, t.title, UiKit.FS_META, ink).apply { isSingleLine = true }, LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = context.px(7) })
        UiKit.pressFeedback(this)
        setOnClickListener {
            Feel.function(it)
            t.run(it)
        }
    }

    /** 一行一个切换器。[keys] 是放在第一行下面的几颗试按的键。 */
    @SuppressLint("ClickableViewAccessibility")
    fun choices(rows: List<Triple<String, List<String>, Pair<Int, (Int) -> Unit>>>, keys: String = "") = apply {
        body(LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(context.px(16), context.px(6), context.px(16), context.px(10))
            rows.forEachIndexed { i, (title, names, state) ->
                addView(UiKit.label(context, title, UiKit.FS_BODY, R.color.muted).apply { setPadding(context.px(4), context.px(8), 0, context.px(8)) })
                addView(Segment(context, names, state.first) {
                    state.second(it)
                    Feel.function(this)
                    postDelayed({ Feel.release() }, 110)
                }.apply { isHapticFeedbackEnabled = false }, LayoutParams(MATCH_PARENT, context.px(44)))
                if (i == 0 && keys.isNotEmpty()) addView(LinearLayout(context).apply {
                    for (k in keys) addView(Parts.button(context, k.toString(), radiusDp = 14) {}.apply {
                        setOnClickListener(null)
                        setOnTouchListener { v, e ->
                            when (e.actionMasked) {
                                MotionEvent.ACTION_DOWN -> Feel.letter(v)
                                MotionEvent.ACTION_UP -> Feel.release()
                            }
                            false
                        }
                        isClickable = true
                    }, LayoutParams(0, context.px(48), 1f).apply { setMargins(context.px(3), context.px(10), context.px(3), 0) })
                })
            }
        })
    }

    /** 文本编辑：左边方向键，右边剪切复制粘贴。 */
    fun editor(on: (Edit, Boolean) -> Unit) = apply {
        var selecting = false
        val pick = Parts.button(context, "选择", radiusDp = 14) {}
        pick.setOnClickListener {
            Feel.function(it)
            selecting = !selecting
            pick.background = Parts.ground(context, 14, if (selecting) Key.Tone.PRIMARY else Key.Tone.FUNCTION)
            pick.setTextColor(context.getColor(if (selecting) R.color.primary_ink else R.color.ink))
        }
        fun arrow(e: Edit, turn: Float, name: String) = Parts.repeating(UiKit.vectorIcon(context, R.drawable.ic_chevron_left, 26, R.color.ink, name).apply {
            val p = context.px(12)
            setPadding(p, p, p, p)
            rotation = turn
            background = UiKit.ripple(context, radiusDp = 25)
        }) { on(e, selecting) }
        val cross = FrameLayout(context).apply {
            val s = context.px(50)
            /** 以中心为原点摆，[x]、[y] 是偏移。 */
            fun put(v: View, w: Int, h: Int, x: Int, y: Int) = addView(v, FrameLayout.LayoutParams(w, h, Gravity.CENTER).apply {
                leftMargin = context.px(x)
                topMargin = context.px(y)
            })
            put(arrow(Edit.UP, 90f, "上移"), s, s, 0, -78)
            put(arrow(Edit.LEFT, 0f, "左移"), s, s, -78, -26)
            put(pick, context.px(84), context.px(46), 0, -26)
            put(arrow(Edit.RIGHT, 180f, "右移"), s, s, 78, -26)
            put(arrow(Edit.DOWN, 270f, "下移"), s, s, 0, 26)
            put(Parts.button(context, "开头", radiusDp = 14) { on(Edit.START, selecting) }, context.px(84), context.px(42), -50, 78)
            put(Parts.button(context, "末尾", radiusDp = 14) { on(Edit.END, selecting) }, context.px(84), context.px(42), 50, 78)
        }
        val acts = LinearLayout(context).apply {
            orientation = VERTICAL
            for ((name, e) in listOf("全选" to Edit.ALL, "剪切" to Edit.CUT, "复制" to Edit.COPY, "粘贴" to Edit.PASTE)) {
                addView(Parts.button(context, name) { on(e, false) }, LayoutParams(MATCH_PARENT, 0, 1f).apply { bottomMargin = context.px(6) })
            }
            addView(Parts.eraser(context) { on(Edit.DELETE, false) }, LayoutParams(MATCH_PARENT, 0, 1f))
        }
        addView(LinearLayout(context).apply {
            setPadding(context.px(8), 0, context.px(8), context.px(2))
            addView(cross, LayoutParams(0, MATCH_PARENT, 1f).apply { marginEnd = context.px(8) })
            addView(acts, LayoutParams(context.px(78), MATCH_PARENT))
        }, LayoutParams(MATCH_PARENT, 0, 1f))
    }

    enum class Edit { LEFT, RIGHT, UP, DOWN, START, END, ALL, CUT, COPY, PASTE, DELETE }
}
