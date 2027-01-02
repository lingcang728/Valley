package local.valley.voice.ime

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.RectF
import android.graphics.drawable.TransitionDrawable
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import local.valley.voice.Page
import local.valley.voice.R
import local.valley.voice.UiKit
import local.valley.voice.VoiceService
import local.valley.voice.px

/** 把各个零件拼成一块键盘：顶上工具栏 / 候选 / 提示三选一，下面按键或某个面板，说话时盖上录音胶囊。 */
@SuppressLint("ViewConstructor")
class Board(context: Context, private val prefs: ImePrefs, blurred: Boolean, page: Page?, blind: Boolean, private val on: Actions) : FrameLayout(context), KeyPad.Host, ToolBar.Host, VoiceCapsule.Host, AnswerCard.Host {
    interface Actions {
        fun digit(d: Char)
        fun type(text: String)
        fun space()
        fun delete()

        /** 光标前面的全删掉；[back] 是把刚删的放回来。 */
        fun wipe(back: Boolean): Boolean
        fun pick(count: Int): Int
        fun picked(cut: Boolean)
        fun enter()
        fun switchMode(next: ValleyIme.Mode?)
        fun openApp()
        fun startVoice()
        fun primeVoice(on: Boolean)
        fun finishVoice(job: Int)
        fun cancelVoice()
        /** 光标挪到离起点 [steps] 个字的地方，0 是起点。返回真正到了第几个，空是挪不了。 */
        fun moveCursor(steps: Int): Int?
        fun cursorDone()
        fun paste()
        fun tidy()
        fun clips(back: () -> Unit): View
        fun hide()
        fun copy(text: String)

        /** 选了一个英文候选，换掉光标前打到一半的词。 */
        fun word(text: String)
        fun edit(e: Sheet.Edit, selecting: Boolean)
    }

    private var mode = ValleyIme.Mode.NINE
    private var enter = "换行"
    private var now = Composition()

    /** 正在换首选里的第几个词，-1 是没在换；[swaps] 是能换成的。 */
    private var fixing = -1
    private var swaps: List<String> = emptyList()

    /** 英文 26 键正打着的词能补成哪些；字已经在输入框里，不点就什么都不变。 */
    private var hints: List<String> = emptyList()

    /** 0 小写，1 下一个字母大写，2 锁定大写。 */
    private var shift = 0
    private var shiftAt = 0L
    private var ground = Glass.Backdrop(context, blurred, page, blind)

    // ------------------------------------------------------------------ 候选

    private val pinyin = UiKit.label(context, "", UiKit.FS_META, R.color.muted).apply {
        setPadding(context.px(21), context.px(5), 0, 0)
        isSingleLine = true
        ellipsize = TextUtils.TruncateAt.START
    }
    private val strip = Cells(context, 0) { i -> if (now.active) Pinyin.select(i, now.input) else hints.getOrNull(i)?.let(on::word) }.apply {
        lead = true
        hold = ::forget
    }
    private val stripView = RecyclerView(context).apply {
        layoutManager = LinearLayoutManager(context, RecyclerView.HORIZONTAL, false)
        adapter = strip
        itemAnimator = null
        // 点的时候手指难免带一点横移，别当成要滑动，不然这一下就没选上。
        setScrollingTouchSlop(RecyclerView.TOUCH_SLOP_PAGING)
        overScrollMode = OVER_SCROLL_NEVER
    }
    private val grid = Cells(context, 48) { if (fixing >= 0) Pinyin.swap(fixing, it, now.input) else Pinyin.select(it, now.input) }.apply {
        lead = true
        hold = { i -> fixing < 0 && forget(i) }
    }
    /** 每个词占几份（一行六份）：按长短分，排不满的那行由最后一个词撑满，棋盘线才是齐的。 */
    private var spans = IntArray(0)
    private fun spread(items: List<String>) {
        val out = IntArray(items.size)
        var used = 0
        items.forEachIndexed { i, s ->
            val need = if (s.length <= 3 || s[0].isSurrogate()) 2 else if (s.length <= 7) 3 else 6
            if (used + need > 6) {
                out[i - 1] += 6 - used
                used = 0
            }
            out[i] = need
            used = (used + need) % 6
        }
        spans = out
    }
    private val gridView = RecyclerView(context).apply {
        layoutManager = GridLayoutManager(context, 6).apply {
            spanSizeLookup = object : GridLayoutManager.SpanSizeLookup() {
                override fun getSpanSize(position: Int) = spans.getOrElse(position) { 2 }
            }
        }
        adapter = grid
        addItemDecoration(Lines(context, true))
        itemAnimator = null
        overScrollMode = OVER_SCROLL_NEVER
    }

