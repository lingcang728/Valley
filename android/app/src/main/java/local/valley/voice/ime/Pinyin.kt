package local.valley.voice.ime

import android.content.Context
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.util.Log
import java.io.File
import java.util.concurrent.atomic.AtomicInteger

/** 正在拼的内容。[pinyin] 是给人看的读音，[readings] 是左侧拼音栏。 */
class Composition(
    val input: String = "",
    val pinyin: String = "",
    val readings: List<String> = emptyList(),
    val candidates: List<String> = emptyList(),
) {
    val active: Boolean get() = input.isNotEmpty()
}

/**
 * 九键拼音引擎（`android/ime`，Rust）在键盘这边的门面。所有原生调用都排在同一条后台线程上：
 * “正在拼就选字、没在拼就打空格”这类判断也在这条线上做，手再快顺序也不会乱。
 */
object Pinyin {
    private const val TAG = "ValleyIme"
    const val PAGE = 40

    private external fun nativeOpen(lexicon: String, learned: String): Boolean
    private external fun nativeEmoji(table: ByteArray)
    private external fun nativeLend(words: ByteArray)
    private external fun nativeSet(input: String)
    private external fun nativeSelect(index: Int, learn: Boolean)
    private external fun nativeState(count: Int): ByteArray
    private external fun nativeMore(from: Int, count: Int): ByteArray

    /** 输入框要求别记的时候为假，选过的词就不留。 */
    @Volatile var learning = true

    private val main = Handler.createAsync(Looper.getMainLooper())
    private val worker by lazy { Handler(HandlerThread("valley-pinyin", Process.THREAD_PRIORITY_DISPLAY).apply { start() }.looper) }
    private var starting = false

    @Volatile var ready = false
        private set
    @Volatile var failed = false
        private set

    /** 在主线程回调：先上屏的字（可能为空），再是最新的拼写状态。 */
    var listener: ((commit: String, now: Composition) -> Unit)? = null

    /** 换输入框时加一，旧输入框里没算完的结果直接作废。 */
    @Volatile private var epoch = 0

    /** 排着没算完的操作数，和最近一次交出去时是不是还在拼。都没有的话，直接上屏的字不用绕后台一圈。 */
    private val queued = AtomicInteger()
    var composing = false
        private set
    private val idle get() = queued.get() == 0 && !composing

    private fun later(at: Int, body: () -> Unit) {
        queued.incrementAndGet()
        worker.post {
            queued.decrementAndGet()
            if (at == epoch) body()
        }
    }

    private fun tell(at: Int, commit: String, now: Composition) = main.post {
        if (at != epoch) return@post
        composing = now.active
        listener?.invoke(commit, now)
    }

    fun start(context: Context, done: () -> Unit) {
        if (starting) return
        starting = true
        val app = context.applicationContext
        worker.post {
            val ok = runCatching {
                System.loadLibrary("valley_ime")
                val home = File(app.filesDir, "pinyin").apply { mkdirs() }
                nativeOpen(unpack(app, home).path, File(home, "learned.tsv").path).also { ok ->
                    if (ok) nativeEmoji(faces(app).toByteArray())
                }
            }.onFailure { Log.e(TAG, "pinyin start failed", it) }.getOrDefault(false)
            ready = ok
            failed = !ok
            Log.i(TAG, "pinyin ready=$ok")
            main.post(done)
        }
    }

    /** 词库从安装包里解一份出来直接映射着读，文件名带版本号。先写临时文件再改名，中途断电也不会留下半个。 */
    private fun unpack(app: Context, home: File): File {
        val version = app.assets.open("pinyin/version").use { it.readBytes().decodeToString() }
        val out = File(home, "$version.bin")
        if (out.exists()) return out
        home.listFiles { f -> f.extension == "bin" || f.extension == "tmp" }.orEmpty().forEach(File::delete)
        val tmp = File(home, "$version.tmp")
        app.assets.open("pinyin/lexicon.bin").use { from -> tmp.outputStream().use { from.copyTo(it, 1 shl 16) } }
        check(tmp.renameTo(out)) { "rename failed" }
        return out
    }

