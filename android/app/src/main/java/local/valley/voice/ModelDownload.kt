package local.valley.voice

import android.app.DownloadManager
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.security.MessageDigest
import kotlin.concurrent.thread

/** 识别模型的下载，交给系统下载服务：退出应用也继续，断网自己续传。校验过才改名成 .gguf，没校验的文件不会被加载。 */
class ModelDownload(private val context: Context) {
    enum class State { READY, RUNNING, WAITING_WIFI, WAITING_NETWORK, CHECKING, FAILED }

    data class Now(val state: State, val percent: Int = 0, val why: String = "")

    private val manager = context.getSystemService(DownloadManager::class.java)
    private val prefs = context.getSharedPreferences("model", Context.MODE_PRIVATE)
    private val dir = context.getExternalFilesDir("model")!!

    /** 没有模型也没在下载时，直接开始。 */
    fun now(): Now {
        if (Core.model(context) != null) return Now(State.READY)
        if (checking) return Now(State.CHECKING)
        if (problem.isNotEmpty()) return Now(State.FAILED, why = problem)
        val id = prefs.getLong("id", -1)
        if (id < 0) return start(metered = false)
        manager.query(DownloadManager.Query().setFilterById(id)).use { c ->
            // 用户在系统通知里取消了。不自作主张重新下 1.6 GB。
            if (!c.moveToFirst()) return Now(State.FAILED, why = "下载已取消")
            fun long(name: String) = c.getLong(c.getColumnIndexOrThrow(name))
            val percent = (long(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR) * 100 / BYTES).toInt().coerceIn(0, 100)
            val reason = long(DownloadManager.COLUMN_REASON).toInt()
            return when (long(DownloadManager.COLUMN_STATUS).toInt()) {
                DownloadManager.STATUS_SUCCESSFUL -> {
                    check(id)
                    Now(State.CHECKING)
                }
                DownloadManager.STATUS_FAILED -> Now(State.FAILED, why = if (reason == DownloadManager.ERROR_INSUFFICIENT_SPACE) "手机空间不够" else "下载失败（$reason）")
                DownloadManager.STATUS_PAUSED ->
                    Now(if (reason == DownloadManager.PAUSED_QUEUED_FOR_WIFI) State.WAITING_WIFI else State.WAITING_NETWORK, percent)
                DownloadManager.STATUS_PENDING -> Now(if (metered()) State.WAITING_WIFI else State.RUNNING, percent)
                else -> Now(State.RUNNING, percent)
            }
        }
    }

    fun start(metered: Boolean): Now {
        prefs.getLong("id", -1).let { if (it >= 0) manager.remove(it) }
        problem = ""
        clearParts()
        val id = manager.enqueue(
            DownloadManager.Request(Uri.parse(URL))
                .setTitle("山谷识别模型")
                .setAllowedOverMetered(metered)
                .setDestinationInExternalFilesDir(context, "model", NAME + PART)
        )
        prefs.edit().putLong("id", id).putBoolean("metered", metered).apply()
        return Now(State.RUNNING)
    }

    private fun metered() = !prefs.getBoolean("metered", false) &&
        context.getSystemService(android.net.ConnectivityManager::class.java).isActiveNetworkMetered

    private fun check(id: Long) {
        checking = true
        thread(name = "valley-model") {
            problem = runCatching { if (copy(id)) "" else "文件校验没过" }.getOrElse { "保存失败：${it.message}" }
            manager.remove(id)
            clearParts()
            prefs.edit().remove("id").apply()
            checking = false
        }
    }

    /** 下载来的文件归系统下载服务所有，应用直接打开会被拒，只能经它转手读出来；边抄边算校验值。 */
    private fun copy(id: Long): Boolean {
        val mine = File(dir, NAME + PART + "2")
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
        return hash.digest().joinToString("") { "%02x".format(it) } == SHA && mine.renameTo(File(dir, NAME))
    }

    private fun clearParts() = dir.listFiles { f -> PART in f.name }?.forEach { it.delete() }

    private companion object {
        // 和桌面端 scripts/models.json 同一份：同一个提交、同一个校验值。
        const val NAME = "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"
        const val URL = "https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/resolve/6116912e38eeb11eca8382fa44f57417b4bddfa2/$NAME"
        const val BYTES = 1_644_573_056L
        const val SHA = "9b35f7df94743346619d7af2b80ef3475e0b446ba600a197f3c3ec48564a59b3"
        const val PART = ".part"

        @Volatile var checking = false
        @Volatile var problem = ""
    }
}
