package local.valley.voice

import android.Manifest
import android.app.Activity
import android.app.UiModeManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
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
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.ImageView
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

    /** 悬浮毛玻璃底栏（54dp + 12dp 悬浮间隙）下方的滚动呼吸边距，末条卡片滚到底可完整露出。 */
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

    /**
     * 页顶单行紧凑胶囊提示条（约 44dp 高）：只在「历史」与「设置」页展示，不再渲染 360px 套娃大红卡。
     * 左侧一句状态，右侧一个动作按钮。
     */
    fun populateSetupBanner(
        activity: Activity,
        container: LinearLayout,
        model: ModelDownload.Now,
        openSettings: (() -> Unit)? = null,
    ) {
        container.removeAllViews()
        val a11y = BallAlert.checkA11yState(activity)
        val micOk = activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        val modelOk = model.state == ModelDownload.State.READY
        val batOk = BallAlert.isBatteryUnrestricted(activity)
        val p = when {
            !micOk -> Prompt("允许使用麦克风", "去允许", true) {
                activity.requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 1)
            }
            a11y == A11yState.FAULTED -> Prompt("悬浮球无障碍已掉线", "去恢复", true) {
                BallAlert.openAccessibilitySettings(activity)
            }
            a11y == A11yState.DISABLED -> Prompt("悬浮球无障碍未开启", "去打开", true) {
                BallAlert.openAccessibilitySettings(activity)
            }
            !modelOk && openSettings != null -> Prompt("识别模型未就绪", "去设置", false, openSettings)
            !batOk -> Prompt("建议允许后台无限制运行", "去允许", false) {
                BallAlert.openBatteryWhitelist(activity)
            }
            else -> {
                container.visibility = View.GONE
                return
            }
        }
        container.visibility = View.VISIBLE
        val d = activity.resources.displayMetrics.density
        val bgColor = activity.getColor(if (p.danger) R.color.danger_soft else R.color.amber_soft)
        val bar = row(activity).apply {
            minimumHeight = activity.px(44)
            setPadding(activity.px(14), activity.px(4), activity.px(6), activity.px(4))
            background = GradientDrawable().apply {
                cornerRadius = 22f * d
                setColor(bgColor)
            }
            addView(
                label(activity, p.status, FS_HINT, if (p.danger) R.color.danger else R.color.amber_ink, bold = true),
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) },
            )
            val btn = pill(activity, p.label, primary = !p.danger, danger = p.danger, onClick = p.action).apply {
                minHeight = activity.px(32)
                setPadding(activity.px(12), activity.px(2), activity.px(12), activity.px(2))
            }
            addView(btn)
        }
        container.addView(bar, wide(activity, top = 8))
    }

    private class Prompt(val status: String, val label: String, val danger: Boolean, val action: () -> Unit)

    fun modelRow(context: Context, model: ModelDownload.Now, onRestart: (Boolean) -> Unit): View = when (model.state) {
        ModelDownload.State.READY -> item(context, model.title.ifEmpty { "Cohere Transcribe 2.0" }, tag(context, "已就绪 · ${model.sizeLabel.ifEmpty { "1.6 GB" }}", R.color.accent_soft, R.color.accent_ink_soft))
        ModelDownload.State.RUNNING -> item(context, "正在下载识别模型", numLabel(context, "${model.percent}%", FS_BODY, R.color.muted))
        ModelDownload.State.CHECKING -> item(context, "正在核对识别模型", label(context, "快好了", FS_BODY, R.color.muted))
        ModelDownload.State.WAITING_NETWORK -> item(context, "识别模型下到 ${model.percent}%", label(context, "等网络", FS_BODY, R.color.muted))
        ModelDownload.State.WAITING_WIFI -> item(context, "识别模型 ${model.sizeLabel.ifEmpty { "1.6 GB" }}，等 Wi-Fi", pill(context, "用流量下", primary = true) { onRestart(true) })
        else -> item(context, "识别模型${model.why}", pill(context, "重新下载", primary = true) { onRestart(false) })
    }

    fun column(context: Context) = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }

    fun row(context: Context) = LinearLayout(context).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
    }

    fun card(context: Context, radiusDp: Int = AlightGlass.CARD_RADIUS_DP, heroTint: Boolean = false) = column(context).apply {
        background = AlightGlass.cardDrawable(context, radiusDp, heroTint)
        clipToOutline = true
        if (AlightGlass.isDark(context)) {
            elevation = 0f
        } else {
            elevation = 1.5f * context.resources.displayMetrics.density
            outlineAmbientShadowColor = 0x18142E26
            outlineSpotShadowColor = 0x22142E26
        }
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

    fun item(context: Context, title: String, end: View?, subtitle: String? = null, showChevron: Boolean = false) = row(context).apply {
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
        end?.let(::addView)
        if (showChevron) {
            addView(vectorIcon(context, R.drawable.ic_chevron_right, 14, R.color.faint), LinearLayout.LayoutParams(context.px(14), context.px(14)).apply {
                marginStart = context.px(5)
            })
        }
    }

    fun pill(
        context: Context,
        text: String,
        primary: Boolean = false,
        danger: Boolean = false,
        heightDp: Int = 38,
        onClick: () -> Unit,
    ): TextView {
        val fgRes = when {
            danger -> R.color.danger
            primary -> R.color.primary_ink
            else -> R.color.ink
        }
        val contentBg = when {
            danger -> GradientDrawable().apply {
                cornerRadius = context.px(999).toFloat()
                setColor(context.getColor(R.color.danger_soft))
            }
            primary -> AlightGlass.primaryPillDrawable(context)
            else -> AlightGlass.softPillDrawable(context)
        }
        return label(context, text, FS_HINT, fgRes, bold = true).apply {
            gravity = Gravity.CENTER
            minHeight = context.px(heightDp)
            includeFontPadding = false
            maxLines = 1
            setPadding(context.px(15), 0, context.px(15), 0)
            background = RippleDrawable(
                ColorStateList.valueOf(context.getColor(R.color.outline)),
                contentBg,
                GradientDrawable().apply {
                    setColor(-1)
                    cornerRadius = context.px(999).toFloat()
                },
            )
            pressFeedback(this)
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
        background = ripple(context, radiusDp = AlightGlass.PILL_RADIUS_DP)
        if (onClick != null) setOnClickListener { onClick() }
    }

    fun tag(context: Context, text: String, bgRes: Int = R.color.surface_high, fgRes: Int = R.color.muted) =
        numLabel(context, text, FS_META, fgRes, weight = 500).apply {
            setPadding(context.px(9), context.px(3), context.px(9), context.px(3))
            background = GradientDrawable().apply {
                cornerRadius = context.px(999).toFloat()
                setColor(context.getColor(bgRes))
            }
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }

    fun pageTitle(context: Context, s: String) = label(context, s, FS_TITLE, R.color.ink, bold = true).apply {
        letterSpacing = -0.02f
    }

    fun label(context: Context, s: String, sp: Float, colorRes: Int, bold: Boolean = false): TextView = Flag.Label(context).apply {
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

    fun vectorIcon(
        context: Context,
        iconRes: Int,
        sizeDp: Int = 20,
        colorRes: Int = R.color.muted,
        desc: String? = null,
    ): ImageView = ImageView(context).apply {
        setImageResource(iconRes)
        imageTintList = ColorStateList.valueOf(context.getColor(colorRes))
        scaleType = ImageView.ScaleType.FIT_CENTER
        contentDescription = desc
        layoutParams = ViewGroup.LayoutParams(context.px(sizeDp), context.px(sizeDp))
    }

    fun iconButton(
        context: Context,
        desc: String,
        iconRes: Int,
        tonal: Boolean = false,
        sizeDp: Int = 40,
        iconSizeDp: Int = 20,
        onClick: () -> Unit,
    ): ImageView = vectorIcon(context, iconRes, sizeDp, R.color.ink, desc).apply {
        val inset = ((sizeDp - iconSizeDp) / 2f).roundToInt()
        setPadding(context.px(inset), context.px(inset), context.px(inset), context.px(inset))
        isClickable = true
        isFocusable = true
        background = ripple(context, if (tonal) R.color.ghost_fill else null, radiusDp = sizeDp / 2)
        pressFeedback(this)
        setOnClickListener { onClick() }
    }

    fun pressFeedback(view: View) {
        view.setOnTouchListener { v, event ->
            if (v.isEnabled) {
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> v.animate().scaleX(0.97f).scaleY(0.97f).setDuration(120).start()
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> v.animate().scaleX(1f).scaleY(1f).setDuration(140).start()
                }
            }
            false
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

    /** 单行模式会重设 TextView 的行高约束，统一在最后设置触控高度。 */
    fun editorInput(context: Context, placeholder: String, value: String = "") = EditText(context).apply {
        Flag.watch(this)
        isSingleLine = true
        textSize = FS_BODY
        typeface = weight(500)
        hint = placeholder
        setText(value)
        setSelection(length())
        gravity = Gravity.CENTER_VERTICAL or Gravity.START
        setTextColor(context.getColor(R.color.ink))
        setHintTextColor(context.getColor(R.color.faint))
        setPadding(context.px(14), context.px(10), context.px(14), context.px(10))
        minHeight = context.px(50)
        background = editorBackground(context, false)
        setOnFocusChangeListener { _, focused -> background = editorBackground(context, focused) }
    }

    fun editorBackground(context: Context, focused: Boolean) =
        shape(context, R.color.surface_high, 14, stroke = false).apply {
            if (focused) setStroke(context.px(1), context.getColor(R.color.accent))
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
        val icon = vectorIcon(context, R.drawable.ic_search, sizeDp = 18, colorRes = R.color.muted)
        val input = EditText(context).apply {
            Flag.watch(this)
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
        val clearBtn = iconButton(
            context, "清空搜索", R.drawable.ic_close, sizeDp = 32, iconSizeDp = 16,
        ) {
            input.setText("")
            input.requestFocus()
        }.apply { visibility = View.GONE }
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


}
