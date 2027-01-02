package local.valley.voice

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.MediaRecorder
import android.os.IBinder
import android.os.SystemClock
import android.util.Log
import java.io.File

/** 录纪要的前台服务：锁屏、切走都接着录，通知里能结束。 */
class RecordService : Service() {
    class Now(val id: String, private val rec: MediaRecorder) {
        private var before = 0L
        private var since = SystemClock.elapsedRealtime()
        @Volatile var paused = false
            private set

        fun ms() = before + if (paused) 0 else SystemClock.elapsedRealtime() - since
        fun level() = if (paused) 0f else runCatching { rec.maxAmplitude / 32767f }.getOrDefault(0f)
        fun pause(on: Boolean) {
            if (on == paused) return
            if (on) {
                rec.pause()
                before = ms()
            } else {
                rec.resume()
                since = SystemClock.elapsedRealtime()
            }
            paused = on
        }
    }

    private var rec: MediaRecorder? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) finish() else if (now == null) begin()
        return START_NOT_STICKY
    }

    private fun begin() {
        startForeground(NOTE_ID, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
        val at = System.currentTimeMillis()
        val id = at.toString()
        val d = Minutes.dir(this, id)!!.apply { mkdirs() }
        val r = MediaRecorder(this)
        runCatching {
            r.setAudioSource(MediaRecorder.AudioSource.MIC)
            // ADTS 一帧一帧独立：录到一半没电或被杀，前面录的照样能读。
            r.setOutputFormat(MediaRecorder.OutputFormat.AAC_ADTS)
            r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
            r.setAudioSamplingRate(44_100)
            r.setAudioChannels(1)
            r.setAudioEncodingBitRate(64_000)
            r.setOutputFile(File(d, "audio.aac"))
            r.setOnErrorListener { _, _, _ -> finish() }
            r.prepare()
            r.start()
            Minutes.write(File(d, "meta.json"), Minutes.create(id, at))
            rec = r
            now = Now(id, r)
        }.onFailure {
            Log.w("Valley", "MINUTES record", it)
            r.release()
            d.deleteRecursively()
            failed = "录不了音：麦克风可能正被别的应用占着"
            stopSelf()
        }
        Minutes.onChange?.invoke()
    }

    private fun finish() {
        val n = now
        if (n != null) {
            val ms = n.ms()
            runCatching { rec?.stop() }
            rec?.release()
            rec = null
            now = null
            val d = Minutes.dir(this, n.id)!!
            if (Minutes.audio(this, n.id) == null) d.deleteRecursively()
            else runCatching { Minutes.write(File(d, "meta.json"), Minutes.create(n.id, n.id.toLong()).put("ms", ms).put("state", "done")) }
            Minutes.onChange?.invoke()
            Minutes.soon(this)
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        finish()
        super.onDestroy()
    }

    private fun notice(): Notification {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "录音纪要", NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) },
        )
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_mic)
            .setContentTitle("正在录音")
            .setContentText("点一下回到录音纪要")
            .setContentIntent(PendingIntent.getActivity(this, 11, Intent(this, MinutesActivity::class.java), flags))
            .setOngoing(true)
            .setUsesChronometer(true)
            .setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(Notification.Action.Builder(null, "结束录音", PendingIntent.getService(this, 12, Intent(this, RecordService::class.java).setAction(STOP), flags)).build())
            .build()
    }

    companion object {
        private const val STOP = "stop"
        private const val CHANNEL = "minutes"
        private const val NOTE_ID = 41

        @Volatile var now: Now? = null
            private set

        /** 上一次没录成的原因，页面取走就清掉。 */
        @Volatile var failed = ""

        fun start(ctx: Context) {
            failed = ""
            ctx.startForegroundService(Intent(ctx, RecordService::class.java))
        }

        fun stop(ctx: Context) {
            ctx.startService(Intent(ctx, RecordService::class.java).setAction(STOP))
        }
    }
}
