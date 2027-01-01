package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.LinearLayout
import android.widget.Space
import local.valley.voice.R
import local.valley.voice.px

/** 顶上的工具栏：一头是键盘设置，另一头是自己挑的工具和收起。每个都是一颗玻璃圆钮。 */
@SuppressLint("ViewConstructor")
class ToolBar(context: Context, private val prefs: ImePrefs, private val on: Host) : LinearLayout(context) {
    interface Host {
        fun tool(t: Tool, from: View)
        fun box(from: View)
        fun fold()

        /** [held] 是手指还按着。 */
        fun speak(held: Boolean)
        fun spoken(held: Boolean)
        fun steer(v: View, x: Float, y: Float)
    }

    /** 说话键的中心，录音胶囊从这里长出来。 */
    var voiceX = 0f
        private set

    /** 中间空着的那段，「松手删几个字」的提示摆在这里。 */
    lateinit var gap: Space
        private set

    init {
        gravity = Gravity.CENTER_VERTICAL
        rebuild()
    }

    fun rebuild() {
        removeAllViews()
        val box = Parts.round(context, R.drawable.ic_settings, "键盘设置") { on.box(it) }
        val rest = prefs.tools.map { t -> if (t == Tool.VOICE) mic() else Parts.round(context, t.icon, t.title) { on.tool(t, it) } } +
            Parts.round(context, R.drawable.ic_chevron_down, "收起键盘") { on.fold() }
        val gap = Space(context).also { gap = it }
        // 靠左时整排镜像，收起始终在最外侧。
        val all = if (prefs.toolsRight) listOf(box, gap) + rest else rest.reversed() + listOf(gap, box)
        for (v in all) addView(v, if (v === gap) LayoutParams(0, 1, 1f) else LayoutParams(context.px(SIZE), context.px(SIZE)).apply { setMargins(context.px(4), 0, context.px(4), 0) })
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        voiceX = (0 until childCount).map(::getChildAt).find { it.tag == Tool.VOICE }?.let { (it.left + it.right) / 2f } ?: (width / 2f)
    }

    /** 点一下开始、再点结束；按住超过 0.4 秒就当按住说话，和按住空格同一套手势。 */
    @SuppressLint("ClickableViewAccessibility")
    private fun mic(): View = Parts.round(context, R.drawable.ic_mic, "说话") { on.speak(false) }.apply {
        tag = Tool.VOICE
        var at = 0L
        setOnTouchListener { v, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    at = SystemClock.uptimeMillis()
                    Feel.mark(v)
                    on.speak(true)
                }
                MotionEvent.ACTION_MOVE -> if (SystemClock.uptimeMillis() - at > 400) on.steer(v, e.x, e.y)
                MotionEvent.ACTION_UP -> on.spoken(SystemClock.uptimeMillis() - at > 400)
                MotionEvent.ACTION_CANCEL -> on.spoken(false)
            }
            true
        }
    }

    private companion object {
        const val SIZE = 38
    }
}