    /** 词到表情的对照表，这台手机画不出来的新表情先去掉。 */
    private fun faces(app: Context): String {
        val pen = android.graphics.Paint()
        val table = app.assets.open("pinyin/emoji.txt").use { it.readBytes().decodeToString() }
        return table.lineSequence().mapNotNull { line ->
            val word = line.substringBefore('\t')
            val faces = line.substringAfter('\t', "").split(' ').filter { it != word && it.isNotEmpty() && pen.hasGlyph(it) }
            if (faces.isEmpty()) null else "$word\t${faces.joinToString(" ")}"
        }.joinToString("\n")
    }

    /** 换上个人词库里的词，和语音识别用的是同一份。 */
    fun lend(words: String) {
        worker.post { if (ready) nativeLend(words.toByteArray()) }
    }

    private fun op(body: () -> Unit) {
        if (!ready) return
        val at = epoch
        later(at) {
            body()
            publish(at)
        }
    }

    private fun publish(at: Int) {
        val s = split(nativeState(PAGE))
        val (commit, input, fixed) = s
        val cands = s.drop(4)
        val open = Syllables.openRange(input, s[3].toIntOrNull() ?: 0)
        // 首选字用的读音排最前，其余按长短。
        val readings = open?.let { Syllables.readings(input.substring(it)) }.orEmpty()
        val likely = cands.getOrNull(1).orEmpty().split(' ').firstOrNull { it in readings }
        val now = Composition(
            input = input,
            pinyin = (fixed + " " + (cands.getOrNull(1).orEmpty())).trim(),
            readings = if (likely == null) readings else listOf(likely) + (readings - likely),
            candidates = cands.filterIndexed { i, _ -> i % 2 == 0 },
        )
        tell(at, commit, now)
    }

    private fun split(b: ByteArray): List<String> = if (b.isEmpty()) emptyList() else b.decodeToString().split('\u001f')

    private fun input() = split(nativeState(0)).getOrElse(1) { "" }

    fun key(c: Char) = op { nativeSet(input() + c) }

    /** 没在拼的时候交给 [idle]（在主线程跑）。 */
    private fun whenComposing(idle: () -> Unit, body: (String) -> Unit) {
        if (!ready || this.idle) return idle()
        val at = epoch
        later(at) {
            val input = input()
            if (input.isEmpty()) {
                publish(at)
                main.post { if (at == epoch) idle() }
            } else {
                body(input)
                publish(at)
            }
        }
    }

    fun backspace(idle: () -> Unit) = whenComposing(idle) { nativeSet(Syllables.backspace(it)) }

    fun space(idle: () -> Unit) = whenComposing(idle) { nativeSelect(0, learning) }

    fun separator(idle: () -> Unit) = whenComposing(idle) { if (!it.endsWith('\'')) nativeSet("$it'") }

    /** 把正在拼的首选上屏，再做 [then]，用于拼到一半直接点标点。 */
    fun flush(then: () -> Unit) {
        if (!ready || idle) return then()
        val at = epoch
        later(at) {
            var guard = 0
            val out = StringBuilder()
            while (input().isNotEmpty() && guard++ < 16) {
                nativeSelect(0, learning)
                // 每次读状态都会取走已上屏的字，得自己攒起来。
                out.append(split(nativeState(0))[0])
            }
            nativeSet("")
            main.post {
                if (at != epoch) return@post
                composing = false
                listener?.invoke(out.toString(), Composition())
                then()
            }
        }
    }

    fun select(index: Int) = op { nativeSelect(index, learning) }

    fun read(reading: String) = op {
        val s = split(nativeState(0))
        Syllables.openRange(s[1], s[3].toIntOrNull() ?: 0)?.let { nativeSet(Syllables.choose(s[1], it, reading)) }
    }

    fun clear() = op { nativeSet("") }

    /** 换了输入框：丢掉没拼完的，后台还没算完的也不再上屏。 */
    fun reset() {
        epoch++
        composing = false
        if (ready) worker.post { nativeSet("") }
    }

    fun more(from: Int, got: (List<String>) -> Unit) {
        val at = epoch
        worker.post {
            val list = split(nativeMore(from, PAGE)).filterIndexed { i, _ -> i % 2 == 0 }
            main.post { if (at == epoch) got(list) }
        }
    }
}