    /** 展开后最上面一行：首选那句拆成词，点哪个就只换哪个。候选条上不拆，点一下就是整句上屏。 */
    private val words: Cells = Cells(context, 0) { i -> fix(if (fixing == i) -1 else i) }.apply { tiled = true }
    private val wordView = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(UiKit.label(context, "换词", UiKit.FS_META, R.color.muted).apply { setPadding(context.px(14), 0, context.px(6), 0) })
        addView(RecyclerView(context).apply {
            layoutManager = LinearLayoutManager(context, RecyclerView.HORIZONTAL, false)
            adapter = words
            itemAnimator = null
            setScrollingTouchSlop(RecyclerView.TOUCH_SLOP_PAGING)
            overScrollMode = OVER_SCROLL_NEVER
        }, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
    }
    private val sounds: Cells = Cells(context, 0, 17f) { i -> sounds().getOrNull(i)?.let(Pinyin::read) }.apply { ink = R.color.accent_ink_soft }
    private fun sounds() = now.readings
    private val soundView = RecyclerView(context).apply {
        layoutManager = LinearLayoutManager(context, RecyclerView.HORIZONTAL, false)
        adapter = sounds
        addItemDecoration(Lines(context, false))
        itemAnimator = null
        overScrollMode = OVER_SCROLL_NEVER
    }

