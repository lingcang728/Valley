package local.valley.voice

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.drawable.GradientDrawable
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
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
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
 * 历史页（原生安卓 M3 重构）：
 * - 顶行按来源切换，搜索栏下方集中放置时间筛选和日历；每天一组，正文与复制键同排。
 * - 全面迁移至 `RecyclerView` + 后台预解析 `UiEntry`（滚动期零 JSON 解析 / 零 SimpleDateFormat 分配）+ 局部刷新；
 * - 右上角复制，点正文展开原话、耗时、翻译、收词与删除。
 */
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

    /** 在 io 线程一次性预解析完所有时间与 meta 字段，彻底避免主线程滚动期间创建 JSONObject / SimpleDateFormat。 */
    private data class UiEntry(
        val id: String,
        val source: String,
        val kind: String,
        val started: Long,
        val dayKey: String,
        val clockStr: String,
        val durStr: String,
        val totalSecStr: String,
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

    fun canHandleBack(): Boolean = searchBar.hasQuery() || expandedId.isNotEmpty()

    fun consumeBack(): Boolean {
        if (searchBar.hasQuery()) {
            searchBar.clear()
            return true
        }
        if (expandedId.isNotEmpty()) {
            val prev = expandedId
            expandedId = ""
            notifyEntryChanged(prev)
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
        val activeIdx = if (pinnedDay.isNotEmpty() || query.isNotEmpty()) -1 else rangeIdx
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

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, openSettings)
    }

    private fun clearTranslation() {
        val prevId = activeTranslation?.entryId.orEmpty()
        trSeq.incrementAndGet()
        activeTranslation = null
        if (prevId.isNotEmpty()) notifyEntryChanged(prevId)
    }

    private fun currentTimeBounds(): Pair<Long, Long> {
        if (pinnedDay.isNotEmpty()) return dayBoundsMs(pinnedDay)
        if (query.isNotEmpty()) return 0L to 0L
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
                filterBanner.addView(UiKit.textAction(activity, "回到今天", R.color.accent_ink_soft) {
                    pinnedDay = ""
                    rangeIdx = 0
                    clearTranslation()
                    renderFilterBanner()
                    loadFirstPage()
                })
            }
            query.isNotEmpty() -> {
                filterBanner.visibility = View.VISIBLE
                filterBanner.addView(UiKit.label(activity, "正在全部日期中搜索", UiKit.FS_META, R.color.muted))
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
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching {
                Core.listHistoryFiltered(sc, q, startMs, endMs, 0, BATCH_SIZE)
            }.getOrDefault("{}")
            val countsRaw = runCatching { Core.listHistoryDates(sc, q) }.getOrDefault("[]")
            val parsed = parsePage(raw)
            val counts = parseDayCounts(countsRaw)
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                loading = false
                entries.clear()
                entries.addAll(parsed.first)
                total = parsed.second
                dayCounts = counts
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
                    kind = o.optString("kind"),
                    started = started,
                    dayKey = dayKeyFmt.format(dObj),
                    clockStr = clockFmt.format(dObj),
                    durStr = "${ms / 60_000}:${String.format(Locale.US, "%02d", (ms / 1000) % 60)}",
                    totalSecStr = totalSecStr,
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
        var viewMonth = cal.get(Calendar.MONTH) + 1

        fun draw() {
            host.removeAllViews()
            val ymKey = String.format(Locale.US, "%04d-%02d", viewYear, viewMonth)
            val nav = UiKit.row(activity).apply {
                setPadding(0, 0, 0, activity.px(10))
                addView(UiKit.iconButton(activity, "上月", R.drawable.ic_chevron_left) {
                    viewMonth--
                    if (viewMonth < 1) { viewMonth = 12; viewYear-- }
                    draw()
                })
                addView(
                    UiKit.numLabel(activity, "${viewYear} 年 ${viewMonth} 月", UiKit.FS_LABEL, R.color.ink, weight = 600).apply {
                        gravity = Gravity.CENTER
                    },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                )
                addView(UiKit.iconButton(activity, "下月", R.drawable.ic_chevron_right) {
                    viewMonth++
                    if (viewMonth > 12) { viewMonth = 1; viewYear++ }
                    draw()
                })
            }
            host.addView(nav)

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
            val startCol = (firstCal.get(Calendar.DAY_OF_WEEK) + 5) % 7
            val todayKey = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())

            var dayNum = 1
            for (rowIdx in 0 until 6) {
                if (dayNum > daysInMonth) break
                val row = UiKit.row(activity).apply { setPadding(0, activity.px(2), 0, activity.px(2)) }
                for (col in 0 until 7) {
                    val cellIdx = rowIdx * 7 + col
                    if (cellIdx < startCol || dayNum > daysInMonth) {
                        row.addView(View(activity), LinearLayout.LayoutParams(0, activity.px(42), 1f))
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
                                selected -> UiKit.shape(activity, R.color.accent_soft, 12, stroke = true)
                                cnt > 0 -> UiKit.shape(activity, R.color.accent_soft, 12, stroke = false)
                                else -> null
                            }
                            addView(
                                UiKit.numLabel(
                                    activity,
                                    "$d",
                                    UiKit.FS_HINT,
                                    when {
                                        selected -> R.color.accent_ink_soft
                                        cnt > 0 -> R.color.accent_ink_soft
                                        isToday -> R.color.ink
                                        else -> R.color.faint
                                    },
                                    weight = if (cnt > 0 || isToday || selected) 600 else 400,
                                ).apply { gravity = Gravity.CENTER },
                            )
                            if (cnt > 0) {
                                addView(
                                    UiKit.numLabel(
                                        activity,
                                        "$cnt",
                                        10f,
                                        if (selected) R.color.accent_ink_soft else R.color.muted,
                                        weight = 400,
                                    ).apply { gravity = Gravity.CENTER },
                                )
                                setOnClickListener {
                                    pinnedDay = key
                                    clearTranslation()
                                    sheet.dismiss()
                                    loadFirstPage()
                                }
                            }
                        }
                        row.addView(cell, LinearLayout.LayoutParams(0, activity.px(42), 1f).apply {
                            marginStart = activity.px(2)
                            marginEnd = activity.px(2)
                        })
                    }
                }
                host.addView(row)
            }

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
                    addView(UiKit.pill(activity, "全部日期") {
                        pinnedDay = ""
                        rangeIdx = 4
                        clearTranslation()
                        sheet.dismiss()
                        loadFirstPage()
                    })
                    addView(
                        UiKit.pill(activity, "回到今天", primary = true) {
                            pinnedDay = ""
                            rangeIdx = 0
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

    private fun toggleTranslation(e: UiEntry) {
        val cur = activeTranslation
        if (cur != null && cur.entryId == e.id) {
            clearTranslation()
            return
        }
        requestTranslation(e, langByCode(store.translateLang))
    }

    private fun requestTranslation(e: UiEntry, lang: Lang) {
        val sourceText = e.body.trim()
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
            reqId = myReq,
        )
        if (prevId.isNotEmpty() && prevId != e.id) notifyEntryChanged(prevId)
        notifyEntryChanged(e.id)

        translateIo.execute {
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
                if (myReq != trSeq.get() || now == null || now.entryId != e.id || now.bodyHash != bodyHash || now.langCode != lang.code) {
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
            body.addView(UiKit.searchBox(activity, "搜索语言（如 日语 / English）") { render(it) }.view, UiKit.wide(activity, bottom = 10))
            body.addView(listBox)
            render("")
        }.show()
    }

    // ------------------------------------------------------------------ 收词 BottomSheet

    private fun openCollectWordSheet(e: UiEntry) {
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
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), activity.px(10), activity.px(14), activity.px(10))
                isSingleLine = true
            }
            val wrongInput = EditText(activity).apply {
                hint = "容易听成的写法（可选）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), activity.px(10), activity.px(14), activity.px(10))
                isSingleLine = true
            }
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
        val prev = when (kind) {
            0 -> copiedId.also { copiedId = markId }
            1 -> copiedRawId.also { copiedRawId = markId }
            else -> copiedTrId.also { copiedTrId = markId }
        }
        if (prev.isNotEmpty() && prev != markId) notifyEntryChanged(prev)
        notifyEntryChanged(markId)
        main.postDelayed({
            when (kind) {
                0 -> if (copiedId == markId) { copiedId = ""; notifyEntryChanged(markId) }
                1 -> if (copiedRawId == markId) { copiedRawId = ""; notifyEntryChanged(markId) }
                else -> if (copiedTrId == markId) { copiedTrId = ""; notifyEntryChanged(markId) }
            }
        }, 1200L)
    }

    private fun confirmDelete(e: UiEntry) {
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
        val separator: View,
        val metaRow: LinearLayout,
        val clockView: TextView,
        val sourceView: TextView,
        val durationView: TextView,
        val copyBtn: ImageView,
        val bodyView: TextView,
        val trBox: LinearLayout,
        val trLangBtn: TextView,
        val trCloseBtn: TextView,
        val trContentView: TextView,
        val trActionRow: LinearLayout,
        val trCopyBtn: TextView,
        val trRetryBtn: TextView,
        val detailBox: LinearLayout,
        val rawHeaderRow: LinearLayout,
        val rawCopyBtn: ImageView,
        val rawView: TextView,
        val draftLabel: TextView,
        val draftView: TextView,
        val metaView: UiKit.ChipFlowLayout,
        val detailActionRow: LinearLayout,
        val translateBtn: TextView,
        val collectBtn: TextView,
        val deleteBtn: TextView,
    ) : RecyclerView.ViewHolder(card) {
        var shapeKey = -1
    }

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
            val card = UiKit.column(activity).apply {
                layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                setPadding(activity.px(16), 0, activity.px(6), 0)
            }
            val separator = UiKit.line(activity, startDp = 0, endDp = 10)
            card.addView(separator)

            // 复制键始终对齐首行，正文换行不改变命中区域。首行本身承担上下留白。
            val bodyView = UiKit.label(activity, "", UiKit.FS_LABEL, R.color.ink).apply {
                includeFontPadding = false
                minHeight = activity.px(48)
                gravity = Gravity.CENTER_VERTICAL
                setLineSpacing(activity.px(5).toFloat(), 1f)
                setPadding(0, activity.px(13), 0, activity.px(13))
            }
            val copyBtn = UiKit.iconButton(
                activity, "复制记录", R.drawable.ic_copy, sizeDp = 48, iconSizeDp = 18,
            ) {}
            val summary = UiKit.row(activity).apply {
                gravity = Gravity.TOP
                isBaselineAligned = false
                setPadding(0, activity.px(4), 0, activity.px(4))
                addView(bodyView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(copyBtn, LinearLayout.LayoutParams(activity.px(48), activity.px(48)).apply {
                    marginStart = activity.px(4)
                })
            }
            card.addView(summary, UiKit.wide(activity))

            val clockView = UiKit.numLabel(activity, "", UiKit.FS_META, R.color.muted)
            val sourceView = UiKit.tag(activity, "", R.color.accent_soft, R.color.accent_ink_soft)
            val durationView = UiKit.numLabel(activity, "", UiKit.FS_META, R.color.muted, weight = 400)
            val metaRow = UiKit.row(activity).apply {
                addView(clockView)
                addView(sourceView, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) })
                addView(durationView, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) })
            }
            card.addView(metaRow, UiKit.wide(activity))

            val trBox = UiKit.well(activity, radiusDp = AlightGlass.INSET_RADIUS_DP).apply {
                setPadding(activity.px(12), activity.px(10), activity.px(12), activity.px(10))
                visibility = View.GONE
            }
            val trLangBtn = UiKit.textAction(activity, "英语", R.color.accent_ink_soft).apply {
                setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0, R.drawable.ic_chevron_down, 0)
                compoundDrawableTintList = activity.getColorStateList(R.color.accent_ink_soft)
                compoundDrawablePadding = activity.px(4)
            }
            val trCloseBtn = UiKit.textAction(activity, "收起", R.color.muted)
            val trHead = UiKit.row(activity).apply {
                addView(trLangBtn)
                addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                addView(trCloseBtn)
            }
            trBox.addView(trHead)
            val trContentView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.ink).apply {
                setLineSpacing(0f, 1.42f)
                setPadding(0, activity.px(6), 0, 0)
            }
            trBox.addView(trContentView)
            val trActionRow = UiKit.row(activity).apply { setPadding(0, activity.px(8), 0, 0) }
            val trCopyBtn = UiKit.pill(activity, "复制译文", heightDp = 34) {}
            val trRetryBtn = UiKit.pill(activity, "重试", primary = true, heightDp = 34) {}
            trActionRow.addView(trCopyBtn)
            trActionRow.addView(trRetryBtn, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                marginStart = activity.px(8)
            })
            trBox.addView(trActionRow)
            card.addView(trBox, UiKit.wide(activity, top = 10).apply { marginEnd = activity.px(10) })

            val detailBox = UiKit.column(activity).apply {
                setPadding(0, activity.px(10), 0, 0)
                visibility = View.GONE
            }
            detailBox.addView(UiKit.line(activity, startDp = 0))
            val rawHeaderRow = UiKit.row(activity).apply { setPadding(0, activity.px(8), 0, activity.px(2)) }
            rawHeaderRow.addView(
                UiKit.label(activity, "识别原话", UiKit.FS_META, R.color.muted, bold = true),
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
            )
            val rawCopyBtn = UiKit.iconButton(
                activity, "复制原话", R.drawable.ic_copy, sizeDp = 36, iconSizeDp = 16,
            ) {}
            rawHeaderRow.addView(rawCopyBtn)
            val rawView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply { setLineSpacing(0f, 1.38f) }
            val draftLabel = UiKit.label(activity, "词典纠错后", UiKit.FS_META, R.color.muted, bold = true).apply {
                setPadding(0, activity.px(8), 0, activity.px(2))
            }
            val draftView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply { setLineSpacing(0f, 1.38f) }
            val metaView = UiKit.ChipFlowLayout(activity, hGapDp = 6, vGapDp = 6).apply {
                setPadding(0, activity.px(12), 0, 0)
            }

            fun actionIcon(button: TextView, iconRes: Int, colorRes: Int) = button.apply {
                setCompoundDrawablesRelativeWithIntrinsicBounds(iconRes, 0, 0, 0)
                compoundDrawableTintList = activity.getColorStateList(colorRes)
                compoundDrawablePadding = activity.px(6)
            }
            val detailActionRow = UiKit.row(activity).apply { setPadding(0, activity.px(12), 0, 0) }
            val translateBtn = actionIcon(UiKit.pill(activity, "翻译", heightDp = 34) {}, R.drawable.ic_translate, R.color.ink)
            val collectBtn = actionIcon(UiKit.pill(activity, "收词", heightDp = 34) {}, R.drawable.ic_bookmark_add, R.color.ink)
            val deleteBtn = actionIcon(UiKit.pill(activity, "删除", danger = true, heightDp = 34) {}, R.drawable.ic_trash, R.color.danger)
            detailActionRow.addView(translateBtn)
            detailActionRow.addView(collectBtn, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                marginStart = activity.px(8)
            })
            detailActionRow.addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            detailActionRow.addView(deleteBtn)

            detailBox.addView(rawHeaderRow)
            detailBox.addView(rawView)
            detailBox.addView(draftLabel)
            detailBox.addView(draftView)
            detailBox.addView(metaView)
            detailBox.addView(detailActionRow)
            card.addView(detailBox, UiKit.wide(activity, bottom = 14).apply { marginEnd = activity.px(10) })

            return EntryVH(
                card, separator, metaRow, clockView, sourceView, durationView, copyBtn, bodyView,
                trBox, trLangBtn, trCloseBtn, trContentView, trActionRow, trCopyBtn, trRetryBtn,
                detailBox, rawHeaderRow, rawCopyBtn, rawView, draftLabel, draftView, metaView,
                detailActionRow, translateBtn, collectBtn, deleteBtn,
            )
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
                is Row.Item -> {
                    val h = holder as EntryVH
                    val first = rows.getOrNull(position - 1) !is Row.Item
                    val last = rows.getOrNull(position + 1) !is Row.Item
                    val shape = (if (first) 1 else 0) or (if (last) 2 else 0)
                    if (h.shapeKey != shape) {
                        h.shapeKey = shape
                        h.card.background = AlightGlass.groupedRowRipple(activity, first, last)
                        h.separator.visibility = if (first) View.GONE else View.VISIBLE
                    }
                    bindEntry(h, row.entry)
                }
            }
        }

        private fun bindEntry(h: EntryVH, e: UiEntry) {
            val expanded = expandedId == e.id
            val rawMatch = query.isNotEmpty() && !e.body.lowercase().contains(query.lowercase())
            val tr = activeTranslation?.takeIf { it.entryId == e.id }
            val copied = copiedId == e.id
            val rawCopied = copiedRawId == e.id

            h.metaRow.visibility = if (expanded) View.VISIBLE else View.GONE
            h.clockView.text = e.clockStr
            h.sourceView.text = if (e.source == "phone") "手机" else "电脑"
            h.durationView.text = e.durStr
            h.copyBtn.setImageResource(if (copied) R.drawable.ic_check else R.drawable.ic_copy)
            h.copyBtn.imageTintList = activity.getColorStateList(if (copied) R.color.accent_ink_soft else R.color.muted)
            h.copyBtn.contentDescription = if (copied) "已复制" else "复制记录"
            h.translateBtn.text = if (tr != null) "收起译文" else "翻译"

            h.bodyView.text = if (e.body.isEmpty()) "（无文字）" else UiKit.highlight(activity, e.body, query)
            h.bodyView.maxLines = if (expanded) Int.MAX_VALUE else 4
            h.bodyView.ellipsize = if (expanded) null else TextUtils.TruncateAt.END

            h.translateBtn.setOnClickListener { toggleTranslation(e) }
            h.copyBtn.setOnClickListener {
                h.copyBtn.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                copyText(e.body, e.id, 0)
            }
            h.card.setOnClickListener {
                val prev = expandedId
                expandedId = if (expanded) "" else e.id
                if (prev.isNotEmpty() && prev != e.id) notifyEntryChanged(prev)
                notifyEntryChanged(e.id)
                onBackStateChanged()
                if (expandedId.isNotEmpty()) recycler.postDelayed({ revealEntry(expandedId) }, 80L)
            }
            h.card.setOnLongClickListener {
                confirmDelete(e)
                true
            }

            if (expanded && tr != null) {
                h.trBox.visibility = View.VISIBLE
                val lang = langByCode(tr.langCode)
                h.trLangBtn.text = lang.zh
                h.trLangBtn.setOnClickListener { openLanguagePicker(e, tr.langCode) }
                h.trCloseBtn.setOnClickListener { clearTranslation() }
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

            if (expanded || (rawMatch && e.showRawDiff)) {
                h.detailBox.visibility = View.VISIBLE
                h.rawHeaderRow.visibility = if (e.showRawDiff) View.VISIBLE else View.GONE
                h.rawView.visibility = if (e.showRawDiff) View.VISIBLE else View.GONE
                h.rawView.text = UiKit.highlight(activity, e.raw, query)
                h.rawCopyBtn.setImageResource(if (rawCopied) R.drawable.ic_check else R.drawable.ic_copy)
                h.rawCopyBtn.imageTintList = activity.getColorStateList(if (rawCopied) R.color.accent_ink_soft else R.color.muted)
                h.rawCopyBtn.setOnClickListener { copyText(e.raw, e.id, 1) }

                val showDraft = expanded && e.showDraftDiff
                h.draftLabel.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.text = UiKit.highlight(activity, e.draft, query)

                h.metaView.removeAllViews()
                e.metaTags.forEach { tag -> h.metaView.addView(UiKit.tag(activity, tag)) }
                h.metaView.visibility = if (expanded && e.metaTags.isNotEmpty()) View.VISIBLE else View.GONE
                h.detailActionRow.visibility = if (expanded) View.VISIBLE else View.GONE
                h.collectBtn.setOnClickListener { openCollectWordSheet(e) }
                h.deleteBtn.setOnClickListener { confirmDelete(e) }
            } else {
                h.detailBox.visibility = View.GONE
            }
        }
    }

    /** 展开后若操作栏被底部悬浮毛玻璃底栏遮住，自动向上托出。 */
    private fun revealEntry(entryId: String) {
        val idx = rows.indexOfFirst { it is Row.Item && it.entry.id == entryId }
        if (idx < 0) return
        val vh = recycler.findViewHolderForAdapterPosition(idx) ?: return
        val visibleBottom = recycler.height - recycler.paddingBottom
        val bottom = vh.itemView.bottom
        if (bottom > visibleBottom) {
            recycler.smoothScrollBy(0, bottom - visibleBottom + activity.px(12))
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
