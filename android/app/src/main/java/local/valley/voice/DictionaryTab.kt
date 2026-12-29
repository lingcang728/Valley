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

/** 三个分区共用列表，待确认项只在词库顶部显示。 */
class DictionaryTab(
    private val activity: Activity,
    private val store: Store,
    private val io: ExecutorService,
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
        val snippets: List<ContextItem>,
        val suggestions: List<SuggestionItem>,
    )

    private var allWords: List<WordItem> = emptyList()
    private var snippets: List<ContextItem> = emptyList()
    private var allContexts: List<ContextItem> = emptyList()
    private var allSuggestions: List<SuggestionItem> = emptyList()
    private var filteredWords: List<WordItem> = emptyList()
    private var filteredContexts: List<ContextItem> = emptyList()

    private lateinit var searchBar: UiKit.SearchBar
    private lateinit var statusBanner: TextView
    private lateinit var pendingBox: LinearLayout
    private lateinit var addWordBtn: TextView
    private lateinit var sections: Segment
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
            addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
            addWordBtn = UiKit.pill(activity, "添加", primary = true) {
                if (sectionIdx == 3) openSnippet(null) else if (sectionIdx == 1) openContextEditor(null) else openWordEditor(null)
            }.apply {
                val icon = activity.getDrawable(R.drawable.ic_plus)!!.mutate().apply {
                    setBounds(0, 0, activity.px(16), activity.px(16))
                }
                setCompoundDrawablesRelative(icon, null, null, null)
                compoundDrawableTintList = activity.getColorStateList(R.color.primary_ink)
                compoundDrawablePadding = activity.px(5)
            }
            addView(addWordBtn)
        }
        topBar.addView(titleRow)

        searchBar = UiKit.searchBox(activity, "搜索词条或易错写法") { text ->
            query = text.trim()
            onBackStateChanged()
            applyFilter()
        }
        topBar.addView(searchBar.view, UiKit.wide(activity, top = 8))

        sections = Segment(activity, listOf("词库", "场景提示", "已忽略", "快捷短语"), sectionIdx, compact = true) { idx ->
            sectionIdx = idx
            applyFilter()
        }
        topBar.addView(sections, UiKit.wide(activity).apply { topMargin = activity.px(8) })


        statusBanner = UiKit.label(activity, "", UiKit.FS_META, R.color.danger).apply {
            setPadding(activity.px(4), activity.px(6), activity.px(4), 0)
            visibility = View.GONE
        }
        topBar.addView(statusBanner)

        pendingBox = UiKit.column(activity).apply { visibility = View.GONE }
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
                snippets = data.snippets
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
        val items = obj.optJSONArray("snippets") ?: JSONArray()
        val snippets = (0 until items.length()).mapNotNull { i ->
            val item = items.getJSONObject(i)
            if (item.optBoolean("deleted")) return@mapNotNull null
            val tr = item.getJSONArray("triggers")
            ContextItem(item.getString("id"), List(tr.length()) { tr.getString(it) }, listOf(item.getString("expansion")))
        }
        return WordPage(words, contexts, snippets, suggestions)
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
        filteredContexts = (if (sectionIdx == 3) snippets else allContexts).filter { c ->
            q.isEmpty() || c.triggers.any { it.lowercase().contains(q) } || c.terms.any { it.lowercase().contains(q) }
        }
        val visibleCount = if (sectionIdx == 1 || sectionIdx == 3) filteredContexts.size else filteredWords.size
        val hasPending = sectionIdx == 0 && pendingBox.visibility == View.VISIBLE
        searchBar.input.hint = when (sectionIdx) {
            3 -> "搜索快捷短语"
            1 -> "搜索场景或参考词"
            2 -> "搜索已忽略词条"
            else -> "搜索词条或易错写法"
        }
        emptyLabel.text = when {
            q.isNotEmpty() -> "没有匹配的内容"
            sectionIdx == 3 -> "还没有快捷短语，点右上角添加"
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
        if (sections.selectedIndex() != sectionIdx) sections.setSelectedIndex(sectionIdx, true)
        addWordBtn.text = if (sectionIdx == 3) "添加短语" else if (sectionIdx == 1) "添加场景" else "添加词条"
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

    private fun EditText.watch(change: () -> Unit) {
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
            override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = change()
            override fun afterTextChanged(s: Editable?) = Unit
        })
    }

    // 别名、场景触发词和参考词共用编辑规则。保存时也接收还没点加号的输入。
    private inner class Tokens(
        host: LinearLayout, label: String, hint: String, initial: List<String>,
        private val changed: () -> Unit,
    ) {
        val input = UiKit.editorInput(activity, hint)
        private val values = initial.toMutableList()
        private val chips = UiKit.ChipFlowLayout(activity, hGapDp = 6, vGapDp = 6)

        fun result() = editorTokens(values, input.text.toString())

        private fun commit() {
            if (input.text.isBlank()) return
            val next = result()
            values.clear()
            values.addAll(next)
            input.setText("")
            render()
        }

        init {
            host.addView(UiKit.label(activity, label, UiKit.FS_HINT, R.color.muted, bold = true))
            val plus = UiKit.iconButton(activity, "添加$label", R.drawable.ic_plus, sizeDp = 44, iconSizeDp = 18) {
                commit()
                input.requestFocus()
                input.windowInsetsController?.show(android.view.WindowInsets.Type.ime())
            }
            val box = UiKit.row(activity).apply {
                background = UiKit.editorBackground(activity, false)
                setPadding(0, 0, activity.px(3), 0)
                addView(input, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(plus)
            }
            input.background = null
            input.setOnFocusChangeListener { _, focused -> box.background = UiKit.editorBackground(activity, focused) }
            input.imeOptions = EditorInfo.IME_ACTION_DONE
            input.setOnEditorActionListener { _, action, event ->
                val enter = action == EditorInfo.IME_ACTION_DONE ||
                    (event?.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN)
                if (enter && input.text.isNotBlank()) {
                    commit()
                    true
                } else false
            }
            plus.alpha = 0.55f
            input.watch {
                plus.alpha = if (input.text.isBlank()) 0.55f else 1f
                changed()
            }
            host.addView(box, UiKit.wide(activity, top = 7))
            host.addView(chips, UiKit.wide(activity, top = 8))
            render()
        }

        private fun render() {
            chips.removeAllViews()
            for (value in values) {
                chips.addView(UiKit.row(activity).apply {
                    background = UiKit.shape(activity, R.color.accent_soft, 18, false)
                    val text = UiKit.textAction(activity, value, R.color.accent_ink_soft) {
                        // 切换编辑目标前保留当前草稿。
                        commit()
                        values.remove(value)
                        input.setText(value)
                        input.requestFocus()
                        input.setSelection(value.length)
                        input.windowInsetsController?.show(android.view.WindowInsets.Type.ime())
                        render()
                    }
                    text.maxWidth = activity.resources.displayMetrics.widthPixels - activity.px(98)
                    text.maxLines = 1
                    text.ellipsize = TextUtils.TruncateAt.END
                    text.setPadding(activity.px(12), 0, activity.px(2), 0)
                    text.contentDescription = "编辑$value"
                    addView(text)
                    addView(UiKit.iconButton(activity, "移除$value", R.drawable.ic_close, sizeDp = 34, iconSizeDp = 14) {
                        values.remove(value)
                        render()
                        changed()
                    })
                })
            }
            chips.visibility = if (values.isEmpty()) View.GONE else View.VISIBLE
        }
    }

    private inner class Editor(private val sheet: BottomSheet, val body: LinearLayout) {
        val save = UiKit.pill(activity, "保存", primary = true, heightDp = 38) {}
        private val message = UiKit.label(activity, "", UiKit.FS_HINT, R.color.danger).apply {
            visibility = View.GONE
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        }
        private var saving = false

        fun error(text: String = "") {
            message.text = text
            message.visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
            if (text.isNotEmpty()) message.post {
                message.requestRectangleOnScreen(android.graphics.Rect(0, 0, message.width, message.height))
            }
        }

        fun submit(op: () -> String) {
            if (saving) return
            saving = true
            sheet.setLocked(true)
            save.isEnabled = false
            save.text = "保存中"
            mutate(op) { err ->
                saving = false
                sheet.setLocked(false)
                save.isEnabled = true
                save.text = "保存"
                if (err.isEmpty()) sheet.dismiss() else error(err)
            }
        }

        fun finish(
            focus: EditText?, dirty: () -> Boolean,
            deleteMessage: String? = null, delete: (() -> String)? = null, ignore: (() -> String)? = null,
        ) {
            sheet.editor(save, focus, dirty)
            body.addView(message, UiKit.wide(activity, top = 8))
            if (deleteMessage == null || delete == null) return
            body.addView(UiKit.row(activity).apply {
                if (ignore != null) addView(UiKit.textAction(activity, "移到已忽略") {
                    if (!saving) BottomSheet.showConfirm(activity, "忽略这个词条？",
                        "可在「已忽略」中恢复。未保存的修改将丢弃。", "忽略", danger = false) { submit(ignore) }
                })
                addView(View(activity), LinearLayout.LayoutParams(0, 1, 1f))
                addView(UiKit.textAction(activity, "删除", R.color.danger) {
                    if (!saving) BottomSheet.showConfirm(activity, "确认删除？", deleteMessage, "删除") { submit(delete) }
                })
            }, UiKit.wide(activity, top = 14))
        }
    }

    private fun openWordEditor(existing: WordItem?) {
        BottomSheet(activity, if (existing == null) "添加词条" else "编辑词条") { sheet, body ->
            val editor = Editor(sheet, body)
            val original = existing?.canonical.orEmpty()
            val name = UiKit.editorInput(activity, "例如 山谷 Valley", original)
            name.imeOptions = EditorInfo.IME_ACTION_NEXT
            body.addView(UiKit.label(activity, "正确写法", UiKit.FS_HINT, R.color.muted, bold = true))
            body.addView(name, UiKit.wide(activity, top = 7, bottom = 18))
            val aliases = Tokens(body, "容易听成", "添加易错写法（选填）", existing?.aliases.orEmpty()) { editor.error() }
            name.watch { editor.error() }
            name.setOnEditorActionListener { _, action, _ ->
                action == EditorInfo.IME_ACTION_NEXT && aliases.input.requestFocus()
            }
            editor.save.setOnClickListener {
                val canonical = name.text.toString().trim()
                val list = aliases.result()
                when {
                    canonical.isEmpty() -> { name.requestFocus(); editor.error("请填写正确写法") }
                    allWords.any { it.id != existing?.id && it.canonical.equals(canonical, true) } ->
                        editor.error("已有同名词条，请更换写法")
                    list.any { it.equals(canonical, true) } -> editor.error("请移除与正确写法相同的别名")
                    else -> editor.submit {
                        Core.saveWord(canonical, JSONArray(list).toString(), existing?.state ?: "active", existing?.id.orEmpty())
                    }
                }
            }
            editor.finish(
                focus = if (existing == null) name else null,
                dirty = { name.text.toString().trim() != original || aliases.result() != existing?.aliases.orEmpty() },
                deleteMessage = existing?.let { "将从所有设备的词典中删除「${it.canonical}」。" },
                delete = existing?.let { { Core.deleteWord(it.id) } },
                ignore = existing?.let { { Core.setWordState(it.id, "ignored") } },
            )
        }.show()
    }

    private fun openSnippet(existing: ContextItem?) {
        BottomSheet(activity, "快捷短语") { sheet, body ->
            val editor = Editor(sheet, body)
            val triggers = Tokens(body, "整句口令", "例如 我的邮箱", existing?.triggers.orEmpty()) { editor.error() }
            val original = existing?.terms?.firstOrNull().orEmpty()
            val text = UiKit.editorInput(activity, "展开正文", original).apply {
                setSingleLine(false)
                minLines = 4
                gravity = Gravity.TOP
            }
            body.addView(text, UiKit.wide(activity))
            editor.save.setOnClickListener {
                val tr = triggers.result()
                val value = text.text.toString()
                if (tr.isEmpty() || value.isBlank()) editor.error("请填写整句口令和正文")
                else editor.submit { Core.saveSnippet(existing?.id.orEmpty(), JSONArray(tr).toString(), value) }
            }
            editor.finish(
                focus = if (existing == null) triggers.input else null,
                dirty = { triggers.result() != existing?.triggers.orEmpty() || text.text.toString() != original },
                deleteMessage = existing?.let { "将从所有设备删除这条快捷短语。" },
                delete = existing?.let { { Core.saveSnippet(it.id, "[]", "") } },
            )
        }.show()
    }

    private fun openContextEditor(existing: ContextItem?) {
        BottomSheet(activity, if (existing == null) "添加场景" else "编辑场景") { sheet, body ->
            val editor = Editor(sheet, body)
            val triggers = Tokens(body, "提到这些话题时", "例如 前端开发", existing?.triggers.orEmpty()) { editor.error() }
            body.addView(View(activity), UiKit.wide(activity).apply { height = activity.px(18) })
            val terms = Tokens(body, "优先参考这些词", "例如 React、Alight", existing?.terms.orEmpty()) { editor.error() }
            editor.save.setOnClickListener {
                val tr = triggers.result()
                val tm = terms.result()
                when {
                    tr.isEmpty() -> { triggers.input.requestFocus(); editor.error("请填写触发词") }
                    tm.isEmpty() -> { terms.input.requestFocus(); editor.error("请填写参考词") }
                    else -> editor.submit {
                        Core.saveContextGroup(existing?.id.orEmpty(), JSONArray(tr).toString(), JSONArray(tm).toString())
                    }
                }
            }
            editor.finish(
                focus = if (existing == null) triggers.input else null,
                dirty = { triggers.result() != existing?.triggers.orEmpty() || terms.result() != existing?.terms.orEmpty() },
                deleteMessage = existing?.let { "将从所有设备删除这组场景提示。" },
                delete = existing?.let { { Core.deleteContextGroup(it.id) } },
            )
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
        val chevron: ImageView,
        val recoverBtn: TextView,
        val divider: View,
    ) : RecyclerView.ViewHolder(root) {
        var shapeKey: Int = -1
    }

    private inner class DictAdapter : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
        private fun pendingOffset(): Int = if (sectionIdx == 0 && pendingBox.visibility == View.VISIBLE) 1 else 0
        private fun contentCount(): Int = if (sectionIdx == 1 || sectionIdx == 3) filteredContexts.size else filteredWords.size

        override fun getItemCount(): Int = pendingOffset() + contentCount()

        override fun getItemViewType(position: Int): Int = when {
            pendingOffset() == 1 && position == 0 -> 0
            sectionIdx == 1 || sectionIdx == 3 -> 2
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
                val chevron = UiKit.vectorIcon(activity, R.drawable.ic_chevron_right, 14, R.color.faint)
                val recoverBtn = UiKit.pill(activity, "恢复", primary = true, heightDp = 32) {}
                val row = UiKit.row(activity).apply {
                    minimumHeight = activity.px(58)
                    setPadding(activity.px(16), activity.px(10), activity.px(14), activity.px(10))
                    addView(title, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = activity.px(10) })
                    addView(chevron)
                    addView(recoverBtn)
                }
                val divider = UiKit.line(activity, startDp = 16)
                root.addView(row)
                root.addView(divider)
                WordVH(root, row, title, chevron, recoverBtn, divider)
            }
        }

        override fun onBindViewHolder(holder: RecyclerView.ViewHolder, position: Int) {
            when (val vh = holder) {
                is PendingVH -> Unit
                is ContextVH -> {
                    val context = filteredContexts[position - pendingOffset()]
                    vh.title.text = if (sectionIdx == 3) context.triggers.joinToString("、") else "提到：${context.triggers.joinToString("、")}"
                    vh.terms.text = if (sectionIdx == 3) context.terms.firstOrNull() else "参考：${context.terms.joinToString("、")}"
                    vh.itemView.setOnClickListener { if (sectionIdx == 3) openSnippet(context) else openContextEditor(context) }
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

internal fun editorTokens(saved: List<String>, draft: String): List<String> =
    (saved + draft.split(',', '，', '、', '\n', ';', '；').map { it.trim() })
        .filter { it.isNotEmpty() }.distinctBy { it.lowercase() }
