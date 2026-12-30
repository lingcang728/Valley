package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Rect
import android.graphics.drawable.LayerDrawable
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.animation.PathInterpolator
import android.widget.TextView
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 键盘各面板共用的小按钮和动画曲线。 */
object Parts {
    /** Alight 的 `--al-ease-spring` 和 `--al-ease-leave`。 */
    val SPRING = PathInterpolator(0.2f, 1.15f, 0.32f, 1f)
    val LEAVE = PathInterpolator(0.4f, 0f, 0.2f, 1f)

    /** 可以点的玻璃底，带按下的水波。 */
    fun ground(context: Context, radiusDp: Int, tone: Key.Tone = Key.Tone.FUNCTION) =
        LayerDrawable(arrayOf(Glass(context).plate(radiusDp, tone), UiKit.ripple(context, radiusDp = radiusDp)))

    /** 工具栏上不常点的图标：小一号，不垫玻璃。 */
    fun small(context: Context, res: Int, desc: String, click: (View) -> Unit): View = UiKit.vectorIcon(context, res, 19, R.color.muted, desc).apply {
        val p = context.px(9)
        setPadding(p, p, p, p)
        background = UiKit.ripple(context, radiusDp = 20)
        UiKit.pressFeedback(this)
        setOnClickListener {
            Feel.function(it)
            click(it)
        }
    }

    /** 垫着玻璃的小圆钮。 */
    fun round(context: Context, res: Int, desc: String, click: (View) -> Unit): View = UiKit.vectorIcon(context, res, 21, R.color.ink, desc).apply {
        val p = context.px(9)
        setPadding(p, p, p, p)
        background = ground(context, 20)
        UiKit.pressFeedback(this)
        setOnClickListener {
            Feel.function(it)
            click(it)
        }
    }

    fun icon(context: Context, res: Int, desc: String, click: () -> Unit): View = UiKit.vectorIcon(context, res, 23, R.color.ink, desc).apply {
        val p = context.px(9)
        setPadding(p, p, p, p)
        background = UiKit.ripple(context, radiusDp = 20)
        setOnClickListener {
            Feel.function(it)
            click()
        }
    }

    fun button(context: Context, s: String, tone: Key.Tone = Key.Tone.FUNCTION, radiusDp: Int = KeyPad.RADIUS, click: () -> Unit): TextView =
        UiKit.label(context, s, 16f, if (tone == Key.Tone.PRIMARY) R.color.primary_ink else R.color.ink).apply {
            gravity = Gravity.CENTER
            background = ground(context, radiusDp, tone)
            UiKit.pressFeedback(this)
            setOnClickListener {
                Feel.function(it)
                click()
            }
        }

    /** 全角标点的墨只占半边，单个字符按墨迹左右居中。 */
    fun centre(v: TextView) {
        val s = v.text.toString()
        val box = Rect()
        if (s.length == 1) v.paint.getTextBounds(s, 0, 1, box)
        val off = if (box.isEmpty) 0 else (v.paint.measureText(s) - box.left - box.right).toInt()
        v.setPadding(maxOf(off, 0), 0, maxOf(-off, 0), 0)
    }

    /** 盖在格子右下角的删除，和别的键一样是一颗水珠。 */
    fun eraser(context: Context, run: () -> Unit): View = repeating(UiKit.vectorIcon(context, R.drawable.ic_backspace, 23, R.color.ink, "删除").apply {
        setPadding(context.px(18), context.px(10), context.px(18), context.px(10))
        background = ground(context, KeyPad.RADIUS)
    }, run)

    /** 按住连着触发，用在删除和方向键上。 */
    @SuppressLint("ClickableViewAccessibility")
    fun repeating(v: View, run: () -> Unit): View {
        val again = object : Runnable {
            override fun run() {
                run()
                v.postDelayed(this, 70)
            }
        }
        v.setOnClickListener { run() }
        v.setOnTouchListener { _, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    Feel.function(v)
                    v.isPressed = true
                    run()
                    v.postDelayed(again, 380)
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    v.isPressed = false
                    v.removeCallbacks(again)
                }
            }
            true
        }
        return v
    }
}
