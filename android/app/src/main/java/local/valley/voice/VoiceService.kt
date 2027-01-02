package local.valley.voice

import android.app.KeyguardManager
import android.app.Service
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.PowerManager
import android.os.SystemClock
import org.json.JSONObject
import kotlin.concurrent.thread

/**
 * 键盘的语音后端。键盘自己跑在 `:ime` 进程，识别模型留在主进程，模型再大也拖不垮打字。
 * 键盘活着就一直绑着这里：主进程被系统清掉后会被自动拉起，顺便把掉线的悬浮球接回来。
 */
class VoiceService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var store: Store
    private lateinit var dictation: Dictation
    private var client: Messenger? = null
    private var checkedAt = 0L

    /** 键盘写的字，改词由键盘自己报过来，不靠读屏。[seen] 是最近一次报的样子，用完即丢。 */
    private lateinit var learner: LearnWatcher
    @Volatile private var seen: LearnWatcher.Seen? = null
    private var undo: (((MessageView.UndoResult) -> Unit) -> Unit)? = null

    private fun look(d: Bundle, field: Int) {
        val before = d.getString("before")
        val at = before?.length ?: 0
        seen = LearnWatcher.Seen(d.getString("app").orEmpty(), field, false, before?.plus(d.getString("after").orEmpty()), at, at, at >= 2000)
    }

    /** 个人词库交给键盘，九键打字和语音识别认同一批词。词库没变就不重复送。 */
    private var lent = -1L
    private fun lendWords() {
        val rev = store.wordsRevision
        if (rev == lent) return
        lent = rev
        thread(name = "valley-lend") {
            Core.ensureStoreSync(this)
            val all = runCatching { JSONObject(Core.getWords()).optJSONArray("words") }.getOrNull()
            if (all == null) {
                main.post { lent = -1L }
                return@thread
            }
            val words = (0 until all.length()).map(all::getJSONObject)
                .filter { !it.optBoolean("deleted") && it.optString("state") == "active" }
                .map { it.optString("canonical") }.filter { it.isNotBlank() && '\n' !in it }
            main.post { send(WORDS) { putString("text", words.joinToString("\n")) } }
        }
    }

    private val preload = Runnable { Core.preloadIfIdle(this) }

    /** 说完以后还要拿这段话做什么：直接上屏、翻译、问一问。 */
    private var job = TYPE
    private var selected = ""
    /** 听写已经结束、后续还没做完，键盘那边先别回到按键。 */
    private var held = false
    private var turn = 0

    private val ui = object : Dictation.Ui {
        override fun phase(phase: Dictation.Phase, work: Dictation.Work) {
            if (phase == Dictation.Phase.IDLE && job != TYPE) held = true
            else send(
                PHASE,
                when {
                    phase != Dictation.Phase.WORKING || work == Dictation.Work.ASR -> phase.ordinal
                    work == Dictation.Work.POLISH -> POLISHING
                    else -> CLOUD
                },
            )
            main.removeCallbacks(level)
            if (phase == Dictation.Phase.RECORDING) main.post(level)
            BallService.current?.settleSoon()
            if (phase == Dictation.Phase.RECORDING) heardAt = SystemClock.elapsedRealtime()
        }

        override fun deliver(out: Outcome, at: Dictation.Stamp) {
            Dictation.timing(out, at, "keyboard")
            if (job != TYPE) return follow(out.text)
            if (!keyboardShown) BallService.current?.say("写好了，回到输入框就能插入")
            send(TEXT) { putString("text", out.text) }
            if (out.note.isNotEmpty()) say(out.note)
        }

        override fun say(text: String) {
            release()
            send(SAY) { putString("text", text) }
        }
        override fun failed() {
            release()
            send(FAILED)
        }
    }

    private fun release() {
        if (!held) return
        held = false
        job = TYPE
        send(PHASE, Dictation.Phase.IDLE.ordinal)
    }

    /** 字已经认出来了，再联网翻译或回答。原话照常进历史。 */
    private fun follow(text: String) {
        val ask = job == ASK
        val mine = ++turn
        val with = selected
        send(PHASE, if (ask) THINKING else TRANSLATING)
        thread(name = "valley-follow") {
            val lang = Lang.of(store.voiceLang)
            val r = runCatching {
                JSONObject(
                    if (ask) Core.askText(Core.API, store.apiKey, Core.CLOUD_MODEL, text, with)
                    else Core.translateText(Core.API, store.apiKey, Core.CLOUD_MODEL, text, lang.zh, lang.nativeName),
                )
            }.getOrDefault(JSONObject())
            main.post {
                if (mine != turn) return@post
                release()
                val out = r.optString("text")
                val why = r.optString("message").ifEmpty { "没成功，请重试" }
                when {
                    ask -> send(ANSWER) {
                        putString("question", text)
                        putString("text", out.ifEmpty { why })
                        putBoolean("ok", out.isNotEmpty())
                    }
                    // 没翻成也别让人白说：原话照样给出去。
                    out.isEmpty() -> {
                        send(TEXT) { putString("text", text) }
                        send(SAY) { putString("text", "没翻译成，先写了原话：$why") }
                    }
                    else -> send(TEXT) {
                        putString("text", out)
                        putBoolean("made", true)
                    }
                }
            }
        }
    }

    private val level = object : Runnable {
        override fun run() {
            if (dictation.phase != Dictation.Phase.RECORDING) return
            send(LEVEL, (dictation.meter * 1000).toInt())
            if (!keyboardShown && forgotten()) return dictation.finish(null)
            main.postDelayed(this, 33)
        }
    }

    /** 键盘不在屏幕上时最近一次听到说话。 */
    private var heardAt = 0L
    private var checked = 0L

    /** 键盘收起后录音不停，但不能一直忘在那里：锁屏、熄屏，或者一分钟没人说话，就当说完了。 */
    private fun forgotten(): Boolean {
        val now = SystemClock.elapsedRealtime()
        if (dictation.level > 0.3f) heardAt = now
        if (now - heardAt > 60_000) return true
        if (now - checked < 500) return false
        checked = now
        return !getSystemService(PowerManager::class.java).isInteractive || getSystemService(KeyguardManager::class.java).isKeyguardLocked
    }

    /** 键盘收起时录音的样子和按钮都交给悬浮球。 */
    fun tapped() {
        if (dictation.phase != Dictation.Phase.RECORDING) return
        job = TYPE
        dictation.finish(null)
    }

    fun dropped(): Boolean {
        turn++
        job = TYPE
        return dictation.cancel().also { release() }
    }

    override fun onCreate() {
        super.onCreate()
        current = this
        store = Store(this)
        dictation = Dictation(this, store, ui)
        learner = LearnWatcher(this, store, 5 * 60_000L, { seen }) { text, back ->
            undo = back
            send(LEARNED, if (back != null) 1 else 0) { putString("text", text) }
            lendWords()
        }
        main.postDelayed(::reviveBall, 3000)
    }

    override fun onBind(intent: Intent?): IBinder = Messenger(object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) = onMessage(msg)
    }).binder

    override fun onUnbind(intent: Intent?): Boolean {
        client = null
        shown(false)
        dictation.unprime()
        dictation.cancel()
        return false
    }

    override fun onDestroy() {
        if (current === this) current = null
        main.removeCallbacksAndMessages(null)
        learner.stop()
        shown(false)
        dictation.cancel()
        super.onDestroy()
    }

    private fun onMessage(msg: Message) {
        val d = msg.data
        when (msg.what) {
            HELLO -> {
                client = msg.replyTo
                lent = -1L
                lendWords()
            }
            SHOWN -> {
                shown(true)
                lendWords()
                // 载入识别模型很重，等键盘滑完再开始，别和弹出动画抢。
                main.removeCallbacks(preload)
                main.postDelayed(preload, 450)
                reviveBall()
            }
            HIDDEN -> {
                shown(false)
                main.removeCallbacks(preload)
                dictation.unprime()
                heardAt = SystemClock.elapsedRealtime()
                // 悬浮球没开就没有地方能看到、能结束，只好就此说完。
                if (dictation.phase == Dictation.Phase.RECORDING && BallService.current == null) tapped()
                if (Dictation.active == null) Core.ensureRest(this)
            }
            START -> {
                turn++
                held = false
                job = TYPE
                val around = d.getString("before")?.let { it to d.getString("after").orEmpty() }
                when (dictation.begin(BallService.current?.reader, d.getString("app"), around)) {
                    Dictation.Start.OK -> {
                        learner.stop("开始新录音")
                        BallService.current?.stopLearning()
                    }
                    Dictation.Start.BUSY -> refuse("悬浮球正在听写，先结束它")
                    Dictation.Start.SETUP -> {
                        refuse("先在山谷里允许麦克风并下好识别模型")
                        send(SETUP)
                    }
                }
            }
            PRIME -> if (msg.arg1 == 1) dictation.prime() else dictation.unprime()
            FINISH -> {
                job = msg.arg1
                selected = d.getString("selected").orEmpty()
                dictation.finish(d.getString("app"))
            }
            CANCEL -> {
                turn++
                job = TYPE
                dictation.cancel()
                release()
            }
            RETRY -> if (!dictation.retry()) refuse("录音已经清掉了，请重说一遍")
            FORGET -> Core.clearFailed()
            TIDY -> {
                val text = d.getString("text").orEmpty()
                thread(name = "valley-tidy") {
                    val r = runCatching { JSONObject(Core.tidyText(Core.API, store.apiKey, Core.CLOUD_MODEL, text)) }.getOrDefault(JSONObject())
                    val out = r.optString("text")
                    main.post { send(TIDIED, if (out.isEmpty()) 0 else 1) { putString("text", out.ifEmpty { r.optString("message").ifEmpty { "没成功，请重试" } }) } }
                }
            }
            COMMITTED -> {
                look(d, msg.arg1)
                learner.startAfterCommit(d.getString("app"), msg.arg1, d.getString("text").orEmpty())
            }
            EDITED -> {
                look(d, msg.arg1)
                learner.changed()
            }
            UNDO -> undo?.let { back ->
                undo = null
                back { r ->
                    lendWords()
                    send(SAY) { putString("text", if (r.kind == MessageView.UndoResultKind.OK) "已撤销" + r.message else r.message) }
                }
            }
        }
    }

    private fun refuse(why: String) {
        send(PHASE, Dictation.Phase.IDLE.ordinal)
        send(SAY) { putString("text", why) }
    }

    private fun shown(on: Boolean) {
        if (keyboardShown == on) return
        keyboardShown = on
        BallService.current?.settleSoon()
        // 悬浮球服务没开就没人能看，键盘按系统主题来、玻璃加厚。
        BallService.current?.watchBehind(on) { p -> send(SHADE) { putIntArray("page", p?.pack()) } } ?: if (on) send(SHADE) else Unit
    }

    /** 悬浮球开过、系统里还勾着、服务却没了，就是被系统清掉了。有授权就直接接回来。 */
    private fun reviveBall() {
        val now = SystemClock.elapsedRealtime()
        if (now - checkedAt < 30_000 && checkedAt != 0L) return
        checkedAt = now
        if (store.a11yEverEnabled && BallAlert.checkA11yState(this) == A11yState.FAULTED) BallAlert.tryEnableAccessibility(this)
    }

    private fun send(what: Int, arg: Int = 0, fill: (Bundle.() -> Unit)? = null) {
        val msg = Message.obtain(null, what, arg, 0)
        if (fill != null) msg.data = Bundle().apply(fill)
        runCatching { client?.send(msg) }
    }

    companion object {
        /** 悬浮球和它在同一个进程，键盘不在时从这里接手。 */
        @Volatile var current: VoiceService? = null
            private set

        /** 山谷键盘正显示在屏幕上：它自己有语音键，悬浮球让开。 */
        @Volatile var keyboardShown = false
            private set

        // 键盘 → 服务
        const val HELLO = 1
        const val SHOWN = 2
        const val HIDDEN = 3
        const val START = 4
        const val FINISH = 5
        const val CANCEL = 6
        const val RETRY = 7
        const val FORGET = 8
        const val COMMITTED = 9
        const val PRIME = 10
        const val EDITED = 11
        const val UNDO = 12
        const val TIDY = 13

        // 服务 → 键盘
        const val PHASE = 20
        const val LEVEL = 21
        const val TEXT = 22
        const val SAY = 23
        const val FAILED = 24
        const val SETUP = 25
        const val ANSWER = 26
        const val LEARNED = 27
        const val WORDS = 28
        const val SHADE = 29
        const val TIDIED = 30

        /** PHASE 的取值接在 [Dictation.Phase] 的序号后面。 */
        const val POLISHING = 3
        const val TRANSLATING = 4
        const val THINKING = 5
        const val CLOUD = 6

        /** FINISH 带的去向。 */
        const val TYPE = 0
        const val TRANSLATE = 1
        const val ASK = 2
    }
}
