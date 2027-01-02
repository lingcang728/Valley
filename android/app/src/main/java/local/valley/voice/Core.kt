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

    external fun initStore(dataDir: String, legacyDictDir: String, owner: String, device: String): String
    external fun load(model: String): String
    external fun unload()
    external fun prefetch()
    external fun modelRuntimeState(): String
    external fun start(modelPath: String, seq: Long)
    external fun polishAhead(how: String, seq: Long)
    external fun setLanAsr(on: Boolean)
    /** 这次口述的云端识别设置：{when, key, after_ms}。 */
    external fun setCloud(cloud: String)
    external fun testCloud(key: String): String
    external fun push(samples: ShortArray, n: Int)
    external fun pushScreen(title: String, before: String, after: String, visible: String, ms: Int)
    external fun probeScreen(title: String, before: String, after: String, visible: String): String
    external fun flushTail(seq: Long)
    external fun cancel()
    external fun workStage(): Int
    external fun finish(how: String, seq: Long): String
    external fun clearFailed()
    external fun retryFailed(how: String): String

    // 共享历史与洞察 JNI
    external fun migrateNotes(notesJson: String): String
    external fun saveHistory(started: Long, ms: Long, kind: String, raw: String, draft: String, body: String, metaJson: String): String
    external fun listHistoryFiltered(scope: String, query: String, startMs: Long, endMs: Long, offset: Int, limit: Int): String
    external fun listHistoryDates(scope: String, query: String): String
    external fun deleteHistory(id: String): String
    external fun pruneAudio(dir: String): String
    external fun insightsSummary(scope: String): String

    // 统一词典 words.json JNI
    external fun getWords(): String
    external fun saveWord(canonical: String, aliasesJson: String, state: String, prevId: String): String
    external fun setWordState(id: String, state: String): String
    external fun deleteWord(id: String): String
    external fun acceptSuggestion(wrong: String, right: String): String
    external fun undoCorrection(wrong: String, right: String): String
    external fun undoReceipts(receiptsJson: String): String
    external fun saveSnippet(id: String, triggersJson: String, expansion: String): String
    external fun saveContextGroup(id: String, triggersJson: String, termsJson: String): String
    external fun deleteContextGroup(id: String): String

    /** 剪贴板历史，所有操作一个入口，进出都是 JSON，见 android/core 的 clips.rs。 */
    external fun clip(op: String, arg: String): String

    // 局域网直连同步 JNI
    external fun lanOffer(manifest: String): String
    external fun lanFinish(delta: String, ack: String): String
    external fun lanPendingCount(): String

    // DeepSeek 连通测速与历史卡片单条翻译 JNI（不占 STORE/DICT 锁）
    external fun testApi(base: String, key: String, model: String): String
    const val API = "https://api.deepseek.com"
    const val CLOUD_MODEL = "deepseek-flash"
    external fun tidyText(base: String, key: String, model: String, text: String): String
    external fun askText(base: String, key: String, model: String, question: String, selected: String): String
    external fun translateText(base: String, key: String, model: String, text: String, langZh: String, langNative: String): String

    // 改词自动学词 JNI（共用 valley-text::learn）
    external fun learnExtract(pasted: String, prefix: String, suffix: String, after: String): String
    external fun recordCorrection(wrong: String, right: String, app: String, auto: Boolean): String
    external fun suggestPairs(raw: String, polished: String): String

    private val background = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    @Volatile private var releaseAt = 0L
    private val release = Runnable {
        releaseAt = 0L
        background.execute { unload() }
    }
    private val storeLock = Any()
    @Volatile private var storeReady = false
    @Volatile private var lastPreloadMs = 0L
    @Volatile private var lastPrefetchMs = 0L

    @Volatile var dictError: String = ""
        private set

    /** 最近一次听写的单调时钟分阶段耗时（不含任何明文、Key、屏幕内容），供设置页查看。 */
    @Volatile var lastTiming: StageTiming? = null

    data class StageTiming(
        val atMs: Long,
        val audioMs: Long,
        val micStopMs: Long,
        val screenWaitMs: Long,
        val loadMs: Long,
        val asrQueueMs: Long,
        val asrMs: Long,
        val asrWaitMs: Long,
        val polishMs: Long,
        val commitDispatchMs: Long,
        val dbSaveMs: Long,
        val readbackMs: Long,
        val readbackStatus: String,
        val chars: Int,
        val segments: Int,
        val asrBackend: String = "",
    )

    fun model(context: Context): File? {
        val tier = Store(context).modelTier
        val f = File(context.getExternalFilesDir("model"), ModelDownload.fileNameFor(tier))
        return f.takeIf { it.canRead() && it.length() > 0 }
    }

    fun dictDir(context: Context): File = context.getExternalFilesDir("dict")!!

    fun storeDir(context: Context): File = File(context.filesDir, "store")

    /** 同步初始化共享存储（`words.json` + `history.sqlite3`），并一次性把旧版「最近 50 条」迁进 SQLite。 */
    fun ensureStoreSync(context: Context): String {
        if (storeReady) return dictError
        synchronized(storeLock) {
            if (storeReady) return dictError
            val store = Store(context)
            val err = initStore(
                storeDir(context).path,
                dictDir(context).path,
                "local",
                store.deviceId,
            )
            dictError = err
            if (err.isEmpty()) {
                storeReady = true
                if (!store.notesMigrated) {
                    val res = runCatching { JSONObject(migrateNotes(store.rawNotesJson())) }.getOrNull()
                    if (res != null && res.optString("error").isEmpty()) {
                        store.notesMigrated = true
                        store.bumpHistory()
                    }
                }
            }
            return err
        }
    }

    /** 键盘弹出或服务启动时提前预装模型；模型已在内存但被系统压进 ZRAM 时也提前并行预读回内存。 */
    fun preloadIfIdle(context: Context) {
        val now = android.os.SystemClock.elapsedRealtime()
        if (now - lastPrefetchMs < 4_000L) return
        main.removeCallbacks(release)
        releaseAt = 0L
        lastPrefetchMs = now
        val appCtx = context.applicationContext
        background.execute {
            val model = model(appCtx) ?: return@execute
            ensureStoreSync(appCtx)
            when (runCatching { JSONObject(modelRuntimeState()).optString("state") }.getOrDefault("")) {
                "unloaded" -> {
                    if (now - lastPreloadMs < 15_000L) return@execute
                    lastPreloadMs = now
                    load(model.path)
                    main.post { if (Dictation.active == null) rest(appCtx) }
                }
                "loaded" -> {
                    prefetch()
                    main.post { if (Dictation.active == null) ensureRest(appCtx) }
                }
            }
        }
    }

    /** 开口那一刻就初始化词典并装模型，和说话同时进行。 */
    fun warm(context: Context, onDictError: ((String) -> Unit)? = null) {
        main.removeCallbacks(release)
        lastPreloadMs = 0L
        val model = model(context) ?: return
        background.execute {
            val err = ensureStoreSync(context)
            if (err.isNotEmpty() && onDictError != null) {
                main.post { onDictError(err) }
            }
            load(model.path)
        }
    }

    /** 听写结束/键盘收起后开始 3 分钟闲置释放倒计时（统一随键盘驻留，不再提供全天常驻开关）。 */
    fun rest(context: Context) {
        main.removeCallbacks(release)
        val delay = 3 * 60_000L
        releaseAt = android.os.SystemClock.elapsedRealtime() + delay
        main.postDelayed(release, delay)
    }

    /** 空闲界面反复 settle 时调用：已有释放倒计时就不重置，避免事件频繁把 3 分钟不断续期。 */
    fun ensureRest(context: Context) {
        val now = android.os.SystemClock.elapsedRealtime()
        if (releaseAt == 0L || now >= releaseAt) rest(context)
    }

    /** 锁屏熄屏后延迟释放（默认 30 秒），避开 ColorOS Athena 对后台大内存进程的强杀。 */
    fun scheduleShortRest(context: Context, delayMs: Long = 30_000L) {
        main.removeCallbacks(release)
        releaseAt = android.os.SystemClock.elapsedRealtime() + delayMs
        main.postDelayed(release, delayMs)
    }

    /** 立即释放内存中的识别模型（手动释放或系统极度内存吃紧时调用）。 */
    fun releaseNow(onDone: (() -> Unit)? = null) {
        main.removeCallbacks(release)
        releaseAt = 0L
        lastPreloadMs = 0L
        background.execute {
            unload()
            if (onDone != null) main.post(onDone)
        }
    }

    /** 读取本进程实时内存占用（PSS 对应安卓开发者选项「正在运行的服务」口径，RSS 作兜底）。 */
    fun processMemoryMb(): Pair<Int, Int> {
        val mi = android.os.Debug.MemoryInfo()
        android.os.Debug.getMemoryInfo(mi)
        val pssMb = (mi.totalPss + 512) / 1024
        val rssMb = runCatching {
            File("/proc/self/status").useLines { lines ->
                val line = lines.firstOrNull { it.startsWith("VmRSS:") } ?: return@useLines 0
                val kb = line.removePrefix("VmRSS:").trim().takeWhile { it.isDigit() }.toIntOrNull() ?: 0
                (kb + 512) / 1024
            }
        }.getOrDefault(0)
        return pssMb to rssMb
    }

    /** 返回这条记录的编号，没写成是 null。 */
    fun saveOutcomeToHistory(
        context: Context,
        startedMs: Long,
        app: String?,
        deep: Boolean,
        out: Outcome,
        micStopMs: Long = 0L,
        screenWaitMs: Long = 0L,
        commitDispatchMs: Long = 0L,
    ): String? {
        ensureStoreSync(context)
        val meta = JSONObject()
            .put("focus_app", app.orEmpty())
            .put("polish_chunks", out.polishChunks)
            .put("polish_style", out.style)
            .put("pieces", out.pieces)
            .put("segments_count", out.segments)
            .put("screen_chars", out.screenChars)
            .put("screen_ms", out.screenMs)
            .put("screen_reads", out.screenReads)
            .put("gain_db", out.gainDb.toDouble())
            .put("asr_ms", out.asrMs)
            .put("asr_wait_ms", out.asrWaitMs)
            .put("polish_ms", out.polishMs)
            .put("total_ms", out.asrWaitMs + out.polishMs)
            .put("load_ms", out.loadMs)
            .put("asr_queue_ms", out.asrQueueMs)
            .put("asr_backend", out.asrBackend)
            .put("piece_ms", out.pieceMs)
            .put("mic_stop_ms", micStopMs)
            .put("screen_wait_ms", screenWaitMs)
            .put("commit_dispatch_ms", commitDispatchMs)
            .put("guard_reasons", out.guardReasons)
        if (out.usage != null) {
            meta.put("deep_usage", out.usage)
        }
        if (out.cloud != null) meta.put("cloud", out.cloud)
        val kind = if (deep) "deep" else "faithful"
        val res = runCatching {
            JSONObject(
                saveHistory(
                    startedMs,
                    out.audioMs.coerceAtLeast(1L),
                    kind,
                    out.raw,
                    out.faithful,
                    out.text,
                    meta.toString(),
                )
            )
        }.getOrNull()
        val ok = res != null && res.optString("error").isEmpty()
        if (ok) Store(context).bumpHistory()
        return if (ok) res?.optString("id") else null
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
    val guardReasons: JSONArray = o.optJSONArray("guard_reasons") ?: JSONArray()
    val usage: JSONObject? = o.optJSONObject("usage")
    val audioMs: Long = o.optLong("audio_ms")
    val asrMs: Long = o.optLong("asr_ms")
    val asrWaitMs: Long = o.optLong("asr_wait_ms")
    val retryable = o.optBoolean("retryable")
    val polishChunks: JSONArray = o.optJSONArray("polish_chunks") ?: JSONArray()
    val polishMs: Long = o.optLong("polish_ms")
    val loadMs: Long = o.optLong("load_ms")
    val asrQueueMs: Long = o.optLong("asr_queue_ms")
    val pieceMs: JSONArray = o.optJSONArray("piece_ms") ?: JSONArray()
    val asrBackend: String = o.optString("asr_backend")
    /** 用了云端识别时才有：{why, ms, after_ms}。 */
    val cloud: JSONObject? = o.optJSONObject("cloud")
    val timing: String =
        "audio=$audioMs asr=$asrMs wait=$asrWaitMs load=$loadMs queue=$asrQueueMs polish=$polishMs segs=$segments gain=$gainDb " +
            "screen=${screenChars}c/${screenMs}ms/${screenReads}r style=$style polished=$polished"
}
