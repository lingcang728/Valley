package local.valley.voice

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** Rust 核心（android/core）的入口。除了 [push]、[pushScreen] 和 [cancel]，都不要在主线程调。 */
object Core {
    init {
        System.loadLibrary("valley_android")
    }

    external fun load(model: String): String
    external fun unload()
    external fun loadDict(dir: String): String
    external fun start()
    external fun push(samples: ShortArray, n: Int)
    external fun pushScreen(title: String, before: String, after: String, visible: String, ms: Int)
    external fun probeScreen(title: String, before: String, after: String, visible: String): String
    external fun cancel()
    external fun finish(how: String): String

    private val background = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val release = Runnable { background.execute { unload() } }

    @Volatile var dictError: String = ""
        private set

    fun model(context: Context): File? =
        context.getExternalFilesDir("model")?.listFiles { f -> f.name.endsWith(".gguf") && f.canRead() }?.firstOrNull()

    fun dictDir(context: Context): File = context.getExternalFilesDir("dict")!!

    /** 开口那一刻就装模型（约 3 秒），和说话同时进行；用完 10 分钟没再用就让出 1.5 GB 内存。 */
    fun warm(context: Context, onDictError: ((String) -> Unit)? = null) {
        main.removeCallbacks(release)
        val model = model(context) ?: return
        background.execute {
            val err = loadDict(dictDir(context).path)
            dictError = err
            if (err.isNotEmpty() && onDictError != null) {
                main.post { onDictError(err) }
            }
            load(model.path)
        }
    }

    fun rest() {
        main.removeCallbacks(release)
        main.postDelayed(release, 10 * 60_000L)
    }

    /** 调试包记录一次口述的过程指标（不含任何屏幕原文），供准确率排查。 */
    fun logDebugOutcome(context: Context, app: String?, out: Outcome) {
        if (!BuildConfig.DEBUG) return
        runCatching {
            val row = JSONObject()
                .put("at", System.currentTimeMillis())
                .put("app", app.orEmpty())
                .put("text", out.text)
                .put("raw", out.raw)
                .put("faithful", out.faithful)
                .put("pieces", out.pieces)
                .put("segments", out.segments)
                .put("screen_chars", out.screenChars)
                .put("screen_ms", out.screenMs)
                .put("screen_reads", out.screenReads)
                .put("gain_db", out.gainDb.toDouble())
                .put("style", out.style)
                .put("polished", out.polished)
                .put("note", out.note)
                .put("error", out.error)
                .put("audio_ms", out.audioMs)
                .put("asr_ms", out.asrMs)
                .put("asr_wait_ms", out.asrWaitMs)
                .put("polish_ms", out.polishMs)
            File(context.filesDir, "outcomes.jsonl").appendText(row.toString() + "\n")
        }
    }
}

class Outcome(json: String) {
    private val o = JSONObject(json)
    val error: String = o.optString("error")
    val text: String = o.optString("text")
    val raw: String = o.optString("raw")
    val faithful: String = o.optString("faithful")
    val pieces: JSONArray = o.optJSONArray("pieces") ?: JSONArray()
    val segments: Int = o.optInt("segments")
    val screenChars: Int = o.optInt("screen_chars")
    val screenMs: Int = o.optInt("screen_ms")
    val screenReads: Int = o.optInt("screen_reads")
    val gainDb: Float = o.optDouble("gain_db", 0.0).toFloat()
    val style: String = o.optString("style")
    val polished: Boolean = o.optBoolean("polished")
    val note: String = o.optString("note")
    val audioMs: Long = o.optLong("audio_ms")
    val asrMs: Long = o.optLong("asr_ms")
    val asrWaitMs: Long = o.optLong("asr_wait_ms")
    val polishMs: Long = o.optLong("polish_ms")
    val timing: String =
        "audio=$audioMs asr=$asrMs wait=$asrWaitMs polish=$polishMs segs=$segments gain=$gainDb " +
            "screen=${screenChars}c/${screenMs}ms/${screenReads}r style=$style polished=$polished"
}
