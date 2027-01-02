package local.valley.voice

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/**
 * 一次口述从开麦到出字的全过程，悬浮球和键盘的语音键共用这一份。
 * 识别核心、麦克风都只有一套，所以同一时刻只允许一个 [active]。除注明外都在主线程调。
 */
class Dictation(private val context: Context, private val store: Store, private val ui: Ui) {
    enum class Phase { IDLE, RECORDING, WORKING }
    enum class Start { OK, BUSY, SETUP }
    /** WORKING 时具体在忙什么。CLOUD 是本地太慢、已经转给云端识别。 */
    enum class Work { ASR, POLISH, CLOUD }

    interface Ui {
        /** [work] 只在 WORKING 时有意义。 */
        fun phase(phase: Phase, work: Work)
        fun deliver(out: Outcome, at: Stamp)
        fun say(text: String)
        /** 识别失败但录音还在，可以 [retry]；放弃时调 [Core.clearFailed]。 */
        fun failed()
        fun keepScreenOn(on: Boolean) {}
    }

    class Stamp(val stopTap: Long, val micStopMs: Long, val screenWaitMs: Long, val dispatchMs: Long)

    private val main = Handler(Looper.getMainLooper())
    private val mic = Mic(context)
    private var screen: ScreenReader? = null
    private var mine = 0L
    private var micToken = 0L
    private var startedAt = 0L
    private var lastDictError = ""
    private var again: (() -> Unit)? = null

    var phase = Phase.IDLE
        private set
    private var work = Work.ASR
    val level: Float get() = mic.level
    val meter: Float get() = mic.meter

    private val stagePoll = object : Runnable {
        override fun run() {
            if (phase != Phase.WORKING) return
            val now = when (Core.workStage()) {
                2 -> Work.POLISH
                3 -> Work.CLOUD
                else -> Work.ASR
            }
            if (now != work) {
                work = now
                ui.phase(Phase.WORKING, now)
            }
            main.postDelayed(this, 60)
        }
    }

    private fun current(seq: Long) = seqs.get() == seq

    /** 先开着的麦：令牌，和开没开成。 */
    private var primed: Pair<Long, java.util.concurrent.FutureTask<Boolean>>? = null

    /** 手指刚按下、还不知道是不是要说话，先把麦打开收着，免得丢掉头一个字；不是就 [unprime]。 */
    fun prime() {
        if (active != null || primed != null || context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) return
        val token = mic.prime()
        val opening = java.util.concurrent.FutureTask { mic.start(token) }
        primed = token to opening
        thread(name = "valley-mic-start") { opening.run() }
    }

    fun unprime() {
        val (token, _) = primed ?: return
        primed = null
        thread(name = "valley-mic-stop") { mic.stop(token = token) }
    }

