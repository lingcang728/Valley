package local.valley.voice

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
import android.content.pm.ServiceInfo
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
import kotlin.concurrent.thread

/**
 * 悬浮球。只在开口、说完、写字这三个时刻干活，空闲时只听“键盘弹出 / 收起”。
 * 往输入框写字走系统的无障碍输入通道；整理模式下按设置开关在后台读取屏幕可见文字辅助纠错（密码框不读）。
 */
class BallService : AccessibilityService(), BallView.Callbacks, Dictation.Ui, SharedPreferences.OnSharedPreferenceChangeListener {
    private class Target(val app: String?, val field: Int)

    private val main = Handler(Looper.getMainLooper())
    private lateinit var wm: WindowManager
    private lateinit var store: Store
    private lateinit var dictation: Dictation
    private lateinit var screen: ScreenReader
    private lateinit var learner: LearnWatcher

    private var ball: BallView? = null
    private var hidingBall: BallView? = null
    private var moveAnim: ValueAnimator? = null
    private val ballAt = window(BallView.WINDOW, BallView.WINDOW)
    private var message: View? = null

    private val phase get() = dictation.phase

    /** 键盘那边正在进行的口述。键盘收起后由球接着显示：点一下说完，长按取消。 */
    private val guest get() = Dictation.active?.takeIf { it !== dictation && !VoiceService.keyboardShown }
    private var work = Dictation.Work.ASR
    private var was = Target(null, 0)
    private var lastNote = ""
    private var probeReceiver: BroadcastReceiver? = null
    private var screenOffReceiver: BroadcastReceiver? = null

    /** 键盘的语音键也用这一个读屏器，微信这类读不到的应用照旧只有光标前后文字。 */
    val reader: ScreenReader get() = screen

    private val settle = Runnable { settleNow() }
    private val hideMessage = Runnable { dismissMessage() }

    // ------------------------------------------------------------------ 生命周期

    override fun onServiceConnected() {
        wm = getSystemService(WindowManager::class.java)
        store = Store(this)
        dictation = Dictation(this, store, this)
        screen = ScreenReader(this)
        learner = LearnWatcher(this, store, 60_000L, LearnWatcher.screen(this)) { msg, undo ->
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
                if (intent?.action == Intent.ACTION_SCREEN_ON) PhoneLink.kick()
                if (intent?.action == Intent.ACTION_SCREEN_OFF && Dictation.active == null) {
                    Core.scheduleShortRest(this@BallService, 30_000L)
                }
            }
        }
        registerReceiver(off, IntentFilter(Intent.ACTION_SCREEN_OFF).apply { addAction(Intent.ACTION_SCREEN_ON) }, Context.RECEIVER_NOT_EXPORTED)
        screenOffReceiver = off
        SyncManager.syncWatching(applicationContext)
        thread(name = "valley-store-init") {
            Core.ensureStoreSync(this@BallService)
            PhoneLink.sync(this@BallService)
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
        current = this
        Log.i(TAG, "onServiceConnected running=true")
        showOngoing()
        store.a11yEverEnabled = true
        store.a11yDropNotified = false
        BallAlert.clearDroppedAlert(this)
        BallAlert.scheduleWatchdog(this)
        store.bumpServiceState()
        settleNow()
    }

    /** 重新开启时新旧两个实例会短暂并存，旧的收尾不能把新的标成掉线。 */
    private fun offline() {
        if (current !== this) return
        running = false
        current = null
    }

