package local.valley.voice

import android.content.ContentValues
import android.content.Context
import android.os.Environment
import android.provider.MediaStore
import java.io.File

/** 手机上每次听写的原始声音，只放应用私有目录，不同步。留多久、留多少见 `store_bridge.rs` 的 `prune_audio`。 */
object Recordings {
    private fun dir(context: Context) = File(context.filesDir, "audio")

    /** 历史还没写成时先放这里，写成了再 [keep]。 */
    fun pending(context: Context, seq: Long) = File(dir(context), "pending-$seq.wav")

    fun of(context: Context, id: String): File? = File(dir(context), "$id.wav").takeIf { it.isFile }

    fun keep(context: Context, seq: Long, id: String) {
        val from = pending(context, seq)
        if (from.isFile) from.renameTo(File(dir(context), "$id.wav"))
        prune(context)
    }

    fun drop(context: Context, id: String) {
        File(dir(context), "$id.wav").delete()
    }

    /** 要在后台线程调，会读历史库。 */
    fun prune(context: Context) {
        if (dir(context).isDirectory) Core.pruneAudio(dir(context).path)
    }

    /** 复制到手机的「下载/山谷」。 */
    fun export(context: Context, file: File, name: String): Boolean = runCatching {
        val cr = context.contentResolver
        val uri = cr.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, "audio/x-wav")
            put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/山谷")
        }) ?: return false
        try {
            cr.openOutputStream(uri)!!.use { out -> file.inputStream().use { it.copyTo(out) } }
        } catch (e: Exception) {
            cr.delete(uri, null, null)
            throw e
        }
    }.isSuccess
}
