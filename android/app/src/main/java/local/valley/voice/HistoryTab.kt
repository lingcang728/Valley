package local.valley.voice

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.AbsListView
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

/**
 * 历史页（0.4.0 手机默认首屏）：
 * - 来源筛选（全部 / 电脑 / 手机）+ 搜索（带清空与命中高亮；搜词默认跨全部日期，绝不漏查早期记录）；
 * - 可拖动时间范围（今天 / 近7天 / 近14天 / 近30天，默认今天，严格本地自然日半开区间 [start, end)）；
 * - 顶部常驻「日历」与按日标题直达某天（支持 30 天前与跨年，回到今天 / 显示全部日期）；
 * - 卡片内手动翻译（英/日/韩/法/德/西等语言选择、独立复制译文、错误重试、防串卡版本绑定，绝不自动写入剪贴板或输入框）；
 * - 展开查看识别原话、独立复制原话、收词面板与原生底部确认删除；顶部下拉手动触发同步。
 */
class HistoryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    private val translateIo = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-translate").apply { isDaemon = true }
    }
    private val reqSeq = AtomicLong(0)
    private val trSeq = AtomicLong(0)

    private var scope = "all"
    private var query = ""
    /** 0=今天, 1=近7天, 2=近14天, 3=近30天, -1=全部日期 */
    private var rangeIdx = 0
    /** 指定某一天 yyyy-MM-dd（非空时优先生效）。 */
    private var pinnedDay: String = ""

    private var total = 0
    private var loading = false
    private var expandedId = ""
    private var copiedId = ""
    private var copiedRawId = ""
    private var copiedTrId = ""
    private var active = false
    private var resumed = false

    private data class Lang(val code: String, val zh: String, val nativeName: String)

    private data class TranslationState(
        val entryId: String,
        val bodyHash: Int,
        val langCode: String,
        val status: String, // "loading" | "done" | "error"
        val text: String = "",
        val error: String = "",
        val reqId: Long = 0L,
    )

    private var activeTranslation: TranslationState? = null

    private val entries = ArrayList<Entry>()
    private val rows = ArrayList<Row>()

    private lateinit var setupBox: LinearLayout
    private lateinit var countTag: TextView
    private lateinit var rangeSeg: Segment
    private lateinit var filterBanner: LinearLayout
    private lateinit var pullStatus: TextView
    private lateinit var listView: ListView
    private lateinit var footerWrap: LinearLayout
    private lateinit var footerLabel: TextView
    private lateinit var footerActionRow: LinearLayout
    private val adapter = HistoryAdapter()

    private val searchDebouncer = Runnable {
        clearTranslation()
        loadFirstPage()
    }
    private val periodicSync = object : Runnable {
        override fun run() {
            if (!active || !resumed) return
            SyncManager.triggerNow(activity, manual = false)
            main.postDelayed(this, 15_000L)
        }
    }

    val root: View = buildView()

    private data class Entry(
        val id: String,
        val source: String,
        val kind: String,
        val started: Long,
        val ms: Long,
        val body: String,
        val raw: String,
        val draft: String,
        val metaJson: String,
    )

    private sealed class Row {
        data class DayHeader(val dayKey: String, val label: String, val count: Int) : Row()
        data class Item(val entry: Entry) : Row()
    }

    private fun buildView(): View {
        val container = UiKit.column(activity).apply {
            isFocusable = true
            isFocusableInTouchMode = true
            descendantFocusability = ViewGroup.FOCUS_BEFORE_DESCENDANTS
        }
        val topBar = UiKit.column(activity).apply {
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(8))
        }
        val titleRow = UiKit.row(activity).apply {
            addView(UiKit.label(activity, "历史", UiKit.FS_DISPLAY, R.color.ink, bold = true))
            countTag = UiKit.tag(activity, "0 条").apply {
                layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                    marginStart = activity.px(8)
                }
            }
            addView(countTag)
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            val calBtn = UiKit.pill(activity, "日历") { openDatePicker() }
            calBtn.contentDescription = "按日期查找"
            addView(calBtn, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginEnd = activity.px(8) })
            val seg = Segment(activity, listOf("全部", "电脑", "手机"), 0, compact = true) { idx ->
                scope = when (idx) {
                    1 -> "valley"
                    2 -> "phone"
                    else -> "all"
                }
                clearTranslation()
                loadFirstPage()
            }
            addView(seg)
        }
        topBar.addView(titleRow)

        setupBox = UiKit.column(activity)
        topBar.addView(setupBox)

        val search = UiKit.searchBox(activity, "搜索历史原文或整理稿") { text ->
            query = text.trim()
            main.removeCallbacks(searchDebouncer)
            main.postDelayed(searchDebouncer, 160L)
        }
        topBar.addView(search, UiKit.wide(activity, top = 10))

        rangeSeg = Segment(activity, listOf("今天", "近7天", "近14天", "近30天"), 0, compact = true) { idx ->
            pinnedDay = ""
            rangeIdx = idx
            clearTranslation()
            renderFilterBanner()
            loadFirstPage()
        }
        topBar.addView(rangeSeg, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = activity.px(8) })

        filterBanner = UiKit.row(activity).apply {
            setPadding(activity.px(2), activity.px(8), activity.px(2), 0)
            visibility = View.GONE
        }
        topBar.addView(filterBanner)

        pullStatus = UiKit.label(activity, "", UiKit.FS_META, R.color.accent_ink_soft).apply {
            gravity = Gravity.CENTER
            setPadding(0, activity.px(4), 0, activity.px(2))
            visibility = View.GONE
        }
        topBar.addView(pullStatus)
        container.addView(topBar)

        footerWrap = UiKit.column(activity).apply {
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(activity.px(16), activity.px(18), activity.px(16), activity.px(UiKit.DOCK_CLEARANCE_DP))
        }
        footerLabel = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply {
            gravity = Gravity.CENTER
        }
        footerActionRow = UiKit.row(activity).apply {
            gravity = Gravity.CENTER
            setPadding(0, activity.px(10), 0, 0)
            visibility = View.GONE
        }
        footerWrap.addView(footerLabel)
        footerWrap.addView(footerActionRow)

        listView = ListView(activity).apply {
            divider = null
            dividerHeight = 0
            selector = ColorDrawable(Color.TRANSPARENT)
            clipToPadding = false
            setPadding(activity.px(16), activity.px(4), activity.px(16), 0)
            addFooterView(footerWrap, null, false)
            adapter = this@HistoryTab.adapter
            setOnScrollListener(object : AbsListView.OnScrollListener {
                override fun onScrollStateChanged(view: AbsListView?, scrollState: Int) = Unit
                override fun onScroll(view: AbsListView?, firstVisibleItem: Int, visibleItemCount: Int, totalItemCount: Int) {
                    if (!loading && entries.size < total && firstVisibleItem + visibleItemCount >= totalItemCount - 5) {
                        loadMore()
                    }
                }
            })
        }
        attachPullToSync(listView)
        container.addView(listView, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return container
    }

    private fun attachPullToSync(lv: ListView) {
        val slop = ViewConfiguration.get(activity).scaledTouchSlop
        var startY = 0f
        var armed = false
        lv.setOnTouchListener { _, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    val atTop = lv.childCount == 0 || (lv.firstVisiblePosition == 0 && lv.getChildAt(0).top >= lv.paddingTop)
                    armed = atTop
                    startY = e.y
                }
                MotionEvent.ACTION_MOVE -> {
                    if (armed && e.y - startY > slop * 4f) {
                        armed = false
                        if (store.syncEnabled && store.syncToken.isNotBlank()) {
                            pullStatus.text = "正在同步…"
                            pullStatus.setTextColor(activity.getColor(R.color.accent_ink_soft))
                            pullStatus.visibility = View.VISIBLE
                            SyncManager.triggerNow(activity, manual = true) { res ->
                                if (res.isSuccess) {
                                    pullStatus.text = "已同步最新记录"
                                    loadFirstPage()
                                } else {
                                    pullStatus.text = res.exceptionOrNull()?.message ?: "同步失败"
                                    pullStatus.setTextColor(activity.getColor(R.color.danger))
                                }
                                main.postDelayed({ pullStatus.visibility = View.GONE }, 1800L)
                            }
                        } else {
                            loadFirstPage()
                        }
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> armed = false
            }
            false
        }
    }

    fun setActive(isActive: Boolean, isResumed: Boolean) {
        active = isActive
        resumed = isResumed
        main.removeCallbacks(periodicSync)
        if (active && resumed) {
            main.postDelayed(periodicSync, 15_000L)
        }
    }

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
    }

    private fun clearTranslation() {
        trSeq.incrementAndGet()
        activeTranslation = null
    }

    /** 计算当前生效的本地自然日半开区间 `[startMs, endMs)`；0 表示不限边界。 */
    private fun currentTimeBounds(): Pair<Long, Long> {
        if (pinnedDay.isNotEmpty()) {
            return dayBoundsMs(pinnedDay)
        }
        // 搜索关键词时自动跨全部日期检索，避免默认「今天」让用户误以为早期记录丢失。
        if (query.isNotEmpty()) {
            return 0L to 0L
        }
        val days = when (rangeIdx) {
            0 -> 1
            1 -> 7
            2 -> 14
            3 -> 30
            else -> return 0L to 0L
        }
        val cal = Calendar.getInstance().apply {
            set(Calendar.HOUR_OF_DAY, 0)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
            add(Calendar.DAY_OF_MONTH, 1)
        }
        val endMs = cal.timeInMillis
        cal.add(Calendar.DAY_OF_MONTH, -days)
        val startMs = cal.timeInMillis
        return startMs to endMs
    }

    private fun dayBoundsMs(dayStr: String): Pair<Long, Long> {
        val parts = dayStr.split('-')
        if (parts.size != 3) return 0L to 0L
        val y = parts[0].toIntOrNull() ?: return 0L to 0L
        val m = parts[1].toIntOrNull() ?: return 0L to 0L
        val d = parts[2].toIntOrNull() ?: return 0L to 0L
        val cal = Calendar.getInstance().apply {
            set(y, m - 1, d, 0, 0, 0)
            set(Calendar.MILLISECOND, 0)
        }
        val start = cal.timeInMillis
        cal.add(Calendar.DAY_OF_MONTH, 1)
        val end = cal.timeInMillis
        return start to end
    }

    private fun renderFilterBanner() {
        filterBanner.removeAllViews()
        when {
            pinnedDay.isNotEmpty() -> {
                filterBanner.visibility = View.VISIBLE
                filterBanner.addView(
                    UiKit.tag(activity, "已定位：${formatDayKey(pinnedDay)}", R.color.accent_soft, R.color.accent_ink_soft),
                )
                filterBanner.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                filterBanner.addView(UiKit.pill(activity, "回到今天") {
                    pinnedDay = ""
                    rangeIdx = 0
                    rangeSeg.setSelectedIndex(0, animate = true)
                    clearTranslation()
                    renderFilterBanner()
                    loadFirstPage()
                })
            }
            query.isNotEmpty() -> {
                filterBanner.visibility = View.VISIBLE
                filterBanner.addView(
                    UiKit.label(activity, "已自动在全部日期中搜索", UiKit.FS_META, R.color.muted),
                )
            }
            rangeIdx < 0 -> {
                filterBanner.visibility = View.VISIBLE
                filterBanner.addView(UiKit.tag(activity, "显示全部日期", R.color.accent_soft, R.color.accent_ink_soft))
                filterBanner.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                filterBanner.addView(UiKit.pill(activity, "回到今天") {
                    rangeIdx = 0
                    rangeSeg.setSelectedIndex(0, animate = true)
                    clearTranslation()
                    renderFilterBanner()
                    loadFirstPage()
                })
            }
            else -> {
                filterBanner.visibility = View.GONE
            }
        }
    }

    fun loadFirstPage() {
        val seq = reqSeq.incrementAndGet()
        loading = true
        val sc = scope
        val q = query
        val (startMs, endMs) = currentTimeBounds()
        renderFilterBanner()
        footerLabel.text = "正在加载…"
        footerActionRow.visibility = View.GONE
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching {
                Core.listHistoryFiltered(sc, q, startMs, endMs, 0, BATCH_SIZE)
            }.getOrDefault("{}")
            val parsed = parsePage(raw)
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                loading = false
                entries.clear()
                entries.addAll(parsed.first)
                total = parsed.second
                rebuildRows()
            }
        }
    }

    private fun loadMore() {
        if (loading || entries.size >= total) return
        val seq = reqSeq.get()
        loading = true
        val sc = scope
        val q = query
        val (startMs, endMs) = currentTimeBounds()
        val offset = entries.size
        footerLabel.text = "正在加载更多…"
        io.execute {
            val raw = runCatching {
                Core.listHistoryFiltered(sc, q, startMs, endMs, offset, BATCH_SIZE)
            }.getOrDefault("{}")
            val parsed = parsePage(raw)
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                loading = false
                val seen = entries.mapTo(HashSet()) { it.id }
                for (item in parsed.first) {
                    if (seen.add(item.id)) entries.add(item)
                }
                total = parsed.second
                rebuildRows()
            }
        }
    }

    private fun parsePage(jsonStr: String): Pair<List<Entry>, Int> {
        val obj = runCatching { JSONObject(jsonStr) }.getOrNull() ?: return emptyList<Entry>() to 0
        val tot = obj.optInt("total", 0)
        val arr = obj.optJSONArray("items") ?: return emptyList<Entry>() to tot
        val out = ArrayList<Entry>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            out.add(
                Entry(
                    id = o.optString("id"),
                    source = o.optString("source"),
                    kind = o.optString("kind"),
                    started = o.optLong("started"),
                    ms = o.optLong("ms"),
                    body = o.optString("body"),
                    raw = o.optString("raw"),
                    draft = o.optString("draft"),
                    metaJson = o.optString("meta_json"),
                ),
            )
        }
        return out to tot
    }

    private fun rebuildRows() {
        rows.clear()
        val dayKeyFmt = SimpleDateFormat("yyyy-MM-dd", Locale.US)
        val grouped = LinkedHashMap<String, MutableList<Entry>>()
        for (e in entries) {
            val k = dayKeyFmt.format(Date(e.started))
            grouped.getOrPut(k) { ArrayList() }.add(e)
        }
        for ((dayKey, list) in grouped) {
            rows.add(Row.DayHeader(dayKey, formatDayHeader(list.first().started), list.size))
            for (e in list) rows.add(Row.Item(e))
        }
        countTag.text = "${UiKit.formatCount(total.toLong())} 条"
        footerActionRow.removeAllViews()
        if (entries.isEmpty()) {
            val restricted = pinnedDay.isNotEmpty() || (query.isEmpty() && rangeIdx in 0..3)
            footerLabel.text = when {
                query.isNotEmpty() -> "没有匹配的记录"
                pinnedDay.isNotEmpty() -> "${formatDayKey(pinnedDay)} 没有记录"
                rangeIdx == 0 -> "今天还没有听写记录"
                else -> "这段时间还没有听写记录"
            }
            if (restricted) {
                footerActionRow.visibility = View.VISIBLE
                if (rangeIdx != 3) {
                    footerActionRow.addView(UiKit.pill(activity, "看近 30 天") {
                        pinnedDay = ""
                        rangeIdx = 3
                        rangeSeg.setSelectedIndex(3, animate = true)
                        loadFirstPage()
                    })
                }
                footerActionRow.addView(
                    UiKit.pill(activity, "查看全部日期", primary = true) {
                        pinnedDay = ""
                        rangeIdx = -1
                        loadFirstPage()
                    },
                    LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                        if (footerActionRow.childCount > 0) marginStart = activity.px(8)
                    },
                )
            } else {
                footerActionRow.visibility = View.GONE
            }
        } else {
            footerActionRow.visibility = View.GONE
            footerLabel.text = if (entries.size < total) {
                "已显示 ${entries.size} / $total 条，继续下滑加载"
            } else {
                "已显示全部 $total 条"
            }
        }
        adapter.notifyDataSetChanged()
    }

    // ------------------------------------------------------------------ 日期直达日历 BottomSheet

    private fun openDatePicker() {
        val sc = scope
        val q = query
        BottomSheet(activity, "按日期查找") { sheet, body ->
            val loadingView = UiKit.label(activity, "正在读取有记录的日期…", UiKit.FS_HINT, R.color.muted).apply {
                gravity = Gravity.CENTER
                setPadding(0, activity.px(16), 0, activity.px(16))
            }
            val content = UiKit.column(activity)
            body.addView(loadingView)
            body.addView(content)

            io.execute {
                Core.ensureStoreSync(activity)
                val raw = runCatching { Core.listHistoryDates(sc, q) }.getOrDefault("[]")
                val buckets = LinkedHashMap<String, Int>()
                val arr = runCatching { JSONArray(raw) }.getOrNull()
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val o = arr.getJSONObject(i)
                        val d = o.optString("day")
                        if (d.isNotEmpty()) buckets[d] = o.optInt("count", 0)
                    }
                }
                activity.runOnUiThread {
                    loadingView.visibility = View.GONE
                    renderMonthCalendar(sheet, content, buckets)
                }
            }
        }.show()
    }

    private fun renderMonthCalendar(
        sheet: BottomSheet,
        host: LinearLayout,
        countsByDay: Map<String, Int>,
    ) {
        val months = countsByDay.keys
            .mapNotNull { if (it.length >= 7) it.substring(0, 7) else null }
            .distinct()
            .sortedDescending()

        val initialMonth = when {
            pinnedDay.length >= 7 -> pinnedDay.substring(0, 7)
            months.isNotEmpty() -> months.first()
            else -> SimpleDateFormat("yyyy-MM", Locale.US).format(Date())
        }
        val cal = Calendar.getInstance()
        val p = initialMonth.split('-')
        if (p.size == 2) {
            cal.set(p[0].toIntOrNull() ?: cal.get(Calendar.YEAR), (p[1].toIntOrNull() ?: 1) - 1, 1)
        }
        var viewYear = cal.get(Calendar.YEAR)
        var viewMonth = cal.get(Calendar.MONTH) + 1 // 1..12

        fun draw() {
            host.removeAllViews()
            val ymKey = String.format(Locale.US, "%04d-%02d", viewYear, viewMonth)
            val nav = UiKit.row(activity).apply {
                setPadding(0, 0, 0, activity.px(10))
                addView(UiKit.pill(activity, "‹ 上月") {
                    viewMonth--
                    if (viewMonth < 1) { viewMonth = 12; viewYear-- }
                    draw()
                })
                addView(
                    UiKit.label(activity, "${viewYear}年${viewMonth}月", UiKit.FS_LABEL, R.color.ink, bold = true).apply {
                        gravity = Gravity.CENTER
                    },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                )
                addView(UiKit.pill(activity, "下月 ›") {
                    viewMonth++
                    if (viewMonth > 12) { viewMonth = 1; viewYear++ }
                    draw()
                })
            }
            host.addView(nav)

            // 星期表头（周一到周日）
            val weekRow = UiKit.row(activity).apply { setPadding(0, 0, 0, activity.px(6)) }
            listOf("一", "二", "三", "四", "五", "六", "日").forEach { w ->
                weekRow.addView(
                    UiKit.label(activity, w, UiKit.FS_META, R.color.faint, bold = true).apply { gravity = Gravity.CENTER },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                )
            }
            host.addView(weekRow)

            val firstCal = Calendar.getInstance().apply { set(viewYear, viewMonth - 1, 1, 0, 0, 0) }
            val daysInMonth = firstCal.getActualMaximum(Calendar.DAY_OF_MONTH)
            val startCol = (firstCal.get(Calendar.DAY_OF_WEEK) + 5) % 7 // Mon=0..Sun=6
            val todayKey = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())

            var dayNum = 1
            for (rowIdx in 0 until 6) {
                if (dayNum > daysInMonth) break
                val row = UiKit.row(activity).apply { setPadding(0, activity.px(2), 0, activity.px(2)) }
                for (col in 0 until 7) {
                    val cellIdx = rowIdx * 7 + col
                    if (cellIdx < startCol || dayNum > daysInMonth) {
                        row.addView(View(activity), LinearLayout.LayoutParams(0, activity.px(44), 1f))
                    } else {
                        val d = dayNum++
                        val key = String.format(Locale.US, "%04d-%02d-%02d", viewYear, viewMonth, d)
                        val cnt = countsByDay[key] ?: 0
                        val selected = key == pinnedDay
                        val isToday = key == todayKey
                        val cell = UiKit.column(activity).apply {
                            gravity = Gravity.CENTER
                            setPadding(activity.px(2), activity.px(4), activity.px(2), activity.px(4))
                            background = when {
                                selected -> UiKit.shape(activity, R.color.accent, 10, stroke = false)
                                cnt > 0 -> UiKit.shape(activity, R.color.accent_soft, 10, stroke = false)
                                else -> null
                            }
                            addView(
                                UiKit.label(
                                    activity,
                                    "$d",
                                    UiKit.FS_HINT,
                                    when {
                                        selected -> R.color.accent_ink
                                        cnt > 0 -> R.color.accent_ink_soft
                                        isToday -> R.color.ink
                                        else -> R.color.faint
                                    },
                                    bold = cnt > 0 || isToday || selected,
                                ).apply { gravity = Gravity.CENTER },
                            )
                            if (cnt > 0) {
                                addView(
                                    UiKit.label(
                                        activity,
                                        "${cnt}条",
                                        11f,
                                        if (selected) R.color.accent_ink else R.color.muted,
                                    ).apply { gravity = Gravity.CENTER },
                                )
                            }
                            if (cnt > 0) {
                                setOnClickListener {
                                    pinnedDay = key
                                    clearTranslation()
                                    sheet.dismiss()
                                    loadFirstPage()
                                }
                            }
                        }
                        row.addView(cell, LinearLayout.LayoutParams(0, activity.px(46), 1f).apply {
                            marginStart = activity.px(2)
                            marginEnd = activity.px(2)
                        })
                    }
                }
                host.addView(row)
            }

            // 有记录的跨月快捷跳转标签（方便直达一个月以前甚至去年的月份）
            if (months.size > 1) {
                host.addView(
                    UiKit.label(activity, "有记录的月份", UiKit.FS_META, R.color.muted).apply {
                        setPadding(0, activity.px(12), 0, activity.px(6))
                    },
                )
                val chips = UiKit.ChipFlowLayout(activity, hGapDp = 6, vGapDp = 6)
                months.take(12).forEach { ym ->
                    val activeMonth = ym == ymKey
                    chips.addView(
                        UiKit.pill(activity, ym.replace('-', '年') + "月", primary = activeMonth) {
                            val sp = ym.split('-')
                            if (sp.size == 2) {
                                viewYear = sp[0].toInt()
                                viewMonth = sp[1].toInt()
                                draw()
                            }
                        },
                    )
                }
                host.addView(chips)
            }

            if (countsByDay.isEmpty()) {
                host.addView(
                    UiKit.label(activity, "当前来源和搜索条件下没有记录", UiKit.FS_HINT, R.color.muted).apply {
                        gravity = Gravity.CENTER
                        setPadding(0, activity.px(12), 0, activity.px(6))
                    },
                )
            }

            host.addView(
                UiKit.row(activity).apply {
                    gravity = Gravity.END
                    setPadding(0, activity.px(16), 0, 0)
                    addView(UiKit.pill(activity, "显示全部日期") {
                        pinnedDay = ""
                        rangeIdx = -1
                        clearTranslation()
                        sheet.dismiss()
                        loadFirstPage()
                    })
                    addView(
                        UiKit.pill(activity, "回到今天", primary = true) {
                            pinnedDay = ""
                            rangeIdx = 0
                            rangeSeg.setSelectedIndex(0, animate = true)
                            clearTranslation()
                            sheet.dismiss()
                            loadFirstPage()
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) },
                    )
                },
            )
        }
        draw()
    }

    // ------------------------------------------------------------------ 卡片内手动翻译与语言选择

    private fun langByCode(code: String): Lang = LANGUAGES.firstOrNull { it.code == code } ?: LANGUAGES.first()

    private fun toggleTranslation(e: Entry) {
        val cur = activeTranslation
        if (cur != null && cur.entryId == e.id) {
            clearTranslation()
            adapter.notifyDataSetChanged()
            return
        }
        requestTranslation(e, langByCode(store.translateLang))
    }

    private fun requestTranslation(e: Entry, lang: Lang) {
        val sourceText = e.body.trim()
        if (sourceText.isEmpty()) return
        store.translateLang = lang.code
        val myReq = trSeq.incrementAndGet()
        val bodyHash = sourceText.hashCode()
        activeTranslation = TranslationState(
            entryId = e.id,
            bodyHash = bodyHash,
            langCode = lang.code,
            status = "loading",
            reqId = myReq,
        )
        adapter.notifyDataSetChanged()

        val key = store.apiKey
        translateIo.execute {
            val raw = runCatching {
                Core.translateText("https://api.deepseek.com", key, "deepseek-flash", sourceText, lang.zh, lang.nativeName)
            }.getOrDefault("""{"ok":false,"message":"翻译异常，请重试"}""")
            val obj = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            val ok = obj.optBoolean("ok", false)
            val text = obj.optString("text")
            val err = obj.optString("message").ifEmpty { "翻译失败，请重试" }
            activity.runOnUiThread {
                val now = activeTranslation
                // 严格防串卡：校验请求编号、记录 ID、内容哈希与目标语言完全一致。
                if (myReq != trSeq.get() || now == null || now.entryId != e.id || now.bodyHash != bodyHash || now.langCode != lang.code) {
                    return@runOnUiThread
                }
                activeTranslation = if (ok && text.isNotBlank()) {
                    now.copy(status = "done", text = text, error = "")
                } else {
                    now.copy(status = "error", text = "", error = err)
                }
                adapter.notifyDataSetChanged()
            }
        }
    }

    private fun openLanguagePicker(e: Entry, currentCode: String) {
        BottomSheet(activity, "翻译成") { sheet, body ->
            val listBox = UiKit.column(activity)
            fun render(q: String) {
                listBox.removeAllViews()
                val low = q.trim().lowercase()
                val matches = LANGUAGES.filter {
                    low.isEmpty() || it.zh.lowercase().contains(low) || it.nativeName.lowercase().contains(low)
                }
                if (matches.isEmpty()) {
                    listBox.addView(UiKit.label(activity, "没有找到匹配的语言", UiKit.FS_HINT, R.color.muted).apply {
                        gravity = Gravity.CENTER
                        setPadding(0, activity.px(20), 0, activity.px(12))
                    })
                    return
                }
                matches.forEachIndexed { idx, lang ->
                    if (idx > 0) listBox.addView(UiKit.line(activity, startDp = 0))
                    val row = UiKit.row(activity).apply {
                        minimumHeight = activity.px(48)
                        setPadding(activity.px(8), activity.px(10), activity.px(8), activity.px(10))
                        background = UiKit.ripple(activity, radiusDp = 12)
                        addView(UiKit.label(activity, lang.zh, UiKit.FS_BODY, R.color.ink, bold = lang.code == currentCode))
                        addView(
                            UiKit.label(activity, lang.nativeName, UiKit.FS_META, R.color.muted).apply {
                                setPadding(activity.px(10), 0, 0, 0)
                            },
                            LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                        )
                        if (lang.code == currentCode) {
                            addView(UiKit.label(activity, "✓", UiKit.FS_LABEL, R.color.accent_ink_soft, bold = true))
                        }
                        setOnClickListener {
                            sheet.dismiss()
                            requestTranslation(e, lang)
                        }
                    }
                    listBox.addView(row)
                }
            }
            body.addView(UiKit.searchBox(activity, "搜索语言（如 日语 / English）") { render(it) }, UiKit.wide(activity, bottom = 10))
            body.addView(listBox)
            render("")
        }.show()
    }

    // ------------------------------------------------------------------ 收词 BottomSheet（避免整段误入库）

    private fun openCollectWordSheet(e: Entry) {
        BottomSheet(activity, "收入词典") { sheet, body ->
            body.addView(
                UiKit.label(activity, "只填写需要记住的专名与易错听法，避免把整句话收进词典。", UiKit.FS_META, R.color.muted),
                UiKit.wide(activity, bottom = 10),
            )
            if (e.raw.isNotBlank() && e.raw != e.body) {
                val ref = UiKit.well(activity, radiusDp = 12).apply {
                    setPadding(activity.px(12), activity.px(8), activity.px(12), activity.px(8))
                    addView(UiKit.label(activity, "原话：${e.raw.take(80)}", UiKit.FS_META, R.color.muted))
                    addView(UiKit.label(activity, "成品：${e.body.take(80)}", UiKit.FS_META, R.color.ink).apply {
                        setPadding(0, activity.px(3), 0, 0)
                    })
                }
                body.addView(ref, UiKit.wide(activity, bottom = 12))
            }
            val rightInput = EditText(activity).apply {
                hint = "正确写法（如 山谷 Valley）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.inset, 14, stroke = false)
                setPadding(activity.px(14), activity.px(10), activity.px(14), activity.px(10))
                isSingleLine = true
            }
            val wrongInput = EditText(activity).apply {
                hint = "容易听成的写法（可选）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.inset, 14, stroke = false)
                setPadding(activity.px(14), activity.px(10), activity.px(14), activity.px(10))
                isSingleLine = true
            }
            val errView = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                setPadding(0, activity.px(8), 0, 0)
                visibility = View.GONE
            }
            body.addView(UiKit.label(activity, "正确写法", UiKit.FS_META, R.color.muted, bold = true))
            body.addView(rightInput, UiKit.wide(activity, top = 6, bottom = 12))
            body.addView(UiKit.label(activity, "容易听成", UiKit.FS_META, R.color.muted, bold = true))
            body.addView(wrongInput, UiKit.wide(activity, top = 6))
            body.addView(errView)

            val saveBtn = UiKit.pill(activity, "收入词典", primary = true) {}
            saveBtn.setOnClickListener {
                val right = rightInput.text.toString().trim()
                val wrong = wrongInput.text.toString().trim()
                if (right.isEmpty()) {
                    errView.text = "请填写正确写法"
                    errView.visibility = View.VISIBLE
                    return@setOnClickListener
                }
                if (right.length > 32) {
                    errView.text = "词条过长，请只保留专名本身"
                    errView.visibility = View.VISIBLE
                    return@setOnClickListener
                }
                saveBtn.isEnabled = false
                sheet.setLocked(true)
                io.execute {
                    Core.ensureStoreSync(activity)
                    val res = runCatching { Core.acceptSuggestion(wrong, right) }.getOrDefault("""{"error":"保存失败"}""")
                    val err = runCatching { JSONObject(res).optString("error") }.getOrDefault("保存失败")
                    activity.runOnUiThread {
                        saveBtn.isEnabled = true
                        sheet.setLocked(false)
                        if (err.isNotEmpty()) {
                            errView.text = err
                            errView.visibility = View.VISIBLE
                        } else {
                            store.bumpWords()
                            SyncManager.triggerAfter(activity, 2000L)
                            sheet.dismiss()
                        }
                    }
                }
            }
            body.addView(
                UiKit.row(activity).apply {
                    gravity = Gravity.END
                    setPadding(0, activity.px(16), 0, 0)
                    addView(UiKit.pill(activity, "取消") { sheet.dismiss() })
                    addView(
                        saveBtn,
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) },
                    )
                },
            )
        }.show()
    }

    // ------------------------------------------------------------------ 复制与删除

    private fun copyText(text: String, markId: String, kind: Int) {
        if (text.isEmpty()) return
        activity.getSystemService(ClipboardManager::class.java)
            .setPrimaryClip(ClipData.newPlainText("山谷", text))
        when (kind) {
            0 -> copiedId = markId
            1 -> copiedRawId = markId
            else -> copiedTrId = markId
        }
        adapter.notifyDataSetChanged()
        main.postDelayed({
            when (kind) {
                0 -> if (copiedId == markId) { copiedId = ""; adapter.notifyDataSetChanged() }
                1 -> if (copiedRawId == markId) { copiedRawId = ""; adapter.notifyDataSetChanged() }
                else -> if (copiedTrId == markId) { copiedTrId = ""; adapter.notifyDataSetChanged() }
            }
        }, 1200L)
    }

    private fun confirmDelete(e: Entry) {
        BottomSheet.showConfirm(
            activity,
            title = "删除记录？",
            message = "会从所有设备删除这条听写记录。删除后无法恢复。",
            confirmText = "确认删除",
            danger = true,
        ) {
            if (activeTranslation?.entryId == e.id) clearTranslation()
            io.execute {
                Core.deleteHistory(e.id)
                store.bumpHistory()
                SyncManager.triggerAfter(activity, 2000L)
            }
        }
    }

    private fun formatDayHeader(ms: Long): String {
        val now = Calendar.getInstance()
        val cal = Calendar.getInstance().apply { timeInMillis = ms }
        val sameYear = now.get(Calendar.YEAR) == cal.get(Calendar.YEAR)
        val base = SimpleDateFormat(if (sameYear) "M月d日" else "yyyy年M月d日", Locale.CHINA).format(Date(ms))
        return when (daysBetween(cal, now)) {
            0 -> "今天 · $base"
            1 -> "昨天 · $base"
            else -> base
        }
    }

    private fun formatDayKey(dayKey: String): String {
        val (s, _) = dayBoundsMs(dayKey)
        return if (s > 0L) formatDayHeader(s) else dayKey
    }

    private fun daysBetween(a: Calendar, b: Calendar): Int {
        val ca = (a.clone() as Calendar).apply {
            set(Calendar.HOUR_OF_DAY, 0); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }
        val cb = (b.clone() as Calendar).apply {
            set(Calendar.HOUR_OF_DAY, 0); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }
        return ((cb.timeInMillis - ca.timeInMillis) / 86_400_000L).toInt()
    }

    // ------------------------------------------------------------------ ListView 适配器

    private class EntryHolder(
        val card: LinearLayout,
        val timeView: TextView,
        val srcTag: TextView,
        val kindView: TextView,
        val speedTag: TextView,
        val translateBtn: TextView,
        val copyBtn: TextView,
        val bodyRow: LinearLayout,
        val bodyView: TextView,
        val chevronView: TextView,
        val trBox: LinearLayout,
        val trLangBtn: TextView,
        val trCloseBtn: TextView,
        val trContentView: TextView,
        val trActionRow: LinearLayout,
        val trCopyBtn: TextView,
        val trRetryBtn: TextView,
        val detailBox: LinearLayout,
        val rawHeaderRow: LinearLayout,
        val rawCopyBtn: TextView,
        val rawView: TextView,
        val draftLabel: TextView,
        val draftView: TextView,
        val metaView: TextView,
        val collectBtn: TextView,
        val deleteBtn: TextView,
    )

    private inner class HistoryAdapter : BaseAdapter() {
        override fun getCount(): Int = rows.size
        override fun getItem(position: Int): Any = rows[position]
        override fun getItemId(position: Int): Long = position.toLong()
        override fun getViewTypeCount(): Int = 2
        override fun getItemViewType(position: Int): Int = if (rows[position] is Row.DayHeader) 0 else 1

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            return when (val row = rows[position]) {
                is Row.DayHeader -> bindHeader(row, convertView)
                is Row.Item -> bindEntry(row.entry, convertView)
            }
        }

        private fun bindHeader(h: Row.DayHeader, convertView: View?): View {
            val box = (convertView as? LinearLayout) ?: UiKit.row(activity).apply {
                setPadding(activity.px(4), activity.px(14), activity.px(4), activity.px(6))
                addView(UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted, bold = true).apply { tag = "lbl" })
                addView(UiKit.tag(activity, "").apply {
                    tag = "cnt"
                    layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                        marginStart = activity.px(8)
                    }
                })
                addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                addView(UiKit.label(activity, "切换日期 ›", UiKit.FS_META, R.color.faint))
            }
            box.findViewWithTag<TextView>("lbl").text = h.label
            box.findViewWithTag<TextView>("cnt").text = "${h.count} 条"
            box.setOnClickListener { openDatePicker() }
            return box
        }

        private fun bindEntry(e: Entry, convertView: View?): View {
            val wrap: LinearLayout
            val h: EntryHolder
            if (convertView != null && convertView.tag is EntryHolder) {
                wrap = convertView as LinearLayout
                h = convertView.tag as EntryHolder
            } else {
                wrap = UiKit.column(activity).apply { setPadding(0, 0, 0, activity.px(8)) }
                val card = UiKit.card(activity, radiusDp = 16).apply {
                    setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                }
                val topRow = UiKit.row(activity)
                val leftMeta = UiKit.row(activity)
                val srcTag = UiKit.tag(activity, "")
                val timeView = UiKit.label(activity, "", UiKit.FS_META, R.color.muted).apply {
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                val speedTag = UiKit.tag(activity, "")
                val kindView = UiKit.label(activity, "", UiKit.FS_META, R.color.faint).apply {
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                val translateBtn = UiKit.label(activity, "翻译", UiKit.FS_META, R.color.accent_ink_soft, bold = true).apply {
                    maxLines = 1
                    setPadding(activity.px(8), activity.px(4), activity.px(8), activity.px(4))
                    background = UiKit.ripple(activity, R.color.accent_soft, radiusDp = 10)
                }
                val copyBtn = UiKit.label(activity, "复制", UiKit.FS_META, R.color.muted, bold = true).apply {
                    maxLines = 1
                    setPadding(activity.px(8), activity.px(4), activity.px(4), activity.px(4))
                }
                leftMeta.addView(srcTag)
                leftMeta.addView(timeView, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                leftMeta.addView(speedTag, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                leftMeta.addView(kindView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = activity.px(6) })
                topRow.addView(leftMeta, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(4) })
                topRow.addView(translateBtn)
                topRow.addView(copyBtn, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(4) })
                card.addView(topRow)

                val bodyRow = UiKit.row(activity).apply {
                    gravity = Gravity.TOP
                    setPadding(0, activity.px(8), 0, 0)
                }
                val bodyView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.ink).apply {
                    setLineSpacing(0f, 1.28f)
                }
                val chevronView = UiKit.label(activity, "›", 17f, R.color.faint, bold = true).apply {
                    setPadding(activity.px(8), activity.px(1), 0, 0)
                }
                bodyRow.addView(bodyView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                bodyRow.addView(chevronView)
                card.addView(bodyRow)

                // 原位卡片译文区
                val trBox = UiKit.well(activity, radiusDp = 12).apply {
                    setPadding(activity.px(12), activity.px(10), activity.px(12), activity.px(10))
                    visibility = View.GONE
                }
                val trHead = UiKit.row(activity)
                val trLangBtn = UiKit.label(activity, "英语 ▾", UiKit.FS_META, R.color.accent_ink_soft, bold = true).apply {
                    setPadding(activity.px(8), activity.px(3), activity.px(8), activity.px(3))
                    background = UiKit.ripple(activity, R.color.accent_soft, radiusDp = 10)
                }
                val trCloseBtn = UiKit.label(activity, "收起", UiKit.FS_META, R.color.muted).apply {
                    setPadding(activity.px(8), activity.px(3), activity.px(4), activity.px(3))
                }
                trHead.addView(trLangBtn)
                trHead.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                trHead.addView(trCloseBtn)
                trBox.addView(trHead)

                val trContentView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.ink).apply {
                    setLineSpacing(0f, 1.28f)
                    setPadding(0, activity.px(8), 0, 0)
                }
                trBox.addView(trContentView)

                val trActionRow = UiKit.row(activity).apply {
                    setPadding(0, activity.px(8), 0, 0)
                }
                val trCopyBtn = UiKit.pill(activity, "复制译文") {}
                val trRetryBtn = UiKit.pill(activity, "重试", primary = true) {}
                trActionRow.addView(trCopyBtn)
                trActionRow.addView(trRetryBtn)
                trBox.addView(trActionRow)
                card.addView(trBox, UiKit.wide(activity, top = 10))

                // 展开详情区
                val detailBox = UiKit.column(activity).apply { setPadding(0, activity.px(10), 0, 0) }
                detailBox.addView(UiKit.line(activity, startDp = 0))
                val rawHeaderRow = UiKit.row(activity).apply { setPadding(0, activity.px(8), 0, activity.px(2)) }
                rawHeaderRow.addView(
                    UiKit.label(activity, "识别原话", UiKit.FS_META, R.color.muted, bold = true),
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                )
                val rawCopyBtn = UiKit.label(activity, "复制原话", UiKit.FS_META, R.color.accent_ink_soft, bold = true).apply {
                    setPadding(activity.px(8), activity.px(2), activity.px(2), activity.px(2))
                }
                rawHeaderRow.addView(rawCopyBtn)
                val rawView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply { setLineSpacing(0f, 1.22f) }
                val draftLabel = UiKit.label(activity, "词典纠错后", UiKit.FS_META, R.color.muted, bold = true).apply {
                    setPadding(0, activity.px(8), 0, activity.px(2))
                }
                val draftView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply { setLineSpacing(0f, 1.22f) }
                val metaView = UiKit.label(activity, "", UiKit.FS_META, R.color.faint).apply {
                    setPadding(0, activity.px(8), 0, 0)
                }
                val bottomRow = UiKit.row(activity).apply { setPadding(0, activity.px(10), 0, 0) }
                val collectBtn = UiKit.pill(activity, "收词") {}
                val deleteBtn = UiKit.pill(activity, "删除", danger = true) {}
                bottomRow.addView(collectBtn)
                bottomRow.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                bottomRow.addView(deleteBtn)

                detailBox.addView(rawHeaderRow)
                detailBox.addView(rawView)
                detailBox.addView(draftLabel)
                detailBox.addView(draftView)
                detailBox.addView(metaView)
                detailBox.addView(bottomRow)
                card.addView(detailBox)
                wrap.addView(card)

                h = EntryHolder(
                    card, timeView, srcTag, kindView, speedTag, translateBtn, copyBtn,
                    bodyRow, bodyView, chevronView,
                    trBox, trLangBtn, trCloseBtn, trContentView, trActionRow, trCopyBtn, trRetryBtn,
                    detailBox, rawHeaderRow, rawCopyBtn, rawView, draftLabel, draftView, metaView, collectBtn, deleteBtn,
                )
                wrap.tag = h
            }

            val expanded = expandedId == e.id
            val rawMatch = query.isNotEmpty() && !e.body.lowercase().contains(query.lowercase())
            val tr = activeTranslation?.takeIf { it.entryId == e.id }

            val clock = SimpleDateFormat("HH:mm", Locale.CHINA).format(Date(e.started))
            val dur = "${e.ms / 60_000}:${String.format(Locale.US, "%02d", (e.ms / 1000) % 60)}"
            h.timeView.text = "$clock · $dur"

            val isPhone = e.source == "phone"
            h.srcTag.text = if (isPhone) "手机" else "电脑"
            h.srcTag.setTextColor(activity.getColor(if (isPhone) R.color.accent_ink_soft else R.color.muted))
            (h.srcTag.background as? android.graphics.drawable.GradientDrawable)?.setColor(
                activity.getColor(if (isPhone) R.color.accent_soft else R.color.inset),
            )
            h.kindView.text = if (e.kind == "faithful") "原话" else "整理"

            val meta = runCatching { if (e.metaJson.isNotEmpty()) JSONObject(e.metaJson) else null }.getOrNull()
            val totalMs = meta?.optLong("total_ms", 0L) ?: 0L
            if (totalMs in 1..120_000) {
                h.speedTag.text = String.format(Locale.US, "%.1fs", totalMs / 1000.0)
                h.speedTag.visibility = View.VISIBLE
            } else {
                h.speedTag.visibility = View.GONE
            }

            h.translateBtn.text = if (tr != null) "收起" else "翻译"
            h.copyBtn.text = if (copiedId == e.id) "已复制" else "复制"
            h.chevronView.text = if (expanded) "⌄" else "›"

            h.bodyView.text = if (e.body.isEmpty()) "（无文字）" else UiKit.highlight(activity, e.body, query)
            h.bodyView.maxLines = if (expanded) Int.MAX_VALUE else 4
            h.bodyView.ellipsize = if (expanded) null else TextUtils.TruncateAt.END

            h.translateBtn.setOnClickListener { toggleTranslation(e) }
            h.copyBtn.setOnClickListener { copyText(e.body, e.id, 0) }
            h.bodyRow.setOnClickListener {
                expandedId = if (expanded) "" else e.id
                notifyDataSetChanged()
            }
            h.card.setOnLongClickListener {
                confirmDelete(e)
                true
            }

            // 绑定卡片内译文区
            if (tr != null) {
                h.trBox.visibility = View.VISIBLE
                val lang = langByCode(tr.langCode)
                h.trLangBtn.text = "${lang.zh} ▾"
                h.trLangBtn.setOnClickListener { openLanguagePicker(e, tr.langCode) }
                h.trCloseBtn.setOnClickListener {
                    clearTranslation()
                    notifyDataSetChanged()
                }
                when (tr.status) {
                    "loading" -> {
                        h.trContentView.text = "翻译中…"
                        h.trContentView.setTextColor(activity.getColor(R.color.muted))
                        h.trActionRow.visibility = View.GONE
                    }
                    "done" -> {
                        h.trContentView.text = tr.text
                        h.trContentView.setTextColor(activity.getColor(R.color.ink))
                        h.trActionRow.visibility = View.VISIBLE
                        h.trCopyBtn.visibility = View.VISIBLE
                        h.trRetryBtn.visibility = View.GONE
                        h.trCopyBtn.text = if (copiedTrId == e.id) "已复制译文" else "复制译文"
                        h.trCopyBtn.setOnClickListener { copyText(tr.text, e.id, 2) }
                    }
                    else -> {
                        h.trContentView.text = tr.error.ifEmpty { "翻译失败" }
                        h.trContentView.setTextColor(activity.getColor(R.color.danger))
                        h.trActionRow.visibility = View.VISIBLE
                        h.trCopyBtn.visibility = View.GONE
                        h.trRetryBtn.visibility = View.VISIBLE
                        h.trRetryBtn.setOnClickListener { requestTranslation(e, lang) }
                    }
                }
            } else {
                h.trBox.visibility = View.GONE
            }

            if (expanded || rawMatch) {
                h.detailBox.visibility = View.VISIBLE
                val showRaw = e.raw.isNotBlank() && stripPunct(e.raw) != stripPunct(e.body)
                h.rawHeaderRow.visibility = if (showRaw) View.VISIBLE else View.GONE
                h.rawView.visibility = if (showRaw) View.VISIBLE else View.GONE
                h.rawView.text = UiKit.highlight(activity, e.raw, query)
                h.rawCopyBtn.text = if (copiedRawId == e.id) "已复制" else "复制原话"
                h.rawCopyBtn.setOnClickListener { copyText(e.raw, e.id, 1) }

                val showDraft = expanded && e.draft.isNotBlank() &&
                    stripPunct(e.draft) != stripPunct(e.raw) && stripPunct(e.draft) != stripPunct(e.body)
                h.draftLabel.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.text = UiKit.highlight(activity, e.draft, query)

                if (expanded) {
                    val metaParts = buildList {
                        val app = meta?.optString("focus_app").orEmpty()
                        if (app.isNotEmpty()) add(app)
                        val asrMs = meta?.optLong("asr_ms", 0L) ?: 0L
                        val polishMs = meta?.optLong("polish_ms", 0L) ?: 0L
                        if (asrMs > 0 || polishMs > 0) {
                            add("识别 ${String.format(Locale.US, "%.1fs", asrMs / 1000.0)} · 整理 ${String.format(Locale.US, "%.1fs", polishMs / 1000.0)}")
                        }
                        val sc = meta?.optInt("screen_chars", 0) ?: 0
                        if (sc > 0) add("屏幕 $sc 字")
                        val usage = meta?.optJSONObject("deep_usage")
                        if (usage != null) {
                            val cost = usage.optDouble("cost_yuan", -1.0)
                            if (cost >= 0.0) add("约 ${UiKit.formatYuan(cost)}")
                        }
                    }
                    h.metaView.text = metaParts.joinToString(" · ")
                    h.metaView.visibility = if (metaParts.isNotEmpty()) View.VISIBLE else View.GONE
                    h.collectBtn.visibility = View.VISIBLE
                    h.deleteBtn.visibility = View.VISIBLE
                    h.collectBtn.setOnClickListener { openCollectWordSheet(e) }
                    h.deleteBtn.setOnClickListener { confirmDelete(e) }
                } else {
                    h.metaView.visibility = View.GONE
                    h.collectBtn.visibility = View.GONE
                    h.deleteBtn.visibility = View.GONE
                }
            } else {
                h.detailBox.visibility = View.GONE
            }
            return wrap
        }
    }

    private fun stripPunct(s: String) = s.replace(Regex("[\\s，。！？、；：,.!?;:\"'“”‘’（）()【】\\[\\]—…·-]+"), "")

    private companion object {
        const val BATCH_SIZE = 24
        val LANGUAGES = listOf(
            Lang("en", "英语", "English"),
            Lang("ja", "日语", "日本語"),
            Lang("ko", "韩语", "한국어"),
            Lang("fr", "法语", "Français"),
            Lang("de", "德语", "Deutsch"),
            Lang("es", "西班牙语", "Español"),
            Lang("ru", "俄语", "Русский"),
            Lang("pt", "葡萄牙语", "Português"),
            Lang("it", "意大利语", "Italiano"),
            Lang("ar", "阿拉伯语", "العربية"),
            Lang("th", "泰语", "ไทย"),
            Lang("vi", "越南语", "Tiếng Việt"),
            Lang("zh-Hant", "繁体中文", "繁體中文"),
        )
    }
}