    /** [around] 是键盘自己读到的光标前后文字，没有无障碍读屏时拿它顶上。 */
    fun begin(reader: ScreenReader?, app: String?, around: Pair<String, String>? = null): Start {
        if (active != null) {
            unprime()
            return Start.BUSY
        }
        val model = Core.model(context)
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED || (model == null && !store.cloudAlways)) {
            unprime()
            return Start.SETUP
        }
        Core.clearFailed()
        again = null
        active = this
        val seq = seqs.incrementAndGet()
        mine = seq
        // 先立刻切到录音态给出手感反馈，麦克风初始化放到后台线程，第一次点球不再卡顿。
        phase = Phase.RECORDING
        startedAt = System.currentTimeMillis()
        ui.keepScreenOn(true)
        ui.phase(phase, Work.ASR)
        Core.start(model?.path.orEmpty(), seq)
        val ready = primed
        primed = null
        val token = ready?.first ?: mic.reserve()
        micToken = token
        if (ready != null) mic.claim()
        thread(name = "valley-mic-start") {
            if (!(ready?.second?.get() ?: mic.start(token))) {
                main.post {
                    if (phase == Phase.RECORDING && current(seq)) {
                        cancel()
                        ui.say("麦克风打不开")
                    }
                }
            }
        }
        LanAsr.attach(context.applicationContext)
        val how = how(app)
        val always = store.cloudAlways
        // 180ms 极速探活：电脑在线锁定 LAN GPU 通道，不在家立刻预热本机模型；绝不卡录音。
        thread(name = "valley-lan-probe") {
            Core.setCloud(JSONObject().put("when", store.cloudWhen).put("key", store.asrKey).put("after_ms", store.cloudAfterMs).toString())
            if (always) {
                // 每段都走云端，不占内存预热本机模型，也不提前整理。
                if (current(seq)) Core.ensureStoreSync(context)
                return@thread
            }
            val lan = LanAsr.probe(context)
            if (!current(seq)) return@thread
            Core.setLanAsr(lan)
            if (!lan) {
                Core.warm(context) { err ->
                    if (err != lastDictError) {
                        lastDictError = err
                        main.post { ui.say("词典读取失败，先用自带词典：$err") }
                    }
                }
            }
            // 词典要先装好，提前整理的前文才和最后对得上。
            Core.ensureStoreSync(context)
            Core.polishAhead(how, seq)
        }
        if (store.deep && store.readScreen && store.hasApiKey && !always) {
            screen = reader
            if (reader != null) reader.start { store.apiKey.isNotBlank() }
            else if (around != null) Core.pushScreen("", around.first, around.second, "", 0)
        }
        main.postDelayed({
            if (phase == Phase.RECORDING && current(seq) && (!mic.heard || mic.silenced)) ui.say("麦克风无声音，请检查占用或静音")
        }, 2200)
        return Start.OK
    }

    /** 取消本次口述：后台结果不再上屏，也不写历史。 */
    fun cancel(): Boolean {
        if (phase == Phase.IDLE) return false
        seqs.incrementAndGet()
        mic.stop()
        screen?.cancel()
        Core.cancel()
        close()
        return true
    }

    fun finish(app: String?) {
        if (phase != Phase.RECORDING) return
        val seq = mine
        val stopping = micToken
        val stopTap = SystemClock.elapsedRealtime()
        val silenced = mic.silenced
        val started = startedAt
        val deep = store.deep
        working()
        thread(name = "valley-finish") {
            val mic0 = SystemClock.elapsedRealtime()
            mic.stop(drainMs = 200, token = stopping)
            val micStopMs = SystemClock.elapsedRealtime() - mic0

            // 停麦立刻提交尾段音频开始识别，让读屏收尾与最后一段识别完全并行，消除最多 400ms 串行等待。
            if (!current(seq)) return@thread
            Core.flushTail(seq)

            val scr0 = SystemClock.elapsedRealtime()
            screen?.stopAndAwait(ScreenReader.STOP_WAIT_MS)
            val screenWaitMs = SystemClock.elapsedRealtime() - scr0

            val how = how(app, if (store.keepAudio) Recordings.pending(context, seq).path else "")
            fun process(retry: Boolean, tap: Long) {
                if (!current(seq)) return
                val asked = JSONObject(how).put("waited_ms", SystemClock.elapsedRealtime() - tap).toString()
                val out = Outcome(if (retry) Core.retryFailed(asked) else Core.finish(asked, seq))
                Core.logDebugOutcome(context, app, out)
                if (out.error.isNotEmpty() || out.text.isBlank()) Recordings.pending(context, seq).delete()
                // 立刻切回主线程先上屏，绝不让 SQLite 写盘阻塞出字。
                main.post {
                    if (!current(seq)) return@post
                    close()
                    val at = Stamp(tap, micStopMs, screenWaitMs, SystemClock.elapsedRealtime() - tap)
                    when {
                        out.error.isNotEmpty() -> {
                            timing(out, at, "error")
                            if (!out.retryable) ui.say(out.error) else {
                                again = {
                                    active = this
                                    working()
                                    thread(name = "valley-retry") { process(true, SystemClock.elapsedRealtime()) }
                                }
                                ui.failed()
                            }
                        }
                        out.text.isBlank() -> {
                            timing(out, at, "empty")
                            ui.say(if (silenced) "麦克风被别的应用占着" else "没听到说话")
                        }
                        else -> {
                            ui.deliver(out, at)
                            thread(name = "valley-save-history") { save(out, at, started, app, deep, seq) }
                        }
                    }
                }
            }
            process(false, stopTap)
        }
    }

    /** 用上次失败留下的录音再识别一次；录音已经不在了返回 false。 */
    fun retry(): Boolean {
        val run = again ?: return false
        if (active != null || !current(mine)) return false
        again = null
        run()
        return true
    }

    private fun how(app: String?, audio: String = "") = JSONObject()
        .put("audio", audio)
        .put("deep", store.deep)
        .put("base", Core.API)
        .put("model", Core.CLOUD_MODEL)
        .put("key", if (store.deep) store.apiKey else "")
        .put("style", styleFor(app))
        .toString()

    private fun working() {
        phase = Phase.WORKING
        work = Work.ASR
        ui.phase(phase, work)
        main.removeCallbacks(stagePoll)
        main.postDelayed(stagePoll, 60)
    }

    private fun close() {
        phase = Phase.IDLE
        if (active === this) active = null
        screen = null
        main.removeCallbacks(stagePoll)
        Core.rest(context)
        ui.keepScreenOn(false)
        ui.phase(phase, Work.ASR)
    }

    private fun save(out: Outcome, at: Stamp, started: Long, app: String?, deep: Boolean, seq: Long) {
        val t0 = SystemClock.elapsedRealtime()
        val saved = Core.saveOutcomeToHistory(
            context, started, app, deep, out,
            micStopMs = at.micStopMs, screenWaitMs = at.screenWaitMs, commitDispatchMs = at.dispatchMs,
        )
        Core.lastTiming = Core.lastTiming?.copy(dbSaveMs = SystemClock.elapsedRealtime() - t0)
        if (saved != null) {
            Recordings.keep(context, seq, saved)
            SyncManager.triggerAfter(context, 2000L)
        } else Recordings.pending(context, seq).delete()
    }

    companion object {
        private val seqs = AtomicLong(0L)

        /** 正在口述的那一个；null 表示识别核心空闲。 */
        @Volatile var active: Dictation? = null
            private set

        fun timing(out: Outcome, at: Stamp, status: String, readbackMs: Long = 0L, dispatchMs: Long = at.dispatchMs) {
            Core.lastTiming = Core.StageTiming(
                atMs = System.currentTimeMillis(),
                audioMs = out.audioMs,
                micStopMs = at.micStopMs,
                screenWaitMs = at.screenWaitMs,
                loadMs = out.loadMs,
                asrQueueMs = out.asrQueueMs,
                asrMs = out.asrMs,
                asrWaitMs = out.asrWaitMs,
                polishMs = out.polishMs,
                commitDispatchMs = dispatchMs,
                dbSaveMs = 0L,
                readbackMs = readbackMs,
                readbackStatus = status,
                chars = out.text.length,
                segments = out.segments,
                asrBackend = out.asrBackend,
            )
            Log.i(
                "Valley",
                "TIMING ${out.timing} backend=${out.asrBackend} mic_stop=${at.micStopMs} scr_wait=${at.screenWaitMs} commit=$dispatchMs " +
                    "readback=$status/${readbackMs}ms chars=${out.text.length} err=${out.error.isNotEmpty()}",
            )
        }

        private val AGENT = setOf(
            "com.openai.chatgpt",
            "ai.x.grok",
            "com.google.android.apps.bard",
            "com.google.android.googlequicksearchbox",
            "com.deepseek.chat",
            "com.larus.doubaom",
            "com.anthropic.claude",
            "com.moonshot.kimichat",
            "ai.perplexity.app.android",
            "com.manus.im.app",
        )
        private val CHAT = setOf(
            "com.tencent.mm",
            "com.tencent.mobileqq",
            "org.telegram.messenger",
            "com.alibaba.android.rimet",
            "com.ss.android.lark",
            "com.discord",
            "com.whatsapp",
            "com.xingin.xhs",
            "tv.danmaku.bili",
        )

        private fun styleFor(app: String?): String = when (app) {
            in AGENT -> "agent"
            in CHAT -> "chat"
            else -> "general"
        }
    }
}
