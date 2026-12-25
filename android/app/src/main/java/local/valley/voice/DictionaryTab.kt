package local.valley.voice

import android.app.Activity
import android.text.Editable
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ExecutorService
import java.util.concurrent.atomic.AtomicLong

/**
 * 词典页（原生安卓 M3 重构）：
 * - 彻底告别 255 张独立圆角卡片（「卡片汤」）与 255 个重复绿色「编辑」标签；
 * - 改用 `RecyclerView`（100% ViewHolder 复用）+ M3 Inset-Grouped 连续分组列表（56dp 单行 / 68dp 带别名 + 16dp 缩进细分隔线 + 轻 `›`）；
 * - 顶栏精简为标题 + 计数 + 「更多」图标 + 主按钮「+ 添加」与纤薄搜索栏。
 */
class DictionaryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
    private val onRestartModel: (Boolean) -> Unit,
    private val onBackStateChanged: () -> Unit,
    private val onContentScrolled: () -> Unit = {},
) {
    private val reqSeq = AtomicLong(0)
    private var query = ""
    private var pendingExpanded = true

    private data class WordItem(
        val id: String,
        val canonical: String,
        val aliases: List<String>,
        val aliasSummary: String,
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

    private data class WordPage(
        val words: List<WordItem>,
        val contexts: List<ContextItem>,
        val suggestions: List<SuggestionItem>,
    )

    private var allWords: List<WordItem> = emptyList()
    private var allContexts: List<ContextItem> = emptyList()
    private var allSuggestions: List<SuggestionItem> = emptyList()
    private var filteredWords: List<WordItem> = emptyList()

    private lateinit var countView: TextView
    private lateinit var searchBar: UiKit.SearchBar
    private lateinit var statusBanner: TextView
    private lateinit var pendingBox: LinearLayout
    private lateinit var emptyLabel: TextView
    private lateinit var recycler: RecyclerView
    private lateinit var auxScroll: ScrollView
    private lateinit var auxBox: LinearLayout
    private var sectionIdx = 0
    private var pendingHeaderVisible = false
    private val adapter = DictAdapter()

    val root: View = buildView()

    fun setBottomInset(insetPx: Int) {
        if (::recycler.isInitialized) {
            recycler.setPadding(
                activity.px(16),
                activity.px(12),
                activity.px(16),
                activity.px(UiKit.LIST_BOTTOM_PAD_DP) + insetPx,
            )
        }
    }

    fun canHandleBack(): Boolean = searchBar.hasQuery()

    fun consumeBack(): Boolean {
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
            setBackgroundColor(activity.getColor(R.color.bar_bg))
            setPadding(activity.px(16), activity.px(10), activity.px(16), activity.px(10))
        }
        val titleRow = UiKit.row(activity).apply {
            minimumHeight = activity.px(44)
            addView(UiKit.label(activity, "词典", UiKit.FS_TITLE, R.color.ink, bold = true))
            countView = UiKit.numLabel(activity, "", UiKit.FS_HINT, R.color.muted, weight = 500).apply {
                setPadding(activity.px(8), activity.px(2), 0, 0)
            }
            addView(countView)
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addView(
                UiKit.pill(activity, "+ 添加", primary = true) {
                    when (sectionIdx) {
                        1 -> openContextEditor(null)
                        else -> openWordEditor(null)
                    }
                },
                LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(4) },
            )
        }
        topBar.addView(titleRow)

        searchBar = UiKit.searchBox(activity, "搜索词条或易错写法") { text ->
            query = text.trim()
            onBackStateChanged()
            applyFilter()
        }
        topBar.addView(searchBar.view, UiKit.wide(activity, top = 8))

        // 摊平「词库 / 场景提示 / 已忽略」三段，去掉含义不明的「•••」更多入口。
        topBar.addView(
            Segment(activity, listOf("词库", "场景提示", "已忽略"), sectionIdx, compact = true) { idx ->
                if (sectionIdx != idx) {
                    sectionIdx = idx
                    applyFilter()
                }
            },
            UiKit.wide(activity, top = 8),
        )

        statusBanner = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
            setPadding(activity.px(4), activity.px(6), activity.px(4), 0)
            visibility = View.GONE
        }
        topBar.addView(statusBanner)

        pendingBox = UiKit.column(activity)
        container.addView(topBar)
        container.addView(UiKit.line(activity, startDp = 0))

        emptyLabel = UiKit.label(activity, "", UiKit.FS_HINT, R.color.muted).apply {
            gravity = Gravity.CENTER
            setPadding(activity.px(16), activity.px(32), activity.px(16), activity.px(24))
            visibility = View.GONE
        }
        container.addView(emptyLabel)

        recycler = RecyclerView(activity).apply {
            layoutManager = LinearLayoutManager(activity)
            adapter = this@DictionaryTab.adapter
            itemAnimator = null
            clipToPadding = false
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(UiKit.LIST_BOTTOM_PAD_DP))
            addOnScrollListener(object : RecyclerView.OnScrollListener() {
                override fun onScrolled(rv: RecyclerView, dx: Int, dy: Int) {
                    if (dy != 0 || dx != 0) onContentScrolled()
                }
            })
        }
        container.addView(recycler, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))

        auxBox = UiKit.column(activity)
        auxScroll = ScrollView(activity).apply {
            isFillViewport = true
            clipToPadding = false
            visibility = View.GONE
            setPadding(activity.px(16), activity.px(12), activity.px(16), activity.px(UiKit.LIST_BOTTOM_PAD_DP))
            addView(auxBox)
        }
        container.addView(auxScroll, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return container
    }

    /** 词典页不挂载配置引导横幅，把空间留给词库浏览。 */
    fun refreshSetup(model: ModelDownload.Now) {
        @Suppress("UNUSED_EXPRESSION") model
    }

    fun refreshData() {
        val seq = reqSeq.incrementAndGet()
        io.execute {
            Core.ensureStoreSync(activity)
            val raw = runCatching { Core.getWords() }.getOrDefault("""{"error":"词典读取失败"}""")
            val page = runCatching { parseWords(raw) }
            activity.runOnUiThread {
                if (seq != reqSeq.get()) return@runOnUiThread
                val data = page.getOrNull()
                if (data == null) {
                    statusBanner.text = "词典读取失败"
                    statusBanner.visibility = View.VISIBLE
                    return@runOnUiThread
                }
                statusBanner.visibility = View.GONE
                allWords = data.words
                allContexts = data.contexts
                allSuggestions = data.suggestions
                renderPending()
                applyFilter()
            }
        }
    }

    private fun parseWords(raw: String): WordPage {
        val obj = JSONObject(raw)
        check(obj.optString("error").isEmpty())
        val wArr = obj.optJSONArray("words") ?: JSONArray()
        val words = ArrayList<WordItem>(wArr.length())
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
                    aliasSummary = aliases.joinToString(" · "),
                    state = w.optString("state", "active"),
                ),
            )
        }
        words.sortBy { it.canonical.lowercase() }

        val cArr = obj.optJSONArray("contexts") ?: JSONArray()
        val contexts = ArrayList<ContextItem>(cArr.length())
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

        val sArr = obj.optJSONArray("suggestions") ?: JSONArray()
        val suggestions = ArrayList<SuggestionItem>(sArr.length())
        for (i in 0 until sArr.length()) {
            val s = sArr.getJSONObject(i)
            if (s.optBoolean("deleted", false)) continue
            suggestions.add(
                SuggestionItem(
                    wrong = s.optString("wrong"),
                    right = s.optString("right"),
                    count = s.optInt("count", 1),
                    app = UiKit.appName(activity, s.optString("app")),
                ),
            )
        }
        return WordPage(words, contexts, suggestions)
    }

    private fun renderPending() {
        pendingBox.removeAllViews()
        val reviewWords = allWords.filter { it.state == "review" }
        val totalPending = allSuggestions.size + reviewWords.size
        if (totalPending == 0) {
            pendingBox.removeAllViews()
            pendingBox.visibility = View.GONE
            if (pendingHeaderVisible) {
                pendingHeaderVisible = false
                adapter.notifyDataSetChanged()
            }
            return
        }
        pendingHeaderVisible = true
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
                adapter.notifyDataSetChanged()
            }
        }
        box.addView(header)
        if (pendingExpanded) {
            allSuggestions.take(6).forEach { s ->
                box.addView(UiKit.line(activity))
                val row = UiKit.row(activity).apply {
                    setPadding(activity.px(14), activity.px(8), activity.px(10), activity.px(8))
                    val textCol = UiKit.column(activity).apply {
                        addView(UiKit.label(activity, "${s.wrong} → ${s.right}", UiKit.FS_BODY, R.color.ink, bold = true))
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "收入", primary = true) {
                        mutate({ Core.acceptSuggestion(s.wrong, s.right) }) { err -> showBannerError(err) }
                    })
                    addView(
                        UiKit.pill(activity, "忽略") {
                            mutate({ Core.dismissSuggestion(s.wrong, s.right) }) { err -> showBannerError(err) }
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) },
                    )
                }
                box.addView(row)
            }
            reviewWords.take(6).forEach { w ->
                box.addView(UiKit.line(activity))
                val row = UiKit.row(activity).apply {
                    setPadding(activity.px(14), activity.px(8), activity.px(10), activity.px(8))
                    val textCol = UiKit.column(activity).apply {
                        addView(UiKit.label(activity, w.canonical, UiKit.FS_BODY, R.color.ink, bold = true))
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "启用", primary = true) {
                        mutate({ Core.setWordState(w.id, "active") }) { err -> showBannerError(err) }
                    })
                    addView(
                        UiKit.pill(activity, "忽略") {
                            mutate({ Core.setWordState(w.id, "ignored") }) { err -> showBannerError(err) }
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) },
                    )
                }
                box.addView(row)
            }
        }
        pendingBox.addView(box, UiKit.wide(activity, top = 4, bottom = 8))
        adapter.notifyDataSetChanged()
    }

    private fun showBannerError(err: String) {
        if (err.isEmpty()) return
        statusBanner.text = err
        statusBanner.visibility = View.VISIBLE
    }

    private fun applyFilter() {
        val activeWords = allWords.filter { it.state == "active" }
        if (sectionIdx != 0) {
            countView.text = when (sectionIdx) {
                1 -> "${allContexts.size} 组"
                else -> "${allWords.count { it.state == "ignored" }} 词"
            }
            recycler.visibility = View.GONE
            emptyLabel.visibility = View.GONE
            auxScroll.visibility = View.VISIBLE
            renderAux()
            return
        }
        auxScroll.visibility = View.GONE
        countView.text = "${activeWords.size} 词"
        val q = query.lowercase()
        filteredWords = activeWords.filter { w ->
            q.isEmpty() || w.canonical.lowercase().contains(q) || w.aliases.any { it.lowercase().contains(q) }
        }
        val showEmpty = filteredWords.isEmpty() && !pendingHeaderVisible
        emptyLabel.text = if (q.isNotEmpty()) "没有匹配的词条" else "还没有常用词，点右上角添加"
        emptyLabel.visibility = if (showEmpty) View.VISIBLE else View.GONE
        recycler.visibility = if (showEmpty) View.GONE else View.VISIBLE
        adapter.notifyDataSetChanged()
        recycler.post { onContentScrolled() }
    }

    /** 场景提示 / 已忽略两段直接摊平在页内，不再藏在「•••」二级面板里。 */
    private fun renderAux() {
        auxBox.removeAllViews()
        if (sectionIdx == 1) {
            if (allContexts.isEmpty()) {
                auxBox.addView(UiKit.label(activity, "还没有场景提示组，点右上角「+ 添加」", UiKit.FS_HINT, R.color.muted).apply {
                    gravity = Gravity.CENTER
                    setPadding(0, activity.px(28), 0, activity.px(12))
                })
                return
            }
            allContexts.forEach { c ->
                val card = UiKit.card(activity, radiusDp = 14).apply {
                    background = UiKit.ripple(activity, R.color.card, radiusDp = 14, stroke = true)
                    setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                    addView(UiKit.label(activity, "提到：${c.triggers.joinToString("、")}", UiKit.FS_BODY, R.color.ink, bold = true))
                    addView(UiKit.label(activity, "参考：${c.terms.joinToString(" · ")}", UiKit.FS_HINT, R.color.accent_ink_soft).apply {
                        setPadding(0, activity.px(4), 0, 0)
                    })
                    setOnClickListener { openContextEditor(c) }
                }
                auxBox.addView(card, UiKit.wide(activity, bottom = 8))
            }
            return
        }
        val ignored = allWords.filter { it.state == "ignored" }
        if (ignored.isEmpty()) {
            auxBox.addView(UiKit.label(activity, "没有已忽略的词条", UiKit.FS_HINT, R.color.muted).apply {
                gravity = Gravity.CENTER
                setPadding(0, activity.px(28), 0, activity.px(12))
            })
            return
        }
        val group = UiKit.card(activity, radiusDp = 16)
        ignored.forEachIndexed { idx, w ->
            if (idx > 0) group.addView(UiKit.line(activity))
            val row = UiKit.row(activity).apply {
                setPadding(activity.px(14), activity.px(10), activity.px(12), activity.px(10))
                val left = UiKit.column(activity).apply {
                    addView(UiKit.label(activity, w.canonical, UiKit.FS_BODY, R.color.ink, bold = true))
                    if (w.aliasSummary.isNotEmpty()) {
                        addView(UiKit.label(activity, w.aliasSummary, UiKit.FS_META, R.color.muted))
                    }
                }
                addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                addView(UiKit.pill(activity, "恢复", primary = true) {
                    mutate({ Core.setWordState(w.id, "active") }) { err -> showBannerError(err) }
                })
            }
            group.addView(row)
        }
        auxBox.addView(group)
    }

    private fun mutate(op: () -> String, onDone: (error: String) -> Unit) {
        io.execute {
            Core.ensureStoreSync(activity)
            val res = runCatching { op() }.getOrDefault("""{"error":"保存失败，请重试"}""")
            val obj = runCatching { JSONObject(res) }.getOrNull()
            val err = when {
                obj == null -> "保存返回异常，请重试"
                obj.optString("error").isNotEmpty() -> obj.optString("error")
                else -> ""
            }
            if (err.isEmpty()) {
                store.bumpWords()
                SyncManager.triggerAfter(activity, 2000L)
                activity.runOnUiThread {
                    statusBanner.visibility = View.GONE
                    refreshData()
                    onDone("")
                }
            } else {
                activity.runOnUiThread { onDone(err) }
            }
        }
    }

    private fun splitTokens(s: String): List<String> =
        s.split(',', '，', '、', '\n', ';', '；').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

    // ------------------------------------------------------------------ 更多：场景提示 / 已忽略

    private fun openMoreSheet() {
        val ctxCount = allContexts.size
        val ignCount = allWords.count { it.state == "ignored" }
        BottomSheet(activity, "词典管理") { sheet, body ->
            val card = UiKit.card(activity, radiusDp = 16)
            card.addView(
                UiKit.item(
                    activity,
                    "场景提示",
                    UiKit.numLabel(activity, "$ctxCount 组  ›", UiKit.FS_HINT, R.color.muted),
                    subtitle = "说到某话题时让整理优先参考相关专名",
                ).apply {
                    background = UiKit.ripple(activity)
                    setOnClickListener {
                        sheet.dismiss()
                        openContextsSheet()
                    }
                },
            )
            card.addView(UiKit.line(activity))
            card.addView(
                UiKit.item(
                    activity,
                    "已忽略的词",
                    UiKit.numLabel(activity, "$ignCount 词  ›", UiKit.FS_HINT, R.color.muted),
                    subtitle = "保留历史记录，可随时恢复",
                ).apply {
                    background = UiKit.ripple(activity)
                    setOnClickListener {
                        sheet.dismiss()
                        openIgnoredSheet()
                    }
                },
            )
            body.addView(card)
        }.show()
    }

    private fun openContextsSheet() {
        BottomSheet(activity, "场景提示") { sheet, body ->
            val addRow = UiKit.row(activity).apply {
                addView(
                    UiKit.label(activity, "仅给整理提供候选词，不做无条件替换", UiKit.FS_META, R.color.muted),
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                )
                addView(UiKit.pill(activity, "+ 添加", primary = true) {
                    sheet.dismiss()
                    openContextEditor(null)
                })
            }
            body.addView(addRow, UiKit.wide(activity, bottom = 12))
            if (allContexts.isEmpty()) {
                body.addView(UiKit.label(activity, "还没有场景提示组", UiKit.FS_HINT, R.color.muted).apply {
                    gravity = Gravity.CENTER
                    setPadding(0, activity.px(20), 0, activity.px(12))
                })
            } else {
                allContexts.forEach { c ->
                    val card = UiKit.card(activity, radiusDp = 14).apply {
                        background = UiKit.ripple(activity, R.color.card, radiusDp = 14, stroke = true)
                        setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                        addView(UiKit.label(activity, "提到：${c.triggers.joinToString("、")}", UiKit.FS_BODY, R.color.ink, bold = true))
                        addView(UiKit.label(activity, "参考：${c.terms.joinToString(" · ")}", UiKit.FS_HINT, R.color.accent_ink_soft).apply {
                            setPadding(0, activity.px(4), 0, 0)
                        })
                        setOnClickListener {
                            sheet.dismiss()
                            openContextEditor(c)
                        }
                    }
                    body.addView(card, UiKit.wide(activity, bottom = 8))
                }
            }
        }.show()
    }

    private fun openIgnoredSheet() {
        BottomSheet(activity, "已忽略的词") { _, body ->
            val listBox = UiKit.column(activity)
            val errView = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                setPadding(0, 0, 0, activity.px(8))
                visibility = View.GONE
            }
            body.addView(errView)
            body.addView(listBox)

            fun render() {
                listBox.removeAllViews()
                val ignored = allWords.filter { it.state == "ignored" }
                if (ignored.isEmpty()) {
                    listBox.addView(UiKit.label(activity, "没有已忽略的词条", UiKit.FS_HINT, R.color.muted).apply {
                        gravity = Gravity.CENTER
                        setPadding(0, activity.px(20), 0, activity.px(12))
                    })
                    return
                }
                val group = UiKit.card(activity, radiusDp = 16)
                ignored.forEachIndexed { idx, w ->
                    if (idx > 0) group.addView(UiKit.line(activity))
                    val row = UiKit.row(activity).apply {
                        setPadding(activity.px(14), activity.px(10), activity.px(12), activity.px(10))
                        val left = UiKit.column(activity).apply {
                            addView(UiKit.label(activity, w.canonical, UiKit.FS_BODY, R.color.ink, bold = true))
                            if (w.aliasSummary.isNotEmpty()) {
                                addView(UiKit.label(activity, w.aliasSummary, UiKit.FS_META, R.color.muted))
                            }
                        }
                        addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                        addView(UiKit.pill(activity, "恢复", primary = true) {
                            mutate({ Core.setWordState(w.id, "active") }) { err ->
                                if (err.isNotEmpty()) {
                                    errView.text = err
                                    errView.visibility = View.VISIBLE
                                } else {
                                    errView.visibility = View.GONE
                                    render()
                                }
                            }
                        })
                    }
                    group.addView(row)
                }
                listBox.addView(group)
            }
            render()
        }.show()
    }

    // ------------------------------------------------------------------ 词条编辑 BottomSheet

    private fun openWordEditor(existing: WordItem?) {
        val title = if (existing == null) "添加词条" else "编辑词条"
        BottomSheet(activity, title) { sheet, body ->
            val aliases = ArrayList<String>(existing?.aliases.orEmpty())

            val formBox = UiKit.column(activity)
            val confirmBox = UiKit.column(activity).apply { visibility = View.GONE }

            val nameInput = EditText(activity).apply {
                hint = "例如 山谷 Valley"
                textSize = UiKit.FS_SECTION
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), activity.px(12), activity.px(14), activity.px(12))
                isSingleLine = true
                setText(existing?.canonical.orEmpty())
            }
            formBox.addView(UiKit.label(activity, "正确写法", UiKit.FS_META, R.color.muted, bold = true))
            formBox.addView(nameInput, UiKit.wide(activity, top = 6, bottom = 14))

            formBox.addView(UiKit.label(activity, "容易听成", UiKit.FS_META, R.color.muted, bold = true))
            val chipWrap = UiKit.ChipFlowLayout(activity, hGapDp = 8, vGapDp = 8)
            formBox.addView(chipWrap, UiKit.wide(activity, top = 8))

            val draftInput = EditText(activity).apply {
                hint = "再加一种写法（回车或点 +）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = null
                isSingleLine = true
                imeOptions = EditorInfo.IME_ACTION_DONE
                setPadding(activity.px(12), activity.px(10), activity.px(8), activity.px(10))
            }
            val addChipBtn = UiKit.pill(activity, "+", primary = false) {}
            val addRow = UiKit.row(activity).apply {
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(0, activity.px(2), activity.px(4), activity.px(2))
                addView(draftInput, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(addChipBtn)
            }
            formBox.addView(addRow, UiKit.wide(activity, top = 8))

            val previewRow = UiKit.well(activity, radiusDp = 12).apply {
                setPadding(activity.px(12), activity.px(10), activity.px(12), activity.px(10))
                visibility = View.GONE
            }
            val previewText = UiKit.label(activity, "", UiKit.FS_HINT, R.color.accent_ink_soft, bold = true)
            previewRow.addView(previewText)
            formBox.addView(previewRow, UiKit.wide(activity, top = 12))

            val errorLabel = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                setPadding(activity.px(2), activity.px(10), activity.px(2), 0)
                visibility = View.GONE
            }
            formBox.addView(errorLabel)

            fun showError(msg: String) {
                errorLabel.text = msg
                errorLabel.visibility = if (msg.isEmpty()) View.GONE else View.VISIBLE
            }

            fun mergedAliases(): List<String> {
                val out = LinkedHashSet<String>()
                aliases.forEach { out.add(it) }
                splitTokens(draftInput.text.toString()).forEach { out.add(it) }
                return out.toList()
            }

            fun refreshPreview() {
                val can = nameInput.text.toString().trim()
                val list = mergedAliases()
                if (can.isNotEmpty() && list.isNotEmpty()) {
                    previewText.text = "${list.first()}  →  $can"
                    previewRow.visibility = View.VISIBLE
                } else {
                    previewRow.visibility = View.GONE
                }
            }

            fun renderChips() {
                chipWrap.removeAllViews()
                aliases.forEach { alias ->
                    val chip = UiKit.row(activity).apply {
                        background = UiKit.shape(activity, R.color.accent_soft, 16, stroke = false)
                        setPadding(activity.px(12), activity.px(6), activity.px(8), activity.px(6))
                        addView(UiKit.label(activity, alias, UiKit.FS_HINT, R.color.accent_ink_soft, bold = true))
                        val rm = UiKit.label(activity, " ×", UiKit.FS_HINT, R.color.accent_ink_soft, bold = true).apply {
                            contentDescription = "移除 $alias"
                        }
                        addView(rm)
                        setOnClickListener {
                            aliases.remove(alias)
                            showError("")
                            renderChips()
                            refreshPreview()
                        }
                    }
                    chipWrap.addView(chip)
                }
                chipWrap.visibility = if (aliases.isEmpty()) View.GONE else View.VISIBLE
            }

            fun commitDraftChip() {
                val tokens = splitTokens(draftInput.text.toString())
                if (tokens.isEmpty()) return
                for (t in tokens) {
                    if (aliases.none { it.equals(t, ignoreCase = true) }) aliases.add(t)
                }
                draftInput.setText("")
                showError("")
                renderChips()
                refreshPreview()
            }

            addChipBtn.setOnClickListener { commitDraftChip() }
            draftInput.setOnEditorActionListener { _, actionId, event ->
                val enter = actionId == EditorInfo.IME_ACTION_DONE ||
                    (event != null && event.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN)
                if (enter) {
                    commitDraftChip()
                    true
                } else {
                    false
                }
            }
            val watcher = object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
                override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                    showError("")
                    refreshPreview()
                }
                override fun afterTextChanged(s: Editable?) = Unit
            }
            nameInput.addTextChangedListener(watcher)
            draftInput.addTextChangedListener(watcher)

            val saveBtn = UiKit.pill(activity, if (existing == null) "添加" else "保存修改", primary = true) {}
            saveBtn.setOnClickListener {
                val can = nameInput.text.toString().trim()
                val list = mergedAliases()
                if (can.isEmpty()) {
                    showError("请填写正确写法")
                    return@setOnClickListener
                }
                if (allWords.any { it.id != existing?.id && it.canonical.equals(can, ignoreCase = true) }) {
                    showError("已有同名词条，请换一个写法")
                    return@setOnClickListener
                }
                if (list.any { it.equals(can, ignoreCase = true) }) {
                    showError("请移除与正确写法相同的标签")
                    return@setOnClickListener
                }
                saveBtn.isEnabled = false
                sheet.setLocked(true)
                val arr = JSONArray(list).toString()
                val state = existing?.state ?: "active"
                val prevId = existing?.id.orEmpty()
                mutate({ Core.saveWord(can, arr, state, prevId) }) { err ->
                    saveBtn.isEnabled = true
                    sheet.setLocked(false)
                    if (err.isNotEmpty()) {
                        showError(err)
                    } else {
                        sheet.dismiss()
                    }
                }
            }

            val actionRow = UiKit.row(activity).apply {
                setPadding(0, activity.px(18), 0, 0)
                if (existing != null) {
                    addView(UiKit.pill(activity, "删除", danger = true) {
                        formBox.visibility = View.GONE
                        confirmBox.visibility = View.VISIBLE
                    })
                    addView(
                        UiKit.pill(activity, "忽略") {
                            sheet.setLocked(true)
                            mutate({ Core.setWordState(existing.id, "ignored") }) { err ->
                                sheet.setLocked(false)
                                if (err.isNotEmpty()) showError(err) else sheet.dismiss()
                            }
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(8) },
                    )
                }
                addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                addView(saveBtn)
            }
            formBox.addView(actionRow)

            if (existing != null) {
                confirmBox.addView(
                    UiKit.label(
                        activity,
                        "将从所有设备的词典中删除「${existing.canonical}」。确定继续吗？",
                        UiKit.FS_BODY,
                        R.color.muted,
                    ).apply { setLineSpacing(0f, 1.35f) },
                )
                val delErr = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                    setPadding(0, activity.px(8), 0, 0)
                    visibility = View.GONE
                }
                confirmBox.addView(delErr)
                confirmBox.addView(
                    UiKit.row(activity).apply {
                        gravity = Gravity.END
                        setPadding(0, activity.px(18), 0, 0)
                        addView(UiKit.pill(activity, "返回") {
                            confirmBox.visibility = View.GONE
                            formBox.visibility = View.VISIBLE
                        })
                        addView(
                            UiKit.pill(activity, "确认删除", danger = true) {
                                sheet.setLocked(true)
                                mutate({ Core.deleteWord(existing.id) }) { err ->
                                    sheet.setLocked(false)
                                    if (err.isNotEmpty()) {
                                        delErr.text = err
                                        delErr.visibility = View.VISIBLE
                                    } else {
                                        sheet.dismiss()
                                    }
                                }
                            },
                            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(10) },
                        )
                    },
                )
            }

            renderChips()
            refreshPreview()
            body.addView(formBox)
            body.addView(confirmBox)
        }.show()
    }

    // ------------------------------------------------------------------ 场景提示组编辑 BottomSheet

    private fun openContextEditor(existing: ContextItem?) {
        val title = if (existing == null) "添加场景提示" else "编辑场景提示"
        BottomSheet(activity, title) { sheet, body ->
            val triggers = ArrayList<String>(existing?.triggers.orEmpty())
            val terms = ArrayList<String>(existing?.terms.orEmpty())

            val formBox = UiKit.column(activity)
            val confirmBox = UiKit.column(activity).apply { visibility = View.GONE }

            val trigChips = UiKit.ChipFlowLayout(activity)
            val trigInput = EditText(activity).apply {
                hint = "例如 前端开发（回车或点 +）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = null
                isSingleLine = true
                setPadding(activity.px(12), activity.px(10), activity.px(8), activity.px(10))
            }
            val addTrigBtn = UiKit.pill(activity, "+") {}

            val termChips = UiKit.ChipFlowLayout(activity)
            val termInput = EditText(activity).apply {
                hint = "输入提示词（如 React、Alight）"
                textSize = UiKit.FS_BODY
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.faint))
                background = null
                isSingleLine = true
                setPadding(activity.px(12), activity.px(10), activity.px(8), activity.px(10))
            }
            val addTermBtn = UiKit.pill(activity, "+") {}

            val preview = UiKit.label(activity, "", UiKit.FS_HINT, R.color.accent_ink_soft).apply {
                setPadding(activity.px(12), activity.px(10), activity.px(12), activity.px(10))
                background = UiKit.shape(activity, R.color.surface_low, 12, stroke = false)
                visibility = View.GONE
            }
            val errLabel = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
                setPadding(0, activity.px(10), 0, 0)
                visibility = View.GONE
            }

            fun merged(base: List<String>, draft: EditText): List<String> =
                (base + splitTokens(draft.text.toString())).distinctBy { it.lowercase() }

            fun refreshPreview() {
                val tr = merged(triggers, trigInput)
                val tm = merged(terms, termInput)
                if (tr.isNotEmpty() && tm.isNotEmpty()) {
                    preview.text = "说到「${tr.joinToString(" / ")}」时，整理会参考 ${tm.joinToString("、")}。"
                    preview.visibility = View.VISIBLE
                } else {
                    preview.visibility = View.GONE
                }
            }

            fun renderList(wrap: UiKit.ChipFlowLayout, list: MutableList<String>) {
                wrap.removeAllViews()
                list.forEach { item ->
                    val chip = UiKit.row(activity).apply {
                        background = UiKit.shape(activity, R.color.accent_soft, 16, stroke = false)
                        setPadding(activity.px(12), activity.px(6), activity.px(8), activity.px(6))
                        addView(UiKit.label(activity, "$item ×", UiKit.FS_HINT, R.color.accent_ink_soft, bold = true))
                        setOnClickListener {
                            list.remove(item)
                            errLabel.visibility = View.GONE
                            renderList(wrap, list)
                            refreshPreview()
                        }
                    }
                    wrap.addView(chip)
                }
                wrap.visibility = if (list.isEmpty()) View.GONE else View.VISIBLE
            }

            fun wireInput(input: EditText, btn: TextView, list: MutableList<String>, wrap: UiKit.ChipFlowLayout) {
                fun commit() {
                    val toks = splitTokens(input.text.toString())
                    if (toks.isEmpty()) return
                    toks.forEach { t -> if (list.none { it.equals(t, ignoreCase = true) }) list.add(t) }
                    input.setText("")
                    errLabel.visibility = View.GONE
                    renderList(wrap, list)
                    refreshPreview()
                }
                btn.setOnClickListener { commit() }
                input.setOnEditorActionListener { _, actionId, event ->
                    if (actionId == EditorInfo.IME_ACTION_DONE ||
                        (event != null && event.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN)
                    ) {
                        commit()
                        true
                    } else {
                        false
                    }
                }
                input.addTextChangedListener(object : TextWatcher {
                    override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
                    override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
                        errLabel.visibility = View.GONE
                        refreshPreview()
                    }
                    override fun afterTextChanged(s: Editable?) = Unit
                })
            }

            wireInput(trigInput, addTrigBtn, triggers, trigChips)
            wireInput(termInput, addTermBtn, terms, termChips)

            formBox.addView(UiKit.label(activity, "提到这些话题时", UiKit.FS_META, R.color.muted, bold = true))
            formBox.addView(trigChips, UiKit.wide(activity, top = 8))
            formBox.addView(
                UiKit.row(activity).apply {
                    background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                    setPadding(0, activity.px(2), activity.px(4), activity.px(2))
                    addView(trigInput, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(addTrigBtn)
                },
                UiKit.wide(activity, top = 8, bottom = 14),
            )

            formBox.addView(UiKit.label(activity, "优先参考这些词", UiKit.FS_META, R.color.muted, bold = true))
            formBox.addView(termChips, UiKit.wide(activity, top = 8))
            formBox.addView(
                UiKit.row(activity).apply {
                    background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                    setPadding(0, activity.px(2), activity.px(4), activity.px(2))
                    addView(termInput, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(addTermBtn)
                },
                UiKit.wide(activity, top = 8),
            )
            formBox.addView(preview, UiKit.wide(activity, top = 12))
            formBox.addView(errLabel)

            val saveBtn = UiKit.pill(activity, if (existing == null) "添加" else "保存修改", primary = true) {}
            saveBtn.setOnClickListener {
                val tr = merged(triggers, trigInput)
                val tm = merged(terms, termInput)
                if (tr.isEmpty()) {
                    errLabel.text = "请至少填写一个触发词"
                    errLabel.visibility = View.VISIBLE
                    return@setOnClickListener
                }
                if (tm.isEmpty()) {
                    errLabel.text = "请至少添加一个提示词"
                    errLabel.visibility = View.VISIBLE
                    return@setOnClickListener
                }
                saveBtn.isEnabled = false
                sheet.setLocked(true)
                mutate({
                    Core.saveContextGroup(
                        existing?.id.orEmpty(),
                        JSONArray(tr).toString(),
                        JSONArray(tm).toString(),
                    )
                }) { err ->
                    saveBtn.isEnabled = true
                    sheet.setLocked(false)
                    if (err.isNotEmpty()) {
                        errLabel.text = err
                        errLabel.visibility = View.VISIBLE
                    } else {
                        sheet.dismiss()
                    }
                }
            }
            formBox.addView(
                UiKit.row(activity).apply {
                    setPadding(0, activity.px(18), 0, 0)
                    if (existing != null) {
                        addView(UiKit.pill(activity, "删除", danger = true) {
                            formBox.visibility = View.GONE
                            confirmBox.visibility = View.VISIBLE
                        })
                    }
                    addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                    addView(saveBtn)
                },
            )

            if (existing != null) {
                confirmBox.addView(UiKit.label(activity, "确定删除这组场景提示吗？", UiKit.FS_BODY, R.color.muted))
                confirmBox.addView(
                    UiKit.row(activity).apply {
                        gravity = Gravity.END
                        setPadding(0, activity.px(18), 0, 0)
                        addView(UiKit.pill(activity, "返回") {
                            confirmBox.visibility = View.GONE
                            formBox.visibility = View.VISIBLE
                        })
                        addView(
                            UiKit.pill(activity, "确认删除", danger = true) {
                                sheet.setLocked(true)
                                mutate({ Core.deleteContextGroup(existing.id) }) { err ->
                                    sheet.setLocked(false)
                                    if (err.isNotEmpty()) {
                                        confirmBox.visibility = View.GONE
                                        formBox.visibility = View.VISIBLE
                                        errLabel.text = err
                                        errLabel.visibility = View.VISIBLE
                                    } else {
                                        sheet.dismiss()
                                    }
                                }
                            },
                            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(10) },
                        )
                    },
                )
            }

            renderList(trigChips, triggers)
            renderList(termChips, terms)
            refreshPreview()
            body.addView(formBox)
            body.addView(confirmBox)
        }.show()
    }

    // ------------------------------------------------------------------ M3 Inset-Grouped RecyclerView 适配器（100% 复用）

    private class WordVH(
        val root: LinearLayout,
        val row: LinearLayout,
        val title: TextView,
        val alias: TextView,
        val divider: View,
    ) : RecyclerView.ViewHolder(root) {
        var shapeKey: Int = -1
    }

    private class PendingVH(val root: LinearLayout) : RecyclerView.ViewHolder(root)

    private inner class DictAdapter : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
        private val headerCount: Int get() = if (pendingHeaderVisible) 1 else 0

        override fun getItemCount(): Int = headerCount + filteredWords.size

        override fun getItemViewType(position: Int): Int =
            if (pendingHeaderVisible && position == 0) TYPE_PENDING else TYPE_WORD

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RecyclerView.ViewHolder {
            if (viewType == TYPE_PENDING) {
                val root = UiKit.column(activity).apply {
                    layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                }
                (pendingBox.parent as? ViewGroup)?.removeView(pendingBox)
                root.addView(pendingBox)
                return PendingVH(root)
            }
            val root = UiKit.column(activity).apply {
                layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
            }
            val title = UiKit.label(activity, "", UiKit.FS_LABEL, R.color.ink, bold = false).apply {
                typeface = UiKit.weight(500)
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
            }
            val alias = UiKit.label(activity, "", UiKit.FS_META, R.color.muted).apply {
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                setPadding(0, activity.px(2), 0, 0)
            }
            val left = UiKit.column(activity).apply {
                addView(title)
                addView(alias)
            }
            val chevron = UiKit.label(activity, "›", 18f, R.color.faint)
            val row = UiKit.row(activity).apply {
                minimumHeight = activity.px(56)
                setPadding(activity.px(16), activity.px(11), activity.px(14), activity.px(11))
                addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(10) })
                addView(chevron)
            }
            val divider = UiKit.line(activity, startDp = 16)
            root.addView(row)
            root.addView(divider)
            return WordVH(root, row, title, alias, divider)
        }

        override fun onBindViewHolder(h: RecyclerView.ViewHolder, position: Int) {
            if (h !is WordVH) return
            val wi = position - headerCount
            if (wi !in filteredWords.indices) return
            val w = filteredWords[wi]
            val isFirst = wi == 0
            val isLast = wi == filteredWords.lastIndex
            val key = (if (isFirst) 1 else 0) or (if (isLast) 2 else 0)
            if (h.shapeKey != key) {
                h.shapeKey = key
                h.row.background = AlightGlass.groupedRowRipple(activity, isFirst, isLast, radiusDp = 18)
            }
            h.divider.visibility = if (isLast) View.GONE else View.VISIBLE
            h.title.text = UiKit.highlight(activity, w.canonical, query)
            // 主列表只留词条本身，别名收进点开后的编辑面板，避免满屏小字。
            h.alias.visibility = View.GONE
            h.row.setOnClickListener { openWordEditor(w) }
        }

    }

    private companion object {
        const val TYPE_PENDING = 0
        const val TYPE_WORD = 1
    }
}
