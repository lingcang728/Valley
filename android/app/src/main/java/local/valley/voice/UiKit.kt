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
import kotlin.math.roundToInt

/**
 * 四个原生页面共用的极薄 M3 组件零件：
 * - 严格沿用桌面 6 阶字号：13 / 13.5 / 15 / 15.5 / 18 / 24~26 sp；
 * - 跟随系统字体，同时用 API 33 原生可变字重（400/500/600/700）与等宽齐线数字 `tnum` 保障中英数字排版稳定；
 * - 颜色全部走 R.color.* 五阶 Tonal Surface，自动适配浅色、深色与大字体。
 */
object UiKit {
    const val FS_META = 13f
    const val FS_HINT = 13.5f
    const val FS_BODY = 15f
    const val FS_LABEL = 15.5f
    const val FS_SECTION = 18f
    const val FS_TITLE = 24f
    const val FS_DISPLAY = 26f

    /** 悬浮毛玻璃底栏（60dp + 12dp 悬浮间隙）下方的滚动呼吸边距，末条卡片滚到底可完整露出。 */
    const val LIST_BOTTOM_PAD_DP = 96

    private val tfRegular: Typeface by lazy { Typeface.create(Typeface.DEFAULT, 400, false) }
    private val tfMedium: Typeface by lazy { Typeface.create(Typeface.DEFAULT, 500, false) }
    private val tfSemiBold: Typeface by lazy { Typeface.create(Typeface.DEFAULT, 600, false) }
    private val tfBold: Typeface by lazy { Typeface.create(Typeface.DEFAULT, 700, false) }

    fun weight(w: Int): Typeface = when {
        w >= 700 -> tfBold
        w >= 600 -> tfSemiBold
        w >= 500 -> tfMedium
        else -> tfRegular
    }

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
        BallAlert.checkA11yState(context) == A11yState.RUNNING

