package local.valley.voice

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 手机端云同步调度器（单后台线程，断网超时绝不阻塞录音与出字）：
 * - 说完一段后 2 秒触发
 * - 打开应用 / 切回前台触发
 * - 停在历史页时每 15 秒触发，离开即停，平时不在后台轮询
 */
object SyncManager {
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-sync").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())
    private var delayed: Runnable? = null

    @Volatile var syncing: Boolean = false
        private set

    fun triggerAfter(context: Context, delayMs: Long = 2000L) {
        val appCtx = context.applicationContext
        delayed?.let { main.removeCallbacks(it) }
        val r = Runnable { triggerNow(appCtx) }
        delayed = r
        main.postDelayed(r, delayMs)
    }

    fun triggerNow(context: Context, onDone: ((Result<JSONObject>) -> Unit)? = null) {
        val appCtx = context.applicationContext
        worker.execute {
            val store = Store(appCtx)
            if (!store.syncEnabled) {
                if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("云同步未开启"))) }
                return@execute
            }
            val token = store.syncToken
            if (token.isBlank()) {
                if (onDone != null) main.post { onDone(Result.failure(IllegalStateException("请先填写同步令牌"))) }
                return@execute
            }
            Core.ensureStoreSync(appCtx)
            syncing = true
            store.bumpSync()
            val raw = runCatching { Core.syncNow(store.syncUrl, token) }.getOrDefault("""{"error":"同步异常"}""")
            syncing = false
            val obj = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject().put("error", "同步返回解析失败")
            val err = obj.optString("error")
            if (err.isEmpty()) {
                if (obj.optBoolean("history_changed")) store.bumpHistory()
                if (obj.optBoolean("words_changed")) store.bumpWords()
            }
            store.bumpSync()
            if (onDone != null) {
                main.post {
                    if (err.isEmpty()) onDone(Result.success(obj))
                    else onDone(Result.failure(RuntimeException(err)))
                }
            }
        }
    }
}
