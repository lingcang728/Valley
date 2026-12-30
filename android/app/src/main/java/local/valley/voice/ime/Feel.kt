package local.valley.voice.ime

import android.content.Context
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.os.SystemClock
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.VibratorManager
import android.util.Log
import android.view.HapticFeedbackConstants
import android.view.View
import java.lang.reflect.Method

/**
 * 按键手感。ColorOS 在输入法里把轻触、长按、确认全换成同一个拖沓的波形，所以又飘又分不出轻重；
 * 这里直接点它自家线性马达的波形，有哪几种见 [Style]，轻重只靠力度分。
 * 不要换成更「有劲」的长波形：2 号力度最大，但要响 38 毫秒，手上就是「嗡」，用户 2026-12-30 明确否掉。
 */
object Feel {
    /**
     * 震动的种类，波形编号来自手机的 `/my_product/etc/vibrator/effect_waveform.xml`。
     * 真键盘的感觉在于按下一声、弹起一声，所以有 [up] 的在松手时再来一下。
     */
    enum class Style(val title: String, val down: Int, val up: Int = 0) {
        /** 系统的「仿真键盘」，按下和弹起是配好的一对。 */
        MECHANICAL("机械", 302, 303),
        QUIET("静音", 304, 305),

        /** 雷蛇给系统做的段落轴、线性轴，只有按下。 */
        CLICKY("段落", 288),
        LINEAR("线性", 289),
        GRAIN("颗粒", 68),
        DOT("点触", 10),
    }

    /** 说话时的提醒固定用这个最短的，不跟着种类变。 */
    private const val CRISP = 288

    /** 弹起那一下离按下至少隔多久，挨太近两下会糊成一下。 */
    private const val UP_MS = 45L

    /** 说话时最密多久跳一下，和没声音时隔多久轻轻提醒一下。只是提醒还在录，宁可少，不能连成一片。 */
    private const val BEAT_MS = 450L
    private const val REST_MS = 2500L

    /** 一格一下最密隔多久。 */
    private const val STEP_MS = 65L

    var level = 2

    @Volatile
    var style = Style.MECHANICAL

    /** 这台手机能不能挑种类；别的手机只有系统自带的那一种。 */
    val choosable get() = maker != null

    /** 说话时跟着声音震。 */
    var pulsing = true

    private val touch = VibrationAttributes.createForUsage(VibrationAttributes.USAGE_TOUCH)
    private val made = HashMap<Pair<Int, Int>, VibrationEffect?>()
    private var motor: Any? = null
    private var maker: Method? = null
    private var vibrator: android.os.Vibrator? = null

    // 震动要跨进程，放到自己的线程上，打字那条线不等它。
    private val hand by lazy { Handler(HandlerThread("valley-feel", Process.THREAD_PRIORITY_URGENT_DISPLAY).apply { start() }.looper) }
    private var quietUntil = 0L
    private var beatAt = 0L
    private var steppedAt = 0L
    private var downAt = 0L
    private val rise = Any()

    fun open(context: Context) {
        if (vibrator != null) return
        val app = context.applicationContext
        vibrator = app.getSystemService(VibratorManager::class.java).defaultVibrator
        runCatching {
            val m = app.getSystemService("linearmotor") ?: return
            maker = m.javaClass.getMethod("createWaveformEffect", Int::class.java, Int::class.java, Int::class.java)
            motor = m
        }
        hand.post { Log.i("ValleyIme", "feel motor=${effect(CRISP, 2400) != null}") }
    }

    /** 只在 [hand] 线程上调。 */
    private fun effect(wave: Int, strength: Int): VibrationEffect? = made.getOrPut(wave to strength) {
        runCatching { maker?.invoke(motor, wave, strength, -1) as? VibrationEffect }.getOrNull()
    }

    fun letter(v: View) = play(v, 1000, 1700, 2400, HapticFeedbackConstants.KEYBOARD_TAP)
    fun function(v: View) = play(v, 1200, 1900, 2400, HapticFeedbackConstants.KEYBOARD_TAP)

    /** 手指抬起来，键弹回去的那一下。下一个键已经按下就不弹了，不然会把它的震动顶掉。 */
    fun release() {
        val wave = style.up
        if (level == 0 || wave == 0 || !choosable) return
        val strength = if (level == 1) 1000 else if (level == 2) 1700 else 2400
        hand.postAtTime({ effect(wave, strength)?.let { runCatching { vibrator?.vibrate(it, touch) } } }, rise, maxOf(SystemClock.uptimeMillis(), downAt + UP_MS))
    }

    /** 开始说话、说完、长按生效。 */
    fun mark(v: View) = play(v, 1500, 2200, 2400, HapticFeedbackConstants.LONG_PRESS)

    /**
     * 一格一下：滑光标、选字、连着删、拖滑杆、在展开层里挪。比按键轻一档，但要摸得到。
     * 固定用最短的 [Style.DOT]：机械那条要响 35 毫秒，连着来就糊成一片嗡。走得飞快时也隔着点震。
     */
    fun step(v: View) {
        val now = SystemClock.uptimeMillis()
        if (now - steppedAt < STEP_MS) return
        steppedAt = now
        play(v, 800, 1300, 1900, HapticFeedbackConstants.CLOCK_TICK, Style.DOT)
    }

    /** 全删是一重一轻往下落，放回来反过来，不看也分得清。 */
    fun wipe(v: View) = twice(v, 2400, 1200)
    fun restore(v: View) = twice(v, 1200, 2400)

    private fun play(v: View, light: Int, medium: Int, strong: Int, plain: Int, kind: Style = style) {
        if (level == 0) return
        quietUntil = SystemClock.uptimeMillis() + BEAT_MS
        beat(v, if (level == 1) light else if (level == 2) medium else strong, plain, kind)
    }

    private fun beat(v: View, strength: Int, plain: Int, kind: Style = style) {
        downAt = SystemClock.uptimeMillis()
        hand.removeCallbacksAndMessages(rise)
        hand.post {
            val e = effect(kind.down, strength)
            if (e == null) v.post { v.performHapticFeedback(plain) } else runCatching { vibrator?.vibrate(e, touch) }
        }
    }

    private fun twice(v: View, first: Int, then: Int) {
        if (level == 0) return
        val soft = if (level == 1) 2 else 1
        beat(v, first / soft, HapticFeedbackConstants.LONG_PRESS)
        v.postDelayed({ beat(v, then / soft, HapticFeedbackConstants.LONG_PRESS) }, 80)
    }

    /** 正在听：说着话时稀疏地轻点，声音大一点就稍实一点；没声音时更久才点一下。[loud] 是 0 到 1。 */
    fun pulse(loud: Float) {
        if (!pulsing || level == 0) return
        val now = SystemClock.uptimeMillis()
        val talking = loud > 0.12f
        if (now < quietUntil || now - beatAt < if (talking) BEAT_MS else REST_MS) return
        beatAt = now
        val strength = if (talking) 400 + (300 * loud).toInt() / 100 * 100 else 400
        hand.post { effect(CRISP, strength)?.let { runCatching { vibrator?.vibrate(it, touch) } } }
    }
}
