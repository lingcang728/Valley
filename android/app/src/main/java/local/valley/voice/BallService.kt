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
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityWindowInfo
import android.view.inputmethod.EditorInfo
import org.json.JSONObject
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
    private val ballAt = window(BallView.WINDOW, BallView.WINDOW)
    private var message: View? = null

    private var phase = Phase.IDLE
    private var recordingStartedAt = 0L
    private var lastNote = ""
    private var lastDictError = ""
    private var probeReceiver: BroadcastReceiver? = null

    private val settle = Runnable { settleNow() }
    private val hideMessage = Runnable { dismissMessage() }

    // ------------------------------------------------------------------ 生命周期

    override fun onServiceConnected() {
        wm = getSystemService(WindowManager::class.java)
        store = Store(this)
        mic = Mic(this)
        screen = ScreenReader(this)
        learner = LearnWatcher(this, store) { msg, undo ->
            showMessage(MessageView.learnToast(this, msg, undo, ::dismissMessage), if (undo != null) 6000 else 4000)
        }
        store.onChange(this, true)
        thread(name = "valley-store-init") { Core.ensureStoreSync(this@BallService) }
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
        settleNow()
    }

    override fun onDestroy() {
        running = false
        probeReceiver?.let { runCatching { unregisterReceiver(it) } }
        probeReceiver = null
        if (::store.isInitialized) store.onChange(this, false)
        if (::screen.isInitialized) screen.cancel()
        if (::learner.isInitialized) learner.stop()
        if (phase == Phase.RECORDING) {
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
        if (key == "learn_auto" && !store.learnAuto && ::learner.isInitialized) learner.stop("开关已关")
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
        val show = !locked && (typing || !store.onlyWhileTyping || phase != Phase.IDLE)
        if (!show) {
            ball?.let { wm.removeView(it) }
            ball = null
            return
        }
        val screen = wm.maximumWindowMetrics.bounds
        val half = px(BallView.WINDOW) / 2
        var cy = (screen.height() * store.ballY).toInt()
        // 别压在键盘上。键盘收起后按记住的位置回去。
        if (typing) cy = minOf(cy, keyboard.top - half - px(6))
        ballAt.y = cy.coerceIn(px(48), screen.height() - px(120)) - half
        ballAt.x = if (store.ballRight) screen.width() - half * 2 else 0
        val b = ball
        if (b == null) {
            ball = BallView(this, this).also {
                it.right = store.ballRight
                wm.addView(it, ballAt)
            }
        } else if (b.isAttachedToWindow) {
            b.right = store.ballRight
            wm.updateViewLayout(b, ballAt)
        }
    }

    override fun dragBy(dx: Int, dy: Int) {
        ballAt.x += dx
        ballAt.y += dy
        ball?.let { wm.updateViewLayout(it, ballAt) }
    }

    override fun dragEnd() {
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

    override fun level(): Float = mic.level

    private fun begin() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED || Core.model(this) == null) {
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            return
        }
        dismissMessage()
        learner.stop("开始新录音")
        Core.warm(this) { err ->
            if (err != lastDictError) {
                lastDictError = err
                say("词典读取失败，先用自带词典：$err")
            }
        }
        Core.start()
        if (!mic.start()) {
            Core.cancel()
            say("麦克风打不开")
            return
        }
        if (store.deep && store.readScreen && store.apiKey.isNotBlank()) {
            screen.start()
        }
        phase = Phase.RECORDING
        recordingStartedAt = System.currentTimeMillis()
        keepScreenOn(true)
        ball?.show(BallView.State.LISTENING)
    }

    /** 说长段话时手不碰屏幕，别让系统熄屏。 */
    private fun keepScreenOn(on: Boolean) {
        val flag = LayoutParams.FLAG_KEEP_SCREEN_ON
        ballAt.flags = if (on) ballAt.flags or flag else ballAt.flags and flag.inv()
        ball?.let { wm.updateViewLayout(it, ballAt) }
    }

    private fun done() {
        if (phase != Phase.RECORDING) return
        phase = Phase.WORKING
        val silenced = mic.silenced
        ball?.show(BallView.State.WORKING)
        val target = target()
        val startedAt = if (recordingStartedAt > 0L) recordingStartedAt else System.currentTimeMillis()
        val deepMode = store.deep
        val how = JSONObject()
            .put("deep", deepMode)
            .put("base", "https://api.deepseek.com")
            .put("model", "deepseek-flash")
            .put("key", store.apiKey)
            .put("style", styleFor(target.app))
        thread(name = "valley-finish") {
            mic.stop()
            screen.stopAndAwait(ScreenReader.STOP_WAIT_MS)
            val out = Outcome(Core.finish(how.toString()))
            Core.logDebugOutcome(this@BallService, target.app, out)
            if (out.error.isEmpty() && out.text.isNotBlank()) {
                if (Core.saveOutcomeToHistory(this@BallService, startedAt, target.app, deepMode, out)) {
                    SyncManager.triggerAfter(this@BallService, 2000L)
                }
            }
            Log.i(TAG, "${out.timing} chars=${out.text.length} error=${out.error}")
            main.post {
                close()
                when {
                    out.error.isNotEmpty() -> say(out.error)
                    out.text.isBlank() -> say(if (silenced) "麦克风被别的应用占着" else "没听到说话")
                    else -> deliver(out, target)
                }
            }
        }
    }

    private fun close() {
        phase = Phase.IDLE
        Core.rest()
        keepScreenOn(false)
        ball?.show(BallView.State.IDLE)
        settleSoon()
    }

    // ------------------------------------------------------------------ 写进输入框

    private fun target() = inputMethod?.currentInputEditorInfo.let { Target(it?.packageName, it?.fieldId ?: 0) }

    private fun deliver(out: Outcome, was: Target) {
        val input = inputMethod
        val info = input?.currentInputEditorInfo
        val connection = input?.currentInputConnection
        val now = target()
        when {
            input == null || !input.currentInputStarted || info == null || connection == null -> card(out.text, "没有正在打字的输入框")
            ScreenReader.isSecret(info) -> card(out.text, "密码框里不写字")
            now.app != was.app || now.field != was.field -> card(out.text, "你换了输入框")
            else -> {
                connection.commitText(out.text, 1, null)
                ball?.done()
                // 没填 Key 说一次就够，别每句都弹。
                if (out.note.isNotEmpty() && out.note != lastNote) say(out.note)
                lastNote = out.note
                // 有的输入框会悄悄拒收。读得回来就核对，对不上就把字留给用户；写进去了就启动改词观察。
                thread(name = "valley-verify") {
                    Thread.sleep(150)
                    val tail = out.text.filterNot(Char::isWhitespace).takeLast(12)
                    val back = runCatching { connection.getSurroundingText(out.text.length + 8, 8, 0) }.getOrNull()?.text
                    if (back != null && tail !in back.filterNot(Char::isWhitespace)) {
                        main.post { card(out.text, "这个输入框没收下") }
                    } else if (back != null && store.learnAuto) {
                        learner.startAfterCommit(now.app, now.field, out.text)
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

    private fun dismissMessage() {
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
        LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN or LayoutParams.FLAG_LAYOUT_NO_LIMITS,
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
        )
        private val CHAT = setOf(
            "com.tencent.mm",
            "com.tencent.mobileqq",
            "org.telegram.messenger",
            "com.alibaba.android.rimet",
            "com.ss.android.lark",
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
