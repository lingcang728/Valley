package local.valley.voice

import android.Manifest
import android.app.Activity
import android.app.UiModeManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.provider.Settings
import android.text.Editable
import android.text.SpannableString
import android.text.Spanned
import android.text.TextUtils
import android.text.TextWatcher
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.max

/**
 * 四个原生页面共用的极薄小零件：
 * - 严格沿用桌面 6 阶字号：13 / 13.5 / 15 / 15.5 / 18 / 26 sp（最小 13）
 * - 颜色全部走 R.color.*，自动适配浅色、深色与大字体
 */
object UiKit {
    const val FS_META = 13f
    const val FS_HINT = 13.5f
    const val FS_BODY = 15f
    const val FS_LABEL = 15.5f
    const val FS_SECTION = 18f
    const val FS_DISPLAY = 26f
    /** 给底部 64 dp 悬浮底栏留出的列表滚动净空。 */
    const val DOCK_CLEARANCE_DP = 96

    fun applyThemeMode(context: Context, mode: String) {
        val mgr = context.getSystemService(UiModeManager::class.java) ?: return
        val target = when (mode) {
            "light" -> UiModeManager.MODE_NIGHT_NO
            "dark" -> UiModeManager.MODE_NIGHT_YES
            else -> UiModeManager.MODE_NIGHT_AUTO
        }
        runCatching { mgr.setApplicationNightMode(target) }
    }

    fun isAccessibilityEnabled(context: Context): Boolean =
        Settings.Secure.getString(context.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
            .orEmpty()
            .split(':')
            .any { it.startsWith("${context.packageName}/") }

    fun missingStepCount(context: Context, model: ModelDownload.Now): Int {
        var n = 0
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) n++
        if (!isAccessibilityEnabled(context)) n++
        if (model.state != ModelDownload.State.READY) n++
        return n
    }

