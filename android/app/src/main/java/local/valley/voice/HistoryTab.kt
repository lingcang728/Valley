package local.valley.voice

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import org.json.JSONArray
import org.json.JSONObject
import java.time.LocalDate
import java.time.YearMonth
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

/** 列表只负责预览和快捷操作。长文、对照与管理操作放在独立滚动的阅读面板。 */
class HistoryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val openSettings: () -> Unit,
    private val onBackStateChanged: () -> Unit,
    private val onContentScrolled: () -> Unit = {},
) {
    private val main = Handler(Looper.getMainLooper())
    private val translateIo = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-translate").apply { isDaemon = true }
    }
    private val reqSeq = AtomicLong(0)
    private val trSeq = AtomicLong(0)

    private var scope = "all"
    private var query = ""
    /** 0=今天, 1=近7天, 2=近14天, 3=近30天, 4=全部日期（默认展示全量按日流式列表） */
    private var rangeIdx = 4
    /** 当天真实总条数（来自 listHistoryDates），用于日期分组头展示，避免分页时只报当前已加载条数。 */
    private var dayCounts: Map<String, Int> = emptyMap()
    /** 指定某一天 yyyy-MM-dd（非空时优先生效）。 */
    private var pinnedDay: String = ""

    private var total = 0
    private var loading = false
    private data class Filter(val scope: String, val query: String, val start: Long, val end: Long)
    private var loadedFilter: Filter? = null
    private var copiedId = ""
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
    )

    private var activeTranslation: TranslationState? = null

    /** 在 io 线程一次性预解析完所有时间与 meta 字段，彻底避免主线程滚动期间创建 JSONObject / SimpleDateFormat。 */
    private data class UiEntry(
        val id: String,
        val source: String,
        val started: Long,
        val dayKey: String,
        val clockStr: String,
        val durStr: String,
        val metaTags: List<String>,
        val body: String,
        val raw: String,
        val draft: String,
        val showRawDiff: Boolean,
        val showDraftDiff: Boolean,
    )

    private sealed class Row {
        data class DayHeader(val dayKey: String, val label: String, val count: Int) : Row()
        data class Item(val entry: UiEntry) : Row()
        data class Footer(val message: String, val showQuickExpand: Boolean) : Row()
    }

    private val entries = ArrayList<UiEntry>()
    private val rows = ArrayList<Row>()

    private lateinit var setupBox: LinearLayout
    private lateinit var countView: TextView
    private lateinit var searchBar: UiKit.SearchBar
    private val chipSpecs = listOf("全部时间" to 4, "今天" to 0, "近 7 天" to 1, "近 30 天" to 3)
    private val rangeChips = ArrayList<TextView>()
    private lateinit var filterBanner: LinearLayout
    private lateinit var pullStatus: TextView
    private lateinit var recycler: RecyclerView
    private val adapter = HistoryAdapter()

    private val searchDebouncer = Runnable {
        clearTranslation()
        onBackStateChanged()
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

    fun setBottomInset(insetPx: Int) {
        if (::recycler.isInitialized) {
            recycler.setPadding(
                activity.px(16),
                activity.px(4),
                activity.px(16),
                activity.px(UiKit.LIST_BOTTOM_PAD_DP) + insetPx,
            )
        }
    }

    fun canHandleBack(): Boolean = activeTranslation != null || searchBar.hasQuery()

    fun consumeBack(): Boolean {
        if (activeTranslation != null) {
            clearTranslation()
            return true
        }
        if (searchBar.hasQuery()) {
            searchBar.clear()
            return true
        }
        return false
    }

    private fun buildView(): View {
        val container = UiKit.column(activity).apply {
            isFocusable = true
            isFocusableInTouchMode = true
            descendantFocusability = ViewGroup.FOCUS_BEFORE_DESCENDANTS
        }
        val topBar = UiKit.column(activity).apply {
            setPadding(activity.px(16), activity.px(10), activity.px(16), 0)
        }
        val titleRow = UiKit.row(activity).apply {
            minimumHeight = activity.px(44)
            addView(UiKit.pageTitle(activity, "历史"))
            countView = UiKit.numLabel(activity, "", UiKit.FS_HINT, R.color.muted, weight = 500).apply {
                setPadding(activity.px(8), activity.px(2), 0, 0)
            }
            addView(countView)
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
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

        searchBar = UiKit.searchBox(activity, "搜索历史原文或整理稿") { text ->
            query = text.trim()
            main.removeCallbacks(searchDebouncer)
            main.postDelayed(searchDebouncer, 160L)
        }
        topBar.addView(searchBar.view, UiKit.wide(activity, top = 8))

        // 轻量单行时间筛选芯片（替代厚重的双轨道堆叠）
        val chipRow = UiKit.row(activity)
        chipSpecs.forEachIndexed { pos, (label, idx) ->
            val chip = UiKit.numLabel(activity, label, UiKit.FS_META, R.color.muted, weight = 500).apply {
                gravity = Gravity.CENTER
                minHeight = activity.px(32)
                includeFontPadding = false
                setPadding(activity.px(10), 0, activity.px(10), 0)
                UiKit.pressFeedback(this)
                setOnClickListener {
                    pinnedDay = ""
                    rangeIdx = idx
                    clearTranslation()
                    loadFirstPage()
                }
            }
            rangeChips.add(chip)
            chipRow.addView(chip, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                if (pos > 0) marginStart = activity.px(4)
            })
        }
        updateRangeChips()
        val chipScroll = HorizontalScrollView(activity).apply {
            isHorizontalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            addView(chipRow)
            setOnTouchListener { v, e ->
                if (e.actionMasked == MotionEvent.ACTION_DOWN) v.parent?.requestDisallowInterceptTouchEvent(true)
                false
            }
        }
        val dateTools = UiKit.row(activity).apply {
            addView(chipScroll, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(UiKit.iconButton(activity, "按日期查找", R.drawable.ic_calendar, sizeDp = 44) {
                openDatePicker()
            })
        }
        topBar.addView(dateTools, UiKit.wide(activity, top = 3))

        filterBanner = UiKit.row(activity).apply {
            setPadding(activity.px(2), activity.px(8), activity.px(4), 0)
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

        recycler = RecyclerView(activity).apply {
            layoutManager = LinearLayoutManager(activity)
            adapter = this@HistoryTab.adapter
            itemAnimator = null
            clipToPadding = false
            setPadding(activity.px(16), activity.px(4), activity.px(16), activity.px(UiKit.LIST_BOTTOM_PAD_DP))
            addOnScrollListener(object : RecyclerView.OnScrollListener() {
                override fun onScrolled(rv: RecyclerView, dx: Int, dy: Int) {
                    if (dy != 0 || dx != 0) onContentScrolled()
                    if (dy <= 0 || loading || entries.size >= total) return
                    val lm = rv.layoutManager as LinearLayoutManager
                    val last = lm.findLastVisibleItemPosition()
                    if (last >= rows.size - 5) {
                        loadMore()
                    }
                }
            })
        }
        attachPullToSync(recycler)
        container.addView(recycler, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return container
    }

    private fun updateRangeChips() {
        val activeIdx = if (pinnedDay.isNotEmpty()) -1 else rangeIdx
        rangeChips.forEachIndexed { pos, chip ->
            val on = chipSpecs[pos].second == activeIdx
            chip.isSelected = on
            chip.setTextColor(activity.getColor(if (on) R.color.accent_ink_soft else R.color.muted))
            chip.typeface = UiKit.weight(if (on) 600 else 500)
            chip.background = UiKit.ripple(
                activity, if (on) R.color.accent_soft else null, radiusDp = AlightGlass.PILL_RADIUS_DP,
            )
        }
    }

    private fun attachPullToSync(rv: RecyclerView) {
        val slop = ViewConfiguration.get(activity).scaledTouchSlop
        var startY = 0f
        var armed = false
        rv.setOnTouchListener { _, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    armed = !rv.canScrollVertically(-1)
                    startY = e.y
                }
                MotionEvent.ACTION_MOVE -> {
                    if (armed && e.y - startY > slop * 4f) {
                        armed = false
                        if (store.paired) {
                            pullStatus.text = "正在同步…"
                            pullStatus.setTextColor(activity.getColor(R.color.accent_ink_soft))
                            pullStatus.visibility = View.VISIBLE
                            SyncManager.triggerNow(activity, manual = true) { outcome ->
                                when (outcome) {
                                    is LanOutcome.Success -> {
                                        pullStatus.text = "已同步最新记录"
                                        pullStatus.setTextColor(activity.getColor(R.color.accent_ink_soft))
                                        loadFirstPage()
                                    }
                                    LanOutcome.NoWifi, LanOutcome.PcOffline -> {
                                        pullStatus.text = "等待回到家里的网络"
                                        pullStatus.setTextColor(activity.getColor(R.color.muted))
                                    }
                                    LanOutcome.Unpaired -> {
                                        pullStatus.text = "电脑端已解除配对，请重新扫码"
                                        pullStatus.setTextColor(activity.getColor(R.color.danger))
                                    }
                                    is LanOutcome.PinMismatch -> {
                                        pullStatus.text = outcome.message
                                        pullStatus.setTextColor(activity.getColor(R.color.danger))
                                    }
                                    is LanOutcome.Failed -> {
                                        pullStatus.text = outcome.message
                                        pullStatus.setTextColor(activity.getColor(R.color.muted))
                                    }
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
        if (!active || !resumed) main.removeCallbacks(searchDebouncer)
        if (active && resumed) {
            main.postDelayed(periodicSync, 15_000L)
        }
    }

    fun dispose() {
        trSeq.incrementAndGet()
        translateIo.shutdownNow()
        main.removeCallbacksAndMessages(null)
    }

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, openSettings)
    }

    private fun clearTranslation() {
        val prevId = activeTranslation?.entryId.orEmpty()
        trSeq.incrementAndGet()
        activeTranslation = null
        if (prevId.isNotEmpty()) {
            notifyEntryChanged(prevId)
            onBackStateChanged()
        }
    }

    private fun currentTimeBounds(): Pair<Long, Long> {
        if (pinnedDay.isNotEmpty()) return dayBoundsMs(pinnedDay)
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
        return cal.timeInMillis to endMs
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
        return start to cal.timeInMillis
    }

    private fun renderFilterBanner() {
        filterBanner.removeAllViews()
        updateRangeChips()
        when {
            pinnedDay.isNotEmpty() -> {
                filterBanner.visibility = View.VISIBLE
                filterBanner.addView(
                    UiKit.tag(activity, "日期：${formatDayKey(pinnedDay)}", R.color.accent_soft, R.color.accent_ink_soft),
                )
                filterBanner.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                filterBanner.addView(UiKit.textAction(activity, "全部时间", R.color.accent_ink_soft) {
                    pinnedDay = ""
                    rangeIdx = 4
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
        val filter = Filter(sc, q, startMs, endMs)
        val refreshing = filter == loadedFilter
        val wanted = if (refreshing) maxOf(BATCH_SIZE, entries.size) else BATCH_SIZE
        renderFilterBanner()
        io.execute {
            Core.ensureStoreSync(activity)
            // 同步与返回前台时保留已读页。Rust 查询单次上限 100 条。
            val result = ArrayList<UiEntry>()
            var count: Int
            do {
                if (reqSeq.get() != seq) return@execute
                val raw = runCatching {
                    Core.listHistoryFiltered(sc, q, startMs, endMs, result.size, minOf(100, wanted - result.size))
                }.getOrDefault("{}")
                val page = parsePage(raw)
                count = page.second
                if (page.first.isEmpty()) break
                result.addAll(page.first)
            } while (result.size < minOf(count, wanted))
            val counts = parseDayCounts(runCatching { Core.listHistoryDates(sc, q) }.getOrDefault("[]"))
            activity.runOnUiThread {
                if (seq != reqSeq.get() || activity.isDestroyed) return@runOnUiThread
                loading = false
                val lm = recycler.layoutManager as LinearLayoutManager
                val first = lm.findFirstVisibleItemPosition()
                val anchor = if (refreshing && first > 0) rows.getOrNull(first) else null
                val offset = lm.findViewByPosition(first)?.let { lm.getDecoratedTop(it) - recycler.paddingTop } ?: 0
                loadedFilter = filter
                entries.clear()
                entries.addAll(result.distinctBy { it.id })
                total = count
                dayCounts = counts
                rebuildRows()
                if (!refreshing) {
                    lm.scrollToPositionWithOffset(0, 0)
                } else if (anchor != null) {
                    val index = rows.indexOfFirst {
                        when (anchor) {
                            is Row.Item -> it is Row.Item && it.entry.id == anchor.entry.id
                            is Row.DayHeader -> it is Row.DayHeader && it.dayKey == anchor.dayKey
                            else -> false
                        }
                    }
                    if (index >= 0 && index != first) lm.scrollToPositionWithOffset(index, offset)
                }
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

    private fun parseDayCounts(raw: String): Map<String, Int> {
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return emptyMap()
        val out = LinkedHashMap<String, Int>()
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: continue
            val day = item.optString("day")
            if (day.isNotEmpty()) out[day] = item.optInt("count", 0)
        }
        return out
    }
    /** 在 io 线程解析 JSON 并预格式化时间与耗时，让主线程滑动 0 解析开销。 */
    private fun parsePage(jsonStr: String): Pair<List<UiEntry>, Int> {
        val obj = runCatching { JSONObject(jsonStr) }.getOrNull() ?: return emptyList<UiEntry>() to 0
        val tot = obj.optInt("total", 0)
        val arr = obj.optJSONArray("items") ?: return emptyList<UiEntry>() to tot
        val dayKeyFmt = SimpleDateFormat("yyyy-MM-dd", Locale.US)
        val clockFmt = SimpleDateFormat("HH:mm", Locale.CHINA)
        val appNames = mutableMapOf<String, String>()
        val out = ArrayList<UiEntry>(arr.length())
        for (i in 0 until arr.length()) {
            val o = arr.getJSONObject(i)
            val started = o.optLong("started")
            val ms = o.optLong("ms")
            val body = o.optString("body")
            val raw = o.optString("raw")
            val draft = o.optString("draft")
            val metaJson = o.optString("meta_json")
            val meta = runCatching { if (metaJson.isNotEmpty()) JSONObject(metaJson) else null }.getOrNull()
            val totalMs = meta?.optLong("commit_dispatch_ms")?.takeIf { it > 0 }
                ?: meta?.optLong("total_ms", 0L) ?: 0L
            val totalSecStr = if (totalMs in 1..120_000) String.format(Locale.US, "%.1fs", totalMs / 1000.0) else ""
            val metaParts = buildList {
                val app = meta?.optString("focus_app").orEmpty()
                val appName = appNames.getOrPut(app) { UiKit.appName(activity, app) }
                if (appName.isNotEmpty()) add("用于 $appName")
                val asrMs = meta?.optLong("asr_ms", 0L) ?: 0L
                val polishMs = meta?.optLong("polish_ms", 0L) ?: 0L
                if (asrMs > 0) add("识别 ${String.format(Locale.US, "%.1fs", asrMs / 1000.0)}")
                if (polishMs > 0) add("整理 ${String.format(Locale.US, "%.1fs", polishMs / 1000.0)}")
                val sc = meta?.optInt("screen_chars", 0) ?: 0
                if (sc > 0) add("参考屏幕 $sc 字")
                val usage = meta?.optJSONObject("deep_usage")
                if (usage != null) {
                    val cost = usage.optDouble("cost_yuan", -1.0)
                    if (cost > 0.0) add("费用 ${UiKit.formatYuan(cost)}")
                }
            }
            val bodyStripped = stripPunct(body)
            val rawStripped = stripPunct(raw)
            val draftStripped = stripPunct(draft)
            val dObj = Date(started)
            out.add(
                UiEntry(
                    id = o.optString("id"),
                    source = o.optString("source"),
                    started = started,
                    dayKey = dayKeyFmt.format(dObj),
                    clockStr = clockFmt.format(dObj),
                    durStr = "${ms / 60_000}:${String.format(Locale.US, "%02d", (ms / 1000) % 60)}",
                    metaTags = buildList {
                        if (totalSecStr.isNotEmpty()) add("等待 $totalSecStr")
                        addAll(metaParts)
                    },
                    body = body,
                    raw = raw,
                    draft = draft,
                    showRawDiff = raw.isNotBlank() && rawStripped != bodyStripped,
                    showDraftDiff = draft.isNotBlank() && draftStripped != rawStripped && draftStripped != bodyStripped,
                ),
            )
        }
        return out to tot
    }

    private fun rebuildRows() {
        rows.clear()
        val grouped = LinkedHashMap<String, MutableList<UiEntry>>()
        for (e in entries) {
            grouped.getOrPut(e.dayKey) { ArrayList() }.add(e)
        }
        for ((dayKey, list) in grouped) {
            rows.add(Row.DayHeader(dayKey, formatDayHeader(list.first().started), dayCounts[dayKey] ?: list.size))
            for (e in list) rows.add(Row.Item(e))
        }
        countView.text = "${UiKit.formatCount(total.toLong())} 条"
        val footerMsg = when {
            entries.isEmpty() && query.isNotEmpty() -> "没有匹配的记录"
            entries.isEmpty() && pinnedDay.isNotEmpty() -> "${formatDayKey(pinnedDay)} 没有记录"
            entries.isEmpty() && rangeIdx == 0 -> "今天还没有听写记录"
            entries.isEmpty() -> "这段时间还没有听写记录"
            else -> "继续下滑加载"
        }
        val showExpand = entries.isEmpty() && (pinnedDay.isNotEmpty() || (query.isEmpty() && rangeIdx in 0..3))
        if (entries.isEmpty() || entries.size < total) {
            rows.add(Row.Footer(footerMsg, showExpand))
        }
        adapter.notifyDataSetChanged()
        recycler.post { onContentScrolled() }
    }

    private fun notifyEntryChanged(entryId: String) {
        if (entryId.isEmpty()) return
        val idx = rows.indexOfFirst { it is Row.Item && it.entry.id == entryId }
        if (idx >= 0) adapter.notifyItemChanged(idx)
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
                val buckets = parseDayCounts(raw)
                activity.runOnUiThread {
                    if (activity.isDestroyed || !sheet.isShowing) return@runOnUiThread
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
        val today = LocalDate.now()
        val dates = countsByDay.mapNotNull { (key, count) ->
            runCatching { LocalDate.parse(key) }.getOrNull()?.let { it to count }
        }.toMap()
        val months = dates.keys.map { YearMonth.from(it) }.distinct().sorted()
        var selected = runCatching { LocalDate.parse(pinnedDay) }.getOrNull()
            ?.takeIf { it in dates } ?: dates.keys.maxOrNull()
        var month = YearMonth.from(selected ?: today)

        fun choose(day: LocalDate?) {
            pinnedDay = day?.toString().orEmpty()
            rangeIdx = 4
            clearTranslation()
            sheet.dismiss()
            loadFirstPage()
        }

        fun draw() {
            host.removeAllViews()
            val prev = months.lastOrNull { it < month }
            val next = months.firstOrNull { it > month }
            fun arrow(label: String, icon: Int, target: YearMonth?) =
                UiKit.iconButton(activity, label, icon, sizeDp = 44, iconSizeDp = 18) {
                    if (target != null) {
                        month = target
                        selected = dates.keys.filter { YearMonth.from(it) == month }.maxOrNull()
                        draw()
                    }
                }.apply {
                    isEnabled = target != null
                    alpha = if (isEnabled) 1f else 0.24f
                }
            host.addView(UiKit.row(activity).apply {
                addView(arrow("上一个有记录的月份", R.drawable.ic_chevron_left, prev))
                addView(UiKit.numLabel(activity, "${month.year} 年 ${month.monthValue} 月", UiKit.FS_LABEL, R.color.ink, 600)
                    .apply { gravity = Gravity.CENTER }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(arrow("下一个有记录的月份", R.drawable.ic_chevron_right, next))
            })
            host.addView(UiKit.row(activity).apply {
                for (label in listOf("一", "二", "三", "四", "五", "六", "日")) {
                    addView(UiKit.label(activity, label, UiKit.FS_META, R.color.faint).apply {
                        gravity = Gravity.CENTER
                    }, LinearLayout.LayoutParams(0, activity.px(32), 1f))
                }
            })
            for (week in calendarWeeks(month)) {
                val row = UiKit.row(activity).apply { isBaselineAligned = false }
                for (day in week) {
                    val slot = LinearLayout.LayoutParams(0, activity.px(46), 1f)
                    if (day == null) {
                        row.addView(View(activity), slot)
                        continue
                    }
                    val number = day.dayOfMonth
                    val count = dates[day] ?: 0
                    val checked = day == selected
                    val ink = when {
                        checked -> R.color.primary_ink
                        day == today -> R.color.accent_ink_soft
                        count > 0 -> R.color.ink
                        else -> R.color.faint
                    }
                    val cell = UiKit.column(activity).apply {
                        gravity = Gravity.CENTER
                        isSelected = checked
                        contentDescription = "${month.monthValue}月${number}日，$count 条"
                        addView(UiKit.numLabel(activity, "$number", UiKit.FS_BODY, ink, if (count > 0) 600 else 400).apply {
                            gravity = Gravity.CENTER
                            includeFontPadding = false
                            if (checked) background = AlightGlass.primaryPillDrawable(activity)
                            else if (day == today) background = UiKit.shape(activity, R.color.accent_soft, 18, false)
                        }, LinearLayout.LayoutParams(activity.px(34), activity.px(34)))
                        addView(View(activity).apply {
                            background = UiKit.shape(activity, R.color.accent_ink_soft, 2, false)
                            visibility = if (count > 0 && !checked) View.VISIBLE else View.INVISIBLE
                        }, LinearLayout.LayoutParams(activity.px(4), activity.px(4)).apply { topMargin = activity.px(2) })
                        if (count > 0) {
                            background = UiKit.ripple(activity, radiusDp = 22)
                            setOnClickListener {
                                if (checked) choose(day) else {
                                    selected = day
                                    draw()
                                }
                            }
                        } else alpha = 0.55f
                    }
                    row.addView(cell, slot)
                }
                host.addView(row)
            }
            host.addView(UiKit.line(activity, startDp = 0))
            val day = selected
            host.addView(UiKit.row(activity).apply {
                addView(UiKit.textAction(activity, "全部日期") { choose(null) })
                addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                if (day != null) {
                    val label = if (day == today) "今天" else "${day.monthValue}月${day.dayOfMonth}日"
                    addView(UiKit.pill(activity, "查看$label · ${dates[day]} 条", primary = true, heightDp = 44) { choose(day) })
                } else {
                    addView(UiKit.label(activity, "暂无匹配记录", UiKit.FS_HINT, R.color.muted))
                }
            }, UiKit.wide(activity, top = 12))
        }
        draw()
    }

    // ------------------------------------------------------------------ 卡片内手动翻译与语言选择

    private fun langByCode(code: String): Lang = LANGUAGES.firstOrNull { it.code == code } ?: LANGUAGES.first()

    private fun toggleTranslation(e: UiEntry) {
        val cur = activeTranslation
        if (cur != null && cur.entryId == e.id && cur.bodyHash == previewSource(e).trim().hashCode()) {
            clearTranslation()
            return
        }
        requestTranslation(e, langByCode(store.translateLang))
    }

    private fun previewSource(e: UiEntry): String =
        if (query.isNotEmpty() && !e.body.contains(query, true) && e.raw.contains(query, true)) e.raw else e.body

    private fun requestTranslation(e: UiEntry, lang: Lang) {
        val sourceText = previewSource(e).trim()
        if (sourceText.isEmpty()) return
        val prevId = activeTranslation?.entryId.orEmpty()
        store.translateLang = lang.code
        val myReq = trSeq.incrementAndGet()
        val bodyHash = sourceText.hashCode()
        activeTranslation = TranslationState(
            entryId = e.id,
            bodyHash = bodyHash,
            langCode = lang.code,
            status = "loading",
        )
        if (prevId.isNotEmpty() && prevId != e.id) notifyEntryChanged(prevId)
        notifyEntryChanged(e.id)
        onBackStateChanged()

        translateIo.execute {
            if (myReq != trSeq.get() || activity.isDestroyed) return@execute
            val key = store.apiKey
            val raw = runCatching {
                Core.translateText("https://api.deepseek.com", key, "deepseek-flash", sourceText, lang.zh, lang.nativeName)
            }.getOrDefault("""{"ok":false,"message":"翻译异常，请重试"}""")
            val obj = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
            val ok = obj.optBoolean("ok", false)
            val text = obj.optString("text")
            val err = obj.optString("message").ifEmpty { "翻译失败，请重试" }
            activity.runOnUiThread {
                val now = activeTranslation
                if (activity.isDestroyed || myReq != trSeq.get() || now == null || now.entryId != e.id || now.bodyHash != bodyHash || now.langCode != lang.code) {
                    return@runOnUiThread
                }
                activeTranslation = if (ok && text.isNotBlank()) {
                    now.copy(status = "done", text = text, error = "")
                } else {
                    now.copy(status = "error", text = "", error = err)
                }
                notifyEntryChanged(e.id)
            }
        }
    }

    private fun openLanguagePicker(e: UiEntry, currentCode: String) {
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
                            addView(UiKit.vectorIcon(activity, R.drawable.ic_check, 18, R.color.accent_ink_soft))
                        }
                        setOnClickListener {
                            sheet.dismiss()
                            requestTranslation(e, lang)
                        }
                    }
                    listBox.addView(row)
                }
            }
            body.addView(UiKit.searchBox(activity, "搜索语言（如 日语 / English）") { render(it) }.view, UiKit.wide(activity, bottom = 10))
            body.addView(listBox)
            render("")
        }.show()
    }

    // ------------------------------------------------------------------ 收词 BottomSheet

    private fun openCollectWordSheet(e: UiEntry) {
        BottomSheet(activity, "收入词典") { sheet, body ->
            val rightInput = UiKit.editorInput(activity, "例如 山谷 Valley")
            val wrongInput = UiKit.editorInput(activity, "易错写法（选填）")
            rightInput.imeOptions = android.view.inputmethod.EditorInfo.IME_ACTION_NEXT
            val errView = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                setPadding(0, activity.px(8), 0, 0)
                visibility = View.GONE
            }
            // LCS 差异候选芯片：点一下自动填好「正确写法 / 容易听成」，手机不必手打。
            val candLabel = UiKit.label(activity, "从原话与成品的差异里点一下自动填好", UiKit.FS_META, R.color.muted, bold = true)
                .apply { visibility = View.GONE }
            val chipBox = UiKit.ChipFlowLayout(activity, hGapDp = 8, vGapDp = 8).apply { visibility = View.GONE }
            body.addView(candLabel, UiKit.wide(activity, bottom = 6))
            body.addView(chipBox, UiKit.wide(activity, bottom = 12))
            if (e.raw.isNotBlank() && e.body.isNotBlank() && e.raw != e.body) {
                io.execute {
                    val rawPairs = runCatching { Core.suggestPairs(e.raw, e.body) }.getOrDefault("[]")
                    val arr = runCatching { JSONArray(rawPairs) }.getOrNull()
                    val pairs = ArrayList<Pair<String, String>>()
                    if (arr != null) {
                        for (i in 0 until arr.length()) {
                            val p = arr.optJSONArray(i) ?: continue
                            val w = p.optString(0).trim()
                            val r = p.optString(1).trim()
                            if (w.isNotEmpty() && r.isNotEmpty()) pairs.add(w to r)
                        }
                    }
                    if (pairs.isEmpty()) return@execute
                    activity.runOnUiThread {
                        if (activity.isDestroyed) return@runOnUiThread
                        chipBox.removeAllViews()
                        pairs.forEach { (w, r) ->
                            chipBox.addView(UiKit.pill(activity, "$w → $r") {
                                rightInput.setText(r)
                                wrongInput.setText(w)
                                errView.visibility = View.GONE
                            })
                        }
                        candLabel.visibility = View.VISIBLE
                        chipBox.visibility = View.VISIBLE
                    }
                }
            }
            body.addView(UiKit.label(activity, "正确写法", UiKit.FS_META, R.color.muted, bold = true))
            body.addView(rightInput, UiKit.wide(activity, top = 6, bottom = 12))
            body.addView(UiKit.label(activity, "容易听成", UiKit.FS_META, R.color.muted, bold = true))
            body.addView(wrongInput, UiKit.wide(activity, top = 6))
            body.addView(errView)

            val saveBtn = UiKit.pill(activity, "保存", primary = true) {}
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
            sheet.editor(saveBtn) { rightInput.text.isNotBlank() || wrongInput.text.isNotBlank() }
        }.show()
    }

    // ------------------------------------------------------------------ 复制与删除

    private fun copyText(text: String): Boolean {
        if (text.isBlank()) return false
        return runCatching {
            activity.getSystemService(ClipboardManager::class.java)
                .setPrimaryClip(ClipData.newPlainText("山谷", text))
        }.onFailure {
            android.widget.Toast.makeText(activity, "复制失败，请重试", android.widget.Toast.LENGTH_SHORT).show()
        }.isSuccess
    }

    private fun showEntry(e: UiEntry, translation: TranslationState?) {
        BottomSheet(activity, "${formatDayKey(e.dayKey).substringBefore(" · ")}  ${e.clockStr}") { sheet, body ->
            val info = UiKit.row(activity).apply {
                val device = if (e.source == "phone") "手机" else "电脑"
                addView(UiKit.numLabel(activity, "$device · ${e.durStr}", UiKit.FS_HINT, R.color.muted),
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(UiKit.textAction(activity, "收词", R.color.accent_ink_soft) { openCollectWordSheet(e) })
                addView(UiKit.iconButton(activity, "删除记录", R.drawable.ic_trash, iconSizeDp = 17) {
                    confirmDelete(e) { sheet.dismiss() }
                })
            }
            body.addView(info)
            fun section(title: String, content: String) {
                if (content.isBlank()) return
                body.addView(UiKit.line(activity, startDp = 0), UiKit.wide(activity, top = 10).apply { height = activity.px(1) })
                body.addView(UiKit.row(activity).apply {
                    addView(UiKit.label(activity, title, UiKit.FS_HINT, R.color.muted, bold = true),
                        LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    val copy = UiKit.textAction(activity, "复制", R.color.accent_ink_soft)
                    copy.setOnClickListener {
                        if (copyText(content)) {
                            copy.text = "已复制"
                            copy.postDelayed({ copy.text = "复制" }, 1200L)
                        }
                    }
                    addView(copy)
                }, UiKit.wide(activity, top = 6))
                body.addView(UiKit.label(activity, "", UiKit.FS_LABEL, R.color.ink).apply {
                    text = UiKit.highlight(activity, content, query)
                    setTextIsSelectable(true)
                    setLineSpacing(activity.px(6).toFloat(), 1f)
                }, UiKit.wide(activity, top = 4, bottom = 6))
            }
            if (translation?.status == "done") section(langByCode(translation.langCode).zh, translation.text)
            section("听写内容", e.body)
            if (e.showRawDiff || (query.isNotEmpty() && e.raw.contains(query, true) && !e.body.contains(query, true))) {
                section("识别原话", e.raw)
            }
            if (e.showDraftDiff) section("词典纠错后", e.draft)
            if (e.metaTags.isNotEmpty()) {
                body.addView(UiKit.ChipFlowLayout(activity, hGapDp = 6, vGapDp = 6).apply {
                    e.metaTags.forEach { addView(UiKit.tag(activity, it)) }
                }, UiKit.wide(activity, top = 14))
            }
        }.show()
    }

    private fun confirmDelete(e: UiEntry, afterConfirm: () -> Unit = {}) {
        BottomSheet.showConfirm(
            activity,
            title = "删除记录？",
            message = "会从所有设备删除这条听写记录。删除后无法恢复。",
            confirmText = "确认删除",
            danger = true,
        ) {
            afterConfirm()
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

    // ------------------------------------------------------------------ RecyclerView 适配器

    private class HeaderVH(
        root: LinearLayout,
        val label: TextView,
        val subLabel: TextView,
        val count: TextView,
    ) : RecyclerView.ViewHolder(root)

    private class FooterVH(root: LinearLayout, val label: TextView, val actionRow: LinearLayout) : RecyclerView.ViewHolder(root)

    private class EntryVH(
        val card: LinearLayout,
        val body: TextView,
        val status: TextView,
        val translate: TextView,
        val copy: TextView,
        val error: TextView,
    ) : RecyclerView.ViewHolder(card)

    private inner class HistoryAdapter : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
        override fun getItemCount(): Int = rows.size

        override fun getItemViewType(position: Int): Int = when (rows[position]) {
            is Row.DayHeader -> 0
            is Row.Item -> 1
            is Row.Footer -> 2
        }

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RecyclerView.ViewHolder = when (viewType) {
            0 -> {
                val lbl = UiKit.label(activity, "", 14.5f, R.color.ink, bold = true)
                val sub = UiKit.label(activity, "", UiKit.FS_META, R.color.faint)
                val cnt = UiKit.numLabel(activity, "", UiKit.FS_META, R.color.muted, weight = 500)
                val box = UiKit.row(activity).apply {
                    layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                    addView(lbl)
                    addView(sub, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) })
                    addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                    addView(cnt)
                }
                HeaderVH(box, lbl, sub, cnt)
            }
            2 -> {
                val lbl = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply { gravity = Gravity.CENTER }
                val actionRow = UiKit.row(activity).apply {
                    gravity = Gravity.CENTER
                    setPadding(0, activity.px(10), 0, 0)
                }
                val box = UiKit.column(activity).apply {
                    layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                    gravity = Gravity.CENTER_HORIZONTAL
                    setPadding(activity.px(12), activity.px(18), activity.px(12), activity.px(12))
                    addView(lbl)
                    addView(actionRow)
                }
                FooterVH(box, lbl, actionRow)
            }
            else -> createEntryVH()
        }

        private fun createEntryVH(): EntryVH {
            val card = UiKit.card(activity, radiusDp = 18).apply {
                layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
                    bottomMargin = activity.px(10)
                }
                foreground = UiKit.ripple(activity, radiusDp = 18)
                setPadding(activity.px(15), activity.px(13), activity.px(7), activity.px(4))
            }
            val body = UiKit.label(activity, "", UiKit.FS_LABEL, R.color.ink).apply {
                maxLines = 4
                ellipsize = TextUtils.TruncateAt.END
                setLineSpacing(activity.px(5).toFloat(), 1f)
                setPadding(0, 0, activity.px(8), 0)
            }
            card.addView(body, UiKit.wide(activity))
            val error = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                visibility = View.GONE
                maxLines = 2
                ellipsize = TextUtils.TruncateAt.END
            }
            card.addView(error, UiKit.wide(activity, top = 6))
            val status = UiKit.numLabel(activity, "", UiKit.FS_META, R.color.faint).apply {
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                gravity = Gravity.CENTER_VERTICAL
                minHeight = activity.px(40)
            }
            val translate = UiKit.textAction(activity, "翻译").apply { minHeight = activity.px(40) }
            val copy = UiKit.textAction(activity, "复制").apply { minHeight = activity.px(40) }
            card.addView(UiKit.row(activity).apply {
                isBaselineAligned = false
                addView(status, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(translate)
                addView(copy, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(4) })
            }, UiKit.wide(activity, top = 3))
            return EntryVH(card, body, status, translate, copy, error)
        }

        override fun onBindViewHolder(holder: RecyclerView.ViewHolder, position: Int) {
            when (val row = rows[position]) {
                is Row.DayHeader -> {
                    val vh = holder as HeaderVH
                    val parts = row.label.split(" · ", limit = 2)
                    vh.itemView.setPadding(activity.px(4), activity.px(if (position == 0) 6 else 18), activity.px(4), activity.px(8))
                    vh.label.text = parts[0]
                    vh.subLabel.text = parts.getOrElse(1) { "" }
                    vh.subLabel.visibility = if (parts.size > 1) View.VISIBLE else View.GONE
                    vh.count.text = "${row.count} 条"
                }
                is Row.Footer -> {
                    val vh = holder as FooterVH
                    vh.label.text = row.message
                    vh.actionRow.removeAllViews()
                    if (row.showQuickExpand) {
                        vh.actionRow.visibility = View.VISIBLE
                        if (rangeIdx != 3) {
                            vh.actionRow.addView(UiKit.pill(activity, "近 30 天") {
                                pinnedDay = ""
                                rangeIdx = 3
                                loadFirstPage()
                            })
                        }
                        vh.actionRow.addView(
                            UiKit.pill(activity, "查看全部", primary = true) {
                                pinnedDay = ""
                                rangeIdx = 4
                                loadFirstPage()
                            },
                            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                                if (vh.actionRow.childCount > 0) marginStart = activity.px(8)
                            },
                        )
                    } else {
                        vh.actionRow.visibility = View.GONE
                    }
                }
                is Row.Item -> bindEntry(holder as EntryVH, row.entry)
            }
        }

        private fun TextView.actionIcon(res: Int, active: Boolean, end: Boolean = false) {
            val color = activity.getColor(if (active) R.color.accent_ink_soft else R.color.muted)
            val icon = activity.getDrawable(res)!!.mutate().apply {
                setTint(color)
                setBounds(0, 0, activity.px(16), activity.px(16))
            }
            setTextColor(color)
            compoundDrawablePadding = activity.px(5)
            setCompoundDrawablesRelative(if (end) null else icon, null, if (end) icon else null, null)
        }

        private fun bindEntry(h: EntryVH, e: UiEntry) {
            val source = previewSource(e)
            val tr = activeTranslation?.takeIf { it.entryId == e.id && it.bodyHash == source.trim().hashCode() }
            val translated = tr?.status == "done"
            val rawMatch = source != e.body
            val visible = if (translated) tr!!.text else source
            h.body.text = when {
                translated -> visible
                rawMatch -> UiKit.highlight(activity, "原话 · ${e.raw}", query)
                else -> UiKit.highlight(activity, visible.ifBlank { "（无文字）" }, query)
            }
            h.card.setOnClickListener { showEntry(e, tr) }
            h.card.setOnLongClickListener { confirmDelete(e); true }
            h.status.apply {
                if (tr == null) {
                    val device = if (e.source == "phone") "手机" else "电脑"
                    text = "${e.clockStr}  ·  $device"
                    setCompoundDrawablesRelative(null, null, null, null)
                    setTextColor(activity.getColor(R.color.faint))
                    setOnClickListener(null)
                    isClickable = false
                    isFocusable = false
                } else {
                    text = langByCode(tr.langCode).zh + if (tr.status == "loading") " · 翻译中" else ""
                    actionIcon(R.drawable.ic_chevron_down, true, end = true)
                    setOnClickListener { openLanguagePicker(e, tr.langCode) }
                    isFocusable = true
                }
            }
            h.error.visibility = if (tr?.status == "error") View.VISIBLE else View.GONE
            h.error.text = tr?.error.orEmpty()
            h.translate.apply {
                text = when (tr?.status) {
                    "done" -> "原文"
                    "loading" -> "取消"
                    "error" -> "重试"
                    else -> "翻译"
                }
                actionIcon(R.drawable.ic_translate, tr != null)
                setOnClickListener {
                    if (tr?.status == "error") requestTranslation(e, langByCode(tr.langCode))
                    else toggleTranslation(e)
                }
                setOnLongClickListener { openLanguagePicker(e, tr?.langCode ?: store.translateLang); true }
            }
            val mark = e.id + if (translated) ":tr:${trSeq.get()}" else if (rawMatch) ":raw" else ":body"
            val copied = mark == copiedId
            h.copy.text = if (copied) "已复制" else "复制"
            h.copy.contentDescription = if (translated) "复制译文" else if (rawMatch) "复制原话" else "复制记录"
            h.copy.actionIcon(if (copied) R.drawable.ic_check else R.drawable.ic_copy, copied)
            h.copy.setOnClickListener {
                if (copyText(visible)) {
                    h.copy.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                    copiedId = mark
                    notifyEntryChanged(e.id)
                    main.postDelayed({
                        if (copiedId == mark) copiedId = ""
                        notifyEntryChanged(e.id)
                    }, 1200L)
                }
            }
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

/** 每行从星期一到星期日，空位不可被点击。 */
internal fun calendarWeeks(month: YearMonth): List<List<LocalDate?>> {
    val offset = month.atDay(1).dayOfWeek.value - 1
    val days = month.lengthOfMonth()
    return List((offset + days + 6) / 7) { week ->
        List(7) { col ->
            val number = week * 7 + col - offset + 1
            if (number in 1..days) month.atDay(number) else null
        }
    }
}
