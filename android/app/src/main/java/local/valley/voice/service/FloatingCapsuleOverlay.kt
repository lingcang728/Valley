package local.valley.voice.service

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.abs

/**
 * 无障碍悬浮层控制器（API 33+）。
 * - 使用 TYPE_ACCESSIBILITY_OVERLAY + FLAG_NOT_FOCUSABLE：绝不抢走微信/QQ/备忘录输入框焦点，原生保留小布键盘。
 * - 默认交互：独立「×」取消按钮 + 录音状态胶囊 + 独立「✓」完成按钮（无复杂滑动误触）。
 * - 降级手动复制卡：仅在用户明确点击「手动复制」时写入系统剪贴板，永不静默改写剪贴板。
 */
class FloatingCapsuleOverlay(
    private val context: Context,
    private val onStart: () -> Unit,
    private val onDone: () -> Unit,
    private val onCancel: () -> Unit,
) {
    private val windowManager = context.getSystemService(WindowManager::class.java)
    private var rootView: View? = null
    private var rootParams: WindowManager.LayoutParams? = null
    private var ballX: Int = dp(14)
    private var ballY: Int = dp(116)

    fun showIdleBall() {
        val touchSlop = dp(10)
        var downRawX = 0f
        var downRawY = 0f
        var startX = 0
        var startY = 0
        var dragged = false

        val btn = Button(context).apply {
            text = "说"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            minWidth = dp(54)
            minHeight = dp(54)
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.parseColor("#EA2F7A5D"))
                setStroke(dp(1), Color.parseColor("#77FFFFFF"))
            }
            contentDescription = "开始听写（可拖动）"
            setOnTouchListener { v, event ->
                val lp = rootParams ?: return@setOnTouchListener false
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        downRawX = event.rawX
                        downRawY = event.rawY
                        startX = lp.x
                        startY = lp.y
                        dragged = false
                        true
                    }
                    MotionEvent.ACTION_MOVE -> {
                        val dx = (downRawX - event.rawX).toInt()
                        val dy = (downRawY - event.rawY).toInt()
                        if (abs(dx) > touchSlop || abs(dy) > touchSlop) dragged = true
                        if (dragged) {
                            lp.x = (startX + dx).coerceAtLeast(dp(6))
                            lp.y = (startY + dy).coerceAtLeast(dp(48))
                            ballX = lp.x
                            ballY = lp.y
                            runCatching { windowManager.updateViewLayout(v, lp) }
                        }
                        true
                    }
                    MotionEvent.ACTION_UP -> {
                        if (!dragged) {
                            v.performClick()
                            onStart()
                        }
                        true
                    }
                    else -> false
                }
            }
        }
        mount(btn, Gravity.END or Gravity.BOTTOM, ballX, ballY)
    }

    fun showProcessingCapsule(statusLabel: String = "识别中…") {
        val pill = TextView(context).apply {
            text = statusLabel
            setTextColor(Color.parseColor("#16201B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            gravity = Gravity.CENTER
            setPadding(dp(20), dp(12), dp(20), dp(12))
            background = GradientDrawable().apply {
                cornerRadius = dp(24).toFloat()
                setColor(Color.parseColor("#E6FFFFFF"))
                setStroke(dp(1), Color.parseColor("#332F7A5D"))
            }
        }
        mount(pill, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM, 0, dp(116))
    }

    fun showRecordingCapsule(statusLabel: String = "离线听写") {
        val container = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(4), dp(4), dp(4), dp(4))
        }

        val cancelBtn = Button(context).apply {
            text = "×"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            contentDescription = "取消录音"
            background = circleBg("#E01A1C1E", "#33FFFFFF")
            setOnClickListener { onCancel() }
        }
        container.addView(cancelBtn, LinearLayout.LayoutParams(dp(48), dp(48)))

        val pill = TextView(context).apply {
            text = statusLabel
            setTextColor(Color.parseColor("#16201B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            gravity = Gravity.CENTER
            setPadding(dp(18), dp(0), dp(18), dp(0))
            background = GradientDrawable().apply {
                cornerRadius = dp(24).toFloat()
                setColor(Color.parseColor("#D8FFFFFF"))
                setStroke(dp(1), Color.parseColor("#AAFFFFFF"))
            }
        }
        container.addView(
            pill,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(48)).apply {
                marginStart = dp(8)
                marginEnd = dp(8)
            },
        )

        val doneBtn = Button(context).apply {
            text = "✓"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 18f)
            contentDescription = "完成录音"
            background = circleBg("#FF2F7A5D", "#AAFFFFFF")
            setOnClickListener { onDone() }
        }
        container.addView(doneBtn, LinearLayout.LayoutParams(dp(48), dp(48)))

        mount(container, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM, 0, dp(116))
    }

    fun showManualCopyFallbackCard(reason: String, textToCopy: String) {
        val card = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(14), dp(16), dp(14))
            background = GradientDrawable().apply {
                cornerRadius = dp(20).toFloat()
                setColor(Color.parseColor("#F5FFFFFF"))
                setStroke(dp(1), Color.parseColor("#24162C22"))
            }
        }

        val reasonView = TextView(context).apply {
            text = reason
            setTextColor(Color.parseColor("#C2413B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
        }
        card.addView(reasonView)

        val bodyView = TextView(context).apply {
            text = textToCopy
            setTextColor(Color.parseColor("#16201B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = GradientDrawable().apply {
                cornerRadius = dp(12).toFloat()
                setColor(Color.parseColor("#EFF2EE"))
            }
        }
        card.addView(
            bodyView,
            LinearLayout.LayoutParams(dp(300), LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                topMargin = dp(10)
            },
        )

        val actions = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.END
        }
        val copyBtn = Button(context).apply {
            text = "手动复制"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            background = GradientDrawable().apply {
                cornerRadius = dp(12).toFloat()
                setColor(Color.parseColor("#2F7A5D"))
            }
            setOnClickListener {
                // 仅在用户主动点击时才写入系统剪贴板
                val cm = context.getSystemService(ClipboardManager::class.java)
                cm?.setPrimaryClip(ClipData.newPlainText("山谷听写", textToCopy))
                showIdleBall()
            }
        }
        val closeBtn = Button(context).apply {
            text = "收起"
            setTextColor(Color.parseColor("#3D4A43"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            background = GradientDrawable().apply {
                cornerRadius = dp(12).toFloat()
                setColor(Color.parseColor("#EFF2EE"))
            }
            setOnClickListener { showIdleBall() }
        }
        actions.addView(copyBtn, LinearLayout.LayoutParams(0, dp(48), 1f))
        actions.addView(
            closeBtn,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(48)).apply {
                marginStart = dp(8)
            },
        )
        card.addView(
            actions,
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
                topMargin = dp(12)
            },
        )

        mount(card, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM, 0, dp(116))
    }

    fun showBriefToast(message: String) {
        val toastView = TextView(context).apply {
            text = message
            setTextColor(Color.parseColor("#16201B"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            setPadding(dp(18), dp(10), dp(18), dp(10))
            background = GradientDrawable().apply {
                cornerRadius = dp(22).toFloat()
                setColor(Color.parseColor("#E6FFFFFF"))
                setStroke(dp(1), Color.parseColor("#24162C22"))
            }
            setOnClickListener { showIdleBall() }
        }
        mount(toastView, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM, 0, dp(116))
    }

    fun dismiss() {
        rootView?.let { view ->
            runCatching { windowManager.removeView(view) }
            rootView = null
            rootParams = null
        }
    }

    private fun mount(view: View, gravity: Int, x: Int, y: Int) {
        dismiss()
        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            this.gravity = gravity
            this.x = x
            this.y = y
        }
        runCatching {
            windowManager.addView(view, params)
            rootView = view
            rootParams = params
        }
    }

    private fun circleBg(fillHex: String, strokeHex: String): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(Color.parseColor(fillHex))
            setStroke(dp(1), Color.parseColor(strokeHex))
        }

    private fun dp(value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            context.resources.displayMetrics,
        ).toInt()
}
