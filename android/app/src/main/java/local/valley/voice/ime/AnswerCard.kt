package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.PopupWindow
import android.widget.ScrollView
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.px

/** 「问一问」的答案，浮在键盘上方，不碰输入框；要用再点插入。 */
class AnswerCard(private val anchor: View, private val on: Host) {
    interface Host {
        fun insert(text: String)
        fun copy(text: String)
    }

    private var popup: PopupWindow? = null
    val shown get() = popup?.isShowing == true

    fun close() {
        popup?.let { runCatching { it.dismiss() } }
        popup = null
    }

    fun show(question: String, text: String, ok: Boolean) {
        close()
        if (anchor.windowToken == null) return
        val context = anchor.context
        val screen = context.resources.displayMetrics
        val top = IntArray(2).also(anchor::getLocationOnScreen)[1]
        val width = minOf(screen.widthPixels - context.px(20), context.px(440))
        val card = card(context, question, text, ok, (top - context.px(210)).coerceAtLeast(context.px(80)))
        card.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.UNSPECIFIED)
        val at = IntArray(2).also(anchor::getLocationInWindow)
        val high = card.measuredHeight
        popup = PopupWindow(card, width, high).apply {
            isFocusable = false
            isClippingEnabled = false
            animationStyle = 0
            runCatching { showAtLocation(anchor, Gravity.NO_GRAVITY, at[0] + (anchor.width - width) / 2, at[1] - high - context.px(10)) }
        }
        // 从键盘那边长出来。
        card.pivotX = width / 2f
        card.pivotY = high.toFloat()
        card.scaleX = 0.92f
        card.scaleY = 0.92f
        card.alpha = 0f
        card.animate().alpha(1f).scaleX(1f).scaleY(1f).setDuration(260).setInterpolator(Parts.SPRING).start()
    }

    @SuppressLint("SetTextI18n")
    private fun card(context: Context, question: String, text: String, ok: Boolean, tallest: Int) = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        background = UiKit.shape(context, R.color.sheet_bg, 24)
        clipToOutline = true
        setPadding(context.px(18), context.px(10), context.px(10), context.px(12))
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(UiKit.label(context, question, UiKit.FS_BODY, R.color.muted).apply {
                maxLines = 2
                ellipsize = TextUtils.TruncateAt.END
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(Parts.icon(context, R.drawable.ic_close, "关闭") { close() }, LinearLayout.LayoutParams(context.px(42), context.px(42)))
        })
        val body = UiKit.label(context, text, 16f, if (ok) R.color.ink else R.color.danger).apply {
            setLineSpacing(0f, 1.35f)
            setPadding(0, context.px(4), context.px(8), context.px(6))
        }
        addView(object : ScrollView(context) {
            override fun onMeasure(w: Int, h: Int) = super.onMeasure(w, MeasureSpec.makeMeasureSpec(tallest, MeasureSpec.AT_MOST))
        }.apply { addView(body) }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        if (ok) addView(LinearLayout(context).apply {
            gravity = Gravity.END
            setPadding(0, context.px(6), context.px(4), 0)
            addView(Parts.button(context, "复制", radiusDp = 20) {
                on.copy(text)
                close()
            }, LinearLayout.LayoutParams(context.px(84), context.px(40)).apply { marginEnd = context.px(10) })
            addView(Parts.button(context, "插入", Key.Tone.PRIMARY, 20) {
                on.insert(text)
                close()
            }, LinearLayout.LayoutParams(context.px(84), context.px(40)))
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    }
}
