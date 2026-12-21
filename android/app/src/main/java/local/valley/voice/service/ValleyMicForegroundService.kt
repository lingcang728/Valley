package local.valley.voice.service

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.IBinder
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import local.valley.voice.audio.AudioChunkPipeline
import local.valley.voice.audio.PcmHealthSnapshot

/**
 * 进程内采音管道共享句柄，供 ValleyAccessibilityService 在停录后核验是否真实采到非静音 PCM。
 */
object MicCaptureBus {
    val pipeline = AudioChunkPipeline()

    fun reset() = pipeline.reset()
    fun health(): PcmHealthSnapshot = pipeline.health()
}

/**
 * Android 14/15 麦克风前台服务。
 * 依据 山谷Valley.md §2：
 * - 须在 ColorOS 真机验证使用中权限与可见悬浮窗例外；
 * - 不是服务启动就算过，必须通过 AudioChunkPipeline 验证真实采到有效非静音 PCM。
 */
class ValleyMicForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var captureJob: Job? = null

    override fun onCreate() {
        super.onCreate()
        ensureChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopCaptureAndSelf()
            return START_NOT_STICKY
        }

        val granted = ContextCompat.checkSelfPermission(
            this,
            Manifest.permission.RECORD_AUDIO,
        ) == PackageManager.PERMISSION_GRANTED
        if (!granted) {
            MicCaptureBus.reset()
            stopSelf()
            return START_NOT_STICKY
        }

        startForeground(
            NOTIFICATION_ID,
            buildNotification(),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
        )
        startCaptureLoop()
        return START_NOT_STICKY
    }

    private fun startCaptureLoop() {
        captureJob?.cancel()
        MicCaptureBus.reset()
        captureJob = scope.launch {
            val sampleRate = 16_000
            val minBuf = AudioRecord.getMinBufferSize(
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(3200)
            val recorder = AudioRecord(
                MediaRecorder.AudioSource.VOICE_RECOGNITION,
                sampleRate,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                minBuf * 2,
            )
            if (recorder.state != AudioRecord.STATE_INITIALIZED) {
                recorder.release()
                return@launch
            }
            val chunk = ShortArray(1600) // 100ms @ 16kHz
            try {
                recorder.startRecording()
                while (isActive) {
                    val read = recorder.read(chunk, 0, chunk.size)
                    if (read > 0) {
                        MicCaptureBus.pipeline.appendPcm(chunk.copyOf(read))
                    }
                }
            } finally {
                runCatching { recorder.stop() }
                recorder.release()
            }
        }
    }

    private fun stopCaptureAndSelf() {
        captureJob?.cancel()
        captureJob = null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        captureJob?.cancel()
        scope.cancel()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun ensureChannel() {
        val manager = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            "山谷听写采音",
            NotificationManager.IMPORTANCE_LOW,
        )
        manager.createNotificationChannel(channel)
    }

    private fun buildNotification(): Notification =
        Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("山谷听写中")
            .setContentText("本机离线采音")
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setOngoing(true)
            .build()

    companion object {
        private const val CHANNEL_ID = "valley_mic_capture"
        private const val NOTIFICATION_ID = 1001
        const val ACTION_START = "local.valley.voice.action.MIC_START"
        const val ACTION_STOP = "local.valley.voice.action.MIC_STOP"

        fun start(context: Context) {
            val intent = Intent(context, ValleyMicForegroundService::class.java).setAction(ACTION_START)
            ContextCompat.startForegroundService(context, intent)
        }

        fun stop(context: Context) {
            val intent = Intent(context, ValleyMicForegroundService::class.java).setAction(ACTION_STOP)
            context.startService(intent)
        }
    }
}

