package local.valley.voice

import android.accessibilityservice.AccessibilityService
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.inputmethod.EditorInfo
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

/**
 * 手机端「改词自动记住」观察器（阶段五）：
 * - 往输入框写字成功后观察同一个输入框，最多 60 秒；
 * - 通过自定义 AccessibilityService.InputMethod 的 onUpdateSelection 感知变动并用 getSurroundingText 读回；
 * - 正在拼音组字（candidatesStart/End 有效）时不判断；内容停下 0.9 秒后再交由共享 Rust `valley_text::learn` 提取；
 * - 换输入框、内容清空（发送）、开始下次录音或开关关闭时立刻停止，读到的文字只在内存里用完即丢。
 */
class LearnWatcher(
    private val service: AccessibilityService,
    private val store: Store,
    private val onToast: (text: String, undo: (((MessageView.UndoResult) -> Unit) -> Unit)?) -> Unit,
) {
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "valley-learn").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())
    private val seq = AtomicLong(0)

    private data class Session(
        val id: Long,
        val app: String,
        val fieldId: Int,
        val pasted: String,
        val prefix: String,
        val suffix: String,
        val fullBefore: String,
        val anchorPrefix: String,
        val anchorSuffix: String,
        val prefixTruncated: Boolean,
        val suffixTruncated: Boolean,
        val readMargin: Int,
        val startedAt: Long,
        val seen: MutableSet<String> = HashSet(),
        var lastObserved: String = "",
        var missCount: Int = 0,
    )

    @Volatile private var session: Session? = null
    @Volatile private var composing: Boolean = false

    private val expireTask = Runnable { stop("60 秒到") }
    private val settleTask = Runnable { evaluateIfReady() }

    fun stop(reason: String = "") {
        seq.incrementAndGet()
        val prev = session
        session = null
        composing = false
        main.removeCallbacks(expireTask)
        main.removeCallbacks(settleTask)
        if (BuildConfig.DEBUG && prev != null && reason.isNotEmpty()) {
            Log.i(TAG, "learn stop ($reason) app=${prev.app}")
        }
    }

    fun onStartInput(info: EditorInfo?) {
        val s = session ?: return
        val pkg = info?.packageName.orEmpty()
        val fid = info?.fieldId ?: 0
        if (pkg != s.app || fid != s.fieldId) {
            stop("换了输入框")
        }
    }

    fun onFinishInput() {
        if (session != null) stop("输入框关闭")
    }

    fun onSelectionChanged(candidatesStart: Int, candidatesEnd: Int) {
        val s = session ?: return
        if (!store.learnAuto) {
            stop("开关已关")
            return
        }
        if (System.currentTimeMillis() - s.startedAt >= WATCH_MS) {
            stop("60 秒到")
            return
        }
        val nowComposing = candidatesStart != -1 && candidatesEnd != -1 && candidatesEnd > candidatesStart
        composing = nowComposing
        main.removeCallbacks(settleTask)
        if (!nowComposing) {
            main.postDelayed(settleTask, SETTLE_MS)
        }
    }

    /** 写字进输入框后启动观察；若 250ms 后读不到刚写进去的字（如编辑器不支持 getSurroundingText），自动安静放弃。 */
    fun startAfterCommit(app: String?, fieldId: Int, committedText: String) {
        stop()
        if (!store.learnAuto) return
        val pasted = normNl(committedText).trim()
        if (pasted.isEmpty()) return
        val myId = seq.incrementAndGet()
        val pkg = app.orEmpty()

        worker.execute {
            val readMargin = (pasted.length + 320).coerceIn(400, 2000)
            var found: Session? = null
            // 给编辑器一点时间把刚提交的字同步到无障碍输入通道（deliver 已等 150ms，首次立即读，后续再补查最多 ~1 秒）
            for (attempt in 0 until 8) {
                if (seq.get() != myId || !store.learnAuto) return@execute
                if (attempt > 0) Thread.sleep(140L)
                val im = service.inputMethod ?: return@execute
                val info = im.currentInputEditorInfo ?: return@execute
                if (!im.currentInputStarted || ScreenReader.isSecret(info)) return@execute
                if (info.packageName.orEmpty() != pkg || info.fieldId != fieldId) return@execute
                val conn = im.currentInputConnection ?: return@execute
                val sur = runCatching { conn.getSurroundingText(readMargin, 320, 0) }.getOrNull() ?: continue
                val full = normNl(sur.text.toString())
                val split = splitBaseline(full, sur.selectionStart, sur.selectionEnd, pasted) ?: continue
                val (prefix, suffix) = split
                found = Session(
                    id = myId,
                    app = pkg,
                    fieldId = fieldId,
                    pasted = pasted,
                    prefix = prefix,
                    suffix = suffix,
                    fullBefore = full,
                    anchorPrefix = prefix.takeLast(64),
                    anchorSuffix = suffix.take(64),
                    prefixTruncated = sur.offset > 0 || prefix.length >= readMargin - pasted.length - 8,
                    suffixTruncated = suffix.length >= 312,
                    readMargin = readMargin,
                    startedAt = System.currentTimeMillis(),
                )
                break
            }
            if (found == null) {
                if (BuildConfig.DEBUG) Log.i(TAG, "learn baseline unreadable app=$pkg")
                return@execute
            }
            if (seq.get() != myId) return@execute
            session = found
            main.post {
                if (seq.get() == myId) {
                    main.removeCallbacks(expireTask)
                    main.postDelayed(expireTask, WATCH_MS)
                }
            }
        }
    }

    private fun evaluateIfReady() {
        val s = session ?: return
        if (composing || !store.learnAuto) return
        val myId = s.id
        if (System.currentTimeMillis() - s.startedAt >= WATCH_MS) {
            stop("60 秒到")
            return
        }
        worker.execute {
            if (seq.get() != myId || composing || !store.learnAuto) return@execute
            val im = service.inputMethod ?: return@execute
            val info = im.currentInputEditorInfo ?: return@execute
            if (!im.currentInputStarted || ScreenReader.isSecret(info)) {
                main.post { stop("失去焦点或密码框") }
                return@execute
            }
            if (info.packageName.orEmpty() != s.app || info.fieldId != s.fieldId) {
                main.post { stop("换了输入框") }
                return@execute
            }
            val conn = im.currentInputConnection ?: return@execute
            val sur = runCatching { conn.getSurroundingText(s.readMargin, s.readMargin, 0) }.getOrNull()
            if (sur == null) {
                s.missCount++
                if (s.missCount >= 3) main.post { stop("输入框读不到了") }
                return@execute
            }
            s.missCount = 0
            val after = normNl(sur.text.toString())
            if (after.isBlank()) {
                main.post { stop("输入框清空") }
                return@execute
            }
            if (after == s.fullBefore || after == s.lastObserved) return@execute
            s.lastObserved = after

            val (effPrefix, effSuffix, effAfter) = sliceToFrame(s, after) ?: return@execute
            Core.ensureStoreSync(service)
            val extractedRaw = runCatching {
                Core.learnExtract(s.pasted, effPrefix, effSuffix, effAfter)
            }.getOrDefault("{}")
            val extracted = runCatching { JSONObject(extractedRaw) }.getOrNull() ?: return@execute
            val edits: JSONArray = extracted.optJSONArray("edits") ?: return@execute
            if (edits.length() == 0) return@execute

            val notes = ArrayList<Pair<String, JSONObject?>>()
            val receipts = ArrayList<JSONObject>()
            var saveFailed = false
            var anyPendingSync = false
            for (i in 0 until edits.length()) {
                if (seq.get() != myId || !store.learnAuto) return@execute
                val e = edits.getJSONObject(i)
                val wrong = e.optString("wrong")
                val right = e.optString("right")
                val auto = e.optBoolean("auto", false)
                if (wrong.isBlank() || right.isBlank()) continue
                val key = "${wrong.lowercase()}\u0000${right.lowercase()}"
                if (!s.seen.add(key)) continue
                val recRaw = runCatching { Core.recordCorrection(wrong, right, s.app, auto) }.getOrDefault("""{"error":"保存异常"}""")
                val rec = runCatching { JSONObject(recRaw) }.getOrNull()
                if (rec == null || rec.optString("error").isNotEmpty()) {
                    saveFailed = true
                    continue
                }
                if (!rec.optBoolean("saved", false)) continue
                if (!rec.optBoolean("sync_queued", true)) anyPendingSync = true
                val promoted = if (rec.isNull("word")) "" else rec.optString("word")
                val receipt = rec.optJSONObject("receipt")
                if (promoted.isNotEmpty()) {
                    if (receipt != null) receipts.add(receipt)
                    notes.add("已将 $wrong 改为 $promoted" to receipt)
                } else {
                    notes.add("已记下 $wrong → $right，词典可确认" to null)
                }
            }
            if (notes.isEmpty()) {
                if (saveFailed) {
                    main.post { onToast("学词保存失败，请在词典中重试", null) }
                }
                return@execute
            }
            store.bumpWords()
            SyncManager.triggerAfter(service, 2000L)

            val undoFn: (((MessageView.UndoResult) -> Unit) -> Unit)? = if (receipts.isNotEmpty()) {
                val payload = JSONArray().apply { receipts.forEach { put(it) } }.toString()
                val handler: ((MessageView.UndoResult) -> Unit) -> Unit = { report ->
                    worker.execute {
                        Core.ensureStoreSync(service)
                        val raw = runCatching { Core.undoReceipts(payload) }.getOrDefault("""{"error":"撤销失败"}""")
                        val obj = runCatching { JSONObject(raw) }.getOrNull()
                        val err = obj?.optString("error").orEmpty()
                        val status = obj?.optString("status").orEmpty()
                        val result = when {
                            obj == null || err.isNotEmpty() ->
                                MessageView.UndoResult(MessageView.UndoResultKind.FAILED, err.ifEmpty { "撤销保存失败" })
                            status == "conflict" ->
                                MessageView.UndoResult(MessageView.UndoResultKind.CONFLICT, "词条已被修改，请到词典确认")
                            else -> {
                                store.bumpWords()
                                SyncManager.triggerAfter(service, 2000L)
                                val queued = obj.optBoolean("sync_queued", true)
                                MessageView.UndoResult(
                                    MessageView.UndoResultKind.OK,
                                    if (queued) "" else "本地已撤销（待下次同步）",
                                )
                            }
                        }
                        main.post { report(result) }
                    }
                }
                handler
            } else {
                null
            }

            main.post {
                val baseMsg = if (notes.size == 1) notes[0].first else "已记录 ${notes.size} 处更正"
                val finalMsg = if (anyPendingSync) "$baseMsg（本地已保存，待同步）" else baseMsg
                onToast(finalMsg, undoFn)
            }
        }
    }

    private fun splitBaseline(full: String, selStart: Int, selEnd: Int, pasted: String): Pair<String, String>? {
        val sStart = selStart.coerceIn(0, full.length)
        val sEnd = selEnd.coerceIn(sStart, full.length)
        val beforeCaret = full.substring(0, sStart)
        val afterCaret = full.substring(sEnd)
        if (beforeCaret.endsWith(pasted)) {
            return beforeCaret.dropLast(pasted.length) to afterCaret
        }
        val first = full.indexOf(pasted)
        if (first >= 0 && full.indexOf(pasted, first + 1) < 0) {
            return full.substring(0, first) to full.substring(first + pasted.length)
        }
        return null
    }

    private fun sliceToFrame(s: Session, after: String): Triple<String, String, String>? {
        if (after.startsWith(s.prefix) && (s.suffix.isEmpty() || after.substring(s.prefix.length).endsWith(s.suffix))) {
            return Triple(s.prefix, s.suffix, after)
        }
        // 长文本中光标移动导致 getSurroundingText 窗口滑动时，按前后锚点对齐回粘贴段。
        if (!s.prefixTruncated && !s.suffixTruncated) return null
        val startIdx = if (s.anchorPrefix.isEmpty()) 0 else after.indexOf(s.anchorPrefix)
        if (startIdx < 0) return null
        val endIdx = if (s.anchorSuffix.isEmpty()) {
            after.length
        } else {
            val pos = after.lastIndexOf(s.anchorSuffix)
            if (pos < startIdx + s.anchorPrefix.length) return null
            pos + s.anchorSuffix.length
        }
        return Triple(s.anchorPrefix, s.anchorSuffix, after.substring(startIdx, endIdx))
    }

    private fun normNl(s: String): String = s.replace("\r\n", "\n").replace('\r', '\n')

    private companion object {
        const val TAG = "ValleyLearn"
        const val WATCH_MS = 60_000L
        const val SETTLE_MS = 900L
    }
}