    fun missingStepCount(context: Context, model: ModelDownload.Now): Int {
        var n = 0
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) n++
        if (!isAccessibilityEnabled(context)) n++
        if (model.state != ModelDownload.State.READY) n++
        return n
    }

    /** 麦克风权限、悬浮球、后台保活或模型未就绪时，在页顶展示紧凑引导卡。 */
    fun populateSetupBanner(
        activity: Activity,
        container: LinearLayout,
        model: ModelDownload.Now,
        onRestartModel: (Boolean) -> Unit,
    ) {
        container.removeAllViews()
        val a11y = BallAlert.checkA11yState(activity)
        val missingRequired = buildList<View> {
            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                add(item(activity, "允许使用麦克风", pill(activity, "允许", primary = true) {
                    activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
                }))
            }
            when (a11y) {
                A11yState.DISABLED -> add(item(
                    activity,
                    "打开悬浮球无障碍服务",
                    pill(activity, "去打开", primary = true) { BallAlert.openAccessibilitySettings(activity) },
                ))
                A11yState.FAULTED -> {
                    val sub = if (BallAlert.wasRecentlyKilledBySystem(activity)) {
                        "已被系统后台清理导致掉线，请在无障碍里先关闭再重开"
                    } else {
                        "服务连接已断开，请在无障碍里先关闭再重开"
                    }
                    add(item(
                        activity,
                        "悬浮球无障碍已掉线",
                        pill(activity, "去恢复", danger = true) { BallAlert.openAccessibilitySettings(activity) },
                        subtitle = sub,
                    ))
                }
                A11yState.RUNNING -> Unit
            }
            if (model.state != ModelDownload.State.READY) {
                add(modelRow(activity, model, onRestartModel))
            }
        }
        val needBattery = !BallAlert.isBatteryUnrestricted(activity)
        val steps = buildList<View> {
            addAll(missingRequired)
            if (needBattery) {
                add(item(
                    activity,
                    "允许后台无限制运行",
                    pill(activity, "去允许", primary = missingRequired.isEmpty()) {
                        BallAlert.openBatteryWhitelist(activity)
                    },
                    subtitle = "防止系统清理导致悬浮球无障碍掉线",
                ))
            }
        }
        if (steps.isEmpty()) {
            container.visibility = View.GONE
            return
        }
        container.visibility = View.VISIBLE
        val box = card(activity, radiusDp = 16)
        val titleText = when {
            a11y == A11yState.FAULTED -> "悬浮球无障碍已掉线，当前无法语音输入"
            missingRequired.isNotEmpty() -> "还差 ${missingRequired.size} 步就可以语音输入"
            else -> "建议完成保活设置，避免悬浮球掉线"
        }
        val titleColor = if (missingRequired.isNotEmpty()) R.color.danger else R.color.amber_ink
        val head = row(activity).apply {
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(4))
            addView(label(activity, titleText, FS_HINT, titleColor, bold = true))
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
        ModelDownload.State.RUNNING -> item(context, "正在下载识别模型", numLabel(context, "${model.percent}%", FS_BODY, R.color.muted))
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
        background = AlightGlass.cardDrawable(context, radiusDp)
        clipToOutline = true
    }

    fun well(context: Context, radiusDp: Int = 14) = column(context).apply {
        background = shape(context, R.color.surface_low, radiusDp, stroke = false)
        clipToOutline = true
    }

    fun shape(context: Context, colorRes: Int, radiusDp: Int = 18, stroke: Boolean = true) = GradientDrawable().apply {
        val d = context.resources.displayMetrics.density
        cornerRadius = radiusDp * d
        setColor(context.getColor(colorRes))
        if (stroke) setStroke((0.75f * d).roundToInt().coerceAtLeast(1), context.getColor(R.color.line))
    }

    fun ripple(context: Context, groundRes: Int? = null, radiusDp: Int = 18, stroke: Boolean = false) = RippleDrawable(
        ColorStateList.valueOf(context.getColor(R.color.outline)),
        groundRes?.let { shape(context, it, radiusDp, stroke = stroke) },
        GradientDrawable().apply {
            setColor(-1)
            cornerRadius = context.px(radiusDp).toFloat()
        },
    )

    fun line(context: Context, startDp: Int = 16, endDp: Int = 0) = View(context).apply {
        setBackgroundColor(context.getColor(R.color.line))
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, (0.75f * context.resources.displayMetrics.density).roundToInt().coerceAtLeast(1)).apply {
            marginStart = context.px(startDp)
            marginEnd = context.px(endDp)
        }
    }

    fun item(context: Context, title: String, end: View, subtitle: String? = null) = row(context).apply {
        minimumHeight = context.px(56)
        setPadding(context.px(16), context.px(10), context.px(14), context.px(10))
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

    fun pill(
        context: Context,
        text: String,
        primary: Boolean = false,
        danger: Boolean = false,
        onClick: () -> Unit,
    ): TextView {
        val fgRes = when {
            danger -> R.color.danger
            primary -> R.color.accent_ink
            else -> R.color.ink
        }
        val contentBg = when {
            danger -> GradientDrawable().apply {
                cornerRadius = context.px(20).toFloat()
                setColor(context.getColor(R.color.danger_soft))
            }
            primary -> AlightGlass.primaryPillDrawable(context, 20)
            else -> AlightGlass.softPillDrawable(context, 20)
        }
        return label(context, text, FS_HINT, fgRes, bold = true).apply {
            gravity = Gravity.CENTER
            minHeight = context.px(36)
            setPadding(context.px(15), context.px(6), context.px(15), context.px(6))
            background = RippleDrawable(
                ColorStateList.valueOf(context.getColor(R.color.outline)),
                contentBg,
                GradientDrawable().apply {
                    setColor(-1)
                    cornerRadius = context.px(20).toFloat()
                },
            )
            setOnClickListener { onClick() }
        }
    }

    /** 紧凑型无边框轻操作文字按钮（用于卡片内次级操作，彻底杜绝胶囊汤）。 */
    fun textAction(
        context: Context,
        text: String,
        colorRes: Int = R.color.muted,
        onClick: (() -> Unit)? = null,
    ): TextView = label(context, text, FS_META, colorRes, bold = true).apply {
        gravity = Gravity.CENTER
        minHeight = context.px(32)
        setPadding(context.px(8), context.px(4), context.px(8), context.px(4))
        background = ripple(context, radiusDp = 10)
        if (onClick != null) setOnClickListener { onClick() }
    }

    fun tag(context: Context, text: String, bgRes: Int = R.color.surface_high, fgRes: Int = R.color.muted) =
        numLabel(context, text, FS_META, fgRes, weight = 500).apply {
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
        typeface = if (bold) weight(600) else weight(400)
    }

    /** 带 `tnum` 等宽齐线数字特性的文本（用于 KPI、时长、时间戳、计数）。 */
    fun numLabel(context: Context, s: String, sp: Float, colorRes: Int, weight: Int = 500) = TextView(context).apply {
        text = s
        textSize = sp
        setTextColor(context.getColor(colorRes))
        typeface = weight(weight)
        fontFeatureSettings = "tnum"
    }

    /** 原生 40×40dp 圆形图标按钮（用于日历/更多等顶栏动作，干净不挤占标题行）。 */
    fun iconButton(
        context: Context,
        desc: String,
        tonal: Boolean = false,
        drawGlyph: (Canvas, Float, Paint) -> Unit,
        onClick: () -> Unit,
    ): View {
        val d = context.resources.displayMetrics.density
        return object : View(context) {
            private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                style = Paint.Style.STROKE
                strokeCap = Paint.Cap.ROUND
                strokeJoin = Paint.Join.ROUND
                strokeWidth = 1.75f * d
                color = context.getColor(R.color.ink)
            }
            override fun onMeasure(w: Int, h: Int) = setMeasuredDimension((40 * d).roundToInt(), (40 * d).roundToInt())
            override fun onDraw(c: Canvas) {
                val s = 20f * d
                c.save()
                c.translate((width - s) / 2f, (height - s) / 2f)
                drawGlyph(c, s, p)
                c.restore()
            }
        }.apply {
            contentDescription = desc
            isClickable = true
            isFocusable = true
            background = ripple(context, if (tonal) R.color.surface_high else null, radiusDp = 20)
            setOnClickListener { onClick() }
        }
    }

    /** 带放大镜图标、一键清空与控制句柄的 M3 圆角搜索栏。 */
    class SearchBar(val view: LinearLayout, val input: EditText) {
        fun clear() {
            if (input.text.isNotEmpty()) input.setText("")
            input.clearFocus()
        }
        fun hasQuery(): Boolean = input.text.isNotBlank()
    }

    fun searchBox(context: Context, hintText: String, onChange: (String) -> Unit): SearchBar {
        val d = context.resources.displayMetrics.density
        val normalBg = shape(context, R.color.surface_high, 14, stroke = false)
        val focusedBg = GradientDrawable().apply {
            cornerRadius = 14f * d
            setColor(context.getColor(R.color.card))
            setStroke((1.5f * d).roundToInt().coerceAtLeast(1), context.getColor(R.color.accent))
        }
        val box = row(context).apply {
            background = normalBg
            setPadding(context.px(12), 0, context.px(6), 0)
            minimumHeight = context.px(42)
        }
        val icon = object : View(context) {
            private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                style = Paint.Style.STROKE
                strokeCap = Paint.Cap.ROUND
                strokeWidth = 1.7f * d
                color = context.getColor(R.color.muted)
            }
            override fun onMeasure(w: Int, h: Int) = setMeasuredDimension((18 * d).roundToInt(), (18 * d).roundToInt())
            override fun onDraw(c: Canvas) {
                val s = width.toFloat()
                c.drawCircle(s * 0.44f, s * 0.44f, s * 0.30f, p)
                c.drawLine(s * 0.67f, s * 0.67f, s * 0.88f, s * 0.88f, p)
            }
        }
        val input = EditText(context).apply {
            hint = hintText
            textSize = FS_BODY
            typeface = weight(400)
            setTextColor(context.getColor(R.color.ink))
            setHintTextColor(context.getColor(R.color.muted))
            isSingleLine = true
            background = null
            setPadding(context.px(8), context.px(8), context.px(6), context.px(8))
            setOnFocusChangeListener { _, hasFocus ->
                box.background = if (hasFocus) focusedBg else normalBg
            }
        }
        val clearBtn = label(context, "×", 18f, R.color.muted, bold = true).apply {
            contentDescription = "清空搜索"
            gravity = Gravity.CENTER
            visibility = View.GONE
            background = ripple(context, radiusDp = 16)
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
        box.addView(icon)
        box.addView(input, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        box.addView(clearBtn, LinearLayout.LayoutParams(context.px(32), context.px(32)))
        return SearchBar(box, input)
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

    /** 仅在后台解析显示名。没有包可见权限时省略未知包名，不额外申请应用列表权限。 */
    fun appName(context: Context, raw: String): String {
        val name = raw.trim().substringAfterLast('\\').substringAfterLast('/')
        if (name.endsWith(".exe", ignoreCase = true)) return name.dropLast(4)
        return when (name) {
            "", "null" -> ""
            "com.heytap.quicksearchbox", "com.oppo.quicksearchbox" -> "全局搜索"
            "local.valley.voice" -> "山谷"
            "com.tencent.mm" -> "微信"
            "com.tencent.mobileqq" -> "QQ"
            "com.openai.chatgpt" -> "ChatGPT"
            "com.deepseek.chat" -> "DeepSeek"
            "com.android.chrome" -> "Chrome"
            else -> if ('.' !in name) name else runCatching {
                val pm = context.packageManager
                val info = pm.getApplicationInfo(name, android.content.pm.PackageManager.ApplicationInfoFlags.of(0))
                pm.getApplicationLabel(info).toString().takeUnless { it == name }.orEmpty()
            }.getOrDefault("")
        }
    }

    fun formatDuration(ms: Long): String {
        val min = (ms / 60_000.0).let { kotlin.math.round(it).toLong() }
        if (min < 60) return "$min 分钟"
        return "${min / 60} 小时 ${min % 60} 分"
    }

    fun formatCount(n: Long): String = java.text.NumberFormat.getIntegerInstance(java.util.Locale.US).format(n)

    fun formatYuan(v: Double): String = if (v > 0 && v < 0.01) "<¥0.01" else String.format(java.util.Locale.US, "¥%.2f", v)

    /** 绘制标准日历线性图标（用于历史页顶栏）。 */
    fun drawCalendarGlyph(c: Canvas, s: Float, p: Paint) {
        val r = RectF(s * 0.14f, s * 0.22f, s * 0.86f, s * 0.86f)
        c.drawRoundRect(r, s * 0.14f, s * 0.14f, p)
        c.drawLine(s * 0.14f, s * 0.42f, s * 0.86f, s * 0.42f, p)
        c.drawLine(s * 0.34f, s * 0.12f, s * 0.34f, s * 0.28f, p)
        c.drawLine(s * 0.66f, s * 0.12f, s * 0.66f, s * 0.28f, p)
    }

    /** 绘制三点「更多」图标。 */
    fun drawMoreGlyph(c: Canvas, s: Float, p: Paint) {
        val prev = p.style
        p.style = Paint.Style.FILL
        val rad = s * 0.085f
        c.drawCircle(s * 0.22f, s * 0.50f, rad, p)
        c.drawCircle(s * 0.50f, s * 0.50f, rad, p)
        c.drawCircle(s * 0.78f, s * 0.50f, rad, p)
        p.style = prev
    }
}
