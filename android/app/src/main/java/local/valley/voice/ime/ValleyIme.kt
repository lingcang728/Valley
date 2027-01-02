package local.valley.voice.ime

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.content.res.Configuration
import android.graphics.RectF
import android.inputmethodservice.InputMethodService
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.InputType
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.ContextThemeWrapper
import android.view.View
import android.widget.FrameLayout
import android.view.WindowInsetsController
import android.view.inputmethod.CursorAnchorInfo
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputContentInfo
import local.valley.voice.Clip
import local.valley.voice.ClipStore
import local.valley.voice.Dictation
import local.valley.voice.MainActivity
import local.valley.voice.Page
import local.valley.voice.ScreenReader
import local.valley.voice.VoiceService

/**
 * 山谷键盘。跑在独立的 `:ime` 进程，只装拼音引擎；识别模型在主进程，通过 [VoiceLink] 说话。
 * 不碰 `valley` 那份设置（两个进程同时写会互相覆盖），键盘自己的记忆放在 `ime`。
 */
class ValleyIme : InputMethodService(), Board.Actions, VoiceLink.Listener {
    enum class Mode { NINE, QWERTY, NUMBERS }

    private val main = Handler(Looper.getMainLooper())
    private lateinit var voice: VoiceLink
    private var board: Board? = null
    private var mode = Mode.NINE
    private var secret = false

    private var phase = Dictation.Phase.IDLE.ordinal
    /** 说完那一刻的输入框，字就写到这里；等字的时候又换了地方就不乱写。 */
    private var spokeAt = ""

    /** 说完却没能写进去的字，留在候选栏上等用户点。 */
    private var pending: String? = null

    private val prefs by lazy { ImePrefs(this) }
    private val clips by lazy { Clips(this, ::fresh) }

    /** 已经提过或用过的那条，别反复弹。 */
    private var toldClip = 0L

    override fun onCreate() {
        super.onCreate()
        Feel.open(this)
        Picks.start(this)
        voice = VoiceLink(this, this).also { it.open() }
        clips.open()
        // 省电之类会临时关掉系统虚化，底色得跟着换，不然后面的界面会硬生生露出来。
        getSystemService(android.view.WindowManager::class.java).addCrossWindowBlurEnabledListener(mainExecutor, blurWatch)
        Pinyin.listener = { commit, now ->
            if (commit.isNotEmpty()) put(commit)
            board?.compose(now)
            if (commit.isNotEmpty() && !now.active) guess()
        }
        Pinyin.start(this) {
            Pinyin.loose(prefs.loose)
            if (Pinyin.failed) board?.notice("词库没能打开，先用英文和语音")
        }
    }

    private val blurWatch = java.util.function.Consumer<Boolean> { board?.frost(blurs(), page, blind) }

    override fun onDestroy() {
        getSystemService(android.view.WindowManager::class.java).removeCrossWindowBlurEnabledListener(blurWatch)
        Pinyin.listener = null
        main.removeCallbacksAndMessages(null)
        voice.close()
        clips.close()
        super.onDestroy()
    }

    // ------------------------------------------------------------------ 界面

    /** 键盘深浅跟着背后的页面走。[page] 是看到的颜色，空就是没看到；[pages] 记着看过的应用，下次弹出一开始就对。 */
    private var dark = true
    private var page: Page? = null
    private var shownAt = 0L
    /** 页面不让看、密码框、悬浮球没开：背后是什么无从知道。 */
    private var blind = false
    private val blinds = HashSet<String?>()
    private val shades = HashMap<String, Boolean>()
    private val pages = HashMap<String, Page>()
    private var stage: FrameLayout? = null

    private fun night() = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES

