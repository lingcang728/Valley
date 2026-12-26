package local.valley.voice

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Path
import android.graphics.Shader
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.drawable.GradientDrawable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.AbsoluteSizeSpan
import android.text.style.ForegroundColorSpan
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.round

/**
 * 洞察页（原生安卓 M3 重构）：
 * - 全指标开启 `tnum` 等宽齐线数字；「8 小时 37 分」用主数字 26sp + 柔和单位 13.5sp 与相邻卡片视觉基线齐平；
 * - 去除卡片内教学灰字（如「终稿字数 ÷ 录音时长」「点按或拖动方格查看当天字数」），默认展示最近真实活跃日数据；
 * - 热力图与柱状图横滑时干净锁住外层 `ViewPager2`，避免手势误切页。
 */
class InsightsTab(
    private val activity: Activity,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
    private val onContentScrolled: () -> Unit = {},
) {
    private val reqSeq = AtomicLong(0)
    private var scope = "all"
    private lateinit var pageView: LinearLayout
    private lateinit var setupBox: LinearLayout
    private lateinit var streakTag: TextView
    private lateinit var bodyBox: LinearLayout

    val root: View = buildView()

    fun setBottomInset(insetPx: Int) {
        if (::pageView.isInitialized) {
            pageView.setPadding(
                activity.px(16),
                activity.px(10),
                activity.px(16),
                activity.px(UiKit.LIST_BOTTOM_PAD_DP) + insetPx,
            )
        }
    }

    private fun buildView(): View {
        val page = UiKit.column(activity).apply {
            setPadding(activity.px(16), activity.px(10), activity.px(16), activity.px(UiKit.LIST_BOTTOM_PAD_DP))
        }
        pageView = page
        val header = UiKit.row(activity).apply {
            minimumHeight = activity.px(44)
            addView(UiKit.pageTitle(activity, "洞察"))
            streakTag = UiKit.tag(activity, "", R.color.accent_soft, R.color.accent_ink_soft).apply {
                visibility = View.GONE
            }
            addView(streakTag, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                marginStart = activity.px(10)
            })
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            val seg = Segment(activity, listOf("全部", "电脑", "手机"), 0, compact = true) { idx ->
                scope = when (idx) {
                    1 -> "valley"
                    2 -> "phone"
                    else -> "all"
                }
                refreshData()
            }
            addView(seg)
        }
        page.addView(header)
        setupBox = UiKit.column(activity)
        page.addView(setupBox)
        bodyBox = UiKit.column(activity)
        page.addView(bodyBox, UiKit.wide(activity, top = 12))

        return ScrollView(activity).apply {
            isFillViewport = true
            clipToPadding = false
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            setOnScrollChangeListener { _, _, _, _, _ -> onContentScrolled() }
            addView(page)
        }
    }

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
    }

    fun refreshData() {
        val seq = reqSeq.incrementAndGet()
        val sc = scope
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.insightsSummary(sc) }.getOrDefault("{}")
            val json = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                render(json)
            }
        }
    }

    private data class DayRec(
        val day: String,
        val count: Long,
        val chars: Long,
        val ms: Long,
        val apiCalls: Long,
        val prompt: Long,
        val hit: Long,
        val completion: Long,
        val cost: Double,
    )

    private fun render(o: JSONObject) {
        bodyBox.removeAllViews()
        val err = o.optString("error")
        if (err.isNotEmpty()) {
            bodyBox.addView(UiKit.card(activity).apply {
                setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
                addView(UiKit.label(activity, err, UiKit.FS_HINT, R.color.danger))
            })
            return
        }

        val totalChars = o.optLong("total_chars")
        val totalMs = o.optLong("total_ms")
        val totalCount = o.optLong("total_count")
        val wpm = o.optLong("wpm")
        val todayChars = o.optLong("today_chars")
        val todayMs = o.optLong("today_ms")
        val todayCount = o.optLong("today_count")
        val streakCur = o.optLong("streak_current")
        val streakBest = o.optLong("streak_best")
        val activeYear = o.optLong("active_days_year")
        val totalCost = o.optDouble("total_cost", 0.0)
        val totalApiCalls = o.optLong("total_api_calls")
        val totalPrompt = o.optLong("total_prompt")
        val totalHit = o.optLong("total_hit")
        val totalCompletion = o.optLong("total_completion")
        val todayStr = o.optString("today")

        if (streakCur > 0) {
            streakTag.text = "连续 $streakCur 天"
            streakTag.visibility = View.VISIBLE
        } else {
            streakTag.visibility = View.GONE
        }

        val dayMap = HashMap<String, DayRec>()
        val arr = o.optJSONArray("days")
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val d = arr.getJSONObject(i)
                val key = d.optString("day")
                if (key.isNotEmpty()) {
                    dayMap[key] = DayRec(
                        day = key,
                        count = d.optLong("count"),
                        chars = d.optLong("chars"),
                        ms = d.optLong("ms"),
                        apiCalls = d.optLong("api_calls"),
                        prompt = d.optLong("prompt"),
                        hit = d.optLong("hit"),
                        completion = d.optLong("completion"),
                        cost = d.optDouble("cost", 0.0),
                    )
                }
            }
        }

        val avgPerTurn = if (totalCount > 0) round(totalChars.toDouble() / totalCount).toLong() else 0L

        // 1. 4 张核心数字卡（2×2，等宽数字齐线基线）
        val row1 = UiKit.row(activity).apply {
            addView(
                kpiCard(
                    "口述字数",
                    UiKit.formatCount(totalChars),
                    if (todayChars > 0) "今日 +${UiKit.formatCount(todayChars)} 字" else "今日暂无记录",
                    brand = true,
                ),
                LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { marginEnd = activity.px(10) },
            )
            addView(
                kpiCard(
                    "总口述时长",
                    styledDuration(totalMs),
                    if (todayMs > 0) "今日 ${UiKit.formatDuration(todayMs)}" else "山谷历史累计",
                    brand = false,
                ),
                LinearLayout.LayoutParams(0, MATCH_PARENT, 1f),
            )
        }
        val row2 = UiKit.row(activity).apply {
            addView(
                kpiCard(
                    "每分钟字数",
                    UiKit.formatCount(wpm),
                    if (avgPerTurn > 0) "均次 ${UiKit.formatCount(avgPerTurn)} 字" else "按录音时长",
                    brand = false,
                ),
                LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { marginEnd = activity.px(10) },
            )
            val srcNote = when (scope) {
                "valley" -> "电脑记录"
                "phone" -> "手机记录"
                else -> "山谷全部"
            }
            addView(
                kpiCard(
                    "听写次数",
                    UiKit.formatCount(totalCount),
                    if (todayCount > 0) "今日 ${UiKit.formatCount(todayCount)} 次" else srcNote,
                    brand = false,
                ),
                LinearLayout.LayoutParams(0, MATCH_PARENT, 1f),
            )
        }
        bodyBox.addView(row1)
        bodyBox.addView(row2, UiKit.wide(activity, top = 10))

        // 2. 活跃热力图
        bodyBox.addView(buildHeatmapCard(dayMap, todayStr, activeYear, streakBest), UiKit.wide(activity, top = 12))

        // 3. 近 30 天口述字数
        val last30 = buildLast30(dayMap, todayStr)
        bodyBox.addView(buildWords30Card(last30), UiKit.wide(activity, top = 12))

        // 4. DeepSeek 花费
        bodyBox.addView(
            buildSpendCard(last30, dayMap, todayStr, totalCost, totalApiCalls, totalPrompt, totalHit, totalCompletion),
            UiKit.wide(activity, top = 12),
        )
        bodyBox.post { onContentScrolled() }
    }

    /** 把「8 小时 37 分」拆成 26sp 主数值 + 13.5sp 柔和单位，与旁边 26sp 数字卡完全齐平。 */
    private fun styledDuration(ms: Long): CharSequence {
        val min = round(ms / 60_000.0).toLong()
        val unitColor = activity.getColor(R.color.muted)
        val unitSize = (13.5f * activity.resources.displayMetrics.scaledDensity).toInt()
        val sb = SpannableStringBuilder()
        fun addUnit(u: String) {
            val s = sb.length
            sb.append(u)
            sb.setSpan(AbsoluteSizeSpan(unitSize, false), s, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            sb.setSpan(ForegroundColorSpan(unitColor), s, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
        if (min < 60) {
            sb.append("$min")
            addUnit(" 分")
        } else {
            sb.append("${min / 60}")
            addUnit(" 时 ")
            sb.append("${min % 60}")
            addUnit(" 分")
        }
        return sb
    }

    private fun kpiCard(title: String, value: CharSequence, meta: String, brand: Boolean): View =
        UiKit.card(activity, heroTint = brand).apply {
            setPadding(activity.px(15), activity.px(14), activity.px(15), activity.px(14))
            addView(UiKit.label(activity, title, UiKit.FS_META, R.color.muted, bold = false))
            addView(
                UiKit.numLabel(activity, "", if (brand) 28f else UiKit.FS_DISPLAY, R.color.ink, weight = 700).apply {
                    text = value
                    gravity = Gravity.CENTER_VERTICAL
                    maxLines = 1
                    letterSpacing = if (brand) -0.03f else -0.01f
                    setPadding(0, activity.px(6), 0, activity.px(5))
                },
                LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT),
            )
            if (brand) {
                addView(UiKit.tag(activity, meta, R.color.accent_soft, R.color.accent_ink_soft))
            } else {
                addView(UiKit.numLabel(activity, meta, UiKit.FS_META, R.color.faint, weight = 400))
            }
        }
    private fun buildHeatmapCard(
        dayMap: Map<String, DayRec>,
        todayStr: String,
        activeYear: Long,
        streakBest: Long,
    ): View {
        val card = UiKit.card(activity).apply {
            setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
        }
        val top = UiKit.row(activity).apply {
            addView(UiKit.label(activity, "活跃", UiKit.FS_SECTION, R.color.ink, bold = true))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addView(UiKit.numLabel(activity, "近一年 $activeYear 天 · 最长 $streakBest 天", UiKit.FS_META, R.color.muted, weight = 400))
        }
        card.addView(top)

        val latest = dayMap.values.filter { it.count > 0 }.maxByOrNull { it.day }
        val initDetail = if (latest != null) {
            "${latest.day.replace('-', '/')} · ${UiKit.formatCount(latest.chars)} 字，${UiKit.formatCount(latest.count)} 次"
        } else {
            "暂无听写记录"
        }
        val detail = UiKit.numLabel(activity, initDetail, UiKit.FS_META, R.color.muted, weight = 400).apply {
            setPadding(0, activity.px(8), 0, 0)
        }

        val heatmap = HeatmapView(activity, dayMap, todayStr) { dateLabel, rec ->
            detail.text = if (rec != null && rec.count > 0) {
                "$dateLabel · ${UiKit.formatCount(rec.chars)} 字，${UiKit.formatCount(rec.count)} 次"
            } else {
                "$dateLabel · 没有记录"
            }
        }
        val weekAxis = object : View(activity) {
            private val d = resources.displayMetrics.density
            private val cellPx = 12f * d
            private val gapPx = 3f * d
            private val topPad = 18f * d
            private val p = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                textSize = 11.5f * resources.displayMetrics.scaledDensity
                color = activity.getColor(R.color.faint)
            }
            override fun onMeasure(w: Int, h: Int) {
                setMeasuredDimension(ceil(20 * d).toInt(), ceil(topPad + 7 * (cellPx + gapPx) + 4 * d).toInt())
            }
            override fun onDraw(c: Canvas) {
                val labels = arrayOf("一", "", "三", "", "五", "", "日")
                val step = cellPx + gapPx
                for (r in 0 until 7) {
                    if (labels[r].isNotEmpty()) c.drawText(labels[r], 0f, topPad + r * step + cellPx * 0.85f, p)
                }
            }
        }
        val scroll = HorizontalScrollView(activity).apply {
            isHorizontalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            addView(heatmap)
            post { fullScroll(View.FOCUS_RIGHT) }
            setOnTouchListener { v, e ->
                if (e.actionMasked == MotionEvent.ACTION_DOWN) v.parent?.requestDisallowInterceptTouchEvent(true)
                false
            }
        }
        val heatRow = UiKit.row(activity).apply {
            gravity = Gravity.TOP
            addView(weekAxis)
            addView(scroll, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        card.addView(heatRow, UiKit.wide(activity, top = 10))

        val footer = UiKit.row(activity).apply {
            setPadding(0, activity.px(8), 0, 0)
            addView(detail, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(UiKit.label(activity, "少", UiKit.FS_META, R.color.faint))
            val shades = floatArrayOf(0f, 0.26f, 0.48f, 0.74f, 1f)
            val base = activity.getColor(R.color.surface_high)
            val accent = activity.getColor(R.color.accent)
            for (p in shades) {
                val box = View(activity).apply {
                    background = GradientDrawable().apply {
                        cornerRadius = activity.px(3).toFloat()
                        setColor(if (p == 0f) base else mix(base, accent, p))
                    }
                }
                addView(box, LinearLayout.LayoutParams(activity.px(10), activity.px(10)).apply {
                    marginStart = activity.px(3)
                })
            }
            addView(UiKit.label(activity, "多", UiKit.FS_META, R.color.faint).apply {
                setPadding(activity.px(4), 0, 0, 0)
            })
        }
        card.addView(footer)
        return card
    }

    private data class DaySlot(val key: String, val label: String, val shortDate: String, val rec: DayRec?)

    private fun buildLast30(dayMap: Map<String, DayRec>, todayStr: String): List<DaySlot> {
        val cal = parseDayCal(todayStr)
        val fmtKey = SimpleDateFormat("yyyy-MM-dd", Locale.US)
        val weekdays = arrayOf("日", "一", "二", "三", "四", "五", "六")
        cal.add(Calendar.DAY_OF_MONTH, -29)
        return List(30) {
            val key = fmtKey.format(cal.time)
            val m = cal.get(Calendar.MONTH) + 1
            val d = cal.get(Calendar.DAY_OF_MONTH)
            val w = weekdays[(cal.get(Calendar.DAY_OF_WEEK) - 1).coerceIn(0, 6)]
            val slot = DaySlot(key, "${m}月${d}日 周$w", "$m/$d", dayMap[key])
            cal.add(Calendar.DAY_OF_MONTH, 1)
            slot
        }
    }

    private fun buildWords30Card(slots: List<DaySlot>): View {
        var sum = 0L
        var active = 0
        var peak = 0L
        var totalN = 0L
        for (s in slots) {
            val r = s.rec ?: continue
            if (r.chars > 0) {
                sum += r.chars
                totalN += r.count
                active++
                if (r.chars > peak) peak = r.chars
            }
        }
        val avg = if (active > 0) sum / active else 0L

        val card = UiKit.card(activity).apply {
            setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
        }
        val head = UiKit.row(activity).apply {
            addView(UiKit.label(activity, "近 30 天口述字数", UiKit.FS_SECTION, R.color.ink, bold = true))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            if (totalN > 0) {
                addView(UiKit.tag(activity, "${UiKit.formatCount(totalN)} 次", R.color.accent_soft, R.color.accent_ink_soft))
            }
        }
        card.addView(head)

        val detail = UiKit.numLabel(
            activity,
            "近 30 天共活跃 $active 天",
            UiKit.FS_META,
            R.color.muted,
            weight = 400,
        ).apply { setPadding(0, activity.px(6), 0, 0) }

        val values = slots.map { (it.rec?.chars ?: 0L).toDouble() }
        val chart = BarChartView(
            activity,
            values,
            slots.first().shortDate,
            formatMax = { "${UiKit.formatCount(it.toLong())} 字" },
        ) { idx ->
            val s = slots[idx]
            val r = s.rec
            detail.text = if (r != null && r.chars > 0) {
                "${s.label} · ${UiKit.formatCount(r.chars)} 字，${UiKit.formatCount(r.count)} 次，${UiKit.formatDuration(r.ms)}"
            } else {
                "${s.label} · 没有记录"
            }
        }
        card.addView(chart, UiKit.wide(activity, top = 12))
        card.addView(detail)

        val stats = UiKit.row(activity).apply {
            addView(miniStat("30 天合计", UiKit.formatCount(sum), brand = true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
            addView(miniStat("活跃日均", if (active > 0) UiKit.formatCount(avg) else "0", brand = false), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
            addView(miniStat("单日峰值", if (peak > 0) UiKit.formatCount(peak) else "0", brand = false), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        card.addView(UiKit.line(activity), UiKit.wide(activity, top = 12))
        card.addView(stats, UiKit.wide(activity, top = 2))
        return card
    }

    private fun buildSpendCard(
        slots: List<DaySlot>,
        dayMap: Map<String, DayRec>,
        todayStr: String,
        totalCost: Double,
        totalApiCalls: Long,
        totalPrompt: Long,
        totalHit: Long,
        totalCompletion: Long,
    ): View {
        val monthPrefix = if (todayStr.length >= 7) todayStr.substring(0, 7) else ""
        var monthCost = 0.0
        for ((k, v) in dayMap) {
            if (monthPrefix.isNotEmpty() && k.startsWith(monthPrefix)) monthCost += v.cost
        }
        val hitRate = if (totalPrompt > 0) ((totalHit * 100.0) / totalPrompt).toInt().coerceIn(0, 100) else 0

        val card = UiKit.card(activity).apply {
            setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(14))
        }
        val head = UiKit.row(activity).apply {
            addView(UiKit.label(activity, "DeepSeek 花费", UiKit.FS_SECTION, R.color.ink, bold = true))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            if (totalApiCalls > 0) {
                addView(UiKit.tag(activity, "累计 ${UiKit.formatYuan(totalCost)}", R.color.accent_soft, R.color.accent_ink_soft))
            }
        }
        card.addView(head)

        if (totalApiCalls <= 0) {
            card.addView(
                UiKit.label(activity, "还没有用量记录。使用整理模式后，这里会显示 token 与估算花费。", UiKit.FS_HINT, R.color.muted)
                    .apply { setPadding(0, activity.px(12), 0, activity.px(4)) },
            )
            return card
        }

        val detail = UiKit.numLabel(
            activity,
            "${UiKit.formatCount(totalApiCalls)} 次整理 · 输入 ${UiKit.formatCount(totalPrompt)} / 输出 ${UiKit.formatCount(totalCompletion)} token",
            UiKit.FS_META,
            R.color.muted,
            weight = 400,
        ).apply { setPadding(0, activity.px(6), 0, 0) }

        val chart = BarChartView(
            activity,
            slots.map { it.rec?.cost ?: 0.0 },
            slots.first().shortDate,
            formatMax = { UiKit.formatYuan(it) },
        ) { idx ->
            val s = slots[idx]
            val r = s.rec
            detail.text = if (r != null && r.apiCalls > 0) {
                "${s.label} · ${UiKit.formatYuan(r.cost)}，${UiKit.formatCount(r.apiCalls)} 次，${UiKit.formatCount(r.prompt + r.completion)} token"
            } else {
                "${s.label} · 没有记录"
            }
        }
        card.addView(chart, UiKit.wide(activity, top = 12))
        card.addView(detail)

        val stats = UiKit.row(activity).apply {
            addView(miniStat("本月", UiKit.formatYuan(monthCost), brand = true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
            addView(miniStat("每次平均", UiKit.formatYuan(totalCost / totalApiCalls), brand = false), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
            addView(miniStat("缓存命中", if (totalPrompt > 0) "$hitRate%" else "0", brand = false), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        card.addView(UiKit.line(activity), UiKit.wide(activity, top = 12))
        card.addView(stats, UiKit.wide(activity, top = 2))
        return card
    }

    private fun miniStat(labelText: String, valueText: String, brand: Boolean): View =
        UiKit.column(activity).apply {
            setPadding(0, activity.px(10), 0, 0)
            addView(UiKit.label(activity, labelText, UiKit.FS_META, R.color.muted))
            addView(
                UiKit.numLabel(activity, valueText, 16.5f, if (brand) R.color.accent_ink_soft else R.color.ink, weight = 600)
                    .apply {
                        setPadding(0, activity.px(4), 0, 0)
                        maxLines = 1
                    },
            )
        }
    private fun parseDayCal(dayStr: String): Calendar {
        val cal = Calendar.getInstance()
        cal.set(Calendar.HOUR_OF_DAY, 0)
        cal.set(Calendar.MINUTE, 0)
        cal.set(Calendar.SECOND, 0)
        cal.set(Calendar.MILLISECOND, 0)
        val parts = dayStr.split('-')
        if (parts.size == 3) {
            val y = parts[0].toIntOrNull()
            val m = parts[1].toIntOrNull()
            val d = parts[2].toIntOrNull()
            if (y != null && m != null && d != null) {
                cal.set(y, m - 1, d)
            }
        }
        return cal
    }

    private data class HeatCell(val key: String, val label: String, val month: Int, val future: Boolean)

    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class HeatmapView(
        context: Context,
        private val dayMap: Map<String, DayRec>,
        todayStr: String,
        private val onPick: (String, DayRec?) -> Unit,
    ) : View(context) {
        private val weeks = 53
        private val d = resources.displayMetrics.density
        private val cellPx = 12f * d
        private val gapPx = 3f * d
        private val leftPad = 4f * d
        private val topPad = 18f * d
        private val cellPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 1.6f * d
            color = context.getColor(R.color.ink)
        }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 11.5f * resources.displayMetrics.scaledDensity
            color = context.getColor(R.color.faint)
            fontFeatureSettings = "tnum"
        }
        private val rect = RectF()
        private val shades = floatArrayOf(0f, 0.26f, 0.48f, 0.74f, 1f)
        private val baseColor = context.getColor(R.color.surface_high)
        private val accentColor = context.getColor(R.color.accent)

        private val cells: List<HeatCell>
        private val months: List<Pair<Int, String>>
        private val cuts: LongArray
        private var selected = -1

        init {
            val todayCal = parseDayCal(todayStr)
            val todayTime = todayCal.timeInMillis
            val mondayOffset = (todayCal.get(Calendar.DAY_OF_WEEK) + 5) % 7
            val start = todayCal.clone() as Calendar
            start.add(Calendar.DAY_OF_MONTH, -mondayOffset - (weeks - 1) * 7)
            val fmtKey = SimpleDateFormat("yyyy-MM-dd", Locale.US)
            val weekdays = arrayOf("日", "一", "二", "三", "四", "五", "六")

            val list = ArrayList<HeatCell>(weeks * 7)
            for (i in 0 until weeks * 7) {
                val key = fmtKey.format(start.time)
                val m = start.get(Calendar.MONTH) + 1
                val dom = start.get(Calendar.DAY_OF_MONTH)
                val w = weekdays[(start.get(Calendar.DAY_OF_WEEK) - 1).coerceIn(0, 6)]
                list.add(HeatCell(key, "${m}月${dom}日 周$w", m, start.timeInMillis > todayTime))
                start.add(Calendar.DAY_OF_MONTH, 1)
            }
            cells = list

            val ms = ArrayList<Pair<Int, String>>()
            for (w in 0 until weeks) {
                val m = cells[w * 7].month
                if (w == 0 || m != cells[(w - 1) * 7].month) ms.add(w to "${m}月")
            }
            if (ms.size > 1 && ms[1].first < 3) ms.removeAt(0)
            months = ms

            val vals = cells.mapNotNull { c -> dayMap[c.key]?.chars?.takeIf { it > 0 } }.sorted()
            fun q(p: Double): Long = if (vals.isEmpty()) 0L else vals[(p * vals.size).toInt().coerceAtMost(vals.lastIndex)]
            cuts = longArrayOf(q(0.25), q(0.50), q(0.75))
        }

        private fun level(chars: Long): Int {
            if (chars <= 0L) return 0
            var lv = 1
            for (c in cuts) if (chars > c) lv++
            return lv.coerceAtMost(4)
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val w = ceil(leftPad + weeks * (cellPx + gapPx) + 4 * d).toInt()
            val h = ceil(topPad + 7 * (cellPx + gapPx) + 4 * d).toInt()
            setMeasuredDimension(w, h)
        }

        override fun onDraw(c: Canvas) {
            val step = cellPx + gapPx
            for ((col, lbl) in months) {
                c.drawText(lbl, leftPad + col * step, topPad - 5 * d, textPaint)
            }
            val radius = 2.8f * d
            cells.forEachIndexed { idx, cell ->
                if (cell.future) return@forEachIndexed
                val col = idx / 7
                val row = idx % 7
                val x = leftPad + col * step
                val y = topPad + row * step
                val chars = dayMap[cell.key]?.chars ?: 0L
                val p = shades[level(chars)]
                cellPaint.color = if (p == 0f) baseColor else mix(baseColor, accentColor, p)
                rect.set(x, y, x + cellPx, y + cellPx)
                c.drawRoundRect(rect, radius, radius, cellPaint)
                if (idx == selected) {
                    c.drawRoundRect(rect, radius, radius, ringPaint)
                }
            }
        }

        private var downX = 0f
        private var downY = 0f
        private var scrubbing = false

        private fun pickAt(x: Float, y: Float) {
            val step = cellPx + gapPx
            val col = ((x - leftPad) / step).toInt()
            val row = ((y - topPad) / step).toInt()
            if (col in 0 until weeks && row in 0 until 7) {
                val idx = col * 7 + row
                if (!cells[idx].future && idx != selected) {
                    selected = idx
                    invalidate()
                    onPick(cells[idx].label, dayMap[cells[idx].key])
                }
            }
        }

        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = e.x
                    downY = e.y
                    scrubbing = false
                    pickAt(e.x, e.y)
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = abs(e.x - downX)
                    val dy = abs(e.y - downY)
                    if (!scrubbing && dy > 6 * d && dy >= dx * 0.6f) {
                        scrubbing = true
                        parent?.requestDisallowInterceptTouchEvent(true)
                    }
                    if (scrubbing) pickAt(e.x, e.y)
                }
                MotionEvent.ACTION_UP -> {
                    pickAt(e.x, e.y)
                    scrubbing = false
                    parent?.requestDisallowInterceptTouchEvent(false)
                }
                MotionEvent.ACTION_CANCEL -> {
                    scrubbing = false
                    parent?.requestDisallowInterceptTouchEvent(false)
                }
            }
            return true
        }
    }

    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private class BarChartView(
        context: Context,
        private val values: List<Double>,
        private val firstDate: String,
        private val formatMax: (Double) -> String,
        private val onPick: (Int) -> Unit,
    ) : View(context) {
        private val d = resources.displayMetrics.density
        private val barPaint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = context.getColor(R.color.line)
            strokeWidth = 1f * d
        }
        private val dashPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = context.getColor(R.color.line)
            strokeWidth = 1f * d
            style = Paint.Style.STROKE
            pathEffect = DashPathEffect(floatArrayOf(4 * d, 4 * d), 0f)
        }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            textSize = 11.5f * resources.displayMetrics.scaledDensity
            color = context.getColor(R.color.faint)
            fontFeatureSettings = "tnum"
        }
        private val maxVal = values.maxOrNull() ?: 0.0
        private var selected = -1
        private val rect = RectF()
        private val path = Path()
        private val stubPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = context.getColor(R.color.surface_high)
            alpha = 89
        }
        private val bubblePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = context.getColor(R.color.accent_soft)
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val w = MeasureSpec.getSize(widthMeasureSpec)
            val h = (136 * d).toInt()
            setMeasuredDimension(w, resolveSize(h, heightMeasureSpec))
        }

        override fun onDraw(c: Canvas) {
            val w = width.toFloat()
            val top = 22 * d
            val bottom = height - 20 * d
            val chartH = (bottom - top).coerceAtLeast(10f)
            c.drawLine(0f, top, w, top, dashPaint)
            c.drawLine(0f, bottom, w, bottom, linePaint)
            if (maxVal > 0.0 && selected < 0) {
                c.drawText(formatMax(maxVal), 0f, top - 6 * d, textPaint)
            }
            val n = values.size.coerceAtLeast(1)
            val gap = 2.5f * d
            val barW = max(2f, (w - gap * (n - 1)) / n)
            val activeColor = context.getColor(R.color.accent_ink_soft)
            val accentColor = context.getColor(R.color.accent)

            values.forEachIndexed { i, v ->
                val x = i * (barW + gap)
                if (v <= 0.0 || maxVal <= 0.0) {
                    rect.set(x, bottom - 3 * d, x + barW, bottom)
                    c.drawRoundRect(rect, 1.5f * d, 1.5f * d, stubPaint)
                    return@forEachIndexed
                }
                val h = max(3f * d, ((v / maxVal) * chartH * 0.88).toFloat())
                rect.set(x, bottom - h, x + barW, bottom)
                barPaint.shader = LinearGradient(
                    0f, bottom - h, 0f, bottom,
                    if (i == selected) activeColor else accentColor,
                    if (i == selected) activeColor else mix(context.getColor(R.color.card), accentColor, 0.82f),
                    Shader.TileMode.CLAMP,
                )
                val topR = 4 * d
                val bottomR = 1.5f * d
                path.reset()
                path.addRoundRect(
                    rect,
                    floatArrayOf(topR, topR, topR, topR, bottomR, bottomR, bottomR, bottomR),
                    Path.Direction.CW,
                )
                c.drawPath(path, barPaint)
            }

            if (selected in values.indices) {
                val label = formatMax(values[selected])
                textPaint.color = activeColor
                textPaint.textAlign = Paint.Align.CENTER
                val bubbleW = max(48 * d, textPaint.measureText(label) + 18 * d)
                val cx = selected * (barW + gap) + barW / 2f
                val left = (cx - bubbleW / 2f).coerceIn(0f, (w - bubbleW).coerceAtLeast(0f))
                rect.set(left, 0f, left + bubbleW, 16 * d)
                c.drawRoundRect(rect, 8 * d, 8 * d, bubblePaint)
                c.drawText(label, left + bubbleW / 2f, 11.5f * d, textPaint)
                textPaint.color = context.getColor(R.color.faint)
                textPaint.textAlign = Paint.Align.LEFT
            }

            textPaint.textAlign = Paint.Align.LEFT
            c.drawText(firstDate, 0f, height - 3 * d, textPaint)
            textPaint.textAlign = Paint.Align.RIGHT
            c.drawText("今天", w, height - 3 * d, textPaint)
            textPaint.textAlign = Paint.Align.LEFT
        }

        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP -> {
                    val idx = ((e.x / width.coerceAtLeast(1)) * values.size).toInt().coerceIn(0, values.lastIndex)
                    if (idx != selected) {
                        selected = idx
                        invalidate()
                        onPick(idx)
                    }
                    if (e.actionMasked == MotionEvent.ACTION_DOWN) parent?.requestDisallowInterceptTouchEvent(true)
                }
                MotionEvent.ACTION_CANCEL -> parent?.requestDisallowInterceptTouchEvent(false)
            }
            return true
        }
    }
}
