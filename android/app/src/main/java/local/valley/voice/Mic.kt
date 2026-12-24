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

    @Volatile private var running = false
    private var thread: Thread? = null

    @SuppressLint("MissingPermission")
    fun start(): Boolean {
        val fake = File(context.filesDir, "mic.wav")
        if (BuildConfig.DEBUG && fake.exists()) {
            replay(fake)
            return true
        }
        val size = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val record = runCatching {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(size, RATE))
        }.getOrNull() ?: return false
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            return false
        }
        record.startRecording()
        run {
            val buf = ShortArray(FRAME)
            while (running) {
                val n = record.read(buf, 0, buf.size)
                if (n <= 0) break
                feed(buf, n)
                silenced = record.activeRecordingConfiguration?.isClientSilenced == true
            }
            record.stop()
            record.release()
        }
        return true
    }

    /** 停下并等最后一帧交完。 */
    fun stop() {
        running = false
        thread?.join(500)
        thread = null
        level = 0f
    }

    private fun run(body: () -> Unit) {
        running = true
        silenced = false
        thread = Thread(body, "valley-mic").apply {
            priority = Thread.MAX_PRIORITY
            start()
        }
    }

    private fun feed(buf: ShortArray, n: Int) {
        Core.push(buf, n)
        var sum = 0.0
        for (i in 0 until n) sum += buf[i].toDouble() * buf[i]
        val db = 20 * log10(sqrt(sum / n) / 32768 + 1e-6)
        level = ((db + 58) / 40).coerceIn(0.0, 1.0).toFloat()
    }

    /** 调试包专用：把应用私有目录里的 mic.wav（用 run-as 放进去）按真实速度当麦克风放一遍。 */
    private fun replay(wav: File) = run {
        val b = wav.readBytes()
        val pcm = ShortArray((b.size - 44) / 2) { ((b[45 + it * 2].toInt() shl 8) or (b[44 + it * 2].toInt() and 255)).toShort() }
        var at = 0
        while (running) {
            val buf = ShortArray(FRAME) { pcm.getOrElse(at + it) { 0 } }
            at += FRAME
            feed(buf, FRAME)
            Thread.sleep(FRAME * 1000L / RATE)
        }
    }

    private companion object {
        const val RATE = 16_000
        const val FRAME = 640
    }
}