    override fun onCreateInputView(): View = FrameLayout(this).also {
        it.clipChildren = false
        stage = it
        shadeFor(currentInputEditorInfo?.packageName)
        it.addView(make(), FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT))
    }

    private fun shadeFor(app: String?) {
        val known = shades[app]
        dark = known ?: night()
        page = pages[app]
        blind = app in blinds
    }

    override fun voiceShade(page: Page?) {
        val app = currentInputEditorInfo?.packageName ?: return
        // 有的应用要等键盘滑完才缩短页面，刚弹出时看到的不算数；认识的应用等停稳那次再说，免得每次弹出都闪一下。
        if (app in shades && SystemClock.uptimeMillis() - shownAt < 390) return
        if (page == null) {
            blinds.add(app)
            shades.remove(app)
            pages.remove(app)
            return reshade.run()
        }
        blinds.remove(app)
        pages[app] = page
        val bright = page.bright
        // 中间地带不动，免得来回闪。
        shades[app] = if (bright > 58) false else if (bright < 42) true else shades[app] ?: dark
        reshade.run()
    }

    private val reshade: Runnable = Runnable { reshade() }

    private fun reshade(instant: Boolean = false) {
        main.removeCallbacks(reshade)
        val old = board ?: return
        val app = currentInputEditorInfo?.packageName
        // 只换玻璃底不碍打字，马上换；深浅要换就得换整块键盘，等手停下来。
        if (phase != Dictation.Phase.IDLE.ordinal || old.busy && (shades[app] ?: night()) != dark) {
            main.postDelayed(reshade, 250)
            return
        }
        val was = Triple(dark, page, blind)
        shadeFor(app)
        if (was.first == dark && was.second === page && was.third == blind) return
        if (was.first == dark) {
            // 背后一直有真画面透上来时，系统虚化自己就是活的，不用换底。
            if (was.second?.flat == false && page?.flat == false && blurs()) return
            return old.frost(blurs(), page, blind)
        }
        val stage = stage ?: return
        val next = make()
        next.alpha = if (instant) 1f else 0f
        stage.addView(next, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT))
        next.requestApplyInsets()
        old.release()
        if (instant) return stage.removeView(old)
        next.animate().alpha(1f).setDuration(160).withEndAction {
            stage.removeView(old)
            next.warm()
        }.start()
    }

    /** 换一套颜色就是换一份资源配置，取色的地方都不用管现在是深是浅。 */
    private fun make(): Board = Board(
        ContextThemeWrapper(this, android.R.style.Theme_DeviceDefault_InputMethod).apply {
            // 字体大小填 0 是不改，跟着系统。
            applyOverrideConfiguration(Configuration().apply { fontScale = 0f; uiMode = if (dark) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO })
        },
        prefs, blurs(), page, blind, this,
    ).also {
        board = it
        it.layout(mode, enterLabel())
        if (phase != Dictation.Phase.IDLE.ordinal) it.voice(phase)
    }

    override fun onEvaluateFullscreenMode() = false

    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        super.onStartInput(info, restarting)
        if (restarting) return
        gone = null
        picking = null
        moved()
        spacious = false
        filled = null
        Pinyin.reset()
        board?.compose(Composition())
        board?.suggest(emptyList())
    }

    override fun onStartInputView(info: EditorInfo, restarting: Boolean) {
        super.onStartInputView(info, restarting)
        secret = ScreenReader.isSecret(info)
        spacious = roomy(info)
        Pinyin.learning = !secret && info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING == 0
        if (!restarting) {
            mode = modeFor(info)
            board?.compose(Composition())
            board?.home()
            // 刚弹出：直接就是对的样子，不演过渡。
            reshade(true)
        }
        board?.layout(mode, enterLabel())
        suggestSoon()
        shownAt = SystemClock.uptimeMillis()
        voice.shown(true)
        pending?.let(::offer)
        if (!restarting) {
            clips.latest()
            clips.pull()
        }
        main.postDelayed(warm, 900)
    }

    private val warm = Runnable { if (isInputViewShown) board?.warm() }

    override fun onFinishInputView(finishingInput: Boolean) {
        super.onFinishInputView(finishingInput)
        Pinyin.reset()
        board?.compose(Composition())
        board?.release()
        moving = null
        main.removeCallbacks(warm)
        main.removeCallbacks(reshade)
        main.removeCallbacks(report)
        main.removeCallbacks(suggest)
    }

    override fun onWindowHidden() {
        super.onWindowHidden()
        // 正在录音也不停：切去别的应用、发张图片回来接着说。这期间由悬浮球显示和结束，见 VoiceService。
        voice.shown(false)
        board?.home()
    }

    private fun modeFor(info: EditorInfo): Mode {
        val kind = info.inputType and InputType.TYPE_MASK_CLASS
        val variation = info.inputType and InputType.TYPE_MASK_VARIATION
        val latin = secret || kind == InputType.TYPE_CLASS_TEXT && variation in LATIN
        return when {
            kind == InputType.TYPE_CLASS_NUMBER || kind == InputType.TYPE_CLASS_PHONE || kind == InputType.TYPE_CLASS_DATETIME -> Mode.NUMBERS
            latin -> Mode.QWERTY
            else -> letters()
        }
    }

    private fun letters() = if (prefs.english) Mode.QWERTY else Mode.NINE

    private fun action(): Int {
        val o = currentInputEditorInfo?.imeOptions ?: return EditorInfo.IME_ACTION_NONE
        return if (o and EditorInfo.IME_FLAG_NO_ENTER_ACTION != 0) EditorInfo.IME_ACTION_NONE else o and EditorInfo.IME_MASK_ACTION
    }

    private fun enterLabel() = when (action()) {
        EditorInfo.IME_ACTION_SEND -> "发送"
        EditorInfo.IME_ACTION_SEARCH -> "搜索"
        EditorInfo.IME_ACTION_GO -> "前往"
        EditorInfo.IME_ACTION_DONE -> "完成"
        EditorInfo.IME_ACTION_NEXT -> "下一项"
        else -> "换行"
    }

    // ------------------------------------------------------------------ 打字

    override fun digit(d: Char) = if (Pinyin.ready) Pinyin.key(d) else {
        board?.notice(if (Pinyin.failed) "词库没能打开，先用英文和语音" else "正在准备词库，稍等几秒")
        Unit
    }

    /** 直接上屏的字；正拼着就先把首选打出去。 */
    override fun type(text: String) = Pinyin.flush {
        // 选完英文候选自动带了空格，接着打标点就把它收回来。
        if (text[0] in ",.?!:;)'" && justFilled()) currentInputConnection?.deleteSurroundingText(1, 0)
        filled = null
        put(text)
        suggestSoon()
    }

    override fun space() = Pinyin.space {
        // 已经自动带过空格，这一下就不再加。
        val spaced = justFilled()
        filled = null
        if (!spaced) put(" ")
        suggestSoon()
    }

    // ------------------------------------------------------------------ 英文候选

    /** 正打到一半的英文词，候选是照它猜的。 */
    private var typing = ""

    /** 刚从候选里选的词，后面自动带了空格。 */
    private var filled: String? = null

    private fun justFilled() = filled?.let { currentInputConnection?.getTextBeforeCursor(it.length + 1, 0)?.toString() == "$it " } == true

    /** 打字、删字、挪光标之后都来看一眼；连着来的并成一次。 */
    private fun suggestSoon() {
        guesses++
        main.removeCallbacks(suggest)
        if (mode == Mode.QWERTY) main.postDelayed(suggest, 16) else board?.suggest(emptyList())
    }

    private var guesses = 0
    private var guessedAt = 0L

    /** 选完一个词，猜后面接什么。过几秒没点就让出工具栏。 */
    private fun guess() {
        val quiet = (currentInputEditorInfo?.inputType ?: 0) and InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS != 0
        if (!prefs.guess || mode != Mode.NINE || secret || quiet) return
        val mine = ++guesses
        guessedAt = SystemClock.uptimeMillis()
        Pinyin.next { list ->
            if (mine != guesses || mode != Mode.NINE) return@next
            board?.suggest(list)
            main.postDelayed({ if (mine == guesses) board?.suggest(emptyList()) }, 6000)
        }
    }

    private val suggest = Runnable {
        val quiet = (currentInputEditorInfo?.inputType ?: 0) and InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS != 0
        typing = if (mode != Mode.QWERTY || !spacious || quiet || !isInputViewShown) "" else halfWord()
        val at = typing
        if (at.length < 2) board?.suggest(emptyList()) else Pinyin.complete(at) { if (at == typing && mode == Mode.QWERTY) board?.suggest(it) }
    }

    /** 光标前没打完的英文词；光标在词中间，或者是网址、邮箱的一截，就不算。 */
    private fun halfWord(): String {
        val ic = currentInputConnection ?: return ""
        val before = ic.getTextBeforeCursor(32, 0)?.toString().orEmpty()
        val word = before.takeLastWhile { it in LETTERS || it == '\'' || it == '-' }.trimStart('\'', '-')
        if (word.length < 2 || before.dropLast(word.length).lastOrNull()?.let { it in "@./_\\" || it.isDigit() } == true) return ""
        return if (ic.getTextAfterCursor(1, 0)?.firstOrNull()?.let { it in LETTERS } == true || !ic.getSelectedText(0).isNullOrEmpty()) "" else word
    }

    override fun word(text: String) {
        if (mode == Mode.NINE) {
            guesses++
            put(text)
            board?.suggest(emptyList())
            return
        }
        val ic = currentInputConnection ?: return
        val half = halfWord()
        // 候选是照刚才那个词猜的，光标前已经不是它就不换。
        if (half.isEmpty() || half != typing) return suggestSoon()
        moved()
        ic.beginBatchEdit()
        ic.deleteSurroundingText(half.length, 0)
        put("$text ", raw = true)
        ic.endBatchEdit()
        filled = text
        typing = ""
        board?.suggest(emptyList())
    }

    // ------------------------------------------------------------------ 中英文之间的空格

    /** 这个输入框适不适合自动留空格：网址、邮箱、密码、纯数字都不留。 */
    private var spacious = false

    private fun roomy(info: EditorInfo): Boolean {
        val variation = info.inputType and InputType.TYPE_MASK_VARIATION
        return !secret && info.inputType and InputType.TYPE_MASK_CLASS == InputType.TYPE_CLASS_TEXT && variation !in LATIN && variation != InputType.TYPE_TEXT_VARIATION_FILTER
    }

    /** 光标前的那个字。每打一个字都去问应用会拖慢手感，所以自己记着；光标被别人动过就忘掉，下次再问。 */
    private var last: Char? = null
    private var cursor = -1
    private val expected = ArrayDeque<Int>()

    /** 刚才替用户补了空格，打的又只是一个字：收回这个字时空格一起收回。 */
    private var padded = false

    /** 用户刚亲手删掉一个空格：这一下别又补回来。 */
    private var refused = false

    private fun moved() {
        last = null
        cursor = -1
        expected.clear()
        padded = false
        refused = false
    }

    /** 上屏。[raw] 是原样写，不补空格。 */
    private fun put(text: String, raw: Boolean = false) {
        val ic = currentInputConnection ?: return
        if (text.isEmpty()) return
        // 记着上一个字，说明光标就在刚打的字后面，不用再看。
        if (last == null) stepOut(ic)
        val need = !raw && !refused && spacious && prefs.spacing && Spacing.matters(text[0]) &&
            (last ?: ic.getTextBeforeCursor(1, 0)?.lastOrNull())?.let { Spacing.between(it, text[0]) } == true
        val out = if (need) " $text" else text
        ic.commitText(out, 1)
        padded = need && text.length == 1
        refused = false
        last = text.last()
        if (cursor >= 0) {
            cursor += out.length
            expected.addLast(cursor)
            if (expected.size > 32) expected.removeFirst()
        }
    }

    /** 光标卡在微信表情那串字的中间时，先挪到表情后面，别把它拆散。 */
    private fun stepOut(ic: InputConnection) {
        val before = ic.getTextBeforeCursor(Glyphs.LONGEST, 0)?.toString() ?: return
        if ('[' !in before) return
        val (_, ahead) = Glyphs.inside(before, ic.getTextAfterCursor(Glyphs.LONGEST, 0)?.toString().orEmpty()) ?: return
        val at = ic.getExtractedText(ExtractedTextRequest(), 0)?.takeIf { it.selectionStart == it.selectionEnd }?.let { it.startOffset + it.selectionEnd } ?: return
        moved()
        ic.setSelection(at + ahead, at + ahead)
    }

    override fun delete() = Pinyin.backspace(::deleteText)

    override fun enter() {
        val ic = currentInputConnection ?: return
        when (val a = action()) {
            EditorInfo.IME_ACTION_NONE, EditorInfo.IME_ACTION_UNSPECIFIED ->
                if (currentInputEditorInfo?.inputType == InputType.TYPE_NULL) sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER) else ic.commitText("\n", 1)
            else -> ic.performEditorAction(a)
        }
        moved()
        suggestSoon()
    }

    private fun deleteText() {
        val ic = currentInputConnection ?: return
        filled = null
        suggestSoon()
        val pair = padded
        moved()
        if (!ic.getSelectedText(0).isNullOrEmpty()) {
            keep(ic.getSelectedText(0).toString(), "")
            ic.commitText("", 1)
            return
        }
        val before = ic.getTextBeforeCursor(32, 0)?.toString()
        if (before.isNullOrEmpty()) {
            sendDownUpKeyEvents(KeyEvent.KEYCODE_DEL)
            return
        }
        // 卡在微信表情中间就整个删掉，不留半截。
        Glyphs.inside(before, if ('[' in before.takeLast(Glyphs.LONGEST)) ic.getTextAfterCursor(Glyphs.LONGEST, 0)?.toString().orEmpty() else "")?.let { (back, ahead) ->
            keep(before.takeLast(back), ic.getTextAfterCursor(ahead, 0)?.toString().orEmpty())
            ic.deleteSurroundingText(back, ahead)
            return
        }
        // 一次删一个看得见的字，表情和组合字符不会只删半个。
        val from = Glyphs.cuts(before).let { it[it.size - 2] }.let { at -> if (pair && at > 0 && before[at - 1] == ' ') at - 1 else at }
        refused = before.substring(from) == " "
        // 接着上次往前删的，拼到一起，下划时一次全回来。
        val more = gone?.takeIf { before.takeLast(TAIL) == goneTail }
        keep(before.substring(from) + more?.first.orEmpty(), more?.second.orEmpty())
        goneTail = before.substring(0, from).takeLast(TAIL)
        ic.deleteSurroundingText(before.length - from, 0)
    }

    /** 刚删掉的字：光标前的和光标后的。只留在内存里，换输入框就忘。 */
    private var gone: Pair<String, String>? = null
    private var goneTail = ""

    private fun keep(before: String, after: String) {
        gone = if (secret) null else before to after
        goneTail = ""
    }

    override fun wipe(back: Boolean): Boolean {
        val ic = currentInputConnection ?: return false
        if (back) {
            val (before, after) = gone ?: return false
            gone = null
            moved()
            ic.beginBatchEdit()
            if (before.isNotEmpty()) ic.commitText(before, 1)
            // 光标回到原来的位置：后半段放在光标后面。
            if (after.isNotEmpty()) ic.commitText(after, 0)
            ic.endBatchEdit()
            return true
        }
        // 和普通删除一个方向：只删光标前面的，后面的留着（用户 2027-01-01 定）。
        val before = ic.getTextBeforeCursor(MOST, 0)?.toString().orEmpty()
        val picked = ic.getSelectedText(0)?.toString().orEmpty()
        // 手指按下时已经删了一个字，也算在这一次里。
        val more = gone?.takeIf { before.takeLast(TAIL) == goneTail }
        if ((before + picked).isEmpty() && more == null) return false
        moved()
        ic.beginBatchEdit()
        if (picked.isNotEmpty()) ic.commitText("", 1)
        ic.deleteSurroundingText(before.length, 0)
        ic.endBatchEdit()
        keep(before + picked + more?.first.orEmpty(), more?.second.orEmpty())
        return true
    }

    /** 正在用删除键往左选：[text] 是光标前的字，[end] 是光标在全文里的位置（应用不报就是 -1），[cuts] 是从光标往前每个字的边界。 */
    private class Picking(val text: String, val end: Int, val cuts: IntArray) {
        var count = 0
    }

    private var picking: Picking? = null

    override fun pick(count: Int): Int {
        val ic = currentInputConnection ?: return -1
        val p = picking ?: run {
            // 只看光标前两千字，滑一次够不着更远的；要全删有上滑。
            val text = ic.getTextBeforeCursor(2000, 0)?.toString() ?: return -1
            val end = ic.getExtractedText(ExtractedTextRequest(), 0)?.let { it.startOffset + it.selectionEnd } ?: -1
            Picking(text, end, Glyphs.cuts(text).reversed().toIntArray()).also { picking = it }
        }
        val n = count.coerceAtMost(p.cuts.size - 1)
        if (n == p.count) return n
        p.count = n
        if (p.end >= 0) ic.setSelection(p.end - (p.text.length - p.cuts[n]), p.end)
        if (n == 0) board?.hideChip() else board?.chip("松手删 $n 字")
        return n
    }

    override fun picked(cut: Boolean) {
        val p = picking ?: return
        picking = null
        val ic = currentInputConnection
        if (ic == null || !cut || p.count == 0) {
            if (p.end >= 0) ic?.setSelection(p.end, p.end)
            board?.hideChip()
            return
        }
        moved()
        val from = p.cuts[p.count]
        // 手指按下时已经删了一个字，也算在这一次里。
        val more = gone?.takeIf { p.text.takeLast(TAIL) == goneTail }
        ic.beginBatchEdit()
        if (p.end >= 0) ic.setSelection(p.end, p.end)
        ic.deleteSurroundingText(p.text.length - from, 0)
        ic.endBatchEdit()
        keep(p.text.substring(from) + more?.first.orEmpty(), more?.second.orEmpty())
        goneTail = p.text.substring(0, from).takeLast(TAIL)
        board?.hideChip()
    }

    override fun switchMode(next: Mode?) {
        // 先切过去再收尾：等拼音引擎回话才切的话，中途输入框一重置，这一下就白按了。
        Pinyin.flush {}
        mode = next ?: letters()
        if (next == Mode.NINE || next == Mode.QWERTY) prefs.english = next == Mode.QWERTY
        board?.layout(mode, enterLabel())
        suggestSoon()
    }

    /** 正在用手指挪光标：[at] 是起点在全文里的位置（应用不报就是 -1），[back]、[ahead] 是往前往后每个字的边界离起点多远。 */
    private class Moving(val at: Int, val back: IntArray, val ahead: IntArray) {
        var now = 0
    }

    private var moving: Moving? = null

    override fun moveCursor(steps: Int): Int? {
        val ic = currentInputConnection ?: return null
        val m = moving ?: run {
            val before = ic.getTextBeforeCursor(2000, 0)?.toString() ?: return null
            val after = ic.getTextAfterCursor(2000, 0)?.toString().orEmpty()
            if (before.isEmpty() && after.isEmpty()) return null
            val at = ic.getExtractedText(ExtractedTextRequest(), 0)?.let { it.startOffset + it.selectionStart } ?: -1
            // 前后连起来断，光标卡在一串表情中间时两边才都出得去。
            val cuts = Glyphs.cuts(before + after).map { it - before.length }
            Moving(at, (listOf(0) + cuts.filter { it < 0 }.map { -it }.reversed()).toIntArray(), (listOf(0) + cuts.filter { it > 0 }).toIntArray()).also { moving = it }
        }
        val to = steps.coerceIn(-(m.back.size - 1), m.ahead.size - 1)
        if (to == m.now) return to
        moved()
        if (m.at >= 0) {
            val p = m.at + if (to < 0) -m.back[-to] else m.ahead[to]
            ic.setSelection(p, p)
        } else repeat(kotlin.math.abs(to - m.now)) { sendDownUpKeyEvents(if (to < m.now) KeyEvent.KEYCODE_DPAD_LEFT else KeyEvent.KEYCODE_DPAD_RIGHT) }
        m.now = to
        return to
    }

    override fun cursorDone() {
        moving = null
    }

    private fun fresh(c: Clip) {
        if (c.at <= toldClip || !isInputViewShown || secret || phase != Dictation.Phase.IDLE.ordinal || pending != null) return
        if (c.image && !takes(c.mime)) return
        fun show(b: android.graphics.Bitmap?) = board?.clip(if (c.image) "图片" else c.body.trim().replace('\n', ' '), b) {
            toldClip = c.at
            insert(c)
        }
        if (c.image) clips.thumb(c, 64, ::show) else show(null)
    }

    override fun clips(back: () -> Unit): View = ClipPanel(board!!.context, clips, back) { c ->
        back()
        insert(c)
    }

    /** 这个输入框收不收这种图。 */
    private fun takes(mime: String) = currentInputEditorInfo?.contentMimeTypes.orEmpty().any { ClipDescription.compareMimeTypes(mime, it) }

    private fun insert(c: Clip) = clips.full(c) { whole ->
        if (whole == null) {
            board?.notice("这一条已经不在了")
            return@full
        }
        if (!whole.image) {
            Pinyin.flush { put(whole.body, raw = true) }
            return@full
        }
        // 收图的输入框直接递过去；不收的先放进剪贴板，有的应用长按能粘贴。
        val sent = takes(whole.mime) && currentInputConnection?.commitContent(
            InputContentInfo(ClipStore.uri(whole.id), ClipDescription("山谷", arrayOf(whole.mime))),
            InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION, null,
        ) == true
        if (!sent) {
            ClipStore.place(this, whole)
            board?.notice("这里不能直接插图，已放进剪贴板，可长按粘贴")
        }
    }

    override fun paste() {
        val item = getSystemService(ClipboardManager::class.java).primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        // 剪贴板里是图，就从历史里取最新那条。
        if (item != null && item.text == null && item.uri != null && contentResolver.getType(item.uri)?.startsWith("image/") == true) {
            return clips.list { all, _ -> all.filter { it.image }.maxByOrNull { it.at }?.let(::insert) ?: board?.notice("剪贴板里没有文字") }
        }
        val clip = item?.coerceToText(this)
        if (clip.isNullOrEmpty()) board?.notice("剪贴板里没有文字") else Pinyin.flush { put(clip.toString(), raw = true) }
    }

    /** 送去整理的那段：[head]、[tail] 是光标两边，选中了一段就是 [head] 为空。 */
    private class Tidying(val at: String, val text: String, val chosen: Boolean, val head: Int, val tail: Int)
    private var tidying: Tidying? = null

    private fun tidyable(): Tidying? {
        val ic = currentInputConnection ?: return null
        val chosen = ic.getSelectedText(0)?.toString().orEmpty()
        if (chosen.isNotEmpty()) return Tidying(here(), chosen, true, 0, 0)
        val head = ic.getTextBeforeCursor(TIDY_MAX + 1, 0)?.toString().orEmpty()
        val tail = ic.getTextAfterCursor(TIDY_MAX + 1, 0)?.toString().orEmpty()
        return Tidying(here(), head + tail, false, head.length, tail.length)
    }

    override fun tidy() = Pinyin.flush {
        if (secret) {
            board?.notice("密码框里不整理")
            return@flush
        }
        val t = tidyable() ?: return@flush
        when {
            t.text.isBlank() -> board?.notice("输入框里还没有字")
            t.text.length > TIDY_MAX -> board?.notice("太长了，先选中要整理的一段")
            voice.send(VoiceService.TIDY) { putString("text", t.text) } -> {
                tidying = t
                board?.notice("正在整理…", keep = true)
            }
            else -> {
                voice.open()
                board?.notice("正在启动，稍等再点一次")
            }
        }
    }

    override fun voiceTidied(text: String, ok: Boolean) {
        val was = tidying ?: return
        tidying = null
        if (!ok) {
            board?.notice("没整理成：$text")
            return
        }
        val now = tidyable()
        val ic = currentInputConnection
        if (ic == null || now == null || now.at != was.at || now.text != was.text || now.chosen != was.chosen) {
            copy(text)
            board?.notice("文字已经改过了，整理稿放进了剪贴板")
            return
        }
        if (text == was.text.trim()) {
            board?.notice("没有要改的")
            return
        }
        moved()
        ic.beginBatchEdit()
        if (!now.chosen) ic.deleteSurroundingText(now.head, now.tail)
        ic.commitText(text, 1)
        ic.endBatchEdit()
        board?.notice("已整理", "换回原文", keep = true, close = {}) {
            val back = currentInputConnection ?: return@notice
            if (here() != was.at || back.getTextBeforeCursor(text.length, 0)?.toString() != text) {
                copy(was.text)
                board?.notice("文字已经改过了，原文放进了剪贴板")
                return@notice
            }
            moved()
            back.beginBatchEdit()
            back.deleteSurroundingText(text.length, 0)
            back.commitText(was.text, 1)
            back.endBatchEdit()
        }
    }

    override fun hide() = requestHideSelf(0)

    override fun copy(text: String) = getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("山谷", text))

    override fun edit(e: Sheet.Edit, selecting: Boolean) {
        val ic = currentInputConnection ?: return
        moved()
        fun key(code: Int, meta: Int = 0) {
            val at = SystemClock.uptimeMillis()
            val all = meta or if (selecting) KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON else 0
            for (a in intArrayOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) {
                ic.sendKeyEvent(KeyEvent(at, at, a, code, 0, all, KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_KEEP_TOUCH_MODE))
            }
        }
        val ctrl = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        when (e) {
            Sheet.Edit.LEFT -> key(KeyEvent.KEYCODE_DPAD_LEFT)
            Sheet.Edit.RIGHT -> key(KeyEvent.KEYCODE_DPAD_RIGHT)
            Sheet.Edit.UP -> key(KeyEvent.KEYCODE_DPAD_UP)
            Sheet.Edit.DOWN -> key(KeyEvent.KEYCODE_DPAD_DOWN)
            Sheet.Edit.START -> key(KeyEvent.KEYCODE_MOVE_HOME, ctrl)
            Sheet.Edit.END -> key(KeyEvent.KEYCODE_MOVE_END, ctrl)
            Sheet.Edit.ALL -> ic.performContextMenuAction(android.R.id.selectAll)
            Sheet.Edit.CUT -> ic.performContextMenuAction(android.R.id.cut)
            Sheet.Edit.COPY -> ic.performContextMenuAction(android.R.id.copy)
            Sheet.Edit.PASTE -> ic.performContextMenuAction(android.R.id.paste)
            Sheet.Edit.DELETE -> deleteText()
        }
    }

    /** 系统允许的话，把键盘后面的画面虚化掉，玻璃才是真的透。 */
    private fun blurs(): Boolean {
        val w = window.window ?: return false
        val ok = getSystemService(android.view.WindowManager::class.java).isCrossWindowBlurEnabled
        val flat = page?.flat == true
        // 虚化的范围跟着窗口背景的圆角走，上面两角才不会露出一块方的。
        w.setBackgroundDrawable(android.graphics.drawable.GradientDrawable().apply {
            setColor(0)
            // 背后只剩纯色时没什么可虚化，圆角外面还要补页面的颜色，这个圆角会把补的颜色裁掉。
            cornerRadius = if (flat) 0f else Glass.CORNER * resources.displayMetrics.density
        })
        // 最底下系统画的收起和切换图标，浅色时要用深的。
        val light = !dark
        val bars = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        w.insetsController?.setSystemBarsAppearance(if (light) bars else 0, bars)
        w.setBackgroundBlurRadius(if (ok && !flat) (BLUR * resources.displayMetrics.density).toInt() else 0)
        return ok
    }

    override fun openApp() {
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    // ------------------------------------------------------------------ 说话

    private fun here() = currentInputEditorInfo?.let { "${it.packageName}/${it.fieldId}" }.orEmpty()

    override fun primeVoice(on: Boolean) {
        if (phase == Dictation.Phase.IDLE.ordinal && !secret) voice.send(VoiceService.PRIME, if (on) 1 else 0)
    }

    override fun startVoice() {
        if (phase != Dictation.Phase.IDLE.ordinal) return
        if (secret) {
            board?.notice("密码框里不听写")
            return
        }
        pending = null
        voicedAt = 0
        Pinyin.flush {
            board?.caret = null
            val ic = currentInputConnection
            ic?.requestCursorUpdates(InputConnection.CURSOR_UPDATE_IMMEDIATE or InputConnection.CURSOR_UPDATE_MONITOR)
            val before = ic?.getTextBeforeCursor(ScreenReader.CURSOR_CHARS, 0)
            val after = ic?.getTextAfterCursor(ScreenReader.CURSOR_CHARS, 0)
            val ok = voice.send(VoiceService.START) {
                putString("app", currentInputEditorInfo?.packageName)
                if (before != null) putString("before", before.toString())
                putString("after", after?.toString().orEmpty())
            }
            if (!ok) {
                voice.open()
                board?.notice("语音正在启动，稍等再点一次")
            }
        }
    }

    override fun finishVoice(job: Int) {
        voice.send(VoiceService.FINISH, job) {
            putString("app", currentInputEditorInfo?.packageName)
            // 选中了一段再问，就是问这一段。
            if (job == VoiceService.ASK && !secret) putString("selected", currentInputConnection?.getSelectedText(0)?.take(4000)?.toString())
        }
    }

    /** 光标在屏幕上的位置，粒子要飞过去。有的应用不报，那就不飞。 */
    override fun onUpdateCursorAnchorInfo(info: CursorAnchorInfo) {
        val x = info.insertionMarkerHorizontal
        if (x.isNaN() || info.insertionMarkerFlags and CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION == 0) {
            board?.caret = null
            return
        }
        board?.caret = RectF(x, info.insertionMarkerTop, x + 1, info.insertionMarkerBottom).also(info.matrix::mapRect)
    }

    override fun voiceAnswer(question: String, text: String, ok: Boolean) {
        if (isInputViewShown) board?.answer(question, text, ok)
    }

    override fun cancelVoice() {
        voice.send(VoiceService.CANCEL)
    }

    override fun voicePhase(phase: Int) {
        // 说的时候可以随便换地方，说完那一刻在哪就写到哪。
        if (this.phase == Dictation.Phase.RECORDING.ordinal && phase != this.phase) spokeAt = if (isInputViewShown) here() else ""
        this.phase = phase
        if (phase == Dictation.Phase.IDLE.ordinal) board?.keys() else board?.voice(phase)
    }

    override fun voiceLevel(level: Float) {
        board?.level(level)
    }

    override fun voiceText(text: String, made: Boolean) = land(if (prefs.stop || made) text else text.trimEnd().removeSuffix("。"), made)

    private fun land(text: String, made: Boolean) {
        val ic = currentInputConnection
        if (ic == null || !isInputViewShown || here() != spokeAt || secret) {
            pending = text
            if (isInputViewShown) offer(text)
            return
        }
        val wait = board?.land(text) ?: 0
        if (wait > 0) main.postDelayed({ write(text, made) }, wait) else write(text, made)
    }

    private fun write(text: String, made: Boolean) {
        val ic = currentInputConnection
        // 粒子在飞的这一小会儿里换了地方，字就留着等用户点。
        if (ic == null || here() != spokeAt) {
            pending = text
            if (isInputViewShown) offer(text)
            return
        }
        val app = currentInputEditorInfo?.packageName
        val field = currentInputEditorInfo?.fieldId ?: 0
        // 和光标后面的字之间也留个空。
        val after = if (spacious && prefs.spacing) ic.getTextAfterCursor(1, 0)?.firstOrNull() else null
        put(if (after != null && Spacing.between(text.last(), after)) "$text " else text)
        // 有的输入框会悄悄拒收。读得回来就核对，对不上就把字留给用户。
        main.postDelayed({
            if (here() != spokeAt) return@postDelayed
            val back = currentInputConnection?.getTextBeforeCursor(text.length + 8, 0) ?: return@postDelayed
            val tail = text.filterNot(Char::isWhitespace).takeLast(12)
            if (tail in back.filterNot(Char::isWhitespace)) {
                if (!made && !secret) {
                    voicedAt = SystemClock.elapsedRealtime()
                    voice.send(VoiceService.COMMITTED, field) {
                        putString("app", app)
                        putString("text", text)
                        around(this)
                    }
                }
                if (prefs.send && !secret && action() == EditorInfo.IME_ACTION_SEND) enter()
            } else {
                pending = text
                offer(text)
            }
        }, 150)
    }

    /** 上次说完写进 [spokeAt] 的时刻。 */
    private var voicedAt = 0L

    private fun around(b: android.os.Bundle) {
        val ic = currentInputConnection ?: return
        b.putString("before", ic.getTextBeforeCursor(2000, 0)?.toString())
        b.putString("after", ic.getTextAfterCursor(2000, 0)?.toString().orEmpty())
    }

    /** 说完以后用户在改字：停下来不打了，就把改后的样子交给主进程，看是不是在纠正听错的词。 */
    private val report = Runnable {
        if (Pinyin.composing || moving != null || here() != spokeAt || secret) return@Runnable
        val field = currentInputEditorInfo?.fieldId ?: 0
        voice.send(VoiceService.EDITED, field) {
            putString("app", currentInputEditorInfo?.packageName)
            around(this)
        }
    }

    override fun onUpdateSelection(oldStart: Int, oldEnd: Int, start: Int, end: Int, spanStart: Int, spanEnd: Int) {
        super.onUpdateSelection(oldStart, oldEnd, start, end, spanStart, spanEnd)
        if (start == end && start in expected) {
            while (expected.removeFirst() != start) Unit
        } else {
            val keep = refused
            moved()
            refused = keep
            if (start == end) cursor = start
            // 刚选的那个词写进去，光标也会动一下，别把猜的收掉。
            if (SystemClock.uptimeMillis() - guessedAt > 250) suggestSoon()
        }
        main.removeCallbacks(report)
        if (voicedAt != 0L && SystemClock.elapsedRealtime() - voicedAt < WATCH_MS && here() == spokeAt) main.postDelayed(report, 900)
    }

    override fun voiceLearned(text: String, undo: Boolean) {
        if (undo) board?.notice(text, "撤销", keep = true) { voice.send(VoiceService.UNDO) } else board?.notice(text)
    }

    override fun voiceWords(words: String) = Pinyin.lend(words)

    /** 没写进去的字：点一下插到现在的光标处，不要就关掉；同时放进剪贴板兜底。 */
    private fun offer(text: String) {
        if (secret) return
        board?.notice(text, "插入", keep = true, close = { pending = null }) {
            pending = null
            put(text)
        }
        copy(text)
    }

    override fun voiceSay(text: String) {
        board?.notice(text)
    }

    override fun voiceFailed() {
        board?.notice("识别失败，录音还在", "重试", keep = true, close = { voice.send(VoiceService.FORGET) }) { voice.send(VoiceService.RETRY) }
    }

    override fun voiceSetup() {
        board?.notice("先允许麦克风并下好识别模型", "去设置", keep = true) { openApp() }
    }

    override fun voiceLost() {
        if (phase == Dictation.Phase.IDLE.ordinal) return
        voicePhase(Dictation.Phase.IDLE.ordinal)
        board?.notice("语音被系统中断了，请重说一遍")
    }

    private companion object {
        const val TAIL = 24
        /** 一次最多整理这么多字。 */
        const val TIDY_MAX = 3000
        /** 只糊掉文字和细节，后面的形状和颜色要透得出来；再大就成一片雾，不像玻璃了。 */
        const val BLUR = 26
        /** 说完后这么久之内改的字都算在纠错。键盘是自己的，不用像读屏那样只看一分钟。 */
        const val WATCH_MS = 5 * 60_000L
        const val MOST = 20_000
        val LETTERS = ('a'..'z') + ('A'..'Z')
        val LATIN = setOf(
            InputType.TYPE_TEXT_VARIATION_URI,
            InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS,
            InputType.TYPE_TEXT_VARIATION_WEB_EMAIL_ADDRESS,
        )
    }
}