    /** 展开的候选：细线分格，像一张棋盘；最下一行选读音，收起和删除单独站在右边，不压字。 */
    private val moreView = LinearLayout(context).apply {
        visibility = GONE
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            foreground = Lines.frame(context)
            addView(wordView, LinearLayout.LayoutParams(MATCH_PARENT, context.px(48)))
            addView(gridView, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(soundView, LinearLayout.LayoutParams(MATCH_PARENT, context.px(46)))
        }, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            val glass = Glass(context)
            addView(Parts.icon(context, R.drawable.ic_chevron_down, "收起候选") { expand(false) }.apply {
                rotation = 180f
                (this as ImageView).scaleType = ImageView.ScaleType.CENTER
                background = glass.plate(KeyPad.RADIUS)
            }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(Parts.eraser(context) { on.delete() }.apply {
                background = glass.plate(KeyPad.RADIUS)
                (this as ImageView).scaleType = ImageView.ScaleType.CENTER
                setPadding(0, 0, 0, 0)
            }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 2f).apply { topMargin = context.px(8) })
        }, LinearLayout.LayoutParams(context.px(56), MATCH_PARENT).apply { marginStart = context.px(8) })
    }
    private val expand = Parts.icon(context, R.drawable.ic_chevron_down, "展开候选") { expand(true) }
    private val strips = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(stripView, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { marginStart = context.px(8) })
        addView(expand, LinearLayout.LayoutParams(context.px(48), MATCH_PARENT))
    }
    private val candidates = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        addView(pinyin, LinearLayout.LayoutParams(MATCH_PARENT, context.px(24)))
        addView(strips, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }

    // ------------------------------------------------------------------ 提示

    private val noticeText = UiKit.label(context, "", UiKit.FS_BODY, R.color.ink).apply {
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.END
    }
    private val noticeAction = UiKit.textAction(context, "", R.color.accent_ink_soft).apply { textSize = UiKit.FS_BODY }
    private var noticeClose: (() -> Unit)? = null
    private val notice = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(context.px(14), 0, context.px(2), 0)
        addView(noticeText, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(noticeAction, LinearLayout.LayoutParams(WRAP_CONTENT, context.px(44)))
        addView(Parts.icon(context, R.drawable.ic_close, "关闭提示") {
            noticeClose?.invoke()
            hideNotice()
        }, LinearLayout.LayoutParams(context.px(44), MATCH_PARENT))
        isClickable = true
        visibility = GONE
    }
    private val hideNotice = Runnable { hideNotice() }

    /** 往左选字时的「松手删几个字」：一小块提示，摆在工具栏中间空着的地方，别的图标不动。 */
    private val chip = UiKit.numLabel(context, "", 15f, R.color.ink).apply {
        gravity = Gravity.CENTER
        isSingleLine = true
        setPadding(context.px(15), 0, context.px(15), 0)
        background = Parts.ground(context, 20)
        visibility = GONE
    }

    fun chip(text: String) {
        hideNotice()
        hideClip()
        val fresh = chip.visibility != VISIBLE
        chip.text = text
        chip.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.makeMeasureSpec(context.px(38), MeasureSpec.EXACTLY))
        // 空的地方放得下就待在那儿；工具摆得多、放不下，就让工具先淡掉。
        val gap = tools.gap
        val fits = chip.measuredWidth <= gap.width
        tools.animate().alpha(if (fits) 1f else 0f).setDuration(120).start()
        chip.translationX = (if (fits) (gap.left + gap.right - tools.width) / 2f else 0f)
        chip.animate().cancel()
        if (fresh) {
            chip.visibility = VISIBLE
            chip.alpha = 0f
            chip.scaleX = 0.8f
            chip.scaleY = 0.8f
        }
        chip.animate().alpha(1f).scaleX(1f).scaleY(1f).setDuration(200).setInterpolator(Parts.SPRING).withEndAction(null).start()
    }

    /** 刚复制的东西：摆在工具栏中间，点一下就写进去，不挡旁边的工具。 */
    private val clipText = UiKit.label(context, "", UiKit.FS_META, R.color.ink).apply {
        isSingleLine = true
        ellipsize = TextUtils.TruncateAt.END
    }
    private val clipIcon = ImageView(context).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        clipToOutline = true
    }
    private val clipChip = LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(context.px(10), 0, context.px(14), 0)
        background = Parts.ground(context, 20)
        addView(clipIcon, LinearLayout.LayoutParams(context.px(20), context.px(20)).apply { marginEnd = context.px(7) })
        addView(clipText, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        UiKit.pressFeedback(this)
        visibility = GONE
    }
    private val hideClip = Runnable { hideClip() }

    fun clip(text: String, picture: android.graphics.Bitmap?, run: () -> Unit) {
        val gap = tools.gap
        // 工具摆得多、中间放不下几个字，就不硬挤。
        if (gap.width < context.px(84) || tools.visibility != VISIBLE || chip.visibility == VISIBLE) return
        clipText.text = text
        clipChip.contentDescription = "粘贴 $text"
        val side = context.px(if (picture != null) 26 else 18)
        clipIcon.layoutParams = clipIcon.layoutParams.apply { width = side; height = side }
        if (picture != null) {
            clipIcon.background = UiKit.shape(context, R.color.surface_high, 7, stroke = false)
            clipIcon.setImageBitmap(picture)
        } else {
            clipIcon.background = null
            clipIcon.setImageDrawable(context.getDrawable(R.drawable.ic_clipboard)?.mutate()?.apply { setTint(context.getColor(R.color.ink)) })
        }
        clipText.maxWidth = gap.width - side - context.px(7 + 24 + 8)
        clipChip.translationX = (gap.left + gap.right - tools.width) / 2f
        clipChip.setOnClickListener {
            Feel.function(it)
            hideClip()
            run()
        }
        removeCallbacks(hideClip)
        clipChip.animate().cancel()
        clipChip.visibility = VISIBLE
        clipChip.alpha = 0f
        clipChip.scaleX = 0.85f
        clipChip.scaleY = 0.85f
        clipChip.animate().alpha(1f).scaleX(1f).scaleY(1f).setDuration(200).setInterpolator(Parts.SPRING).withEndAction(null).start()
        postDelayed(hideClip, 15_000)
    }

    fun hideClip() {
        removeCallbacks(hideClip)
        if (clipChip.visibility != VISIBLE) return
        clipChip.animate().cancel()
        clipChip.animate().alpha(0f).setDuration(130).setInterpolator(Parts.LEAVE).withEndAction { clipChip.visibility = GONE }.start()
    }

    fun hideChip() {
        if (chip.visibility != VISIBLE) return
        tools.animate().alpha(1f).setDuration(160).start()
        chip.animate().cancel()
        chip.animate().alpha(0f).scaleX(0.85f).scaleY(0.85f).setDuration(130).setInterpolator(Parts.LEAVE).withEndAction { chip.visibility = GONE }.start()
    }

    // ------------------------------------------------------------------ 按键和面板

    private val nine = KeyPad(context, Layouts.GRID, this)
    private val qwerty = KeyPad(context, Layouts.QWERTY, this)
    private val tools = ToolBar(context, prefs, this)
    private val emoji by lazy { PickPanel(context, Picks.EMOJI.groups, { Layouts.common(faces(), prefs.often("emoji"), Picks.EMOJI.groups[0].items) }, { put("emoji", it) }, ::closeSheet, { on.delete() }, tones = Picks.EMOJI.tones) }
    private val symbols by lazy { PickPanel(context, Picks.SYMBOLS, { Layouts.common(marks(), prefs.often("symbols"), listOf("@", "#")) }, { put("symbols", it) }, ::closeSheet, { on.delete() }, "表情" to { openSheet(emoji) }) }

    /** 按住表情键、标点键展开的那十六格，「更多」的第一屏也照着它摆。 */
    private fun faces() = Layouts.faces(prefs.often("emoji"))
    private fun marks() = Layouts.marks(prefs.often("symbols", 1.5f)) { prefs.score("symbols", it) }

    /** 打一个表情或符号，并记下用过它。 */
    private fun put(kind: String, s: String) {
        on.type(s)
        prefs.used(kind, s)
        if (s !in Layouts.PAIRS) return
        // 光标留在一对中间，接着打就行。
        if (on.moveCursor(0) != null) on.moveCursor(-1)
        on.cursorDone()
    }

    private val pads = FrameLayout(context).apply {
        clipChildren = false
        addView(nine, LayoutParams(MATCH_PARENT, MATCH_PARENT))
        addView(qwerty, LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }
    private val area = FrameLayout(context).apply {
        clipChildren = false
        setPadding(context.px(3), 0, context.px(3), 0)
        clipToPadding = false
        addView(pads, LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }
    private val bar = FrameLayout(context).apply {
        setPadding(context.px(3), 0, context.px(3), 0)
        addView(tools, LayoutParams(MATCH_PARENT, MATCH_PARENT))
        addView(candidates, LayoutParams(MATCH_PARENT, MATCH_PARENT))
        addView(chip, LayoutParams(WRAP_CONTENT, context.px(38), Gravity.CENTER))
        addView(clipChip, LayoutParams(WRAP_CONTENT, context.px(38), Gravity.CENTER))
        addView(notice, LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }
    private val column = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, context.px(BAR)))
        addView(area, LinearLayout.LayoutParams(MATCH_PARENT, padHeight()))
    }
    /** 单手时空出来的那一侧：换边、回到全尺寸。 */
    private val handy = LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER
        visibility = GONE
        addView(Parts.round(context, R.drawable.ic_resize, "回到全尺寸") {
            prefs.hand = 0
            retune()
        }, LinearLayout.LayoutParams(context.px(44), context.px(44)))
        addView(Parts.round(context, R.drawable.ic_chevron_left, "换到另一只手") {
            prefs.hand = -prefs.hand
            retune()
        }, LinearLayout.LayoutParams(context.px(44), context.px(44)).apply { topMargin = context.px(22) })
    }

    /** 工具箱、表情这些整面板放在这里，打开时按键那层淡掉。 */
    private val holder = FrameLayout(context).apply { visibility = GONE }
    private val capsule = VoiceCapsule(context, this)
    private val flight = Flight(this, capsule)

    /** 光标在屏幕上的位置，应用不报就是空。 */
    var caret: RectF? = null
    private val answer = AnswerCard(this, this)
    private var sizer: SizeOverlay? = null

    init {
        clipChildren = false
        clipToPadding = false
        column.clipChildren = false
        background = ground
        addView(column, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(moreView)
        addView(handy)
        addView(holder)
        addView(capsule)
        Feel.level = prefs.feel
        Feel.pulsing = prefs.pulse
        Feel.sounding = prefs.sound
        resize()
        setOnApplyWindowInsetsListener { v, insets ->
            val bars = insets.getInsets(WindowInsets.Type.navigationBars() or WindowInsets.Type.mandatorySystemGestures())
            v.setPadding(bars.left.coerceAtMost(context.px(48)), 0, bars.right.coerceAtMost(context.px(48)), bars.bottom + context.px(4))
            insets
        }
        retune()
        compose(Composition())
    }

    /** 四行键的总高：按用户调的比例来，再矮的屏幕（横屏）也给上面留一半。 */
    private fun padHeight(): Int {
        val screen = context.resources.displayMetrics.heightPixels
        return minOf(context.px(ROW) * KeyPad.ROWS * prefs.height / 100, screen / 2 - context.px(BAR))
    }

    /** 按设置重新摆：高度、四边让出的空、单手、工具栏。 */
    private fun retune() {
        capsule.particles = prefs.particles
        tools.rebuild()
        val h = padHeight()
        val hand = context.px(ImePrefs.HAND_DP)
        val left = context.px(prefs.left) + if (prefs.hand > 0) hand else 0
        val right = context.px(prefs.right) + if (prefs.hand < 0) hand else 0
        column.setPadding(left, 0, right, context.px(prefs.lift))
        area.layoutParams = area.layoutParams.apply { height = h }
        val all = h + context.px(BAR) + context.px(prefs.lift)
        moreView.layoutParams = LayoutParams(MATCH_PARENT, h + context.px(BAR - 26)).apply { setMargins(left + context.px(8), context.px(26), right + context.px(8), 0) }
        for (v in listOf(holder, capsule)) v.layoutParams = LayoutParams(MATCH_PARENT, all)
        (holder.getChildAt(0) as? PickPanel)?.let { it.layoutParams = LayoutParams(MATCH_PARENT, MATCH_PARENT).apply(::seat) }
        sizer?.let {
            it.layoutParams = LayoutParams(MATCH_PARENT, all)
            it.invalidate()
        }
        handy.visibility = if (prefs.hand == 0) GONE else VISIBLE
        handy.layoutParams = LayoutParams(hand, all, if (prefs.hand > 0) Gravity.START else Gravity.END)
        handy.getChildAt(1).rotation = if (prefs.hand > 0) 0f else 180f
    }

    // ------------------------------------------------------------------ 状态

    fun layout(mode: ValleyIme.Mode, enter: String) {
        if (mode != this.mode) shift = 0
        this.mode = mode
        this.enter = enter
        expand(false)
        render()
    }

    fun compose(next: Composition) {
        val turned = next.active != now.active
        now = next
        if (next.active) hints = emptyList()
        val fixed = fixing >= 0
        fixing = -1
        swaps = emptyList()
        fillStrip()
        if (fixed) expand(false)
        if (moreView.visibility == VISIBLE) {
            if (next.active) fillGrid() else expand(false)
        }
        if (next.active) {
            hideNotice()
            hideChip()
        }
        showBar()
        if (mode == ValleyIme.Mode.NINE) {
            // 键面只在开始拼、拼完时变，打字途中不重建。
            if (turned || nine.keys.isEmpty()) render()
        }
    }

    fun suggest(words: List<String>) {
        if (now.active || words == hints) return
        hints = words
        fillStrip()
        if (words.isNotEmpty()) hideChip()
        showBar()
    }

    /** 长按候选：选错过、记住了的词让它忘掉。没学过的词不管，松手照常上屏。 */
    private fun forget(i: Int): Boolean {
        val word = now.candidates.getOrNull(i) ?: return false
        if (!now.active || !Pinyin.knows(word)) return false
        Pinyin.forget(word) {
            val told = "已忘掉「$word」"
            pinyin.text = told
            postDelayed({ if (pinyin.text == told) pinyin.text = now.pinyin }, 1600)
        }
        return true
    }

    /** 整句多半只错一个词：展开后点哪个，格子里就是它的替换词，别的词不动；换完收起，整句等着上屏。 */
    private fun fix(word: Int) {
        if (word < 0) {
            fixing = -1
            swaps = emptyList()
            return fillGrid()
        }
        val at = now
        Pinyin.swaps(word) { got ->
            if (at !== now || got.isEmpty() || moreView.visibility != VISIBLE) return@swaps
            fixing = word
            swaps = got
            fillGrid()
        }
    }

    private fun fillStrip() {
        pinyin.text = now.pinyin
        // 英文没有拼音，这一行收掉，候选在整条里上下居中。
        pinyin.visibility = if (now.active) VISIBLE else GONE
        // 空格不会替用户选英文候选，所以也不把头一个标成首选。
        strip.lead = now.active
        strip.set(if (now.active) now.candidates else hints)
        stripView.scrollToPosition(0)
        expand.visibility = if (now.active) VISIBLE else GONE
    }

    /** 顶上那条：提示最先，其次候选，都没有才是工具栏。 */
    private fun showBar() {
        val words = now.active || hints.isNotEmpty()
        val told = notice.visibility == VISIBLE
        candidates.visibility = if (words && !told) VISIBLE else INVISIBLE
        tools.visibility = if (words || told) INVISIBLE else VISIBLE
        if (words || told) hideClip()
    }

    private fun render() {
        val q = mode == ValleyIme.Mode.QWERTY
        qwerty.visibility = if (!q) GONE else if (moreView.visibility == VISIBLE) INVISIBLE else VISIBLE
        nine.visibility = if (q) GONE else if (moreView.visibility == VISIBLE) INVISIBLE else VISIBLE
        when (mode) {
            ValleyIme.Mode.NINE -> {
                nine.keys = Layouts.nine(enter, now.active)
            }
            ValleyIme.Mode.NUMBERS -> {
                nine.keys = Layouts.numbers(enter)
            }
            ValleyIme.Mode.QWERTY -> {
                qwerty.keys = Layouts.qwerty(enter, shift > 0)
                qwerty.lit = if (shift == 2) "shift" else ""
            }
        }
    }

    private fun expand(on: Boolean) {
        fixing = -1
        swaps = emptyList()
        if (on) fillGrid()
        moreView.visibility = if (on) VISIBLE else GONE
        // 展开后首行就是这些词，上面那条不用再摆一遍。
        strips.visibility = if (on) INVISIBLE else VISIBLE
        nine.visibility = if (mode == ValleyIme.Mode.QWERTY) GONE else if (on) INVISIBLE else VISIBLE
        qwerty.visibility = if (mode != ValleyIme.Mode.QWERTY) GONE else if (on) INVISIBLE else VISIBLE
    }

    private fun fillGrid() {
        words.set(now.words)
        words.chosen = fixing
        wordView.visibility = if (now.words.isEmpty()) GONE else VISIBLE
        if (fixing >= 0) {
            spread(swaps)
            grid.set(swaps)
            gridView.scrollToPosition(0)
            soundView.visibility = GONE
            return
        }
        spread(now.candidates)
        grid.set(now.candidates)
        gridView.scrollToPosition(0)
        sounds.set(now.readings)
        soundView.scrollToPosition(0)
        soundView.visibility = if (now.readings.isEmpty()) GONE else VISIBLE
    }

    /** 从下面浮上来；打开途中再点别的，直接接着变。 */
    private fun openSheet(v: View) {
        if (now.active) Pinyin.clear()
        holder.animate().cancel()
        holder.removeAllViews()
        // 「更多」和按键占同一块地方：让出的边、单手模式都跟着走，格子才对得上。
        val same = v as? PickPanel
        holder.addView(v, LayoutParams(MATCH_PARENT, MATCH_PARENT).apply { if (same != null) seat(this) })
        same?.open()
        // 按键淡出和面板淡入同时走，中间不会空一下。
        column.animate().alpha(0f).setDuration(80).start()
        handy.alpha = if (same != null) 1f else 0f
        if (holder.visibility == VISIBLE && holder.alpha == 1f) return
        holder.visibility = VISIBLE
        holder.alpha = 0f
        // 格子原地接上，不往上浮。
        holder.translationY = if (same != null) 0f else context.px(16).toFloat()
        holder.animate().alpha(1f).translationY(0f).setDuration(if (same != null) 110 else 170).setInterpolator(Parts.SPRING).withEndAction(null).start()
    }

    private fun seat(p: LayoutParams) = p.setMargins(column.paddingLeft, 0, column.paddingRight, column.paddingBottom)

    /** 键盘闲下来先把表情面板摆好，第一次点开就不用现搭。 */
    fun warm() {
        if (emoji.isLaidOut || emoji.parent != null || width == 0) return
        emoji.open()
        val w = width - column.paddingLeft - column.paddingRight
        val h = holder.layoutParams.height - column.paddingBottom
        emoji.measure(MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY))
        emoji.layout(0, 0, w, h)
    }

    /** 换一片玻璃底：页面颜色变了、系统虚化开关变了。新的盖着旧的淡入。 */
    fun frost(blurred: Boolean, page: Page?, blind: Boolean) {
        val next = Glass.Backdrop(context, blurred, page, blind)
        background = TransitionDrawable(arrayOf(ground, next)).apply { startTransition(160) }
        ground = next
        postDelayed({ if (ground === next) background = next }, 200)
    }

    /** 正在拼、正在点、开着面板或提示：这时不换深浅。 */
    val busy get() = now.active || nine.touched || qwerty.touched || holder.visibility == VISIBLE || notice.visibility == VISIBLE || chip.visibility == VISIBLE || sizer != null || answer.shown

    /** 展开的一层等着点选时，点上面的栏就是不选了。 */
    override fun dispatchTouchEvent(e: MotionEvent): Boolean {
        if (e.actionMasked == MotionEvent.ACTION_DOWN && e.y < bar.bottom && (nine.dismiss() || qwerty.dismiss())) {
            Feel.function(this)
            return true
        }
        if (e.actionMasked == MotionEvent.ACTION_DOWN) nudge = aimed(e.y)
        if (nudge == 0f) return super.dispatchTouchEvent(e)
        e.offsetLocation(0f, nudge)
        return super.dispatchTouchEvent(e).also { e.offsetLocation(0f, -nudge) }
    }

    /** 这次触摸要挪多少才落在候选上。 */
    private var nudge = 0f

    /** 候选只有 38dp 高，点偏一点就成了按下面的 ABC，多出一个字母。上面的拼音行、下面和按键之间的缝都算点候选。 */
    private fun aimed(y: Float): Float {
        if (candidates.visibility != VISIBLE || strips.visibility != VISIBLE || holder.visibility == VISIBLE || capsule.visibility == VISIBLE || sizer != null) return 0f
        val top = bar.top + strips.top
        val end = bar.top + strips.bottom
        return if (y >= bar.top && y < top || y >= end && y < end + context.px(12)) (top + end) / 2f - y else 0f
    }

    private fun closeSheet() {
        if (holder.visibility != VISIBLE) return
        holder.animate().cancel()
        holder.animate().alpha(0f).translationY(if (holder.getChildAt(0) is PickPanel) 0f else context.px(10).toFloat()).setDuration(100).setInterpolator(Parts.LEAVE).withEndAction {
            holder.visibility = GONE
            holder.removeAllViews()
        }.start()
        column.animate().alpha(1f).setDuration(150).start()
        handy.alpha = 1f
    }

    /** 收起一切面板，键盘重新弹出时从按键开始。 */
    fun home() {
        closeSheet()
        hideClip()
        endSizing()
        answer.close()
        flight.close()
    }

    private fun startSizing() {
        closeSheet()
        if (sizer != null) return
        sizer = SizeOverlay(context, prefs, ROW, ::retune, ::endSizing).also { addView(it) }
        retune()
    }

    private fun endSizing() {
        sizer?.let(::removeView)
        sizer = null
    }

    fun voice(phase: Int) {
        capsule.show(phase, if (capsule.holding) width / 2f else tools.voiceX)
        // 按键只淡掉不藏：手指还按着空格，触摸不能断。
        closeSheet()
        answer.close()
        expand(false)
        area.animate().alpha(0f).setDuration(180).start()
        bar.animate().alpha(0f).setDuration(120).start()
        // 单手模式那两个圆钮也让开，不然压在波形上。
        handy.animate().alpha(0f).setDuration(120).start()
        hideNotice()
        hideChip()
    }

    fun keys() {
        capsule.hide()
        area.animate().alpha(1f).setDuration(160).start()
        bar.animate().alpha(1f).setDuration(200).start()
        handy.animate().alpha(1f).setDuration(200).start()
    }

    fun level(v: Float) {
        capsule.level(v)
        if (capsule.recording) Feel.pulse(v)
    }

    /** 粒子在光标处凝成字；返回该等多久再真正写字，飞不了就是 0。 */
    fun land(text: String): Long = if (prefs.particles) flight.land(caret, text) else 0

    fun answer(question: String, text: String, ok: Boolean) = answer.show(question, text, ok)
    override fun insert(text: String) = on.type(text)
    override fun copy(text: String) = on.copy(text)

    fun release() {
        nine.releaseAll()
        qwerty.releaseAll()
    }

    fun notice(text: String, action: String = "", keep: Boolean = false, close: (() -> Unit)? = null, run: (() -> Unit)? = null) {
        removeCallbacks(hideNotice)
        hideChip()
        noticeClose = close
        noticeText.text = text
        noticeAction.text = action
        noticeAction.visibility = if (action.isEmpty()) GONE else VISIBLE
        noticeAction.setOnClickListener {
            Feel.function(it)
            hideNotice()
            run?.invoke()
        }
        notice.visibility = VISIBLE
        showBar()
        if (!keep) postDelayed(hideNotice, 2600)
    }

    fun hideNotice() {
        removeCallbacks(hideNotice)
        if (notice.visibility == GONE) return
        notice.visibility = GONE
        showBar()
    }

    // ------------------------------------------------------------------ 按键

    override fun tap(k: Key) {
        when (k.id) {
            KeyPad.DELETE -> on.delete()
            KeyPad.SPACE -> on.space()
            "enter" -> if (now.active) on.space() else on.enter()
            "emoji" -> openSheet(emoji)
            "symbols" -> openSheet(symbols)
            "numbers" -> on.switchMode(ValleyIme.Mode.NUMBERS)
            "back" -> on.switchMode(null)
            "language" -> flip()
            // 正拼着就先把首选打出去，再跟上逗号。
            Layouts.SEP -> on.type(Layouts.PUNCTUATION[0])
            "clear" -> Pinyin.clear()
            "shift" -> {
                val t = SystemClock.uptimeMillis()
                shift = if (shift == 1 && t - shiftAt < 350) 2 else if (shift == 0) 1 else 0
                shiftAt = t
                render()
            }
            else -> if (mode == ValleyIme.Mode.NINE) on.digit(k.id[0]) else {
                on.type(k.label)
                if (shift == 1) {
                    shift = 0
                    render()
                }
            }
        }
    }

    override fun long(k: Key): Boolean {
        if (k.id == KeyPad.SPACE) {
            if (now.active) return false
            capsule.holding = true
            on.startVoice()
            return true
        }
        if (k.long.isEmpty()) return false
        // 按下时已经当拼音记了一下，先撤掉。
        if (k.instant && (Pinyin.ready || mode != ValleyIme.Mode.NINE)) on.delete()
        on.type(k.long)
        return true
    }

    override fun drag(k: Key, x: Float, y: Float) {
        if (k.id != KeyPad.SPACE) return
        steer(if (mode == ValleyIme.Mode.QWERTY) qwerty else nine, x, y)
    }

    /** 按着说话的手指挪了，坐标是 [v] 里的。 */
    override fun steer(v: View, x: Float, y: Float) {
        val a = IntArray(2).also(v::getLocationInWindow)
        val b = IntArray(2).also(capsule::getLocationInWindow)
        capsule.move(x + a[0] - b[0], y + a[1] - b[1])
    }

    override fun wipe(back: Boolean): Boolean {
        if (!now.active) return on.wipe(back)
        Pinyin.clear()
        return true
    }

    override fun prime(on: Boolean) {
        if (!on || !now.active) this.on.primeVoice(on)
    }

    override fun pick(count: Int): Int = if (now.active) -1 else on.pick(count)
    override fun picked(cut: Boolean) = on.picked(cut)

    override fun drop(k: Key) {
        if (k.id == KeyPad.SPACE && capsule.holding) capsule.drop()
    }

    /** 按着说话时手指被系统的手势收走了：接着录，改成再点一下结束。 */
    override fun lost(k: Key) {
        if (k.id == KeyPad.SPACE && capsule.holding) capsule.release()
    }

    override fun resting() = !now.active
    override fun choosing() = now.active
    override fun retract(k: Key) = if (mode != ValleyIme.Mode.NINE || Pinyin.ready) on.delete() else Unit
    override fun slide(steps: Int): Int? = on.moveCursor(steps)
    override fun slid() = on.cursorDone()

    override fun fan(k: Key): List<String> = when {
        k.id == Layouts.DOT -> Layouts.OPERATORS
        k.id == "numbers" -> Layouts.boards(if (mode == ValleyIme.Mode.QWERTY) "九键" else "英文")
        k.id == "emoji" -> faces()
        mode != ValleyIme.Mode.NINE -> emptyList()
        k.id == Layouts.SEP -> if (now.active) now.readings.take(Layouts.CELLS) else marks()
        else -> Layouts.around(k)
    }

    override fun fanned(k: Key, s: String) {
        when {
            s == Layouts.MORE -> openSheet(if (k.id == "emoji") emoji else symbols)
            // 从 123 滑到一个数字就打一个，不用切过去再切回来。
            k.id == "numbers" && s.length == 1 -> on.type(s)
            k.id == "numbers" -> when (s) {
                "数字" -> on.switchMode(ValleyIme.Mode.NUMBERS)
                "符号" -> openSheet(symbols)
                "设置" -> box(this)
                else -> flip()
            }
            k.id == Layouts.SEP && now.active -> Pinyin.read(s)
            k.id == "emoji" -> put("emoji", s)
            k.id == Layouts.SEP -> put("symbols", s)
            else -> on.type(s)
        }
    }

    // ------------------------------------------------------------------ 工具栏和胶囊

    override fun box(from: View) = openSheet(Sheet(context, "键盘设置", ::closeSheet).tiles(Tool.entries.map { t -> Sheet.Tile(t.title, t.icon) { tool(t, it) } }))

    override fun tool(t: Tool, from: View) {
        when (t) {
            Tool.KINDS -> openSheet(kinds())
            Tool.EMOJI -> openSheet(emoji)
            Tool.SYMBOLS -> openSheet(symbols)
            Tool.VOICE -> speak(false)
            Tool.PASTE -> {
                closeSheet()
                on.paste()
            }
            Tool.CLIPS -> {
                hideClip()
                openSheet(on.clips(::closeSheet))
            }
            Tool.SIZE -> startSizing()
            Tool.HAND -> {
                closeSheet()
                prefs.hand = if (prefs.hand == 0) 1 else 0
                retune()
            }
            Tool.EDIT -> openSheet(Sheet(context, "文本编辑", ::closeSheet).editor(on::edit))
            Tool.BAR -> openSheet(shelf())
            Tool.FEEL -> openSheet(feel())
            Tool.TYPING -> openSheet(typing())
            Tool.TIDY -> {
                closeSheet()
                on.tidy()
            }
            Tool.LANGUAGE -> {
                closeSheet()
                flip()
            }
            Tool.APP -> on.openApp()
        }
    }

    private fun flip() = on.switchMode(if (mode == ValleyIme.Mode.QWERTY) ValleyIme.Mode.NINE else ValleyIme.Mode.QWERTY)

    private fun kinds() = Sheet(context, "键盘选择", ::closeSheet).tiles(
        listOf(ValleyIme.Mode.NINE to "拼音九键", ValleyIme.Mode.QWERTY to "英文 26 键", ValleyIme.Mode.NUMBERS to "数字").map { (m, name) ->
            Sheet.Tile(name, R.drawable.ic_keyboard, m == mode) {
                closeSheet()
                on.switchMode(m)
            }
        }, 3,
    )

    /** 点一下放上工具栏（排在最后），再点拿下来。 */
    private fun shelf(): Sheet = Sheet(context, "定制工具栏", ::closeSheet).tiles(
        listOf(Sheet.Tile(if (prefs.toolsRight) "整排靠右" else "整排靠左", R.drawable.ic_tune) {
            prefs.toolsRight = !prefs.toolsRight
            reshelf()
        }) + Tool.entries.map { t ->
            Sheet.Tile(t.title, t.icon, t in prefs.tools) {
                // 放满了就把最早放的换下来。
                prefs.tools = if (t in prefs.tools) prefs.tools - t else (prefs.tools + t).takeLast(ImePrefs.MAX_TOOLS)
                reshelf()
            }
        },
    )

    private fun reshelf() {
        tools.rebuild()
        openSheet(shelf())
    }

    private fun resize() {
        strip.grow = prefs.size * 3f
        grid.grow = prefs.size * 2f
    }

    private fun typing() = Sheet(context, "打字和说话", ::closeSheet).choices(
        Triple("选完词接着猜下一个", listOf("开", "关"), (if (prefs.guess) 0 else 1) to { i: Int -> prefs.guess = i == 0 }),
        Triple("模糊拼音", listOf("关", "平翘舌", "加前后鼻音", "加 n/l f/h"), prefs.loose to { i: Int ->
            prefs.loose = i
            Pinyin.loose(i)
        }),
        Triple("候选字大小", listOf("标准", "大", "特大"), prefs.size to { i: Int ->
            prefs.size = i
            resize()
        }),
        Triple("中文和英文、数字之间自动空格", listOf("开", "关"), (if (prefs.spacing) 0 else 1) to { i: Int -> prefs.spacing = i == 0 }),
        Triple("说完末尾的句号", listOf("留着", "去掉"), (if (prefs.stop) 0 else 1) to { i: Int -> prefs.stop = i == 0 }),
        Triple("说完直接发送", listOf("开", "关"), (if (prefs.send) 0 else 1) to { i: Int -> prefs.send = i == 0 }),
    )

    private fun feel() = Sheet(context, "手感", ::closeSheet).choices(
        Triple("震动轻重", listOf("关", "轻", "中", "重"), prefs.feel to { i: Int ->
            prefs.feel = i
            Feel.level = i
        }),
        Triple("说话时跟着声音震", listOf("开", "关"), (if (prefs.pulse) 0 else 1) to { i: Int ->
            prefs.pulse = i == 0
            Feel.pulsing = prefs.pulse
        }),
        Triple("按键声音", listOf("开", "关"), (if (prefs.sound) 0 else 1) to { i: Int ->
            prefs.sound = i == 0
            Feel.sounding = prefs.sound
        }),
        Triple("说话时的粒子", listOf("开", "关"), (if (prefs.particles) 0 else 1) to { i: Int ->
            prefs.particles = i == 0
            capsule.particles = prefs.particles
        }),
    )

    override fun fold() = on.hide()
    override fun speak(held: Boolean) {
        capsule.holding = held
        on.startVoice()
    }
    override fun spoken(held: Boolean) = if (held) capsule.drop() else capsule.release()
    override fun done(job: Int) = on.finishVoice(job)
    override fun cancel() = on.cancelVoice()
    override fun mood(glow: Float, level: Float, color: Int, flood: Float) = ground.mood(glow, level, color, flood)

    private var loading = false
    private fun moreIfNeeded(v: RecyclerView, words: Cells) {
        val last = (v.layoutManager as LinearLayoutManager).findLastVisibleItemPosition()
        if (loading || !now.active || fixing >= 0 && words === grid || last < words.items.size - 12) return
        val from = words.items.size
        if (from % Pinyin.PAGE != 0) return
        val at = now
        loading = true
        Pinyin.more(from) { got ->
            loading = false
            if (at === now && words.items.size == from) {
                if (words === grid) spread(words.items + got)
                words.add(got)
            }
        }
    }

    init {
        for ((v, words) in listOf(stripView to strip, gridView to grid)) v.addOnScrollListener(object : RecyclerView.OnScrollListener() {
            override fun onScrolled(v: RecyclerView, dx: Int, dy: Int) = moreIfNeeded(v, words)
        })
    }

    companion object {
        const val BAR = 62
        const val ROW = 72
    }
}
