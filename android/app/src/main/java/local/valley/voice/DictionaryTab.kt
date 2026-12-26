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
import android.widget.ImageView
import android.widget.LinearLayout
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
    private var sectionIdx = 0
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
    private var filteredContexts: List<ContextItem> = emptyList()

    private lateinit var setupBox: LinearLayout
    private lateinit var countView: TextView
    private lateinit var searchBar: UiKit.SearchBar
    private lateinit var statusBanner: TextView
    private lateinit var pendingBox: LinearLayout
    private lateinit var addWordBtn: TextView
    private val sectionTabViews = ArrayList<TextView>()
    private lateinit var emptyLabel: TextView
    private lateinit var recycler: RecyclerView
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

    fun canHandleBack(): Boolean = searchBar.hasQuery() || sectionIdx != 0

    fun consumeBack(): Boolean {
        if (searchBar.hasQuery()) {
            searchBar.clear()
            return true
        }
        if (sectionIdx != 0) {
            sectionIdx = 0
            applyFilter()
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
            setPadding(activity.px(16), activity.px(14), activity.px(16), activity.px(10))
        }
        val titleRow = UiKit.row(activity).apply {
            minimumHeight = activity.px(44)
            addView(UiKit.pageTitle(activity, "词典"))
            countView = UiKit.numLabel(activity, "", UiKit.FS_HINT, R.color.muted, weight = 500).apply {
                setPadding(activity.px(8), activity.px(2), 0, 0)
            }
            addView(countView)
            countView.visibility = View.GONE
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addWordBtn = UiKit.pill(activity, "添加", primary = true) {
                if (sectionIdx == 1) openContextEditor(null) else openWordEditor(null)
            }.apply {
                setCompoundDrawablesRelativeWithIntrinsicBounds(R.drawable.ic_plus, 0, 0, 0)
                compoundDrawableTintList = activity.getColorStateList(R.color.primary_ink)
                compoundDrawablePadding = activity.px(5)
            }
            addView(addWordBtn)
        }
        topBar.addView(titleRow)

        setupBox = UiKit.column(activity)
        topBar.addView(setupBox)

        searchBar = UiKit.searchBox(activity, "搜索词条或易错写法") { text ->
            query = text.trim()
            onBackStateChanged()
            applyFilter()
        }
        topBar.addView(searchBar.view, UiKit.wide(activity, top = 8))

        val sectionRow = UiKit.row(activity).apply { setPadding(0, activity.px(8), 0, 0) }
        repeat(3) { idx ->
            val tab = UiKit.label(activity, "", UiKit.FS_META, R.color.muted, bold = true).apply {
                gravity = Gravity.CENTER
                minHeight = activity.px(32)
                includeFontPadding = false
                maxLines = 1
                setPadding(activity.px(4), 0, activity.px(4), 0)
                UiKit.pressFeedback(this)
                setOnClickListener {
                    sectionIdx = idx
                    applyFilter()
                }
            }
            sectionTabViews.add(tab)
            sectionRow.addView(tab, LinearLayout.LayoutParams(0, activity.px(32), 1f).apply {
                if (idx > 0) marginStart = activity.px(6)
            })
        }
        topBar.addView(sectionRow)

        statusBanner = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
            setPadding(activity.px(4), activity.px(6), activity.px(4), 0)
            visibility = View.GONE
        }
        topBar.addView(statusBanner)

        pendingBox = UiKit.column(activity)
        container.addView(topBar)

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
        return container
    }

    fun refreshSetup(model: ModelDownload.Now) {
        UiKit.populateSetupBanner(activity, setupBox, model, onRestartModel)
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
                    aliasSummary = aliases.joinToString("、"),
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
            pendingBox.visibility = View.GONE
            return
        }
        pendingBox.visibility = View.VISIBLE
        val box = UiKit.card(activity)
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
            allSuggestions.take(6).forEach { s ->
                box.addView(UiKit.line(activity))
                val row = UiKit.row(activity).apply {
                    setPadding(activity.px(14), activity.px(8), activity.px(10), activity.px(8))
                    val textCol = UiKit.column(activity).apply {
                        addView(UiKit.label(activity, "${s.wrong} → ${s.right}", UiKit.FS_BODY, R.color.ink, bold = true))
                        if (s.count > 1 || s.app.isNotEmpty()) {
                            addView(
                                UiKit.label(
                                    activity,
                                    listOfNotNull(if (s.count > 1) "${s.count} 次" else null, s.app.ifEmpty { null }).joinToString(" · "),
                                    UiKit.FS_META,
                                    R.color.muted,
                                ),
                            )
                        }
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "收入", primary = true, heightDp = 32) {
                        mutate({ Core.acceptSuggestion(s.wrong, s.right) }) { err -> showBannerError(err) }
                    })
                    addView(
                        UiKit.pill(activity, "忽略", heightDp = 32) {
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
                        if (w.aliasSummary.isNotEmpty()) {
                            addView(UiKit.label(activity, w.aliasSummary, UiKit.FS_META, R.color.muted))
                        }
                    }
                    addView(textCol, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(8) })
                    addView(UiKit.pill(activity, "启用", primary = true, heightDp = 32) {
                        mutate({ Core.setWordState(w.id, "active") }) { err -> showBannerError(err) }
                    })
                    addView(
                        UiKit.pill(activity, "忽略", heightDp = 32) {
                            mutate({ Core.setWordState(w.id, "ignored") }) { err -> showBannerError(err) }
                        },
                        LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = activity.px(6) },
                    )
                }
                box.addView(row)
            }
        }
        pendingBox.addView(box, UiKit.wide(activity, top = 4, bottom = 10))
    }

    private fun showBannerError(err: String) {
        if (err.isEmpty()) return
        statusBanner.text = err
        statusBanner.visibility = View.VISIBLE
    }

    private fun applyFilter() {
        val q = query.lowercase()
        val sourceWords = when (sectionIdx) {
            2 -> allWords.filter { it.state == "ignored" }
            else -> allWords.filter { it.state == "active" }
        }
        filteredWords = sourceWords.filter { w ->
            q.isEmpty() || w.canonical.lowercase().contains(q) || w.aliases.any { it.lowercase().contains(q) }
        }
        filteredContexts = allContexts.filter { c ->
            q.isEmpty() || c.triggers.any { it.lowercase().contains(q) } || c.terms.any { it.lowercase().contains(q) }
        }
        val visibleCount = if (sectionIdx == 1) filteredContexts.size else filteredWords.size
        val hasPending = sectionIdx == 0 && pendingBox.visibility == View.VISIBLE
        countView.text = "${allWords.count { it.state == "active" }} 词"
        searchBar.input.hint = when (sectionIdx) {
            1 -> "搜索场景或参考词"
            2 -> "搜索已忽略词条"
            else -> "搜索词条或易错写法"
        }
        emptyLabel.text = when {
            q.isNotEmpty() -> "没有匹配的内容"
            sectionIdx == 1 -> "还没有场景提示组，点右上角添加"
            sectionIdx == 2 -> "没有已忽略的词条"
            else -> "还没有常用词，点右上角添加"
        }
        emptyLabel.visibility = if (visibleCount == 0 && !hasPending) View.VISIBLE else View.GONE
        recycler.visibility = if (visibleCount == 0 && !hasPending) View.GONE else View.VISIBLE
        updateSectionTabs()
        adapter.notifyDataSetChanged()
        recycler.post { onContentScrolled() }
    }

    private fun updateSectionTabs() {
        val labels = listOf(
            "我的词库 ${allWords.count { it.state == "active" }}",
            "场景提示 ${allContexts.size}",
            "已忽略 ${allWords.count { it.state == "ignored" }}",
        )
        sectionTabViews.forEachIndexed { idx, tab ->
            val on = idx == sectionIdx
            tab.text = labels[idx]
            tab.setTextColor(activity.getColor(if (on) R.color.ink else R.color.muted))
            tab.typeface = UiKit.weight(if (on) 600 else 500)
            tab.background = UiKit.ripple(
                activity,
                if (on && AlightGlass.isDark(activity)) R.color.accent_soft else if (on) R.color.thumb else null,
                radiusDp = AlightGlass.PILL_RADIUS_DP,
                stroke = on,
            )
        }
        addWordBtn.visibility = if (sectionIdx == 2) View.GONE else View.VISIBLE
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

    // ------------------------------------------------------------------ 词条编辑 BottomSheet

    private fun openWordEditor(existing: WordItem?) {
        val title = if (existing == null) "添加词条" else "编辑词条"
        BottomSheet(activity, title) { sheet, body ->
            val aliases = ArrayList<String>(existing?.aliases.orEmpty())

            val formBox = UiKit.column(activity)
            val confirmBox = UiKit.column(activity).apply { visibility = View.GONE }

            val nameInput = EditText(activity).apply {
                hint = "例如 山谷 Valley"
                textSize = UiKit.FS_BODY
                minHeight = activity.px(46)
                setTextColor(activity.getColor(R.color.ink))
                setHintTextColor(activity.getColor(R.color.muted))
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(activity.px(14), 0, activity.px(14), 0)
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
            val addChipBtn = UiKit.iconButton(activity, "添加别名", R.drawable.ic_plus, sizeDp = 40, iconSizeDp = 18) {}
            val addRow = UiKit.row(activity).apply {
                minimumHeight = activity.px(46)
                background = UiKit.shape(activity, R.color.surface_high, 14, stroke = false)
                setPadding(0, activity.px(2), activity.px(4), activity.px(2))
                addView(draftInput, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(addChipBtn)
            }
            formBox.addView(addRow, UiKit.wide(activity, top = 8))

            val previewRow = UiKit.well(activity, radiusDp = 14).apply {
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
                        background = UiKit.shape(activity, R.color.accent_soft, AlightGlass.PILL_RADIUS_DP, stroke = false)
                        setPadding(activity.px(12), activity.px(6), activity.px(8), activity.px(6))
                        addView(UiKit.label(activity, alias, UiKit.FS_HINT, R.color.accent_ink_soft, bold = true))
                        val rm = UiKit.vectorIcon(activity, R.drawable.ic_close, 14, R.color.accent_ink_soft, "移除 $alias")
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

            val saveBtn = UiKit.pill(activity, if (existing == null) "添加词条" else "保存修改", primary = true, heightDp = 46) {}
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
                    addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                    addView(saveBtn, LinearLayout.LayoutParams(WRAP_CONTENT, activity.px(46)))
                } else {
                    addView(saveBtn, LinearLayout.LayoutParams(0, activity.px(46), 1f))
                }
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
            val addTrigBtn = UiKit.iconButton(activity, "添加场景", R.drawable.ic_plus, sizeDp = 40, iconSizeDp = 18) {}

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
            val addTermBtn = UiKit.iconButton(activity, "添加参考词", R.drawable.ic_plus, sizeDp = 40, iconSizeDp = 18) {}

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
                        background = UiKit.shape(activity, R.color.accent_soft, AlightGlass.PILL_RADIUS_DP, stroke = false)
                        setPadding(activity.px(12), activity.px(6), activity.px(8), activity.px(6))
                        addView(UiKit.label(activity, item, UiKit.FS_HINT, R.color.accent_ink_soft, bold = true))
                        addView(UiKit.vectorIcon(activity, R.drawable.ic_close, 14, R.color.accent_ink_soft), LinearLayout.LayoutParams(activity.px(14), activity.px(14)).apply { marginStart = activity.px(6) })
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

            fun wireInput(input: EditText, btn: View, list: MutableList<String>, wrap: UiKit.ChipFlowLayout) {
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

    private class PendingVH(root: LinearLayout) : RecyclerView.ViewHolder(root)

    private class ContextVH(
        root: LinearLayout,
        val title: TextView,
        val terms: TextView,
    ) : RecyclerView.ViewHolder(root)

    private class WordVH(
        val root: LinearLayout,
        val row: LinearLayout,
        val title: TextView,
        val alias: TextView,
        val chevron: ImageView,
        val recoverBtn: TextView,
        val divider: View,
    ) : RecyclerView.ViewHolder(root) {
        var shapeKey: Int = -1
    }

    private inner class DictAdapter : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
        private fun pendingOffset(): Int = if (sectionIdx == 0 && pendingBox.visibility == View.VISIBLE) 1 else 0
        private fun contentCount(): Int = if (sectionIdx == 1) filteredContexts.size else filteredWords.size

        override fun getItemCount(): Int = pendingOffset() + contentCount()

        override fun getItemViewType(position: Int): Int = when {
            pendingOffset() == 1 && position == 0 -> 0
            sectionIdx == 1 -> 2
            else -> 1
        }

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): RecyclerView.ViewHolder = when (viewType) {
            0 -> {
                pendingBox.layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                PendingVH(pendingBox)
            }
            2 -> {
                val title = UiKit.label(activity, "", UiKit.FS_BODY, R.color.ink, bold = true)
                val terms = UiKit.label(activity, "", UiKit.FS_HINT, R.color.accent_ink_soft).apply {
                    setLineSpacing(0f, 1.35f)
                    setPadding(0, activity.px(5), 0, 0)
                }
                val card = UiKit.card(activity).apply {
                    layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = activity.px(10) }
                    setPadding(activity.px(14), activity.px(13), activity.px(14), activity.px(13))
                    addView(title)
                    addView(terms)
                }
                ContextVH(card, title, terms)
            }
            else -> {
                val root = UiKit.column(activity).apply {
                    layoutParams = RecyclerView.LayoutParams(MATCH_PARENT, WRAP_CONTENT)
                }
                val title = UiKit.label(activity, "", UiKit.FS_LABEL, R.color.ink).apply {
                    typeface = UiKit.weight(500)
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                val alias = UiKit.label(activity, "", UiKit.FS_META, R.color.accent_ink_soft).apply {
                    maxLines = 2
                    ellipsize = TextUtils.TruncateAt.END
                    setPadding(0, activity.px(3), 0, 0)
                }
                val left = UiKit.column(activity).apply {
                    addView(title)
                    addView(alias)
                }
                val chevron = UiKit.vectorIcon(activity, R.drawable.ic_chevron_right, 14, R.color.faint)
                val recoverBtn = UiKit.pill(activity, "恢复", primary = true, heightDp = 32) {}
                val row = UiKit.row(activity).apply {
                    minimumHeight = activity.px(58)
                    setPadding(activity.px(16), activity.px(10), activity.px(14), activity.px(10))
                    addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(10) })
                    addView(chevron)
                    addView(recoverBtn)
                }
                val divider = UiKit.line(activity, startDp = 16)
                root.addView(row)
                root.addView(divider)
                WordVH(root, row, title, alias, chevron, recoverBtn, divider)
            }
        }

        override fun onBindViewHolder(holder: RecyclerView.ViewHolder, position: Int) {
            when (val vh = holder) {
                is PendingVH -> Unit
                is ContextVH -> {
                    val context = filteredContexts[position - pendingOffset()]
                    vh.title.text = "提到：${context.triggers.joinToString("、")}"
                    vh.terms.text = "参考：${context.terms.joinToString("、")}"
                    vh.itemView.setOnClickListener { openContextEditor(context) }
                }
                is WordVH -> {
                    val w = filteredWords[position - pendingOffset()]
                    val ignored = sectionIdx == 2
                    val isFirst = position == pendingOffset()
                    val isLast = position == itemCount - 1
                    val key = (if (isFirst) 1 else 0) or (if (isLast) 2 else 0)
                    if (vh.shapeKey != key) {
                        vh.shapeKey = key
                        vh.row.background = AlightGlass.groupedRowRipple(activity, isFirst, isLast, radiusDp = 22)
                    }
                    vh.divider.visibility = if (isLast) View.GONE else View.VISIBLE
                    vh.title.text = UiKit.highlight(activity, w.canonical, query)
                    if (w.aliasSummary.isNotEmpty()) {
                        vh.alias.visibility = View.VISIBLE
                        vh.alias.text = UiKit.highlight(activity, w.aliasSummary, query)
                    } else {
                        vh.alias.visibility = View.GONE
                    }
                    vh.chevron.visibility = if (ignored) View.GONE else View.VISIBLE
                    vh.recoverBtn.visibility = if (ignored) View.VISIBLE else View.GONE
                    vh.recoverBtn.setOnClickListener {
                        mutate({ Core.setWordState(w.id, "active") }) { err -> showBannerError(err) }
                    }
                    vh.row.setOnClickListener(if (ignored) null else View.OnClickListener { openWordEditor(w) })
                }
            }
        }
    }
}
