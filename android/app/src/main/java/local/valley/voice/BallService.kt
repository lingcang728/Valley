package local.valley.voice

import android.Manifest
import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.InputMethod
import android.animation.ValueAnimator
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread

/**
 * 悬浮球。只在开口、说完、写字这三个时刻干活，空闲时只听“键盘弹出 / 收起”。
 * 往输入框写字走系统的无障碍输入通道；整理模式下按设置开关在后台读取屏幕可见文字辅助纠错（密码框不读）。
 */
class BallService : AccessibilityService(), BallView.Callbacks, SharedPreferences.OnSharedPreferenceChangeListener {
    private enum class Phase { IDLE, RECORDING, WORKING }

    private class Target(val app: String?, val field: Int)

    private val main = Handler(Looper.getMainLooper())
    private lateinit var wm: WindowManager
    private lateinit var store: Store
    private lateinit var mic: Mic
    private lateinit var screen: ScreenReader
    private lateinit var learner: LearnWatcher

    private var ball: BallView? = null
    private var hidingBall: BallView? = null
    private var moveAnim: ValueAnimator? = null
    private val ballAt = window(BallView.WINDOW, BallView.WINDOW)
    private var message: View? = null

    private var phase = Phase.IDLE
    private var recordingStartedAt = 0L
    private var lastNote = ""
    private var lastDictError = ""
    private var probeReceiver: BroadcastReceiver? = null
    private var screenOffReceiver: BroadcastReceiver? = null
    private val dictationSeq = AtomicLong(0L)
    private var stagePolling = false
    private val stagePoll = object : Runnable {
        override fun run() {
            if (!stagePolling || phase != Phase.WORKING) return
            if (Core.workStage() >= 2) ball?.show(BallView.State.POLISHING)
            main.postDelayed(this, 60)
        }
    }

    private val settle = Runnable { settleNow() }
    private val hideMessage = Runnable { dismissMessage() }

    // ------------------------------------------------------------------ 生命周期

