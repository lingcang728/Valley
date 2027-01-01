package local.valley.voice

import android.content.Context
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView

/** 悬浮球旁边的一句话提示，和字没写进去时的结果卡。两种都固定用深色，盖在什么应用上都看得清。 */
object MessageView {
    private const val INK = 0xFFE8EDEC.toInt()
    private const val MUTED = 0xFF9FABB0.toInt()

    fun retry(context: Context, again: () -> Unit, close: () -> Unit): View = padded(context,
        LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            background = ground(context, 22f)
            setPadding(context.px(16), context.px(6), context.px(8), context.px(6))
            addView(text(context, "识别失败", 15f, INK))
            addView(button(context, "重试", INK) { again() })
            addView(button(context, "关闭", MUTED) { close() })
        })

    fun line(context: Context, text: String): View = padded(
        context,
        text(context, text, 15f, INK).apply {
            background = ground(context, 22f)
            setPadding(context.px(18), context.px(11), context.px(18), context.px(11))
            maxWidth = context.px(320)
        },
    )

    /** 撤销执行结果：成功（含是否待同步）、被后续改动覆盖（冲突）、或落盘失败可重试。 */
    enum class UndoResultKind { OK, CONFLICT, FAILED }
    data class UndoResult(val kind: UndoResultKind, val message: String = "")

    /** 改词自动记住后的悬浮提示条，可选带「撤销」按钮；等待后台落盘确认后再更新状态，绝不提前假报已撤销。 */
    fun learnToast(
        context: Context,
        text: String,
        undo: (((UndoResult) -> Unit) -> Unit)?,
        holdOpen: () -> Unit,
        close: () -> Unit,
    ): View {
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = ground(context, 22f)
            setPadding(context.px(16), context.px(8), context.px(if (undo != null) 8 else 16), context.px(8))
        }
        val msgView = text(context, text, 14.5f, INK).apply {
            maxWidth = context.px(240)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
        }
        row.addView(msgView)
        if (undo != null) {
            var busy = false
            var done = false
            row.addView(button(context, "撤销", 0xFF8FD3B3.toInt()) { v ->
                if (busy || done) return@button
                busy = true
                holdOpen()
                val btn = v as TextView
                btn.text = "撤销中"
                btn.setTextColor(MUTED)
                undo { res ->
                    busy = false
                    when (res.kind) {
                        UndoResultKind.OK -> {
                            done = true
                            if (res.message.isNotEmpty()) msgView.text = res.message
                            btn.text = "已撤销"
                            btn.setTextColor(0xFF8FD3B3.toInt())
                            btn.postDelayed(close, 800)
                        }
                        UndoResultKind.CONFLICT -> {
                            done = true
                            msgView.text = res.message.ifEmpty { "词条已被修改，请到词典确认" }
                            btn.text = "关闭"
                            btn.setTextColor(MUTED)
                            btn.setOnClickListener { close() }
                            btn.postDelayed(close, 3500)
                        }
                        UndoResultKind.FAILED -> {
                            msgView.text = res.message.ifEmpty { "撤销保存失败" }
                            btn.text = "重试"
                            btn.setTextColor(0xFFE6919F.toInt())
                        }
                    }
                }
            })
        }
        return padded(context, row)
    }

    fun card(context: Context, text: String, why: String, copy: () -> Unit, close: () -> Unit): View {
        val box = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            background = ground(context, 22f)
            setPadding(context.px(18), context.px(14), context.px(10), context.px(8))
        }
        box.addView(text(context, why, 13f, MUTED))
        box.addView(text(context, text, 16f, INK).apply {
            maxLines = 6
            ellipsize = TextUtils.TruncateAt.END
            setLineSpacing(0f, 1.25f)
            setPadding(0, context.px(6), context.px(8), context.px(6))
        })
        val row = LinearLayout(context).apply { gravity = Gravity.END }
        row.addView(button(context, "关闭", MUTED) { close() })
        row.addView(button(context, "复制", 0xFF8FD3B3.toInt()) {
            copy()
            (it as TextView).text = "已复制"
            it.postDelayed(close, 700)
        })
        box.addView(row, LinearLayout.LayoutParams(context.px(310), LinearLayout.LayoutParams.WRAP_CONTENT))
        return padded(context, box)
    }

    private fun padded(context: Context, child: View) = FrameLayout(context).apply {
        addView(child)
        setPadding(context.px(12), 0, context.px(12), 0)
    }

    private fun text(context: Context, s: String, sp: Float, ink: Int): TextView = Flag.Label(context).apply {
        text = s
        textSize = sp
        setTextColor(ink)
    }

    private fun button(context: Context, s: String, ink: Int, click: (View) -> Unit) = text(context, s, 15f, ink).apply {
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
        gravity = Gravity.CENTER
        minWidth = context.px(64)
        minHeight = context.px(44)
        setPadding(context.px(12), 0, context.px(12), 0)
        setOnClickListener(click)
    }

    private fun ground(context: Context, radius: Float) = GradientDrawable().apply {
        cornerRadius = context.px(radius.toInt()).toFloat()
        setColor(0xFA1E2226.toInt())
        setStroke(context.px(1), 0x24FFFFFF)
    }
}

fun Context.px(dp: Int): Int = (dp * resources.displayMetrics.density + 0.5f).toInt()
