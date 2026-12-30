package local.valley.voice

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import java.io.File
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.sqrt

/** 16 kHz 单声道录音，边录边交给 [Core]。 */
class Mic(private val context: Context) {
    /** 键盘上的粒子跟着它跳。 */
    @Volatile var meter = 0f
        private set
    private var quiet = -58.0
    private var loudest = -30.0
    @Volatile var level = 0f
        private set

    /** 系统把麦克风给了别的应用（比如正在通话），这边只收到静音。 */
    @Volatile var silenced = false
        private set

    private val sessionToken = java.util.concurrent.atomic.AtomicLong()
    private val lock = Any()
    @Volatile var heard = false
        private set

    fun reserve(): Long = synchronized(lock) {
        heard = false
        silenced = false
        early = null
        sessionToken.incrementAndGet()
    }
    private var thread: Thread? = null

    /** 先收着、还没交给识别的声音；空表示直接交。 */
    private var early: ArrayDeque<ShortArray>? = null

    /** 手指刚按下就先开麦，声音攒在手里。[claim] 之后才算数，[stop] 就全扔掉。 */
    fun prime(): Long = reserve().also { synchronized(lock) { early = ArrayDeque() } }

    /** 确定是要说话：把攒着的先交出去，后面的直接交。 */
    fun claim() = synchronized(lock) {
        early?.forEach { Core.push(it, it.size) }
        early = null
    }

    @SuppressLint("MissingPermission")
    fun start(token: Long): Boolean {
        val fake = File(context.filesDir, "mic.wav")
        if (BuildConfig.DEBUG && fake.exists()) {
            return replay(fake, token)
        }
        val size = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val record = runCatching {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(size, RATE))
        }.getOrNull() ?: return false
        val started = runCatching {
            if (record.state != AudioRecord.STATE_INITIALIZED || token != sessionToken.get()) return@runCatching false
            record.startRecording()
            record.recordingState == AudioRecord.RECORDSTATE_RECORDING && launch(token) {
                try {
                    val buf = ShortArray(FRAME)
                    while (sessionToken.get() == token) {
                        val n = record.read(buf, 0, buf.size)
                        if (n <= 0) break
                        synchronized(lock) {
                            if (sessionToken.get() == token) {
                                feed(buf, n)
                                silenced = record.activeRecordingConfiguration?.isClientSilenced == true
                            }
                        }
                    }
                } finally { release(record) }
            }
        }.getOrDefault(false)
        if (!started) release(record)
        return started
    }

    private fun release(record: AudioRecord) {
        runCatching { record.stop() }
        record.release()
    }

    fun stop(drainMs: Long = 0, token: Long = sessionToken.get()) {
        if (drainMs > 0) Thread.sleep(drainMs)
        val old = synchronized(lock) {
            if (!sessionToken.compareAndSet(token, token + 1)) return
            level = 0f
            meter = 0f
            early = null
            thread.also { thread = null }
        }
        old?.join(500)
    }

    private fun launch(token: Long, body: () -> Unit): Boolean = synchronized(lock) {
        if (sessionToken.get() != token) return false
        thread = Thread(body, "valley-mic").apply {
            priority = Thread.MAX_PRIORITY
            start()
        }
        true
    }

    private fun feed(buf: ShortArray, n: Int) {
        early?.let {
            it.addLast(buf.copyOf(n))
            if (it.size > EARLY) it.removeFirst()
        } ?: Core.push(buf, n)
        var sum = 0.0
        for (i in 0 until n) sum += buf[i].toDouble() * buf[i]
        val full = 20 * log10(sqrt(sum / n) / 32768 + 1e-6)
        if (full >= -64) heard = true
        level = ((full + 58) / 40).coerceIn(0.0, 1.0).toFloat()
        // 说话时手机跟着震（见 ime/Feel.kt 的 pulse），麦克风听得到那个 173 赫兹的嗡声；画波形的音量先滤掉低频，免得自己把自己带起来。
        var clean = 0.0
        for (i in 0 until n) clean += hum.next(buf[i].toDouble()).let { it * it }
        val db = 20 * log10(sqrt(clean / n) / 32768 + 1e-6)
        // 各人嗓门、手机离嘴远近差很多，按这一刻的底噪和最近的最大声来定满格，小声说话也看得出起伏。
        quiet = if (db < quiet) db else minOf(quiet + 0.12, -48.0)
        loudest = maxOf(db, loudest - 0.04, quiet + 26)
        meter = ((db - quiet - 5) / (loudest - quiet - 5)).coerceIn(0.0, 1.0).pow(1.5).toFloat()
    }

    private val hum = HighPass()

    /** 500 赫兹以下每倍频程衰减 24 分贝：两级二阶巴特沃斯。 */
    private class HighPass {
        private val w = 2 * Math.PI * 500 / RATE
        private val alpha = kotlin.math.sin(w) / 1.4142
        private val cos = kotlin.math.cos(w)
        private val b0 = (1 + cos) / 2 / (1 + alpha)
        private val a1 = -2 * cos / (1 + alpha)
        private val a2 = (1 - alpha) / (1 + alpha)
        private val s = DoubleArray(8)

        fun next(v: Double): Double = pass(pass(v, 0), 4)

        private fun pass(v: Double, k: Int): Double {
            val out = b0 * (v - 2 * s[k] + s[k + 1]) - a1 * s[k + 2] - a2 * s[k + 3]
            s[k + 1] = s[k]
            s[k] = v
            s[k + 3] = s[k + 2]
            s[k + 2] = out
            return out
        }
    }

    /** 调试包专用：把应用私有目录里的 mic.wav（用 run-as 放进去）按真实速度当麦克风放一遍。 */
    private fun replay(wav: File, token: Long) = launch(token) {
        val b = wav.readBytes()
        val pcm = ShortArray((b.size - 44) / 2) { ((b[45 + it * 2].toInt() shl 8) or (b[44 + it * 2].toInt() and 255)).toShort() }
        var at = 0
        while (sessionToken.get() == token) {
            val buf = ShortArray(FRAME) { pcm.getOrElse(at + it) { 0 } }
            at += FRAME
            synchronized(lock) { if (sessionToken.get() == token) feed(buf, FRAME) }
            Thread.sleep(FRAME * 1000L / RATE)
        }
    }

    private companion object {
        const val RATE = 16_000
        const val FRAME = 640

        /** 最多先攒 2 秒。 */
        const val EARLY = 50
    }
}
