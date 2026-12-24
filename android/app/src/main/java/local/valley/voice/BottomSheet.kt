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
import android.widget.FrameLayout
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
    private val dialog = Dialog(activity).apply {
        requestWindowFeature(Window.FEATURE_NO_TITLE)
        setCancelable(true)
        setCanceledOnTouchOutside(true)
    }

    private val sheetView: LinearLayout
    private val springBack: SpringAnimation
    private var dismissLocked = false

    init {
        val density = activity.resources.displayMetrics.density
        val scrim = FrameLayout(activity).apply {
            setBackgroundColor(activity.getColor(R.color.sheet_scrim))
            setOnClickListener { if (!dismissLocked) dismiss() }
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

        val head = UiKit.row(activity).apply {
            setPadding(0, 0, 0, activity.px(10))
            addView(
                UiKit.label(activity, title, UiKit.FS_SECTION, R.color.ink, bold = true),
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
            )
            val closeBtn = UiKit.label(activity, "×", 20f, R.color.muted, bold = true).apply {
                contentDescription = "关闭面板"
                gravity = Gravity.CENTER
                background = UiKit.ripple(activity, R.color.surface_high, radiusDp = 18)
                setOnClickListener { if (!dismissLocked) dismiss() }
            }
            addView(closeBtn, LinearLayout.LayoutParams(activity.px(36), activity.px(36)))
        }
        attachSwipeDismiss(head)
        sheetView.addView(head)

        val body = UiKit.column(activity)
        contentBuilder(this, body)
        val scroll = ScrollView(activity).apply {
            isFillViewport = false
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            addView(body, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
        val maxBodyH = (activity.resources.displayMetrics.heightPixels * 0.72f).toInt()
        sheetView.addView(scroll, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        scroll.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
            if (v.height > maxBodyH) {
                v.layoutParams = (v.layoutParams as LinearLayout.LayoutParams).apply { height = maxBodyH }
            }
        }

        scrim.setOnApplyWindowInsetsListener { _, insets ->
            val sys = insets.getInsets(WindowInsets.Type.systemBars())
            val ime = insets.getInsets(WindowInsets.Type.ime())
            val bottomPad = max(sys.bottom, ime.bottom) + activity.px(20)
            sheetView.setPadding(activity.px(18), activity.px(10), activity.px(18), bottomPad)
            insets
        }

        scrim.addView(sheetView, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM))
        dialog.setContentView(scrim)
        dialog.window?.apply {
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
                    if (dragging && (sheetView.translationY > activity.px(72) || vy > 1200f)) {
                        dismiss()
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

    fun setLocked(locked: Boolean) {
        dismissLocked = locked
        dialog.setCancelable(!locked)
        dialog.setCanceledOnTouchOutside(!locked)
    }

    fun show() {
        sheetView.translationY = activity.px(42).toFloat()
        sheetView.alpha = 0f
        dialog.show()
        sheetView.animate().alpha(1f).setDuration(160).start()
        springBack.setStartVelocity(0f).start()
    }

    fun dismiss() {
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