    /** 麦克风权限、悬浮球或模型未就绪时，在各页顶部展示「还差 N 步」。 */
    fun populateSetupBanner(
        activity: Activity,
        container: LinearLayout,
        model: ModelDownload.Now,
        onRestartModel: (Boolean) -> Unit,
    ) {
        container.removeAllViews()
        val steps = buildList<View> {
            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                add(item(activity, "允许使用麦克风", pill(activity, "允许", primary = true) {
                    activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
                }))
            }
            if (!isAccessibilityEnabled(activity)) {
                add(item(activity, "打开悬浮球无障碍服务", pill(activity, "去打开", primary = true) {
                    activity.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                }))
            }
            if (model.state != ModelDownload.State.READY) {
                add(modelRow(activity, model, onRestartModel))
            }
        }
        if (steps.isEmpty()) {
            container.visibility = View.GONE
            return
        }
        container.visibility = View.VISIBLE
        val box = card(activity)
        val head = row(activity).apply {
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(4))
            addView(label(activity, "还差 ${steps.size} 步就可以语音输入", FS_HINT, R.color.danger, bold = true))
        }
        box.addView(head)
        steps.forEachIndexed { idx, step ->
            if (idx > 0) box.addView(line(activity))
            box.addView(step)
        }
        container.addView(box, wide(activity, top = 10))
    }

    fun modelRow(context: Context, model: ModelDownload.Now, onRestart: (Boolean) -> Unit): View = when (model.state) {
        ModelDownload.State.READY -> item(context, "Cohere Transcribe 2.0", tag(context, "已就绪 · 1.6 GB", R.color.accent_soft, R.color.accent_ink_soft))
        ModelDownload.State.RUNNING -> item(context, "正在下载识别模型", label(context, "${model.percent}%", FS_BODY, R.color.muted))
        ModelDownload.State.CHECKING -> item(context, "正在核对识别模型", label(context, "快好了", FS_BODY, R.color.muted))
        ModelDownload.State.WAITING_NETWORK -> item(context, "识别模型下到 ${model.percent}%", label(context, "等网络", FS_BODY, R.color.muted))
        ModelDownload.State.WAITING_WIFI -> item(context, "识别模型 1.6 GB，等 Wi-Fi", pill(context, "用流量下", primary = true) { onRestart(true) })
        else -> item(context, "识别模型${model.why}", pill(context, "重新下载", primary = true) { onRestart(false) })
    }

    fun column(context: Context) = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }

    fun row(context: Context) = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    fun card(context: Context, radiusDp: Int = 18) = column(context).apply {
        background = shape(context, R.color.card, radiusDp, stroke = true)
        clipToOutline = true
    }

    fun well(context: Context, radiusDp: Int = 14) = column(context).apply {
        background = shape(context, R.color.inset, radiusDp, stroke = false)
        clipToOutline = true
    }

    fun shape(context: Context, colorRes: Int, radiusDp: Int = 18, stroke: Boolean = true) = GradientDrawable().apply {
        cornerRadius = context.px(radiusDp).toFloat()
        setColor(context.getColor(colorRes))
        if (stroke) setStroke(context.px(1), context.getColor(R.color.line))
    }

    fun ripple(context: Context, groundRes: Int? = null, radiusDp: Int = 18) = RippleDrawable(
        ColorStateList.valueOf(context.getColor(R.color.line)),
        groundRes?.let { shape(context, it, radiusDp) },
        GradientDrawable().apply {
            setColor(-1)
            cornerRadius = context.px(radiusDp).toFloat()
        },
    )

    fun line(context: Context, startDp: Int = 16) = View(context).apply {
        setBackgroundColor(context.getColor(R.color.line))
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, context.px(1)).apply {
            marginStart = context.px(startDp)
        }
    }

    fun item(context: Context, title: String, end: View, subtitle: String? = null) = row(context).apply {
        minimumHeight = context.px(54)
        setPadding(context.px(16), activityPadV(context), context.px(14), activityPadV(context))
        val left = column(context).apply {
            addView(label(context, title, FS_BODY, R.color.ink))
            if (!subtitle.isNullOrEmpty()) {
                addView(label(context, subtitle, FS_META, R.color.muted).apply {
                    setPadding(0, context.px(2), 0, 0)
                })
            }
        }
        addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = context.px(10) })
        addView(end)
    }

    private fun activityPadV(context: Context) = context.px(10)

    fun pill(
        context: Context,
        text: String,
        primary: Boolean = false,
        danger: Boolean = false,
        onClick: () -> Unit,
    ): TextView {
        val bgRes = when {
            danger -> R.color.danger_soft
            primary -> R.color.accent
            else -> R.color.inset
        }
        val fgRes = when {
            danger -> R.color.danger
            primary -> R.color.accent_ink
            else -> R.color.ink
        }
        return label(context, text, FS_HINT, fgRes, bold = true).apply {
            gravity = Gravity.CENTER
            minHeight = context.px(34)
            setPadding(context.px(14), context.px(6), context.px(14), context.px(6))
            background = RippleDrawable(
                ColorStateList.valueOf(context.getColor(R.color.line)),
                GradientDrawable().apply {
                    cornerRadius = context.px(17).toFloat()
                    setColor(context.getColor(bgRes))
                },
                GradientDrawable().apply {
                    setColor(-1)
                    cornerRadius = context.px(17).toFloat()
                },
            )
            setOnClickListener { onClick() }
        }
    }

    fun tag(context: Context, text: String, bgRes: Int = R.color.inset, fgRes: Int = R.color.muted) =
        label(context, text, FS_META, fgRes, bold = true).apply {
            setPadding(context.px(9), context.px(3), context.px(9), context.px(3))
            background = GradientDrawable().apply {
                cornerRadius = context.px(10).toFloat()
                setColor(context.getColor(bgRes))
            }
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }

    fun label(context: Context, s: String, sp: Float, colorRes: Int, bold: Boolean = false) = TextView(context).apply {
        text = s
        textSize = sp
        setTextColor(context.getColor(colorRes))
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    /** 带清空按钮的圆角搜索栏。 */
    fun searchBox(context: Context, hintText: String, onChange: (String) -> Unit): LinearLayout {
        val box = row(context).apply {
            background = shape(context, R.color.card, 14, stroke = true)
            setPadding(context.px(12), context.px(2), context.px(6), context.px(2))
            minimumHeight = context.px(44)
        }
        val input = EditText(context).apply {
            hint = hintText
            textSize = FS_BODY
            setTextColor(context.getColor(R.color.ink))
            setHintTextColor(context.getColor(R.color.muted))
            isSingleLine = true
            background = null
            setPadding(context.px(2), context.px(8), context.px(6), context.px(8))
        }
        val clearBtn = label(context, "×", 18f, R.color.muted, bold = true).apply {
            contentDescription = "清空搜索"
            gravity = Gravity.CENTER
            visibility = View.GONE
            background = ripple(context, R.color.inset, radiusDp = 16)
            setOnClickListener {
                input.setText("")
                input.requestFocus()
            }
        }
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                val value = s?.toString().orEmpty()
                clearBtn.visibility = if (value.isNotEmpty()) View.VISIBLE else View.GONE
                onChange(value)
            }
            override fun afterTextChanged(s: Editable?) = Unit
        })
        box.addView(input, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        box.addView(clearBtn, LinearLayout.LayoutParams(context.px(32), context.px(32)))
        return box
    }

    /** 搜索命中高亮（大小写不敏感）。 */
    fun highlight(context: Context, text: String, query: String): CharSequence {
        val q = query.trim()
        if (q.isEmpty() || text.isEmpty()) return text
        val lowerText = text.lowercase()
        val lowerQ = q.lowercase()
        var idx = lowerText.indexOf(lowerQ)
        if (idx < 0) return text
        val span = SpannableString(text)
        val bg = context.getColor(R.color.mark_bg)
        val fg = context.getColor(R.color.accent_ink_soft)
        while (idx >= 0) {
            val end = (idx + lowerQ.length).coerceAtMost(text.length)
            span.setSpan(BackgroundColorSpan(bg), idx, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            span.setSpan(ForegroundColorSpan(fg), idx, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            idx = lowerText.indexOf(lowerQ, end)
        }
        return span
    }

    /** 轻量流式换行容器，用于词条别名标签和场景提示词标签。 */
    class ChipFlowLayout(context: Context, hGapDp: Int = 8, vGapDp: Int = 8) : ViewGroup(context) {
        private val hGap = context.px(hGapDp)
        private val vGap = context.px(vGapDp)

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val maxW = MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight
            val childWSpec = MeasureSpec.makeMeasureSpec(max(0, maxW), MeasureSpec.AT_MOST)
            val childHSpec = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
            var x = 0
            var y = 0
            var rowH = 0
            for (i in 0 until childCount) {
                val child = getChildAt(i)
                if (child.visibility == GONE) continue
                child.measure(childWSpec, childHSpec)
                val cw = child.measuredWidth
                val ch = child.measuredHeight
                if (x > 0 && x + cw > maxW) {
                    x = 0
                    y += rowH + vGap
                    rowH = 0
                }
                x += cw + hGap
                rowH = max(rowH, ch)
            }
            val desiredH = paddingTop + paddingBottom + y + rowH
            setMeasuredDimension(
                resolveSize(MeasureSpec.getSize(widthMeasureSpec), widthMeasureSpec),
                resolveSize(desiredH, heightMeasureSpec),
            )
        }

        override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
            val maxW = r - l - paddingLeft - paddingRight
            var x = paddingLeft
            var y = paddingTop
            var rowH = 0
            for (i in 0 until childCount) {
                val child = getChildAt(i)
                if (child.visibility == GONE) continue
                val cw = child.measuredWidth
                val ch = child.measuredHeight
                if (x > paddingLeft && x - paddingLeft + cw > maxW) {
                    x = paddingLeft
                    y += rowH + vGap
                    rowH = 0
                }
                child.layout(x, y, x + cw, y + ch)
                x += cw + hGap
                rowH = max(rowH, ch)
            }
        }
    }

    fun wide(context: Context, top: Int = 0, bottom: Int = 0) =
        LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
            topMargin = context.px(top)
            bottomMargin = context.px(bottom)
        }

    fun formatDuration(ms: Long): String {
        val min = (ms / 60_000.0).let { kotlin.math.round(it).toLong() }
        if (min < 60) return "$min 分钟"
        return "${min / 60} 小时 ${min % 60} 分"
    }

    fun formatCount(n: Long): String = java.text.NumberFormat.getIntegerInstance(java.util.Locale.US).format(n)

    fun formatYuan(v: Double): String = if (v > 0 && v < 0.01) "<¥0.01" else String.format(java.util.Locale.US, "¥%.2f", v)

    /** 底部导航极简线性图标（零 emoji、零第三方图标库依赖）。 */
    class NavIcon(context: Context, private val kind: Int) : View(context) {
        var active = false
            set(v) {
                field = v
                invalidate()
            }

        private val d = resources.displayMetrics.density
        private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
            strokeWidth = 1.9f * d
        }
        private val rect = RectF()

        override fun onMeasure(w: Int, h: Int) = setMeasuredDimension((22 * d).toInt(), (22 * d).toInt())

        override fun onDraw(c: Canvas) {
            stroke.color = context.getColor(if (active) R.color.accent_ink_soft else R.color.muted)
            val s = width.toFloat()
            when (kind) {
                // 0: 洞察（三根柱子）
                0 -> {
                    c.drawLine(s * 0.22f, s * 0.78f, s * 0.22f, s * 0.48f, stroke)
                    c.drawLine(s * 0.50f, s * 0.78f, s * 0.50f, s * 0.22f, stroke)
                    c.drawLine(s * 0.78f, s * 0.78f, s * 0.78f, s * 0.36f, stroke)
                }
                // 1: 历史（时钟）
                1 -> {
                    val r = s * 0.36f
                    c.drawCircle(s * 0.5f, s * 0.5f, r, stroke)
                    c.drawLine(s * 0.5f, s * 0.5f, s * 0.5f, s * 0.30f, stroke)
                    c.drawLine(s * 0.5f, s * 0.5f, s * 0.66f, s * 0.58f, stroke)
                }
                // 2: 词典（书页）
                2 -> {
                    rect.set(s * 0.20f, s * 0.16f, s * 0.80f, s * 0.84f)
                    c.drawRoundRect(rect, 2.5f * d, 2.5f * d, stroke)
                    c.drawLine(s * 0.34f, s * 0.38f, s * 0.66f, s * 0.38f, stroke)
                    c.drawLine(s * 0.34f, s * 0.54f, s * 0.60f, s * 0.54f, stroke)
                    c.drawLine(s * 0.34f, s * 0.70f, s * 0.52f, s * 0.70f, stroke)
                }
                // 3: 设置（三条滑块）
                else -> {
                    c.drawLine(s * 0.16f, s * 0.28f, s * 0.84f, s * 0.28f, stroke)
                    c.drawLine(s * 0.16f, s * 0.52f, s * 0.84f, s * 0.52f, stroke)
                    c.drawLine(s * 0.16f, s * 0.76f, s * 0.84f, s * 0.76f, stroke)
                    stroke.style = Paint.Style.FILL
                    c.drawCircle(s * 0.36f, s * 0.28f, 2.5f * d, stroke)
                    c.drawCircle(s * 0.66f, s * 0.52f, 2.5f * d, stroke)
                    c.drawCircle(s * 0.42f, s * 0.76f, 2.5f * d, stroke)
                    stroke.style = Paint.Style.STROKE
                }
            }
        }
    }
}
