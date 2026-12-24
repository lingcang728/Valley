package local.valley.voice

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** Rust 核心（android/core）的入口。除了 [push] 和 [cancel]，都不要在主线程调。 */
object Core {
    init {
        System.loadLibrary("valley_android")
    }

    external fun load(model: String): String
    external fun unload()
    external fun loadDict(dir: String): String
    external fun start()
    external fun push(samples: ShortArray, n: Int)
    external fun cancel()
    external fun finish(how: String): String

    private val background = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private val release = Runnable { background.execute { unload() } }

    fun model(context: Context): File? =
        context.getExternalFilesDir("model")?.listFiles { f -> f.name.endsWith(".gguf") && f.canRead() }?.firstOrNull()

    fun dictDir(context: Context): File = context.getExternalFilesDir("dict")!!

    /** 开口那一刻就装模型（约 3 秒），和说话同时进行；用完 10 分钟没再用就让出 1.5 GB 内存。 */
    fun warm(context: Context) {
        main.removeCallbacks(release)
        val model = model(context) ?: return
        background.execute {
            loadDict(dictDir(context).path)
            load(model.path)
        }
    }

    fun rest() {
        main.removeCallbacks(release)
        main.postDelayed(release, 10 * 60_000L)
    }
}

class Outcome(json: String) {
    private val o = JSONObject(json)
    val error: String = o.optString("error")
    val text: String = o.optString("text")
    val note: String = o.optString("note")
    val timing: String = "audio=${o.optLong("audio_ms")} asr=${o.optLong("asr_wait_ms")} polish=${o.optLong("polish_ms")} polished=${o.optBoolean("polished")}"
}