    override fun onUnbind(intent: Intent?): Boolean {
        Log.i(TAG, "onUnbind")
        offline()
        if (::store.isInitialized) {
            store.bumpServiceState()
            BallSwitch.refreshTile(this)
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
        offline()
        if (::store.isInitialized) store.bumpServiceState()
        SyncManager.stopWatching(applicationContext)
        probeReceiver?.let { runCatching { unregisterReceiver(it) } }
        probeReceiver = null
        screenOffReceiver?.let { runCatching { unregisterReceiver(it) } }
        screenOffReceiver = null
        if (::store.isInitialized) store.onChange(this, false)
        if (::screen.isInitialized) screen.cancel()
        if (::learner.isInitialized) learner.stop()
        Core.clearFailed()
        if (::dictation.isInitialized) dictation.cancel()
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

    /** 键盘背后是亮是暗，见 [Behind]。 */
    private var behind: Behind? = null

    fun watchBehind(shown: Boolean, tell: (Page?) -> Unit) {
        behind?.watch(false)
        behind = if (shown) Behind(this, tell).also { it.watch(true) } else null
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        behind?.stirred()
        if (event == null || event.eventType == AccessibilityEvent.TYPE_WINDOWS_CHANGED) settleSoon()
    }

    override fun onConfigurationChanged(newConfig: Configuration) = settleSoon()

    override fun onSharedPreferenceChanged(prefs: SharedPreferences?, key: String?) {
        if (key == "only_typing") settleSoon()
        if (key == "ball_paused") {
            settleSoon()
            showOngoing()
        }
        if (key == "lan_peer") SyncManager.syncWatching(applicationContext)
        if (key in LINKED) PhoneLink.sync(applicationContext)
        if (key == "learn_auto" && !store.learnAuto && ::learner.isInitialized) learner.stop("开关已关")
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        Core.clearFailed()
        if (retryVisible) dismissMessage()
        if (Dictation.active != null) return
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

    fun settleSoon() {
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
        if (Dictation.active == null) {
            // 山谷键盘自己会等弹出动画走完再载入，这里不抢。
            if (typing) { if (!VoiceService.keyboardShown) Core.preloadIfIdle(this) } else Core.ensureRest(this)
        }
        val idle = phase == Dictation.Phase.IDLE
        // 山谷键盘自己带语音键，它在屏幕上时球让开；下拉开关收起的球也不出来。
        val wanted = !store.ballPaused && !VoiceService.keyboardShown && (typing || !store.onlyWhileTyping)
        val show = !locked && (wanted || !idle || guest != null)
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
        stayAwake()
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
                it.show(face())
                it.appearIn()
            }
        } else {
            if (hidingBall === b) hidingBall = null
            b.show(face())
            b.appearIn()
            if (b.right != store.ballRight) b.right = store.ballRight
            if (ballAt.x != targetX || ballAt.y != targetY) animateBallTo(targetX, targetY, b)
        }
    }

    /** 键盘那次口述搬到球上以后，屏幕也别熄。 */
    private fun stayAwake() {
        val on = Dictation.active?.takeIf { it === dictation || it === guest }?.phase == Dictation.Phase.RECORDING
        if ((ballAt.flags and LayoutParams.FLAG_KEEP_SCREEN_ON != 0) != on) keepScreenOn(on)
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
        if (guest != null) return VoiceService.current?.tapped() ?: Unit
        when (phase) {
            Dictation.Phase.IDLE -> begin()
            Dictation.Phase.RECORDING -> {
                was = target()
                dictation.finish(was.app)
            }
            Dictation.Phase.WORKING -> {}
        }
    }

    /** 录音中或整理中长按悬浮球 0.45 秒：取消本次口述，整理结果不再上屏也不写历史。 */
    override fun cancel() {
        if (if (guest != null) VoiceService.current?.dropped() == true else dictation.cancel()) say("已取消")
    }

    override fun level(): Float = (guest ?: dictation).level

    private fun begin() {
        dismissMessage()
        when (dictation.begin(screen, target().app)) {
            Dictation.Start.OK -> learner.stop("开始新录音")
            Dictation.Start.BUSY -> say("键盘正在听写")
            Dictation.Start.SETUP -> startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
    }

    private fun face() = when (guest?.phase ?: phase) {
        Dictation.Phase.IDLE -> BallView.State.IDLE
        Dictation.Phase.RECORDING -> BallView.State.LISTENING
        Dictation.Phase.WORKING -> when (work) {
            Dictation.Work.POLISH -> BallView.State.POLISHING
            Dictation.Work.CLOUD -> BallView.State.CLOUD
            else -> BallView.State.WORKING
        }
    }

    override fun phase(phase: Dictation.Phase, work: Dictation.Work) {
        this.work = work
        ball?.show(face())
        if (phase == Dictation.Phase.IDLE) settleSoon()
    }

    /** 说长段话时手不碰屏幕，别让系统熄屏。 */
    override fun keepScreenOn(on: Boolean) {
        val flag = LayoutParams.FLAG_KEEP_SCREEN_ON
        ballAt.flags = if (on) ballAt.flags or flag else ballAt.flags and flag.inv()
        ball?.let { wm.updateViewLayout(it, ballAt) }
    }

    override fun failed() {
        showMessage(MessageView.retry(this, again = {
            if (retryVisible) {
                retryVisible = false
                dismissMessage()
                dictation.retry()
            }
        }, close = ::dismissMessage), 180000)
        retryVisible = true
    }

    /** 键盘那边开始说话了，这边的改词观察就此打住。 */
    fun stopLearning() = learner.stop("开始新录音")

    /** 常驻通知：让系统把主进程当前台服务看待，也让用户一眼看出球还活着。 */
    private fun showOngoing() {
        runCatching {
            startForeground(BallSwitch.ONGOING_ID, BallSwitch.ongoing(this, store.ballPaused), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        }.onFailure { Log.w(TAG, "startForeground failed", it) }
        BallSwitch.refreshTile(this)
    }

    // ------------------------------------------------------------------ 写进输入框

    private fun target() = inputMethod?.currentInputEditorInfo.let { Target(it?.packageName, it?.fieldId ?: 0) }

    override fun deliver(out: Outcome, at: Dictation.Stamp) {
        val input = inputMethod
        val info = input?.currentInputEditorInfo
        val connection = input?.currentInputConnection
        val now = target()
        when {
            input == null || !input.currentInputStarted || info == null || connection == null -> {
                Dictation.timing(out, at, "no_input")
                card(out.text, "没有正在打字的输入框")
            }
            ScreenReader.isSecret(info) -> {
                Dictation.timing(out, at, "secret_blocked")
                card(out.text, "密码框里不写字")
            }
            now.app != was.app || now.field != was.field -> {
                Dictation.timing(out, at, "switched_input")
                card(out.text, "你换了输入框")
            }
            else -> {
                connection.commitText(out.text, 1, null)
                val dispatchedMs = SystemClock.elapsedRealtime() - at.stopTap
                ball?.done()
                // 没填 Key 说一次就够，别每句都弹。
                if (out.note.isNotEmpty() && out.note != lastNote) say(out.note)
                lastNote = out.note
                // 有的输入框会悄悄拒收。读得回来就核对，对不上就把字留给用户；写进去了就启动改词观察。
                thread(name = "valley-verify") {
                    Thread.sleep(150)
                    val tail = out.text.filterNot(Char::isWhitespace).takeLast(12)
                    val back = runCatching { connection.getSurroundingText(out.text.length + 8, 8, 0) }.getOrNull()?.text
                    val readbackMs = SystemClock.elapsedRealtime() - at.stopTap
                    when {
                        back == null -> {
                            Dictation.timing(out, at, "unreadable", readbackMs, dispatchedMs)
                        }
                        tail !in back.filterNot(Char::isWhitespace) -> {
                            Dictation.timing(out, at, "rejected", readbackMs, dispatchedMs)
                            main.post { card(out.text, "这个输入框没收下") }
                        }
                        else -> {
                            Dictation.timing(out, at, "verified", readbackMs, dispatchedMs)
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

    override fun say(text: String) = showMessage(MessageView.line(this, text), 2600)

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
        private val LINKED = setOf("lan_peer", "shots", "photos", "clip_sync", "clip_history")
        private const val TAG = "Valley"
        private const val ACTION_DEBUG_PROBE = "local.valley.voice.DEBUG_SCREEN_PROBE"
        @Volatile var running = false
            private set

        /** 活着的那个服务，键盘的语音服务和它在同一个进程里。 */
        @Volatile var current: BallService? = null
            private set
    }
}
