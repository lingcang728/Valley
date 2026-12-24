package local.valley.voice

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.AbsListView
import android.widget.BaseAdapter
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicLong

/**
 * 历史页（手机默认首屏）：
 * - 搜索、来源筛选（全部 / 电脑 / 手机）、按日分组、往下滑自动续载（ListView 复用，900+ 条顺滑无卡顿）
 * - 点一下卡片即复制，展开看识别原话、词典稿和耗时；删除前提示「会从所有设备删除这条记录？」
 * - 停在历史页且应用在前台时每 15 秒触发一次云同步，离开即停
 */
class HistoryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    private val reqSeq = AtomicLong(0)
    private var scope = "all"
    private var query = ""
    private var total = 0
    private var loading = false
    private var expandedId = ""
    private var copiedId = ""
    private var active = false
    private var resumed = false

    private val entries = ArrayList<Entry>()
    private val rows = ArrayList<Row>()

    private lateinit var setupBox: LinearLayout
    private lateinit var countTag: TextView
    private lateinit var listView: ListView
    private lateinit var footerLabel: TextView
    private val adapter = HistoryAdapter()

    private val searchDebouncer = Runnable { loadFirstPage() }
    private val periodicSync = object : Runnable {
        override fun run() {
            if (!active || !resumed) return
            SyncManager.triggerNow(activity)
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
        data class DayHeader(val label: String, val count: Int) : Row()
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
                    marginStart = activity.px(10)
                }
            }
            addView(countTag)
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            val seg = Segment(activity, listOf("全部", "电脑", "手机"), 0, compact = true) { idx ->
                scope = when (idx) {
                    1 -> "valley"
                    2 -> "phone"
                    else -> "all"
                }
                loadFirstPage()
            }
            addView(seg)
        }
        topBar.addView(titleRow)

        setupBox = UiKit.column(activity)
        topBar.addView(setupBox)

        val search = UiKit.searchBox(activity, "搜索历史文字") { text ->
            query = text.trim()
            main.removeCallbacks(searchDebouncer)
            main.postDelayed(searchDebouncer, 160L)
        }
        topBar.addView(search, UiKit.wide(activity, top = 10))
        container.addView(topBar)

        footerLabel = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply {
            gravity = Gravity.CENTER
            setPadding(activity.px(16), activity.px(18), activity.px(16), activity.px(28))
        }

        listView = ListView(activity).apply {
            divider = null
            dividerHeight = 0
            selector = ColorDrawable(Color.TRANSPARENT)
            clipToPadding = false
            setPadding(activity.px(16), activity.px(4), activity.px(16), activity.px(8))
            addFooterView(footerLabel, null, false)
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
        container.addView(listView, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return container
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

    fun loadFirstPage() {
        val seq = reqSeq.incrementAndGet()
        loading = true
        val sc = scope
        val q = query
        footerLabel.text = "正在加载…"
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.listHistory(sc, q, 0, BATCH_SIZE) }.getOrDefault("{}")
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
        val offset = entries.size
        footerLabel.text = "正在加载更多…"
        io.execute {
            val raw = runCatching { Core.listHistory(sc, q, offset, BATCH_SIZE) }.getOrDefault("{}")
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
        for ((_, list) in grouped) {
            rows.add(Row.DayHeader(formatDayHeader(list.first().started), list.size))
            for (e in list) rows.add(Row.Item(e))
        }
        countTag.text = "${UiKit.formatCount(total.toLong())} 条"
        footerLabel.text = when {
            entries.isEmpty() && query.isNotEmpty() -> "没有匹配的记录"
            entries.isEmpty() -> "还没有山谷听写记录"
            entries.size < total -> "已显示 ${entries.size} / $total 条，继续下滑加载"
            else -> "已显示全部 $total 条"
        }
        adapter.notifyDataSetChanged()
    }

    private fun formatDayHeader(ms: Long): String {
        val now = Calendar.getInstance()
        val cal = Calendar.getInstance().apply { timeInMillis = ms }
        val sameYear = now.get(Calendar.YEAR) == cal.get(Calendar.YEAR)
        val base = SimpleDateFormat(if (sameYear) "M月d日" else "yyyy年M月d日", Locale.CHINA).format(Date(ms))
        val dayDiff = daysBetween(cal, now)
        return when (dayDiff) {
            0 -> "今天 · $base"
            1 -> "昨天 · $base"
            else -> base
        }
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

    private fun copyEntry(e: Entry) {
        if (e.body.isEmpty()) return
        activity.getSystemService(ClipboardManager::class.java)
            .setPrimaryClip(ClipData.newPlainText("山谷", e.body))
        copiedId = e.id
        adapter.notifyDataSetChanged()
        main.postDelayed({
            if (copiedId == e.id) {
                copiedId = ""
                adapter.notifyDataSetChanged()
            }
        }, 1200L)
    }

    private fun confirmDelete(e: Entry) {
        AlertDialog.Builder(activity)
            .setMessage("会从所有设备删除这条记录？")
            .setPositiveButton("删除") { _, _ ->
                io.execute {
                    Core.deleteHistory(e.id)
                    store.bumpHistory()
                    SyncManager.triggerAfter(activity, 2000L)
                }
            }
            .setNegativeButton("取消", null)
            .show()
    }

    private class EntryHolder(
        val card: LinearLayout,
        val timeView: TextView,
        val srcTag: TextView,
        val kindView: TextView,
        val speedTag: TextView,
        val copyBtn: TextView,
        val expandBtn: TextView,
        val bodyView: TextView,
        val detailBox: LinearLayout,
        val rawLabel: TextView,
        val rawView: TextView,
        val draftLabel: TextView,
        val draftView: TextView,
        val metaView: TextView,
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
            }
            box.findViewWithTag<TextView>("lbl").text = h.label
            box.findViewWithTag<TextView>("cnt").text = "${h.count} 条"
            return box
        }

        private fun bindEntry(e: Entry, convertView: View?): View {
            val wrap: LinearLayout
            val h: EntryHolder
            if (convertView != null && convertView.tag is EntryHolder) {
                wrap = convertView as LinearLayout
                h = convertView.tag as EntryHolder
            } else {
                wrap = UiKit.column(activity).apply {
                    setPadding(0, 0, 0, activity.px(8))
                }
                val card = UiKit.card(activity, radiusDp = 16).apply {
                    background = UiKit.ripple(activity, R.color.card, radiusDp = 16)
                    setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                }
                val topRow = UiKit.row(activity)
                val leftMeta = UiKit.row(activity).apply {
                    gravity = Gravity.CENTER_VERTICAL
                }
                val timeView = UiKit.label(activity, "", UiKit.FS_META, R.color.muted).apply {
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                val srcTag = UiKit.tag(activity, "")
                val kindView = UiKit.label(activity, "", UiKit.FS_META, R.color.faint).apply {
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                val speedTag = UiKit.tag(activity, "")
                val copyBtn = UiKit.label(activity, "复制", UiKit.FS_META, R.color.accent_ink_soft, bold = true).apply {
                    maxLines = 1
                    setPadding(activity.px(8), activity.px(4), activity.px(8), activity.px(4))
                }
                val expandBtn = UiKit.label(activity, "展开", UiKit.FS_META, R.color.muted, bold = true).apply {
                    maxLines = 1
                    setPadding(activity.px(6), activity.px(4), activity.px(2), activity.px(4))
                }
                leftMeta.addView(srcTag)
                leftMeta.addView(timeView, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                leftMeta.addView(speedTag, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                leftMeta.addView(kindView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = activity.px(6) })
                topRow.addView(leftMeta, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(4) })
                topRow.addView(copyBtn)
                topRow.addView(expandBtn)
                card.addView(topRow)

                val bodyView = UiKit.label(activity, "", UiKit.FS_BODY, R.color.ink).apply {
                    setLineSpacing(0f, 1.25f)
                    setPadding(0, activity.px(8), 0, 0)
                }
                card.addView(bodyView)

                val detailBox = UiKit.column(activity).apply {
                    setPadding(0, activity.px(10), 0, 0)
                }
                detailBox.addView(UiKit.line(activity, startDp = 0))
                val rawLabel = UiKit.label(activity, "识别原话", UiKit.FS_META, R.color.muted, bold = true).apply {
                    setPadding(0, activity.px(8), 0, activity.px(2))
                }
                val rawView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply {
                    setLineSpacing(0f, 1.2f)
                }
                val draftLabel = UiKit.label(activity, "词典纠错后", UiKit.FS_META, R.color.muted, bold = true).apply {
                    setPadding(0, activity.px(8), 0, activity.px(2))
                }
                val draftView = UiKit.label(activity, "", UiKit.FS_HINT, R.color.ink).apply {
                    setLineSpacing(0f, 1.2f)
                }
                val metaView = UiKit.label(activity, "", UiKit.FS_META, R.color.faint).apply {
                    setPadding(0, activity.px(8), 0, 0)
                }
                val bottomRow = UiKit.row(activity).apply {
                    setPadding(0, activity.px(10), 0, 0)
                    gravity = Gravity.END
                }
                val deleteBtn = UiKit.pill(activity, "删除", danger = true) {}
                bottomRow.addView(deleteBtn)
                detailBox.addView(rawLabel)
                detailBox.addView(rawView)
                detailBox.addView(draftLabel)
                detailBox.addView(draftView)
                detailBox.addView(metaView)
                detailBox.addView(bottomRow)
                card.addView(detailBox)
                wrap.addView(card)

                h = EntryHolder(
                    card, timeView, srcTag, kindView, speedTag, copyBtn, expandBtn, bodyView,
                    detailBox, rawLabel, rawView, draftLabel, draftView, metaView, deleteBtn,
                )
                wrap.tag = h
            }

            val expanded = expandedId == e.id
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

            h.copyBtn.text = if (copiedId == e.id) "已复制" else "复制"
            h.expandBtn.text = if (expanded) "收起" else "展开"

            h.bodyView.text = e.body.ifEmpty { "（无文字）" }
            h.bodyView.maxLines = if (expanded) Int.MAX_VALUE else 4
            h.bodyView.ellipsize = if (expanded) null else TextUtils.TruncateAt.END

            h.card.setOnClickListener { copyEntry(e) }
            h.copyBtn.setOnClickListener { copyEntry(e) }
            h.expandBtn.setOnClickListener {
                expandedId = if (expanded) "" else e.id
                notifyDataSetChanged()
            }
            h.card.setOnLongClickListener {
                confirmDelete(e)
                true
            }

            if (expanded) {
                h.detailBox.visibility = View.VISIBLE
                val showRaw = e.raw.isNotBlank() && stripPunct(e.raw) != stripPunct(e.body)
                h.rawLabel.visibility = if (showRaw) View.VISIBLE else View.GONE
                h.rawView.visibility = if (showRaw) View.VISIBLE else View.GONE
                h.rawView.text = e.raw

                val showDraft = e.draft.isNotBlank() && stripPunct(e.draft) != stripPunct(e.raw) && stripPunct(e.draft) != stripPunct(e.body)
                h.draftLabel.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.visibility = if (showDraft) View.VISIBLE else View.GONE
                h.draftView.text = e.draft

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
                h.deleteBtn.setOnClickListener { confirmDelete(e) }
            } else {
                h.detailBox.visibility = View.GONE
            }
            return wrap
        }
    }

    private fun stripPunct(s: String) = s.replace(Regex("[\\s，。！？、；：,.!?;:\"'“”‘’（）()【】\\[\\]—…·-]+"), "")

    private companion object {
        const val BATCH_SIZE = 24
    }
}