    override fun onServiceConnected() {
        wm = getSystemService(WindowManager::class.java)
        store = Store(this)
        mic = Mic(this)
        screen = ScreenReader(this)
        learner = LearnWatcher(this, store) { msg, undo ->
            showMessage(
                MessageView.learnToast(
                    this,
                    msg,
                    undo,
                    holdOpen = { main.removeCallbacks(hideMessage) },
                    close = ::dismissMessage,
                ),
                if (undo != null) 6000 else 4000,
            )
        }
        store.clearLegacyCloudPrefs()
        store.onChange(this, true)
        val off = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                if (intent?.action == Intent.ACTION_SCREEN_OFF && phase == Phase.IDLE) {
                    Core.scheduleShortRest(this@BallService, 30_000L)
                }
            }
        }
        registerReceiver(off, IntentFilter(Intent.ACTION_SCREEN_OFF), Context.RECEIVER_NOT_EXPORTED)
        screenOffReceiver = off
        SyncManager.syncWatching(applicationContext)
        thread(name = "valley-store-init") {
            Core.ensureStoreSync(this@BallService)
        }
        if (BuildConfig.DEBUG) {
            val r = object : BroadcastReceiver() {
                override fun onReceive(context: Context?, intent: Intent?) {
                    thread(name = "valley-probe") {
                        val snap = runCatching { screen.readOnce() }.getOrNull()
                        if (snap == null) {
                            Log.i(TAG, "SCREEN_PROBE null")
                        } else {
                            val stats = runCatching {
                                Core.probeScreen(snap.title, snap.before, snap.after, snap.visible)
                            }.getOrDefault("{}")
                            Log.i(TAG, "SCREEN_PROBE pkg=${snap.pkg} ms=${snap.ms} nodes=${snap.nodes} ${snap.rootInfo} stats=$stats")
                        }
                    }
                }
            }
            registerReceiver(r, IntentFilter(ACTION_DEBUG_PROBE), Context.RECEIVER_EXPORTED)
            probeReceiver = r
        }
        running = true
        Log.i(TAG, "onServiceConnected running=true")
        store.a11yEverEnabled = true
        store.a11yDropNotified = false
        BallAlert.clearDroppedAlert(this)
        BallAlert.scheduleWatchdog(this)
        store.bumpServiceState()
        settleNow()
    }

    override fun onUnbind(intent: Intent?): Boolean {
        Log.i(TAG, "onUnbind")
        running = false
        if (::store.isInitialized) {
            store.bumpServiceState()
            if (store.a11yEverEnabled && !store.a11yDropNotified) {
                store.a11yDropNotified = true
                BallAlert.notifyDropped(
                    this,
                    "无障碍服务已断开，悬浮球暂时无法出现，点此重新开启。",
                )
            }
        }
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        running = false
        if (::store.isInitialized) store.bumpServiceState()
        SyncManager.stopWatching(applicationContext)
        probeReceiver?.let { runCatching { unregisterReceiver(it) } }
        probeReceiver = null
        screenOffReceiver?.let { runCatching { unregisterReceiver(it) } }
        screenOffReceiver = null
        if (::store.isInitialized) store.onChange(this, false)
        if (::screen.isInitialized) screen.cancel()
        if (::learner.isInitialized) learner.stop()
        dictationSeq.incrementAndGet()
        Core.clearFailed()
        if (phase != Phase.IDLE) {
            mic.stop()
            Core.cancel()
        }
        main.removeCallbacksAndMessages(null)
        listOf(ball, message).forEach { v -> v?.let { runCatching { wm.removeView(it) } } }
        super.onDestroy()
    }

    override fun onCreateInputMethod(): InputMethod = object : InputMethod(this@BallService) {
        override fun onStartInput(attribute: EditorInfo, restarting: Boolean) {
            super.onStartInput(attribute, restarting)
            if (::learner.isInitialized) learner.onStartInput(attribute)
        }

        override fun onFinishInput() {
            super.onFinishInput()
            if (::learner.isInitialized) learner.onFinishInput()
        }

        override fun onUpdateSelection(
            oldSelStart: Int,
            oldSelEnd: Int,
            newSelStart: Int,
            newSelEnd: Int,
            candidatesStart: Int,
            candidatesEnd: Int,
        ) {
            super.onUpdateSelection(oldSelStart, oldSelEnd, newSelStart, newSelEnd, candidatesStart, candidatesEnd)
            if (::learner.isInitialized) learner.onSelectionChanged(candidatesStart, candidatesEnd)
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = settleSoon()

    override fun onConfigurationChanged(newConfig: Configuration) = settleSoon()

    override fun onSharedPreferenceChanged(prefs: SharedPreferences?, key: String?) {
        if (key == "only_typing") settleSoon()
        if (key == "lan_peer") SyncManager.syncWatching(applicationContext)
        if (key == "learn_auto" && !store.learnAuto && ::learner.isInitialized) learner.stop("开关已关")
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        Core.clearFailed()
        if (retryVisible) dismissMessage()
        if (phase != Phase.IDLE) return
        // UI_HIDDEN (20) 只是离开界面，不能当成 RUNNING_CRITICAL (15)。
        val critical = level == android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL ||
            level >= android.content.ComponentCallbacks2.TRIM_MEMORY_COMPLETE
        val nonResidentBg = !::store.isInitialized || level >= android.content.ComponentCallbacks2.TRIM_MEMORY_BACKGROUND
        if (critical || nonResidentBg) {
            Log.i(TAG, "onTrimMemory level=$level releasing model")
            Core.releaseNow()
        }
    }

    override fun onInterrupt() {}

    // ------------------------------------------------------------------ 小球摆哪

    private fun settleSoon() {
        main.removeCallbacks(settle)
        main.postDelayed(settle, 60)
    }

    private fun settleNow() {
        if (ball?.dragging == true) return
        val keyboard = Rect()
        val typing = windows.any { w ->
            (w.type == AccessibilityWindowInfo.TYPE_INPUT_METHOD).also { if (it) w.getBoundsInScreen(keyboard) }
        } && keyboard.height() > px(80)
        val locked = getSystemService(KeyguardManager::class.java).isKeyguardLocked
        // 智能随键盘驻留：键盘弹出取消释放倒计时并预热；键盘收起且空闲时确保 3 分钟倒计时在跑。
        if (phase == Phase.IDLE) {
            if (typing) Core.preloadIfIdle(this) else Core.ensureRest(this)
        }
        val show = !locked && (typing || !store.onlyWhileTyping || phase != Phase.IDLE)
        if (!show) {
            val b = ball ?: return
            if (hidingBall === b) return
            hidingBall = b
            moveAnim?.cancel()
            b.disappear {
                if (ball === b) {
                    runCatching { wm.removeView(b) }
                    ball = null
                }
                if (hidingBall === b) hidingBall = null
            }
            return
        }
        val screen = wm.maximumWindowMetrics.bounds
        val half = px(BallView.WINDOW) / 2
        var cy = (screen.height() * store.ballY).toInt()
        // 别压在键盘上。键盘收起后按记住的位置回去。
        if (typing) cy = minOf(cy, keyboard.top - half - px(6))
        val targetY = cy.coerceIn(px(48), screen.height() - px(120)) - half
        val targetX = if (store.ballRight) screen.width() - half * 2 else 0
        val b = ball
        if (b == null) {
            ballAt.x = targetX
            ballAt.y = targetY
            ball = BallView(this, this).also {
                it.right = store.ballRight
                wm.addView(it, ballAt)
                if (phase == Phase.WORKING) it.show(if (Core.workStage() >= 2) BallView.State.POLISHING else BallView.State.WORKING)
                if (phase == Phase.RECORDING) it.show(BallView.State.LISTENING)
                it.appearIn()
            }
        } else {
            if (hidingBall === b) hidingBall = null
            b.appearIn()
            if (b.right != store.ballRight) b.right = store.ballRight
            if (ballAt.x != targetX || ballAt.y != targetY) animateBallTo(targetX, targetY, b)
        }
    }

    /** 键盘顶起/落下时平滑过渡，不再瞬移。 */
    private fun animateBallTo(tx: Int, ty: Int, b: BallView) {
        moveAnim?.cancel()
        val sx = ballAt.x
        val sy = ballAt.y
        if (sx == tx && sy == ty) return
        moveAnim = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = 190
            interpolator = Ease.out
            addUpdateListener {
                val t = it.animatedValue as Float
                ballAt.x = (sx + (tx - sx) * t).toInt()
                ballAt.y = (sy + (ty - sy) * t).toInt()
                if (ball === b && b.isAttachedToWindow) runCatching { wm.updateViewLayout(b, ballAt) }
            }
            start()
        }
    }

    override fun dragBy(dx: Int, dy: Int) {
        moveAnim?.cancel()
        ballAt.x += dx
        ballAt.y += dy
        ball?.let { wm.updateViewLayout(it, ballAt) }
    }

    override fun dragEnd() {
        moveAnim?.cancel()
        val screen = wm.maximumWindowMetrics.bounds
        val size = px(BallView.WINDOW)
        val right = ballAt.x + size / 2 > screen.width() / 2
        ballAt.y = ballAt.y.coerceIn(px(48), screen.height() - px(120))
        store.ballRight = right
        store.ballY = (ballAt.y + size / 2f) / screen.height()
        ball?.right = right
        ValueAnimator.ofInt(ballAt.x, if (right) screen.width() - size else 0).apply {
            duration = 260
            interpolator = Ease.out
            addUpdateListener {
                ballAt.x = it.animatedValue as Int
                ball?.let { b -> wm.updateViewLayout(b, ballAt) }
            }
            start()
        }
    }

    // ------------------------------------------------------------------ 一次口述

    override fun tap() {
        when (phase) {
            Phase.IDLE -> begin()
            Phase.RECORDING -> done()
            Phase.WORKING -> {}
        }
    }

    /** 录音中或整理中长按悬浮球 0.45 秒：取消本次口述，整理结果不再上屏也不写历史。 */
    override fun cancel() {
        when (phase) {
            Phase.RECORDING -> {
                dictationSeq.incrementAndGet()
                mic.stop()
                screen.cancel()
                Core.cancel()
                close()
                say("已取消")
            }
            Phase.WORKING -> {
                dictationSeq.incrementAndGet()
                mic.stop()
                screen.cancel()
                Core.cancel()
                close()
                say("已取消")
            }
            Phase.IDLE -> {}
        }
    }

    override fun level(): Float = mic.level

    private fun begin() {
        val modelFile = Core.model(this)
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED || modelFile == null) {
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        dismissMessage()
        learner.stop("开始新录音")
        dictationSeq.incrementAndGet()
        // 先立刻切到录音态给出手感反馈，麦克风初始化放到后台线程，第一次点球不再卡顿。
        phase = Phase.RECORDING
        recordingStartedAt = System.currentTimeMillis()
        keepScreenOn(true)
        ball?.show(BallView.State.LISTENING)
        Core.start(modelFile.path, dictationSeq.get())
        LanAsr.attach(applicationContext)
        // 180ms 极速探活：电脑在线锁定 LAN GPU 通道，不在家立刻预热本机模型；绝不卡录音。
        val probeSeq = dictationSeq.get()
        thread(name = "valley-lan-probe") {
            val lan = LanAsr.probe(this@BallService)
            if (dictationSeq.get() != probeSeq) return@thread
            Core.setLanAsr(lan)
            if (!lan) {
                Core.warm(this@BallService) { err ->
                    if (err != lastDictError) {
                        lastDictError = err
                        main.post { say("词典读取失败，先用自带词典：$err") }
                    }
                }
            }
        }
        if (store.deep && store.readScreen && store.hasApiKey) {
            screen.start { store.apiKey.isNotBlank() }
        }
        val token = mic.reserve()
        micToken = token
        main.postDelayed({
            if (phase == Phase.RECORDING && dictationSeq.get() == probeSeq && (!mic.heard || mic.silenced))
                say("麦克风无声音，请检查占用或静音")
        }, 2200)
        thread(name = "valley-mic-start") {
            val ok = mic.start(token)
            if (!ok) {
                main.post {
                    if (phase == Phase.RECORDING && dictationSeq.get() == probeSeq) {
                        Core.cancel()
                        close()
                        say("麦克风打不开")
                    }
                }
            }
        }
    }

    /** 说长段话时手不碰屏幕，别让系统熄屏。 */
    private fun keepScreenOn(on: Boolean) {
        val flag = LayoutParams.FLAG_KEEP_SCREEN_ON
        ballAt.flags = if (on) ballAt.flags or flag else ballAt.flags and flag.inv()
        ball?.let { wm.updateViewLayout(it, ballAt) }
    }

    private var micToken = 0L

    private fun done() {
        if (phase != Phase.RECORDING) return
        phase = Phase.WORKING
        val mySeq = dictationSeq.get()
        val stopping = micToken
        val tStopTap = SystemClock.elapsedRealtime()
        val silenced = mic.silenced
        ball?.show(BallView.State.WORKING)
        stagePolling = true
        main.removeCallbacks(stagePoll)
        main.postDelayed(stagePoll, 60)
        val target = target()
        val startedAt = if (recordingStartedAt > 0L) recordingStartedAt else System.currentTimeMillis()
        val deepMode = store.deep
        thread(name = "valley-finish") {
            val tMic0 = SystemClock.elapsedRealtime()
            mic.stop(drainMs = 200, token = stopping)
            val micStopMs = SystemClock.elapsedRealtime() - tMic0

            // 停麦立刻提交尾段音频开始 ASR，让读屏收尾与最后一段识别完全并行，消除最多 400ms 串行等待。
            if (dictationSeq.get() != mySeq) return@thread
            Core.flushTail(mySeq)

            val tScr0 = SystemClock.elapsedRealtime()
            screen.stopAndAwait(ScreenReader.STOP_WAIT_MS)
            val screenWaitMs = SystemClock.elapsedRealtime() - tScr0

            val how = JSONObject()
                .put("deep", deepMode)
                .put("base", "https://api.deepseek.com")
                .put("model", "deepseek-flash")
                .put("key", if (deepMode) store.apiKey else "")
                .put("style", styleFor(target.app))
            fun process(retry: Boolean, tStopTap: Long) {
                if (dictationSeq.get() != mySeq) return
                val out = Outcome(if (retry) Core.retryFailed(how.toString()) else Core.finish(how.toString(), mySeq))
                Core.logDebugOutcome(this@BallService, target.app, out)

                // 立刻切回主线程先上屏，绝不让 SQLite 写盘阻塞 commitText。
                main.post {
                    // 已被长按取消：后台结果直接丢弃，绝不上屏、绝不写历史。
                    if (dictationSeq.get() != mySeq) return@post
                    close()
                    val commitDispatchMs = SystemClock.elapsedRealtime() - tStopTap
                    when {
                        out.error.isNotEmpty() -> {
                            recordTiming(out, micStopMs, screenWaitMs, commitDispatchMs, 0L, 0L, "error")
                            if (!out.retryable) say(out.error) else {
                                showMessage(MessageView.retry(this@BallService, again = {
                                    if (phase == Phase.IDLE && retryVisible && dictationSeq.get() == mySeq) {
                                        retryVisible = false
                                        dismissMessage()
                                        phase = Phase.WORKING
                                        ball?.show(BallView.State.WORKING)
                                        thread(name = "valley-retry") { process(true, SystemClock.elapsedRealtime()) }
                                    }
                                }, close = ::dismissMessage), 180000)
                                retryVisible = true
                            }
                        }
                        out.text.isBlank() -> {
                            recordTiming(out, micStopMs, screenWaitMs, commitDispatchMs, 0L, 0L, "empty")
                            say(if (silenced) "麦克风被别的应用占着" else "没听到说话")
                        }
                        else -> {
                            deliver(out, target, tStopTap, micStopMs, screenWaitMs, commitDispatchMs)
                            thread(name = "valley-save-history") {
                                val tDb0 = SystemClock.elapsedRealtime()
                                val saved = Core.saveOutcomeToHistory(
                                    this@BallService,
                                    startedAt,
                                    target.app,
                                    deepMode,
                                    out,
                                    micStopMs = micStopMs,
                                    screenWaitMs = screenWaitMs,
                                    commitDispatchMs = commitDispatchMs,
                                )
                                val dbSaveMs = SystemClock.elapsedRealtime() - tDb0
                                Core.lastTiming = Core.lastTiming?.copy(dbSaveMs = dbSaveMs)
                                if (saved) {
                                    SyncManager.triggerAfter(this@BallService, 2000L)
                                }
                            }
                        }
                    }
                }
            }
            process(false, tStopTap)
        }
    }

    private fun recordTiming(
        out: Outcome,
        micStopMs: Long,
        screenWaitMs: Long,
        commitDispatchMs: Long,
        dbSaveMs: Long,
        readbackMs: Long,
        readbackStatus: String,
    ) {
        Core.lastTiming = Core.StageTiming(
            atMs = System.currentTimeMillis(),
            audioMs = out.audioMs,
            micStopMs = micStopMs,
            screenWaitMs = screenWaitMs,
            loadMs = out.loadMs,
            asrQueueMs = out.asrQueueMs,
            asrMs = out.asrMs,
            asrWaitMs = out.asrWaitMs,
            polishMs = out.polishMs,
            commitDispatchMs = commitDispatchMs,
            dbSaveMs = dbSaveMs,
            readbackMs = readbackMs,
            readbackStatus = readbackStatus,
            chars = out.text.length,
            segments = out.segments,
            asrBackend = out.asrBackend,
        )
        Log.i(
            TAG,
            "TIMING ${out.timing} backend=${out.asrBackend} mic_stop=$micStopMs scr_wait=$screenWaitMs commit=$commitDispatchMs " +
                "readback=$readbackStatus/${readbackMs}ms chars=${out.text.length} err=${out.error.isNotEmpty()}",
        )
    }

    private fun close() {
        phase = Phase.IDLE
        stagePolling = false
        main.removeCallbacks(stagePoll)
        Core.rest(this)
        keepScreenOn(false)
        ball?.show(BallView.State.IDLE)
        settleSoon()
    }

    // ------------------------------------------------------------------ 写进输入框

    private fun target() = inputMethod?.currentInputEditorInfo.let { Target(it?.packageName, it?.fieldId ?: 0) }

    private fun deliver(
        out: Outcome,
        was: Target,
        tStopTap: Long,
        micStopMs: Long,
        screenWaitMs: Long,
        commitDispatchMs: Long,
    ) {
        val input = inputMethod
        val info = input?.currentInputEditorInfo
        val connection = input?.currentInputConnection
        val now = target()
        when {
            input == null || !input.currentInputStarted || info == null || connection == null -> {
                recordTiming(out, micStopMs, screenWaitMs, commitDispatchMs, 0L, 0L, "no_input")
                card(out.text, "没有正在打字的输入框")
            }
            ScreenReader.isSecret(info) -> {
                recordTiming(out, micStopMs, screenWaitMs, commitDispatchMs, 0L, 0L, "secret_blocked")
                card(out.text, "密码框里不写字")
            }
            now.app != was.app || now.field != was.field -> {
                recordTiming(out, micStopMs, screenWaitMs, commitDispatchMs, 0L, 0L, "switched_input")
                card(out.text, "你换了输入框")
            }
            else -> {
                connection.commitText(out.text, 1, null)
                val dispatchedMs = SystemClock.elapsedRealtime() - tStopTap
                ball?.done()
                // 没填 Key 说一次就够，别每句都弹。
                if (out.note.isNotEmpty() && out.note != lastNote) say(out.note)
                lastNote = out.note
                // 有的输入框会悄悄拒收。读得回来就核对，对不上就把字留给用户；写进去了就启动改词观察。
                thread(name = "valley-verify") {
                    Thread.sleep(150)
                    val tail = out.text.filterNot(Char::isWhitespace).takeLast(12)
                    val back = runCatching { connection.getSurroundingText(out.text.length + 8, 8, 0) }.getOrNull()?.text
                    val readbackMs = SystemClock.elapsedRealtime() - tStopTap
                    when {
                        back == null -> {
                            recordTiming(out, micStopMs, screenWaitMs, dispatchedMs, 0L, readbackMs, "unreadable")
                        }
                        tail !in back.filterNot(Char::isWhitespace) -> {
                            recordTiming(out, micStopMs, screenWaitMs, dispatchedMs, 0L, readbackMs, "rejected")
                            main.post { card(out.text, "这个输入框没收下") }
                        }
                        else -> {
                            recordTiming(out, micStopMs, screenWaitMs, dispatchedMs, 0L, readbackMs, "verified")
                            if (store.learnAuto) {
                                learner.startAfterCommit(now.app, now.field, out.text)
                            }
                        }
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ 一句话提示和结果卡

    private fun say(text: String) = showMessage(MessageView.line(this, text), 2600)

    private fun card(text: String, why: String) = showMessage(
        MessageView.card(this, text, why, copy = {
            getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("山谷", text))
        }, close = ::dismissMessage),
        0,
    )

    private fun showMessage(view: View, ms: Long) {
        dismissMessage()
        val screen = wm.maximumWindowMetrics.bounds
        message = view
        wm.addView(view, window(0, 0).apply {
            width = LayoutParams.WRAP_CONTENT
            height = LayoutParams.WRAP_CONTENT
            gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
            // 放在小球上方，不挡输入框和键盘。
            y = (screen.height() - ballAt.y + px(8)).coerceIn(px(80), screen.height() * 3 / 4)
        })
        view.alpha = 0f
        view.animate().alpha(1f).setDuration(160).start()
        if (ms > 0) main.postDelayed(hideMessage, ms)
    }

    private var retryVisible = false

    private fun dismissMessage() {
        if (retryVisible) Core.clearFailed()
        retryVisible = false
        main.removeCallbacks(hideMessage)
        val v = message ?: return
        message = null
        v.animate().alpha(0f).setDuration(140).withEndAction { runCatching { wm.removeView(v) } }.start()
    }

    private fun px(dp: Int) = (dp * resources.displayMetrics.density).toInt()

    private fun window(w: Int, h: Int) = LayoutParams(
        (w * android.content.res.Resources.getSystem().displayMetrics.density).toInt(),
        (h * android.content.res.Resources.getSystem().displayMetrics.density).toInt(),
        LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
        // 不抢焦点，输入框和键盘保持原样。
        LayoutParams.FLAG_HARDWARE_ACCELERATED or LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN or LayoutParams.FLAG_LAYOUT_NO_LIMITS,
        PixelFormat.TRANSLUCENT,
    ).apply {
        gravity = Gravity.TOP or Gravity.LEFT
        layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        title = "山谷"
    }

    companion object {
        private const val TAG = "Valley"
        private const val ACTION_DEBUG_PROBE = "local.valley.voice.DEBUG_SCREEN_PROBE"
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

        @Volatile var running = false
            private set
    }
}
