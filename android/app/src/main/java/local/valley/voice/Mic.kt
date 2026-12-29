package local.valley.voice

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import java.io.File
import kotlin.math.log10
import kotlin.math.sqrt

/** 16 kHz 单声道录音，边录边交给 [Core]。 */
class Mic(private val context: Context) {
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
        sessionToken.incrementAndGet()
    }
    private var thread: Thread? = null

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
        Core.push(buf, n)
        var sum = 0.0
        for (i in 0 until n) sum += buf[i].toDouble() * buf[i]
        val db = 20 * log10(sqrt(sum / n) / 32768 + 1e-6)
        if (db >= -64) heard = true
        level = ((db + 58) / 40).coerceIn(0.0, 1.0).toFloat()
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
    }
}
