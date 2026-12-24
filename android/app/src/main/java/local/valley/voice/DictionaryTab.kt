package local.valley.voice

import android.app.Activity
import android.app.AlertDialog
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicLong

/**
 * 词典页：直接读写跨端统一的 `words.json`（免重启热更新并自动触发云同步）：
 * - 顶栏「待确认」（待确认建议 + review 词条，有待办时显示）
 * - 三分栏：我的词库 / 语境提示组 / 已忽略
 * - 支持搜索、添加、编辑改名、增删别名、启用/忽略、真正删除
 */
class DictionaryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
) {
    private val reqSeq = AtomicLong(0)
    private var subTab = 0 // 0=我的词库, 1=语境提示组, 2=已忽略
    private var query = ""
    private var pendingExpanded = true

    private data class WordItem(
        val id: String,
        val canonical: String,
        val aliases: List<String>,
        val state: String,
    )

    private data class ContextItem(
        val id: String,
        val triggers: List<String>,
        val terms: List<String>,
    )

    private data class SuggestionItem(
        val wrong: String,
        val right: String,
        val count: Int,
        val app: String,
    )

    private var allWords: List<WordItem> = emptyList()
    private var allContexts: List<ContextItem> = emptyList()
    private var allSuggestions: List<SuggestionItem> = emptyList()

    private var filteredWords: List<WordItem> = emptyList()
    private var filteredContexts: List<ContextItem> = emptyList()

    private lateinit var setupBox: LinearLayout
    private lateinit var countTag: TextView
    private lateinit var pendingBox: LinearLayout
    private lateinit var emptyLabel: TextView
    private lateinit var listView: ListView
    private val adapter = DictAdapter()

    val root: View = buildView()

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
            addView(UiKit.label(activity, "词典", UiKit.FS_DISPLAY, R.color.ink, bold = true))
            countTag = UiKit.tag(activity, "0 词").apply {
                layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
                    marginStart = activity.px(10)
                }
            }
            addView(countTag)
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addView(UiKit.pill(activity, "+ 添加", primary = true) {
                if (subTab == 1) openContextDialog(null) else openWordDialog(null)
            })
        }
        topBar.addView(titleRow)

        setupBox = UiKit.column(activity)
        topBar.addView(setupBox)

        val seg = Segment(activity, listOf("我的词库", "语境提示组", "已忽略"), 0, compact = true) { idx ->
            subTab = idx
            applyFilter()
        }
        topBar.addView(seg, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = activity.px(10) })

        val search = UiKit.searchBox(activity, "搜索词条、别名或语境词") { text ->
            query = text.trim().lowercase()
            applyFilter()
        }
        topBar.addView(search, UiKit.wide(activity, top = 8))

        pendingBox = UiKit.column(activity)
        topBar.addView(pendingBox)
        container.addView(topBar)

        emptyLabel = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply {
            gravity = Gravity.CENTER
            setPadding(activity.px(16), activity.px(28), activity.px(16), activity.px(28))
            visibility = View.GONE
        }
        container.addView(emptyLabel)

        listView = ListView(activity).apply {
            divider = null
            dividerHeight = 0
            selector = ColorDrawable(Color.TRANSPARENT)
            clipToPadding = false
            setPadding(activity.px(16), activity.px(4), activity.px(16), activity.px(20))
            adapter = this@DictionaryTab.adapter
        }
        container.addView(listView, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return container
    }

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
    }

    fun refreshData() {
        val seq = reqSeq.incrementAndGet()
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.getWords() }.getOrDefault("{}")
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                parseWords(raw)
                renderPending()
                applyFilter()
            }
        }
    }

    private fun parseWords(raw: String) {
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return
        val wArr = obj.optJSONArray("words") ?: JSONArray()
        val words = ArrayList<WordItem>()
        for (i in 0 until wArr.length()) {
            val w = wArr.getJSONObject(i)
            if (w.optBoolean("deleted", false)) continue
            val aliasesArr = w.optJSONArray("aliases") ?: JSONArray()
            val aliases = List(aliasesArr.length()) { aliasesArr.optString(it) }.filter { it.isNotBlank() }
            words.add(
                WordItem(
                    id = w.optString("id"),
                    canonical = w.optString("canonical"),
                    aliases = aliases,
                    state = w.optString("state", "active"),
                ),
            )
        }
        allWords = words.sortedBy { it.canonical.lowercase() }

        val cArr = obj.optJSONArray("contexts") ?: JSONArray()
        val contexts = ArrayList<ContextItem>()
        for (i in 0 until cArr.length()) {
            val c = cArr.getJSONObject(i)
            if (c.optBoolean("deleted", false)) continue
            val tArr = c.optJSONArray("triggers") ?: JSONArray()
            val mArr = c.optJSONArray("terms") ?: JSONArray()
            contexts.add(
                ContextItem(
                    id = c.optString("id"),
                    triggers = List(tArr.length()) { tArr.optString(it) }.filter { it.isNotBlank() },
                    terms = List(mArr.length()) { mArr.optString(it) }.filter { it.isNotBlank() },
                ),
            )
        }
        allContexts = contexts

        val sArr = obj.optJSONArray("suggestions") ?: JSONArray()
        val suggestions = ArrayList<SuggestionItem>()
        for (i in 0 until sArr.length()) {
            val s = sArr.getJSONObject(i)
            if (s.optBoolean("deleted", false)) continue
            suggestions.add(
                SuggestionItem(
                    wrong = s.optString("wrong"),
                    right = s.optString("right"),
                    count = s.optInt("count", 1),
                    app = s.optString("app"),
                ),
            )
        }
        allSuggestions = suggestions
    }

    private fun renderPending() {
        pendingBox.removeAllViews()
        val reviewWords = allWords.filter { it.state == "review" }
        val totalPending = allSuggestions.size + reviewWords.size
        if (totalPending == 0) {
            pendingBox.visibility = View.GONE
            return
        }
        pendingBox.visibility = View.VISIBLE
        val box = UiKit.card(activity, radiusDp = 16)
        val header = UiKit.row(activity).apply {
            setPadding(activity.px(14), activity.px(10), activity.px(14), activity.px(10))
            addView(UiKit.tag(activity, "待确认 $totalPending", R.color.amber_soft, R.color.amber_ink))
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addView(UiKit.label(activity, if (pendingExpanded) "收起" else "展开", UiKit.FS_META, R.color.muted, bold = true))
            setOnClickListener {
                pendingExpanded = !pendingExpanded
                renderPending()
            }
        }
        box.addView(header)
        if (pendingExpanded) {
            val shownSug = allSuggestions.take(6)
            val shownRev = reviewWords.take(6)
            shownSug.forEach { s ->
                box.addView(UiKit.line(activity))
                val row = UiKit.row(activity).apply {
                    setPadding(activity.px(14), activity.px(8), activity.px(10), activity.px(8))
                    val textCol = UiKit.column(activity).apply {
                        addView(UiKit.label(activity, "${s.wrong} → ${s.right}", UiKit.FS_BODY, R.color.ink, bold = true))
                        if (s.count > 1 || s.app.isNotEmpty()) {
                            addView(UiKit.label(activity, listOfNotNull(if (s.count > 1) "${s.count} 次" else null, s.app.ifEmpty { null }).joinToString(" · "), UiKit.FS_META, R.color.muted))
                        }
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "收入", primary = true) {
                        mutate { Core.acceptSuggestion(s.wrong, s.right) }
                    })
                    addView(UiKit.pill(activity, "忽略") {
                        mutate { Core.dismissSuggestion(s.wrong, s.right) }
                    }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                }
                box.addView(row)
            }
            shownRev.forEach { w ->
                box.addView(UiKit.line(activity))
                val row = UiKit.row(activity).apply {
                    setPadding(activity.px(14), activity.px(8), activity.px(10), activity.px(8))
                    val textCol = UiKit.column(activity).apply {
                        addView(UiKit.label(activity, w.canonical, UiKit.FS_BODY, R.color.ink, bold = true))
                        if (w.aliases.isNotEmpty()) {
                            addView(UiKit.label(activity, w.aliases.joinToString("、"), UiKit.FS_META, R.color.muted))
                        }
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "启用", primary = true) {
                        mutate { Core.setWordState(w.id, "active") }
                    })
                    addView(UiKit.pill(activity, "忽略") {
                        mutate { Core.setWordState(w.id, "ignored") }
                    }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) })
                }
                box.addView(row)
            }
        }
        pendingBox.addView(box, UiKit.wide(activity, top = 8))
    }

    private fun applyFilter() {
        val activeCount = allWords.count { it.state == "active" }
        countTag.text = "$activeCount 词"
        when (subTab) {
            0 -> {
                filteredWords = allWords.filter { w ->
                    w.state == "active" && (query.isEmpty() ||
                        w.canonical.lowercase().contains(query) ||
                        w.aliases.any { it.lowercase().contains(query) })
                }
                emptyLabel.text = if (query.isNotEmpty()) "没有匹配的词条" else "还没有启用词条，点右上角添加"
                emptyLabel.visibility = if (filteredWords.isEmpty()) View.VISIBLE else View.GONE
            }
            1 -> {
                filteredContexts = allContexts.filter { c ->
                    query.isEmpty() ||
                        c.triggers.any { it.lowercase().contains(query) } ||
                        c.terms.any { it.lowercase().contains(query) }
                }
                emptyLabel.text = if (query.isNotEmpty()) "没有匹配的语境提示组" else "还没有语境提示组"
                emptyLabel.visibility = if (filteredContexts.isEmpty()) View.VISIBLE else View.GONE
            }
            else -> {
                filteredWords = allWords.filter { w ->
                    w.state == "ignored" && (query.isEmpty() ||
                        w.canonical.lowercase().contains(query) ||
                        w.aliases.any { it.lowercase().contains(query) })
                }
                emptyLabel.text = if (query.isNotEmpty()) "没有匹配的已忽略词条" else "没有已忽略的词条"
                emptyLabel.visibility = if (filteredWords.isEmpty()) View.VISIBLE else View.GONE
            }
        }
        adapter.notifyDataSetChanged()
    }

    private fun mutate(op: () -> String) {
        io.execute {
            Core.ensureStoreSync(activity)
            val res = runCatching { op() }.getOrDefault("{}")
            val err = runCatching { JSONObject(res).optString("error") }.getOrDefault("")
            if (err.isEmpty()) {
                store.bumpWords()
                SyncManager.triggerAfter(activity, 2000L)
                activity.runOnUiThread { refreshData() }
            }
        }
    }

    private fun splitTokens(s: String): List<String> =
        s.split(',', '，', '、', '\n', ';', '；').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

    private fun openWordDialog(existing: WordItem?) {
        val box = UiKit.column(activity).apply {
            setPadding(activity.px(20), activity.px(12), activity.px(20), activity.px(4))
        }
        val canInput = EditText(activity).apply {
            hint = "标准写法（如 山谷 Valley）"
            textSize = UiKit.FS_BODY
            setText(existing?.canonical.orEmpty())
            isSingleLine = true
        }
        val aliasInput = EditText(activity).apply {
            hint = "容易听错的写法，逗号分隔（可选）"
            textSize = UiKit.FS_BODY
            setText(existing?.aliases?.joinToString("，").orEmpty())
            minLines = 2
            maxLines = 4
        }
        box.addView(UiKit.label(activity, "标准写法", UiKit.FS_META, R.color.muted))
        box.addView(canInput, UiKit.wide(activity, top = 4, bottom = 10))
        box.addView(UiKit.label(activity, "别名 / 常见错听（逗号或换行分隔）", UiKit.FS_META, R.color.muted))
        box.addView(aliasInput, UiKit.wide(activity, top = 4))

        val builder = AlertDialog.Builder(activity)
            .setTitle(if (existing == null) "添加词条" else "编辑词条")
            .setView(box)
            .setPositiveButton("保存") { _, _ ->
                val can = canInput.text.toString().trim()
                if (can.isEmpty()) return@setPositiveButton
                val aliases = splitTokens(aliasInput.text.toString())
                val arr = JSONArray(aliases).toString()
                val state = existing?.state ?: "active"
                val prevId = existing?.id.orEmpty()
                mutate { Core.saveWord(can, arr, state, prevId) }
            }
            .setNegativeButton("取消", null)
        if (existing != null) {
            builder.setNeutralButton("删除") { _, _ ->
                mutate { Core.deleteWord(existing.id) }
            }
        }
        builder.show()
    }

    private fun openContextDialog(existing: ContextItem?) {
        val box = UiKit.column(activity).apply {
            setPadding(activity.px(20), activity.px(12), activity.px(20), activity.px(4))
        }
        val trigInput = EditText(activity).apply {
            hint = "说到这些词时触发，逗号分隔"
            textSize = UiKit.FS_BODY
            setText(existing?.triggers?.joinToString("，").orEmpty())
            minLines = 2
            maxLines = 4
        }
        val termInput = EditText(activity).apply {
            hint = "同时提示的相关专名，逗号分隔"
            textSize = UiKit.FS_BODY
            setText(existing?.terms?.joinToString("，").orEmpty())
            minLines = 2
            maxLines = 4
        }
        box.addView(UiKit.label(activity, "触发词", UiKit.FS_META, R.color.muted))
        box.addView(trigInput, UiKit.wide(activity, top = 4, bottom = 10))
        box.addView(UiKit.label(activity, "相关术语", UiKit.FS_META, R.color.muted))
        box.addView(termInput, UiKit.wide(activity, top = 4))

        val builder = AlertDialog.Builder(activity)
            .setTitle(if (existing == null) "添加语境提示组" else "编辑语境提示组")
            .setView(box)
            .setPositiveButton("保存") { _, _ ->
                val trigs = splitTokens(trigInput.text.toString())
                val terms = splitTokens(termInput.text.toString())
                if (trigs.isEmpty() || terms.isEmpty()) return@setPositiveButton
                mutate {
                    Core.saveContextGroup(
                        existing?.id.orEmpty(),
                        JSONArray(trigs).toString(),
                        JSONArray(terms).toString(),
                    )
                }
            }
            .setNegativeButton("取消", null)
        if (existing != null) {
            builder.setNeutralButton("删除") { _, _ ->
                mutate { Core.deleteContextGroup(existing.id) }
            }
        }
        builder.show()
    }

    private inner class DictAdapter : BaseAdapter() {
        override fun getCount(): Int = if (subTab == 1) filteredContexts.size else filteredWords.size
        override fun getItem(position: Int): Any = if (subTab == 1) filteredContexts[position] else filteredWords[position]
        override fun getItemId(position: Int): Long = position.toLong()

        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val wrap = UiKit.column(activity).apply { setPadding(0, 0, 0, activity.px(8)) }
            if (subTab == 1) {
                val c = filteredContexts[position]
                val card = UiKit.card(activity, radiusDp = 16).apply {
                    background = UiKit.ripple(activity, R.color.card, radiusDp = 16)
                    setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                    addView(UiKit.label(activity, "触发：${c.triggers.joinToString("、")}", UiKit.FS_BODY, R.color.ink, bold = true))
                    addView(UiKit.label(activity, "提示：${c.terms.joinToString("、")}", UiKit.FS_HINT, R.color.accent_ink_soft).apply {
                        setPadding(0, activity.px(6), 0, 0)
                    })
                    setOnClickListener { openContextDialog(c) }
                }
                wrap.addView(card)
                return wrap
            }

            val w = filteredWords[position]
            val card = UiKit.card(activity, radiusDp = 16).apply {
                background = UiKit.ripple(activity, R.color.card, radiusDp = 16)
                setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
            }
            val top = UiKit.row(activity).apply {
                val left = UiKit.column(activity).apply {
                    addView(UiKit.label(activity, w.canonical, UiKit.FS_LABEL, R.color.ink, bold = true))
                    if (w.aliases.isNotEmpty()) {
                        addView(UiKit.label(activity, "别名：${w.aliases.joinToString("、")}", UiKit.FS_META, R.color.muted).apply {
                            setPadding(0, activity.px(4), 0, 0)
                        })
                    }
                }
                addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                if (w.state == "ignored") {
                    addView(UiKit.pill(activity, "恢复", primary = true) {
                        mutate { Core.setWordState(w.id, "active") }
                    })
                } else {
                    addView(UiKit.pill(activity, "编辑") { openWordDialog(w) })
                }
            }
            card.addView(top)
            card.setOnClickListener { openWordDialog(w) }
            wrap.addView(card)
            return wrap
        }
    }
}
