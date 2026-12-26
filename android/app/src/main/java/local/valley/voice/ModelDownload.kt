package local.valley.voice

import android.app.DownloadManager
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

/** 识别模型的下载，交给系统下载服务：退出应用也继续，断网自己续传。校验过才改名成 .gguf，没校验的文件不会被加载。 */
class ModelDownload(private val context: Context) {
    enum class State { READY, RUNNING, WAITING_WIFI, WAITING_NETWORK, CHECKING, FAILED }

    data class Now(
        val state: State,
        val percent: Int = 0,
        val why: String = "",
        val title: String = "",
        val sizeLabel: String = "",
    )

    data class Spec(
        val key: String,
        val name: String,
        val fileName: String,
        val url: String,
        val bytes: Long,
        val sha: String,
        val sizeLabel: String,
    )

    private val manager = context.getSystemService(DownloadManager::class.java)
    private val prefs = context.getSharedPreferences("model", Context.MODE_PRIVATE)
    private val dir = context.getExternalFilesDir("model")!!

    private fun tier() = Store(context).modelTier

    private fun spec() = specFor(tier())

    private fun idKey(s: Spec) = "id_${s.key}"
    private fun meteredKey(s: Spec) = "metered_${s.key}"

    /** 没有模型也没在下载时，直接开始。 */
    fun now(): Now {
        val s = spec()
        val title = s.name
        val sizeLabel = s.sizeLabel
        if (File(dir, s.fileName).let { it.canRead() && it.length() == s.bytes }) {
            return Now(State.READY, title = title, sizeLabel = sizeLabel)
        }
        if (checking.contains(s.key)) return Now(State.CHECKING, title = title, sizeLabel = sizeLabel)
        val problem = problems[s.key].orEmpty()
        if (problem.isNotEmpty()) return Now(State.FAILED, why = problem, title = title, sizeLabel = sizeLabel)
        val id = prefs.getLong(idKey(s), -1)
        if (id < 0) return start(metered = false)
        manager.query(DownloadManager.Query().setFilterById(id)).use { c ->
            // 用户在系统通知里取消了。不自作主张重新下。
            if (!c.moveToFirst()) return Now(State.FAILED, why = "下载已取消", title = title, sizeLabel = sizeLabel)
            fun long(name: String) = c.getLong(c.getColumnIndexOrThrow(name))
            val percent = (long(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR) * 100 / s.bytes).toInt().coerceIn(0, 100)
            val reason = long(DownloadManager.COLUMN_REASON).toInt()
            return when (long(DownloadManager.COLUMN_STATUS).toInt()) {
                DownloadManager.STATUS_SUCCESSFUL -> {
                    check(id, s)
                    Now(State.CHECKING, title = title, sizeLabel = sizeLabel)
                }
                DownloadManager.STATUS_FAILED -> Now(
                    State.FAILED,
                    why = if (reason == DownloadManager.ERROR_INSUFFICIENT_SPACE) "手机空间不够" else "下载失败（$reason）",
                    title = title,
                    sizeLabel = sizeLabel,
                )
                DownloadManager.STATUS_PAUSED ->
                    Now(if (reason == DownloadManager.PAUSED_QUEUED_FOR_WIFI) State.WAITING_WIFI else State.WAITING_NETWORK, percent, title = title, sizeLabel = sizeLabel)
                DownloadManager.STATUS_PENDING -> Now(if (metered(s)) State.WAITING_WIFI else State.RUNNING, percent, title = title, sizeLabel = sizeLabel)
                else -> Now(State.RUNNING, percent, title = title, sizeLabel = sizeLabel)
            }
        }
    }

    fun start(metered: Boolean): Now {
        val s = spec()
        prefs.getLong(idKey(s), -1).let { if (it >= 0) manager.remove(it) }
        problems.remove(s.key)
        clearParts(s)
        val id = manager.enqueue(
            DownloadManager.Request(Uri.parse(s.url))
                .setTitle("山谷识别模型 · ${s.name}")
                .setAllowedOverMetered(metered)
                .setDestinationInExternalFilesDir(context, "model", s.fileName + PART)
        )
        prefs.edit().putLong(idKey(s), id).putBoolean(meteredKey(s), metered).apply()
        return Now(State.RUNNING, title = s.name, sizeLabel = s.sizeLabel)
    }

    private fun metered(s: Spec) = !prefs.getBoolean(meteredKey(s), false) &&
        context.getSystemService(android.net.ConnectivityManager::class.java).isActiveNetworkMetered

    private fun check(id: Long, s: Spec) {
        checking.add(s.key)
        thread(name = "valley-model-${s.key}") {
            val result = runCatching { if (copy(id, s)) "" else "文件校验没过" }.getOrElse { "保存失败：${it.message}" }
            if (result.isEmpty()) problems.remove(s.key) else problems[s.key] = result
            manager.remove(id)
            clearParts(s)
            prefs.edit().remove(idKey(s)).apply()
            checking.remove(s.key)
        }
    }

    /** 下载来的文件归系统下载服务所有，应用直接打开会被拒，只能经它转手读出来；边抄边算校验值。 */
    private fun copy(id: Long, s: Spec): Boolean {
        val mine = File(dir, s.fileName + PART + "2")
        val hash = MessageDigest.getInstance("SHA-256")
        ParcelFileDescriptor.AutoCloseInputStream(manager.openDownloadedFile(id)).use { input ->
            mine.outputStream().use { out ->
                val buf = ByteArray(1 shl 20)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    hash.update(buf, 0, n)
                    out.write(buf, 0, n)
                }
                out.fd.sync()
            }
        }
        val ok = hash.digest().joinToString("") { "%02x".format(it) } == s.sha
        return ok && mine.renameTo(File(dir, s.fileName))
    }

    private fun clearParts(s: Spec) = dir.listFiles { f -> f.name.startsWith(s.fileName + PART) }?.forEach { it.delete() }

    companion object {
        const val FULL_FILE = "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"
        const val FAST_FILE = "Fun-ASR-Nano-2512-Q6_K.gguf"

        private val FULL = Spec(
            key = "full",
            name = "Cohere Transcribe 2.0",
            fileName = FULL_FILE,
            url = "https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/resolve/6116912e38eeb11eca8382fa44f57417b4bddfa2/$FULL_FILE",
            bytes = 1_644_573_056L,
            sha = "9b35f7df94743346619d7af2b80ef3475e0b446ba600a197f3c3ec48564a59b3",
            sizeLabel = "1.6 GB",
        )

        // 极速档：与桌面评测同一份官方 GGUF、同一个 SHA-256。
        private val FAST = Spec(
            key = "fast",
            name = "Fun-ASR-Nano 2512",
            fileName = FAST_FILE,
            url = "https://huggingface.co/handy-computer/Fun-ASR-Nano-2512-gguf/resolve/main/$FAST_FILE",
            bytes = 690_744_224L,
            sha = "bae6ca97ab9a781a68696b780ec6b2b6c5a8adba165c3e69f4599fcf4f8ea3b7",
            sizeLabel = "0.7 GB",
        )

        private val checking = ConcurrentHashMap.newKeySet<String>()
        private val problems = ConcurrentHashMap<String, String>()

        fun specFor(tier: String) = if (tier == "fast") FAST else FULL
        fun fileNameFor(tier: String) = specFor(tier).fileName
        private const val PART = ".part"
    }
}