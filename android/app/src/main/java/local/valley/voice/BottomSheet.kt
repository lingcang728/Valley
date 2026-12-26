package local.valley.voice

import android.app.Activity
import android.app.Dialog
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.MotionEvent
import android.view.VelocityTracker
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.Window
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.TextView
import android.widget.LinearLayout
import android.widget.ScrollView
import androidx.dynamicanimation.animation.DynamicAnimation
import androidx.dynamicanimation.animation.SpringAnimation
import androidx.dynamicanimation.animation.SpringForce
import kotlin.math.max

/**
 * 统一原生 M3 底部面板：
 * - 完整适配 Edge-to-Edge 系统手势条与软键盘 Inset；
 * - 顶部抓手与标题区支持下拉跟手关闭，松手用 `SpringAnimation` 衔接速度回弹；
 * - 校验和保存失败留在面板内提示，绝不静默关闭。
 */
class BottomSheet(
    private val activity: Activity,
    title: String,
    contentBuilder: (BottomSheet, LinearLayout) -> Unit,
) {
    private val dialog = object : Dialog(activity) {
        override fun cancel() = requestClose()
    }.apply {
        requestWindowFeature(Window.FEATURE_NO_TITLE)
        setCancelable(true)
        setCanceledOnTouchOutside(true)
    }

    private val sheetView: LinearLayout
    private val springBack: SpringAnimation
    private var dismissLocked = false
    private val header: LinearLayout
    private var hasChanges: () -> Boolean = { false }
    private var firstInput: EditText? = null
    private var confirming = false
    val isShowing: Boolean get() = dialog.isShowing

    init {
        val density = activity.resources.displayMetrics.density
        val scrim = FrameLayout(activity).apply {
            setBackgroundColor(activity.getColor(R.color.sheet_scrim))
            setOnClickListener { requestClose() }
        }

        sheetView = UiKit.column(activity).apply {
            background = GradientDrawable().apply {
                val r = 28f * density
                cornerRadii = floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f)
                setColor(activity.getColor(R.color.sheet_bg))
                setStroke((0.75f * density).toInt().coerceAtLeast(1), activity.getColor(R.color.line))
            }
            setPadding(activity.px(18), activity.px(10), activity.px(18), activity.px(24))
            isClickable = true
            isFocusable = true
        }
        springBack = SpringAnimation(sheetView, DynamicAnimation.TRANSLATION_Y, 0f).apply {
            spring = SpringForce(0f).apply {
                stiffness = 700f
                dampingRatio = 0.88f
            }
        }

        val grip = View(activity).apply {
            background = GradientDrawable().apply {
                cornerRadius = 2.5f * density
                setColor(activity.getColor(R.color.outline))
            }
        }
        val gripWrap = FrameLayout(activity).apply {
            setPadding(0, activity.px(2), 0, activity.px(8))
            addView(grip, FrameLayout.LayoutParams(activity.px(36), activity.px(4), Gravity.CENTER))
        }
        attachSwipeDismiss(gripWrap)
        sheetView.addView(gripWrap, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))

        header = UiKit.row(activity).apply {
            setPadding(0, 0, 0, activity.px(10))
            addView(
                UiKit.label(activity, title, UiKit.FS_SECTION, R.color.ink, bold = true),
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
            )
            val closeBtn = UiKit.iconButton(
                activity, "关闭面板", R.drawable.ic_close, sizeDp = 36, iconSizeDp = 18,
            ) { requestClose() }
            addView(closeBtn, LinearLayout.LayoutParams(activity.px(36), activity.px(36)))
        }
        attachSwipeDismiss(header)
        sheetView.addView(header)

        val body = UiKit.column(activity)
        contentBuilder(this, body)
        val scroll = object : ScrollView(activity) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val limit = (resources.displayMetrics.heightPixels * 0.72f).toInt()
                val available = MeasureSpec.getSize(heightMeasureSpec)
                val cap = if (MeasureSpec.getMode(heightMeasureSpec) == MeasureSpec.UNSPECIFIED) limit else minOf(limit, available)
                super.onMeasure(widthMeasureSpec, MeasureSpec.makeMeasureSpec(cap, MeasureSpec.AT_MOST))
            }
        }.apply {
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            addView(body, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        sheetView.addView(scroll, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))

        scrim.setOnApplyWindowInsetsListener { _, insets ->
            val sys = insets.getInsets(WindowInsets.Type.systemBars())
            val ime = insets.getInsets(WindowInsets.Type.ime())
            val bottomPad = max(sys.bottom, ime.bottom) + activity.px(if (ime.bottom > 0) 12 else 20)
            scrim.setPadding(0, sys.top, 0, 0)
            sheetView.setPadding(activity.px(18), activity.px(10), activity.px(18), bottomPad)
            insets
        }

        scrim.addView(sheetView, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
        dialog.setContentView(scrim)
        dialog.window?.apply {
            // 只使用页面自己的遮罩，避免再叠加 Dialog 默认的系统暗层。
            clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setLayout(MATCH_PARENT, MATCH_PARENT)
            setGravity(Gravity.BOTTOM)
            setDecorFitsSystemWindows(false)
            @Suppress("DEPRECATION")
            setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
        }
    }

    private fun attachSwipeDismiss(handle: View) {
        val slop = ViewConfiguration.get(activity).scaledTouchSlop
        var downY = 0f
        var dragging = false
        var vt: VelocityTracker? = null
        handle.setOnTouchListener { _, e ->
            if (dismissLocked) return@setOnTouchListener false
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    springBack.cancel()
                    downY = e.rawY
                    dragging = false
                    vt?.recycle()
                    vt = VelocityTracker.obtain().apply { addMovement(e) }
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    vt?.addMovement(e)
                    val dy = e.rawY - downY
                    if (!dragging && dy > slop) dragging = true
                    if (dragging) sheetView.translationY = max(0f, dy)
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    vt?.addMovement(e)
                    vt?.computeCurrentVelocity(1000)
                    val vy = vt?.yVelocity ?: 0f
                    vt?.recycle()
                    vt = null
                    if (e.actionMasked == MotionEvent.ACTION_UP && dragging && (sheetView.translationY > activity.px(72) || vy > 1200f)) {
                        requestClose()
                    } else {
                        springBack.setStartVelocity(vy).start()
                    }
                    dragging = false
                    true
                }
                else -> false
            }
        }
    }

    /** 保存入口固定在标题栏，内容和软键盘高度变化时始终可达。 */
    fun editor(save: TextView, focus: EditText? = null, dirty: () -> Boolean) {
        hasChanges = dirty
        firstInput = focus
        val title = header.getChildAt(0) as TextView
        header.removeAllViews()
        header.addView(UiKit.textAction(activity, "取消") { requestClose() }.apply {
            gravity = Gravity.START or Gravity.CENTER_VERTICAL
            minHeight = activity.px(44)
        }, LinearLayout.LayoutParams(activity.px(72), WRAP_CONTENT))
        title.gravity = Gravity.CENTER
        title.maxLines = 1
        title.ellipsize = android.text.TextUtils.TruncateAt.END
        header.addView(title, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        header.addView(save, LinearLayout.LayoutParams(activity.px(72), WRAP_CONTENT))
    }

    private fun requestClose() {
        if (dismissLocked || confirming) return
        if (!hasChanges()) {
            dismiss()
            return
        }
        springBack.setStartVelocity(0f).start()
        confirming = true
        val warning = BottomSheet(activity, "放弃这次修改？") { sheet, body ->
            body.addView(UiKit.row(activity).apply {
                addView(UiKit.pill(activity, "继续编辑", primary = true, heightDp = 44) {
                    sheet.dismiss()
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(UiKit.pill(activity, "放弃修改", danger = true, heightDp = 44) {
                    sheet.dismiss()
                    dismiss()
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = activity.px(10) })
            })
        }
        warning.dialog.setOnDismissListener { confirming = false }
        warning.show()
    }

    fun setLocked(locked: Boolean) {
        dismissLocked = locked
        dialog.setCancelable(!locked)
        dialog.setCanceledOnTouchOutside(!locked)
    }

    fun show() {
        sheetView.translationY = activity.px(42).toFloat()
        sheetView.alpha = 0f
        dialog.show()
        firstInput?.let { input ->
            input.requestFocus()
            input.post {
                if (dialog.isShowing && input.hasFocus()) input.windowInsetsController?.show(WindowInsets.Type.ime())
            }
        }
        sheetView.animate().alpha(1f).setDuration(160).start()
        springBack.setStartVelocity(0f).start()
    }

    fun dismiss() {
        springBack.cancel()
        if (dialog.isShowing) dialog.dismiss()
    }

    companion object {
        fun showConfirm(
            activity: Activity,
            title: String,
            message: String,
            confirmText: String,
            danger: Boolean = true,
            onConfirm: () -> Unit,
        ) {
            BottomSheet(activity, title) { sheet, body ->
                body.addView(UiKit.label(activity, message, UiKit.FS_BODY, R.color.muted).apply {
                    setLineSpacing(0f, 1.38f)
                })
                val actions = UiKit.row(activity).apply {
                    gravity = Gravity.END
                    setPadding(0, activity.px(18), 0, 0)
                    addView(UiKit.pill(activity, "取消") { sheet.dismiss() })
                    addView(
                        UiKit.pill(activity, confirmText, primary = !danger, danger = danger) {
                            sheet.dismiss()
                            onConfirm()
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                            marginStart = activity.px(10)
                        },
                    )
                }
                body.addView(actions)
            }.show()
        }

        fun showHelp(activity: Activity, title: String, message: String) {
            BottomSheet(activity, title) { sheet, body ->
                body.addView(UiKit.label(activity, message, UiKit.FS_BODY, R.color.ink).apply {
                    setLineSpacing(0f, 1.42f)
                })
                val actions = UiKit.row(activity).apply {
                    gravity = Gravity.END
                    setPadding(0, activity.px(18), 0, 0)
                    addView(UiKit.pill(activity, "知道了", primary = true) { sheet.dismiss() })
                }
                body.addView(actions)
            }.show()
        }
    }
}
